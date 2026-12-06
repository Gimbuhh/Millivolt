//! Live [`GpuTuner`] implementation invoking `simple-nvidia-undervolt.exe`.
//!
//! Defaults to direct Session 0 execution (verified in M0 S1, §9 V-4) with automatic fallback
//! to a duplicated & retargeted `SYSTEM` token in the active console session (§5.D).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use millivolt_shared::{
    GpuSelector, GpuTuner, ReferenceCurveDocument, ServiceError, TunerApplyResult, TunerStatus,
    TuningDocument, TuningProfile,
};
use millivolt_win32::process::{
    ProcessOutput, active_console_session_id, run_direct_with_timeout,
    run_in_console_session_as_system,
};
use tracing::{info, warn};

use crate::argv::{
    build_apply_args, build_capture_reference_args, build_clear_args, build_status_args,
};
use crate::verify::{verify_readback_matches, verify_tuner_before_launch};
use crate::{PINNED_TUNER_SHA256, UPSTREAM_LOGON_TASK_NAME};

/// Matches upstream `ChildProcess.cs:15` bounded timeout (120 s).
const TUNER_TIMEOUT: Duration = Duration::from_secs(120);

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Execution strategy for launching `simple-nvidia-undervolt.exe` from `hw-service`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionMode {
    /// Run directly in Session 0 first (verified in M0 S1, V-4); fall back to retargeted
    /// SYSTEM token in the active console session only if direct execution hits a session/NVAPI error.
    DirectSession0WithFallback,
    /// Always run directly in the current session.
    DirectOnly,
    /// Always run via duplicated SYSTEM token retargeted to the active console session.
    RetargetedConsoleSessionOnly,
}

/// Configuration for [`SidecarTuner`].
#[derive(Clone, Debug)]
pub struct SidecarTunerConfig {
    /// Protected storage root (`%ProgramData%\Millivolt`).
    pub storage_root: PathBuf,
    /// Full path to the pinned `simple-nvidia-undervolt.exe` inside `storage_root\tuner\`.
    pub tuner_exe: PathBuf,
    /// Protected scratch directory inside `storage_root\state\tmp` for O-2 JSON exports.
    pub scratch_dir: PathBuf,
    /// Expected SHA-256 hex digest (defaults to [`PINNED_TUNER_SHA256`]).
    pub expected_sha256: String,
    /// Execution mode (defaults to [`ExecutionMode::DirectSession0WithFallback`]).
    pub execution_mode: ExecutionMode,
}

impl SidecarTunerConfig {
    pub fn default_for_storage(storage_root: impl Into<PathBuf>) -> Self {
        let root = storage_root.into();
        let tuner_exe = root
            .join("tuner")
            .join(crate::PINNED_TUNER_VERSION)
            .join("simple-nvidia-undervolt.exe");
        let scratch_dir = root.join("state").join("tmp");
        Self {
            storage_root: root,
            tuner_exe,
            scratch_dir,
            expected_sha256: PINNED_TUNER_SHA256.to_string(),
            execution_mode: ExecutionMode::DirectSession0WithFallback,
        }
    }
}

/// RAII temp file inside protected storage so JSON read-back files are never left behind.
struct ScopedTempFile {
    path: PathBuf,
}

impl ScopedTempFile {
    fn new(dir: &Path, prefix: &str) -> Result<Self, ServiceError> {
        std::fs::create_dir_all(dir).map_err(|e| ServiceError::Persistence {
            message: format!(
                "cannot create protected scratch dir '{}': {e}",
                dir.display()
            ),
        })?;
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = dir.join(format!("{prefix}-{pid}-{seq}.json"));
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedTempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Real [`GpuTuner`] backed by `simple-nvidia-undervolt.exe`.
#[derive(Clone, Debug)]
pub struct SidecarTuner {
    config: SidecarTunerConfig,
}

impl SidecarTuner {
    pub fn new(config: SidecarTunerConfig) -> Self {
        Self { config }
    }

    fn execute_tuner(&self, args: &[String]) -> Result<ProcessOutput, ServiceError> {
        // Re-verify protected ACLs (§4.C) and SHA-256 (H6) immediately before EVERY launch.
        verify_tuner_before_launch(
            &self.config.storage_root,
            &self.config.tuner_exe,
            &self.config.expected_sha256,
        )?;

        match self.config.execution_mode {
            ExecutionMode::DirectOnly => self.run_direct(args),
            ExecutionMode::RetargetedConsoleSessionOnly => self.run_retargeted(args),
            ExecutionMode::DirectSession0WithFallback => {
                let direct = self.run_direct(args)?;
                if direct.exit_code == 0 {
                    return Ok(direct);
                }
                if looks_like_session0_nvapi_failure(&direct) {
                    warn!(
                        exit_code = direct.exit_code,
                        "direct Session 0 tuner call failed with session/NVAPI error; retrying via retargeted SYSTEM token"
                    );
                    return self.run_retargeted(args);
                }
                Ok(direct)
            }
        }
    }

    fn run_direct(&self, args: &[String]) -> Result<ProcessOutput, ServiceError> {
        run_direct_with_timeout(&self.config.tuner_exe, args, TUNER_TIMEOUT).map_err(|e| {
            ServiceError::TunerFailed {
                message: format!("direct launch failed: {e}"),
            }
        })
    }

    fn run_retargeted(&self, args: &[String]) -> Result<ProcessOutput, ServiceError> {
        let Some(console_sid) = active_console_session_id() else {
            return Err(ServiceError::TunerFailed {
                message: "no active console session available for retargeted SYSTEM fallback"
                    .into(),
            });
        };
        run_in_console_session_as_system(&self.config.tuner_exe, args, console_sid, TUNER_TIMEOUT)
            .map_err(|e| ServiceError::TunerFailed {
                message: format!("retargeted SYSTEM launch (session {console_sid}) failed: {e}"),
            })
    }

    fn parse_tuning_file(path: &Path) -> Result<TuningDocument, ServiceError> {
        let raw = std::fs::read_to_string(path).map_err(|e| ServiceError::TunerFailed {
            message: format!(
                "failed to read exported tuning JSON '{}': {e}",
                path.display()
            ),
        })?;
        serde_json::from_str::<TuningDocument>(&raw).map_err(|e| ServiceError::TunerFailed {
            message: format!("failed to parse tuning JSON: {e}"),
        })
    }

    fn parse_reference_curve_file(path: &Path) -> Result<ReferenceCurveDocument, ServiceError> {
        let raw = std::fs::read_to_string(path).map_err(|e| ServiceError::TunerFailed {
            message: format!(
                "failed to read exported reference-curve JSON '{}': {e}",
                path.display()
            ),
        })?;
        serde_json::from_str::<ReferenceCurveDocument>(&raw).map_err(|e| {
            ServiceError::TunerFailed {
                message: format!("failed to parse reference-curve JSON: {e}"),
            }
        })
    }
}

fn looks_like_session0_nvapi_failure(out: &ProcessOutput) -> bool {
    let combined = format!("{}\n{}", out.stdout, out.stderr).to_ascii_lowercase();
    combined.contains("nvapi_no_implementation")
        || combined.contains("nvapi_nvidia_device_not_found")
        || combined.contains("nvapi_library_not_found")
        || combined.contains("session 0")
}

fn summarize_failure(op: &str, out: &ProcessOutput) -> ServiceError {
    let detail = if !out.stderr.trim().is_empty() {
        out.stderr.trim()
    } else {
        out.stdout.trim()
    };
    let clipped: String = detail.chars().take(512).collect();
    ServiceError::TunerFailed {
        message: format!("{op} exited with code {}: {clipped}", out.exit_code),
    }
}

impl GpuTuner for SidecarTuner {
    fn status(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError> {
        let tmp = ScopedTempFile::new(&self.config.scratch_dir, "status")?;
        let args = build_status_args(gpu, tmp.path());
        let out = self.execute_tuner(&args)?;
        if out.exit_code != 0 {
            return Err(summarize_failure("tuner status", &out));
        }
        let doc = Self::parse_tuning_file(tmp.path())?;
        Ok(TunerStatus::from_document(gpu, doc))
    }

    fn apply(&self, profile: &TuningProfile) -> Result<TunerApplyResult, ServiceError> {
        if profile.is_stock() {
            let status = self.reset_to_stock(profile.gpu)?;
            return Ok(TunerApplyResult {
                applied_tuning: status.tuning.clone(),
                readback_matched: status.is_stock,
                mismatch_detail: if status.is_stock {
                    None
                } else {
                    Some("GPU did not return to stock after clear".into())
                },
                verified_status: status,
            });
        }

        let tmp = ScopedTempFile::new(&self.config.scratch_dir, "apply")?;
        let args = build_apply_args(profile, tmp.path());
        info!(profile_id = %profile.id, "executing pinned simple-nvidia-undervolt apply");
        let out = self.execute_tuner(&args)?;
        if out.exit_code != 0 {
            return Err(summarize_failure("tuner apply", &out));
        }

        let applied_doc = Self::parse_tuning_file(tmp.path())?;
        let verified_status = self.status(profile.gpu)?;

        match verify_readback_matches(&applied_doc, &verified_status.tuning) {
            Ok(()) => Ok(TunerApplyResult {
                applied_tuning: applied_doc,
                verified_status,
                readback_matched: true,
                mismatch_detail: None,
            }),
            Err(detail) => Ok(TunerApplyResult {
                applied_tuning: applied_doc,
                verified_status,
                readback_matched: false,
                mismatch_detail: Some(detail),
            }),
        }
    }

    fn reset_to_stock(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError> {
        let args = build_clear_args(gpu);
        info!(?gpu, "executing pinned simple-nvidia-undervolt clear");
        let out = self.execute_tuner(&args)?;
        if out.exit_code != 0 {
            return Err(summarize_failure("tuner clear", &out));
        }
        self.status(gpu)
    }

    fn capture_reference_curve(
        &self,
        gpu: GpuSelector,
    ) -> Result<ReferenceCurveDocument, ServiceError> {
        let tmp = ScopedTempFile::new(&self.config.scratch_dir, "refcurve")?;
        let args = build_capture_reference_args(gpu, tmp.path());
        info!(
            ?gpu,
            "executing pinned simple-nvidia-undervolt set-reference-curve"
        );
        let out = self.execute_tuner(&args)?;
        if out.exit_code != 0 {
            return Err(summarize_failure("tuner set-reference-curve", &out));
        }
        Self::parse_reference_curve_file(tmp.path())
    }

    fn cleanup_legacy_logon_task(&self) -> Result<bool, ServiceError> {
        // Hardcoded system binary path and static task name (H5 / §9 O-1).
        let schtasks = Path::new(r"C:\Windows\System32\schtasks.exe");
        let query_args = vec![
            "/Query".to_string(),
            "/TN".to_string(),
            UPSTREAM_LOGON_TASK_NAME.to_string(),
        ];
        let query = run_direct_with_timeout(schtasks, &query_args, Duration::from_secs(15))
            .map_err(|e| ServiceError::Internal {
                message: format!("schtasks /Query failed: {e}"),
            })?;
        if query.exit_code != 0 {
            return Ok(false);
        }

        let delete_args = vec![
            "/Delete".to_string(),
            "/TN".to_string(),
            UPSTREAM_LOGON_TASK_NAME.to_string(),
            "/F".to_string(),
        ];
        let del = run_direct_with_timeout(schtasks, &delete_args, Duration::from_secs(15))
            .map_err(|e| ServiceError::Internal {
                message: format!("schtasks /Delete failed: {e}"),
            })?;
        if del.exit_code != 0 {
            return Err(summarize_failure("schtasks /Delete", &del));
        }
        info!("removed leftover standalone simple-nvidia-undervolt logon task");
        Ok(true)
    }
}

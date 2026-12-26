//! Live [`GpuTuner`] implementation invoking `simple-nvidia-undervolt.exe`.
//!
//! Defaults to direct Session 0 execution (verified live on the reference machine) with automatic fallback
//! to a duplicated & retargeted `SYSTEM` token in the active console session.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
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

use crate::UPSTREAM_LOGON_TASK_NAME;
use crate::active::{ResolvedTuner, pinned_fallback, resolve_active_tuner};
use crate::argv::{
    build_apply_args, build_capture_reference_args, build_clear_args, build_status_args,
};
use crate::verify::{verify_readback_matches, verify_tuner_before_launch};

/// Serializes every tuner launch in the process: the engine, the Component Manager's smoke test
/// and a binary swap never run `simple-nvidia-undervolt.exe` concurrently.
static TUNER_EXEC_LOCK: Mutex<()> = Mutex::new(());

/// Run `f` while holding the process-wide tuner lock (used to swap the active binary atomically
/// with respect to launches).
pub fn with_tuner_exec_lock<R>(f: impl FnOnce() -> R) -> R {
    let _guard = TUNER_EXEC_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f()
}

/// Matches upstream `ChildProcess.cs:15` bounded timeout (120 s).
const TUNER_TIMEOUT: Duration = Duration::from_secs(120);

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Execution strategy for launching `simple-nvidia-undervolt.exe` from `hw-service`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionMode {
    /// Run directly in Session 0 first (verified live); fall back to retargeted
    /// SYSTEM token in the active console session only if direct execution hits a session/NVAPI error.
    DirectSession0WithFallback,
    /// Always run directly in the current session.
    DirectOnly,
    /// Always run via duplicated SYSTEM token retargeted to the active console session.
    RetargetedConsoleSessionOnly,
}

/// Which binary a [`SidecarTuner`] launches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TunerBinary {
    /// Resolve `state\components\tuner-active.json` (or the pinned fallback) before every launch.
    Active,
    /// A specific staged binary and its vetted hash (Component Manager smoke test).
    Fixed { exe: PathBuf, sha256: String },
}

/// Configuration for [`SidecarTuner`].
#[derive(Clone, Debug)]
pub struct SidecarTunerConfig {
    /// Protected storage root (`%ProgramData%\Millivolt`).
    pub storage_root: PathBuf,
    /// Binary selection (defaults to [`TunerBinary::Active`]).
    pub binary: TunerBinary,
    /// Protected scratch directory inside `storage_root\state\tmp` for `--out-tuning-file` JSON exports.
    pub scratch_dir: PathBuf,
    /// Execution mode (defaults to [`ExecutionMode::DirectSession0WithFallback`]).
    pub execution_mode: ExecutionMode,
}

impl SidecarTunerConfig {
    pub fn default_for_storage(storage_root: impl Into<PathBuf>) -> Self {
        let root = storage_root.into();
        let scratch_dir = root.join("state").join("tmp");
        Self {
            storage_root: root,
            binary: TunerBinary::Active,
            scratch_dir,
            execution_mode: ExecutionMode::DirectSession0WithFallback,
        }
    }

    /// The executable and hash the next launch will use.
    pub fn resolve(&self) -> ResolvedTuner {
        match &self.binary {
            TunerBinary::Active => resolve_active_tuner(&self.storage_root),
            TunerBinary::Fixed { exe, sha256 } => ResolvedTuner {
                exe: exe.clone(),
                version: String::new(),
                sha256: sha256.clone(),
                from_record: false,
            },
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

    pub fn config(&self) -> &SidecarTunerConfig {
        &self.config
    }

    fn resolve_verified_tuner(&self) -> Result<ResolvedTuner, ServiceError> {
        let bin = self.config.resolve();
        match verify_tuner_before_launch(&self.config.storage_root, &bin.exe, &bin.sha256) {
            Ok(()) => Ok(bin),
            Err(ServiceError::StorageInsecure { reason }) => {
                Err(ServiceError::StorageInsecure { reason })
            }
            Err(err) if matches!(self.config.binary, TunerBinary::Active) => {
                let pinned = pinned_fallback(&self.config.storage_root);
                if bin.exe != pinned.exe
                    && verify_tuner_before_launch(
                        &self.config.storage_root,
                        &pinned.exe,
                        &pinned.sha256,
                    )
                    .is_ok()
                {
                    warn!(
                        failed = %bin.exe.display(),
                        error = %err,
                        fallback = %pinned.exe.display(),
                        "tuner verification failed; falling back to bundled pinned version"
                    );
                    Ok(pinned)
                } else {
                    Err(err)
                }
            }
            Err(err) => Err(err),
        }
    }

    fn execute_tuner(&self, args: &[String]) -> Result<ProcessOutput, ServiceError> {
        with_tuner_exec_lock(|| {
            // Re-verify protected ACLs and SHA-256 immediately before EVERY launch.
            let bin = self.resolve_verified_tuner()?;

            match self.config.execution_mode {
                ExecutionMode::DirectOnly => self.run_direct(&bin.exe, args),
                ExecutionMode::RetargetedConsoleSessionOnly => self.run_retargeted(&bin.exe, args),
                ExecutionMode::DirectSession0WithFallback => {
                    let direct = self.run_direct(&bin.exe, args)?;
                    if direct.exit_code == 0 {
                        return Ok(direct);
                    }
                    if looks_like_session0_nvapi_failure(&direct) {
                        warn!(
                            exit_code = direct.exit_code,
                            "direct Session 0 tuner call failed with session/NVAPI error; retrying via retargeted SYSTEM token"
                        );
                        return self.run_retargeted(&bin.exe, args);
                    }
                    Ok(direct)
                }
            }
        })
    }

    fn run_direct(&self, exe: &Path, args: &[String]) -> Result<ProcessOutput, ServiceError> {
        run_direct_with_timeout(exe, args, TUNER_TIMEOUT).map_err(|e| ServiceError::TunerFailed {
            message: format!("direct launch failed: {e}"),
        })
    }

    fn run_retargeted(&self, exe: &Path, args: &[String]) -> Result<ProcessOutput, ServiceError> {
        let Some(console_sid) = active_console_session_id() else {
            return Err(ServiceError::TunerFailed {
                message: "no active console session available for retargeted SYSTEM fallback"
                    .into(),
            });
        };
        run_in_console_session_as_system(exe, args, console_sid, TUNER_TIMEOUT).map_err(|e| {
            ServiceError::TunerFailed {
                message: format!("retargeted SYSTEM launch (session {console_sid}) failed: {e}"),
            }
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
        let args =
            build_apply_args(profile, tmp.path()).ok_or_else(|| ServiceError::Validation {
                message: "Adaptive tuning requires a protected reference.".into(),
            })?;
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

    fn apply_adaptive(
        &self,
        profile: &TuningProfile,
        reference: &ReferenceCurveDocument,
    ) -> Result<TunerApplyResult, ServiceError> {
        let applied_tuning =
            millivolt_shared::adaptive::generate(reference, profile).map_err(|e| {
                ServiceError::Validation {
                    message: e.to_string(),
                }
            })?;
        let input = ScopedTempFile::new(&self.config.scratch_dir, "adaptive")?;
        let replay = crate::verify::replay_document(&applied_tuning);
        let bytes = serde_json::to_vec(&replay).map_err(|e| ServiceError::Persistence {
            message: e.to_string(),
        })?;
        millivolt_shared::atomic_write_bytes(input.path(), &bytes, false).map_err(|e| {
            ServiceError::Persistence {
                message: e.to_string(),
            }
        })?;
        let output = self.execute_tuner(&crate::argv::adaptive_args(profile.gpu, input.path()))?;
        if output.exit_code != 0 {
            return Err(summarize_failure("adaptive replay", &output));
        }
        let verified_status = self.status(profile.gpu)?;
        let mismatch_detail =
            crate::verify_adaptive(&applied_tuning, &verified_status.tuning).err();
        Ok(TunerApplyResult {
            applied_tuning,
            verified_status,
            readback_matched: mismatch_detail.is_none(),
            mismatch_detail,
        })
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
        // Hardcoded system binary path and static task name.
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

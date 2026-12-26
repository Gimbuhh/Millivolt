//! Which `simple-nvidia-undervolt.exe` is active, and with which hash.
//!
//! The Component Manager writes `state\components\tuner-active.json` after installing a version
//! from a signature-verified manifest. That file lives in SYSTEM-only protected storage, so the
//! SHA-256 it records is the manifest's hash carried forward; it is re-checked against the file
//! immediately before every launch. Without a record, the installer-staged copy at the compiled-in
//! pinned version and hash is used.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::{PINNED_TUNER_SHA256, PINNED_TUNER_VERSION};

pub const ACTIVE_RECORD_SCHEMA_VERSION: u32 = 1;
pub const TUNER_EXE_NAME: &str = "simple-nvidia-undervolt.exe";

/// A tuner version and the hash vetted for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TunerVersionRef {
    pub version: String,
    pub sha256: String,
}

/// Content of `state\components\tuner-active.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveTunerRecord {
    pub schema_version: u32,
    pub active: TunerVersionRef,
    /// Kept for rollback (its directory is retained under `tuner\`).
    #[serde(default)]
    pub previous: Option<TunerVersionRef>,
}

/// The binary that the next launch will verify and run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedTuner {
    pub exe: PathBuf,
    pub version: String,
    pub sha256: String,
    /// False when falling back to the compiled-in pinned version.
    pub from_record: bool,
}

pub fn active_record_path(storage_root: &Path) -> PathBuf {
    storage_root
        .join("state")
        .join("components")
        .join("tuner-active.json")
}

/// `tuner\<version>\simple-nvidia-undervolt.exe` (callers validate `version` first).
pub fn tuner_exe_path(storage_root: &Path, version: &str) -> PathBuf {
    storage_root
        .join("tuner")
        .join(version)
        .join(TUNER_EXE_NAME)
}

/// Read the active record. `Ok(None)` when absent; `Err` when present but unreadable/invalid.
pub fn load_active_record(storage_root: &Path) -> Result<Option<ActiveTunerRecord>, String> {
    let path = active_record_path(storage_root);
    if !path.exists() {
        return Ok(None);
    }
    let raw =
        std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let record: ActiveTunerRecord =
        serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
    if record.schema_version != ACTIVE_RECORD_SCHEMA_VERSION {
        return Err(format!(
            "unsupported tuner-active.json schema_version {}",
            record.schema_version
        ));
    }
    for r in std::iter::once(&record.active).chain(record.previous.as_ref()) {
        millivolt_shared::validate_version("tuner version", &r.version)
            .map_err(|e| e.to_string())?;
        millivolt_shared::validate_sha256("tuner sha256", &r.sha256).map_err(|e| e.to_string())?;
    }
    Ok(Some(record))
}

/// Resolve the binary for the next launch: the recorded active binary if present and matching
/// its hash, else the kept previous binary, else the bundled pinned binary.
pub fn resolve_active_tuner(storage_root: &Path) -> ResolvedTuner {
    match load_active_record(storage_root) {
        Ok(Some(record)) => {
            let active = ResolvedTuner {
                exe: tuner_exe_path(storage_root, &record.active.version),
                version: record.active.version,
                sha256: record.active.sha256,
                from_record: true,
            };
            if is_usable_tuner(&active.exe, &active.sha256) {
                return active;
            }
            if let Some(prev) = record.previous {
                let prev_exe = tuner_exe_path(storage_root, &prev.version);
                if is_usable_tuner(&prev_exe, &prev.sha256) {
                    warn!(
                        active = %active.version,
                        fallback = %prev.version,
                        "active tuner is missing or damaged; falling back to previous version"
                    );
                    return ResolvedTuner {
                        exe: prev_exe,
                        version: prev.version,
                        sha256: prev.sha256,
                        from_record: true,
                    };
                }
            }
            let pinned = pinned_fallback(storage_root);
            if pinned.exe != active.exe && is_usable_tuner(&pinned.exe, &pinned.sha256) {
                warn!(
                    active = %active.version,
                    fallback = %pinned.version,
                    "active tuner is missing or damaged; falling back to bundled pinned version"
                );
                return pinned;
            }
            active
        }
        Ok(None) => pinned_fallback(storage_root),
        Err(e) => {
            warn!(error = %e, "ignoring invalid tuner-active.json; using the pinned tuner");
            pinned_fallback(storage_root)
        }
    }
}

fn is_usable_tuner(exe: &Path, expected_sha256: &str) -> bool {
    crate::verify::verify_sha256_only(exe, expected_sha256).is_ok()
}

pub(crate) fn pinned_fallback(storage_root: &Path) -> ResolvedTuner {
    ResolvedTuner {
        exe: tuner_exe_path(storage_root, PINNED_TUNER_VERSION),
        version: PINNED_TUNER_VERSION.to_string(),
        sha256: PINNED_TUNER_SHA256.to_string(),
        from_record: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_to_pinned_without_record_and_reads_valid_record() {
        let root = std::env::temp_dir().join(format!("mv_tuner_active_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let r = resolve_active_tuner(&root);
        assert!(!r.from_record);
        assert_eq!(r.version, PINNED_TUNER_VERSION);

        let path = active_record_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let record = ActiveTunerRecord {
            schema_version: 1,
            active: TunerVersionRef {
                version: "1.0.11".into(),
                sha256: "a".repeat(64),
            },
            previous: None,
        };
        std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        let r = resolve_active_tuner(&root);
        assert!(r.from_record);
        assert_eq!(r.exe, tuner_exe_path(&root, "1.0.11"));

        // A record with a path-traversal "version" is rejected, not followed.
        std::fs::write(
            &path,
            format!(
                r#"{{"schema_version":1,"active":{{"version":"..\\..\\evil","sha256":"{}"}}}}"#,
                "a".repeat(64)
            ),
        )
        .unwrap();
        let r = resolve_active_tuner(&root);
        assert!(!r.from_record);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn falls_back_to_previous_when_active_is_missing_or_damaged() {
        let root =
            std::env::temp_dir().join(format!("mv_tuner_active_fallback_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        let active_exe = tuner_exe_path(&root, "1.0.12");
        let prev_exe = tuner_exe_path(&root, "1.0.11");
        std::fs::create_dir_all(active_exe.parent().unwrap()).unwrap();
        std::fs::create_dir_all(prev_exe.parent().unwrap()).unwrap();
        std::fs::write(&active_exe, b"active-tuner-bytes").unwrap();
        std::fs::write(&prev_exe, b"previous-tuner-bytes").unwrap();

        let active_sha = crate::verify::sha256_file_hex(&active_exe).unwrap();
        let prev_sha = crate::verify::sha256_file_hex(&prev_exe).unwrap();

        let path = active_record_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let record = ActiveTunerRecord {
            schema_version: 1,
            active: TunerVersionRef {
                version: "1.0.12".into(),
                sha256: active_sha,
            },
            previous: Some(TunerVersionRef {
                version: "1.0.11".into(),
                sha256: prev_sha,
            }),
        };
        std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();

        // Healthy active binary is selected.
        let r = resolve_active_tuner(&root);
        assert_eq!(r.version, "1.0.12");
        assert_eq!(r.exe, active_exe);

        // Overwriting active with zeros falls back to previous.
        std::fs::write(&active_exe, vec![0u8; 64]).unwrap();
        let r = resolve_active_tuner(&root);
        assert_eq!(r.version, "1.0.11");
        assert_eq!(r.exe, prev_exe);

        // Deleting active also falls back to previous.
        std::fs::remove_file(&active_exe).unwrap();
        let r = resolve_active_tuner(&root);
        assert_eq!(r.version, "1.0.11");
        assert_eq!(r.exe, prev_exe);

        let _ = std::fs::remove_dir_all(&root);
    }
}

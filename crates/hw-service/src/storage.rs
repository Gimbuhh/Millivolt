//! Versioned state persistence in `%ProgramData%\Millivolt\state\` (every file carries a `schema_version`).
//!
//! All state files carry `schema_version` and are written atomically via temp-file + rename.

use std::path::{Path, PathBuf};

use millivolt_shared::{
    ActiveTuningState, AutoApplySettings, GpuSelector, ProfileId, ReferenceCurveDocument,
    SafeModeReason, ServiceError, TuningDocument, TuningProfile,
};
use serde::{Deserialize, Serialize};

pub const STATE_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DailyStore {
    pub schema_version: u32,
    pub profile: Option<TuningProfile>,
    pub auto_apply: AutoApplySettings,
    /// True after `ResetToStock` while `profile` is kept; prevents sign-in auto-apply across
    /// reboots until a Daily profile is explicitly applied again.
    #[serde(default)]
    pub paused: bool,
    /// `paused` was set by a counted driver reset instead of by the user.
    #[serde(default)]
    pub paused_by_reset: bool,
}

impl Default for DailyStore {
    fn default() -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            profile: None,
            auto_apply: AutoApplySettings::default(),
            paused: false,
            paused_by_reset: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncidentKind {
    UncleanStop,
    DriverReset,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentRecord {
    pub kind: IncidentKind,
    pub recorded_at_unix_s: u64,
    /// Cumulative Daily-profile uptime (seconds) when this incident occurred.
    pub daily_uptime_s_at_event: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveDailyRun {
    pub profile_id: ProfileId,
    pub active_since_unix_s: u64,
    pub last_accounted_unix_s: u64,
    pub clean_shutdown: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedSafeMode {
    pub reason: SafeModeReason,
    pub profile: Option<ProfileId>,
    pub entered_at_unix_s: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunJournal {
    pub schema_version: u32,
    pub active_run: Option<ActiveDailyRun>,
    pub incidents: Vec<IncidentRecord>,
    /// Cumulative Daily-profile uptime in seconds across boots.
    pub total_daily_uptime_s: u64,
    /// Continuous crash-free Daily-profile uptime in seconds (resets counters at 8 h).
    pub clean_streak_daily_s: u64,
    pub safe_mode: Option<PersistedSafeMode>,
    /// Track record: crash totals per Daily profile, kept across Safe Mode
    /// and the 24 h window. Added 2026-12-11; older journals load with an empty list.
    #[serde(default)]
    pub track: Vec<TrackEntry>,
}

/// One Daily profile's crash totals, tied to its exact settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackEntry {
    /// `millivolt_shared::tuning_fingerprint` of the profile when the entry started.
    pub fingerprint: String,
    pub totals: millivolt_shared::DailyIncidentTotals,
}

impl Default for RunJournal {
    fn default() -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            active_run: None,
            incidents: Vec::new(),
            total_daily_uptime_s: 0,
            clean_streak_daily_s: 0,
            safe_mode: None,
            track: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyingLock {
    pub schema_version: u32,
    pub profile_id: ProfileId,
    pub started_at_unix_s: u64,
}

/// The service's last known GPU tuning (`active-tuning.json`), rewritten on every change. A service
/// restart within the same boot (an update, a reinstall, failure recovery) restores it after
/// confirming it against a read-only `status` read-back; the first start after boot resets it to
/// Stock, because every boot starts at stock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActiveTuningRecord {
    pub schema_version: u32,
    pub active_tuning: ActiveTuningState,
    /// What the tuner applied (its `--out-tuning-file` export), used to confirm the read-back.
    pub applied_tuning: Option<TuningDocument>,
    /// The Session profile behind `SessionActive`, reported in `GetState`.
    #[serde(default)]
    pub session_profile: Option<TuningProfile>,
}

/// Signals the benchmark engine reads through `GetState` (`system-events.json`): whether
/// Windows shut down cleanly before this boot and when the last display-driver reset happened.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemEventsRecord {
    pub schema_version: u32,
    /// Set to `false` at every service start and to `true` only on a Windows shutdown
    /// (`SERVICE_CONTROL_PRESHUTDOWN` / `SHUTDOWN`), never on a plain service stop.
    pub shutdown_clean: bool,
    /// `shutdown_clean` as read at the first service start of this boot.
    pub previous_boot_clean: Option<bool>,
    /// Event Log time of the last display-driver reset, in any tuning mode.
    pub last_driver_reset_unix_s: Option<u64>,
}

/// Manages files inside `<storage_root>\state\`.
#[derive(Clone, Debug)]
pub struct StateStorage {
    state_dir: PathBuf,
}

impl StateStorage {
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        Self {
            state_dir: state_dir.into(),
        }
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    pub fn daily_path(&self) -> PathBuf {
        self.state_dir.join("daily.json")
    }

    pub fn journal_path(&self) -> PathBuf {
        self.state_dir.join("journal.json")
    }

    pub fn active_tuning_path(&self) -> PathBuf {
        self.state_dir.join("active-tuning.json")
    }

    pub fn system_events_path(&self) -> PathBuf {
        self.state_dir.join("system-events.json")
    }

    /// `system-events.json`; a missing, unreadable or newer-schema file reads as `None`
    /// (the signals are then unknown, which the benchmark engine treats conservatively).
    pub fn load_system_events(&self) -> Option<SystemEventsRecord> {
        let raw = std::fs::read_to_string(self.system_events_path()).ok()?;
        let record: SystemEventsRecord = serde_json::from_str(&raw).ok()?;
        (record.schema_version == STATE_SCHEMA_VERSION).then_some(record)
    }

    pub fn save_system_events(&self, record: &SystemEventsRecord) -> Result<(), ServiceError> {
        self.write_json_atomic(&self.system_events_path(), record)
    }

    pub fn applying_lock_path(&self) -> PathBuf {
        self.state_dir.join("applying.lock")
    }

    pub fn reference_curve_path(&self, gpu: GpuSelector) -> PathBuf {
        let GpuSelector::Index(idx) = gpu;
        self.state_dir
            .join(format!("reference-curve.gpu{idx}.json"))
    }

    pub fn load_daily(&self) -> Result<DailyStore, ServiceError> {
        let path = self.daily_path();
        if !path.exists() {
            return Ok(DailyStore::default());
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| ServiceError::Persistence {
            message: format!("failed to read '{}': {e}", path.display()),
        })?;
        let store: DailyStore =
            serde_json::from_str(&raw).map_err(|e| ServiceError::Persistence {
                message: format!("failed to parse '{}': {e}", path.display()),
            })?;
        if store.schema_version != STATE_SCHEMA_VERSION {
            return Err(ServiceError::Persistence {
                message: format!(
                    "unsupported daily.json schema_version {} (expected {})",
                    store.schema_version, STATE_SCHEMA_VERSION
                ),
            });
        }
        Ok(store)
    }

    pub fn save_daily(&self, store: &DailyStore) -> Result<(), ServiceError> {
        self.write_json_atomic(&self.daily_path(), store)
    }

    pub fn load_journal(&self) -> Result<RunJournal, ServiceError> {
        let path = self.journal_path();
        if !path.exists() {
            return Ok(RunJournal::default());
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| ServiceError::Persistence {
            message: format!("failed to read '{}': {e}", path.display()),
        })?;
        let journal: RunJournal =
            serde_json::from_str(&raw).map_err(|e| ServiceError::Persistence {
                message: format!("failed to parse '{}': {e}", path.display()),
            })?;
        if journal.schema_version != STATE_SCHEMA_VERSION {
            return Err(ServiceError::Persistence {
                message: format!(
                    "unsupported journal.json schema_version {} (expected {})",
                    journal.schema_version, STATE_SCHEMA_VERSION
                ),
            });
        }
        Ok(journal)
    }

    pub fn save_journal(&self, journal: &RunJournal) -> Result<(), ServiceError> {
        self.write_json_atomic(&self.journal_path(), journal)
    }

    /// `Ok(None)` when no record exists yet.
    pub fn load_active_tuning(&self) -> Result<Option<ActiveTuningRecord>, ServiceError> {
        let path = self.active_tuning_path();
        if !path.exists() {
            return Ok(None);
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| ServiceError::Persistence {
            message: format!("failed to read '{}': {e}", path.display()),
        })?;
        let record: ActiveTuningRecord =
            serde_json::from_str(&raw).map_err(|e| ServiceError::Persistence {
                message: format!("failed to parse '{}': {e}", path.display()),
            })?;
        if record.schema_version != STATE_SCHEMA_VERSION {
            return Err(ServiceError::Persistence {
                message: format!(
                    "unsupported active-tuning.json schema_version {} (expected {})",
                    record.schema_version, STATE_SCHEMA_VERSION
                ),
            });
        }
        Ok(Some(record))
    }

    pub fn save_active_tuning(&self, record: &ActiveTuningRecord) -> Result<(), ServiceError> {
        self.write_json_atomic(&self.active_tuning_path(), record)
    }

    pub fn read_applying_lock(&self) -> Result<Option<ApplyingLock>, ServiceError> {
        let path = self.applying_lock_path();
        if !path.exists() {
            return Ok(None);
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| ServiceError::Persistence {
            message: format!("failed to read '{}': {e}", path.display()),
        })?;
        let lock: ApplyingLock =
            serde_json::from_str(&raw).map_err(|e| ServiceError::Persistence {
                message: format!("failed to parse '{}': {e}", path.display()),
            })?;
        Ok(Some(lock))
    }

    pub fn write_applying_lock(&self, lock: &ApplyingLock) -> Result<(), ServiceError> {
        self.write_json_atomic(&self.applying_lock_path(), lock)
    }

    pub fn remove_applying_lock(&self) -> Result<(), ServiceError> {
        let path = self.applying_lock_path();
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| ServiceError::Persistence {
                message: format!("failed to remove '{}': {e}", path.display()),
            })?;
        }
        Ok(())
    }

    pub fn load_reference_curve(
        &self,
        gpu: GpuSelector,
    ) -> Result<Option<ReferenceCurveDocument>, ServiceError> {
        let path = self.reference_curve_path(gpu);
        if !path.exists() {
            return Ok(None);
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| ServiceError::Persistence {
            message: format!("failed to read '{}': {e}", path.display()),
        })?;
        let doc = serde_json::from_str(&raw).map_err(|e| ServiceError::Persistence {
            message: format!("failed to parse '{}': {e}", path.display()),
        })?;
        Ok(Some(doc))
    }

    pub fn save_reference_curve(
        &self,
        gpu: GpuSelector,
        curve: &ReferenceCurveDocument,
    ) -> Result<(), ServiceError> {
        self.write_json_atomic(&self.reference_curve_path(gpu), curve)
    }

    fn write_json_atomic<T: Serialize>(&self, path: &Path, value: &T) -> Result<(), ServiceError> {
        std::fs::create_dir_all(&self.state_dir).map_err(|e| ServiceError::Persistence {
            message: format!(
                "failed to create state dir '{}': {e}",
                self.state_dir.display()
            ),
        })?;
        let tmp_name = format!(
            "{}.tmp.{}",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("state"),
            std::process::id()
        );
        let tmp_path = self.state_dir.join(tmp_name);
        let data = serde_json::to_vec_pretty(value).map_err(|e| ServiceError::Persistence {
            message: format!("failed to serialize state JSON: {e}"),
        })?;
        std::fs::write(&tmp_path, data).map_err(|e| ServiceError::Persistence {
            message: format!("failed to write temp state '{}': {e}", tmp_path.display()),
        })?;
        if let Err(e) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(ServiceError::Persistence {
                message: format!(
                    "failed to atomically replace '{}' with '{}': {e}",
                    path.display(),
                    tmp_path.display()
                ),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_state_dir() -> PathBuf {
        let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("mv_storage_test_{}_{}", std::process::id(), seq))
    }

    #[test]
    fn round_trips_daily_and_journal_and_rejects_unknown_schema() {
        let dir = temp_state_dir();
        let storage = StateStorage::new(&dir);

        let daily = DailyStore::default();
        storage.save_daily(&daily).unwrap();
        assert_eq!(storage.load_daily().unwrap(), daily);

        let journal = RunJournal::default();
        storage.save_journal(&journal).unwrap();
        assert_eq!(storage.load_journal().unwrap(), journal);

        // Corrupt schema_version to future version 99 -> must reject cleanly.
        std::fs::write(
            storage.journal_path(),
            r#"{"schema_version":99,"active_run":null,"incidents":[],"total_daily_uptime_s":0,"clean_streak_daily_s":0,"safe_mode":null}"#,
        )
        .unwrap();
        assert!(matches!(
            storage.load_journal(),
            Err(ServiceError::Persistence { .. })
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

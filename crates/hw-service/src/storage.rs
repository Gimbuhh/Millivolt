//! Versioned state persistence in `%ProgramData%\Millivolt\state\` (every file carries a `schema_version`).
//!
//! Saves are atomic (temp file + rename) and flushed to disk.

use std::path::{Path, PathBuf};

use millivolt_shared::{
    ActiveTuningState, AutoApplySettings, FileRecovery, GpuSelector, Loaded, ProfileId,
    ReferenceCurveDocument, SafeModeReason, ServiceError, StateFile, TuningDocument, TuningProfile,
    parse_versioned,
};
use serde::de::DeserializeOwned;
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
    /// State files that were restored or lost, until the user dismisses it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_recovery: Vec<FileRecovery>,
}

impl Default for DailyStore {
    fn default() -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            profile: None,
            auto_apply: AutoApplySettings::default(),
            paused: false,
            paused_by_reset: false,
            file_recovery: Vec::new(),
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
    /// Monotonic tuning change counter persisted across restarts.
    #[serde(default)]
    pub tuning_revision: u64,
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

/// Manages files inside `<storage_root>\state\`. Saves are flushed to disk, and every file but
/// two has a second copy (see [`StateFile`]):
///
/// * `applying.lock`: a damaged one already says all it can, that an apply was interrupted.
/// * `system-events.json`: an older copy could claim a clean shutdown that never happened.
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

    fn file<T: DeserializeOwned>(&self, name: &str) -> StateFile<T> {
        StateFile::new(self.state_dir.join(name), |raw| {
            parse_versioned(raw, STATE_SCHEMA_VERSION)
        })
    }

    fn daily(&self) -> StateFile<DailyStore> {
        self.file("daily.json")
    }

    fn journal(&self) -> StateFile<RunJournal> {
        self.file("journal.json")
    }

    fn active_tuning(&self) -> StateFile<ActiveTuningRecord> {
        self.file("active-tuning.json")
    }

    fn system_events(&self) -> StateFile<SystemEventsRecord> {
        self.file("system-events.json").without_copy()
    }

    fn applying_lock(&self) -> StateFile<ApplyingLock> {
        self.file("applying.lock").without_copy()
    }

    fn reference_curve(&self, gpu: GpuSelector) -> StateFile<ReferenceCurveDocument> {
        let GpuSelector::Index(idx) = gpu;
        self.file(&format!("reference-curve.gpu{idx}.json"))
    }

    /// `system-events.json`; a missing, unreadable or newer-schema file reads as `None`
    /// (the signals are then unknown, which the benchmark engine treats conservatively).
    pub fn load_system_events(&self) -> Option<SystemEventsRecord> {
        self.system_events().load().into_value()
    }

    pub fn save_system_events(&self, record: &SystemEventsRecord) -> Result<(), ServiceError> {
        save(&self.system_events(), record)
    }

    pub fn load_daily(&self) -> Loaded<DailyStore> {
        self.daily().load()
    }

    pub fn save_daily(&self, store: &DailyStore) -> Result<(), ServiceError> {
        save(&self.daily(), store)
    }

    pub fn load_journal(&self) -> Loaded<RunJournal> {
        self.journal().load()
    }

    pub fn save_journal(&self, journal: &RunJournal) -> Result<(), ServiceError> {
        save(&self.journal(), journal)
    }

    pub fn load_active_tuning(&self) -> Loaded<ActiveTuningRecord> {
        self.active_tuning().load()
    }

    pub fn save_active_tuning(&self, record: &ActiveTuningRecord) -> Result<(), ServiceError> {
        save(&self.active_tuning(), record)
    }

    pub fn load_applying_lock(&self) -> Loaded<ApplyingLock> {
        self.applying_lock().load()
    }

    pub fn write_applying_lock(&self, lock: &ApplyingLock) -> Result<(), ServiceError> {
        save(&self.applying_lock(), lock)
    }

    pub fn remove_applying_lock(&self) -> Result<(), ServiceError> {
        self.applying_lock()
            .remove()
            .map_err(|e| ServiceError::Persistence {
                message: format!("failed to remove applying.lock: {e}"),
            })
    }

    pub fn load_reference_curve(&self, gpu: GpuSelector) -> Loaded<ReferenceCurveDocument> {
        self.reference_curve(gpu).load()
    }

    pub fn save_reference_curve(
        &self,
        gpu: GpuSelector,
        curve: &ReferenceCurveDocument,
    ) -> Result<(), ServiceError> {
        save(&self.reference_curve(gpu), curve)
    }
}

fn save<T: Serialize>(file: &StateFile<T>, value: &T) -> Result<(), ServiceError> {
    let data = serde_json::to_vec_pretty(value).map_err(|e| ServiceError::Persistence {
        message: format!("failed to serialize state JSON: {e}"),
    })?;
    file.save(&data).map_err(|e| ServiceError::Persistence {
        message: format!("failed to save a state file: {e}"),
    })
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
    fn round_trips_daily_and_journal_and_keeps_a_newer_file() {
        let dir = temp_state_dir();
        let storage = StateStorage::new(&dir);

        let daily = DailyStore::default();
        storage.save_daily(&daily).unwrap();
        assert_eq!(storage.load_daily(), Loaded::Current(daily));

        let journal = RunJournal::default();
        storage.save_journal(&journal).unwrap();
        assert_eq!(storage.load_journal(), Loaded::Current(journal.clone()));

        // A journal from a newer version is kept, and the copy takes its place.
        let newer = r#"{"schema_version":99}"#;
        std::fs::write(dir.join("journal.json"), newer).unwrap();
        assert!(matches!(storage.load_journal(), Loaded::Restored(j, _) if j == journal));
        assert_eq!(
            std::fs::read_to_string(dir.join("journal.json.newer-version-1")).unwrap(),
            newer
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

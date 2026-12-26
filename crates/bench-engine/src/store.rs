//! Benchmark files under `%LOCALAPPDATA%\Millivolt\benchmarks\` (owned by the desktop
//! backend). Every write is flushed to disk and atomic (temp file + rename), so a crash or
//! power loss never leaves a half-written file:
//!
//! * `queue.json` — the running/paused queue: plan, position, prior tuning, the run in flight.
//! * `sessions\<id>\session.json` — results (only committed runs).
//! * `sessions\<id>\runs\<run_id>.json` — raw frames + 4 Hz telemetry of a committed run.
//! * `stress\<id>.json` — one stress test, `Running` while it runs.
//! * `auto-tune-history\<id>.json` — one completed Auto-tune run with verified results.

use std::path::{Path, PathBuf};

use millivolt_shared::{
    BENCH_SCHEMA_VERSION, BenchSession, PriorTuning, RestoreStatus, RunSamples, StressRecord,
    StressStatus,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("i/o error on '{path}': {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid benchmark file '{path}': {message}")]
    Invalid { path: String, message: String },
    #[error("invalid benchmark id '{0}'")]
    InvalidId(String),
}

/// One entry of the run plan (round-robin passes, Stock first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedRun {
    /// Index into `BenchSession::results`.
    pub profile_index: usize,
    /// 1-based run number of that profile.
    pub run_number: u32,
}

/// The run being measured, written *before* measuring so an interruption is detected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InFlightRun {
    pub plan_index: usize,
    pub run_id: String,
    /// When the profile was applied for this run.
    pub started_unix_s: u64,
    /// Boot time of the Windows session that measured it (detects a reboot).
    pub boot_time_unix_s: u64,
    /// Service `last_driver_reset_unix_s` captured right before applying the run's profile.
    #[serde(default)]
    pub baseline_driver_reset_unix_s: Option<u64>,
}

/// `queue.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueueFile {
    pub schema_version: u32,
    pub session_id: String,
    pub plan: Vec<PlannedRun>,
    /// Next plan entry to run.
    pub cursor: usize,
    pub prior: PriorTuning,
    pub prior_boot_time_unix_s: u64,
    #[serde(default)]
    pub in_flight: Option<InFlightRun>,
    /// Service tuning revision captured before the queue started or resumed.
    #[serde(default)]
    pub prior_revision: Option<u64>,
    /// Last service tuning revision returned by this queue's own apply/reset.
    /// Absent on legacy queues written before ownership tracking.
    #[serde(default)]
    pub last_owned_revision: Option<u64>,
    /// True once another tuning action intervened and superseded this queue's cleanup.
    #[serde(default)]
    pub ownership_lost: bool,
    /// Durable restoration state, tracked separately from benchmark results.
    #[serde(default)]
    pub restore_status: RestoreStatus,
}

impl QueueFile {
    /// Validate queue invariants against its session before applying or restoring any GPU profile.
    pub fn validate_against(&self, session: &BenchSession) -> Result<(), String> {
        if self.session_id != session.id {
            return Err(format!(
                "queue session_id '{}' does not match session '{}'",
                self.session_id, session.id
            ));
        }
        if self.plan.is_empty() {
            return Err("saved benchmark queue has an empty run plan".into());
        }
        if self.cursor > self.plan.len() {
            return Err(format!(
                "saved benchmark queue cursor {} exceeds plan length {}",
                self.cursor,
                self.plan.len()
            ));
        }
        if session.results.is_empty() {
            return Err("saved benchmark session has no profiles".into());
        }
        for (i, entry) in self.plan.iter().enumerate() {
            if entry.profile_index >= session.results.len() {
                return Err(format!(
                    "saved benchmark queue plan entry {i} references missing profile index {}",
                    entry.profile_index
                ));
            }
            if entry.run_number == 0 {
                return Err(format!(
                    "saved benchmark queue plan entry {i} has invalid run number 0"
                ));
            }
        }
        if let Some(ref f) = self.in_flight {
            if f.plan_index >= self.plan.len() {
                return Err(format!(
                    "saved benchmark queue in-flight index {} exceeds plan length {}",
                    f.plan_index,
                    self.plan.len()
                ));
            }
            if validate_id(&f.run_id).is_err() {
                return Err(format!(
                    "saved benchmark queue in-flight run_id '{}' is invalid",
                    f.run_id
                ));
            }
        }
        Ok(())
    }
}

/// One completed Auto-tune run archived under `benchmarks\auto-tune-history\<id>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutoTuneRecord {
    #[serde(default)]
    pub context: Option<millivolt_shared::MeasurementContext>,
    /// The Millivolt version that recorded it, for reading only (comparisons go by `context`).
    /// Absent on records from before v1.2.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    pub schema_version: u32,
    pub id: String,
    pub created_unix_s: u64,
    pub gpu_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<u32>,
    pub stock: crate::auto_tune::Score,
    pub results: Vec<crate::auto_tune::Recommendation>,
}

/// File-backed benchmark storage.
#[derive(Clone, Debug)]
pub struct BenchStore {
    root: PathBuf,
}

impl BenchStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn queue_path(&self) -> PathBuf {
        self.root.join("queue.json")
    }

    fn sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    fn session_dir(&self, id: &str) -> Result<PathBuf, StoreError> {
        validate_id(id)?;
        Ok(self.sessions_dir().join(id))
    }

    pub fn load_queue(&self) -> Result<Option<QueueFile>, StoreError> {
        let path = self.queue_path();
        if !path.exists() {
            return Ok(None);
        }
        let queue: QueueFile = read_json(&path)?;
        check_schema(&path, queue.schema_version)?;
        validate_id(&queue.session_id)?;
        Ok(Some(queue))
    }

    pub fn save_queue(&self, queue: &QueueFile) -> Result<(), StoreError> {
        write_json_atomic(&self.queue_path(), queue)
    }

    pub fn clear_queue(&self) -> Result<(), StoreError> {
        let path = self.queue_path();
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_err(&path, source)),
        }
    }

    /// Preserve a damaged or invalid `queue.json` by moving it aside instead of deleting it.
    pub fn quarantine_queue(&self) -> Result<Option<PathBuf>, StoreError> {
        let path = self.queue_path();
        if !path.exists() {
            return Ok(None);
        }
        let mut dest = self.root.join("queue.json.corrupt");
        if dest.exists() {
            for n in 2..1000 {
                let candidate = self.root.join(format!("queue.json.corrupt-{n}"));
                if !candidate.exists() {
                    dest = candidate;
                    break;
                }
            }
        }
        std::fs::rename(&path, &dest).map_err(|source| io_err(&path, source))?;
        Ok(Some(dest))
    }

    pub fn load_session(&self, id: &str) -> Result<BenchSession, StoreError> {
        let path = self.session_dir(id)?.join("session.json");
        let mut session: BenchSession = read_json(&path)?;
        check_schema(&path, session.schema_version)?;
        if crate::analysis::incompatible_game(&session, None) {
            crate::analysis::analyze_session(&mut session);
        }
        Ok(session)
    }

    pub fn save_session(&self, session: &BenchSession) -> Result<(), StoreError> {
        let path = self.session_dir(&session.id)?.join("session.json");
        write_json_atomic(&path, session)
    }

    pub fn save_run_samples(&self, session_id: &str, run: &RunSamples) -> Result<(), StoreError> {
        validate_id(&run.run_id)?;
        let path = self
            .session_dir(session_id)?
            .join("runs")
            .join(format!("{}.json", run.run_id));
        // Per-frame samples are written compactly: a third smaller than indented JSON, and
        // read back the same way.
        write_json_compact(&path, run)
    }

    pub fn load_run_samples(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<RunSamples, StoreError> {
        validate_id(run_id)?;
        let path = self
            .session_dir(session_id)?
            .join("runs")
            .join(format!("{run_id}.json"));
        let run: RunSamples = read_json(&path)?;
        check_schema(&path, run.schema_version)?;
        Ok(run)
    }

    /// All readable sessions, newest first (unreadable ones are skipped).
    pub fn list_sessions(&self) -> Vec<BenchSession> {
        let Ok(entries) = std::fs::read_dir(self.sessions_dir()) else {
            return Vec::new();
        };
        let mut sessions: Vec<BenchSession> = entries
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter_map(|id| self.load_session(&id).ok())
            .collect();
        sessions.sort_by(|a, b| {
            b.created_unix_s
                .cmp(&a.created_unix_s)
                .then_with(|| b.id.cmp(&a.id))
        });
        sessions
    }

    fn stress_path(&self, id: &str) -> Result<PathBuf, StoreError> {
        validate_id(id)?;
        Ok(self.root.join("stress").join(format!("{id}.json")))
    }

    pub fn load_stress(&self, id: &str) -> Result<StressRecord, StoreError> {
        let path = self.stress_path(id)?;
        let mut record: StressRecord = read_json(&path)?;
        check_schema(&path, record.schema_version)?;
        if record.status == millivolt_shared::StressStatus::Passed && !record.full_pass() {
            record.status = millivolt_shared::StressStatus::Interrupted {
                detail: Some(
                    "This older result has too little evidence for a pass. Run the test again."
                        .into(),
                ),
            };
        }
        Ok(record)
    }

    pub fn save_stress(&self, record: &StressRecord) -> Result<(), StoreError> {
        write_json_atomic(&self.stress_path(&record.id)?, record)
    }

    pub fn delete_stress(&self, id: &str) -> Result<(), StoreError> {
        let path = self.stress_path(id)?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_err(&path, source)),
        }
    }

    /// All readable stress tests, newest first (unreadable ones are skipped).
    pub fn list_stress(&self) -> Vec<StressRecord> {
        let Ok(entries) = std::fs::read_dir(self.root.join("stress")) else {
            return Vec::new();
        };
        let mut records: Vec<StressRecord> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_string();
                let id = name.strip_suffix(".json")?.to_string();
                self.load_stress(&id).ok()
            })
            .collect();
        records.sort_by(|a, b| {
            b.created_unix_s
                .cmp(&a.created_unix_s)
                .then_with(|| b.id.cmp(&a.id))
        });
        records
    }

    /// A stress test still marked `Running` (Millivolt closed or Windows restarted during it).
    pub fn running_stress(&self) -> Option<StressRecord> {
        self.list_stress()
            .into_iter()
            .find(|r| r.status == StressStatus::Running)
    }

    /// A stress test that is still `Running` or whose restoration is still `Pending`.
    pub fn stress_needing_recovery(&self) -> Option<StressRecord> {
        self.list_stress().into_iter().find(|r| {
            r.status == StressStatus::Running || r.restore_status == RestoreStatus::Pending
        })
    }

    /// Deletes a session and its raw data.
    pub fn delete_session(&self, id: &str) -> Result<(), StoreError> {
        let dir = self.session_dir(id)?;
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_err(&dir, source)),
        }
    }

    fn auto_tune_history_path(&self, id: &str) -> Result<PathBuf, StoreError> {
        validate_id(id)?;
        Ok(self
            .root
            .join("auto-tune-history")
            .join(format!("{id}.json")))
    }

    pub fn load_auto_tune_record(&self, id: &str) -> Result<AutoTuneRecord, StoreError> {
        let path = self.auto_tune_history_path(id)?;
        let record: AutoTuneRecord = read_json(&path)?;
        check_schema(&path, record.schema_version)?;
        validate_id(&record.id)?;
        Ok(record)
    }

    pub fn save_auto_tune_record(&self, record: &AutoTuneRecord) -> Result<(), StoreError> {
        write_json_atomic(&self.auto_tune_history_path(&record.id)?, record)
    }

    pub fn delete_auto_tune_record(&self, id: &str) -> Result<(), StoreError> {
        let path = self.auto_tune_history_path(id)?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_err(&path, source)),
        }
    }

    /// All readable Auto-tune archive records, newest first (unreadable ones are skipped).
    pub fn list_auto_tune_records(&self) -> Vec<AutoTuneRecord> {
        let Ok(entries) = std::fs::read_dir(self.root.join("auto-tune-history")) else {
            return Vec::new();
        };
        let mut records: Vec<AutoTuneRecord> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_string();
                let id = name.strip_suffix(".json")?.to_string();
                self.load_auto_tune_record(&id).ok()
            })
            .collect();
        records.sort_by(|a, b| {
            b.created_unix_s
                .cmp(&a.created_unix_s)
                .then_with(|| b.id.cmp(&a.id))
        });
        records
    }
}

/// Session and run ids are generated by the engine: `[a-z0-9-]{1,64}` (no path tricks).
pub fn validate_id(id: &str) -> Result<(), StoreError> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(StoreError::InvalidId(id.to_string()))
    }
}

fn check_schema(path: &Path, version: u32) -> Result<(), StoreError> {
    if version == BENCH_SCHEMA_VERSION {
        Ok(())
    } else {
        Err(StoreError::Invalid {
            path: path.display().to_string(),
            message: format!(
                "unsupported schema_version {version} (expected {BENCH_SCHEMA_VERSION})"
            ),
        })
    }
}

pub(crate) fn io_err(path: &Path, source: std::io::Error) -> StoreError {
    StoreError::Io {
        path: path.display().to_string(),
        source,
    }
}

pub(crate) fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, StoreError> {
    let raw = std::fs::read(path).map_err(|e| io_err(path, e))?;
    serde_json::from_slice(&raw).map_err(|e| StoreError::Invalid {
        path: path.display().to_string(),
        message: e.to_string(),
    })
}

pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    write(path, serde_json::to_vec_pretty(value))
}

/// One line, for large sample files.
fn write_json_compact<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    write(path, serde_json::to_vec(value))
}

fn write(path: &Path, json: serde_json::Result<Vec<u8>>) -> Result<(), StoreError> {
    let data = json.map_err(|e| StoreError::Invalid {
        path: path.display().to_string(),
        message: e.to_string(),
    })?;
    millivolt_shared::atomic_write_bytes(path, &data, true).map_err(|e| io_err(path, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_cannot_escape_the_benchmarks_folder() {
        assert!(validate_id("bench-20261210-120000").is_ok());
        for bad in ["", "..", "a/b", "a\\b", "C:", "UPPER", &"x".repeat(65)] {
            assert!(validate_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn queue_round_trips_and_clears() {
        let dir = std::env::temp_dir().join(format!("mv-bench-store-{}", std::process::id()));
        let store = BenchStore::new(&dir);
        assert!(store.load_queue().unwrap().is_none());
        let q = QueueFile {
            schema_version: BENCH_SCHEMA_VERSION,
            session_id: "bench-1".into(),
            plan: vec![PlannedRun {
                profile_index: 0,
                run_number: 1,
            }],
            cursor: 0,
            prior: PriorTuning::Stock,
            prior_boot_time_unix_s: 42,
            in_flight: None,
            prior_revision: Some(1),
            last_owned_revision: Some(2),
            ownership_lost: false,
            restore_status: RestoreStatus::None,
        };
        store.save_queue(&q).unwrap();
        assert_eq!(store.load_queue().unwrap(), Some(q));
        store.clear_queue().unwrap();
        assert!(store.load_queue().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_tune_records_round_trip_sort_newest_first_and_delete() {
        let dir = std::env::temp_dir().join(format!("mv-tune-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = BenchStore::new(&dir);
        assert!(store.list_auto_tune_records().is_empty());

        let rec = |id: &str, created_unix_s: u64, fps: f64| AutoTuneRecord {
            app_version: None,
            context: None,
            schema_version: BENCH_SCHEMA_VERSION,
            id: id.into(),
            created_unix_s,
            gpu_name: "NVIDIA GeForce RTX 5070 Ti".into(),
            duration_s: Some(2520),
            stock: crate::auto_tune::Score::new(564.0, 298.0),
            results: vec![crate::auto_tune::Recommendation {
                goals: vec![crate::auto_tune::Goal::Balanced],
                profile: crate::stock_profile(),
                measured: crate::auto_tune::Score::new(fps, 258.0),
            }],
        };
        let older = rec("tune-100", 100, 585.0);
        let newer = rec("tune-200", 200, 590.0);
        store.save_auto_tune_record(&older).unwrap();
        store.save_auto_tune_record(&newer).unwrap();
        // Corrupt file in the folder is skipped cleanly.
        std::fs::write(dir.join("auto-tune-history").join("broken.json"), b"{").unwrap();

        let list = store.list_auto_tune_records();
        assert_eq!(list, vec![newer, older.clone()]);
        assert_eq!(store.load_auto_tune_record("tune-100").unwrap(), older);
        assert!(store.load_auto_tune_record("../escape").is_err());

        store.delete_auto_tune_record("tune-200").unwrap();
        assert_eq!(store.list_auto_tune_records(), vec![older]);
        store.delete_auto_tune_record("tune-200").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_samples_are_written_compactly_and_older_indented_files_still_load() {
        let dir = std::env::temp_dir().join(format!("mv-run-samples-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = BenchStore::new(&dir);
        let run = RunSamples {
            schema_version: BENCH_SCHEMA_VERSION,
            run_id: "p0-r1-1".into(),
            frames: (0..50)
                .map(|i| millivolt_shared::FrameSample {
                    t_ms: f64::from(i) * 16.5,
                    frametime_ms: 16.5,
                })
                .collect(),
            telemetry: vec![millivolt_shared::BenchTelemetrySample {
                gpu_w: Some(250.0),
                ..Default::default()
            }],
        };
        store.save_run_samples("bench-1", &run).unwrap();
        let path = dir
            .join("sessions")
            .join("bench-1")
            .join("runs")
            .join("p0-r1-1.json");
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.contains('\n') && !written.contains(": "));
        assert_eq!(store.load_run_samples("bench-1", "p0-r1-1").unwrap(), run);

        std::fs::write(&path, serde_json::to_vec_pretty(&run).unwrap()).unwrap();
        assert_eq!(store.load_run_samples("bench-1", "p0-r1-1").unwrap(), run);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

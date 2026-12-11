//! Track record, gaming half: how long each everyday (Daily)
//! profile has been active while a game was tracked. `hw-service` keeps the other half, the
//! crashes and driver resets it saw meanwhile (`ServiceState::daily_incidents`), because it sees
//! them even while the app is closed.
//!
//! Event-driven: the hub reports every telemetry snapshot it already produces, and the tracker
//! only acts on changes (a game starts or stops, the Daily profile changes) plus a checkpoint
//! every few minutes of play, so a crash loses at most that much. Stored in
//! `%LOCALAPPDATA%\Millivolt\track-record.json`.

use std::path::{Path, PathBuf};

use millivolt_shared::{DailyIncidentTotals, ProfileId, TuningProfile, tuning_fingerprint};
use serde::{Deserialize, Serialize};
use tracing::warn;

pub const TRACK_SCHEMA_VERSION: u32 = 1;
/// File name under `%LOCALAPPDATA%\Millivolt\`.
pub const TRACK_RECORD_FILE: &str = "track-record.json";
/// An open gaming stretch is saved this often, so a crash or power loss loses little.
pub const CHECKPOINT_MS: u64 = 5 * 60_000;
/// Records kept for earlier everyday profiles (newest first).
const MAX_ENTRIES: usize = 16;

/// One everyday profile's gaming time, tied to its exact settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamingEntry {
    pub profile_id: ProfileId,
    /// `tuning_fingerprint` of the profile; changed settings start a new entry.
    pub fingerprint: String,
    /// First time a game was played with it.
    pub since_unix_s: u64,
    pub gaming_ms: u64,
    /// Separate gaming stretches (a game started while the profile was active).
    pub sessions: u32,
}

/// `track-record.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamingFile {
    pub schema_version: u32,
    pub profiles: Vec<GamingEntry>,
}

impl Default for GamingFile {
    fn default() -> Self {
        Self {
            schema_version: TRACK_SCHEMA_VERSION,
            profiles: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
struct OpenStretch {
    profile_id: ProfileId,
    fingerprint: String,
    /// Time up to which the stretch has been added to `gaming_ms`.
    accounted_ms: u64,
    /// The game stopped delivering frames (hung, or minimized and not presenting): the
    /// stretch stays open but doesn't grow until frames come back.
    stalled: bool,
}

/// Gaming time of one profile, as the UI shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GamingTotals {
    pub since_unix_s: u64,
    pub gaming_ms: u64,
    pub sessions: u32,
    /// A game is being played with it right now.
    pub playing: bool,
}

/// The everyday profile's track record as the UI shows it: gaming time (desktop) plus the
/// crashes and driver resets `hw-service` saw while the profile was active.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackRecordView {
    pub profile: TuningProfile,
    pub gaming_ms: u64,
    pub sessions: u32,
    pub playing: bool,
    /// Earliest of the two halves' start times; `None` if neither has started.
    pub since_unix_s: Option<u64>,
    /// `None` when the service hasn't reported totals (older service, or not connected yet).
    pub unclean_stops: Option<u32>,
    pub driver_resets: Option<u32>,
    pub last_incident_unix_s: Option<u64>,
}

impl TrackRecordView {
    pub fn combine(
        profile: TuningProfile,
        gaming: Option<GamingTotals>,
        incidents: Option<DailyIncidentTotals>,
    ) -> Self {
        let since = [
            gaming.as_ref().map(|g| g.since_unix_s),
            incidents.as_ref().map(|i| i.since_unix_s),
        ]
        .into_iter()
        .flatten()
        .min();
        Self {
            profile,
            gaming_ms: gaming.as_ref().map_or(0, |g| g.gaming_ms),
            sessions: gaming.as_ref().map_or(0, |g| g.sessions),
            playing: gaming.as_ref().is_some_and(|g| g.playing),
            since_unix_s: since,
            unclean_stops: incidents.as_ref().map(|i| i.unclean_stops),
            driver_resets: incidents.as_ref().map(|i| i.driver_resets),
            last_incident_unix_s: incidents.and_then(|i| i.last_incident_unix_s),
        }
    }

    /// Crashes plus driver resets, when the service reported them.
    pub fn incidents(&self) -> Option<u32> {
        Some(self.unclean_stops? + self.driver_resets?)
    }
}

pub struct GamingTracker {
    path: Option<PathBuf>,
    file: GamingFile,
    open: Option<OpenStretch>,
}

impl GamingTracker {
    /// Loads `path`; a missing or unreadable file starts empty (an unreadable one is logged and
    /// replaced on the next save).
    pub fn load(path: PathBuf) -> Self {
        let file = match std::fs::read(&path) {
            Ok(raw) => match serde_json::from_slice::<GamingFile>(&raw) {
                Ok(f) if f.schema_version == TRACK_SCHEMA_VERSION => f,
                Ok(f) => {
                    warn!(
                        version = f.schema_version,
                        "unsupported track-record.json; starting over"
                    );
                    GamingFile::default()
                }
                Err(e) => {
                    warn!(error = %e, "unreadable track-record.json; starting over");
                    GamingFile::default()
                }
            },
            Err(_) => GamingFile::default(),
        };
        Self {
            path: Some(path),
            file,
            open: None,
        }
    }

    /// A tracker that never touches the disk (tests).
    pub fn in_memory() -> Self {
        Self {
            path: None,
            file: GamingFile::default(),
            open: None,
        }
    }

    /// Reports the current situation: `counting` is the everyday profile while it is active and a
    /// game is tracked, otherwise `None`. `stalled`: the tracked game has stopped delivering
    /// frames, so the time doesn't count (a hung game isn't gaming).
    pub fn observe(
        &mut self,
        now_ms: u64,
        now_unix_s: u64,
        counting: Option<&TuningProfile>,
        stalled: bool,
    ) {
        let want = counting.map(|p| (p.id.clone(), tuning_fingerprint(p)));
        let same = match (&self.open, &want) {
            (Some(o), Some((id, fp))) => o.profile_id == *id && o.fingerprint == *fp,
            _ => false,
        };
        if same {
            let was_stalled = self.open.as_ref().is_some_and(|o| o.stalled);
            match (was_stalled, stalled) {
                (false, true) => {
                    // Count up to now (the stall shows 2 s after the last frame), then hold.
                    self.account(now_ms);
                    if let Some(o) = self.open.as_mut() {
                        o.stalled = true;
                    }
                    self.save();
                    return;
                }
                (true, _) => {
                    if let Some(o) = self.open.as_mut() {
                        o.accounted_ms = now_ms;
                        o.stalled = stalled;
                    }
                    return;
                }
                (false, false) => {}
            }
            if let Some(o) = self.open.as_ref()
                && now_ms.saturating_sub(o.accounted_ms) >= CHECKPOINT_MS
            {
                self.account(now_ms);
                self.save();
            }
            return;
        }
        let mut dirty = false;
        if self.open.is_some() {
            self.account(now_ms);
            self.open = None;
            dirty = true;
        }
        if let Some((profile_id, fingerprint)) = want {
            let entry = self.entry_mut(&profile_id, &fingerprint, now_unix_s);
            entry.sessions += 1;
            self.open = Some(OpenStretch {
                profile_id,
                fingerprint,
                accounted_ms: now_ms,
                stalled,
            });
            dirty = true;
        }
        if dirty {
            self.save();
        }
    }

    /// Ends an open stretch (app quitting).
    pub fn close(&mut self, now_ms: u64) {
        if self.open.is_some() {
            self.account(now_ms);
            self.open = None;
            self.save();
        }
    }

    /// Gaming time of `profile` with its current settings, including an open stretch.
    pub fn totals(&self, profile: &TuningProfile, now_ms: u64) -> Option<GamingTotals> {
        let fingerprint = tuning_fingerprint(profile);
        let entry = self
            .file
            .profiles
            .iter()
            .find(|e| e.profile_id == profile.id && e.fingerprint == fingerprint)?;
        let open = self
            .open
            .as_ref()
            .filter(|o| o.profile_id == profile.id && o.fingerprint == fingerprint);
        Some(GamingTotals {
            since_unix_s: entry.since_unix_s,
            gaming_ms: entry.gaming_ms
                + open
                    .filter(|o| !o.stalled)
                    .map_or(0, |o| now_ms.saturating_sub(o.accounted_ms)),
            sessions: entry.sessions,
            playing: open.is_some(),
        })
    }

    fn account(&mut self, now_ms: u64) {
        let Some(o) = self.open.as_mut() else {
            return;
        };
        let add = if o.stalled {
            0
        } else {
            now_ms.saturating_sub(o.accounted_ms)
        };
        o.accounted_ms = now_ms;
        let (id, fp) = (o.profile_id.clone(), o.fingerprint.clone());
        if let Some(e) = self
            .file
            .profiles
            .iter_mut()
            .find(|e| e.profile_id == id && e.fingerprint == fp)
        {
            e.gaming_ms = e.gaming_ms.saturating_add(add);
        }
    }

    /// The entry for these settings, moved to the front; changed settings replace the old one.
    fn entry_mut(
        &mut self,
        id: &ProfileId,
        fingerprint: &str,
        now_unix_s: u64,
    ) -> &mut GamingEntry {
        let entry = match self
            .file
            .profiles
            .iter()
            .position(|e| e.profile_id == *id)
            .map(|i| self.file.profiles.remove(i))
        {
            Some(e) if e.fingerprint == fingerprint => e,
            _ => GamingEntry {
                profile_id: id.clone(),
                fingerprint: fingerprint.to_string(),
                since_unix_s: now_unix_s,
                gaming_ms: 0,
                sessions: 0,
            },
        };
        self.file.profiles.insert(0, entry);
        self.file.profiles.truncate(MAX_ENTRIES);
        &mut self.file.profiles[0]
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Err(e) = write_atomic(path, &self.file) {
            warn!(error = %e, "couldn't save track-record.json");
        }
    }
}

fn write_atomic(path: &Path, file: &GamingFile) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let data = serde_json::to_vec_pretty(file).map_err(std::io::Error::other)?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{CurveSpec, GpuSelector, MemorySpec};

    fn profile(id: &str, mv: u32) -> TuningProfile {
        TuningProfile {
            id: ProfileId::new(id).unwrap(),
            name: id.into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: mv,
                mhz_at_max: None,
            },
            memory: MemorySpec::Stock,
        }
    }

    const MIN: u64 = 60_000;

    #[test]
    fn counts_only_while_a_game_runs_on_the_everyday_profile() {
        let mut t = GamingTracker::in_memory();
        let p = profile("daily", 900);
        t.observe(0, 1_000, None, false);
        assert!(t.totals(&p, 0).is_none());
        t.observe(0, 1_000, Some(&p), false);
        t.observe(30 * MIN, 1_000, Some(&p), false);
        let live = t.totals(&p, 30 * MIN).unwrap();
        assert_eq!(live.gaming_ms, 30 * MIN);
        assert!(live.playing);
        // The game closes: time stops counting.
        t.observe(30 * MIN, 1_000, None, false);
        t.observe(90 * MIN, 1_000, None, false);
        let done = t.totals(&p, 90 * MIN).unwrap();
        assert_eq!(done.gaming_ms, 30 * MIN);
        assert!(!done.playing);
        // A second game adds to it.
        t.observe(100 * MIN, 1_000, Some(&p), false);
        t.close(110 * MIN);
        let both = t.totals(&p, 120 * MIN).unwrap();
        assert_eq!(both.gaming_ms, 40 * MIN);
        assert_eq!(both.sessions, 2);
        assert_eq!(both.since_unix_s, 1_000);
    }

    #[test]
    fn changed_settings_start_over_and_profiles_are_kept_apart() {
        let mut t = GamingTracker::in_memory();
        let a = profile("daily", 900);
        let b = profile("other", 875);
        t.observe(0, 1, Some(&a), false);
        t.observe(10 * MIN, 1, Some(&b), false); // everyday profile switched mid-game
        t.observe(15 * MIN, 1, None, false);
        assert_eq!(t.totals(&a, 20 * MIN).unwrap().gaming_ms, 10 * MIN);
        assert_eq!(t.totals(&b, 20 * MIN).unwrap().gaming_ms, 5 * MIN);
        let edited = profile("daily", 880);
        assert!(t.totals(&edited, 20 * MIN).is_none());
        t.observe(20 * MIN, 2, Some(&edited), false);
        t.observe(21 * MIN, 2, None, false);
        assert_eq!(t.totals(&edited, 30 * MIN).unwrap().gaming_ms, MIN);
        assert!(t.totals(&a, 30 * MIN).is_none(), "old settings replaced");
    }

    #[test]
    fn checkpoints_survive_a_crash() {
        let dir = std::env::temp_dir().join(format!("mv-track-{}", std::process::id()));
        let path = dir.join("track-record.json");
        let p = profile("daily", 900);
        {
            let mut t = GamingTracker::load(path.clone());
            t.observe(0, 1, Some(&p), false);
            t.observe(CHECKPOINT_MS + 1_000, 1, Some(&p), false);
            // Dropped without `close`: the app crashed.
        }
        let t = GamingTracker::load(path);
        assert_eq!(t.totals(&p, 0).unwrap().gaming_ms, CHECKPOINT_MS + 1_000);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_hung_game_stops_the_clock_without_starting_a_new_session() {
        let mut t = GamingTracker::in_memory();
        let p = profile("daily", 900);
        t.observe(0, 1_000, Some(&p), false);
        t.observe(10 * MIN, 1_000, Some(&p), true); // frames stopped
        t.observe(40 * MIN, 1_000, Some(&p), true); // still hung
        assert_eq!(t.totals(&p, 40 * MIN).unwrap().gaming_ms, 10 * MIN);
        t.observe(45 * MIN, 1_000, Some(&p), false); // frames are back
        t.observe(50 * MIN, 1_000, None, false);
        let totals = t.totals(&p, 50 * MIN).unwrap();
        assert_eq!(totals.gaming_ms, 15 * MIN);
        assert_eq!(totals.sessions, 1);
    }
}

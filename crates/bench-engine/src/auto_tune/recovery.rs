//! Durable Auto-tune trial boundaries. The desktop job slot must serialize callers.
//! A restart can clear a trial, but only an explicit resume can authorize more work.
use super::{Decision, Evidence, Goal, Score, Search, SearchError, Trial};
use crate::{
    BenchService, BenchStore, StoreError,
    store::{read_json, write_json_atomic},
};
use millivolt_shared::{
    ActiveTuningState, ApplyMode, ReferenceCurveDocument, SafetyState, ServiceError, ServiceState,
    StorageHealth, TuningProfile,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// Increment whenever the search policy or interpretation of evidence changes.
// Version 8: the 45 s screening mix, early verification passes and the stop at Stock's power.
// Versions 6 and 7 replay with the earlier rules.
// Version 9: the memory search tries the card's limit first. Version 8 replays with steps.
// Version 10 separates lost measurements from failures and rechecks memory.
// Version 11 rechecks all goals after failures and revises memory and interruption handling.
const VERSION: u32 = 11;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    #[serde(default)]
    pub context: Option<millivolt_shared::MeasurementContext>,
    pub reference: ReferenceCurveDocument,
    pub memory_limit: Option<i32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Baseline {
    /// Stock's benchmark, the yardstick for the comparisons.
    pub stock: Score,
    /// Stock's 1-minute screening, the yardstick for screening points.
    pub screen: Score,
    pub sustained_mhz: u32,
    pub improve: Option<TuningProfile>,
    #[serde(default)]
    pub review: Option<super::stability::Review>,
    /// The results the user chose. Empty for Improve stability.
    pub goals: Vec<Goal>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Event {
    Completed(Trial, Evidence),
    // A hard interruption rules out retrying this point. It is not a measured failure.
    Skipped(Trial),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    version: u32,
    #[serde(default)]
    adaptive: bool,
    #[serde(default)]
    hint: Option<u32>,
    #[serde(default)]
    memory_hint: Option<i32>,
    device: Device,
    baseline: Baseline,
    history: Vec<Event>,
    pending: Option<Trial>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_started_unix_s: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_reset_before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_boot_time_unix_s: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Three trials were interrupted. Keep the completed results and start a new search.")]
    Budget,
    #[error(transparent)]
    Storage(#[from] StoreError),
    #[error(transparent)]
    Service(#[from] ServiceError),
    #[error(transparent)]
    Search(#[from] SearchError),
    #[error("The saved search cannot be verified for this card and reference curve")]
    Invalid,
    #[error(
        "Millivolt couldn't read the graphics card's identity, which can happen right after a driver reset. Try again in a moment."
    )]
    Unread,
    #[error("A saved search already exists")]
    Exists,
    #[error("Auto-tune needs confirmed Stock settings, healthy storage and normal service state")]
    Blocked,
    #[error("Auto-tune is paused or has no matching trial")]
    NotReady,
    #[error("The active tuning changed outside Auto-tune")]
    Changed,
}

impl Checkpoint {
    // Reconstruct from observations. Never deserialize executable search state or
    // use an on-disk trial directly as the next profile to apply.
    fn replay(&self, device: &Device) -> Result<Search, Error> {
        if !matches!(self.version, 6..=VERSION)
            || &self.device != device
            || device
                .reference
                .gpu_pci_ids
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            || device
                .reference
                .gpu_name
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
        {
            return Err(Error::Invalid);
        }
        let base = &self.baseline;
        let mut search = match &base.improve {
            Some(profile) if base.review.is_some() => {
                base.review
                    .as_ref()
                    .unwrap()
                    .search(device, base, profile, self.version >= 10)?
            }
            Some(profile) => Search::improve_stability(
                &device.reference,
                base.screen,
                base.stock,
                base.sustained_mhz,
                profile,
            )?,
            None if self.adaptive => Search::adaptive(
                &device.reference,
                base.screen,
                base.stock,
                base.sustained_mhz,
                device.memory_limit,
                &base.goals,
                self.hint,
            )?,
            None => Search::start(
                &device.reference,
                base.screen,
                base.stock,
                base.sustained_mhz,
                device.memory_limit,
            )?
            .for_goals(&base.goals)?,
        };
        search.hardened = self.version >= 10;
        search.recheck = self.version >= 11;
        if self.version < 8 {
            search = search.legacy();
        } else if self.version == 8 {
            search = search.memory_ladder();
        }
        if self.version == 6 {
            search.sweep = None;
        } else {
            search = search.with_memory_hint(self.memory_hint);
        }
        for event in &self.history {
            match event {
                Event::Completed(trial, outcome) => {
                    search.advance(trial, *outcome)?;
                    if matches!(search.decision(), Decision::Interrupted) {
                        return Err(Error::Invalid);
                    }
                }
                Event::Skipped(trial) => {
                    if !matches!(search.decision(), Decision::Test(t) if t == trial) {
                        return Err(Error::Invalid);
                    }
                    search.skip_interrupted(trial)?;
                }
            }
        }
        if let Some(pending) = &self.pending
            && !matches!(search.decision(), Decision::Test(t) if t == pending)
        {
            return Err(Error::Invalid);
        }
        Ok(search)
    }
}

pub fn normal(state: &ServiceState) -> bool {
    state.safety == SafetyState::Normal
        && state.storage == StorageHealth::Healthy
        && !millivolt_shared::components::blocks_gpu_tests(state.component_activity.as_ref())
        && !state.pending_reboot
        && state.reference_curve_stored
}

pub(crate) fn confirmed_stock(service: &dyn BenchService) -> Result<ServiceState, Error> {
    let state = service.state()?;
    if !normal(&state) || state.active_tuning != ActiveTuningState::Stock {
        return Err(Error::Blocked);
    }
    let check = service.verify()?;
    if !check.matched || check.active != ActiveTuningState::Stock {
        return Err(Error::Blocked);
    }
    Ok(state)
}

fn owns(state: &ServiceState, trial: &Trial) -> bool {
    matches!(&state.active_tuning, ActiveTuningState::SessionActive { profile_id }
        if profile_id == &trial.profile.id && state.session_profile.as_ref() == Some(&trial.profile))
}

/// One search after the Stock baseline. Every trial starts and ends at Stock.
/// No saved profile or journal data is ever applied as Daily by this type.
pub struct Job {
    path: PathBuf,
    saved: Checkpoint,
    search: Search,
    paused: bool,
    reset_before: Option<u64>,
    started_unix_s: u64,
}

fn history_hints(store: &BenchStore, device: &Device) -> Option<(Option<u32>, Option<i32>)> {
    let context = device.context.as_ref()?;
    context.gpu_hash.as_ref().filter(|s| !s.is_empty())?;
    context.driver.as_ref().filter(|s| !s.is_empty())?;
    let mut voltage = None;
    let mut memory = None;
    for r in store
        .list_auto_tune_records()
        .into_iter()
        .filter(|r| r.context.as_ref() == Some(context))
        .flat_map(|r| r.results)
    {
        if millivolt_shared::adaptive::generate(&device.reference, &r.profile).is_err() {
            continue;
        }
        if voltage.is_none() && r.goals.contains(&Goal::Efficiency) {
            voltage = super::adaptive::target(&r.profile).map(|(mv, _)| mv);
        }
        if memory.is_none()
            && r.goals.contains(&Goal::Performance)
            && let millivolt_shared::MemorySpec::OffsetMhz(n) = r.profile.memory
            && device.memory_limit.is_some_and(|limit| n > 0 && n <= limit)
            && r.measured
                .stock_memory_gbs
                .zip(r.measured.bandwidth_gbs)
                .is_some_and(|(b, v)| b > 0. && v.is_finite() && v > b * 1.01)
        {
            memory = Some(n);
        }
        if voltage.is_some() && memory.is_some() {
            break;
        }
    }
    Some((voltage, memory))
}

impl Job {
    pub fn exists(store: &BenchStore) -> Result<bool, Error> {
        let path = store.root().join("auto-tune.json");
        Ok(path
            .try_exists()
            .map_err(|e| crate::store::io_err(&path, e))?)
    }

    pub fn create(store: &BenchStore, device: Device, baseline: Baseline) -> Result<Self, Error> {
        Self::create_policy(store, device, baseline, false)
    }
    pub(crate) fn create_policy(
        store: &BenchStore,
        device: Device,
        baseline: Baseline,
        adaptive: bool,
    ) -> Result<Self, Error> {
        let path = store.root().join("auto-tune.json");
        if Self::exists(store)? {
            return Err(Error::Exists);
        }
        let (hint, memory_hint) = adaptive
            .then(|| history_hints(store, &device))
            .flatten()
            .unwrap_or_default();
        let saved = Checkpoint {
            adaptive,
            hint,
            memory_hint,
            version: VERSION,
            device,
            baseline,
            history: vec![],
            pending: None,
            pending_started_unix_s: None,
            pending_reset_before: None,
            pending_boot_time_unix_s: None,
        };
        let search = saved.replay(&saved.device)?;
        write_json_atomic(&path, &saved)?;
        Ok(Self {
            path,
            saved,
            search,
            paused: false,
            reset_before: None,
            started_unix_s: 0,
        })
    }

    /// Call on startup with a freshly checked device identity. No trial is launched.
    pub fn recover(
        store: &BenchStore,
        device: &Device,
        service: &dyn BenchService,
    ) -> Result<Option<Self>, Error> {
        Self::recover_with_boot(store, device, service, None)
    }

    /// Call on startup with a freshly checked device identity and current Windows boot time.
    /// Classifies an interrupted pending trial as `Evidence::Unstable` if a driver reset or
    /// unexpected restart (hang) occurred, rather than treating every interruption as `Skipped`.
    pub fn recover_with_boot(
        store: &BenchStore,
        device: &Device,
        service: &dyn BenchService,
        boot_time_unix_s: Option<u64>,
    ) -> Result<Option<Self>, Error> {
        let path = store.root().join("auto-tune.json");
        if !Self::exists(store)? {
            return Ok(None);
        }
        let mut saved: Checkpoint = read_json(&path)?;
        // A missing or changed capability must block replay, but must not
        // strand our interrupted trial. Only validate the old record for
        // cleanup, and only on the same GPU and reference curve.
        // Version 4 used the same trial transitions without low-FPS evidence.
        // It is safe to reconstruct for cleanup, never to mix with new scores.
        let legacy = saved.version == 4 && saved.device.context.is_none();
        if saved.version == 5 || legacy {
            saved.adaptive = false;
            saved.hint = None;
            // Same transitions as version 7, which replays with the pre-v1.2.0 screening.
            saved.version = 7;
        }

        let changed = legacy
            || saved.device.memory_limit != device.memory_limit
            || saved.device.context != device.context;
        // NVML can fail briefly while the driver recovers. Say so instead of reporting a
        // different card, and keep the checkpoint for a retry.
        let identity = |d: &Device| d.context.as_ref().map(|c| c.gpu_hash.is_some());
        let unread = identity(device) == Some(false) && identity(&saved.device) == Some(true);
        let search = if changed
            && (saved.pending.is_some() || unread)
            && saved.device.reference == device.reference
        {
            saved.replay(&saved.device)?
        } else {
            saved.replay(device)?
        };
        let mut job = Self {
            path,
            saved,
            search,
            paused: true,
            reset_before: None,
            started_unix_s: 0,
        };
        job.recover_pending(service, boot_time_unix_s)?;
        if changed {
            return Err(if unread {
                Error::Unread
            } else {
                Error::Invalid
            });
        }
        Ok(Some(job))
    }

    fn recover_pending(
        &mut self,
        service: &dyn BenchService,
        current_boot_s: Option<u64>,
    ) -> Result<(), Error> {
        self.paused = true;
        let Some(trial) = self.saved.pending.clone() else {
            return Ok(());
        };
        let state = self.release(service, &trial)?;
        let rebooted = self
            .saved
            .pending_boot_time_unix_s
            .zip(current_boot_s)
            .is_some_and(|(a, b)| a.abs_diff(b) > crate::engine::SAME_BOOT_TOLERANCE_S);
        let unstable = if rebooted {
            state.previous_boot_clean != Some(true)
        } else if state.previous_boot_clean == Some(false)
            && self.saved.pending_boot_time_unix_s.is_none()
        {
            true
        } else if let Some(started) = self.saved.pending_started_unix_s {
            crate::engine::driver_reset_occurred(
                state.last_driver_reset_unix_s,
                started,
                self.saved.pending_reset_before,
            )
        } else {
            false
        };
        let event = if unstable {
            tracing::info!(
                rebooted,
                previous_boot_clean = ?state.previous_boot_clean,
                "interrupted auto-tune trial classified as unstable"
            );
            Event::Completed(trial, Evidence::Unstable)
        } else {
            Event::Skipped(trial)
        };
        self.commit_event(event)
    }

    pub(crate) fn ruled_out(&self, profile: &TuningProfile) -> bool {
        use millivolt_shared::tuning_fingerprint;
        // Improve stability was requested because these settings already caused trouble.
        if self
            .saved
            .baseline
            .improve
            .as_ref()
            .is_some_and(|p| tuning_fingerprint(p) == tuning_fingerprint(profile))
        {
            return true;
        }
        self.saved.history.iter().any(|event| match event {
            Event::Skipped(t) => tuning_fingerprint(&t.profile) == tuning_fingerprint(profile),
            Event::Completed(t, Evidence::Unstable) => {
                tuning_fingerprint(&t.profile) == tuning_fingerprint(profile)
                    || profile_at_least_as_hard_as(profile, &t.profile)
            }
            _ => false,
        })
    }

    pub(crate) fn memory_limit(&self) -> Option<i32> {
        if self.saved.adaptive && !self.saved.baseline.goals.contains(&Goal::Performance) {
            return None;
        }
        (self.search.memory_limit >= super::MEMORY_STEP_MHZ).then_some(self.search.memory_limit)
    }

    pub fn stock(&self) -> Score {
        self.saved.baseline.stock
    }
    pub fn verified(&self) -> &[super::Recommendation] {
        &self.search.results
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn decision(&self) -> &Decision {
        self.search.decision()
    }

    pub fn budget_exhausted(&self) -> bool {
        self.saved
            .history
            .iter()
            .filter(|e| matches!(e, Event::Skipped(_)))
            .count()
            >= 3
    }
    pub fn resume(&mut self, device: &Device, service: &dyn BenchService) -> Result<(), Error> {
        if self.budget_exhausted() {
            return Err(Error::Budget);
        }
        if !self.paused || self.saved.pending.is_some() {
            return Err(Error::NotReady);
        }
        self.search = self.saved.replay(device)?;
        confirmed_stock(service)?;
        self.paused = false;
        Ok(())
    }

    fn commit_event(&mut self, event: Event) -> Result<(), Error> {
        let mut next = self.saved.clone();
        next.pending = None;
        next.pending_started_unix_s = None;
        next.pending_reset_before = None;
        next.pending_boot_time_unix_s = None;
        next.history.push(event);
        let search = next.replay(&self.saved.device)?;
        write_json_atomic(&self.path, &next)?;
        self.saved = next;
        self.search = search;
        Ok(())
    }

    /// Persist the exact trial before the service can touch the card.
    pub fn begin(
        &mut self,
        service: &dyn BenchService,
        started_unix_s: u64,
    ) -> Result<Trial, Error> {
        self.begin_with_boot_opt(service, started_unix_s, None)
    }

    /// Persist the exact trial and Windows boot time before the service can touch the card.
    pub fn begin_with_boot(
        &mut self,
        service: &dyn BenchService,
        started_unix_s: u64,
        boot_time_unix_s: u64,
    ) -> Result<Trial, Error> {
        self.begin_with_boot_opt(service, started_unix_s, Some(boot_time_unix_s))
    }

    fn begin_with_boot_opt(
        &mut self,
        service: &dyn BenchService,
        started_unix_s: u64,
        boot_time_unix_s: Option<u64>,
    ) -> Result<Trial, Error> {
        let Decision::Test(trial) = self.search.decision().clone() else {
            return Err(Error::NotReady);
        };
        if self.paused || self.saved.pending.is_some() {
            return Err(Error::NotReady);
        }
        let state = confirmed_stock(service)?;
        self.started_unix_s = started_unix_s;
        self.reset_before = state.last_driver_reset_unix_s;
        let mut next = self.saved.clone();
        next.pending = Some(trial.clone());
        next.pending_started_unix_s = Some(started_unix_s);
        next.pending_reset_before = state.last_driver_reset_unix_s;
        next.pending_boot_time_unix_s = boot_time_unix_s;
        write_json_atomic(&self.path, &next)?;
        self.saved = next;
        if let Err(e) = service.apply(&trial.profile, ApplyMode::Session) {
            self.pause(service)?;
            return Err(e.into());
        }
        Ok(trial)
    }

    /// Stop the workload before calling this. Never overwrite another user's tuning.
    fn release(&self, service: &dyn BenchService, trial: &Trial) -> Result<ServiceState, Error> {
        let state = service.state()?;
        if owns(&state, trial)
            || matches!(&state.active_tuning, ActiveTuningState::ApplyMismatch {profile_id,..}
                if profile_id == &trial.profile.id)
        {
            service.reset_to_stock()?;
        }
        Ok(state)
    }

    /// An interrupted trial gets neither a pass nor an instability report.
    pub fn pause(&mut self, service: &dyn BenchService) -> Result<(), Error> {
        self.paused = true;
        if let Some(trial) = self.saved.pending.clone() {
            self.release(service, &trial)?;
            self.commit_event(Event::Skipped(trial))?;
        }
        Ok(())
    }

    /// The user chose Stop. Unless the driver reset during the trial, the setting was not at
    /// fault: it stays in the queue and doesn't count towards the interruption budget.
    pub fn stop(&mut self, service: &dyn BenchService) -> Result<(), Error> {
        let Some(trial) = self.saved.pending.clone() else {
            self.paused = true;
            return Ok(());
        };
        let state = self.release(service, &trial)?;
        if self.reset_during_trial(&state) {
            return self.pause(service);
        }
        self.paused = true;
        let mut next = self.saved.clone();
        next.pending = None;
        next.pending_started_unix_s = None;
        next.pending_reset_before = None;
        next.pending_boot_time_unix_s = None;
        let search = next.replay(&self.saved.device)?;
        write_json_atomic(&self.path, &next)?;
        self.saved = next;
        self.search = search;
        Ok(())
    }

    /// Explicit dismissal of an unreadable or foreign checkpoint. Never forget
    /// an unresolved trial while the card may still be tuned.
    pub fn discard_at_stock(store: &BenchStore, service: &dyn BenchService) -> Result<(), Error> {
        let state = service.state()?;
        if state.active_tuning != ActiveTuningState::Stock {
            return Err(Error::Changed);
        }
        let check = service.verify()?;
        if !check.matched || check.active != ActiveTuningState::Stock {
            return Err(Error::Changed);
        }
        let path = store.root().join("auto-tune.json");
        std::fs::remove_file(&path).map_err(|e| crate::store::io_err(&path, e))?;
        Ok(())
    }

    /// Stop, or dismiss a completed result. Keep the checkpoint if cleanup fails.
    pub fn discard(mut self, service: &dyn BenchService) -> Result<(), Error> {
        self.pause(service)?;
        std::fs::remove_file(&self.path).map_err(|e| crate::store::io_err(&self.path, e))?;
        Ok(())
    }

    /// Recheck ownership at workload calculation boundaries, without polling.
    pub(crate) fn still_running(&self, state: &ServiceState) -> bool {
        normal(state)
            && !self.reset_during_trial(state)
            && self
                .saved
                .pending
                .as_ref()
                .is_some_and(|trial| owns(state, trial))
    }

    fn reset_during_trial(&self, state: &ServiceState) -> bool {
        state.last_driver_reset_unix_s > self.reset_before
            && state
                .last_driver_reset_unix_s
                .is_some_and(|ts| ts >= self.started_unix_s)
    }

    /// Called after the child has stopped and the driver-event settling period has elapsed.
    pub fn finish(
        &mut self,
        service: &dyn BenchService,
        trial: &Trial,
        evidence: Evidence,
    ) -> Result<(), Error> {
        if self.paused || self.saved.pending.as_ref() != Some(trial) {
            return Err(Error::NotReady);
        }
        self.paused = true;
        let state = service.state()?;
        let reset = self.reset_during_trial(&state);
        let ours = owns(&state, trial);
        // A reload can remove the trial before the service reports the reset.
        // Never credit a pass or reset unrelated settings in that window.
        if normal(&state)
            && !ours
            && (reset || matches!(evidence, Evidence::Unstable))
            && (state.active_tuning == ActiveTuningState::Stock
                || matches!(&state.active_tuning,ActiveTuningState::ApplyMismatch{profile_id,..} if profile_id==&trial.profile.id))
        {
            self.release(service, trial)?;
            self.commit_event(Event::Completed(trial.clone(), Evidence::Unstable))?;
            self.paused = false;
            return Ok(());
        }
        if !normal(&state) || !ours {
            self.pause(service)?;
            return Err(Error::Changed);
        }
        let outcome = match evidence {
            Evidence::Unstable => evidence,
            _ if reset => {
                tracing::info!("driver reset during the auto-tune trial: counted as a failure");
                Evidence::Unstable
            }
            Evidence::Passed(score) if trial.valid_score(score) => {
                let check = match service.verify() {
                    Ok(check) => check,
                    Err(error) => {
                        self.pause(service)?;
                        return Err(error.into());
                    }
                };
                if !check.matched || check.active != state.active_tuning {
                    self.pause(service)?;
                    return Err(Error::Changed);
                }
                evidence
            }
            // A noisy reading is no evidence about the settings. Keep the
            // exact trial queued for explicit Resume, like an orderly Stop.
            _ => return self.stop(service),
        };
        let last = self.release(service, trial)?;
        if !normal(&last)
            || !(owns(&last, trial)
                || self.reset_during_trial(&last) && last.active_tuning == ActiveTuningState::Stock)
        {
            self.commit_event(Event::Skipped(trial.clone()))?;
            return Err(Error::Changed);
        }
        let outcome = if self.reset_during_trial(&last) {
            Evidence::Unstable
        } else {
            outcome
        };
        self.commit_event(Event::Completed(trial.clone(), outcome))?;
        self.paused = false;
        Ok(())
    }
}

/// True when `prior` is a Custom curve that is at least as demanding as `failed`
/// (same or lower voltage, same or higher clock, and same or higher memory offset).
fn profile_at_least_as_hard_as(prior: &TuningProfile, failed: &TuningProfile) -> bool {
    use millivolt_shared::{CurveSpec, MemorySpec};
    let (
        CurveSpec::Custom {
            max_mv: prior_mv,
            mhz_at_max: prior_mhz,
        },
        CurveSpec::Custom {
            max_mv: failed_mv,
            mhz_at_max: failed_mhz,
        },
    ) = (&prior.curve, &failed.curve)
    else {
        return false;
    };
    let clock_at_least_as_hard = match (prior_mhz, failed_mhz) {
        (Some(p), Some(f)) => p >= f,
        (None, None) => true,
        _ => false,
    };
    let mem_at_least_as_hard = match (prior.memory, failed.memory) {
        (MemorySpec::Stock, MemorySpec::Stock) => true,
        (MemorySpec::OffsetMhz(p), MemorySpec::Stock) => p >= 0,
        (MemorySpec::Stock, MemorySpec::OffsetMhz(f)) => 0 >= f,
        (MemorySpec::OffsetMhz(p), MemorySpec::OffsetMhz(f)) => p >= f,
        (MemorySpec::OffsetPct(p), MemorySpec::Stock) => p >= 0.0,
        (MemorySpec::Stock, MemorySpec::OffsetPct(f)) => 0.0 >= f,
        (MemorySpec::OffsetPct(p), MemorySpec::OffsetPct(f)) => p >= f,
        _ => false,
    };
    *prior_mv <= *failed_mv && clock_at_least_as_hard && mem_at_least_as_hard
}

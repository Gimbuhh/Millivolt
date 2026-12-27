//! Persistence and Safe Mode state machine .
//!
//! All time-dependent logic consumes `Clock` so every transition is deterministically unit-tested.

use std::sync::Arc;

use millivolt_shared::{
    ActiveTuningState, ApplyMode, AutoApplySettings, Clock, ComponentManager, DailyIncidentTotals,
    DisplayReloadSource, FileRecovery, GpuTuner, Loaded, MockPrivilegedCpuReader,
    PrivilegedCpuSensorReader, ProfileId, SafeModeReason, SafetyState, ServiceError,
    ServiceRequest, ServiceResponse, ServiceState, StateFileKind, StorageAclVerifier,
    StorageHealth, TdrEventSource, TuningDocument, TuningProfile, note_recovery,
    tuning_fingerprint, validate_auto_apply, validate_gpu_selector, validate_profile,
};
use tracing::{error, info, warn};

use crate::storage::{
    ActiveDailyRun, ActiveTuningRecord, ApplyingLock, DailyStore, IncidentKind, IncidentRecord,
    PersistedSafeMode, RunJournal, STATE_SCHEMA_VERSION, StateStorage, SystemEventsRecord,
    TrackEntry,
};

/// Post-apply settle duration before deleting `applying.lock`.
pub const APPLY_LOCK_SETTLE_S: u64 = 15;

/// Short settle delay before re-applying after sleep/resume (`PBT_APMRESUMEAUTOMATIC`).
pub const RESUME_REAPPLY_DELAY_S: u64 = 5;

/// Wait after the last NVIDIA display-adapter arrival before reading the curve back (one driver
/// update can restart the adapter more than once).
pub const DRIVER_RELOAD_SETTLE_S: u64 = 3;

/// Further read-back attempts after a driver reload when the tuner can't read the card yet, and the
/// wait between them.
pub const DRIVER_RELOAD_RETRIES: u8 = 3;
pub const DRIVER_RELOAD_RETRY_S: u64 = 5;

/// Debounce window for collapsing bursts of TDR/driver-reset Event Log entries into 1 incident.
pub const TDR_DEBOUNCE_S: u64 = 30;

/// Rolling Daily-profile uptime window for the Safe Mode trip rule: 24 hours.
pub const INCIDENT_WINDOW_DAILY_UPTIME_S: u64 = 24 * 3600;

/// Crash-free Daily-profile uptime required to reset incident counters: 8 hours.
pub const CLEAN_RESET_DAILY_UPTIME_S: u64 = 8 * 3600;

/// Number of incidents (unclean stops + driver resets) within 24 h of Daily uptime that trips Safe Mode.
pub const SAFE_MODE_TRIP_THRESHOLD: u32 = 2;

/// Delay before the event-driven check for a newer components manifest after service start or
/// a console logon (lets the network come up).
pub const UPDATE_CHECK_DELAY_AFTER_START_S: u64 = 60;

/// The service's first start since boot, this soon after boot and with a user already signed in,
/// means the service missed that user's `WTS_SESSION_LOGON` (e.g. a fast automatic sign-in), so
/// it is handled as the first console logon (same delay and skip window). Any later start
/// is a service restart (an update, a reinstall, failure recovery), which must not re-apply
/// anything, however soon after boot it happens.
pub const MISSED_LOGON_MAX_UPTIME_S: u64 = 10 * 60;

/// Whether a service start should be treated as the first console logon after boot.
/// `first_start_this_boot` comes from the volatile registry marker
/// (`millivolt_win32::registry::mark_service_started_this_boot`).
pub fn missed_boot_logon(first_start_this_boot: bool, user_signed_in: bool, uptime_s: u64) -> bool {
    first_start_this_boot && user_signed_in && uptime_s <= MISSED_LOGON_MAX_UPTIME_S
}

/// Delay before the components manifest check after resume from sleep/hibernate.
pub const UPDATE_CHECK_DELAY_AFTER_RESUME_S: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingApplyReason {
    FirstConsoleLogon,
    PowerResume,
    DriverReload,
}

/// A read-back due after a display-driver reload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReloadCheck {
    at_s: u64,
    retries_left: u8,
}

/// A failed read-back after a service restart, to try again. It keeps what the previous instance
/// recorded, and ends when something else changes the tuning.
#[derive(Clone, Debug)]
struct RestartCheck {
    check: ReloadCheck,
    record: ActiveTuningRecord,
    tuning_revision: u64,
}

/// Used until a live [`DisplayReloadSource`] is attached (tests, console mock mode).
struct NoDisplayReloads;

impl DisplayReloadSource for NoDisplayReloads {
    fn drain_reloads(&self) -> u32 {
        0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingAutoApply {
    reason: PendingApplyReason,
    trigger_at_s: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TdrRetry {
    at_s: u64,
    backoff_s: u64,
}

const TDR_RETRY_INITIAL_S: u64 = 5;
const TDR_RETRY_MAX_S: u64 = 60;

/// Track records kept for earlier Daily profiles (newest first).
const MAX_TRACK_ENTRIES: usize = 16;

/// Core hardware service state machine.
pub struct ServiceEngine<T, C, A, E> {
    tuner: Arc<T>,
    clock: Arc<C>,
    acl: Arc<A>,
    tdr: Arc<E>,
    cpu_reader: Arc<dyn PrivilegedCpuSensorReader>,
    components: Arc<dyn ComponentManager>,
    frame_captures: Option<Arc<crate::frame_capture::FrameCaptures>>,
    display_reloads: Arc<dyn DisplayReloadSource>,
    /// Read-back scheduled by a display-driver reload.
    reload_check: Option<ReloadCheck>,
    /// The read-back after a service restart, until it says what is on the card.
    restart_check: Option<RestartCheck>,
    /// The reset to Stock after a counted driver reset, until the read-back confirms it.
    crash_reset: Option<ReloadCheck>,
    // Boot-relative time must never be restored from the journal.
    accounted_awake_s: Option<u64>,
    storage: StateStorage,
    daily: DailyStore,
    journal: RunJournal,
    active_tuning: ActiveTuningState,
    /// What the tuner applied for `active_tuning` (persisted with it, see `ActiveTuningRecord`).
    applied_tuning: Option<TuningDocument>,
    /// The exact profile behind `SessionActive` (cleared with any other state).
    session_profile: Option<TuningProfile>,
    pending_auto_apply: Option<PendingAutoApply>,
    /// True once the first post-boot console logon has been handled.
    first_logon_handled: bool,
    /// If `Some(ts)`, `applying.lock` will be removed on `tick()` once `monotonic_s() >= ts`.
    pending_lock_clear_at_s: Option<u64>,
    /// Monotonic time and event timestamp of last counted TDR incident for 30 s burst debouncing.
    last_tdr_counted: Option<(u64, u64)>,
    /// When to ask the Component Manager for a (rate-limited) manifest check. Set only by
    /// events: service start, console logon, resume.
    pending_update_check_at_s: Option<u64>,
    /// Benchmark crash signals (`system-events.json`), reported in `ServiceState`.
    system_events: SystemEventsRecord,
    /// A reference curve for GPU 0 is stored (reported in `ServiceState`).
    reference_curve_stored: bool,
    /// True once clean shutdown has started: stops admitting new tuning work and ticks.
    stopping: bool,
    /// Monotonic counter advanced on every accepted tuning change and across restarts.
    tuning_revision: u64,
    /// Bounded retry schedule when driver-reset monitoring is unavailable.
    tdr_retry: Option<TdrRetry>,
    /// Automatic apply deferred while driver-reset monitoring was unavailable (Decision 2).
    deferred_auto_apply: Option<PendingApplyReason>,
    /// Last monitoring error logged so transitions log once without spam.
    last_tdr_error_logged: Option<String>,
}

impl<T, C, A, E> ServiceEngine<T, C, A, E>
where
    T: GpuTuner,
    C: Clock,
    A: StorageAclVerifier,
    E: TdrEventSource,
{
    /// Initialize the engine on service startup :
    /// - Never auto-applies directly at service start.
    /// - Evaluates any leftover `applying.lock` or unclean `journal.json` run and trips Safe Mode if threshold reached.
    /// - Never fails: a damaged state file is restored from its copy or starts over, and then
    ///   the everyday profile waits for the user.
    pub fn new(
        tuner: Arc<T>,
        clock: Arc<C>,
        acl: Arc<A>,
        tdr: Arc<E>,
        storage: StateStorage,
    ) -> Self {
        let mut recovered = Vec::new();
        let (daily, problem) = storage.load_daily().split(StateFileKind::EverydayProfile);
        let mut daily = daily.unwrap_or_default();
        recovered.extend(problem);
        let (journal, problem) = storage.load_journal().split(StateFileKind::CrashHistory);
        let mut journal = journal.unwrap_or_default();
        recovered.extend(problem);
        // The damage often comes from a freeze, and a copy can miss the last change. Without a
        // trustworthy profile and crash history nothing is applied until the user asks.
        let mut hold = !recovered.is_empty();
        let (curve, problem) = storage
            .load_reference_curve(millivolt_shared::GpuSelector::Index(0))
            .split(StateFileKind::StockCurve);
        recovered.extend(problem);
        let now = clock.now_unix_s();
        // A Daily profile from before the track record existed starts its record now.
        if let Some(profile) = daily.profile.as_ref() {
            Self::ensure_track_entry(&mut journal, profile, now, false);
        }

        // Check leftover applying.lock and unclean active_run without double-counting the same crash
        // (e.g., a crash during the 15 s settle window after read-back succeeded).
        // A lock that can't be read still says that an apply was interrupted.
        let lock = storage.load_applying_lock();
        let interrupted_apply = !matches!(lock, Loaded::Missing);
        let leftover_lock = lock.into_value();
        let unclean_run = journal
            .active_run
            .as_ref()
            .filter(|run| !run.clean_shutdown)
            .cloned();

        let mut tripped_safe_mode = false;
        if interrupted_apply || unclean_run.is_some() {
            let affected_profile = leftover_lock
                .as_ref()
                .map(|l| l.profile_id.clone())
                .or_else(|| unclean_run.as_ref().map(|r| r.profile_id.clone()))
                .or_else(|| daily.profile.as_ref().map(|p| p.id.clone()));

            warn!(
                had_lock = interrupted_apply,
                had_unclean_run = unclean_run.is_some(),
                profile = ?affected_profile,
                "detected unclean stop while Daily profile was active/applying"
            );

            // Close the prior run entry.
            journal.active_run = None;

            tripped_safe_mode = Self::record_incident_in_journal(
                &mut journal,
                IncidentKind::UncleanStop,
                now,
                affected_profile,
                daily.profile.as_ref(),
            );
            // The lock goes once the crash is counted on disk.
            match storage.save_journal(&journal) {
                Ok(()) => {
                    let _ = storage.remove_applying_lock();
                }
                Err(e) => {
                    error!(error = %e, "couldn't record the unclean stop; not applying anything");
                    hold = true;
                }
            }
        } else if journal.active_run.is_some() {
            // Prior shutdown was clean; clear active_run because every boot starts at stock.
            journal.active_run = None;
            if let Err(e) = storage.save_journal(&journal) {
                error!(error = %e, "couldn't close the last run; not applying anything");
                hold = true;
            }
        }

        // Prune expired incidents on startup so counts reflect the active 24 h window.
        Self::prune_expired_incidents(&mut journal);

        // An adaptive profile can't be applied without the curve it was made from.
        hold |= curve.is_none()
            && !recovered.is_empty()
            && daily.profile.as_ref().is_some_and(is_adaptive);
        let before = daily.clone();
        if hold && daily.profile.is_some() && !daily.paused {
            warn!("the everyday profile waits until the user turns it on");
            daily.paused = true;
        }
        for r in recovered {
            warn!(file = ?r.file, problem = ?r.problem, restored = r.restored, "recovered a state file");
            note_recovery(&mut daily.file_recovery, r);
        }
        if daily != before
            && let Err(e) = storage.save_daily(&daily)
        {
            error!(error = %e, "couldn't save what was recovered");
        }
        let system_events = storage.load_system_events().unwrap_or_default();

        let mono_now = clock
            .awake_ms()
            .map_or_else(|| clock.now_unix_s(), |ms| ms / 1_000);
        let mut engine = Self {
            tuner,
            clock,
            acl,
            tdr,
            cpu_reader: Arc::new(MockPrivilegedCpuReader::unavailable(
                "PawnIO CPU sensor reader not attached",
            )),
            components: Arc::new(crate::components::NoComponentManager),
            frame_captures: None,
            display_reloads: Arc::new(NoDisplayReloads),
            reload_check: None,
            restart_check: None,
            crash_reset: None,
            accounted_awake_s: None,
            storage,
            daily,
            journal,
            active_tuning: ActiveTuningState::Stock,
            applied_tuning: None,
            pending_auto_apply: None,
            first_logon_handled: false,
            pending_lock_clear_at_s: None,
            session_profile: None,
            last_tdr_counted: None,
            pending_update_check_at_s: Some(
                mono_now.saturating_add(UPDATE_CHECK_DELAY_AFTER_START_S),
            ),
            system_events: SystemEventsRecord {
                schema_version: STATE_SCHEMA_VERSION,
                ..system_events
            },
            reference_curve_stored: curve.is_some(),
            stopping: false,
            tuning_revision: 1,
            tdr_retry: None,
            deferred_auto_apply: None,
            last_tdr_error_logged: None,
        };
        if tripped_safe_mode {
            engine.reset_for_safety(DRIVER_RELOAD_RETRIES);
        }
        engine
    }

    /// Shared handle to the privileged CPU sensor reader so pipe handlers can serve read-only
    /// `ReadCpuSensors` requests without waiting behind long-running tuner operations.
    pub fn cpu_reader(&self) -> Arc<dyn PrivilegedCpuSensorReader> {
        Arc::clone(&self.cpu_reader)
    }

    /// Attach a [`PrivilegedCpuSensorReader`] implementation (PawnIO in production, mock in tests).
    pub fn with_cpu_reader(mut self, cpu_reader: Arc<dyn PrivilegedCpuSensorReader>) -> Self {
        self.cpu_reader = cpu_reader;
        self
    }

    /// Attach the frame capture for games on a virtual display.
    pub fn with_frame_captures(
        mut self,
        captures: Arc<crate::frame_capture::FrameCaptures>,
    ) -> Self {
        self.frame_captures = Some(captures);
        self
    }

    /// Shared handle to the frame capture. Pipe handlers serve `ReadGameFrames` from it without
    /// waiting for tuner operations.
    pub fn frame_captures(&self) -> Option<Arc<crate::frame_capture::FrameCaptures>> {
        self.frame_captures.clone()
    }

    /// Attach the vetted [`ComponentManager`].
    pub fn with_component_manager(mut self, components: Arc<dyn ComponentManager>) -> Self {
        self.components = components;
        if let Some(r) = self.components.settings_recovery() {
            self.note_file_recovery(r);
        }
        self
    }

    fn note_file_recovery(&mut self, recovery: FileRecovery) {
        note_recovery(&mut self.daily.file_recovery, recovery);
        if let Err(e) = self.storage.save_daily(&self.daily) {
            warn!(error = %e, "couldn't save what was recovered");
        }
    }

    /// Attach the display-driver reload notifications.
    pub fn with_display_reloads(mut self, display_reloads: Arc<dyn DisplayReloadSource>) -> Self {
        self.display_reloads = display_reloads;
        self
    }

    /// Replace the [`PrivilegedCpuSensorReader`] in place.
    pub fn set_cpu_reader(&mut self, cpu_reader: Arc<dyn PrivilegedCpuSensorReader>) {
        self.cpu_reader = cpu_reader;
    }

    /// Monotonic sleep-excluding seconds for deadlines and debounce windows.
    fn monotonic_s(&self) -> u64 {
        self.clock
            .awake_ms()
            .map_or_else(|| self.clock.now_unix_s(), |ms| ms / 1_000)
    }

    /// Snapshot of current service state for `GetState`.
    pub fn state(&self) -> ServiceState {
        let storage = self.acl.verify_storage_health();
        let (unclean_stops_24h, driver_resets_24h) = self.active_incident_counts();
        let safety = if let Some(ref sm) = self.journal.safe_mode {
            SafetyState::SafeMode {
                reason: sm.reason.clone(),
                profile: sm.profile.clone(),
            }
        } else if let Some(pending) = self.pending_auto_apply {
            let now = self.monotonic_s();
            let left = pending.trigger_at_s.saturating_sub(now);
            SafetyState::AutoApplyPending {
                seconds_left: u32::try_from(left).unwrap_or(u32::MAX),
            }
        } else {
            SafetyState::Normal
        };

        ServiceState {
            active_tuning: self.active_tuning.clone(),
            daily_profile: self.daily.profile.clone(),
            auto_apply: self.daily.auto_apply,
            safety,
            storage,
            unclean_stops_24h,
            driver_resets_24h,
            pending_reboot: self.components.pending_reboot(),
            component_activity: self.components.activity(),
            last_driver_reset_unix_s: self.system_events.last_driver_reset_unix_s,
            previous_boot_clean: self.system_events.previous_boot_clean,
            reference_curve_stored: self.reference_curve_stored,
            daily_incidents: self.daily.profile.as_ref().and_then(|p| {
                let fingerprint = tuning_fingerprint(p);
                self.journal
                    .track
                    .iter()
                    .find(|e| e.totals.profile_id == p.id && e.fingerprint == fingerprint)
                    .map(|e| e.totals.clone())
            }),
            session_profile: self.session_profile.clone(),
            daily_paused: self.daily.paused && self.daily.profile.is_some(),
            daily_paused_by_reset: self.daily.paused
                && self.daily.paused_by_reset
                && self.daily.profile.is_some(),
            file_recovery: self.daily.file_recovery.clone(),
            tuning_revision: self.tuning_revision,
            tdr_monitoring_error: self.tdr.monitoring_error(),
        }
    }

    /// A service restart within a boot with a user signed in: the boot's console logon was
    /// handled by the earlier service process, so later logons don't auto-apply.
    pub fn mark_logon_handled(&mut self) {
        self.first_logon_handled = true;
    }

    /// Handle `WTS_SESSION_LOGON`: schedules the Daily profile after `logon_delay_s` on the first
    /// interactive console logon after boot.
    pub fn on_session_logon(&mut self) {
        self.schedule_update_check(UPDATE_CHECK_DELAY_AFTER_START_S);
        if self.first_logon_handled {
            return;
        }
        self.first_logon_handled = true;

        if self.journal.safe_mode.is_some() {
            info!("skipping logon auto-apply because Safe Mode is active");
            return;
        }
        if !self.daily.auto_apply.enabled {
            info!("skipping logon auto-apply because auto-apply is disabled");
            return;
        }
        if self.daily.paused {
            info!("skipping logon auto-apply because undervolt was turned off");
            return;
        }
        if self.daily.profile.is_none() {
            return;
        }
        if !matches!(self.active_tuning, ActiveTuningState::Stock) {
            return;
        }

        let delay = u64::from(self.daily.auto_apply.logon_delay_s);
        if delay == 0 {
            self.execute_scheduled_daily_apply(PendingApplyReason::FirstConsoleLogon);
        } else {
            info!(
                delay_s = delay,
                "scheduled Daily profile auto-apply after console logon"
            );
            let mono = self.monotonic_s();
            self.pending_auto_apply = Some(PendingAutoApply {
                reason: PendingApplyReason::FirstConsoleLogon,
                trigger_at_s: mono.saturating_add(delay),
            });
        }
    }

    /// Handle `PBT_APMRESUMEAUTOMATIC`: schedules re-apply after a short delay when a Daily profile
    /// was active and `on_resume` is enabled.
    pub fn on_power_resume(&mut self) {
        self.schedule_update_check(UPDATE_CHECK_DELAY_AFTER_RESUME_S);
        if self.stopping {
            return;
        }
        if self.journal.safe_mode.is_some() {
            info!("skipping resume re-apply because Safe Mode is active");
            return;
        }
        if !self.daily.auto_apply.enabled || !self.daily.auto_apply.on_resume {
            return;
        }
        if self.daily.profile.is_none() {
            return;
        }
        // Only re-apply on resume if a Daily profile was active (not Stock or SessionActive).
        if !matches!(self.active_tuning, ActiveTuningState::DailyActive { .. }) {
            return;
        }

        let mono = self.monotonic_s();
        info!(
            delay_s = RESUME_REAPPLY_DELAY_S,
            "scheduled Daily profile re-apply after sleep/resume"
        );
        self.pending_auto_apply = Some(PendingAutoApply {
            reason: PendingApplyReason::PowerResume,
            trigger_at_s: mono.saturating_add(RESUME_REAPPLY_DELAY_S),
        });
    }

    /// After a display-driver reload: read the curve back. When the card went back to stock, the
    /// everyday profile is applied again (if auto-apply is on); a Session profile is not, and the
    /// state becomes Stock. A curve that survived but changed, or no read-back after every retry,
    /// is an `ApplyMismatch`.
    fn handle_driver_reload(&mut self, check: ReloadCheck) {
        let gpu = match &self.active_tuning {
            ActiveTuningState::DailyActive { .. } => self.daily.profile.as_ref().map(|p| p.gpu),
            ActiveTuningState::SessionActive { .. } => self.session_profile.as_ref().map(|p| p.gpu),
            ActiveTuningState::Stock | ActiveTuningState::ApplyMismatch { .. } => {
                info!(tuning = ?self.active_tuning, "driver reload: nothing applied to restore");
                return;
            }
        }
        .unwrap_or_default();
        if let Err(e) = self.require_healthy_storage() {
            warn!(error = %e, "driver reload: not reading the curve back (storage is not healthy)");
            return;
        }
        let status = match self.tuner.status(gpu) {
            Ok(status) => status,
            Err(e) if check.retries_left > 0 => {
                warn!(error = %e, retries_left = check.retries_left, "driver reload: read-back failed; trying again");
                self.reload_check = Some(ReloadCheck {
                    at_s: self.monotonic_s().saturating_add(DRIVER_RELOAD_RETRY_S),
                    retries_left: check.retries_left - 1,
                });
                return;
            }
            Err(e) => {
                // Without a read-back nothing can be claimed about the card.
                error!(error = %e, "driver reload: read-back failed after every retry");
                self.mark_reset_unconfirmed(
                    &format!("after a driver reload the GPU curve could not be read back: {e}"),
                    None,
                );
                return;
            }
        };
        if !status.is_stock {
            let verdict = match &self.applied_tuning {
                Some(applied) => {
                    self.verify_recorded(self.session_profile.as_ref(), applied, &status.tuning)
                }
                None => Err("no applied tuning was recorded".to_string()),
            };
            match verdict {
                Ok(()) => info!("driver reload: the curve is still applied"),
                Err(detail) => {
                    if let Some(profile_id) = self.active_profile_id() {
                        warn!(detail = %detail, "driver reload: the curve changed");
                        if let Err(e) = self.close_daily_run_cleanly() {
                            warn!(error = %e, "driver reload: failed closing prior daily run");
                        }
                        self.set_active_tuning(
                            ActiveTuningState::ApplyMismatch {
                                profile_id,
                                detail: format!("after a driver reload the GPU curve no longer matches: {detail}"),
                            },
                            None,
                        );
                    }
                }
            }
            return;
        }
        if matches!(self.active_tuning, ActiveTuningState::DailyActive { .. }) {
            // The run so far ended without a crash; an apply below opens a new one.
            if let Err(e) = self.close_daily_run_cleanly() {
                warn!(error = %e, "driver reload: failed to close the Daily run");
            }
            self.set_active_tuning(ActiveTuningState::Stock, None);
            if self.daily.auto_apply.enabled
                && !self.daily.paused
                && self.journal.safe_mode.is_none()
            {
                info!("driver reload reset the GPU to stock; applying the everyday profile again");
                self.execute_scheduled_daily_apply(PendingApplyReason::DriverReload);
            } else {
                info!(
                    auto_apply = self.daily.auto_apply.enabled,
                    paused = self.daily.paused,
                    safe_mode = self.journal.safe_mode.is_some(),
                    "driver reload reset the GPU to stock; it stays at stock"
                );
            }
        } else {
            info!("driver reload reset the GPU to stock; a Session profile is not applied again");
            self.set_active_tuning(ActiveTuningState::Stock, None);
        }
    }

    /// Back to confirmed Stock after a counted driver reset. The driver may still be recovering,
    /// so a failed reset is tried again; meanwhile the state says the card is unconfirmed.
    fn reset_after_crash(&mut self, check: ReloadCheck) {
        // Something else was applied since (the user turned Undervolt on, or chose Stock).
        let retry = check.retries_left < DRIVER_RELOAD_RETRIES;
        if self.journal.safe_mode.is_some() {
            self.reset_for_safety(check.retries_left);
            return;
        }
        if !self.daily.paused
            || (retry && !matches!(self.active_tuning, ActiveTuningState::ApplyMismatch { .. }))
        {
            return;
        }
        if !self.safety_reset_allowed() {
            return;
        }
        // The settings that crashed may still be on the card, so the lock and the open run stay
        // until Stock is confirmed.
        self.pending_lock_clear_at_s = None;
        self.advance_daily_uptime();
        self.try_safety_reset(check.retries_left);
        if !matches!(self.active_tuning, ActiveTuningState::Stock) {
            return;
        }
        if let Err(e) = self.close_daily_run_cleanly() {
            warn!(error = %e, "failed to close the Daily run after a driver reset");
        }
    }

    fn reset_for_safety(&mut self, retries_left: u8) {
        if self.safety_reset_allowed() {
            self.try_safety_reset(retries_left);
        }
    }

    fn safety_reset_allowed(&mut self) -> bool {
        self.crash_reset = None;
        if let Err(e) = self.require_healthy_storage() {
            error!(error = %e, "cannot reset to Stock with unhealthy storage");
            self.mark_reset_unconfirmed(
                "storage is not secure, so the GPU could not be reset",
                self.daily.profile.as_ref().map(|p| p.id.clone()),
            );
            return false;
        }
        true
    }

    fn try_safety_reset(&mut self, retries_left: u8) {
        let gpu = self
            .daily
            .profile
            .as_ref()
            .map(|p| p.gpu)
            .unwrap_or_default();
        match self.reset_to_confirmed_stock(gpu) {
            Ok(_) => info!("safety reset confirmed Stock"),
            Err(e) if retries_left > 0 => {
                warn!(error = %e, retries_left, "safety reset to stock failed; trying again");
                self.crash_reset = Some(ReloadCheck {
                    at_s: self.monotonic_s().saturating_add(DRIVER_RELOAD_RETRY_S),
                    retries_left: retries_left - 1,
                });
            }
            Err(e) => {
                error!(error = %e, "safety reset to stock failed after every retry")
            }
        }
    }

    /// Drop a scheduled everyday apply, also one postponed while driver-reset monitoring is down.
    /// Returns whether there was one.
    fn cancel_auto_apply(&mut self) -> bool {
        let pending = self.pending_auto_apply.take().is_some();
        self.deferred_auto_apply.take().is_some() || pending
    }

    /// Ask for a components manifest check `delay_s` from now (keeps an earlier pending one).
    fn schedule_update_check(&mut self, delay_s: u64) {
        if self.stopping {
            return;
        }
        let at = self.monotonic_s().saturating_add(delay_s);
        self.pending_update_check_at_s = Some(
            self.pending_update_check_at_s
                .map_or(at, |existing| existing.min(at)),
        );
    }

    /// Updates `system-events.json` at service start: the first start this boot turns the last
    /// recorded `shutdown_clean` into `previous_boot_clean`; every start then clears
    /// `shutdown_clean` until the next Windows shutdown.
    fn record_service_start_events(&mut self, first_start_this_boot: bool) {
        let loaded = self.storage.load_system_events();
        let mut record = loaded.clone().unwrap_or_default();
        record.schema_version = STATE_SCHEMA_VERSION;
        if first_start_this_boot {
            record.previous_boot_clean = loaded.map(|r| r.shutdown_clean);
        }
        record.shutdown_clean = false;
        self.system_events = record;
        if let Err(e) = self.storage.save_system_events(&self.system_events) {
            warn!(error = %e, "failed to save system-events.json at service start");
        }
    }

    /// Handle a Windows shutdown (`SERVICE_CONTROL_PRESHUTDOWN` / `SHUTDOWN`): everything
    /// [`Self::on_clean_shutdown`] does, plus recording that this boot ended cleanly. A plain
    /// service stop (an update, the uninstaller) is not a Windows shutdown.
    pub fn on_system_shutdown(&mut self) {
        self.on_clean_shutdown();
        self.system_events.schema_version = STATE_SCHEMA_VERSION;
        self.system_events.shutdown_clean = true;
        if let Err(e) = self.storage.save_system_events(&self.system_events) {
            error!(error = %e, "failed to record the clean Windows shutdown");
        }
    }

    /// Handle `SERVICE_CONTROL_PRESHUTDOWN` / `SERVICE_CONTROL_SHUTDOWN`.
    pub fn on_clean_shutdown(&mut self) {
        self.stopping = true;
        self.cancel_auto_apply();
        self.crash_reset = None;
        self.reload_check = None;
        self.restart_check = None;
        self.pending_update_check_at_s = None;
        self.advance_daily_uptime();
        if let Some(ref mut run) = self.journal.active_run {
            run.clean_shutdown = true;
            if let Err(e) = self.storage.save_journal(&self.journal) {
                error!(error = %e, "failed to save clean_shutdown in journal.json");
            } else {
                info!("recorded clean_shutdown=true in run journal");
            }
        }
        // An orderly stop (e.g. the installer stopping the service seconds after an apply) is not
        // a crash, so a lock from the settle window or an unconfirmed reset must not be counted as
        // an unclean stop at the next start. `active-tuning.json` still says what is unconfirmed.
        self.pending_lock_clear_at_s = None;
        if let Err(e) = self.storage.remove_applying_lock() {
            error!(error = %e, "failed to remove applying.lock on clean shutdown");
        }
    }

    /// Periodic 1-second tick driving uptime accounting, apply-lock settle removal,
    /// TDR event draining/debouncing, and scheduled logon/resume auto-apply.
    pub fn tick(&mut self) {
        if self.stopping {
            return;
        }
        let now = self.clock.now_unix_s();
        let mono = self.monotonic_s();

        // 1. Advance Daily-profile uptime and check 8 h clean reset.
        self.advance_daily_uptime();

        // 2. Clear applying.lock once the 15 s post-readback settle elapses.
        if let Some(clear_at) = self.pending_lock_clear_at_s
            && mono >= clear_at
        {
            if let Err(e) = self.storage.remove_applying_lock() {
                warn!(error = %e, "failed to remove applying.lock after settle");
            } else {
                info!("removed applying.lock after 15s settle");
            }
            self.pending_lock_clear_at_s = None;
        }

        // 2a. Check driver-reset monitoring health and recover with bounded backoff (Decision 2).
        if let Some(err) = self.tdr.monitoring_error() {
            if self.last_tdr_error_logged.as_deref() != Some(err.as_str()) {
                warn!(error = %err, "driver-reset monitoring unavailable; pausing automatic everyday apply");
                self.last_tdr_error_logged = Some(err);
            }
            if let Some(pending) = self.pending_auto_apply.take() {
                self.deferred_auto_apply = Some(pending.reason);
            }
            match self.tdr_retry {
                None => {
                    self.tdr_retry = Some(TdrRetry {
                        at_s: mono.saturating_add(TDR_RETRY_INITIAL_S),
                        backoff_s: TDR_RETRY_INITIAL_S,
                    });
                }
                Some(retry) if mono >= retry.at_s => match self.tdr.try_recover() {
                    Ok(()) => {
                        info!("driver-reset monitoring recovered");
                        self.tdr_retry = None;
                        self.last_tdr_error_logged = None;
                        if let Some(reason) = self.deferred_auto_apply.take() {
                            self.execute_scheduled_daily_apply(reason);
                        }
                    }
                    Err(retry_err) => {
                        let next_backoff = retry.backoff_s.saturating_mul(2).min(TDR_RETRY_MAX_S);
                        self.tdr_retry = Some(TdrRetry {
                            at_s: mono.saturating_add(next_backoff),
                            backoff_s: next_backoff,
                        });
                        if self.last_tdr_error_logged.as_deref() != Some(retry_err.as_str()) {
                            warn!(error = %retry_err, next_retry_s = next_backoff, "driver-reset monitoring recovery failed");
                            self.last_tdr_error_logged = Some(retry_err);
                        }
                    }
                },
                Some(_) => {}
            }
        } else if self.last_tdr_error_logged.is_some()
            || self.tdr_retry.is_some()
            || self.deferred_auto_apply.is_some()
        {
            info!("driver-reset monitoring is healthy again");
            self.tdr_retry = None;
            self.last_tdr_error_logged = None;
            if let Some(reason) = self.deferred_auto_apply.take() {
                self.execute_scheduled_daily_apply(reason);
            }
        }

        // 3. Drain TDR events. Every event updates the benchmark signal
        //    `last_driver_reset_unix_s`; only events while DailyActive count toward the
        //    Daily safety counters (benchmarks/Session never count).
        let events = self.tdr.drain_events();
        if !events.is_empty() {
            self.record_last_driver_reset(&events, now);
            if let ActiveTuningState::DailyActive { profile_id } = self.active_tuning.clone() {
                // An event from before this Daily activation (e.g. a reset during a benchmark,
                // read only after the benchmark restored the Daily profile) belongs to the
                // earlier Session run, not to the Daily profile.
                let since = self
                    .journal
                    .active_run
                    .as_ref()
                    .map_or(0, |run| run.active_since_unix_s);
                let profile = self.daily.profile.clone();
                let (counted, tripped) =
                    self.count_driver_resets(&events, since, &profile_id, profile.as_ref());
                if tripped {
                    self.handle_safe_mode_trip();
                } else {
                    if let Err(e) = self.storage.save_journal(&self.journal) {
                        error!(error = %e, "failed to save journal after TDR event");
                    }
                    if counted {
                        // The curve survives a driver reset, so the settings that crashed would
                        // stay on the card.
                        self.crash_reset = Some(ReloadCheck {
                            at_s: mono,
                            retries_left: DRIVER_RELOAD_RETRIES,
                        });
                    }
                }
            } else {
                info!(
                    count = events.len(),
                    tuning = ?self.active_tuning,
                    "ignoring TDR event(s) because Daily profile is not active"
                );
            }
        }

        // 3a. Take the settings that crashed off the card.
        if let Some(check) = self.crash_reset
            && mono >= check.at_s
        {
            self.crash_reset = None;
            self.reset_after_crash(check);
        }

        // 3b. Read the card back again after a service restart.
        if let Some(due) = self.restart_check.take_if(|c| mono >= c.check.at_s)
            && due.tuning_revision == self.tuning_revision
        {
            self.restore_recorded_tuning(due.record, due.check.retries_left);
        }

        // 3c. A display-driver reload resets the curve: read it back once the adapter settles.
        if self.display_reloads.drain_reloads() > 0 {
            info!(
                settle_s = DRIVER_RELOAD_SETTLE_S,
                "NVIDIA display adapter arrived (driver reload); reading the curve back"
            );
            self.reload_check = Some(ReloadCheck {
                at_s: mono.saturating_add(DRIVER_RELOAD_SETTLE_S),
                retries_left: DRIVER_RELOAD_RETRIES,
            });
        }
        if let Some(check) = self.reload_check
            && mono >= check.at_s
        {
            self.reload_check = None;
            self.handle_driver_reload(check);
        }

        // 4. Fire pending logon/resume auto-apply when countdown reaches zero.
        if let Some(pending) = self.pending_auto_apply
            && mono >= pending.trigger_at_s
        {
            self.pending_auto_apply = None;
            self.execute_scheduled_daily_apply(pending.reason);
        }

        // 5. Event-scheduled components manifest check (+ automatic updates). The manager
        //    rate-limits it to once an hour; a failed check waits for the next event. A CPU
        //    sensors install that waited for a restart goes first (it needs the PawnIO driver
        //    running, which a restart brings). While that install or any other operation runs,
        //    the check stays pending and runs on the first tick after it finishes.
        if let Some(at) = self.pending_update_check_at_s
            && mono >= at
        {
            if !matches!(self.acl.verify_storage_health(), StorageHealth::Healthy) {
                self.pending_update_check_at_s = None;
                info!("skipping the components manifest check because storage is not healthy");
            } else {
                self.components.resume_pending_install();
                if self.components.activity().is_none() {
                    self.pending_update_check_at_s = None;
                    self.components.check_if_due();
                }
            }
        }
    }

    /// Remember the newest driver-reset time for the benchmark engine (`GetState`).
    fn record_last_driver_reset(&mut self, events: &[millivolt_shared::TdrEvent], now: u64) {
        let newest = events
            .iter()
            .map(|ev| {
                if ev.timestamp_unix_s > 0 {
                    ev.timestamp_unix_s
                } else {
                    now
                }
            })
            .max();
        if newest > self.system_events.last_driver_reset_unix_s {
            self.system_events.schema_version = STATE_SCHEMA_VERSION;
            self.system_events.last_driver_reset_unix_s = newest;
            if let Err(e) = self.storage.save_system_events(&self.system_events) {
                warn!(error = %e, "failed to save the last driver reset time");
            }
        }
    }

    /// `VerifyActiveTuning`: read the live curve and compare it with what the service
    /// applied for the current `active_tuning`. Stock expects a stock read-back.
    fn handle_verify_active_tuning(
        &mut self,
        gpu: millivolt_shared::GpuSelector,
    ) -> Result<ServiceResponse, ServiceError> {
        validate_gpu_selector(gpu).map_err(validation_err)?;
        self.require_healthy_storage()?;
        let status = self.tuner.status(gpu)?;
        let verdict: Result<(), String> = match (&self.active_tuning, &self.applied_tuning) {
            (ActiveTuningState::Stock, _) => {
                if status.is_stock {
                    Ok(())
                } else {
                    Err("expected stock, but the GPU carries a tuned curve".into())
                }
            }
            (ActiveTuningState::ApplyMismatch { detail, .. }, _) => Err(detail.clone()),
            (_, Some(applied)) => {
                self.verify_recorded(self.session_profile.as_ref(), applied, &status.tuning)
            }
            (_, None) => Err("no applied tuning was recorded".into()),
        };
        let (matched, detail) = match verdict {
            Ok(()) => (true, None),
            Err(detail) => {
                if let ActiveTuningState::SessionActive { profile_id }
                | ActiveTuningState::DailyActive { profile_id } = &self.active_tuning
                {
                    warn!(profile_id = %profile_id, detail = %detail, "read-back no longer matches the applied tuning");
                    let profile_id = profile_id.clone();
                    if matches!(self.active_tuning, ActiveTuningState::DailyActive { .. }) {
                        self.close_daily_run_cleanly()?;
                    }
                    self.set_active_tuning(
                        ActiveTuningState::ApplyMismatch {
                            profile_id,
                            detail: detail.clone(),
                        },
                        None,
                    );
                }
                (false, Some(detail))
            }
        };
        Ok(ServiceResponse::TuningVerified {
            matched,
            detail,
            state: Box::new(self.state()),
        })
    }

    /// Process a single typed [`ServiceRequest`] after the pipe handshake.
    pub fn handle_request(
        &mut self,
        request: ServiceRequest,
        is_active_console_session: bool,
    ) -> ServiceResponse {
        if request.is_mutating() && self.stopping {
            warn!(
                ?request,
                "rejected mutating request during service shutdown"
            );
            return ServiceResponse::Error {
                error: ServiceError::Internal {
                    message: "Millivolt service is shutting down".into(),
                },
            };
        }

        if request.is_mutating() && !is_active_console_session {
            warn!(
                ?request,
                "rejected mutating request from non-console session"
            );
            return ServiceResponse::Error {
                error: ServiceError::UnauthorizedSession,
            };
        }

        match self.dispatch_request(request) {
            Ok(resp) => resp,
            Err(error) => ServiceResponse::Error { error },
        }
    }

    fn dispatch_request(
        &mut self,
        request: ServiceRequest,
    ) -> Result<ServiceResponse, ServiceError> {
        match request {
            ServiceRequest::Hello { .. } => Ok(ServiceResponse::HelloAck {
                protocol_version: millivolt_shared::PROTOCOL_VERSION,
                service_version: env!("CARGO_PKG_VERSION").to_string(),
            }),
            ServiceRequest::GetState => Ok(ServiceResponse::State {
                state: Box::new(self.state()),
            }),
            ServiceRequest::GetReferenceCurve { gpu } => {
                validate_gpu_selector(gpu).map_err(validation_err)?;
                self.require_healthy_storage()?;
                let stored = self.storage.load_reference_curve(gpu).into_value();
                let curve = stored.ok_or_else(|| ServiceError::Validation {
                    message: "No saved reference curve for this graphics card.".into(),
                })?;
                Ok(ServiceResponse::ReferenceCurve {
                    curve: Box::new(curve),
                })
            }
            ServiceRequest::GetTunerStatus { gpu } => {
                validate_gpu_selector(gpu).map_err(validation_err)?;
                self.require_healthy_storage()?;
                let status = self.tuner.status(gpu)?;
                Ok(ServiceResponse::TunerStatus {
                    status: Box::new(status),
                })
            }
            ServiceRequest::ApplyProfile { profile, mode } => {
                self.handle_apply_profile(profile, mode)
            }
            ServiceRequest::ApplyProfileIfRevision {
                profile,
                mode,
                expected_revision,
            } => {
                if self.tuning_revision != expected_revision {
                    return Err(ServiceError::StaleTuningRevision {
                        expected: expected_revision,
                        current: self.tuning_revision,
                    });
                }
                self.handle_apply_profile(*profile, mode)
            }
            ServiceRequest::ResetToStock { gpu } => self.handle_reset_to_stock(gpu),
            ServiceRequest::ResetToStockIfRevision {
                gpu,
                expected_revision,
            } => {
                if self.tuning_revision != expected_revision {
                    return Err(ServiceError::StaleTuningRevision {
                        expected: expected_revision,
                        current: self.tuning_revision,
                    });
                }
                self.handle_reset_to_stock(gpu)
            }
            ServiceRequest::CaptureReferenceCurve { gpu } => {
                validate_gpu_selector(gpu).map_err(validation_err)?;
                self.require_healthy_storage()?;
                if !matches!(self.active_tuning, ActiveTuningState::Stock) {
                    return Err(ServiceError::ReferenceCaptureRequiresStock);
                }
                let live = self.tuner.status(gpu)?;
                if !live.is_stock {
                    return Err(ServiceError::ReferenceCaptureRequiresStock);
                }
                let curve = self.tuner.capture_reference_curve(gpu)?;
                self.storage.save_reference_curve(gpu, &curve)?;
                if gpu == millivolt_shared::GpuSelector::Index(0) {
                    self.reference_curve_stored = true;
                }
                // An everyday profile made from the earlier curve can't be applied any more.
                // Pause it, so sign-in stays at Stock instead of failing to apply it.
                if !self.daily.paused
                    && self.daily.profile.as_ref().is_some_and(|p| {
                        p.gpu == gpu && !millivolt_shared::adaptive::made_from(&curve, p)
                    })
                {
                    warn!(
                        "the everyday profile was made from an earlier reference curve; pausing it"
                    );
                    self.update_daily(|next| next.paused = true)?;
                }
                Ok(ServiceResponse::ReferenceCurve {
                    curve: Box::new(curve),
                })
            }
            ServiceRequest::SkipNextAutoApply => {
                if self.cancel_auto_apply() {
                    info!("cancelled pending auto-apply via SkipNextAutoApply");
                }
                Ok(ServiceResponse::Ok {
                    state: Box::new(self.state()),
                })
            }
            ServiceRequest::SetAutoApply {
                enabled,
                logon_delay_s,
                on_resume,
            } => {
                let settings = AutoApplySettings {
                    enabled,
                    logon_delay_s,
                    on_resume,
                };
                validate_auto_apply(&settings).map_err(validation_err)?;
                self.update_daily(|next| next.auto_apply = settings)?;
                if !enabled {
                    self.cancel_auto_apply();
                }
                Ok(ServiceResponse::Ok {
                    state: Box::new(self.state()),
                })
            }
            ServiceRequest::EnterSafeMode => {
                self.cancel_auto_apply();
                let profile = self.daily.profile.as_ref().map(|p| p.id.clone());
                self.reset_for_safety(DRIVER_RELOAD_RETRIES);
                self.close_daily_run_cleanly()?;
                let mut next_journal = self.journal.clone();
                next_journal.safe_mode = Some(PersistedSafeMode {
                    reason: SafeModeReason::Manual,
                    profile,
                    entered_at_unix_s: self.clock.now_unix_s(),
                });
                self.storage.save_journal(&next_journal)?;
                self.journal = next_journal;
                Ok(ServiceResponse::Ok {
                    state: Box::new(self.state()),
                })
            }
            ServiceRequest::ClearSafeMode => {
                self.require_healthy_storage()?;
                if self.journal.safe_mode.is_some() {
                    self.cancel_auto_apply();
                    self.update_daily(|next| next.paused = true)?;
                    self.reset_to_confirmed_stock(millivolt_shared::GpuSelector::Index(0))?;
                }
                let mut next_journal = self.journal.clone();
                next_journal.safe_mode = None;
                next_journal.incidents.clear();
                next_journal.clean_streak_daily_s = 0;
                self.storage.save_journal(&next_journal)?;
                self.journal = next_journal;
                self.last_tdr_counted = None;
                Ok(ServiceResponse::Ok {
                    state: Box::new(self.state()),
                })
            }
            ServiceRequest::ReadCpuSensors => {
                let reading = self.cpu_reader.read_sensors();
                Ok(ServiceResponse::CpuSensors { reading })
            }
            // Served by the pipe connection that owns the capture; here there is none.
            ServiceRequest::ReadGameFrames { .. } => Ok(ServiceResponse::GameFrames {
                frames: Default::default(),
            }),
            ServiceRequest::GetComponentStatuses => Ok(ServiceResponse::ComponentStatuses {
                overview: Box::new(self.components.overview()),
            }),
            ServiceRequest::InstallComponent { component } => {
                self.require_healthy_storage()?;
                self.components.start_install(component)?;
                Ok(ServiceResponse::ComponentOperationStarted {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::RollbackComponent { component } => {
                self.require_healthy_storage()?;
                self.components.start_rollback(component)?;
                Ok(ServiceResponse::ComponentOperationStarted {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::RemoveComponent { component } => {
                self.require_healthy_storage()?;
                self.components.start_remove(component)?;
                Ok(ServiceResponse::ComponentOperationStarted {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::InstallCpuSensors {} => {
                self.require_healthy_storage()?;
                self.components.start_install_cpu_sensors()?;
                Ok(ServiceResponse::ComponentOperationStarted {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::RefreshComponentManifest => {
                self.require_healthy_storage()?;
                self.components.start_refresh_manifest()?;
                Ok(ServiceResponse::ComponentOperationStarted {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::SetAutoUpdate { enabled } => {
                self.require_healthy_storage()?;
                self.components.set_auto_update(enabled)?;
                // The user chose again, so the lost choice no longer matters.
                self.forget_recovery(|f| f == StateFileKind::UpdateSettings);
                Ok(ServiceResponse::ComponentStatuses {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::DismissFileRecovery {} => {
                self.update_daily(|next| next.file_recovery.clear())?;
                Ok(ServiceResponse::Ok {
                    state: Box::new(self.state()),
                })
            }
            ServiceRequest::VerifyActiveTuning { gpu } => self.handle_verify_active_tuning(gpu),
        }
    }

    fn handle_reset_to_stock(
        &mut self,
        gpu: millivolt_shared::GpuSelector,
    ) -> Result<ServiceResponse, ServiceError> {
        validate_gpu_selector(gpu).map_err(validation_err)?;
        self.require_healthy_storage()?;
        self.cancel_auto_apply();
        self.reset_to_confirmed_stock(gpu)?;
        self.close_daily_run_cleanly()?;
        // Also when a driver reset paused it: Stock is now the user's own choice.
        if self.daily.profile.is_some() && (!self.daily.paused || self.daily.paused_by_reset) {
            self.update_daily(|next| {
                next.paused = true;
                next.paused_by_reset = false;
            })?;
        }
        Ok(ServiceResponse::Ok {
            state: Box::new(self.state()),
        })
    }

    fn handle_apply_profile(
        &mut self,
        profile: TuningProfile,
        mode: ApplyMode,
    ) -> Result<ServiceResponse, ServiceError> {
        if self.journal.safe_mode.is_some() {
            return Err(ServiceError::SafeModeActive);
        }
        self.require_healthy_storage()?;

        let ref_curve = self.storage.load_reference_curve(profile.gpu).into_value();
        validate_profile(&profile, ref_curve.as_ref()).map_err(validation_err)?;
        if matches!(
            profile.curve,
            millivolt_shared::CurveSpec::AdaptiveV1 { .. }
        ) && ref_curve.is_none()
        {
            return Err(ServiceError::Validation {
                message: "Capture a reference curve before adaptive tuning.".into(),
            });
        }

        // Any explicit apply cancels a pending delayed auto-apply.
        self.cancel_auto_apply();

        if profile.is_stock() {
            let status = self.reset_to_confirmed_stock(profile.gpu)?;
            // A Stock baseline can start while the previous Daily apply is settling.
            self.storage.remove_applying_lock()?;
            self.pending_lock_clear_at_s = None;
            self.close_daily_run_cleanly()?;
            if mode == ApplyMode::Daily {
                self.update_daily(|next| {
                    next.profile = None;
                    next.paused = false;
                })?;
            }
            let result = millivolt_shared::TunerApplyResult {
                applied_tuning: status.tuning.clone(),
                readback_matched: status.is_stock,
                mismatch_detail: None,
                verified_status: status,
            };
            return Ok(ServiceResponse::ApplyResult {
                result: Box::new(result),
                state: Box::new(self.state()),
            });
        }

        match mode {
            ApplyMode::Session => {
                // Benchmarks/Session runs never count toward Daily safety counters. A Daily
                // apply still in its settle window was already confirmed by its read-back, so its
                // lock goes too: a crash under the Session profile must not count against it.
                self.storage.remove_applying_lock()?;
                self.pending_lock_clear_at_s = None;
                let prev_state = self.active_tuning.clone();
                let prev_applied = self.applied_tuning.clone();
                let prev_session = self.session_profile.clone();
                self.close_daily_run_cleanly()?;
                let res = match self.apply_validated(&profile) {
                    Ok(res) => res,
                    Err(error) => {
                        if matches!(error, ServiceError::ApplyMismatch { .. })
                            || !self.reconcile_unchanged_after_failed_apply(
                                profile.gpu,
                                &prev_state,
                                prev_applied.as_ref(),
                                prev_session.as_ref(),
                            )
                        {
                            self.set_active_tuning(
                                ActiveTuningState::ApplyMismatch {
                                    profile_id: profile.id.clone(),
                                    detail: error.to_string(),
                                },
                                None,
                            );
                        }
                        return Err(error);
                    }
                };
                if res.readback_matched {
                    self.session_profile = Some(profile.clone());
                    self.set_active_tuning(
                        ActiveTuningState::SessionActive {
                            profile_id: profile.id.clone(),
                        },
                        Some(res.applied_tuning.clone()),
                    );
                    Ok(ServiceResponse::ApplyResult {
                        result: Box::new(res),
                        state: Box::new(self.state()),
                    })
                } else {
                    let detail = res
                        .mismatch_detail
                        .unwrap_or_else(|| "read-back curve did not match applied curve".into());
                    self.set_active_tuning(
                        ActiveTuningState::ApplyMismatch {
                            profile_id: profile.id.clone(),
                            detail: detail.clone(),
                        },
                        None,
                    );
                    Err(ServiceError::ApplyMismatch { detail })
                }
            }
            ApplyMode::Daily => {
                let res = self.apply_daily_internal(&profile, true)?;
                Ok(ServiceResponse::ApplyResult {
                    result: Box::new(res),
                    state: Box::new(self.state()),
                })
            }
        }
    }

    fn forget_recovery(&mut self, file: impl Fn(StateFileKind) -> bool) {
        if self.daily.file_recovery.iter().any(|r| file(r.file))
            && let Err(e) = self.update_daily(|next| next.file_recovery.retain(|r| !file(r.file)))
        {
            warn!(error = %e, "couldn't forget the recovered file");
        }
    }

    /// Publish only the settings that a service restart would read back.
    fn update_daily(&mut self, edit: impl FnOnce(&mut DailyStore)) -> Result<(), ServiceError> {
        let mut next = self.daily.clone();
        edit(&mut next);
        next.paused_by_reset &= next.paused && next.profile.is_some();
        self.storage.save_daily(&next)?;
        self.daily = next;
        Ok(())
    }

    fn execute_scheduled_daily_apply(&mut self, reason: PendingApplyReason) {
        if self.daily.paused
            || matches!(self.active_tuning, ActiveTuningState::ApplyMismatch { .. })
        {
            return;
        }
        let Some(profile) = self.daily.profile.clone() else {
            return;
        };
        if self.journal.safe_mode.is_some() {
            return;
        }
        if self.tdr.monitoring_error().is_some() {
            self.deferred_auto_apply = Some(reason);
            warn!(
                ?reason,
                "deferred scheduled Daily auto-apply because driver-reset monitoring is unavailable"
            );
            return;
        }
        if let Err(e) = self.require_healthy_storage() {
            error!(?reason, error = %e, "refused scheduled Daily auto-apply due to insecure storage");
            return;
        }
        info!(?reason, profile_id = %profile.id, "executing scheduled Daily profile apply");
        if let Err(e) = self.apply_daily_internal(&profile, false) {
            error!(?reason, profile_id = %profile.id, error = %e, "scheduled Daily apply failed (not retrying in a loop)");
        }
    }

    fn verify_recorded(
        &self,
        session: Option<&TuningProfile>,
        applied: &millivolt_shared::TuningDocument,
        live: &millivolt_shared::TuningDocument,
    ) -> Result<(), String> {
        if matches!(
            session.or(self.daily.profile.as_ref()).map(|p| &p.curve),
            Some(millivolt_shared::CurveSpec::AdaptiveV1 { .. })
        ) {
            millivolt_tuner::verify_adaptive(applied, live)
        } else {
            millivolt_tuner::verify_readback_matches(applied, live)
        }
    }

    fn apply_validated(
        &self,
        profile: &TuningProfile,
    ) -> Result<millivolt_shared::TunerApplyResult, ServiceError> {
        if matches!(
            profile.curve,
            millivolt_shared::CurveSpec::AdaptiveV1 { .. }
        ) {
            let reference = self
                .storage
                .load_reference_curve(profile.gpu)
                .into_value()
                .ok_or_else(|| ServiceError::Validation {
                    message: "Capture a reference curve before adaptive tuning.".into(),
                })?;
            validate_profile(profile, Some(&reference)).map_err(validation_err)?;
            self.tuner.apply_adaptive(profile, &reference)
        } else {
            self.tuner.apply(profile)
        }
    }

    /// Read the GPU once after a failed apply: if it still carries the previous confirmed state,
    /// keep that state (and reopen the Daily run if it was DailyActive) instead of marking a
    /// mismatch for an error that never touched the card.
    fn reconcile_unchanged_after_failed_apply(
        &mut self,
        gpu: millivolt_shared::GpuSelector,
        prev_state: &ActiveTuningState,
        prev_applied: Option<&TuningDocument>,
        prev_session: Option<&TuningProfile>,
    ) -> bool {
        let Ok(status) = self.tuner.status(gpu) else {
            return false;
        };
        match prev_state {
            ActiveTuningState::Stock if status.is_stock => {
                self.set_active_tuning(ActiveTuningState::Stock, None);
                true
            }
            ActiveTuningState::SessionActive { .. } | ActiveTuningState::DailyActive { .. }
                if !status.is_stock =>
            {
                let Some(applied) = prev_applied else {
                    return false;
                };
                if self
                    .verify_recorded(prev_session, applied, &status.tuning)
                    .is_err()
                {
                    return false;
                }
                if let ActiveTuningState::DailyActive { profile_id } = prev_state {
                    let now = self.clock.now_unix_s();
                    self.accounted_awake_s = self.clock.awake_ms().map(|ms| ms / 1_000);
                    self.journal.active_run = Some(ActiveDailyRun {
                        profile_id: profile_id.clone(),
                        active_since_unix_s: now,
                        last_accounted_unix_s: now,
                        clean_shutdown: false,
                    });
                    let _ = self.storage.save_journal(&self.journal);
                }
                self.session_profile = prev_session.cloned();
                self.set_active_tuning(prev_state.clone(), Some(applied.clone()));
                true
            }
            _ => false,
        }
    }

    fn apply_daily_internal(
        &mut self,
        profile: &TuningProfile,
        persist_daily_profile: bool,
    ) -> Result<millivolt_shared::TunerApplyResult, ServiceError> {
        let reference = self.storage.load_reference_curve(profile.gpu).into_value();
        validate_profile(profile, reference.as_ref()).map_err(validation_err)?;

        let before_apply_ts = self.clock.now_unix_s();
        let prev_state = self.active_tuning.clone();
        let prev_applied = self.applied_tuning.clone();
        let prev_session = self.session_profile.clone();

        // Write applying.lock immediately before invoking the tuner.
        self.storage.write_applying_lock(&ApplyingLock {
            schema_version: STATE_SCHEMA_VERSION,
            profile_id: profile.id.clone(),
            started_at_unix_s: before_apply_ts,
        })?;

        let apply_res = match self.apply_validated(profile) {
            Ok(res) => res,
            Err(e) => {
                let tdr_during_apply = self.check_tdr_during_daily_apply(profile, before_apply_ts);
                let _ = self.close_daily_run_cleanly();
                if tdr_during_apply {
                    // Counted above; the reset to Stock cleared the lock if it was confirmed.
                } else if !matches!(e, ServiceError::ApplyMismatch { .. })
                    && self.reconcile_unchanged_after_failed_apply(
                        profile.gpu,
                        &prev_state,
                        prev_applied.as_ref(),
                        prev_session.as_ref(),
                    )
                {
                    self.pending_lock_clear_at_s = None;
                    let _ = self.storage.remove_applying_lock();
                } else {
                    self.set_active_tuning(
                        ActiveTuningState::ApplyMismatch {
                            profile_id: profile.id.clone(),
                            detail: format!("apply failed: {e}"),
                        },
                        None,
                    );
                    if !matches!(e, ServiceError::ApplyMismatch { .. }) {
                        // A failure is recorded in the state and keeps the lock.
                        let _ = self.reset_to_confirmed_stock(profile.gpu);
                    }
                }
                return Err(e);
            }
        };

        if !apply_res.readback_matched {
            let tdr_during_apply = self.check_tdr_during_daily_apply(profile, before_apply_ts);
            let _ = self.close_daily_run_cleanly();
            let detail = apply_res
                .mismatch_detail
                .unwrap_or_else(|| "read-back curve did not match applied curve".into());
            if !tdr_during_apply {
                self.pending_lock_clear_at_s = None;
                let _ = self.storage.remove_applying_lock();
                self.set_active_tuning(
                    ActiveTuningState::ApplyMismatch {
                        profile_id: profile.id.clone(),
                        detail: detail.clone(),
                    },
                    None,
                );
            }
            return Err(ServiceError::ApplyMismatch { detail });
        }

        let after_now = self.clock.now_unix_s();
        let after_mono = self.monotonic_s();

        // Stage and persist daily + journal before committing DailyActive. If a durable write
        // fails after the GPU was already tuned, pause automatic applies in memory and attempt a
        // confirmed Stock reset so the card never stays tuned while state says Stock.
        let save_result = (|| -> Result<RunJournal, ServiceError> {
            let mut next_journal = self.journal.clone();
            next_journal.active_run = Some(ActiveDailyRun {
                profile_id: profile.id.clone(),
                active_since_unix_s: before_apply_ts,
                last_accounted_unix_s: after_now,
                clean_shutdown: false,
            });
            Self::ensure_track_entry(&mut next_journal, profile, after_now, true);
            self.storage.save_journal(&next_journal)?;
            // Last, so a profile whose apply returns an error is never applied at sign-in.
            if persist_daily_profile
                && let Err(e) = self.update_daily(|next| {
                    next.profile = Some(profile.clone());
                    next.paused = false;
                })
            {
                if let Err(e) = self.storage.save_journal(&self.journal) {
                    error!(error = %e, "failed to take back the recorded Daily run");
                }
                return Err(e);
            }
            Ok(next_journal)
        })();

        let next_journal = match save_result {
            Ok(journal) => journal,
            Err(save_err) => {
                self.cancel_auto_apply();
                self.daily.paused = true;
                self.set_active_tuning(
                    ActiveTuningState::ApplyMismatch {
                        profile_id: profile.id.clone(),
                        detail: format!("failed to persist applied everyday profile: {save_err}"),
                    },
                    None,
                );
                match self.reset_to_confirmed_stock(profile.gpu) {
                    Ok(_) => {
                        if let Err(e) = self.close_daily_run_cleanly() {
                            warn!(error = %e, "failed to close the Daily run after a failed save");
                        }
                        return Err(save_err);
                    }
                    Err(reset_err) => {
                        // Keep applying.lock on disk as a recovery marker for the next start.
                        return Err(ServiceError::Persistence {
                            message: format!(
                                "{save_err}; rollback to Stock also failed: {reset_err}"
                            ),
                        });
                    }
                }
            }
        };

        self.journal = next_journal;
        self.last_tdr_counted = None;
        self.accounted_awake_s = self.clock.awake_ms().map(|ms| ms / 1_000);
        self.set_active_tuning(
            ActiveTuningState::DailyActive {
                profile_id: profile.id.clone(),
            },
            Some(apply_res.applied_tuning.clone()),
        );
        // Keep applying.lock for the 15 s settle window, then delete on tick().
        self.pending_lock_clear_at_s = Some(after_mono.saturating_add(APPLY_LOCK_SETTLE_S));

        Ok(apply_res)
    }

    /// Count the driver resets logged since `since` against an everyday profile and pause it. One
    /// reset logs several events, so those within 30 s count once. Returns whether any counted
    /// and whether that trips Safe Mode; the caller saves the journal and resets the card.
    fn count_driver_resets(
        &mut self,
        events: &[millivolt_shared::TdrEvent],
        since: u64,
        profile_id: &ProfileId,
        profile: Option<&TuningProfile>,
    ) -> (bool, bool) {
        let now = self.clock.now_unix_s();
        let mono = self.monotonic_s();
        let mut counted = false;
        for ev in events {
            let event_ts = if ev.timestamp_unix_s > 0 {
                ev.timestamp_unix_s
            } else {
                now
            };
            if event_ts < since {
                info!(kind = ?ev.kind, event_ts, since, "ignoring TDR event from before the Daily profile was applied");
                continue;
            }
            if let Some((last_mono, last_ts)) = self.last_tdr_counted
                && mono.saturating_sub(last_mono) < TDR_DEBOUNCE_S
                && event_ts.saturating_sub(last_ts) < TDR_DEBOUNCE_S
            {
                info!(kind = ?ev.kind, "debounced duplicate TDR event within 30s window");
                continue;
            }
            self.last_tdr_counted = Some((mono, event_ts));
            self.cancel_auto_apply();
            counted = true;
            if let Err(e) = self.update_daily(|next| {
                next.paused = true;
                next.paused_by_reset = true;
            }) {
                self.daily.paused = true;
                self.daily.paused_by_reset = true;
                error!(error = %e, "could not persist reset suspension");
            }
            warn!(kind = ?ev.kind, profile = %profile_id, "counted display-driver reset of the Daily profile");
            if Self::record_incident_in_journal(
                &mut self.journal,
                IncidentKind::DriverReset,
                event_ts,
                Some(profile_id.clone()),
                profile,
            ) {
                return (true, true);
            }
        }
        (counted, false)
    }

    /// Check whether a display-driver reset occurred while an everyday apply was running.
    fn check_tdr_during_daily_apply(
        &mut self,
        profile: &TuningProfile,
        before_apply_ts: u64,
    ) -> bool {
        let now = self.clock.now_unix_s();
        let events = self.tdr.drain_events();
        if events.is_empty() {
            return false;
        }
        self.record_last_driver_reset(&events, now);
        // A new apply, so a reset during it is never a repeat of one counted before it.
        self.last_tdr_counted = None;
        let (counted, tripped) =
            self.count_driver_resets(&events, before_apply_ts, &profile.id, Some(profile));
        if tripped {
            self.handle_safe_mode_trip();
        } else if counted {
            if let Err(e) = self.storage.save_journal(&self.journal) {
                error!(error = %e, "failed to save journal after apply TDR event");
            }
            self.reset_for_safety(DRIVER_RELOAD_RETRIES);
        }
        counted
    }

    /// Sets the active tuning and persists it for a later service restart in the same boot.
    /// Resets the GPU and records Stock only when the read-back confirms it. Only then does
    /// `applying.lock` go: until then a crash can still come from the settings on the card. When
    /// the reset fails or the card still carries a curve, the state becomes `ApplyMismatch` for
    /// the profile that was active (so no surface claims Stock) and the error is returned.
    fn reset_to_confirmed_stock(
        &mut self,
        gpu: millivolt_shared::GpuSelector,
    ) -> Result<millivolt_shared::TunerStatus, ServiceError> {
        match reset_and_confirm(self.tuner.as_ref(), gpu) {
            Ok(status) => {
                self.crash_reset = None;
                self.set_active_tuning(ActiveTuningState::Stock, None);
                self.pending_lock_clear_at_s = None;
                if let Err(e) = self.storage.remove_applying_lock() {
                    warn!(error = %e, "failed to remove applying.lock at confirmed Stock");
                }
                Ok(status)
            }
            Err(e) => {
                let profile = self
                    .active_profile_id()
                    .or_else(|| self.daily.profile.as_ref().map(|p| p.id.clone()));
                self.mark_reset_unconfirmed(&format!("reset to stock failed: {e}"), profile);
                Err(e)
            }
        }
    }

    /// Records that the card could not be confirmed at stock. Without any profile to name, the
    /// previous state is kept; the caller reports the error.
    fn mark_reset_unconfirmed(&mut self, detail: &str, profile: Option<ProfileId>) {
        let Some(profile_id) = profile.or_else(|| self.active_profile_id()) else {
            return;
        };
        self.set_active_tuning(
            ActiveTuningState::ApplyMismatch {
                profile_id,
                detail: detail.to_string(),
            },
            None,
        );
    }

    fn active_profile_id(&self) -> Option<ProfileId> {
        match &self.active_tuning {
            ActiveTuningState::Stock => None,
            ActiveTuningState::SessionActive { profile_id }
            | ActiveTuningState::DailyActive { profile_id }
            | ActiveTuningState::ApplyMismatch { profile_id, .. } => Some(profile_id.clone()),
        }
    }

    fn set_active_tuning(&mut self, state: ActiveTuningState, applied: Option<TuningDocument>) {
        let keeps_session_profile = matches!(&state,
            ActiveTuningState::SessionActive { profile_id }
                if self.session_profile.as_ref().is_some_and(|p| &p.id == profile_id));
        if !keeps_session_profile {
            self.session_profile = None;
        }
        self.tuning_revision = self.tuning_revision.saturating_add(1);
        self.active_tuning = state;
        self.applied_tuning = applied;
        self.persist_active_tuning();
    }

    fn persist_active_tuning(&self) {
        let record = ActiveTuningRecord {
            schema_version: STATE_SCHEMA_VERSION,
            active_tuning: self.active_tuning.clone(),
            applied_tuning: self.applied_tuning.clone(),
            session_profile: self.session_profile.clone(),
            tuning_revision: self.tuning_revision,
        };
        if let Err(e) = self.storage.save_active_tuning(&record) {
            warn!(error = %e, "failed to persist active-tuning.json");
        }
    }

    /// Call once at service start, before serving requests.
    ///
    /// The first start since boot records Stock: every boot starts at stock. Any later
    /// start this boot (an update, a reinstall, failure recovery) restores the tuning the previous
    /// instance recorded, but only after a read-only `status` read-back confirms the GPU still
    /// carries it. Nothing is applied here. A restored Daily profile is tracked by the safety
    /// journal again, so crashes after the restart still count.
    pub fn on_service_start(&mut self, first_start_this_boot: bool) {
        self.record_service_start_events(first_start_this_boot);
        let loaded = self.storage.load_active_tuning();
        let prev_rev = match &loaded {
            Loaded::Current(r) | Loaded::Restored(r, _) => r.tuning_revision,
            Loaded::Missing | Loaded::Lost(_) => 0,
        };
        // Advance past any previously persisted revision so a restart never reuses an old owner token.
        self.tuning_revision = self.tuning_revision.max(prev_rev.saturating_add(1));
        if first_start_this_boot {
            self.persist_active_tuning();
            return;
        }
        // The read-back below decides whether a record, also a restored one, is still true.
        let record = match loaded {
            Loaded::Current(record) | Loaded::Restored(record, _) => record,
            Loaded::Missing => return,
            Loaded::Lost(_) => {
                let profile_id = self
                    .daily
                    .profile
                    .as_ref()
                    .map(|p| p.id.clone())
                    .unwrap_or_else(|| ProfileId::new("unknown").expect("fixed profile ID"));
                // The card may still carry a curve. Say so unless the read-back shows stock.
                ActiveTuningRecord {
                    schema_version: STATE_SCHEMA_VERSION,
                    active_tuning: ActiveTuningState::ApplyMismatch {
                        profile_id,
                        detail: "what was applied before the service restart could not be read"
                            .into(),
                    },
                    applied_tuning: None,
                    session_profile: None,
                    tuning_revision: self.tuning_revision,
                }
            }
        };
        self.restore_recorded_tuning(record, DRIVER_RELOAD_RETRIES);
    }

    /// Take over the tuning recorded before a service restart once a read-back confirms it. A
    /// failed read-back is tried again; until then the state says the card is unconfirmed.
    fn restore_recorded_tuning(&mut self, record: ActiveTuningRecord, retries_left: u8) {
        let profile_id = match &record.active_tuning {
            ActiveTuningState::Stock => {
                self.persist_active_tuning();
                return;
            }
            ActiveTuningState::SessionActive { profile_id }
            | ActiveTuningState::DailyActive { profile_id }
            | ActiveTuningState::ApplyMismatch { profile_id, .. } => profile_id.clone(),
        };
        if let Err(e) = self.require_healthy_storage() {
            warn!(error = %e, "not reading back the GPU after the restart (storage is not healthy)");
            self.set_active_tuning(
                ActiveTuningState::ApplyMismatch {
                    profile_id,
                    detail: format!(
                        "could not verify GPU settings after restart (storage unhealthy): {e}"
                    ),
                },
                None,
            );
            return;
        }
        let gpu = self
            .daily
            .profile
            .as_ref()
            .map(|p| p.gpu)
            .unwrap_or_default();
        let status = match self.tuner.status(gpu) {
            Ok(status) => status,
            Err(e) => {
                warn!(error = %e, retries_left, "read-back after the service restart failed; keeping state unconfirmed");
                self.set_active_tuning(
                    ActiveTuningState::ApplyMismatch {
                        profile_id,
                        detail: format!("read-back after the service restart failed: {e}"),
                    },
                    None,
                );
                if self.journal.safe_mode.is_some() {
                    self.crash_reset = Some(ReloadCheck {
                        at_s: self.monotonic_s().saturating_add(DRIVER_RELOAD_RETRY_S),
                        retries_left: DRIVER_RELOAD_RETRIES,
                    });
                } else if retries_left > 0 {
                    // Another restart before the retry must still find what was applied.
                    let record = ActiveTuningRecord {
                        tuning_revision: self.tuning_revision,
                        ..record
                    };
                    if let Err(e) = self.storage.save_active_tuning(&record) {
                        warn!(error = %e, "failed to keep the recorded tuning for a retry");
                    }
                    self.restart_check = Some(RestartCheck {
                        check: ReloadCheck {
                            at_s: self.monotonic_s().saturating_add(DRIVER_RELOAD_RETRY_S),
                            retries_left: retries_left - 1,
                        },
                        record,
                        tuning_revision: self.tuning_revision,
                    });
                }
                return;
            }
        };
        if status.is_stock {
            info!(profile_id = %profile_id, "the GPU went back to stock while the service was stopped");
            self.set_active_tuning(ActiveTuningState::Stock, None);
            return;
        }
        if self.journal.safe_mode.is_some() {
            warn!(profile_id = %profile_id, "Safe Mode is on after restart, but the GPU is not at Stock; resetting");
            self.set_active_tuning(
                ActiveTuningState::ApplyMismatch {
                    profile_id,
                    detail: "Safe Mode is on, but the GPU was not at Stock after restart".into(),
                },
                None,
            );
            self.reset_for_safety(DRIVER_RELOAD_RETRIES);
            return;
        }
        let confirmed = match (&record.active_tuning, &record.applied_tuning) {
            (ActiveTuningState::ApplyMismatch { .. }, _) => Ok(()),
            (_, Some(applied)) => {
                self.verify_recorded(record.session_profile.as_ref(), applied, &status.tuning)
            }
            (_, None) => Err("no applied tuning was recorded".to_string()),
        };
        let restored = match confirmed {
            Ok(()) => record.active_tuning.clone(),
            Err(detail) => ActiveTuningState::ApplyMismatch {
                profile_id,
                detail: format!(
                    "after a service restart the GPU curve no longer matches: {detail}"
                ),
            },
        };
        if let ActiveTuningState::DailyActive { profile_id } = &restored {
            let now = self.clock.now_unix_s();
            self.accounted_awake_s = self.clock.awake_ms().map(|ms| ms / 1_000);
            self.journal.active_run = Some(ActiveDailyRun {
                profile_id: profile_id.clone(),
                active_since_unix_s: now,
                last_accounted_unix_s: now,
                clean_shutdown: false,
            });
            if let Err(e) = self.storage.save_journal(&self.journal) {
                warn!(error = %e, "failed to re-open the Daily run in journal.json");
            }
        }
        info!(tuning = ?restored, "restored the GPU tuning recorded before the service restart");
        self.session_profile = record.session_profile.clone();
        self.set_active_tuning(restored, record.applied_tuning);
    }

    fn handle_safe_mode_trip(&mut self) {
        error!("Safe Mode tripped; resetting GPU to stock and halting auto-apply");
        self.cancel_auto_apply();
        self.reset_for_safety(DRIVER_RELOAD_RETRIES);
        self.journal.active_run = None;
        if let Err(e) = self.storage.save_journal(&self.journal) {
            error!(error = %e, "failed to persist Safe Mode state to journal.json");
        }
    }

    fn close_daily_run_cleanly(&mut self) -> Result<(), ServiceError> {
        self.advance_daily_uptime();
        if let Some(run) = self.journal.active_run.take()
            && let Err(error) = self.storage.save_journal(&self.journal)
        {
            // A retry must still close the on-disk run before starting a trial.
            self.journal.active_run = Some(run);
            return Err(error);
        }
        Ok(())
    }

    fn advance_daily_uptime(&mut self) {
        if !matches!(self.active_tuning, ActiveTuningState::DailyActive { .. }) {
            return;
        }
        let now = self.clock.now_unix_s();
        let Some(ref mut run) = self.journal.active_run else {
            return;
        };
        let Some(awake) = self.clock.awake_ms().map(|ms| ms / 1_000) else {
            return;
        };
        let Some(previous) = self.accounted_awake_s.replace(awake) else {
            return;
        };
        let delta = awake.saturating_sub(previous);
        if delta == 0 {
            return;
        }
        run.last_accounted_unix_s = now;
        self.journal.total_daily_uptime_s = self.journal.total_daily_uptime_s.saturating_add(delta);
        self.journal.clean_streak_daily_s = self.journal.clean_streak_daily_s.saturating_add(delta);

        let before_len = self.journal.incidents.len();
        Self::prune_expired_incidents(&mut self.journal);

        if self.journal.clean_streak_daily_s >= CLEAN_RESET_DAILY_UPTIME_S
            && !self.journal.incidents.is_empty()
        {
            info!(
                clean_streak_s = self.journal.clean_streak_daily_s,
                "8h of crash-free Daily uptime reached; resetting safety incident counters"
            );
            self.journal.incidents.clear();
            self.journal.clean_streak_daily_s = 0;
            let _ = self.storage.save_journal(&self.journal);
        } else if self.journal.incidents.len() != before_len {
            let _ = self.storage.save_journal(&self.journal);
        }
    }

    fn require_healthy_storage(&self) -> Result<(), ServiceError> {
        match self.acl.verify_storage_health() {
            StorageHealth::Healthy => Ok(()),
            StorageHealth::Insecure { reason } => Err(ServiceError::StorageInsecure { reason }),
        }
    }

    fn active_incident_counts(&self) -> (u32, u32) {
        let now_uptime = self.journal.total_daily_uptime_s;
        let mut unclean = 0u32;
        let mut resets = 0u32;
        for inc in &self.journal.incidents {
            if now_uptime.saturating_sub(inc.daily_uptime_s_at_event)
                <= INCIDENT_WINDOW_DAILY_UPTIME_S
            {
                match inc.kind {
                    IncidentKind::UncleanStop => unclean += 1,
                    IncidentKind::DriverReset => resets += 1,
                }
            }
        }
        (unclean, resets)
    }

    /// Starts (or keeps) the track record of `profile`. An entry with different settings under
    /// the same id keeps its own history; `touch` moves the entry to the front (newest Daily profile).
    fn ensure_track_entry(
        journal: &mut RunJournal,
        profile: &TuningProfile,
        now: u64,
        touch: bool,
    ) {
        let fingerprint = tuning_fingerprint(profile);
        let pos = journal
            .track
            .iter()
            .position(|e| e.totals.profile_id == profile.id && e.fingerprint == fingerprint);
        let entry = match pos.map(|i| journal.track.remove(i)) {
            Some(e) => e,
            _ => TrackEntry {
                fingerprint,
                totals: DailyIncidentTotals {
                    profile_id: profile.id.clone(),
                    since_unix_s: now,
                    unclean_stops: 0,
                    driver_resets: 0,
                    last_incident_unix_s: None,
                },
            },
        };
        if touch || pos.is_none() {
            journal.track.insert(0, entry);
        } else if let Some(i) = pos {
            journal.track.insert(i, entry);
        }
        journal.track.truncate(MAX_TRACK_ENTRIES);
    }

    fn prune_expired_incidents(journal: &mut RunJournal) {
        let now_uptime = journal.total_daily_uptime_s;
        journal.incidents.retain(|inc| {
            now_uptime.saturating_sub(inc.daily_uptime_s_at_event) <= INCIDENT_WINDOW_DAILY_UPTIME_S
        });
    }

    /// Record an incident and return `true` if Safe Mode was tripped.
    fn record_incident_in_journal(
        journal: &mut RunJournal,
        kind: IncidentKind,
        recorded_at_unix_s: u64,
        profile: Option<ProfileId>,
        daily: Option<&TuningProfile>,
    ) -> bool {
        Self::prune_expired_incidents(journal);
        // The track keeps one entry per version of a profile. Charge the version the
        // everyday profile holds when it is the affected one, else the latest version.
        let fingerprint = daily
            .filter(|p| profile.as_ref() == Some(&p.id))
            .map(tuning_fingerprint);
        journal.incidents.push(IncidentRecord {
            kind,
            recorded_at_unix_s,
            daily_uptime_s_at_event: journal.total_daily_uptime_s,
        });
        if let Some(id) = profile.as_ref()
            && let Some(index) = fingerprint
                .and_then(|f| {
                    journal
                        .track
                        .iter()
                        .position(|e| e.totals.profile_id == *id && e.fingerprint == f)
                })
                .or_else(|| {
                    journal
                        .track
                        .iter()
                        .position(|e| e.totals.profile_id == *id)
                })
        {
            let entry = &mut journal.track[index];
            match kind {
                IncidentKind::UncleanStop => entry.totals.unclean_stops += 1,
                IncidentKind::DriverReset => entry.totals.driver_resets += 1,
            }
            entry.totals.last_incident_unix_s = Some(recorded_at_unix_s);
        }
        journal.clean_streak_daily_s = 0;

        let unclean_stops = journal
            .incidents
            .iter()
            .filter(|i| i.kind == IncidentKind::UncleanStop)
            .count() as u32;
        let driver_resets = journal
            .incidents
            .iter()
            .filter(|i| i.kind == IncidentKind::DriverReset)
            .count() as u32;

        if unclean_stops + driver_resets >= SAFE_MODE_TRIP_THRESHOLD {
            journal.safe_mode = Some(PersistedSafeMode {
                reason: SafeModeReason::CrashThresholdExceeded {
                    unclean_stops,
                    driver_resets,
                },
                profile,
                entered_at_unix_s: recorded_at_unix_s,
            });
            true
        } else {
            false
        }
    }
}

fn is_adaptive(profile: &TuningProfile) -> bool {
    matches!(
        profile.curve,
        millivolt_shared::CurveSpec::AdaptiveV1 { .. }
    )
}

fn validation_err(err: millivolt_shared::ValidationError) -> ServiceError {
    ServiceError::Validation {
        message: err.to_string(),
    }
}

/// Clears the curve and checks the read-back: a reset only counts when the card reads back at
/// stock, because the tuner can exit cleanly while the driver keeps the old curve.
pub fn reset_and_confirm<T: GpuTuner + ?Sized>(
    tuner: &T,
    gpu: millivolt_shared::GpuSelector,
) -> Result<millivolt_shared::TunerStatus, ServiceError> {
    let status = tuner.reset_to_stock(gpu)?;
    if status.is_stock {
        Ok(status)
    } else {
        Err(ServiceError::ApplyMismatch {
            detail: "the reset finished, but the GPU still reads back a tuned curve".into(),
        })
    }
}

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{
        CurveSpec, GpuSelector, MemorySpec, MockAclVerifier, MockClock, MockDisplayReloads,
        MockTdrEvents, MockTuner, MockTunerCall, TdrEvent, TdrEventKind,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    pub(super) struct TestHarness {
        pub(super) engine: ServiceEngine<MockTuner, MockClock, MockAclVerifier, MockTdrEvents>,
        pub(super) tuner: Arc<MockTuner>,
        pub(super) clock: Arc<MockClock>,
        acl: Arc<MockAclVerifier>,
        pub(super) tdr: Arc<MockTdrEvents>,
        reloads: Arc<MockDisplayReloads>,
        pub(super) state_dir: PathBuf,
    }

    impl TestHarness {
        pub(super) fn new() -> Self {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let state_dir =
                std::env::temp_dir().join(format!("mv_engine_test_{}_{}", std::process::id(), seq));
            let _ = std::fs::remove_dir_all(&state_dir);
            let tuner = Arc::new(MockTuner::new());
            let clock = Arc::new(MockClock::new(1_700_000_000));
            let acl = Arc::new(MockAclVerifier::healthy());
            let tdr = Arc::new(MockTdrEvents::new());
            let reloads = Arc::new(MockDisplayReloads::new());
            let engine = ServiceEngine::new(
                Arc::clone(&tuner),
                Arc::clone(&clock),
                Arc::clone(&acl),
                Arc::clone(&tdr),
                StateStorage::new(&state_dir),
            )
            .with_display_reloads(Arc::clone(&reloads) as Arc<dyn DisplayReloadSource>);
            Self {
                engine,
                tuner,
                clock,
                acl,
                tdr,
                reloads,
                state_dir,
            }
        }

        pub(super) fn reboot(&mut self) {
            self.engine = ServiceEngine::new(
                Arc::clone(&self.tuner),
                Arc::clone(&self.clock),
                Arc::clone(&self.acl),
                Arc::clone(&self.tdr),
                StateStorage::new(&self.state_dir),
            )
            .with_display_reloads(Arc::clone(&self.reloads) as Arc<dyn DisplayReloadSource>);
        }
    }

    impl TestHarness {
        /// A new service instance on the same GPU and state (an update, a reinstall, failure
        /// recovery when `first_start_this_boot` is false; a reboot's first start when true).
        pub(super) fn restart_service(&mut self, first_start_this_boot: bool) {
            self.reboot();
            self.engine.on_service_start(first_start_this_boot);
        }

        fn reset_to_stock(&mut self) {
            let r = self.engine.handle_request(
                ServiceRequest::ResetToStock {
                    gpu: GpuSelector::Index(0),
                },
                true,
            );
            assert!(matches!(r, ServiceResponse::Ok { .. }), "{r:?}");
        }

        pub(super) fn apply_daily_and_settle(&mut self) {
            let resp = self.engine.handle_request(
                ServiceRequest::ApplyProfile {
                    profile: daily_uv_profile(),
                    mode: ApplyMode::Daily,
                },
                true,
            );
            assert!(matches!(resp, ServiceResponse::ApplyResult { .. }));
            self.clock.advance_secs(APPLY_LOCK_SETTLE_S);
            self.engine.tick();
        }

        /// A display-driver reload: the curve goes back to stock (when `resets_curve`), the adapter
        /// arrives, and the settle time passes.
        fn driver_reload(&mut self, resets_curve: bool) {
            if resets_curve {
                self.tuner.reset_to_stock(GpuSelector::Index(0)).unwrap();
            }
            self.reloads.push();
            self.engine.tick();
            self.clock.advance_secs(DRIVER_RELOAD_SETTLE_S);
            self.engine.tick();
        }

        fn status_reads(&self) -> usize {
            self.tuner
                .calls()
                .iter()
                .filter(|c| matches!(c, MockTunerCall::Status(_)))
                .count()
        }

        pub(super) fn applied(&self) -> usize {
            self.tuner
                .calls()
                .iter()
                .filter(|c| matches!(c, MockTunerCall::Apply(_)))
                .count()
        }
    }

    impl Drop for TestHarness {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.state_dir);
        }
    }

    pub(super) fn daily_uv_profile() -> TuningProfile {
        TuningProfile {
            id: ProfileId::new("daily-925").unwrap(),
            name: "Daily 925mV".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 925,
                mhz_at_max: Some(2650),
            },
            memory: MemorySpec::Stock,
        }
    }

    #[test]
    fn adaptive_apply_requires_the_protected_reference_for_session_and_daily() {
        let mut h = TestHarness::new();
        let mut r: millivolt_shared::ReferenceCurveDocument =
            serde_json::from_str(r#"{"gpuName":"test","gpuPciIds":"ids"}"#).unwrap();
        r.curve = (0..=100)
            .map(|i| millivolt_shared::StockCurvePoint {
                mv: 500 + i * 6,
                mhz: 180 + i * 30,
            })
            .collect();
        let mut p = daily_uv_profile();
        p.curve = millivolt_shared::adaptive::request(&r, 950, 2700).unwrap();
        let apply = |mode| ServiceRequest::ApplyProfile {
            profile: p.clone(),
            mode,
        };
        h.engine.handle_request(apply(ApplyMode::Session), true);
        assert_eq!(h.applied(), 0);
        h.engine.storage.save_reference_curve(p.gpu, &r).unwrap();
        for mode in [ApplyMode::Session, ApplyMode::Daily] {
            let ServiceResponse::ApplyResult { result, .. } =
                h.engine.handle_request(apply(mode), true)
            else {
                panic!("adaptive profile refused")
            };
            assert!(result.readback_matched);
            assert_eq!(result.applied_tuning.curve.len(), 101);
        }
        r.curve[20].mhz += 1;
        h.engine.storage.save_reference_curve(p.gpu, &r).unwrap();
        h.engine.handle_request(apply(ApplyMode::Daily), true);
        assert_eq!(h.applied(), 2);
    }

    #[test]
    fn driver_reload_reapplies_the_everyday_profile_when_the_curve_is_gone() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        assert_eq!(h.applied(), 1);

        // A second arrival inside the settle time (a driver update) still means one read-back.
        h.reloads.push();
        h.engine.tick();
        h.clock.advance_secs(2);
        h.driver_reload(true);
        assert_eq!(h.applied(), 2);
        assert_eq!(
            h.engine.state().active_tuning,
            ActiveTuningState::DailyActive {
                profile_id: daily_uv_profile().id
            }
        );
        assert!(h.engine.journal.active_run.is_some());
        h.clock.advance_secs(60);
        h.engine.tick();
        assert_eq!(h.applied(), 2);
    }

    #[test]
    fn driver_reload_leaves_a_surviving_curve_alone() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.driver_reload(false);
        assert_eq!(h.applied(), 1);
        assert_eq!(
            h.engine.state().active_tuning,
            ActiveTuningState::DailyActive {
                profile_id: daily_uv_profile().id
            }
        );
    }

    #[test]
    fn driver_reload_at_stock_reads_nothing() {
        let mut h = TestHarness::new();
        h.driver_reload(false);
        assert_eq!(h.status_reads(), 0);
        assert_eq!(h.applied(), 0);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
    }

    #[test]
    fn driver_reload_never_reapplies_a_session_profile() {
        let mut h = TestHarness::new();
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Session,
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::ApplyResult { .. }));
        h.driver_reload(true);
        assert_eq!(h.applied(), 1);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
    }

    #[test]
    fn driver_reload_with_auto_apply_off_shows_stock() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine.daily.auto_apply.enabled = false;
        h.driver_reload(true);
        assert_eq!(h.applied(), 1);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(h.engine.journal.active_run.is_none());
    }

    #[test]
    fn driver_reload_retries_the_read_back_while_the_driver_starts() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.tuner.fail_next_status_calls(2);
        h.driver_reload(true);
        assert_eq!(h.applied(), 1);
        h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
        h.engine.tick();
        assert_eq!(h.applied(), 1);
        h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
        h.engine.tick();
        assert_eq!(h.applied(), 2);

        // Without an answer after every retry, nothing is claimed about the card.
        h.clock.advance_secs(APPLY_LOCK_SETTLE_S);
        h.engine.tick();
        h.tuner
            .fail_next_status_calls(u32::from(DRIVER_RELOAD_RETRIES) + 1);
        h.driver_reload(true);
        for _ in 0..DRIVER_RELOAD_RETRIES {
            h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
            h.engine.tick();
        }
        assert_eq!(h.applied(), 2);
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::ApplyMismatch { ref profile_id, .. } if *profile_id == daily_uv_profile().id
        ));
    }

    #[test]
    fn driver_reload_reports_a_changed_curve() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        let mut other = daily_uv_profile();
        other.id = ProfileId::new("other-875").unwrap();
        other.curve = CurveSpec::Custom {
            max_mv: 875,
            mhz_at_max: Some(2400),
        };
        h.tuner.apply(&other).unwrap();
        h.driver_reload(false);
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::ApplyMismatch { ref profile_id, .. } if *profile_id == daily_uv_profile().id
        ));
    }

    #[test]
    fn saving_the_session_as_everyday_replaces_the_sign_in_voltage() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        let mut profile = daily_uv_profile();
        for mode in [ApplyMode::Session, ApplyMode::Daily] {
            if mode == ApplyMode::Daily {
                profile.curve = CurveSpec::Custom {
                    max_mv: 950,
                    mhz_at_max: Some(2650),
                };
            }
            let response = h.engine.handle_request(
                ServiceRequest::ApplyProfile {
                    profile: profile.clone(),
                    mode,
                },
                true,
            );
            assert!(matches!(response, ServiceResponse::ApplyResult { .. }));
            h.clock.advance_secs(APPLY_LOCK_SETTLE_S);
            h.engine.tick();
        }
        h.engine.on_clean_shutdown();
        h.tuner.clear_calls();
        h.reboot();
        h.engine.on_session_logon();
        h.clock.advance_secs(20);
        h.engine.tick();
        assert!(h.tuner.calls().contains(&MockTunerCall::Apply(profile)));
    }

    #[test]
    fn boot_never_auto_applies_before_logon_then_honors_delay() {
        let mut h = TestHarness::new();
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::ApplyResult { .. }));
        h.clock.advance_secs(APPLY_LOCK_SETTLE_S);
        h.engine.tick();
        h.engine.on_clean_shutdown();

        // Simulate reboot: must start at Stock and NOT call tuner.apply before logon.
        h.tuner.clear_calls();
        h.reboot();
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(h.tuner.calls().is_empty());

        // First console logon schedules default 20 s countdown.
        h.engine.on_session_logon();
        assert_eq!(
            h.engine.state().safety,
            SafetyState::AutoApplyPending { seconds_left: 20 }
        );

        h.clock.advance_secs(10);
        h.engine.tick();
        assert_eq!(
            h.engine.state().safety,
            SafetyState::AutoApplyPending { seconds_left: 10 }
        );
        assert!(h.tuner.calls().is_empty());

        h.clock.advance_secs(10);
        h.engine.tick();
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::DailyActive { .. }
        ));
        assert_eq!(h.engine.state().safety, SafetyState::Normal);
        assert!(
            h.tuner
                .calls()
                .iter()
                .any(|c| matches!(c, MockTunerCall::Apply(_)))
        );
    }

    #[test]
    fn skip_next_auto_apply_cancels_logon_countdown() {
        let mut h = TestHarness::new();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        h.clock.advance_secs(APPLY_LOCK_SETTLE_S);
        h.engine.tick();
        h.engine.on_clean_shutdown();

        h.tuner.clear_calls();
        h.reboot();
        h.engine.on_session_logon();
        assert!(matches!(
            h.engine.state().safety,
            SafetyState::AutoApplyPending { .. }
        ));

        let resp = h
            .engine
            .handle_request(ServiceRequest::SkipNextAutoApply, true);
        assert!(matches!(resp, ServiceResponse::Ok { .. }));
        h.clock.advance_secs(30);
        h.engine.tick();
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(h.tuner.calls().is_empty());
    }

    #[test]
    fn failed_daily_writes_preserve_the_saved_profile_and_auto_apply_settings() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        let before = h.engine.daily.clone();
        let mut stock = daily_uv_profile();
        stock.curve = CurveSpec::Stock;
        stock.id = ProfileId::new("stock").unwrap();
        // Block only the daily file replacement, leaving journal and lock writes available.
        let path = h.state_dir.join("daily.json");
        let backup = path.with_extension("backup");
        std::fs::rename(&path, &backup).unwrap();
        std::fs::create_dir(&path).unwrap();
        for request in [
            ServiceRequest::SetAutoApply {
                enabled: !before.auto_apply.enabled,
                logon_delay_s: 15,
                on_resume: false,
            },
            ServiceRequest::ApplyProfile {
                profile: stock,
                mode: ApplyMode::Daily,
            },
        ] {
            let response = h.engine.handle_request(request, true);
            assert!(
                matches!(
                    response,
                    ServiceResponse::Error {
                        error: ServiceError::Persistence { .. }
                    }
                ),
                "{response:?}"
            );
            assert_eq!(h.engine.daily, before);
        }
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(h.engine.journal.active_run.is_none());
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(backup, path).unwrap();
        assert_eq!(h.engine.storage.load_daily(), Loaded::Current(before));
    }

    #[test]
    fn set_auto_apply_bounds_and_disable_and_resume_toggle() {
        let mut h = TestHarness::new();
        // Out-of-bounds delay > 120 must be rejected.
        let bad = h.engine.handle_request(
            ServiceRequest::SetAutoApply {
                enabled: true,
                logon_delay_s: 121,
                on_resume: true,
            },
            true,
        );
        assert!(matches!(
            bad,
            ServiceResponse::Error {
                error: ServiceError::Validation { .. }
            }
        ));

        // Apply Daily, then disable on_resume -> PBT_APMRESUMEAUTOMATIC should NOT re-apply.
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        h.engine.handle_request(
            ServiceRequest::SetAutoApply {
                enabled: true,
                logon_delay_s: 0,
                on_resume: false,
            },
            true,
        );
        h.tuner.clear_calls();
        h.engine.on_power_resume();
        h.clock.advance_secs(10);
        h.engine.tick();
        assert!(h.tuner.calls().is_empty());

        // Re-enable on_resume -> PBT_APMRESUMEAUTOMATIC re-applies after 5 s settle.
        h.engine.handle_request(
            ServiceRequest::SetAutoApply {
                enabled: true,
                logon_delay_s: 0,
                on_resume: true,
            },
            true,
        );
        h.engine.on_power_resume();
        h.clock.advance_secs(RESUME_REAPPLY_DELAY_S);
        h.engine.tick();
        assert_eq!(h.tuner.calls().len(), 1);
    }

    #[test]
    fn applying_lock_cleared_after_15s_settle_and_leftover_lock_counts_once() {
        let mut h = TestHarness::new();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        let lock_path = h.state_dir.join("applying.lock");
        assert!(
            lock_path.exists(),
            "applying.lock must exist during 15s settle"
        );

        // Crash right during the 15s settle (both lock AND unclean journal exist):
        // must count as 1 unclean stop, NOT 2!
        h.reboot();
        let st = h.engine.state();
        assert_eq!(st.unclean_stops_24h, 1);
        assert_eq!(st.safety, SafetyState::Normal);
        assert!(!lock_path.exists());

        // Now apply again and let 15 s settle elapse -> lock must disappear cleanly.
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        assert!(lock_path.exists());
        h.clock.advance_secs(APPLY_LOCK_SETTLE_S - 1);
        h.engine.tick();
        assert!(lock_path.exists());
        h.clock.advance_secs(1);
        h.engine.tick();
        assert!(!lock_path.exists());
    }

    #[test]
    fn two_unclean_stops_within_24h_daily_uptime_trip_safe_mode() {
        let mut h = TestHarness::new();
        // Crash #1
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        h.clock.advance_secs(60);
        h.engine.tick();
        h.reboot();
        assert_eq!(h.engine.state().unclean_stops_24h, 1);
        assert_eq!(h.engine.state().safety, SafetyState::Normal);

        // Crash #2 -> trips Safe Mode and actively resets GPU to stock
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        h.clock.advance_secs(60);
        h.engine.tick();
        h.tuner.clear_calls();
        h.tuner.set_next_reset_leaves_tuned();
        h.reboot();
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::ApplyMismatch { .. }
        ));
        h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
        h.engine.tick();
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(
            h.tuner
                .calls()
                .iter()
                .any(|c| matches!(c, MockTunerCall::ResetToStock(_))),
            "startup Safe Mode trip must actively reset GPU to stock"
        );
        let st = h.engine.state();
        assert!(matches!(
            st.safety,
            SafetyState::SafeMode {
                reason: SafeModeReason::CrashThresholdExceeded {
                    unclean_stops: 2,
                    driver_resets: 0
                },
                ..
            }
        ));

        // Logon auto-apply and manual ApplyProfile must be blocked until ClearSafeMode.
        h.tuner.clear_calls();
        h.engine.on_session_logon();
        h.clock.advance_secs(30);
        h.engine.tick();
        assert!(h.tuner.calls().is_empty());

        let blocked = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        assert!(matches!(
            blocked,
            ServiceResponse::Error {
                error: ServiceError::SafeModeActive
            }
        ));

        // ClearSafeMode restores Normal and resets counters.
        h.engine.handle_request(ServiceRequest::ClearSafeMode, true);
        let cleared = h.engine.state();
        assert_eq!(cleared.safety, SafetyState::Normal);
        assert_eq!(cleared.unclean_stops_24h, 0);
        assert_eq!(cleared.driver_resets_24h, 0);
        assert!(cleared.daily_paused);
        assert_eq!(cleared.active_tuning, ActiveTuningState::Stock);
    }

    #[test]
    fn counted_reset_pauses_daily_even_when_adapter_arrives() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.tuner.clear_calls();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: h.clock.now_unix_s(),
            kind: TdrEventKind::Display4101,
        });
        h.driver_reload(true);
        assert!(h.engine.state().daily_paused);
        assert_eq!(h.applied(), 0);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert_eq!(h.engine.state().daily_profile, Some(daily_uv_profile()));
    }
    #[test]
    fn tdr_watch_debounces_burst_and_trips_on_second_separate_reset() {
        let mut h = TestHarness::new();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        h.tuner.clear_calls();

        // Burst of 3 TDR events within 2 seconds -> debounced to 1 incident.
        let t0 = h.clock.now_unix_s();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: t0,
            kind: TdrEventKind::Nvlddmkm153,
        });
        h.tdr.push(TdrEvent {
            timestamp_unix_s: t0 + 1,
            kind: TdrEventKind::Nvlddmkm153,
        });
        h.tdr.push(TdrEvent {
            timestamp_unix_s: t0 + 2,
            kind: TdrEventKind::Display4101,
        });
        h.clock.advance_secs(5);
        h.engine.tick();
        assert_eq!(h.engine.state().driver_resets_24h, 1);
        assert!(h.engine.state().daily_paused);
        assert!(h.engine.state().daily_paused_by_reset);
        assert_eq!(h.engine.state().safety, SafetyState::Normal);
        // One reset is enough to take the settings off the card; the profile stays saved.
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert_eq!(h.engine.state().daily_profile, Some(daily_uv_profile()));

        // The user turns Undervolt back on, and it crashes again -> Safe Mode.
        h.clock.advance_secs(60);
        h.apply_daily_and_settle();
        assert!(!h.engine.state().daily_paused_by_reset);
        h.tuner.clear_calls();
        let t1 = h.clock.now_unix_s();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: t1,
            kind: TdrEventKind::Display4101,
        });
        h.engine.tick();
        assert!(matches!(
            h.engine.state().safety,
            SafetyState::SafeMode {
                reason: SafeModeReason::CrashThresholdExceeded {
                    unclean_stops: 0,
                    driver_resets: 2
                },
                ..
            }
        ));
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(
            h.tuner
                .calls()
                .iter()
                .any(|c| matches!(c, MockTunerCall::ResetToStock(_)))
        );
    }

    #[test]
    fn two_resets_read_together_still_enter_safe_mode() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.clock.advance_secs(60);
        let now = h.clock.now_unix_s();
        for timestamp_unix_s in [now - 40, now] {
            h.tdr.push(TdrEvent {
                timestamp_unix_s,
                kind: TdrEventKind::Display4101,
            });
        }
        h.engine.tick();
        assert!(matches!(
            h.engine.state().safety,
            SafetyState::SafeMode { .. }
        ));
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
    }

    #[test]
    fn safe_mode_stays_on_while_a_failed_reset_is_retried() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.clock.advance_secs(60);
        let now = h.clock.now_unix_s();
        for timestamp_unix_s in [now - 40, now] {
            h.tdr.push(TdrEvent {
                timestamp_unix_s,
                kind: TdrEventKind::Display4101,
            });
        }
        h.tuner.set_next_reset_leaves_tuned();
        h.engine.tick();
        assert!(matches!(
            h.engine.state().safety,
            SafetyState::SafeMode { .. }
        ));
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::ApplyMismatch { .. }
        ));
        h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
        h.engine.tick();
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(matches!(
            h.engine.state().safety,
            SafetyState::SafeMode { .. }
        ));
    }

    #[test]
    fn a_failed_reset_after_a_crash_is_tried_again_until_stock_is_confirmed() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.tuner.set_next_reset_leaves_tuned();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: h.clock.now_unix_s(),
            kind: TdrEventKind::Nvlddmkm153,
        });
        h.engine.tick();
        // Never claims Stock while the card still carries the curve.
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::ApplyMismatch { .. }
        ));
        h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
        h.engine.tick();
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(h.engine.state().daily_paused_by_reset);
        assert_eq!(h.engine.state().driver_resets_24h, 1);
    }

    #[test]
    fn a_retry_after_a_crash_never_undoes_what_the_user_applied_since() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.tuner.set_next_reset_leaves_tuned();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: h.clock.now_unix_s(),
            kind: TdrEventKind::Nvlddmkm153,
        });
        h.engine.tick();
        h.apply_daily_and_settle();
        h.engine.tick();
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::DailyActive { .. }
        ));
    }

    #[test]
    fn choosing_stock_after_a_crash_clears_the_reason_and_survives_a_restart() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: h.clock.now_unix_s(),
            kind: TdrEventKind::Nvlddmkm153,
        });
        h.engine.tick();
        let saved = h.engine.storage.load_daily().into_value().unwrap();
        assert!(saved.paused && saved.paused_by_reset);
        h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        let state = h.engine.state();
        assert!(state.daily_paused && !state.daily_paused_by_reset);
        assert!(
            !h.engine
                .storage
                .load_daily()
                .into_value()
                .unwrap()
                .paused_by_reset
        );
    }

    #[test]
    fn eight_hours_clean_daily_uptime_resets_incident_counters() {
        let mut h = TestHarness::new();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        let t0 = h.clock.now_unix_s();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: t0,
            kind: TdrEventKind::Nvlddmkm153,
        });
        h.engine.tick();
        assert_eq!(h.engine.state().driver_resets_24h, 1);
        // The reset put the card back to stock; the user turns Undervolt back on.
        h.apply_daily_and_settle();
        assert_eq!(h.engine.state().driver_resets_24h, 1);

        let before = h.engine.journal.total_daily_uptime_s;
        h.clock.set_unix_s(h.clock.now_unix_s() + 9 * 3600);
        h.engine.on_power_resume();
        h.engine.tick();
        assert_eq!(h.engine.journal.total_daily_uptime_s, before);
        assert_eq!(h.engine.state().driver_resets_24h, 1);

        // Advance 8 hours of crash-free Daily uptime -> counters reset to 0.
        h.clock.advance_secs(CLEAN_RESET_DAILY_UPTIME_S);
        h.engine.tick();
        assert_eq!(h.engine.state().driver_resets_24h, 0);
        assert_eq!(h.engine.state().safety, SafetyState::Normal);
    }

    #[test]
    fn track_record_totals_outlive_the_24h_window_and_restart_when_settings_change() {
        let mut h = TestHarness::new();
        let profile = daily_uv_profile();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: profile.clone(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        let fresh = h
            .engine
            .state()
            .daily_incidents
            .expect("track record started");
        assert_eq!(fresh.profile_id, profile.id);
        assert_eq!((fresh.unclean_stops, fresh.driver_resets), (0, 0));

        let t0 = h.clock.now_unix_s();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: t0,
            kind: TdrEventKind::Nvlddmkm153,
        });
        h.engine.tick();
        h.apply_daily_and_settle();
        // 8 crash-free hours clear the Safe Mode counters, not the track record.
        h.clock.advance_secs(CLEAN_RESET_DAILY_UPTIME_S);
        h.engine.tick();
        assert_eq!(h.engine.state().driver_resets_24h, 0);
        let totals = h.engine.state().daily_incidents.unwrap();
        assert_eq!(totals.driver_resets, 1);
        assert_eq!(totals.last_incident_unix_s, Some(t0));
        assert_eq!(totals.since_unix_s, fresh.since_unix_s);

        // Re-applying the same settings keeps the record; changed settings start over.
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: profile.clone(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        assert_eq!(h.engine.state().daily_incidents.unwrap().driver_resets, 1);
        let mut edited = profile;
        edited.curve = millivolt_shared::CurveSpec::Custom {
            max_mv: 905,
            mhz_at_max: None,
        };
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: edited,
                mode: ApplyMode::Daily,
            },
            true,
        );
        let restarted = h.engine.state().daily_incidents.unwrap();
        assert_eq!(restarted.driver_resets, 0);
    }

    #[test]
    fn incidents_are_charged_to_the_version_the_everyday_profile_holds() {
        type TestEngine = ServiceEngine<MockTuner, MockClock, MockAclVerifier, MockTdrEvents>;
        let older = daily_uv_profile();
        let mut newer = older.clone();
        newer.curve = CurveSpec::Custom {
            max_mv: 905,
            mhz_at_max: None,
        };
        let mut journal = RunJournal::default();
        // The newer version was applied last, so its entry comes first.
        TestEngine::ensure_track_entry(&mut journal, &older, 1, true);
        TestEngine::ensure_track_entry(&mut journal, &newer, 2, true);
        TestEngine::record_incident_in_journal(
            &mut journal,
            IncidentKind::UncleanStop,
            3,
            Some(older.id.clone()),
            Some(&older),
        );
        let stops = |p: &TuningProfile| {
            let f = tuning_fingerprint(p);
            journal
                .track
                .iter()
                .find(|e| e.fingerprint == f)
                .unwrap()
                .totals
                .unclean_stops
        };
        assert_eq!((stops(&older), stops(&newer)), (1, 0));
    }

    #[test]
    fn tdr_during_session_benchmark_mode_does_not_count_toward_daily() {
        let mut h = TestHarness::new();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Session,
            },
            true,
        );
        let t0 = h.clock.now_unix_s();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: t0,
            kind: TdrEventKind::Display4101,
        });
        h.tdr.push(TdrEvent {
            timestamp_unix_s: t0 + 100,
            kind: TdrEventKind::Nvlddmkm153,
        });
        h.clock.advance_secs(105);
        h.engine.tick();
        assert_eq!(h.engine.state().driver_resets_24h, 0);
        assert_eq!(h.engine.state().safety, SafetyState::Normal);
    }

    #[test]
    fn session_driver_reset_is_reported_for_benchmarks_but_never_counted_for_daily() {
        let mut h = TestHarness::new();
        // A Daily profile was active before the benchmark (Session) run started.
        h.apply_daily_and_settle();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Session,
            },
            true,
        );
        let reset_at = h.clock.now_unix_s();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: reset_at,
            kind: TdrEventKind::Display4101,
        });
        h.clock.advance_secs(2);
        h.engine.tick();
        let state = h.engine.state();
        assert_eq!(state.last_driver_reset_unix_s, Some(reset_at));
        assert_eq!(state.driver_resets_24h, 0);
        assert_eq!(state.unclean_stops_24h, 0);
        // Survives a service restart.
        h.restart_service(false);
        assert_eq!(h.engine.state().last_driver_reset_unix_s, Some(reset_at));
    }

    #[test]
    fn driver_reset_from_before_the_daily_restore_is_not_counted() {
        let mut h = TestHarness::new();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Session,
            },
            true,
        );
        // The reset happens during the benchmark run...
        let during_benchmark = h.clock.now_unix_s();
        h.clock.advance_secs(5);
        // ...but the benchmark restores the Daily profile before the service drains the event.
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        h.tdr.push(TdrEvent {
            timestamp_unix_s: during_benchmark,
            kind: TdrEventKind::Nvlddmkm153,
        });
        h.clock.advance_secs(1);
        h.engine.tick();
        let state = h.engine.state();
        assert_eq!(state.driver_resets_24h, 0);
        assert_eq!(state.last_driver_reset_unix_s, Some(during_benchmark));
        // A reset after the Daily activation still counts.
        h.tdr.push(TdrEvent {
            timestamp_unix_s: h.clock.now_unix_s(),
            kind: TdrEventKind::Display4101,
        });
        h.engine.tick();
        assert_eq!(h.engine.state().driver_resets_24h, 1);
    }

    #[test]
    fn verify_active_tuning_reports_match_and_marks_a_silent_revert() {
        let mut h = TestHarness::new();
        let verify = |h: &mut TestHarness| {
            h.engine.handle_request(
                ServiceRequest::VerifyActiveTuning {
                    gpu: GpuSelector::Index(0),
                },
                true,
            )
        };
        // Stock expects stock.
        assert!(matches!(
            verify(&mut h),
            ServiceResponse::TuningVerified { matched: true, .. }
        ));
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Session,
            },
            true,
        );
        assert!(matches!(
            verify(&mut h),
            ServiceResponse::TuningVerified { matched: true, .. }
        ));
        // A driver reload puts the GPU back to stock without any event.
        h.tuner.reset_to_stock(GpuSelector::Index(0)).unwrap();
        match verify(&mut h) {
            ServiceResponse::TuningVerified {
                matched: false,
                detail: Some(_),
                state,
            } => assert!(matches!(
                state.active_tuning,
                ActiveTuningState::ApplyMismatch { .. }
            )),
            other => panic!("unexpected {other:?}"),
        }
        // Mutating: only the console session may ask.
        assert!(matches!(
            h.engine.handle_request(
                ServiceRequest::VerifyActiveTuning {
                    gpu: GpuSelector::Index(0)
                },
                false
            ),
            ServiceResponse::Error {
                error: ServiceError::UnauthorizedSession
            }
        ));
    }

    #[test]
    fn previous_boot_clean_follows_windows_shutdowns_not_service_stops() {
        let mut h = TestHarness::new();
        // First install: unknown.
        h.restart_service(true);
        assert_eq!(h.engine.state().previous_boot_clean, None);
        // Clean Windows shutdown, then the first start of the next boot.
        h.engine.on_system_shutdown();
        h.restart_service(true);
        assert_eq!(h.engine.state().previous_boot_clean, Some(true));
        // A service restart within the boot keeps the boot's answer.
        h.engine.on_clean_shutdown();
        h.restart_service(false);
        assert_eq!(h.engine.state().previous_boot_clean, Some(true));
        // A crash (no shutdown notification) is unclean at the next boot.
        h.restart_service(true);
        assert_eq!(h.engine.state().previous_boot_clean, Some(false));
        // A plain service stop is not a Windows shutdown.
        h.engine.on_clean_shutdown();
        h.restart_service(true);
        assert_eq!(h.engine.state().previous_boot_clean, Some(false));
    }

    #[test]
    fn readback_mismatch_enters_apply_mismatch_without_retry() {
        let mut h = TestHarness::new();
        h.tuner.set_next_apply_mismatch("anchor 925 mV reverted");
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        assert!(matches!(
            resp,
            ServiceResponse::Error {
                error: ServiceError::ApplyMismatch { .. }
            }
        ));
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::ApplyMismatch { .. }
        ));
        assert_eq!(h.tuner.calls().len(), 1, "must not retry in a loop");
    }

    #[test]
    fn get_state_reports_the_exact_session_profile_across_a_service_restart() {
        let mut h = TestHarness::new();
        let mut session = daily_uv_profile();
        session.id = ProfileId::new("cli-only").unwrap();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: session.clone(),
                mode: ApplyMode::Session,
            },
            true,
        );
        assert_eq!(h.engine.state().session_profile, Some(session.clone()));

        // A service update restarts it within the boot: the read-back confirms the curve.
        h.restart_service(false);
        assert_eq!(h.engine.state().session_profile, Some(session));

        h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        assert_eq!(h.engine.state().session_profile, None);
    }

    #[test]
    fn a_logon_after_a_service_restart_this_boot_does_not_auto_apply() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        // An update restarts the service with the user signed in; then another user signs in.
        h.restart_service(false);
        h.engine.mark_logon_handled();
        let applies = h.applied();
        h.engine.on_session_logon();
        h.clock.advance_secs(300);
        h.engine.tick();
        assert_eq!(h.applied(), applies);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
    }

    #[test]
    fn session_apply_in_the_daily_settle_window_drops_the_daily_lock() {
        let mut h = TestHarness::new();
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::ApplyResult { .. }));
        let lock_path = h.state_dir.join("applying.lock");
        assert!(lock_path.exists());

        // A benchmark applies a Session profile 5 s later, then the service dies.
        h.clock.advance_secs(5);
        let mut session = daily_uv_profile();
        session.id = ProfileId::new("bench-850").unwrap();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: session,
                mode: ApplyMode::Session,
            },
            true,
        );
        assert!(!lock_path.exists());
        h.reboot();
        let state = h.engine.state();
        assert_eq!(state.unclean_stops_24h, 0);
        assert!(matches!(state.safety, SafetyState::Normal));
    }

    #[test]
    fn session_apply_error_invalidates_the_previous_stock_readback() {
        let mut h = TestHarness::new();
        let profile = daily_uv_profile();
        h.tuner.set_next_apply_error(ServiceError::ApplyMismatch {
            detail: "lost readback".into(),
        });
        assert!(
            h.engine
                .handle_apply_profile(profile.clone(), ApplyMode::Session)
                .is_err()
        );
        assert!(matches!(h.engine.state().active_tuning,
            ActiveTuningState::ApplyMismatch { profile_id, .. } if profile_id == profile.id));
    }

    #[test]
    fn stock_session_during_daily_settle_cannot_charge_a_crash_to_daily() {
        let mut h = TestHarness::new();
        let daily = daily_uv_profile();
        let mut stock = daily.clone();
        stock.curve = CurveSpec::Stock;
        stock.id = ProfileId::new("stock").unwrap();
        for (profile, mode) in [
            (daily.clone(), ApplyMode::Daily),
            (stock, ApplyMode::Session),
        ] {
            let response = h
                .engine
                .handle_request(ServiceRequest::ApplyProfile { profile, mode }, true);
            assert!(matches!(response, ServiceResponse::ApplyResult { .. }));
        }
        assert!(h.engine.pending_lock_clear_at_s.is_none());
        assert!(h.engine.journal.active_run.is_none());
        h.reboot();
        let state = h.engine.state();
        assert_eq!(state.daily_profile, Some(daily));
        assert_eq!(state.unclean_stops_24h, 0);
        assert_eq!(state.safety, SafetyState::Normal);
    }

    #[test]
    fn reset_that_does_not_read_back_stock_is_never_recorded_as_stock() {
        let mut h = TestHarness::new();
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Session,
            },
            true,
        );

        // Reset to Stock: the tuner exits cleanly but the curve is still there.
        h.tuner.set_next_reset_leaves_tuned();
        let resp = h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        assert!(matches!(
            resp,
            ServiceResponse::Error {
                error: ServiceError::ApplyMismatch { .. }
            }
        ));
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::ApplyMismatch { ref profile_id, .. } if profile_id.as_str() == "daily-925"
        ));

        // Applying Stock takes the same confirmed path.
        h.tuner.set_next_reset_leaves_tuned();
        let mut stock = daily_uv_profile();
        stock.curve = CurveSpec::Stock;
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: stock,
                mode: ApplyMode::Session,
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::Error { .. }));
        assert!(!matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::Stock
        ));

        // Manual Safe Mode still enters Safe Mode but does not claim Stock.
        h.tuner.set_next_reset_leaves_tuned();
        let resp = h.engine.handle_request(ServiceRequest::EnterSafeMode, true);
        assert!(matches!(resp, ServiceResponse::Ok { .. }));
        let state = h.engine.state();
        assert!(matches!(state.safety, SafetyState::SafeMode { .. }));
        assert!(matches!(
            state.active_tuning,
            ActiveTuningState::ApplyMismatch { .. }
        ));

        h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
        h.engine.tick();
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(matches!(
            h.engine.state().safety,
            SafetyState::SafeMode { .. }
        ));

        // A reset that reads back stock clears the mismatch.
        h.engine.handle_request(ServiceRequest::ClearSafeMode, true);
        let resp = h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::Ok { .. }));
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
    }

    #[test]
    fn rejects_non_console_mutations_insecure_storage_and_non_stock_reference_capture() {
        let mut h = TestHarness::new();

        // Non-console session cannot mutate, but can read GetState.
        let denied = h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            false,
        );
        assert!(matches!(
            denied,
            ServiceResponse::Error {
                error: ServiceError::UnauthorizedSession
            }
        ));
        let allowed_read = h.engine.handle_request(ServiceRequest::GetState, false);
        assert!(matches!(allowed_read, ServiceResponse::State { .. }));

        // Reference capture refused while non-stock profile active.
        h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Session,
            },
            true,
        );
        let ref_denied = h.engine.handle_request(
            ServiceRequest::CaptureReferenceCurve {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        assert!(matches!(
            ref_denied,
            ServiceResponse::Error {
                error: ServiceError::ReferenceCaptureRequiresStock
            }
        ));

        // Reset to stock -> capture succeeds.
        h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        let ref_ok = h.engine.handle_request(
            ServiceRequest::CaptureReferenceCurve {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        assert!(matches!(ref_ok, ServiceResponse::ReferenceCurve { .. }));
        let read = h.engine.handle_request(
            ServiceRequest::GetReferenceCurve {
                gpu: GpuSelector::Index(0),
            },
            false,
        );
        assert_eq!(read, ref_ok);

        // Weak storage ACL -> refuses tuner launch and reports StorageInsecure.
        h.acl.set(StorageHealth::Insecure {
            reason: "Users have write access".into(),
        });
        let blocked = h.engine.handle_request(
            ServiceRequest::GetTunerStatus {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        assert!(matches!(
            blocked,
            ServiceResponse::Error {
                error: ServiceError::StorageInsecure { .. }
            }
        ));
        assert!(matches!(
            h.engine.state().storage,
            StorageHealth::Insecure { .. }
        ));
    }

    #[test]
    fn read_cpu_sensors_returns_reading_and_is_allowed_for_non_console_clients() {
        let mut h = TestHarness::new();
        // Default reader reports unavailable cleanly (no fake zeros).
        let unavail = h
            .engine
            .handle_request(ServiceRequest::ReadCpuSensors, false);
        match unavail {
            ServiceResponse::CpuSensors { reading } => {
                assert!(!reading.pawnio_active);
                assert_eq!(reading.temp_c, None);
                assert_eq!(reading.package_w, None);
            }
            other => panic!("unexpected response: {other:?}"),
        }

        // With an attached PawnIO/mock reader, returns exact temperature & power.
        h.engine
            .set_cpu_reader(Arc::new(MockPrivilegedCpuReader::available(
                59.25,
                Some(72.5),
                Some(5225),
            )));
        let ok = h
            .engine
            .handle_request(ServiceRequest::ReadCpuSensors, false);
        match ok {
            ServiceResponse::CpuSensors { reading } => {
                assert!(reading.pawnio_active);
                assert_eq!(reading.temp_c, Some(59.25));
                assert_eq!(reading.package_w, Some(72.5));
                assert_eq!(reading.clock_mhz, Some(5225));
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn restart_this_boot_restores_the_daily_profile_after_read_back_without_applying() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine.on_clean_shutdown();

        h.tuner.clear_calls();
        h.restart_service(false);
        assert_eq!(
            h.engine.state().active_tuning,
            ActiveTuningState::DailyActive {
                profile_id: daily_uv_profile().id
            }
        );
        // Read-only: one status read-back, no apply.
        assert_eq!(
            h.tuner.calls(),
            vec![MockTunerCall::Status(GpuSelector::Index(0))]
        );
        // Crashes after the restart count toward Safe Mode again.
        let run = h
            .engine
            .journal
            .active_run
            .clone()
            .expect("Daily run re-opened");
        assert_eq!(run.profile_id, daily_uv_profile().id);
        assert!(!run.clean_shutdown);
        // Resume re-apply works again, because the service knows Daily is active.
        h.engine.on_power_resume();
        h.clock.advance_secs(RESUME_REAPPLY_DELAY_S);
        h.engine.tick();
        assert_eq!(h.applied(), 1);
    }

    #[test]
    fn clean_stop_inside_the_settle_window_is_not_an_unclean_stop() {
        // Seen live 2026-12-10: the installer stopped the service ~10 s after a Daily apply,
        // twice, and the leftover applying.lock tripped Safe Mode.
        let mut h = TestHarness::new();
        for _ in 0..2 {
            let resp = h.engine.handle_request(
                ServiceRequest::ApplyProfile {
                    profile: daily_uv_profile(),
                    mode: ApplyMode::Daily,
                },
                true,
            );
            assert!(matches!(resp, ServiceResponse::ApplyResult { .. }));
            h.clock.advance_secs(10);
            h.engine.tick();
            h.engine.on_clean_shutdown();
            h.restart_service(false);
            assert_eq!(h.engine.state().unclean_stops_24h, 0);
            assert_eq!(h.engine.state().safety, SafetyState::Normal);
            assert_eq!(
                h.engine.state().active_tuning,
                ActiveTuningState::DailyActive {
                    profile_id: daily_uv_profile().id
                }
            );
        }
    }

    #[test]
    fn restart_this_boot_shows_stock_when_the_gpu_went_back_to_stock() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine.on_clean_shutdown();
        // A driver reload while the service was stopped.
        h.tuner.reset_to_stock(GpuSelector::Index(0)).unwrap();

        h.restart_service(false);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(h.engine.journal.active_run.is_none());
        // The Stock result is recorded for the next restart too.
        h.restart_service(false);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
    }

    #[test]
    fn restart_this_boot_reports_a_mismatch_when_the_curve_changed() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine.on_clean_shutdown();
        // Something else changed the curve while the service was stopped.
        let mut other = daily_uv_profile();
        other.id = ProfileId::new("other-875").unwrap();
        other.curve = CurveSpec::Custom {
            max_mv: 875,
            mhz_at_max: Some(2400),
        };
        h.tuner.apply(&other).unwrap();

        h.restart_service(false);
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::ApplyMismatch { ref profile_id, .. } if *profile_id == daily_uv_profile().id
        ));
        assert!(h.engine.journal.active_run.is_none());
    }

    #[test]
    fn restart_this_boot_restores_a_session_profile() {
        let mut h = TestHarness::new();
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Session,
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::ApplyResult { .. }));
        h.engine.on_clean_shutdown();

        h.restart_service(false);
        assert_eq!(
            h.engine.state().active_tuning,
            ActiveTuningState::SessionActive {
                profile_id: daily_uv_profile().id
            }
        );
        // Session runs never feed the Daily safety counters.
        assert!(h.engine.journal.active_run.is_none());
    }

    #[test]
    fn first_start_after_boot_records_stock_and_reads_nothing_back() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine.on_clean_shutdown();

        h.tuner.clear_calls();
        h.restart_service(true);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(h.tuner.calls().is_empty());
        // A later restart this boot must not resurrect the previous boot's Daily state.
        h.restart_service(false);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(h.tuner.calls().is_empty());
    }

    #[test]
    fn service_start_soon_after_boot_with_a_signed_in_user_counts_as_the_logon() {
        assert!(missed_boot_logon(true, true, 45));
        assert!(missed_boot_logon(true, true, MISSED_LOGON_MAX_UPTIME_S));
        // Too long after boot: not a missed boot logon.
        assert!(!missed_boot_logon(
            true,
            true,
            MISSED_LOGON_MAX_UPTIME_S + 1
        ));
        // A second start this boot (update, reinstall, failure recovery) must never re-apply
        // anything, even within the window (seen live 2026-12-10: reinstalls 4 and 9 min after boot).
        assert!(!missed_boot_logon(false, true, 45));
        // Nobody signed in yet: the real WTS_SESSION_LOGON will come.
        assert!(!missed_boot_logon(true, false, 45));
    }

    #[test]
    fn components_manifest_check_is_scheduled_by_start_logon_and_resume_events() {
        use millivolt_shared::{MockComponentCall, MockComponentManager};
        let checks = |mgr: &MockComponentManager| {
            mgr.calls()
                .iter()
                .filter(|c| **c == MockComponentCall::CheckIfDue)
                .count()
        };
        let mut h = TestHarness::new();
        let mgr = Arc::new(MockComponentManager::instant());
        h.engine.components = mgr.clone();

        // Service start: one check after the start delay, not before, and not repeated.
        h.clock.advance_secs(UPDATE_CHECK_DELAY_AFTER_START_S - 1);
        h.engine.tick();
        assert_eq!(checks(&mgr), 0);
        h.clock.advance_secs(1);
        h.engine.tick();
        assert_eq!(checks(&mgr), 1);
        h.clock.advance_secs(3 * 3600);
        h.engine.tick();
        assert_eq!(checks(&mgr), 1, "no timer: only events schedule checks");

        // Every logon (not only the first) and every resume schedule one.
        h.engine.on_session_logon();
        h.engine.on_session_logon();
        h.clock.advance_secs(UPDATE_CHECK_DELAY_AFTER_START_S);
        h.engine.tick();
        h.engine.tick();
        assert_eq!(checks(&mgr), 2);
        h.engine.on_power_resume();
        h.clock.advance_secs(UPDATE_CHECK_DELAY_AFTER_RESUME_S);
        h.engine.tick();
        assert_eq!(checks(&mgr), 3);

        // Weak storage ACLs: the check is skipped.
        h.acl.set(StorageHealth::Insecure {
            reason: "test".into(),
        });
        h.engine.on_power_resume();
        h.clock.advance_secs(UPDATE_CHECK_DELAY_AFTER_RESUME_S);
        h.engine.tick();
        assert_eq!(checks(&mgr), 3);
    }

    #[test]
    fn a_due_manifest_check_waits_for_a_running_component_operation() {
        use millivolt_shared::{ComponentId, MockComponentCall, MockComponentManager};
        let mut h = TestHarness::new();
        let mgr = Arc::new(MockComponentManager::new());
        h.engine.components = mgr.clone();
        let checks = || {
            mgr.calls()
                .iter()
                .filter(|c| **c == MockComponentCall::CheckIfDue)
                .count()
        };

        // An install (or a CPU sensors install resumed after a restart) is still running when
        // the start check comes due: the check waits instead of being dropped.
        mgr.start_install(ComponentId::PresentMonService).unwrap();
        h.clock.advance_secs(UPDATE_CHECK_DELAY_AFTER_START_S);
        h.engine.tick();
        h.engine.tick();
        assert_eq!(checks(), 0);
        while mgr.activity().is_some() {
            mgr.advance();
        }
        h.engine.tick();
        assert_eq!(checks(), 1);
        h.engine.tick();
        assert_eq!(checks(), 1, "one check per event");
    }

    #[test]
    fn component_requests_dispatch_to_manager_with_session_and_storage_checks() {
        use millivolt_shared::{ComponentId, MockComponentCall, MockComponentManager};
        let mut h = TestHarness::new();
        let mgr = Arc::new(MockComponentManager::instant());
        h.engine.components = mgr.clone();

        // Reading statuses is allowed from any session.
        let read = h
            .engine
            .handle_request(ServiceRequest::GetComponentStatuses, false);
        assert!(matches!(read, ServiceResponse::ComponentStatuses { .. }));

        // Installing is mutating: console session only.
        let install = ServiceRequest::InstallComponent {
            component: ComponentId::PresentMonService,
        };
        assert!(matches!(
            h.engine.handle_request(install.clone(), false),
            ServiceResponse::Error {
                error: ServiceError::UnauthorizedSession
            }
        ));
        assert!(mgr.calls().is_empty());
        assert!(matches!(
            h.engine.handle_request(install, true),
            ServiceResponse::ComponentOperationStarted { .. }
        ));
        assert_eq!(
            mgr.calls(),
            vec![MockComponentCall::Install(ComponentId::PresentMonService)]
        );

        // Manager errors are surfaced as typed errors.
        assert!(matches!(
            h.engine.handle_request(
                ServiceRequest::InstallComponent {
                    component: ComponentId::StreamDeckPlugin
                },
                true
            ),
            ServiceResponse::Error {
                error: ServiceError::ComponentNotServiceManaged { .. }
            }
        ));

        // Insecure storage blocks every component mutation before it reaches the manager.
        h.acl.set(millivolt_shared::StorageHealth::Insecure {
            reason: "Users can write".into(),
        });
        assert!(matches!(
            h.engine
                .handle_request(ServiceRequest::RefreshComponentManifest, true),
            ServiceResponse::Error {
                error: ServiceError::StorageInsecure { .. }
            }
        ));
        assert_eq!(mgr.calls().len(), 2);
    }

    #[test]
    fn reset_to_stock_stays_at_stock_across_reboot_until_daily_is_applied_again() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        assert!(!h.engine.state().daily_paused);

        // Switching Undervolt off / Reset to Stock keeps the saved profile remembered,
        // but marks it paused so a reboot stays at Stock.
        let resp = h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::Ok { .. }));
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(h.engine.state().daily_profile.is_some());
        assert!(h.engine.state().daily_paused);

        h.engine.on_clean_shutdown();
        h.tuner.clear_calls();
        h.reboot();
        assert!(h.engine.state().daily_paused);

        h.engine.on_session_logon();
        h.clock.advance_secs(60);
        h.engine.tick();
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(
            h.tuner.calls().is_empty(),
            "logon must not re-apply while undervolt is turned off"
        );

        // Applying a Daily profile again (e.g. toggling Undervolt back on) clears paused
        // and resumes sign-in auto-apply on the next reboot.
        h.apply_daily_and_settle();
        assert!(!h.engine.state().daily_paused);
        h.engine.on_clean_shutdown();
        h.tuner.clear_calls();
        h.reboot();
        assert!(!h.engine.state().daily_paused);

        h.engine.on_session_logon();
        h.clock.advance_secs(20);
        h.engine.tick();
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::DailyActive { .. }
        ));
    }

    #[test]
    fn non_gpu_zero_tuning_requests_are_rejected() {
        let mut h = TestHarness::new();
        let resp = h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(1),
            },
            true,
        );
        assert!(matches!(
            resp,
            ServiceResponse::Error {
                error: ServiceError::Validation { .. }
            }
        ));
        let mut p = daily_uv_profile();
        p.gpu = GpuSelector::Index(1);
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: p,
                mode: ApplyMode::Session,
            },
            true,
        );
        assert!(matches!(
            resp,
            ServiceResponse::Error {
                error: ServiceError::Validation { .. }
            }
        ));
    }

    #[test]
    fn reset_to_stock_keeps_applying_lock_until_reset_confirms() {
        let mut h = TestHarness::new();
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::ApplyResult { .. }));
        let lock_path = h.state_dir.join("applying.lock");
        assert!(lock_path.exists());

        h.tuner.set_next_reset_leaves_tuned();
        let resp = h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::Error { .. }));
        assert!(
            lock_path.exists(),
            "applying.lock must remain when reset did not confirm Stock"
        );
    }

    #[test]
    fn second_crash_within_30s_after_re_enabling_everyday_still_trips_safe_mode() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        let t1 = h.clock.now_unix_s();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: t1,
            kind: TdrEventKind::Display4101,
        });
        h.engine.tick();
        assert_eq!(h.engine.state().driver_resets_24h, 1);
        assert!(matches!(h.engine.state().safety, SafetyState::Normal));

        // User turns Undervolt back on 5 seconds later, and it crashes again 5 seconds later.
        h.clock.advance_secs(5);
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::ApplyResult { .. }));
        h.clock.advance_secs(5);
        let t2 = h.clock.now_unix_s();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: t2,
            kind: TdrEventKind::Display4101,
        });
        h.engine.tick();
        assert!(matches!(
            h.engine.state().safety,
            SafetyState::SafeMode { .. }
        ));
    }

    #[test]
    fn wall_clock_step_back_does_not_stall_countdown_or_debounce() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine.on_clean_shutdown();
        h.reboot();

        h.engine.on_session_logon();
        assert!(matches!(
            h.engine.state().safety,
            SafetyState::AutoApplyPending { seconds_left: 20 }
        ));
        // Wall clock jumps back 1 hour while monotonic time advances 20 seconds.
        h.clock
            .set_unix_s(h.clock.now_unix_s().saturating_sub(3600));
        h.clock.advance_secs(20);
        h.engine.tick();
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::DailyActive { .. }
        ));
    }

    #[test]
    fn driver_reset_during_everyday_apply_is_counted_and_pauses_daily() {
        let mut h = TestHarness::new();
        let ts = h.clock.now_unix_s();
        h.tdr.push(TdrEvent {
            timestamp_unix_s: ts,
            kind: TdrEventKind::Display4101,
        });
        h.tuner.set_next_apply_error(ServiceError::TunerFailed {
            message: "driver reset".into(),
        });
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::Error { .. }));
        assert_eq!(h.engine.state().driver_resets_24h, 1);
    }

    #[test]
    fn shutdown_rejects_mutating_requests_and_stops_ticks() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine.on_clean_shutdown();
        let resp = h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        assert!(matches!(
            resp,
            ServiceResponse::Error {
                error: ServiceError::Internal { .. }
            }
        ));
        // Ticks after shutdown must not trigger work or mutate state.
        let calls_before = h.tuner.calls().len();
        h.clock.advance_secs(120);
        h.engine.tick();
        assert_eq!(h.tuner.calls().len(), calls_before);
    }

    #[test]
    fn same_boot_restart_with_failed_readback_restores_the_profile_on_a_retry() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.tuner.fail_next_status_calls(2);
        h.engine.on_clean_shutdown();
        h.restart_service(false);
        let mismatch = |h: &TestHarness| {
            matches!(
                h.engine.state().active_tuning,
                ActiveTuningState::ApplyMismatch { .. }
            )
        };
        assert!(mismatch(&h));
        h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
        h.engine.tick();
        assert!(mismatch(&h), "the second read-back fails too");
        // Another restart in between still knows what was applied.
        h.engine.on_clean_shutdown();
        h.restart_service(false);
        assert_eq!(
            h.engine.state().active_tuning,
            ActiveTuningState::DailyActive {
                profile_id: daily_uv_profile().id
            }
        );

        h.tuner.fail_next_status_calls(1);
        h.engine.on_clean_shutdown();
        h.restart_service(false);
        assert!(mismatch(&h));
        h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
        h.engine.tick();
        assert_eq!(
            h.engine.state().active_tuning,
            ActiveTuningState::DailyActive {
                profile_id: daily_uv_profile().id
            }
        );
        assert!(h.engine.journal.active_run.is_some());
        assert_eq!(h.applied(), 1, "a restart never applies anything");
    }

    #[test]
    fn restart_readback_retries_end_and_give_way_to_the_user() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.tuner
            .fail_next_status_calls(u32::from(DRIVER_RELOAD_RETRIES) + 1);
        h.engine.on_clean_shutdown();
        h.restart_service(false);
        for _ in 0..DRIVER_RELOAD_RETRIES {
            h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
            h.engine.tick();
        }
        let reads = h.status_reads();
        h.clock.advance_secs(120);
        h.engine.tick();
        assert_eq!(h.status_reads(), reads, "no retry is left");
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::ApplyMismatch { .. }
        ));

        // A reset by the user ends the retries.
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.tuner.fail_next_status_calls(1);
        h.engine.on_clean_shutdown();
        h.restart_service(false);
        h.reset_to_stock();
        let reads = h.status_reads();
        h.clock.advance_secs(120);
        h.engine.tick();
        assert_eq!(h.status_reads(), reads);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
    }

    /// Sign-in while driver-reset monitoring is down: the everyday apply is postponed.
    fn postponed_everyday_apply() -> TestHarness {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine.on_clean_shutdown();
        h.tuner.reset_to_stock(GpuSelector::Index(0)).unwrap();
        h.reboot();
        h.tdr
            .set_monitoring_error(Some("Event Log unavailable".into()), false);
        h.engine.on_session_logon();
        h.clock.advance_secs(25);
        h.engine.tick();
        assert_eq!(h.applied(), 1, "postponed");
        h
    }

    fn monitoring_recovers(h: &mut TestHarness) {
        h.tdr
            .set_monitoring_error(Some("Event Log unavailable".into()), true);
        h.clock.advance_secs(60);
        h.engine.tick();
        assert_eq!(h.engine.state().tdr_monitoring_error, None);
    }

    #[test]
    fn a_postponed_everyday_apply_runs_once_monitoring_recovers() {
        let mut h = postponed_everyday_apply();
        monitoring_recovers(&mut h);
        assert_eq!(h.applied(), 2);
        assert!(matches!(
            h.engine.state().active_tuning,
            ActiveTuningState::DailyActive { .. }
        ));

        // Without a sign-in delay, and healthy again before the first tick saw the error.
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine
            .update_daily(|d| d.auto_apply.logon_delay_s = 0)
            .unwrap();
        h.engine.on_clean_shutdown();
        h.tuner.reset_to_stock(GpuSelector::Index(0)).unwrap();
        h.reboot();
        h.tdr.set_monitoring_error(Some("down".into()), false);
        h.engine.on_session_logon();
        h.tdr.set_monitoring_error(None, false);
        h.engine.tick();
        assert_eq!(h.applied(), 2);
    }

    #[test]
    fn the_user_cancels_a_postponed_everyday_apply() {
        let auto_apply = |enabled| ServiceRequest::SetAutoApply {
            enabled,
            logon_delay_s: 20,
            on_resume: true,
        };
        let mut session = daily_uv_profile();
        session.id = ProfileId::new("bench").unwrap();
        for requests in [
            vec![ServiceRequest::SkipNextAutoApply],
            vec![auto_apply(false), auto_apply(true)],
            vec![ServiceRequest::ApplyProfile {
                profile: session,
                mode: ApplyMode::Session,
            }],
            vec![ServiceRequest::EnterSafeMode],
        ] {
            let mut h = postponed_everyday_apply();
            for request in requests {
                let r = h.engine.handle_request(request, true);
                assert!(!matches!(r, ServiceResponse::Error { .. }), "{r:?}");
            }
            let (applied, tuning) = (h.applied(), h.engine.state().active_tuning);
            monitoring_recovers(&mut h);
            assert_eq!(h.applied(), applied);
            assert_eq!(h.engine.state().active_tuning, tuning);
        }
    }

    /// An everyday apply during which one driver reset logs several events.
    fn apply_with_driver_reset_burst(h: &mut TestHarness) {
        let ts = h.clock.now_unix_s();
        for (after, kind) in [
            (0, TdrEventKind::Nvlddmkm153),
            (1, TdrEventKind::Nvlddmkm13),
            (2, TdrEventKind::Display4101),
        ] {
            h.tdr.push(TdrEvent {
                timestamp_unix_s: ts + after,
                kind,
            });
        }
        let r = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: daily_uv_profile(),
                mode: ApplyMode::Daily,
            },
            true,
        );
        assert!(matches!(r, ServiceResponse::Error { .. }));
    }

    #[test]
    fn one_driver_reset_during_an_everyday_apply_counts_once() {
        for mismatch in [false, true] {
            let mut h = TestHarness::new();
            h.apply_daily_and_settle();
            h.clock.advance_secs(60);
            if mismatch {
                h.tuner.set_next_apply_mismatch("driver reset");
            } else {
                h.tuner.set_next_apply_error(ServiceError::TunerFailed {
                    message: "driver reset".into(),
                });
            }
            apply_with_driver_reset_burst(&mut h);
            let s = h.engine.state();
            assert_eq!(s.driver_resets_24h, 1);
            assert_eq!(s.safety, SafetyState::Normal);
            assert!(s.daily_paused && s.daily_paused_by_reset);
            assert_eq!(s.active_tuning, ActiveTuningState::Stock);
            assert!(!h.state_dir.join("applying.lock").exists());
            // The next start must not count the same crash as an unclean stop.
            h.restart_service(true);
            assert_eq!(h.engine.state().unclean_stops_24h, 0);
            assert_eq!(h.engine.state().safety, SafetyState::Normal);
        }
    }

    #[test]
    fn a_crash_marker_stays_until_stock_is_confirmed() {
        // During an apply, then with the everyday profile settled.
        for settled in [false, true] {
            let mut h = TestHarness::new();
            h.apply_daily_and_settle();
            if settled {
                h.tuner.set_next_reset_leaves_tuned();
                h.tdr.push(TdrEvent {
                    timestamp_unix_s: h.clock.now_unix_s(),
                    kind: TdrEventKind::Display4101,
                });
                h.engine.tick();
            } else {
                h.tuner.set_next_apply_error(ServiceError::TunerFailed {
                    message: "driver reset".into(),
                });
                h.tuner.set_next_reset_leaves_tuned();
                apply_with_driver_reset_burst(&mut h);
            }
            let marked = |h: &TestHarness| {
                h.state_dir.join("applying.lock").exists() || h.engine.journal.active_run.is_some()
            };
            assert!(matches!(
                h.engine.state().active_tuning,
                ActiveTuningState::ApplyMismatch { .. }
            ));
            assert!(marked(&h), "settled: {settled}");
            h.clock.advance_secs(DRIVER_RELOAD_RETRY_S);
            h.engine.tick();
            assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
            assert!(!marked(&h), "settled: {settled}");
        }
    }

    #[test]
    fn an_orderly_stop_with_an_unconfirmed_card_is_not_an_unclean_stop() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.tuner.set_next_apply_error(ServiceError::TunerFailed {
            message: "driver reset".into(),
        });
        h.tuner.set_next_reset_leaves_tuned();
        apply_with_driver_reset_burst(&mut h);
        assert!(h.state_dir.join("applying.lock").exists());
        h.engine.on_system_shutdown();
        h.restart_service(true);
        assert_eq!(h.engine.state().unclean_stops_24h, 0);
        assert_eq!(h.engine.state().safety, SafetyState::Normal);
    }

    #[test]
    fn an_everyday_apply_that_could_not_be_recorded_is_not_applied_at_sign_in() {
        for file in ["journal.json", "daily.json"] {
            let mut h = TestHarness::new();
            // A directory in its place makes every write of the file fail.
            std::fs::create_dir_all(h.state_dir.join(file)).unwrap();
            let r = h.engine.handle_request(
                ServiceRequest::ApplyProfile {
                    profile: daily_uv_profile(),
                    mode: ApplyMode::Daily,
                },
                true,
            );
            assert!(matches!(r, ServiceResponse::Error { .. }), "{file}");
            assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
            std::fs::remove_dir_all(h.state_dir.join(file)).unwrap();
            h.restart_service(true);
            assert_eq!(h.engine.state().daily_profile, None, "{file}");
            assert_eq!(h.engine.state().unclean_stops_24h, 0, "{file}");
        }
    }

    #[test]
    fn same_boot_restart_with_lost_active_record_and_no_daily_checks_hardware() {
        let mut h = TestHarness::new();
        let mut session = daily_uv_profile();
        session.id = ProfileId::new("sess-1").unwrap();
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfile {
                profile: session,
                mode: ApplyMode::Session,
            },
            true,
        );
        assert!(matches!(resp, ServiceResponse::ApplyResult { .. }));
        // Corrupt both active-tuning.json and its backup copy so it loads as Lost.
        std::fs::write(h.state_dir.join("active-tuning.json"), b"{").unwrap();
        let _ = std::fs::remove_file(h.state_dir.join("active-tuning.json.last-good"));
        h.restart_service(false);
        assert!(
            matches!(
                h.engine.state().active_tuning,
                ActiveTuningState::ApplyMismatch { .. }
            ),
            "must not claim Stock when hardware is still tuned and record was lost"
        );
    }

    #[test]
    fn monitoring_failure_pauses_auto_apply_and_keeps_reset() {
        let mut h = TestHarness::new();
        h.apply_daily_and_settle();
        h.engine.on_clean_shutdown();
        h.reboot();

        // Monitoring fails before logon: auto-apply pauses, Reset to Stock still works.
        h.tdr
            .set_monitoring_error(Some("Event Log unavailable".into()), false);
        h.engine.on_session_logon();
        h.clock.advance_secs(25);
        h.engine.tick();
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
        assert!(h.engine.state().tdr_monitoring_error.is_some());
        assert!(matches!(
            h.engine.handle_request(
                ServiceRequest::ResetToStock {
                    gpu: GpuSelector::Index(0)
                },
                true
            ),
            ServiceResponse::Ok { .. }
        ));
        // Stock is now the user's choice, also once monitoring recovers.
        monitoring_recovers(&mut h);
        assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
    }

    #[test]
    fn ownership_revision_advances_and_rejects_stale_restore_without_touching_gpu() {
        let mut h = TestHarness::new();
        let rev0 = h.engine.state().tuning_revision;

        // Manual reset even at Stock advances the revision.
        let resp = h.engine.handle_request(
            ServiceRequest::ResetToStock {
                gpu: GpuSelector::Index(0),
            },
            true,
        );
        let ServiceResponse::Ok { state } = resp else {
            panic!("expected Ok");
        };
        assert!(state.tuning_revision > rev0);
        let rev1 = state.tuning_revision;

        // Apply Session profile advances revision again.
        let resp = h.engine.handle_request(
            ServiceRequest::ApplyProfileIfRevision {
                profile: Box::new(daily_uv_profile()),
                mode: ApplyMode::Session,
                expected_revision: rev1,
            },
            true,
        );
        let ServiceResponse::ApplyResult { state, .. } = resp else {
            panic!("expected ApplyResult");
        };
        let rev2 = state.tuning_revision;
        assert!(rev2 > rev1);

        // Stale restore using rev1 must be rejected without calling the tuner.
        let calls_before = h.tuner.calls().len();
        let stale = h.engine.handle_request(
            ServiceRequest::ResetToStockIfRevision {
                gpu: GpuSelector::Index(0),
                expected_revision: rev1,
            },
            true,
        );
        assert!(matches!(
            stale,
            ServiceResponse::Error {
                error: ServiceError::StaleTuningRevision {
                    expected,
                    current,
                }
            } if expected == rev1 && current == rev2
        ));
        assert_eq!(h.tuner.calls().len(), calls_before);

        // Matching revision succeeds.
        let ok = h.engine.handle_request(
            ServiceRequest::ResetToStockIfRevision {
                gpu: GpuSelector::Index(0),
                expected_revision: rev2,
            },
            true,
        );
        assert!(matches!(ok, ServiceResponse::Ok { .. }));
    }
}

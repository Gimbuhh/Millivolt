//! Persistence and Safe Mode state machine (AGENTS.md §5.A–C, §7.A).
//!
//! All time-dependent logic consumes `Clock` so every transition is deterministically unit-tested.

use std::sync::Arc;

use millivolt_shared::{
    ActiveTuningState, ApplyMode, AutoApplySettings, Clock, ComponentManager, GpuTuner,
    MockPrivilegedCpuReader, PrivilegedCpuSensorReader, ProfileId, SafeModeReason, SafetyState,
    ServiceError, ServiceRequest, ServiceResponse, ServiceState, StorageAclVerifier, StorageHealth,
    TdrEventSource, TuningProfile, validate_auto_apply, validate_gpu_selector, validate_profile,
};
use tracing::{error, info, warn};

use crate::storage::{
    ActiveDailyRun, ApplyingLock, DailyStore, IncidentKind, IncidentRecord, PersistedSafeMode,
    RunJournal, STATE_SCHEMA_VERSION, StateStorage,
};

/// Post-apply settle duration before deleting `applying.lock` (AGENTS.md §5.C).
pub const APPLY_LOCK_SETTLE_S: u64 = 15;

/// Short settle delay before re-applying after sleep/resume (`PBT_APMRESUMEAUTOMATIC`, §5.B).
pub const RESUME_REAPPLY_DELAY_S: u64 = 5;

/// Debounce window for collapsing bursts of TDR/driver-reset Event Log entries into 1 incident (§9 O-5).
pub const TDR_DEBOUNCE_S: u64 = 30;

/// Rolling Daily-profile uptime window for the Safe Mode trip rule: 24 hours (§5.C).
pub const INCIDENT_WINDOW_DAILY_UPTIME_S: u64 = 24 * 3600;

/// Crash-free Daily-profile uptime required to reset incident counters: 8 hours (§5.C).
pub const CLEAN_RESET_DAILY_UPTIME_S: u64 = 8 * 3600;

/// Number of incidents (unclean stops + driver resets) within 24 h of Daily uptime that trips Safe Mode (§5.C).
pub const SAFE_MODE_TRIP_THRESHOLD: u32 = 2;

/// Delay before the event-driven check for a newer components manifest after service start or
/// a console logon (lets the network come up; §7.B).
pub const UPDATE_CHECK_DELAY_AFTER_START_S: u64 = 60;

/// The service's first start since boot, this soon after boot and with a user already signed in,
/// means the service missed that user's `WTS_SESSION_LOGON` (e.g. a fast automatic sign-in), so
/// it is handled as the first console logon (§5.B; same delay and skip window). Any later start
/// is a service restart (an update, a reinstall, failure recovery), which must not re-apply
/// anything, however soon after boot it happens.
pub const MISSED_LOGON_MAX_UPTIME_S: u64 = 10 * 60;

/// Whether a service start should be treated as the first console logon after boot.
/// `first_start_this_boot` comes from the volatile registry marker
/// (`millivolt_win32::registry::mark_service_started_this_boot`).
pub fn missed_boot_logon(first_start_this_boot: bool, user_signed_in: bool, uptime_s: u64) -> bool {
    first_start_this_boot && user_signed_in && uptime_s <= MISSED_LOGON_MAX_UPTIME_S
}

/// Delay before the components manifest check after resume from sleep/hibernate (§7.B).
pub const UPDATE_CHECK_DELAY_AFTER_RESUME_S: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingApplyReason {
    FirstConsoleLogon,
    PowerResume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingAutoApply {
    reason: PendingApplyReason,
    trigger_at_unix_s: u64,
}

/// Core hardware service state machine.
pub struct ServiceEngine<T, C, A, E> {
    tuner: Arc<T>,
    clock: Arc<C>,
    acl: Arc<A>,
    tdr: Arc<E>,
    cpu_reader: Arc<dyn PrivilegedCpuSensorReader>,
    components: Arc<dyn ComponentManager>,
    storage: StateStorage,
    daily: DailyStore,
    journal: RunJournal,
    active_tuning: ActiveTuningState,
    pending_auto_apply: Option<PendingAutoApply>,
    /// True once the first post-boot console logon has been handled (§5.B).
    first_logon_handled: bool,
    /// If `Some(ts)`, `applying.lock` will be removed on `tick()` once `now >= ts`.
    pending_lock_clear_at_unix_s: Option<u64>,
    /// Timestamp of last counted TDR incident for 30 s burst debouncing.
    last_tdr_counted_unix_s: Option<u64>,
    /// When to ask the Component Manager for a (rate-limited) manifest check. Set only by
    /// events: service start, console logon, resume (§7.B).
    pending_update_check_at_unix_s: Option<u64>,
}

impl<T, C, A, E> ServiceEngine<T, C, A, E>
where
    T: GpuTuner,
    C: Clock,
    A: StorageAclVerifier,
    E: TdrEventSource,
{
    /// Initialize the engine on service startup (AGENTS.md §5.B–C):
    /// - Never auto-applies directly at service start.
    /// - Evaluates any leftover `applying.lock` or unclean `journal.json` run and trips Safe Mode if threshold reached.
    pub fn new(
        tuner: Arc<T>,
        clock: Arc<C>,
        acl: Arc<A>,
        tdr: Arc<E>,
        storage: StateStorage,
    ) -> Result<Self, ServiceError> {
        let daily = storage.load_daily()?;
        let mut journal = storage.load_journal()?;
        let now = clock.now_unix_s();

        // Check leftover applying.lock and unclean active_run without double-counting the same crash
        // (e.g., a crash during the 15 s settle window after read-back succeeded).
        let leftover_lock = storage.read_applying_lock()?;
        let unclean_run = journal
            .active_run
            .as_ref()
            .filter(|run| !run.clean_shutdown)
            .cloned();

        if leftover_lock.is_some() || unclean_run.is_some() {
            let affected_profile = leftover_lock
                .as_ref()
                .map(|l| l.profile_id.clone())
                .or_else(|| unclean_run.as_ref().map(|r| r.profile_id.clone()))
                .or_else(|| daily.profile.as_ref().map(|p| p.id.clone()));

            warn!(
                had_lock = leftover_lock.is_some(),
                had_unclean_run = unclean_run.is_some(),
                profile = ?affected_profile,
                "detected unclean stop while Daily profile was active/applying"
            );

            // Clean up lock and close the prior run entry.
            let _ = storage.remove_applying_lock();
            journal.active_run = None;

            let tripped_safe_mode = Self::record_incident_in_journal(
                &mut journal,
                IncidentKind::UncleanStop,
                now,
                affected_profile,
            );
            storage.save_journal(&journal)?;

            // If Safe Mode tripped on startup (including a service restart without a full OS reboot),
            // actively ensure the GPU is returned to stock (best effort, only when storage ACLs are Healthy).
            if tripped_safe_mode {
                error!("Safe Mode tripped on startup after unclean stops; resetting GPU to stock");
                if matches!(acl.verify_storage_health(), StorageHealth::Healthy) {
                    let gpu = daily.profile.as_ref().map(|p| p.gpu).unwrap_or_default();
                    if let Err(e) = tuner.reset_to_stock(gpu) {
                        warn!(error = %e, "best-effort reset_to_stock during startup Safe Mode trip failed");
                    }
                }
            }
        } else if journal.active_run.is_some() {
            // Prior shutdown was clean; clear active_run because every boot starts at stock (§5.B).
            journal.active_run = None;
            storage.save_journal(&journal)?;
        }

        // Prune expired incidents on startup so counts reflect the active 24 h window.
        Self::prune_expired_incidents(&mut journal);

        Ok(Self {
            tuner,
            clock,
            acl,
            tdr,
            cpu_reader: Arc::new(MockPrivilegedCpuReader::unavailable(
                "PawnIO CPU sensor reader not attached",
            )),
            components: Arc::new(crate::components::NoComponentManager),
            storage,
            daily,
            journal,
            active_tuning: ActiveTuningState::Stock,
            pending_auto_apply: None,
            first_logon_handled: false,
            pending_lock_clear_at_unix_s: None,
            last_tdr_counted_unix_s: None,
            pending_update_check_at_unix_s: Some(
                now.saturating_add(UPDATE_CHECK_DELAY_AFTER_START_S),
            ),
        })
    }

    /// Attach a [`PrivilegedCpuSensorReader`] implementation (PawnIO in production, mock in tests).
    pub fn with_cpu_reader(mut self, cpu_reader: Arc<dyn PrivilegedCpuSensorReader>) -> Self {
        self.cpu_reader = cpu_reader;
        self
    }

    /// Attach the vetted [`ComponentManager`] (§7.B).
    pub fn with_component_manager(mut self, components: Arc<dyn ComponentManager>) -> Self {
        self.components = components;
        self
    }

    /// Replace the [`PrivilegedCpuSensorReader`] in place.
    pub fn set_cpu_reader(&mut self, cpu_reader: Arc<dyn PrivilegedCpuSensorReader>) {
        self.cpu_reader = cpu_reader;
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
            let now = self.clock.now_unix_s();
            let left = pending.trigger_at_unix_s.saturating_sub(now);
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
        }
    }

    /// Handle `WTS_SESSION_LOGON`: schedules the Daily profile after `logon_delay_s` on the first
    /// interactive console logon after boot (AGENTS.md §5.B).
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
        if self.daily.profile.is_none() {
            return;
        }
        if !matches!(self.active_tuning, ActiveTuningState::Stock) {
            return;
        }

        let now = self.clock.now_unix_s();
        let delay = u64::from(self.daily.auto_apply.logon_delay_s);
        if delay == 0 {
            self.execute_scheduled_daily_apply(PendingApplyReason::FirstConsoleLogon);
        } else {
            info!(
                delay_s = delay,
                "scheduled Daily profile auto-apply after console logon"
            );
            self.pending_auto_apply = Some(PendingAutoApply {
                reason: PendingApplyReason::FirstConsoleLogon,
                trigger_at_unix_s: now.saturating_add(delay),
            });
        }
    }

    /// Handle `PBT_APMRESUMEAUTOMATIC`: schedules re-apply after a short delay when a Daily profile
    /// was active and `on_resume` is enabled (AGENTS.md §5.B).
    pub fn on_power_resume(&mut self) {
        self.schedule_update_check(UPDATE_CHECK_DELAY_AFTER_RESUME_S);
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

        let now = self.clock.now_unix_s();
        info!(
            delay_s = RESUME_REAPPLY_DELAY_S,
            "scheduled Daily profile re-apply after sleep/resume"
        );
        self.pending_auto_apply = Some(PendingAutoApply {
            reason: PendingApplyReason::PowerResume,
            trigger_at_unix_s: now.saturating_add(RESUME_REAPPLY_DELAY_S),
        });
    }

    /// Ask for a components manifest check `delay_s` from now (keeps an earlier pending one).
    fn schedule_update_check(&mut self, delay_s: u64) {
        let at = self.clock.now_unix_s().saturating_add(delay_s);
        self.pending_update_check_at_unix_s = Some(
            self.pending_update_check_at_unix_s
                .map_or(at, |existing| existing.min(at)),
        );
    }

    /// Handle `SERVICE_CONTROL_PRESHUTDOWN` / `SERVICE_CONTROL_SHUTDOWN` (AGENTS.md §5.C).
    pub fn on_clean_shutdown(&mut self) {
        self.advance_daily_uptime();
        if let Some(ref mut run) = self.journal.active_run {
            run.clean_shutdown = true;
            if let Err(e) = self.storage.save_journal(&self.journal) {
                error!(error = %e, "failed to save clean_shutdown in journal.json");
            } else {
                info!("recorded clean_shutdown=true in run journal");
            }
        }
    }

    /// Periodic 1-second tick driving uptime accounting, apply-lock settle removal,
    /// TDR event draining/debouncing, and scheduled logon/resume auto-apply.
    pub fn tick(&mut self) {
        let now = self.clock.now_unix_s();

        // 1. Advance Daily-profile uptime and check 8 h clean reset.
        self.advance_daily_uptime();

        // 2. Clear applying.lock once the 15 s post-readback settle elapses.
        if let Some(clear_at) = self.pending_lock_clear_at_unix_s
            && now >= clear_at
        {
            if let Err(e) = self.storage.remove_applying_lock() {
                warn!(error = %e, "failed to remove applying.lock after settle");
            } else {
                info!("removed applying.lock after 15s settle");
            }
            self.pending_lock_clear_at_unix_s = None;
        }

        // 3. Drain TDR events (only count while DailyActive; benchmarks/Session never count, §5.C).
        let events = self.tdr.drain_events();
        if !events.is_empty() {
            if let ActiveTuningState::DailyActive { ref profile_id } = self.active_tuning {
                let active_profile_id = profile_id.clone();
                let mut tripped = false;
                for ev in events {
                    let event_ts = if ev.timestamp_unix_s > 0 {
                        ev.timestamp_unix_s
                    } else {
                        now
                    };
                    if let Some(last_ts) = self.last_tdr_counted_unix_s
                        && event_ts.saturating_sub(last_ts) < TDR_DEBOUNCE_S
                    {
                        info!(kind = ?ev.kind, "debounced duplicate TDR event within 30s window");
                        continue;
                    }
                    self.last_tdr_counted_unix_s = Some(event_ts);
                    warn!(kind = ?ev.kind, profile = %active_profile_id, "counted display-driver reset while Daily profile active");
                    if Self::record_incident_in_journal(
                        &mut self.journal,
                        IncidentKind::DriverReset,
                        event_ts,
                        Some(active_profile_id.clone()),
                    ) {
                        tripped = true;
                        break;
                    }
                }
                if tripped {
                    self.handle_safe_mode_trip();
                } else if let Err(e) = self.storage.save_journal(&self.journal) {
                    error!(error = %e, "failed to save journal after TDR event");
                }
            } else {
                info!(
                    count = events.len(),
                    tuning = ?self.active_tuning,
                    "ignoring TDR event(s) because Daily profile is not active"
                );
            }
        }

        // 4. Fire pending logon/resume auto-apply when countdown reaches zero.
        if let Some(pending) = self.pending_auto_apply
            && now >= pending.trigger_at_unix_s
        {
            self.pending_auto_apply = None;
            self.execute_scheduled_daily_apply(pending.reason);
        }

        // 5. Event-scheduled components manifest check (+ automatic updates). The manager
        //    rate-limits it to once an hour and skips it while an operation runs; a failed check
        //    waits for the next event.
        if let Some(at) = self.pending_update_check_at_unix_s
            && now >= at
        {
            self.pending_update_check_at_unix_s = None;
            if matches!(self.acl.verify_storage_health(), StorageHealth::Healthy) {
                self.components.check_if_due();
            } else {
                info!("skipping the components manifest check because storage is not healthy");
            }
        }
    }

    /// Process a single typed [`ServiceRequest`] after the pipe handshake.
    pub fn handle_request(
        &mut self,
        request: ServiceRequest,
        is_active_console_session: bool,
    ) -> ServiceResponse {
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
            ServiceRequest::ResetToStock { gpu } => {
                validate_gpu_selector(gpu).map_err(validation_err)?;
                self.require_healthy_storage()?;
                self.pending_auto_apply = None;
                self.pending_lock_clear_at_unix_s = None;
                let _ = self.storage.remove_applying_lock();
                let _status = self.tuner.reset_to_stock(gpu)?;
                self.close_daily_run_cleanly()?;
                self.active_tuning = ActiveTuningState::Stock;
                Ok(ServiceResponse::Ok {
                    state: Box::new(self.state()),
                })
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
                Ok(ServiceResponse::ReferenceCurve {
                    curve: Box::new(curve),
                })
            }
            ServiceRequest::SkipNextAutoApply => {
                if self.pending_auto_apply.take().is_some() {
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
                self.daily.auto_apply = settings;
                self.storage.save_daily(&self.daily)?;
                if !enabled {
                    self.pending_auto_apply = None;
                }
                Ok(ServiceResponse::Ok {
                    state: Box::new(self.state()),
                })
            }
            ServiceRequest::EnterSafeMode => {
                self.pending_auto_apply = None;
                self.pending_lock_clear_at_unix_s = None;
                let _ = self.storage.remove_applying_lock();
                let gpu = self
                    .daily
                    .profile
                    .as_ref()
                    .map(|p| p.gpu)
                    .unwrap_or_default();
                if matches!(self.acl.verify_storage_health(), StorageHealth::Healthy)
                    && let Err(e) = self.tuner.reset_to_stock(gpu)
                {
                    warn!(error = %e, "best-effort reset_to_stock during manual EnterSafeMode failed");
                }
                self.close_daily_run_cleanly()?;
                self.active_tuning = ActiveTuningState::Stock;
                self.journal.safe_mode = Some(PersistedSafeMode {
                    reason: SafeModeReason::Manual,
                    profile: self.daily.profile.as_ref().map(|p| p.id.clone()),
                    entered_at_unix_s: self.clock.now_unix_s(),
                });
                self.storage.save_journal(&self.journal)?;
                Ok(ServiceResponse::Ok {
                    state: Box::new(self.state()),
                })
            }
            ServiceRequest::ClearSafeMode => {
                self.journal.safe_mode = None;
                self.journal.incidents.clear();
                self.journal.clean_streak_daily_s = 0;
                self.last_tdr_counted_unix_s = None;
                self.storage.save_journal(&self.journal)?;
                Ok(ServiceResponse::Ok {
                    state: Box::new(self.state()),
                })
            }
            ServiceRequest::ReadCpuSensors => {
                let reading = self.cpu_reader.read_sensors();
                Ok(ServiceResponse::CpuSensors { reading })
            }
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
                Ok(ServiceResponse::ComponentStatuses {
                    overview: Box::new(self.components.overview()),
                })
            }
        }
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

        let ref_curve = self.storage.load_reference_curve(profile.gpu)?;
        validate_profile(&profile, ref_curve.as_ref()).map_err(validation_err)?;

        // Any explicit apply cancels a pending delayed auto-apply.
        self.pending_auto_apply = None;

        if profile.is_stock() {
            let status = self.tuner.reset_to_stock(profile.gpu)?;
            if mode == ApplyMode::Daily {
                self.daily.profile = None;
                self.storage.save_daily(&self.daily)?;
            }
            self.close_daily_run_cleanly()?;
            self.active_tuning = ActiveTuningState::Stock;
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
                // Benchmarks/Session runs never count toward Daily safety counters (§5.C).
                self.close_daily_run_cleanly()?;
                let res = self.tuner.apply(&profile)?;
                if res.readback_matched {
                    self.active_tuning = ActiveTuningState::SessionActive {
                        profile_id: profile.id.clone(),
                    };
                    Ok(ServiceResponse::ApplyResult {
                        result: Box::new(res),
                        state: Box::new(self.state()),
                    })
                } else {
                    let detail = res
                        .mismatch_detail
                        .clone()
                        .unwrap_or_else(|| "read-back curve did not match applied curve".into());
                    self.active_tuning = ActiveTuningState::ApplyMismatch {
                        profile_id: profile.id.clone(),
                        detail: detail.clone(),
                    };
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

    fn execute_scheduled_daily_apply(&mut self, reason: PendingApplyReason) {
        let Some(profile) = self.daily.profile.clone() else {
            return;
        };
        if self.journal.safe_mode.is_some() {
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

    fn apply_daily_internal(
        &mut self,
        profile: &TuningProfile,
        persist_daily_profile: bool,
    ) -> Result<millivolt_shared::TunerApplyResult, ServiceError> {
        let now = self.clock.now_unix_s();

        // Write applying.lock immediately before invoking the tuner (§5.C).
        self.storage.write_applying_lock(&ApplyingLock {
            schema_version: STATE_SCHEMA_VERSION,
            profile_id: profile.id.clone(),
            started_at_unix_s: now,
        })?;

        let apply_res = match self.tuner.apply(profile) {
            Ok(res) => res,
            Err(e) => {
                let _ = self.storage.remove_applying_lock();
                self.pending_lock_clear_at_unix_s = None;
                return Err(e);
            }
        };

        if !apply_res.readback_matched {
            let _ = self.storage.remove_applying_lock();
            self.pending_lock_clear_at_unix_s = None;
            let detail = apply_res
                .mismatch_detail
                .clone()
                .unwrap_or_else(|| "read-back curve did not match applied curve".into());
            self.active_tuning = ActiveTuningState::ApplyMismatch {
                profile_id: profile.id.clone(),
                detail: detail.clone(),
            };
            return Err(ServiceError::ApplyMismatch { detail });
        }

        if persist_daily_profile {
            self.daily.profile = Some(profile.clone());
            self.storage.save_daily(&self.daily)?;
        }

        let after_now = self.clock.now_unix_s();
        self.journal.active_run = Some(ActiveDailyRun {
            profile_id: profile.id.clone(),
            active_since_unix_s: after_now,
            last_accounted_unix_s: after_now,
            clean_shutdown: false,
        });
        self.storage.save_journal(&self.journal)?;

        self.active_tuning = ActiveTuningState::DailyActive {
            profile_id: profile.id.clone(),
        };
        // Keep applying.lock for the 15 s settle window, then delete on tick() (§5.C).
        self.pending_lock_clear_at_unix_s = Some(after_now.saturating_add(APPLY_LOCK_SETTLE_S));

        Ok(apply_res)
    }

    fn handle_safe_mode_trip(&mut self) {
        error!("Safe Mode tripped; resetting GPU to stock and halting auto-apply");
        self.pending_auto_apply = None;
        self.pending_lock_clear_at_unix_s = None;
        let _ = self.storage.remove_applying_lock();
        let gpu = self
            .daily
            .profile
            .as_ref()
            .map(|p| p.gpu)
            .unwrap_or_default();
        if let Err(e) = self.tuner.reset_to_stock(gpu) {
            error!(error = %e, "reset_to_stock failed during Safe Mode trip");
        }
        self.journal.active_run = None;
        self.active_tuning = ActiveTuningState::Stock;
        if let Err(e) = self.storage.save_journal(&self.journal) {
            error!(error = %e, "failed to persist Safe Mode state to journal.json");
        }
    }

    fn close_daily_run_cleanly(&mut self) -> Result<(), ServiceError> {
        self.advance_daily_uptime();
        if self.journal.active_run.take().is_some() {
            self.storage.save_journal(&self.journal)?;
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
        let delta = now.saturating_sub(run.last_accounted_unix_s);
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
    ) -> bool {
        Self::prune_expired_incidents(journal);
        journal.incidents.push(IncidentRecord {
            kind,
            recorded_at_unix_s,
            daily_uptime_s_at_event: journal.total_daily_uptime_s,
        });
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

fn validation_err(err: millivolt_shared::ValidationError) -> ServiceError {
    ServiceError::Validation {
        message: err.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{
        CurveSpec, GpuSelector, MemorySpec, MockAclVerifier, MockClock, MockTdrEvents, MockTuner,
        MockTunerCall, TdrEvent, TdrEventKind,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TestHarness {
        engine: ServiceEngine<MockTuner, MockClock, MockAclVerifier, MockTdrEvents>,
        tuner: Arc<MockTuner>,
        clock: Arc<MockClock>,
        acl: Arc<MockAclVerifier>,
        tdr: Arc<MockTdrEvents>,
        state_dir: PathBuf,
    }

    impl TestHarness {
        fn new() -> Self {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let state_dir =
                std::env::temp_dir().join(format!("mv_engine_test_{}_{}", std::process::id(), seq));
            let _ = std::fs::remove_dir_all(&state_dir);
            let tuner = Arc::new(MockTuner::new());
            let clock = Arc::new(MockClock::new(1_700_000_000));
            let acl = Arc::new(MockAclVerifier::healthy());
            let tdr = Arc::new(MockTdrEvents::new());
            let engine = ServiceEngine::new(
                Arc::clone(&tuner),
                Arc::clone(&clock),
                Arc::clone(&acl),
                Arc::clone(&tdr),
                StateStorage::new(&state_dir),
            )
            .unwrap();
            Self {
                engine,
                tuner,
                clock,
                acl,
                tdr,
                state_dir,
            }
        }

        fn reboot(&mut self) {
            self.engine = ServiceEngine::new(
                Arc::clone(&self.tuner),
                Arc::clone(&self.clock),
                Arc::clone(&self.acl),
                Arc::clone(&self.tdr),
                StateStorage::new(&self.state_dir),
            )
            .unwrap();
        }
    }

    impl Drop for TestHarness {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.state_dir);
        }
    }

    fn daily_uv_profile() -> TuningProfile {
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
        let lock_path = StateStorage::new(&h.state_dir).applying_lock_path();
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
        h.reboot();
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
        assert_eq!(h.engine.state().safety, SafetyState::Normal);

        // Second separate TDR 60 s later -> trips Safe Mode and resets GPU to stock.
        h.clock.advance_secs(60);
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

        // Advance 8 hours of crash-free Daily uptime -> counters reset to 0.
        h.clock.advance_secs(CLEAN_RESET_DAILY_UPTIME_S);
        h.engine.tick();
        assert_eq!(h.engine.state().driver_resets_24h, 0);
        assert_eq!(h.engine.state().safety, SafetyState::Normal);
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
        // Default reader reports unavailable cleanly (H9: no fake zeros).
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
            h.engine.handle_request(install.clone(), true),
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
}

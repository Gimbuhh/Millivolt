//! Desktop Auto-tune commands. Only the explicit Run action may start workloads.
use super::*;
pub use millivolt_bench_engine::auto_tune::{
    Decision as AutoTuneDecision, Goal as AutoTuneGoal, Recommendation as AutoTuneRecommendation,
    Stage as AutoTuneStage, Trial as AutoTuneTrial, estimated_minutes as auto_tune_minutes,
};
use millivolt_bench_engine::{
    TuneError, TuneRequest,
    auto_tune::recovery::{Device, Job},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum AutoTuneState {
    #[default]
    Idle,
    Preparing,
    Running {
        trial: Option<AutoTuneTrial>,
        memory_limit: Option<i32>,
    },
    Paused {
        next: AutoTuneTrial,
        reason: Option<String>,
    },
    Finished {
        result: AutoTuneDecision,
    },
    Error {
        message: String,
        saved: bool,
    },
}

enum Action {
    Recover,
    Run(TuneRequest),
    Discard,
    Adopt(TuningProfile),
}

impl AppCore {
    pub fn auto_tune_state(&self) -> AutoTuneState {
        self.bench
            .tune
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn set_tune_state(&self, state: AutoTuneState) {
        *self.bench.tune.write().unwrap_or_else(|e| e.into_inner()) = state;
        let _ = self.events_tx.send(CoreEvent::BenchChanged);
    }

    pub fn dismiss_auto_tune_error(&self) {
        let mut state = self.bench.tune.write().unwrap_or_else(|e| e.into_inner());
        if matches!(*state, AutoTuneState::Error { saved: false, .. }) {
            *state = AutoTuneState::Idle;
            let _ = self.events_tx.send(CoreEvent::BenchChanged);
        }
    }

    /// Search for the chosen results (at least one).
    pub fn start_auto_tune(self: &Arc<Self>, goals: Vec<AutoTuneGoal>) -> Result<(), String> {
        if goals.is_empty() {
            return Err("Choose at least one result.".into());
        }
        self.spawn_tune(Action::Run(TuneRequest::Start {
            improve: None,
            goals,
        }))
    }

    /// Improve stability for an Auto-tuned everyday profile.
    pub fn improve_auto_tune(self: &Arc<Self>, profile: TuningProfile) -> Result<(), String> {
        self.spawn_tune(Action::Run(TuneRequest::Start {
            improve: Some(profile),
            goals: Vec::new(),
        }))
    }

    pub fn resume_auto_tune(self: &Arc<Self>) -> Result<(), String> {
        self.spawn_tune(Action::Run(TuneRequest::Resume))
    }

    /// Only a verified result the user just saw can be adopted.
    pub fn make_auto_tune_everyday(self: &Arc<Self>, shown: TuningProfile) -> Result<(), String> {
        let AutoTuneState::Finished {
            result: AutoTuneDecision::Recommend { results, .. },
        } = self.auto_tune_state()
        else {
            return Err("There is no verified recommendation to apply.".into());
        };
        if !results.iter().any(|r| r.profile == shown) {
            return Err("The recommendation changed. Review it again.".into());
        }
        self.spawn_tune(Action::Adopt(shown))
    }

    pub fn discard_auto_tune(self: &Arc<Self>) -> Result<(), String> {
        self.spawn_tune(Action::Discard)
    }

    pub(crate) fn recover_auto_tune_if_needed(self: &Arc<Self>) {
        if self.bench.is_running() || !self.bench.tune_recovery.swap(false, Ordering::SeqCst) {
            return;
        }
        if self.spawn_tune(Action::Recover).is_err() {
            self.bench.tune_recovery.store(true, Ordering::SeqCst);
        }
    }

    fn spawn_tune(self: &Arc<Self>, action: Action) -> Result<(), String> {
        let core = Arc::clone(self);
        self.spawn_bench_job(SessionKind::AutoTune, move |engine| {
            core.set_tune_state(AutoTuneState::Preparing);
            let state =
                core.tune_action(engine, action)
                    .unwrap_or_else(|message| AutoTuneState::Error {
                        message,
                        saved: Job::exists(&core.bench.store).unwrap_or(true),
                    });
            core.set_tune_state(state);
        })
    }

    fn tune_action(
        self: &Arc<Self>,
        engine: &mut BenchEngine,
        action: Action,
    ) -> Result<AutoTuneState, String> {
        let store = &self.bench.store;
        // A fresh mock service loses its simulated Stock curve on restart.
        // Restore it before reopening a search, without waiting for idle telemetry.
        if self.mock_mode && !matches!(action, Action::Discard) {
            let state = CoreBenchService { core: self.clone() }
                .state()
                .map_err(|e| e.to_string())?;
            if !state.reference_curve_stored
                && state.active_tuning == ActiveTuningState::Stock
                && state.safety == millivolt_shared::SafetyState::Normal
            {
                self.capture_reference_curve_unchecked(GpuSelector::Index(0))
                    .map_err(|e| e.to_string())?;
            }
        }
        if matches!(action, Action::Run(TuneRequest::Start { .. })) {
            match engine.prepare_auto_tune() {
                Ok(()) => {}
                Err(TuneError::Stopped) => return Ok(AutoTuneState::Idle),
                Err(e) => return Err(e.to_string()),
            }
        }
        let service = CoreBenchService { core: self.clone() };
        if matches!(action, Action::Discard) {
            if !Job::exists(store).map_err(|e| e.to_string())? {
                return Ok(AutoTuneState::Idle);
            }
            if service.state().map_err(|e| e.to_string())?.active_tuning == ActiveTuningState::Stock
            {
                Job::discard_at_stock(store, &service).map_err(|e| e.to_string())?;
                return Ok(AutoTuneState::Idle);
            }
        }
        let device = self.tune_device()?;
        if let Action::Adopt(shown) = action {
            return self.adopt_tune(&service, &device, &shown);
        }
        let mut reason = None;
        let discard = matches!(action, Action::Discard);
        if let Action::Run(request) = action {
            match engine.auto_tune(&device, request) {
                Ok(_) => {}
                Err(TuneError::Stopped) => reason = Some("Auto-tune stopped.".into()),
                Err(e) => {
                    if !Job::exists(store).map_err(|e| e.to_string())? {
                        return Err(e.to_string());
                    }
                    reason = Some(e.to_string());
                }
            }
        }
        let Some(saved) = Job::recover(store, &device, &service).map_err(|e| e.to_string())? else {
            return Ok(AutoTuneState::Idle);
        };
        if discard {
            saved.discard(&service).map_err(|e| e.to_string())?;
            return Ok(AutoTuneState::Idle);
        }
        match saved.decision() {
            AutoTuneDecision::Test(next) => Ok(AutoTuneState::Paused {
                next: next.clone(),
                reason,
            }),
            AutoTuneDecision::Interrupted => Err("The saved search cannot resume.".into()),
            result => {
                if let Some(message) = reason {
                    return Err(message);
                }
                Ok(AutoTuneState::Finished {
                    result: result.clone(),
                })
            }
        }
    }

    fn adopt_tune(
        &self,
        service: &CoreBenchService,
        device: &Device,
        shown: &TuningProfile,
    ) -> Result<AutoTuneState, String> {
        let saved = Job::recover(&self.bench.store, device, service)
            .map_err(|e| e.to_string())?
            .ok_or("The recommendation is no longer available.")?;
        let AutoTuneDecision::Recommend { results, .. } = saved.decision() else {
            return Err("Run Auto-tune before applying a result.".into());
        };
        let Some(result) = results.iter().find(|r| &r.profile == shown) else {
            return Err("The recommendation changed. Review it again.".into());
        };
        let state = service.state().map_err(|e| e.to_string())?;
        if !millivolt_bench_engine::auto_tune::recovery::normal(&state) {
            return Err("The service is not ready to apply a profile.".into());
        }
        // A result saved as a favorite earlier is applied as that profile, not saved twice.
        let (selected, new) = {
            let g = self.state.read().unwrap_or_else(|e| e.into_inner());
            super::super::profiles::auto_tune_profile(
                &g,
                result,
                state.daily_profile.as_ref().map(|p| &p.id),
            )?
        };
        if new {
            self.save_custom_profile(selected.clone())?;
        }
        service
            .apply(&selected, ApplyMode::Daily)
            .map_err(|e| format!("The profile was saved, but could not be applied. {e}"))?;
        saved.discard(service).map_err(|e| {
            format!("The profile is active. The saved search could not be cleared. {e}")
        })?;
        Ok(AutoTuneState::Idle)
    }

    /// Both documents come from the service. Neither cached UI state nor the
    /// checkpoint is authoritative for the current card.
    pub(super) fn tune_device(&self) -> Result<Device, String> {
        let gpu = GpuSelector::Index(0);
        let reference = match self
            .service
            .send(ServiceRequest::GetReferenceCurve { gpu })
            .map_err(|e| e.to_string())?
        {
            ServiceResponse::ReferenceCurve { curve } => *curve,
            ServiceResponse::Error { error } => return Err(error.to_string()),
            other => return Err(unexpected("GetReferenceCurve", &other).to_string()),
        };
        let status = match self
            .service
            .send(ServiceRequest::GetTunerStatus { gpu })
            .map_err(|e| e.to_string())?
        {
            ServiceResponse::TunerStatus { status } => status,
            ServiceResponse::Error { error } => return Err(error.to_string()),
            other => return Err(unexpected("GetTunerStatus", &other).to_string()),
        };
        if status.gpu != gpu
            || status.gpu_name != reference.gpu_name
            || status.gpu_pci_ids != reference.gpu_pci_ids
            || [&status.gpu_name, &status.gpu_pci_ids]
                .iter()
                .any(|v| v.as_deref().is_none_or(|s| s.trim().is_empty()))
        {
            return Err("The saved reference curve does not identify the current graphics card. Capture a new curve at Stock.".into());
        }
        if let Ok(mut cache) = self.state.write() {
            cache.reference_curve = Some(reference.clone());
        }
        self.emit_state_changed();
        let memory_limit = if self.mock_mode {
            Some(1500)
        } else {
            millivolt_win32::nvapi::memory_limit_mhz(
                status.gpu_name.as_deref().unwrap_or_default(),
                status.gpu_pci_ids.as_deref().unwrap_or_default(),
            )
        };
        Ok(Device {
            reference,
            memory_limit,
        })
    }
}

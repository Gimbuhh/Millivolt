//! Desktop Auto-tune commands. Only the explicit Run action may start workloads.
use super::*;
pub use millivolt_bench_engine::AutoTuneRecord;
pub use millivolt_bench_engine::auto_tune::{
    Decision as AutoTuneDecision, Goal as AutoTuneGoal, Recommendation as AutoTuneRecommendation,
    Stage as AutoTuneStage, Trial as AutoTuneTrial, estimated_minutes as auto_tune_minutes,
};
use millivolt_bench_engine::{
    TuneError, TuneRequest,
    auto_tune::{
        Score,
        recovery::{Device, Job},
    },
};
use millivolt_shared::BENCH_SCHEMA_VERSION;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum AutoTuneState {
    #[default]
    Idle,
    Preparing,
    Running {
        verified: Vec<AutoTuneRecommendation>,
        trial: Option<AutoTuneTrial>,
        memory_limit: Option<i32>,
    },
    Paused {
        stock: Score,
        verified: Vec<AutoTuneRecommendation>,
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
    pub fn start_auto_tune(
        self: &Arc<Self>,
        goals: Vec<AutoTuneGoal>,
        adaptive: bool,
    ) -> Result<(), String> {
        if goals.is_empty() {
            return Err("Choose at least one result.".into());
        }
        self.spawn_tune(Action::Run(TuneRequest::Start {
            adaptive,

            improve: None,
            goals,
        }))
    }

    /// Improve stability for an Auto-tuned everyday profile.
    pub fn review_stability(
        &self,
        profile: &TuningProfile,
        symptom: crate::core::Symptom,
    ) -> Result<crate::core::Review, String> {
        let device = self.tune_device()?;
        let mut review = crate::core::Review::new(&device, profile, symptom).map_err(|_| {
            "No compatible adjustment for this symptom. Check Stock and the reference curve."
                .to_owned()
        })?;
        review.goal = self
            .auto_tune_history()
            .iter()
            .filter(|r| r.context == device.context)
            .flat_map(|r| &r.results)
            .find(|result| crate::core::same_settings(&result.profile, profile))
            .and_then(|result| result.goals.first().copied());
        Ok(review)
    }
    pub fn record_stability_report(
        &self,
        profile: TuningProfile,
        symptom: crate::core::Symptom,
        proposal: Option<TuningProfile>,
    ) -> Result<(), String> {
        let mut g = self.state.write().map_err(|_| "Settings unavailable")?;
        let mut settings = g.settings.clone();
        let reports = &mut settings.stability_reports;
        reports.insert(
            0,
            millivolt_shared::StabilityReport {
                observed_unix_s: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
                profile,
                symptom,
                proposal,
            },
        );
        reports.truncate(100);
        self.persist_settings(&settings)?;
        g.settings = settings;
        Ok(())
    }
    pub fn improve_auto_tune(
        self: &Arc<Self>,
        profile: TuningProfile,
        review: crate::core::Review,
    ) -> Result<(), String> {
        self.record_stability_report(
            profile.clone(),
            review.symptom,
            Some(review.candidate.clone()),
        )?;
        self.spawn_tune(Action::Run(TuneRequest::Start {
            adaptive: false,
            improve: Some(Box::new((profile, review))),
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

    /// Completed Auto-tune runs saved in `benchmarks\auto-tune-history\`, newest first.
    pub fn auto_tune_history(&self) -> Vec<AutoTuneRecord> {
        self.bench.store.list_auto_tune_records()
    }

    /// Delete one archived Auto-tune run from `benchmarks\auto-tune-history\`.
    pub fn delete_auto_tune_record(&self, id: &str) -> Result<(), String> {
        self.bench
            .store
            .delete_auto_tune_record(id)
            .map_err(|e| e.to_string())
    }

    /// Archive the currently finished Auto-tune run into `benchmarks\auto-tune-history\`.
    pub fn archive_current_auto_tune(&self) -> Result<String, String> {
        let AutoTuneState::Finished {
            result: AutoTuneDecision::Recommend { stock, results },
        } = self.auto_tune_state()
        else {
            return Err("There is no finished Auto-tune run to archive.".into());
        };
        if results.is_empty() {
            return Err("This run has no verified results to archive.".into());
        }
        let gpu_name = self
            .state
            .read()
            .ok()
            .and_then(|g| {
                g.telemetry
                    .as_ref()
                    .map(|t| t.gpu.name.clone())
                    .or_else(|| g.tuner_status.as_ref().and_then(|t| t.gpu_name.clone()))
                    .or_else(|| g.reference_curve.as_ref().and_then(|r| r.gpu_name.clone()))
            })
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "NVIDIA GPU".into());
        self.save_auto_tune_archive(gpu_name, stock, &results, None, None)?;
        Ok("Saved run to Past runs".into())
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
        self.spawn_job(
            SessionKind::AutoTune,
            false,
            if matches!(action, Action::Run(_)) {
                super::JobPower::AutoTune
            } else {
                super::JobPower::Normal
            },
            move |engine| {
                core.set_tune_state(AutoTuneState::Preparing);
                let state = core.tune_action(engine, action).unwrap_or_else(|message| {
                    AutoTuneState::Error {
                        message,
                        saved: Job::exists(&core.bench.store).unwrap_or(true),
                    }
                });
                core.set_tune_state(state);
            },
        )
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
        let completed_fresh = match &action {
            Action::Run(TuneRequest::Start { .. }) => Some(true),
            Action::Run(TuneRequest::Resume) => Some(false),
            _ => None,
        };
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
        let Some(saved) =
            Job::recover_with_boot(store, &device, &service, Some(boot_time_unix_s()))
                .map_err(|e| e.to_string())?
        else {
            return Ok(AutoTuneState::Idle);
        };
        if discard {
            saved.discard(&service).map_err(|e| e.to_string())?;
            return Ok(AutoTuneState::Idle);
        }
        if saved.budget_exhausted() && matches!(saved.decision(), AutoTuneDecision::Test(_)) {
            reason = Some(millivolt_bench_engine::auto_tune::recovery::Error::Budget.to_string());
            if !saved.verified().is_empty()
                && !self.auto_tune_history().iter().any(|r| {
                    r.context == device.context
                        && r.stock == saved.stock()
                        && r.results == saved.verified()
                })
            {
                self.save_auto_tune_archive(
                    device.reference.gpu_name.clone().unwrap_or_default(),
                    saved.stock(),
                    saved.verified(),
                    None,
                    device.context.clone(),
                )?;
            }
        }
        match saved.decision() {
            AutoTuneDecision::Test(next) => Ok(AutoTuneState::Paused {
                next: next.clone(),
                stock: saved.stock(),
                verified: saved.verified().to_vec(),
                reason,
            }),
            AutoTuneDecision::Interrupted => Err("The saved search cannot resume.".into()),
            result => {
                if let Some(message) = reason {
                    return Err(message);
                }
                if let Some(fresh_start) = completed_fresh
                    && let AutoTuneDecision::Recommend { stock, results } = result
                    && !results.is_empty()
                {
                    let duration_s = fresh_start
                        .then(|| self.bench_elapsed().as_secs() as u32)
                        .filter(|&s| s > 0);
                    self.archive_auto_tune_run(&device, *stock, results, duration_s);
                }
                Ok(AutoTuneState::Finished {
                    result: result.clone(),
                })
            }
        }
    }

    fn archive_auto_tune_run(
        &self,
        device: &Device,
        stock: Score,
        results: &[AutoTuneRecommendation],
        duration_s: Option<u32>,
    ) {
        let gpu_name = device
            .reference
            .gpu_name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "NVIDIA GPU".into());
        if let Err(err) = self.save_auto_tune_archive(
            gpu_name,
            stock,
            results,
            duration_s,
            device.context.clone(),
        ) {
            warn!(error = %err, "failed to archive finished Auto-tune run");
        }
    }

    fn save_auto_tune_archive(
        &self,
        gpu_name: String,
        stock: Score,
        results: &[AutoTuneRecommendation],
        duration_s: Option<u32>,
        context: Option<millivolt_shared::MeasurementContext>,
    ) -> Result<(), String> {
        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let base = format!("tune-{now_s}");
        let id = if self.bench.store.load_auto_tune_record(&base).is_err() {
            base
        } else {
            (2..100)
                .map(|n| format!("{base}-{n}"))
                .find(|id| self.bench.store.load_auto_tune_record(id).is_err())
                .unwrap_or_else(|| format!("{base}-x"))
        };
        let record = AutoTuneRecord {
            context,
            app_version: Some(millivolt_shared::APP_VERSION.into()),
            schema_version: BENCH_SCHEMA_VERSION,
            id,
            created_unix_s: now_s,
            gpu_name,
            duration_s,
            stock,
            results: results.to_vec(),
        };
        self.bench
            .store
            .save_auto_tune_record(&record)
            .map_err(|e| e.to_string())
    }

    fn adopt_tune(
        &self,
        service: &CoreBenchService,
        device: &Device,
        shown: &TuningProfile,
    ) -> Result<AutoTuneState, String> {
        let saved =
            Job::recover_with_boot(&self.bench.store, device, service, Some(boot_time_unix_s()))
                .map_err(|e| e.to_string())?
                .ok_or("The recommendation is no longer available.")?;
        let AutoTuneDecision::Recommend { stock, results } = saved.decision() else {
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
                *stock,
                state.daily_profile.as_ref().map(|p| &p.id),
            )?
        };
        if new {
            self.save_custom_profile(selected.clone())?;
        }
        // Only a recommendation just verified against the live device can clear this gate.
        let key = millivolt_shared::tuning_fingerprint(&selected);
        {
            let mut g = self.state.write().map_err(|_| "Settings unavailable")?;
            let mut settings = g.settings.clone();
            settings.imported_settings.retain(|k| k != &key);
            settings.imported_passes.retain(|pass| pass.settings != key);
            if settings != g.settings {
                self.persist_settings(&settings)?;
                g.settings = settings;
            }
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
    /// Focus and Auto-tune use the same live identity and driver limit checks.
    pub fn focus_device(&self) -> Result<(millivolt_shared::ReferenceCurveDocument, i32), String> {
        let d = self.tune_device()?;
        Ok((
            d.reference,
            d.memory_limit
                .unwrap_or(0)
                .clamp(0, millivolt_shared::MAX_MEM_OFFSET_MHZ),
        ))
    }

    pub(crate) fn tune_device(&self) -> Result<Device, String> {
        let gpu = GpuSelector::Index(0);
        let reference = match self
            .service
            .send(ServiceRequest::GetReferenceCurve { gpu })
            .map_err(|e| e.to_string())?
        {
            ServiceResponse::ReferenceCurve { curve } => *curve,
            // Callers wrap this message again, so don't repeat "validation error:".
            ServiceResponse::Error {
                error: ServiceError::Validation { message },
            } => return Err(message),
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
            context: Some(measurement_context(self.mock_mode)),
            reference,
            memory_limit,
        })
    }
}

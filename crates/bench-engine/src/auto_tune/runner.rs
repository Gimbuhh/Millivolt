//! Runs under the desktop's exclusive benchmark job slot. The caller supplies
//! a freshly verified reference and capability limit, never a saved trial.
use super::*;
use crate::auto_tune::{
    Decision, Evidence, Goal, Score, SearchError,
    recovery::{self, Baseline, Device, Job},
};
use millivolt_shared::{STRESS_CYCLE, StressCycle, StressLoad};
use tracing::{info, warn};

pub enum TuneRequest {
    /// `goals` are the results to verify. Improve stability ignores them.
    Start {
        adaptive: bool,
        improve: Option<Box<(TuningProfile, crate::auto_tune::stability::Review)>>,
        goals: Vec<Goal>,
    },
    Resume,
}

#[derive(Debug, thiserror::Error)]
pub enum TuneError {
    #[error("Auto-tune stopped")]
    Stopped,
    #[error("{0}")]
    Paused(String),
    #[error(transparent)]
    Recovery(#[from] recovery::Error),
    #[error(transparent)]
    Service(#[from] ServiceError),
}

impl From<Stop> for TuneError {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Abort => Self::Stopped,
            Stop::Pause(reason) => Self::Paused(reason),
            Stop::Changed => Self::Recovery(recovery::Error::Changed),
        }
    }
}

impl BenchEngine {
    /// First-time preparation only. Never recapture over an interrupted search.
    pub fn prepare_auto_tune(&mut self) -> Result<(), TuneError> {
        if Job::exists(&self.store)?
            || self
                .store
                .load_queue()
                .map_err(recovery::Error::from)?
                .is_some()
            || self.store.running_stress().is_some()
        {
            return Err(TuneError::Paused(
                "Finish or discard the previous job first.".into(),
            ));
        }
        let state = self.service.state()?;
        if state.reference_curve_stored {
            return Ok(());
        }
        if state.active_tuning != ActiveTuningState::Stock || state.pending_reboot {
            return Err(TuneError::Paused(
                "Return to Stock to capture the first reference curve.".into(),
            ));
        }
        self.progress = BenchProgress {
            kind: SessionKind::AutoTune,
            running: true,
            mode: Some(BenchMode::Workload),
            ..Default::default()
        };
        self.drain_pending()?;
        self.preflight(BenchMode::Workload)
            .map_err(TuneError::Paused)?;
        let check = self.service.verify()?;
        if !check.matched || check.active != ActiveTuningState::Stock {
            return Err(recovery::Error::Changed.into());
        }
        self.ensure_reference_curve()?;
        Ok(())
    }

    /// Start or explicitly continue one search. The caller retains the checkpoint
    /// until the result is dismissed. No proposal is automatically adopted.
    pub fn auto_tune(
        &mut self,
        device: &Device,
        request: TuneRequest,
    ) -> Result<Decision, TuneError> {
        self.progress = BenchProgress {
            kind: SessionKind::AutoTune,
            running: true,
            mode: Some(BenchMode::Workload),
            ..Default::default()
        };
        self.publish();
        let result = self.tune_inner(device, request);
        match &result {
            Ok(_) => self.finish_routine("Auto-tune finished."),
            Err(TuneError::Stopped) => self.finish_routine("Auto-tune stopped."),
            Err(e) => self.finish_progress(Some(e.to_string())),
        }
        result
    }

    fn tune_inner(&mut self, device: &Device, request: TuneRequest) -> Result<Decision, TuneError> {
        let gpu = device
            .reference
            .gpu_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or(recovery::Error::Invalid)?;
        if device
            .reference
            .gpu_pci_ids
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        {
            return Err(recovery::Error::Invalid.into());
        }
        if self
            .store
            .load_queue()
            .map_err(recovery::Error::from)?
            .is_some()
            || self.store.running_stress().is_some()
        {
            return Err(TuneError::Paused(
                "Finish or discard the previous test first.".into(),
            ));
        }
        self.drain_pending()?;
        if let TuneRequest::Start {
            improve: Some(pair),
            ..
        } = &request
        {
            pair.1
                .validate(device, &pair.0)
                .map_err(recovery::Error::from)?;
        }
        let mut saved = match request {
            TuneRequest::Start { .. } => {
                if Job::exists(&self.store)? {
                    return Err(recovery::Error::Exists.into());
                }
                None
            }
            _ => Some(
                Job::recover_with_boot(
                    &self.store,
                    device,
                    &*self.service,
                    Some(self.env.boot_time_unix_s()),
                )?
                .ok_or(recovery::Error::NotReady)?,
            ),
        };
        if let Some(job) = &saved
            && matches!(request, TuneRequest::Resume)
            && !matches!(job.decision(), Decision::Test(_))
        {
            return Ok(job.decision().clone());
        }
        self.preflight(BenchMode::Workload)
            .map_err(TuneError::Paused)?;
        self.drain_pending()?;
        let state = self.service.state()?;
        if !recovery::normal(&state) {
            return Err(recovery::Error::Blocked.into());
        }
        // Resume, like Start, sets a verified everyday or until-reboot profile aside: the
        // service applies the everyday profile again at sign-in after a restart mid-search.
        let prior = match &state.active_tuning {
            ActiveTuningState::Stock => None,
            ActiveTuningState::DailyActive { profile_id } => state
                .daily_profile
                .filter(|p| p.id == *profile_id)
                .map(|p| (p, ApplyMode::Daily)),
            ActiveTuningState::SessionActive { profile_id } => state
                .session_profile
                .filter(|p| p.id == *profile_id)
                .map(|p| (p, ApplyMode::Session)),
            _ => return Err(recovery::Error::Blocked.into()),
        };
        let boot = self.env.boot_time_unix_s();
        if state.active_tuning != ActiveTuningState::Stock {
            let check = self.service.verify()?;
            if prior.is_none() || !check.matched || check.active != state.active_tuning {
                return Err(recovery::Error::Changed.into());
            }
            self.service.apply(&stock_profile(), ApplyMode::Session)?;
        }
        // Never put back the settings Improve stability was asked to fix. A saved job
        // rules them out below; this covers a stop before the job exists.
        let improving_prior = matches!((&request, &prior),
            (TuneRequest::Start { improve: Some(pair), .. }, Some((profile, _)))
            if millivolt_shared::tuning_fingerprint(&pair.0)
                == millivolt_shared::tuning_fingerprint(profile));
        let result = self.run_search(device, gpu, request, &mut saved);
        // Keep Stock after ambiguous failures. Restore only a known, unchanged
        // prior profile on an orderly stop or completion.
        if (result.is_ok() || matches!(result, Err(TuneError::Stopped)))
            && let Some((profile, mode)) = prior
            && !improving_prior
            && same_boot(boot, self.env.boot_time_unix_s())
        {
            if saved.as_ref().is_some_and(|job| job.ruled_out(&profile)) {
                warn!(
                    profile = %profile.id,
                    "not restoring previous profile because Auto-tune confirmed instability at or above those settings; leaving card at stock"
                );
            } else {
                let current = recovery::confirmed_stock(&*self.service)?;
                if mode == ApplyMode::Session
                    || (!current.daily_paused && current.daily_profile.as_ref() == Some(&profile))
                {
                    self.progress.step = BenchStep::Restoring;
                    self.publish();
                    if let Err(e) =
                        self.service
                            .apply_if_revision(&profile, mode, current.tuning_revision)
                        && !matches!(e, ServiceError::StaleTuningRevision { .. })
                    {
                        if let Err(reset) = crate::engine::reset_after_failed_restore(
                            &*self.service,
                            current.tuning_revision,
                        ) {
                            warn!(error = %reset, "couldn't set the card to stock after the restore failed");
                        }
                        return Err(e.into());
                    }
                }
            }
        }
        result
    }

    fn run_search(
        &mut self,
        device: &Device,
        gpu: &str,
        request: TuneRequest,
        saved: &mut Option<Job>,
    ) -> Result<Decision, TuneError> {
        let job = match request {
            TuneRequest::Start {
                improve,
                goals,
                adaptive,
            } => {
                let (improve, review) = improve.map(|pair| *pair).unzip();
                let goals = if improve.is_some() { Vec::new() } else { goals };
                if improve.is_none() && goals.is_empty() {
                    return Err(recovery::Error::from(SearchError::NoGoals).into());
                }
                let before = recovery::confirmed_stock(&*self.service)?;
                let limit = device.memory_limit.filter(|&mhz| {
                    goals
                        .iter()
                        .any(|g| g.needs_boost() && (!adaptive || *g == Goal::Performance))
                        && mhz >= crate::auto_tune::MEMORY_STEP_MHZ
                });
                self.env.tuning_trial(None, limit, &[]);
                self.progress.profile_name = Some("Stock".into());
                let reset = before.last_driver_reset_unix_s;
                let at_stock = |s: &ServiceState| {
                    recovery::normal(s)
                        && s.active_tuning == ActiveTuningState::Stock
                        && s.last_driver_reset_unix_s == reset
                };
                // Like a trial, an incomplete Stock measurement is measured again once.
                let mut measurement = self.tune_benchmark(gpu);
                self.end_measurement()?;
                if matches!(measurement, Ok((Evidence::Inconclusive, _)))
                    && at_stock(&recovery::confirmed_stock(&*self.service)?)
                {
                    info!("auto-tune Stock measurement incomplete: measuring again");
                    measurement = self.tune_benchmark(gpu);
                    self.end_measurement()?;
                }
                let incomplete = || {
                    TuneError::Paused(
                        "Stock did not pass with complete clock and power readings.".into(),
                    )
                };
                let (Evidence::Passed(stock), Some(sustained_mhz)) = measurement? else {
                    return Err(incomplete());
                };
                // Screening points are ranked against a Stock screening measured the same
                // way. The benchmark reads differently (605 against 663 FPS for one profile).
                // Both mixes start with the same scored sustained part.
                let plan = Screen {
                    cycles: 1,
                    cycle: StressCycle::Screening,
                    settle_early: false,
                    bandwidth: false,
                };
                self.progress.run_number += 1;
                let mut screening = self.tune_screen(gpu, plan, &at_stock);
                self.end_measurement()?;
                if matches!(screening, Ok(Evidence::Inconclusive))
                    && at_stock(&recovery::confirmed_stock(&*self.service)?)
                {
                    info!("auto-tune Stock screening incomplete: measuring again");
                    screening = self.tune_screen(gpu, plan, &at_stock);
                    self.end_measurement()?;
                }
                let after = recovery::confirmed_stock(&*self.service)?;
                if after.last_driver_reset_unix_s != reset {
                    return Err(TuneError::Paused(
                        "The graphics driver reset at Stock.".into(),
                    ));
                }
                let Evidence::Passed(screen) = screening? else {
                    return Err(incomplete());
                };
                saved.insert(Job::create_policy(
                    &self.store,
                    device.clone(),
                    Baseline {
                        stock,
                        screen,
                        sustained_mhz,
                        improve,
                        review,
                        goals,
                    },
                    adaptive,
                )?)
            }
            TuneRequest::Resume => {
                let job = saved.as_mut().ok_or(recovery::Error::NotReady)?;
                job.resume(device, &*self.service)?;
                job
            }
        };
        while matches!(job.decision(), Decision::Test(_)) {
            self.drain_pending()?;
            // Decision 5: require confirmed driver-recovery protection before starting each trial.
            if let Err(reason) = self.env.check_driver_recovery_protection() {
                job.pause(&*self.service)?;
                return Err(TuneError::Paused(reason));
            }
            let baseline_reset = self.service.state()?.last_driver_reset_unix_s;
            let began_s = self.now_s();
            let trial =
                job.begin_with_boot(&*self.service, began_s, self.env.boot_time_unix_s())?;
            self.env
                .tuning_trial(Some(&trial), job.memory_limit(), job.verified());
            self.progress.profile_name = Some(trial.profile.name.clone());
            self.progress.fps = None;
            self.progress.run_number += 1;
            // An incomplete measurement or workload startup problem says nothing about the
            // settings. Measure again once while the trial is still applied, so an unattended
            // run pauses only when the problem repeats, and keep the trial queued on startup errors.
            let mut measured_again = false;
            let evidence = loop {
                self.incomplete = None;
                let measurement = match trial.stress() {
                    Some((cycles, cycle)) => {
                        let owns = |s: &ServiceState| job.still_running(s);
                        let plan = Screen {
                            cycles,
                            cycle,
                            settle_early: trial.settle_early,
                            bandwidth: trial.measures_bandwidth(),
                        };
                        self.tune_screen(gpu, plan, &owns)
                    }
                    None => self.tune_benchmark(gpu).map(|(e, _)| e),
                };
                let settle = self.end_measurement();
                // A cancellation during settling cannot erase an observed failure.
                if matches!(measurement, Ok(Evidence::Unstable))
                    && let Err(stop) = settle
                {
                    job.finish(&*self.service, &trial, Evidence::Unstable)?;
                    return Err(stop.into());
                }
                let evidence = match settle.and(measurement) {
                    Ok(e) => e,
                    Err(Stop::Abort) => {
                        job.stop(&*self.service)?;
                        return Err(TuneError::Stopped);
                    }
                    Err(Stop::Pause(reason)) => {
                        if !measured_again
                            && !self
                                .driver_reset_since(began_s, baseline_reset)
                                .unwrap_or(true)
                            && self
                                .service
                                .state()
                                .is_ok_and(|state| job.still_running(&state))
                        {
                            info!(
                                %reason,
                                "auto-tune trial startup/infrastructure problem: trying again once"
                            );
                            measured_again = true;
                            continue;
                        }
                        // Startup/infrastructure problems do not count against the setting:
                        // keep the trial queued (unless a driver reset occurred).
                        job.stop(&*self.service)?;
                        return Err(TuneError::Paused(reason));
                    }
                    Err(stop @ Stop::Changed) => {
                        job.pause(&*self.service)?;
                        return Err(stop.into());
                    }
                };
                if matches!(evidence, Evidence::Inconclusive)
                    && !measured_again
                    && !self
                        .driver_reset_since(began_s, baseline_reset)
                        .unwrap_or(true)
                    && self
                        .service
                        .state()
                        .is_ok_and(|state| job.still_running(&state))
                {
                    info!("auto-tune trial measurement incomplete: measuring again");
                    measured_again = true;
                    continue;
                }
                break evidence;
            };
            // A failed setting usually resets the driver, which the service may report only
            // after the workload ended.
            let failed = matches!(evidence, Evidence::Unstable)
                || self
                    .driver_reset_since(began_s, baseline_reset)
                    .unwrap_or(true);
            if let Err(error) = job.finish(&*self.service, &trial, evidence) {
                // A failed state query can leave the pending trial applied.
                // Retry cleanup and preserve the checkpoint if still unreachable.
                job.pause(&*self.service)?;
                return Err(error.into());
            }
            if job.paused() {
                return Err(TuneError::Paused(incomplete_reason(
                    self.incomplete,
                    measured_again,
                )));
            }
            self.progress.completed_runs += 1;
            // Let the driver recover before the next start.
            if failed
                && matches!(job.decision(), Decision::Test(_))
                && let Err(stop) = self.wait_until_idle()
            {
                job.pause(&*self.service)?;
                return Err(stop.into());
            }
        }
        Ok(job.decision().clone())
    }

    fn end_measurement(&mut self) -> Result<(), Stop> {
        self.workload.kill();
        self.progress.step = BenchStep::Checking;
        self.publish();
        self.wait_quietly(POST_RUN_SETTLE_MS)
    }

    /// The full warm-up limit even after a verification: the warm-up ends once the
    /// temperature settles, and an unsettled comparison would only pause the search.
    fn tune_benchmark(&mut self, gpu: &str) -> Result<(Evidence, Option<u32>), Stop> {
        let preset = WorkloadPreset::Standard;
        let warmup_max_ms = self.config.warmup_max_ms;
        let measurement = self.measure_workload(
            crate::auto_tune::SCENE,
            preset,
            &mut None,
            Some(gpu),
            warmup_max_ms,
        )?;
        Ok(match measurement {
            Measure::Done(m) => {
                let metrics = compute_run_metrics(&m.frames, &m.avg_telemetry, &m.all_telemetry);
                let mut clocks: Vec<_> = m
                    .avg_telemetry
                    .iter()
                    .filter_map(|s| s.gpu_clock_mhz.filter(|c| *c > 0))
                    .collect();
                clocks.sort_unstable();
                let clock = (clocks.len() >= m.avg_telemetry.len().div_ceil(2))
                    .then(|| clocks.get(clocks.len() / 2).copied())
                    .flatten();
                let sections = crate::metrics::section_fps(&m.frames, preset);
                let evidence = match (metrics.avg_gpu_w, metrics.one_pct_low_fps, clock) {
                    (Some(w), Some(low), Some(_))
                        if m.settled && !metrics.interference && sections.is_some() =>
                    {
                        Evidence::Passed(Score {
                            section_fps: sections,
                            one_pct_low_fps: Some(low),
                            clock_mhz: clock,
                            temp_c: metrics.max_gpu_temp_c.map(|v| v as f32),
                            ..Score::new(metrics.avg_fps, w)
                        })
                    }
                    (w, low, clock) => {
                        self.incomplete = Some(if !m.settled {
                            "The GPU temperature did not settle before the comparison."
                        } else if metrics.interference {
                            "Another program used the graphics card during the comparison."
                        } else {
                            "Cold Current did not return complete readings."
                        });
                        inconclusive(&format!(
                            "comparison: settled={} interference={} sections={} power={} one_pct_low={} clock={}",
                            m.settled,
                            metrics.interference,
                            sections.is_some(),
                            w.is_some(),
                            low.is_some(),
                            clock.is_some()
                        ))
                    }
                };
                (evidence, clock)
            }
            Measure::Unstable(_) => (Evidence::Unstable, None),
            Measure::Failed(reason) => {
                (inconclusive(&format!("comparison failed: {reason}")), None)
            }
            Measure::Discard(reason) => (
                inconclusive(&format!("comparison discarded: {reason:?}")),
                None,
            ),
        })
    }

    /// Validate every repetition's load order and frame coverage. Only sustained
    /// frames contribute to ranking. Keep bounded sums even for verification.
    /// `owns` rechecks the card's state at each calculation check.
    fn tune_screen(
        &mut self,
        gpu: &str,
        plan: Screen,
        owns: &dyn Fn(&ServiceState) -> bool,
    ) -> Result<Evidence, Stop> {
        let Screen {
            cycles: minutes,
            cycle,
            settle_early,
            bandwidth,
        } = plan;
        let duration_ms = minutes * cycle.ms();
        let extra = if bandwidth {
            crate::auto_tune::BANDWIDTH_MS
        } else {
            0
        };
        let mut load = StressLoad::Sustained;
        let mut checks = 0;
        self.progress.step = BenchStep::Stressing {
            elapsed_s: 0,
            total_s: (duration_ms + extra) / 1000,
            load,
            checks_passed: checks,
        };
        self.publish();
        if self
            .launch_workload(crate::auto_tune::SCENE, Some(gpu))?
            .is_err()
        {
            return Ok(Evidence::Unstable);
        }
        if self
            .workload
            .send(&WorkloadCommand::Stress {
                duration_ms,
                bandwidth_ms: extra,
                cycle,
            })
            .is_err()
        {
            return Ok(inconclusive("stress command not delivered"));
        }
        let start = self.env.now_ms();
        let deadline = start + u64::from(duration_ms + extra) + stress::STRESS_GRACE_MS;
        let mut expected = cycle
            .parts()
            .into_iter()
            .cycle()
            .take(minutes as usize * STRESS_CYCLE.len());
        let mut score = Sustained::default();
        // Each repetition's sustained part, for an early pass once the readings settle.
        let mut segment = Sustained::default();
        let mut settled: Vec<(Option<f32>, Option<u32>)> = Vec::new();
        let mut segment_start = start;
        let mut samples = Vec::new();
        // Per minute, for how long the card keeps warming up during verification.
        let mut minute = Sustained::default();
        let mut minute_no = 0;
        let mut bandwidth_gbs = None;
        let mut frames_seen = false;
        let mut started = false;
        while self.env.now_ms() < deadline {
            match self.next(deadline)? {
                Some(BenchEvent::Workload(WorkloadEvent::Phase { phase })) => {
                    let Some((next, _)) = expected.next() else {
                        return Ok(inconclusive(&format!("unexpected extra phase {phase}")));
                    };
                    if next.phase() != phase || (started && !frames_seen) {
                        return Ok(inconclusive(&format!(
                            "phase {phase} (expected {}), frames in {load:?}: {frames_seen}",
                            next.phase()
                        )));
                    }
                    if started && load == StressLoad::Sustained {
                        // Each heavy segment has equal duration. Never integrate over a light load.
                        let Some(w) = crate::metrics::weighted_power(
                            &samples,
                            f64::from(cycle.sustained_ms()),
                        ) else {
                            return Ok(inconclusive(&format!(
                                "sustained power from {} readings",
                                samples.len()
                            )));
                        };
                        score.watts += w;
                        score.readings += 1;
                        samples.clear();
                        settled.push((segment.temp_c, segment.median_clock()));
                        segment = Sustained::default();
                    }
                    let done = score.readings;
                    if settle_early
                        && next == StressLoad::Sustained
                        && done >= crate::auto_tune::SETTLED_VERIFY_MINUTES
                        && done < minutes
                        && frames_seen
                        && checks
                            >= done * cycle.ms() / millivolt_shared::STRESS_CHECK_INTERVAL_MS - done
                        && !bandwidth
                        && readings_settled(&settled)
                    {
                        minute.log_minute(done);
                        info!(minutes = done, "auto-tune verification settled early");
                        return Ok(score.evidence(done, cycle.sustained_ms(), None));
                    }
                    segment_start = self.env.now_ms();
                    started = true;
                    frames_seen = false;
                    load = next;
                }
                Some(BenchEvent::Workload(WorkloadEvent::Frames { phase, samples })) => {
                    if !started || phase != load.phase() {
                        return Ok(inconclusive(&format!(
                            "frames for phase {phase} during {load:?}"
                        )));
                    }
                    frames_seen |= !samples.is_empty();
                    if load == StressLoad::Sustained {
                        score.frames(&samples);
                    }
                }
                Some(BenchEvent::Workload(WorkloadEvent::Checksum { ok: true, .. })) => {
                    checks += 1;
                    if !owns(&self.service_state()?) {
                        // finish() classifies a reset after the driver settling period.
                        return Ok(inconclusive("trial settings no longer applied at a check"));
                    }
                }
                Some(BenchEvent::Workload(WorkloadEvent::Bandwidth { gbs, ok })) => {
                    if !ok {
                        return Ok(Evidence::Unstable);
                    }
                    bandwidth_gbs = Some(gbs).filter(|g| g.is_finite() && *g > 0.0);
                }
                Some(BenchEvent::Workload(WorkloadEvent::Finished)) => {
                    if minutes == 0 {
                        if !bandwidth || bandwidth_gbs.is_none() || !owns(&self.service_state()?) {
                            return Ok(inconclusive("bandwidth-only trial without a reading"));
                        }
                        return Ok(Evidence::Passed(Score {
                            bandwidth_gbs,
                            ..Score::default()
                        }));
                    }
                    // Check read-backs take time. Allow one delayed check per minute.
                    let elapsed = self.env.now_ms().saturating_sub(start);
                    if expected.next().is_some()
                        || !frames_seen
                        || checks < millivolt_shared::minimum_stress_checks(duration_ms, minutes)
                        || elapsed < u64::from(duration_ms)
                        || bandwidth && bandwidth_gbs.is_none()
                    {
                        return Ok(inconclusive(&format!(
                            "finished early or short: {elapsed} ms of {duration_ms}, {checks} checks, frames in {load:?}: {frames_seen}"
                        )));
                    }
                    if minutes > 1 && minute_no < minutes {
                        minute.log_minute(minutes);
                    }
                    return Ok(match score.evidence(minutes, cycle.sustained_ms(), None) {
                        Evidence::Passed(s) => Evidence::Passed(Score { bandwidth_gbs, ..s }),
                        other => other,
                    });
                }
                Some(BenchEvent::Workload(ev)) => match workload_failure(ev) {
                    Some(Measure::Unstable(_)) => return Ok(Evidence::Unstable),
                    Some(Measure::Failed(reason)) => return Ok(inconclusive(&reason)),
                    Some(_) => return Ok(inconclusive("workload event")),
                    None => {}
                },
                Some(BenchEvent::Telemetry(snap)) => {
                    if started && load == StressLoad::Sustained {
                        samples.push(millivolt_shared::BenchTelemetrySample {
                            t_ms: self.env.sample_ms(&snap).saturating_sub(segment_start),
                            gpu_w: snap.gpu.power_w,
                            ..Default::default()
                        });
                        score.sensors(&snap.gpu);
                        segment.sensors(&snap.gpu);
                    }
                    let elapsed = self.env.sample_ms(&snap).saturating_sub(start);
                    if minutes > 1 && elapsed / 60_000 > u64::from(minute_no) && minute_no < minutes
                    {
                        minute_no += 1;
                        minute.log_minute(minute_no);
                        minute = Sustained::default();
                    }
                    if started {
                        minute
                            .coverage
                            .push(millivolt_shared::BenchTelemetrySample {
                                t_ms: elapsed,
                                phase: Some(load.phase()),
                                gpu_clock_mhz: snap.gpu.clock_mhz,
                                ..Default::default()
                            });
                        minute.power(snap.gpu.power_w);
                        minute.sensors(&snap.gpu);
                    }
                    self.progress.step = BenchStep::Stressing {
                        elapsed_s: (self.env.now_ms().saturating_sub(start) / 1000) as u32,
                        total_s: (duration_ms + extra) / 1000,
                        load,
                        checks_passed: checks,
                    };
                    self.publish();
                }
                Some(BenchEvent::WorkloadExited) | None => break,
                _ => {}
            }
        }
        Ok(inconclusive(&format!(
            "workload exited or timed out after {} ms during {load:?}, {checks} checks",
            self.env.now_ms().saturating_sub(start)
        )))
    }
}

/// How a trial is stressed: `cycles` repetitions of `cycle`, optionally ending early once the
/// readings settle, with the bandwidth load afterwards.
#[derive(Clone, Copy)]
struct Screen {
    cycles: u32,
    cycle: StressCycle,
    settle_early: bool,
    bandwidth: bool,
}

/// The last two repetitions' sustained parts read the same peak temperature (within 1 °C) and
/// median clock (within one 15 MHz step).
fn readings_settled(readings: &[(Option<f32>, Option<u32>)]) -> bool {
    let [.., (Some(t1), Some(c1)), (Some(t2), Some(c2))] = readings else {
        return false;
    };
    (t2 - t1).abs() <= 1.0 && c1.abs_diff(*c2) <= 15
}

#[derive(Default)]
struct Sustained {
    frame_ms: Vec<f32>,
    coverage: Vec<millivolt_shared::BenchTelemetrySample>,
    count: u64,
    ms: f64,
    watts: f64,
    readings: u32,
    clocks: Vec<u32>,
    temp_c: Option<f32>,
}

impl Sustained {
    fn frames(&mut self, samples: &[FrameSample]) {
        self.count += samples.len() as u64;
        for frame in samples {
            if frame.frametime_ms <= 0.0 {
                self.ms = f64::NAN;
            }
            self.frame_ms.push(frame.frametime_ms);
            self.ms += f64::from(frame.frametime_ms);
        }
    }

    fn power(&mut self, watts: Option<f32>) {
        if let Some(w) = watts.filter(|w| w.is_finite() && *w > 0.0) {
            self.watts += f64::from(w);
            self.readings += 1;
        }
    }

    fn sensors(&mut self, gpu: &millivolt_shared::GpuStats) {
        // Bounded: one reading per telemetry tick, at most an hour of them.
        if let Some(mhz) = gpu.clock_mhz.filter(|c| *c > 0)
            && self.clocks.len() < 3_600
        {
            self.clocks.push(mhz);
        }
        if let Some(t) = gpu.temp_c.filter(|t| t.is_finite()) {
            self.temp_c = Some(self.temp_c.map_or(t, |m| m.max(t)));
        }
    }

    fn median_clock(&self) -> Option<u32> {
        let mut clocks = self.clocks.clone();
        clocks.sort_unstable();
        clocks.get(clocks.len() / 2).copied()
    }

    fn log_minute(&self, minute: u32) {
        info!(
            minute,
            coverage=?millivolt_shared::ClockCoverage::measure(&self.coverage),
            temp_c = ?self.temp_c,
            clock_mhz = ?self.median_clock(),
            watts = self.watts / f64::from(self.readings.max(1)),
            "auto-tune verification minute"
        );
    }

    /// `segments` sustained parts of `sustained_ms` each. `clock` overrides the median of the
    /// sensor readings (the benchmark measures its own).
    fn evidence(&self, segments: u32, sustained_ms: u32, clock: Option<u32>) -> Evidence {
        let expected_ms = segments * sustained_ms;
        // Allow phase transitions and batching, but reject sparse telemetry
        // or a truncated stream even if the child reported Finished.
        if self.readings == 0
            || self.readings != segments
            || !(0.9..=1.1).contains(&(self.ms / f64::from(expected_ms)))
        {
            return inconclusive(&format!(
                "sustained coverage: {} of {segments} segments, {:.0} of {expected_ms} ms of frames",
                self.readings, self.ms
            ));
        }
        Evidence::Passed(Score {
            one_pct_low_fps: (self.frame_ms.len() >= crate::metrics::MIN_FRAMES_FOR_ONE_PCT_LOW)
                .then(|| {
                    let mut times = self.frame_ms.clone();
                    let index = (times.len() * 99).div_ceil(100) - 1;
                    1000.0 / f64::from(*times.select_nth_unstable_by(index, f32::total_cmp).1)
                }),
            clock_mhz: clock.or_else(|| self.median_clock()),
            temp_c: self.temp_c,
            ..Score::new(
                self.count as f64 * 1000.0 / self.ms,
                self.watts / f64::from(self.readings),
            )
        })
    }
}

/// The pause message for a trial without a complete measurement.
fn incomplete_reason(reason: Option<&str>, measured_again: bool) -> String {
    let reason = reason.unwrap_or("Cold Current did not return a complete measurement.");
    if measured_again {
        format!("{reason} It happened again when Auto-tune measured a second time.")
    } else {
        reason.to_owned()
    }
}

/// Every trial that ends without evidence says why in the log: the search only records that
/// it was inconclusive. A driver reset during the trial still makes it a failure (`finish`).
fn inconclusive(reason: &str) -> Evidence {
    warn!(reason, "auto-tune trial measurement incomplete");
    Evidence::Inconclusive
}

#[cfg(test)]
mod settle_tests {
    use super::readings_settled;

    #[test]
    fn verification_settles_only_on_two_matching_minutes() {
        assert!(!readings_settled(&[]));
        assert!(!readings_settled(&[(Some(66.), Some(2797))]));
        assert!(readings_settled(&[
            (Some(70.), Some(2812)),
            (Some(66.), Some(2797)),
            (Some(67.), Some(2790)),
        ]));
        // Still warming up, or the clock still moving by more than one step.
        assert!(!readings_settled(&[
            (Some(64.), Some(2797)),
            (Some(66.), Some(2797))
        ]));
        assert!(!readings_settled(&[
            (Some(66.), Some(2820)),
            (Some(66.), Some(2797))
        ]));
        // A missing reading never counts as settled.
        assert!(!readings_settled(&[
            (None, Some(2797)),
            (Some(66.), Some(2797))
        ]));
        assert!(!readings_settled(&[
            (Some(66.), Some(2797)),
            (Some(66.), None)
        ]));
    }
}

//! Stress test: one profile, applied as `Session`, under the
//! repeating one-minute load mix of `millivolt-bench.exe` for 10, 30 or 60 minutes.
//!
//! It fails on the first sign of instability: a lost device, a crashed or hung workload, a
//! display-driver reset, a calculation-check mismatch (read every few seconds) or a failed
//! read-back after the test. It shares the benchmark's job slot, restore-on-end and reset-to-stock
//! abort path; Daily safety counters never see it (the service only counts Daily runs).
//! On the reference RTX 5070 Ti every unstable profile tried failed with a driver reset within
//! seconds of heavy load; the other signals stay as safety nets for cards that fail differently.

use millivolt_shared::{
    STRESS_CYCLE, StressCycle, StressDefinition, StressFailure, StressLoad, StressMinute,
    StressRecord, StressStatus,
};

use super::*;

/// Extra time after the planned length before the workload counts as hung.
pub const STRESS_GRACE_MS: u64 = 30_000;
/// The record (elapsed time, minutes) is saved this often while the test runs.
const MINUTE_MS: u64 = 60_000;

/// How the load phase ended.
enum StressEnd {
    Passed,
    Failed(StressFailure, Option<String>),
}

/// One minute's data being collected.
#[derive(Default)]
struct MinuteAcc {
    telemetry: Vec<BenchTelemetrySample>,
    sustained_frames: u64,
    sustained_ms: f64,
}

impl BenchEngine {
    /// Runs a stress test of `def.profile`; `prior` is restored afterwards.
    pub fn start_stress(&mut self, def: StressDefinition, prior: PriorTuning) -> BenchOutcome {
        if let Err(e) = def.validate() {
            return self.refuse(e.to_string());
        }
        if self.store.stress_needing_recovery().is_some() {
            return self.refuse(
                "Millivolt is still closing an interrupted stress test. Try again in a moment."
                    .into(),
            );
        }
        let profile = def.profile.clone();
        self.progress = BenchProgress {
            kind: SessionKind::StressTest,
            mode: Some(BenchMode::Workload),
            step: BenchStep::Preparing,
            running: true,
            profile_name: Some(profile.name.clone()),
            profile_index: 1,
            profile_count: 1,
            run_number: 1,
            runs_per_profile: 1,
            ..Default::default()
        };
        self.publish();
        let pre = match self.preflight(BenchMode::Workload) {
            Ok(st) => st,
            Err(msg) => return self.refuse(msg),
        };

        let now_s = self.now_s();
        let mut record = StressRecord {
            context: Some(millivolt_shared::MeasurementContext {
                workload_revision: def.scene.revision(),
                ..self.env.measurement_context()
            }),
            app_version: Some(millivolt_shared::APP_VERSION.into()),
            workload_revision: Some(def.scene.revision()),
            scene: def.scene,
            schema_version: BENCH_SCHEMA_VERSION,
            id: self.new_stress_id(now_s),
            created_unix_s: now_s,
            finished_unix_s: None,
            profile: profile.clone(),
            minutes: def.minutes,
            status: StressStatus::Running,
            elapsed_s: 0,
            checks_passed: 0,
            gpu_name: self.last.as_ref().map(|s| s.gpu.name.clone()),
            workload_adapter: None,
            minutes_log: Vec::new(),
            prior,
            boot_time_unix_s: self.env.boot_time_unix_s(),
            started_unix_s: now_s,
            prior_revision: Some(pre.tuning_revision),
            last_owned_revision: None,
            ownership_lost: false,
            restore_status: RestoreStatus::None,
            baseline_driver_reset_unix_s: pre.last_driver_reset_unix_s,
        };
        self.progress.session_id = Some(record.id.clone());
        if let Err(e) = self.store.save_stress(&record) {
            return self.refuse(format!("Couldn't save the stress test: {e}"));
        }
        info!(id = %record.id, profile = %profile.id, minutes = def.minutes, "stress test started");

        self.progress.step = BenchStep::Applying;
        self.publish();
        let applied = match self.service.apply(&profile, ApplyMode::Session) {
            Ok(rev) => {
                record.last_owned_revision = Some(rev);
                record.ownership_lost = false;
                Ok(())
            }
            Err(ServiceError::ApplyMismatch { .. }) => {
                if self
                    .driver_reset_since(record.started_unix_s, record.baseline_driver_reset_unix_s)
                    .unwrap_or(false)
                {
                    Err(Some("__driver_reset__".to_string()))
                } else {
                    Err(None)
                }
            }
            Err(ServiceError::SafeModeActive) => Err(Some(
                "Safe mode was turned on. Leave safe mode, then start again.".to_string(),
            )),
            Err(e) => {
                if self
                    .driver_reset_since(record.started_unix_s, record.baseline_driver_reset_unix_s)
                    .unwrap_or(false)
                {
                    Err(Some("__driver_reset__".to_string()))
                } else {
                    Err(Some(format!("Couldn't apply {}: {e}", profile.name)))
                }
            }
        };
        let result = match applied {
            Ok(()) => {
                record.started_unix_s = self.now_s();
                let _ = self.store.save_stress(&record);
                let r = self.run_stress(&mut record, &def);
                self.workload.kill();
                r
            }
            Err(Some(msg)) if msg == "__driver_reset__" => {
                Ok(StressEnd::Failed(StressFailure::DriverReset, None))
            }
            // The card didn't take the settings at all.
            Err(None) => Ok(StressEnd::Failed(StressFailure::SettingsReverted, None)),
            Err(Some(msg)) => Err(Stop::Pause(msg)),
        };

        // A change made from outside the test wins: nothing is restored over it.
        let changed_elsewhere = matches!(result, Err(Stop::Changed));
        let (status, aborted, problem) = match result {
            Ok(StressEnd::Passed) => (StressStatus::Passed, false, None),
            Ok(StressEnd::Failed(reason, detail)) => {
                (StressStatus::Failed { reason, detail }, false, None)
            }
            Err(Stop::Abort) => (StressStatus::Stopped, true, None),
            Err(Stop::Changed) => (
                StressStatus::Interrupted {
                    detail: Some(CHANGED_ELSEWHERE.to_string()),
                },
                false,
                Some(CHANGED_ELSEWHERE.to_string()),
            ),
            Err(Stop::Pause(msg)) => (
                StressStatus::Interrupted {
                    detail: Some(msg.clone()),
                },
                false,
                Some(msg),
            ),
        };
        record.status = status.clone();
        let (restore_notice, kept_stock) = if changed_elsewhere {
            record.ownership_lost = true;
            record.restore_status = RestoreStatus::Superseded;
            (None, false)
        } else {
            record.restore_status = RestoreStatus::Pending;
            let _ = self.store.save_stress(&record);
            self.restore_after_stress(&mut record)
        };
        record.finished_unix_s = Some(self.now_s());
        if problem.is_some()
            && record.elapsed_s == 0
            && record.restore_status != RestoreStatus::Pending
        {
            // Nothing ran (the workload couldn't start, the service went away): no result.
            let _ = self.store.delete_stress(&record.id);
        } else if let Err(e) = self.store.save_stress(&record) {
            warn!(error = %e, "couldn't save the stress test result");
        }
        info!(id = %record.id, ?status, "stress test ended");

        let name = &profile.name;
        let length = clock_text(record.elapsed_s);
        let (notice, warning) = match (&status, restore_notice, problem) {
            (_, Some(n), _) => (n, true),
            (_, None, Some(msg)) => (msg, true),
            (StressStatus::Passed, None, None) => (
                format!(
                    "{name} passed a {}-minute stress test with no crashes or errors.",
                    def.minutes
                ),
                false,
            ),
            (StressStatus::Failed { reason, .. }, None, None) => (
                format!(
                    "{name} failed the stress test after {length}: {}.{}",
                    reason.describe(),
                    kept_stock_text(&record.prior, kept_stock)
                ),
                true,
            ),
            (StressStatus::Stopped, None, None) => {
                (format!("Stress test stopped after {length}."), false)
            }
            (_, None, None) => ("Stress test ended.".into(), false),
        };
        self.finish_with(Some(notice), warning);
        if aborted {
            BenchOutcome::Aborted {
                session_id: record.id,
            }
        } else {
            BenchOutcome::Completed {
                session_id: record.id,
            }
        }
    }

    /// Closes a stress test that was still running when Millivolt closed or Windows restarted,
    /// or retries a pending restore, and restores the tuning from before it.
    pub fn recover_stress(&mut self) -> BenchOutcome {
        let Some(mut record) = self.store.stress_needing_recovery() else {
            return BenchOutcome::Refused("There is no interrupted stress test.".into());
        };
        self.progress = BenchProgress {
            session_id: Some(record.id.clone()),
            kind: SessionKind::StressTest,
            mode: Some(BenchMode::Workload),
            step: BenchStep::Restoring,
            running: true,
            profile_name: Some(record.profile.name.clone()),
            ..Default::default()
        };
        self.publish();
        let state = match self.service.state() {
            Ok(s) => s,
            // Try again next time; the record stays `Running` or `Pending`.
            Err(e) => {
                return self.refuse(format!(
                    "Couldn't close the interrupted stress test: the service isn't reachable ({e})."
                ));
            }
        };
        let was_running = record.status == StressStatus::Running;
        if was_running {
            record.status = if same_boot(self.env.boot_time_unix_s(), record.boot_time_unix_s) {
                let reset = driver_reset_occurred(
                    state.last_driver_reset_unix_s,
                    record.started_unix_s,
                    record.baseline_driver_reset_unix_s,
                );
                if reset {
                    StressStatus::Failed {
                        reason: StressFailure::DriverReset,
                        detail: Some("Millivolt closed during the test.".into()),
                    }
                } else {
                    StressStatus::Interrupted {
                        detail: Some("Millivolt closed during the test.".into()),
                    }
                }
            } else if state.previous_boot_clean == Some(true) {
                StressStatus::Interrupted {
                    detail: Some("Windows restarted during the test.".into()),
                }
            } else {
                StressStatus::Failed {
                    reason: StressFailure::UnexpectedRestart,
                    detail: None,
                }
            };
            record.restore_status = RestoreStatus::Pending;
            let _ = self.store.save_stress(&record);
        }
        let (restore_notice, kept_stock) = self.restore_after_stress(&mut record);
        if record.finished_unix_s.is_none() {
            record.finished_unix_s = Some(self.now_s());
        }
        if let Err(e) = self.store.save_stress(&record) {
            warn!(error = %e, "couldn't save the interrupted stress test");
        }
        info!(id = %record.id, status = ?record.status, restore = ?record.restore_status, "interrupted stress test closed");
        let name = record.profile.name.clone();
        let notice = restore_notice.unwrap_or_else(|| match &record.status {
            StressStatus::Failed { reason, .. } => format!(
                "The stress test of {name} was interrupted and counts as failed: {}.{}",
                reason.describe(),
                kept_stock_text(&record.prior, kept_stock)
            ),
            _ if !was_running => "Previous GPU settings restored after stress test.".into(),
            _ => format!("The stress test of {name} was interrupted, so it has no result."),
        });
        self.finish_with(
            Some(notice),
            was_running || record.restore_status == RestoreStatus::Pending,
        );
        BenchOutcome::Completed {
            session_id: record.id,
        }
    }

    /// Puts back the tuning from before the test, except settings that just failed it (the
    /// card stays at stock then). Returns the restore notice and whether the card was kept at
    /// stock for that reason.
    fn restore_after_stress(&mut self, record: &mut StressRecord) -> (Option<String>, bool) {
        let failed: Vec<&TuningProfile> = if matches!(record.status, StressStatus::Failed { .. }) {
            vec![&record.profile]
        } else {
            Vec::new()
        };
        let (notice, kept_stock, status, ownership_lost) = self.restore_owned(
            &record.prior,
            record.boot_time_unix_s,
            record.last_owned_revision,
            record.ownership_lost,
            &failed,
            &format!("{} failed the stress test", record.profile.name),
        );
        record.restore_status = status;
        record.ownership_lost = ownership_lost;
        (notice, kept_stock)
    }

    fn new_stress_id(&self, now_s: u64) -> String {
        let base = format!("stress-{}", compact_unix_utc(now_s));
        if self.store.load_stress(&base).is_err() {
            return base;
        }
        (2..100)
            .map(|n| format!("{base}-{n}"))
            .find(|id| self.store.load_stress(id).is_err())
            .unwrap_or_else(|| format!("{base}-x"))
    }

    /// The load phase and the post-test checks.
    fn run_stress(
        &mut self,
        record: &mut StressRecord,
        def: &StressDefinition,
    ) -> Result<StressEnd, Stop> {
        let total_ms = u64::from(def.duration_ms());
        let total_s = (total_ms / 1_000) as u32;
        self.set_stress_step(0, total_s, StressLoad::default(), 0);
        let gpu = self.expected_adapter()?;
        record.gpu_name = Some(gpu.clone());
        match self.launch_workload(def.scene, Some(&gpu))? {
            Ok(adapter) => record.workload_adapter = Some(adapter),
            Err(UnstableReason::DeviceLost) => {
                return Ok(StressEnd::Failed(StressFailure::DeviceLost, None));
            }
            Err(_) => {
                return self.stress_crash(
                    record,
                    "The graphics card stopped responding during startup.".into(),
                );
            }
        }
        if let Err(e) = self.workload.send(&WorkloadCommand::Stress {
            duration_ms: def.duration_ms(),
            bandwidth_ms: 0,
            cycle: StressCycle::Full,
        }) {
            return self.stress_crash(record, format!("It stopped responding ({e})."));
        }

        let t0 = self.env.now_ms();
        let deadline = t0 + total_ms + STRESS_GRACE_MS;
        let mut load = STRESS_CYCLE[0].0;
        let mut acc = MinuteAcc::default();
        let mut phases = STRESS_CYCLE
            .iter()
            .cycle()
            .take(def.minutes as usize * STRESS_CYCLE.len());
        let mut frames_seen = None;
        let mut complete = true;
        loop {
            let now = self.env.now_ms();
            if now >= deadline {
                return self.stress_crash(record, "It stopped responding.".into());
            }
            let previous_s = record.elapsed_s;
            let event = self.next((now + 1_000).min(deadline))?;
            let elapsed = self.env.now_ms().saturating_sub(t0).min(total_ms);
            record.elapsed_s = (elapsed / 1_000) as u32;
            match event {
                Some(BenchEvent::Workload(WorkloadEvent::Phase { phase })) => {
                    complete &= frames_seen != Some(false)
                        && phases.next().is_some_and(|(l, _)| l.phase() == phase);
                    frames_seen = Some(false);
                    if let Some(l) = StressLoad::from_phase(phase) {
                        load = l;
                        self.set_stress_step(record.elapsed_s, total_s, load, record.checks_passed);
                    }
                }
                Some(BenchEvent::Workload(WorkloadEvent::Frames { phase, samples })) => {
                    if !samples.is_empty() {
                        complete &= frames_seen.is_some()
                            && phase == load.phase()
                            && samples
                                .iter()
                                .all(|f| f.frametime_ms.is_finite() && f.frametime_ms > 0.0);
                        frames_seen = Some(true);
                        let ms: f32 = samples.iter().map(|s| s.frametime_ms).sum();
                        if ms > 0.0 {
                            self.progress.fps = Some(samples.len() as f32 * 1_000.0 / ms);
                        }
                        if StressLoad::from_phase(phase) == Some(StressLoad::Sustained) {
                            acc.sustained_frames += samples.len() as u64;
                            acc.sustained_ms += f64::from(ms);
                        }
                    }
                }
                Some(BenchEvent::Workload(WorkloadEvent::Checksum { ok: true, .. })) => {
                    record.checks_passed += 1;
                }
                Some(BenchEvent::Workload(WorkloadEvent::Checksum { ok: false, .. })) => {
                    return Ok(StressEnd::Failed(StressFailure::CalculationErrors, None));
                }
                Some(BenchEvent::Workload(WorkloadEvent::DeviceLost { .. })) => {
                    return Ok(StressEnd::Failed(StressFailure::DeviceLost, None));
                }
                Some(BenchEvent::Workload(
                    WorkloadEvent::Error { message } | WorkloadEvent::Stalled { reason: message },
                )) => {
                    return self.stress_crash(record, message);
                }
                Some(BenchEvent::Workload(WorkloadEvent::Finished)) => break,
                Some(BenchEvent::WorkloadExited) => {
                    return self.stress_crash(record, "It closed unexpectedly.".into());
                }
                Some(BenchEvent::Telemetry(snap)) => {
                    acc.telemetry
                        .push(sample_from(&snap, elapsed, Some(load.phase())));
                }
                _ => {}
            }
            while elapsed >= (record.minutes_log.len() as u64 + 1) * MINUTE_MS {
                close_minute(record, &mut acc);
                self.store
                    .save_stress(record)
                    .map_err(|e| Stop::Pause(format!("Could not save stress progress. {e}")))?;
                if self.driver_reset_since(
                    record.started_unix_s,
                    record.baseline_driver_reset_unix_s,
                )? {
                    return Ok(StressEnd::Failed(StressFailure::DriverReset, None));
                }
            }
            if previous_s != record.elapsed_s {
                self.set_stress_step(record.elapsed_s, total_s, load, record.checks_passed);
            }
        }
        if record.minutes_log.len() < def.minutes as usize && !acc.telemetry.is_empty() {
            close_minute(record, &mut acc);
        }
        let _ = self.store.save_stress(record);

        // Post-test checks: a driver reset, then the read-back (same order as a benchmark run).
        self.progress.step = BenchStep::Checking;
        self.publish();
        self.wait_quietly(POST_RUN_SETTLE_MS)?;
        if self.driver_reset_since(record.started_unix_s, record.baseline_driver_reset_unix_s)? {
            return Ok(StressEnd::Failed(StressFailure::DriverReset, None));
        }
        match self.check_tuning(&record.profile, record.last_owned_revision) {
            Ok(Readback::Same)
                if !complete
                    || frames_seen != Some(true)
                    || phases.next().is_some()
                    || record.elapsed_s < total_s
                    || record.checks_passed
                        < millivolt_shared::minimum_stress_checks(
                            def.duration_ms(),
                            def.minutes,
                        ) =>
            {
                Err(Stop::Pause(format!(
                    "The stress test ended with incomplete data ({} of {total_s} seconds, {} checks). Run the test again.",
                    record.elapsed_s, record.checks_passed
                )))
            }
            Ok(Readback::Same) => Ok(StressEnd::Passed),
            Ok(Readback::Reverted(detail)) => {
                warn!(?detail, "read-back mismatch after the stress test");
                Ok(StressEnd::Failed(StressFailure::SettingsReverted, detail))
            }
            Ok(Readback::ChangedElsewhere) => Err(Stop::Changed),
            Err(e) => Err(Stop::Pause(format!(
                "Couldn't read the card's settings back after the test: {e}"
            ))),
        }
    }

    /// The workload died or hung: a driver reset explains it; otherwise it is a crash.
    fn stress_crash(&mut self, record: &StressRecord, detail: String) -> Result<StressEnd, Stop> {
        self.workload.kill();
        // Give a driver-reset event time to reach the service.
        self.wait_quietly(POST_RUN_SETTLE_MS)?;
        if self.driver_reset_since(record.started_unix_s, record.baseline_driver_reset_unix_s)? {
            return Ok(StressEnd::Failed(StressFailure::DriverReset, None));
        }
        Ok(StressEnd::Failed(
            StressFailure::WorkloadCrashed,
            Some(detail),
        ))
    }

    fn set_stress_step(&mut self, elapsed_s: u32, total_s: u32, load: StressLoad, checks: u32) {
        self.progress.step = BenchStep::Stressing {
            elapsed_s,
            total_s,
            load,
            checks_passed: checks,
        };
        self.publish();
    }
}

fn close_minute(record: &mut StressRecord, acc: &mut MinuteAcc) {
    let minute = record.minutes_log.len() as u32 + 1;
    let a = std::mem::take(acc);
    record.minutes_log.push(StressMinute::from_samples(
        minute,
        &a.telemetry,
        a.sustained_frames,
        a.sustained_ms,
    ));
}

fn clock_text(s: u32) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

/// The sentence added to a failure notice when the card was kept at stock instead of going back
/// to the failed settings.
fn kept_stock_text(prior: &PriorTuning, kept_stock: bool) -> &'static str {
    match (kept_stock, prior) {
        (false, _) => "",
        (true, PriorTuning::Daily { .. }) => {
            " It's your everyday profile, so the card was left at stock."
        }
        (true, _) => " The card was left at stock instead of going back to these settings.",
    }
}

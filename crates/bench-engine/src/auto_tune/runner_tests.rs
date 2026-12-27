use super::*;
use crate::auto_tune::Goal;
use crate::{TuneError, TuneRequest};

fn ready() -> (Harness, Device) {
    let (h, service, mut device, job) = fixture();
    // The workload mock sustains 2700 MHz. Put its Stock anchor at 1000 mV.
    for point in &mut device.reference.curve {
        point.mhz = 1700 + point.mv;
    }
    job.discard(&service).unwrap();
    h.w().power.insert("auto-tune".into(), 200.);
    h.w().fps.insert("auto-tune".into(), 110.);
    (h, device)
}

/// A search trial is running, not the Stock baseline.
fn trial(w: &World) -> bool {
    w.applied.id.as_str() == "auto-tune"
}

fn start(h: &Harness, device: &Device) -> Result<Decision, TuneError> {
    h.engine().auto_tune(
        device,
        TuneRequest::Start {
            adaptive: false,

            improve: None,
            goals: Goal::ALL.to_vec(),
        },
    )
}

#[test]
fn full_search_uses_sustained_scores_verification_and_two_comparisons() {
    let (h, device) = ready();
    let result = start(&h, &device).unwrap();
    let Decision::Recommend { stock, results } = &result else {
        panic!("{result:?}")
    };
    // Equal readings everywhere: the three goals share one verified profile.
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].goals, crate::auto_tune::Goal::ALL);
    let measured = results[0].measured;
    assert!((stock.fps - 100.).abs() < 0.01);
    assert_eq!(stock.watts, 250.);
    assert!((measured.fps - 110.).abs() < 0.01);
    assert_eq!(measured.watts, 200.);
    let w = h.w();
    assert!(
        w.published
            .iter()
            .any(|p| matches!(p.step, BenchStep::Stressing { total_s: 300, .. }))
    );
    // A Stock benchmark and a Stock screening, measured like the trials.
    assert_eq!(w.workload_measures["stock"], 2);
    // 110 FPS / 200 W vs 100 / 250 clears Stock with headroom: 1 Stock bench + 1 Compare.
    let mut measuring = false;
    let mut starts = 0;
    for p in &w.published {
        let next = matches!(p.step, BenchStep::Measuring { .. });
        starts += usize::from(next && !measuring);
        measuring = next;
    }
    assert_eq!(starts, 2);
    assert!(w.applied.is_stock() && !w.workload_running);
    assert!(session_applies_only(&w.calls));
    drop(w);
    assert!(h.store.list_sessions().is_empty() && h.store.list_stress().is_empty());
    assert_eq!(
        h.engine().auto_tune(&device, TuneRequest::Resume).unwrap(),
        result
    );
}

#[test]
fn bad_stock_stops_before_any_trial() {
    for fault in [
        WorkloadFault::BadChecksum,
        WorkloadFault::DeviceLost,
        WorkloadFault::Exit,
    ] {
        let (h, device) = ready();
        // An exit is incomplete, not unstable: Stock is measured again once.
        for n in [1, 2] {
            h.w().workload_script.insert(("stock".into(), n), fault);
        }
        assert!(start(&h, &device).is_err());
        assert!(!h.dir.join("auto-tune.json").exists());
        assert!(!h.w().workload_running);
        assert!(!h.w().workload_measures.contains_key("auto-tune"));
    }
}

#[test]
fn mismatch_or_missing_stock_power_never_starts_search() {
    for wrong_gpu in [false, true] {
        let (h, mut device) = ready();
        if wrong_gpu {
            device.reference.gpu_name = Some("Other GPU".into());
        } else {
            h.w().power.insert("stock".into(), f32::NAN);
        }
        assert!(start(&h, &device).is_err());
        assert!(h.w().applied.is_stock());
        assert!(!h.w().workload_running);
        assert!(!h.dir.join("auto-tune.json").exists());
    }
}

/// The workload exits during the second trial and again when it is measured a second time.
fn exit_twice(h: &Harness) {
    for n in [2, 3] {
        h.w()
            .workload_script
            .insert(("auto-tune".into(), n), WorkloadFault::Exit);
    }
}

#[test]
fn one_child_exit_is_measured_again_without_pausing() {
    let (h, device) = ready();
    h.w()
        .workload_script
        .insert(("auto-tune".into(), 2), WorkloadFault::Exit);
    assert!(matches!(start(&h, &device), Ok(Decision::Recommend { .. })));
    assert!(h.w().applied.is_stock());
    assert!(session_applies_only(&h.w().calls));
}

#[test]
fn one_incomplete_stock_benchmark_is_measured_again() {
    let (h, device) = ready();
    h.w()
        .workload_script
        .insert(("stock".into(), 1), WorkloadFault::Exit);
    assert!(matches!(start(&h, &device), Ok(Decision::Recommend { .. })));
    // Two Stock benchmarks and one Stock screening.
    assert_eq!(h.w().workload_measures["stock"], 3);
}

#[test]
fn a_comparison_after_a_cooler_verification_waits_for_the_card_to_warm_up() {
    let (h, device) = ready();
    // Each workload start finds the card 8 °C cooler, and it warms 0.1 °C a second: the
    // temperature settles about 90 s in, past the old 60 s limit for comparisons.
    h.w().warm_up_ms = Some(80_000);
    let result = start(&h, &device);
    assert!(
        matches!(result, Ok(Decision::Recommend { .. })),
        "{result:?}"
    );
    // Every trial, comparisons included, was measured once.
    let w = h.w();
    let trials = w
        .calls
        .iter()
        .filter(|c| c.starts_with("apply:auto-tune:"))
        .count();
    assert_eq!(w.workload_measures["auto-tune"] as usize, trials);
}

#[test]
fn child_exit_twice_pauses_and_explicit_resume_does_not_repeat_stock() {
    let (h, device) = ready();
    exit_twice(&h);
    assert!(matches!(start(&h, &device), Err(TuneError::Paused(_))));
    assert!(h.w().applied.is_stock());
    assert!(!h.w().workload_running);
    assert_eq!(h.w().workload_measures["auto-tune"], 3);
    assert!(matches!(
        h.engine().auto_tune(&device, TuneRequest::Resume),
        Ok(Decision::Recommend { .. })
    ));
    assert_eq!(h.w().workload_measures["stock"], 2);
}

#[test]
fn resume_sets_the_everyday_profile_aside_and_puts_it_back() {
    let (h, device) = ready();
    exit_twice(&h);
    assert!(matches!(start(&h, &device), Err(TuneError::Paused(_))));
    // After a restart the service applies the everyday profile again at sign-in.
    daily_prior(&h);
    let everyday = h.w().applied.clone();
    assert!(matches!(
        h.engine().auto_tune(&device, TuneRequest::Resume),
        Ok(Decision::Recommend { .. })
    ));
    assert_eq!(h.w().applied, everyday);
    assert!(matches!(
        h.w().state.active_tuning,
        ActiveTuningState::DailyActive { .. }
    ));
}

#[test]
fn improve_stability_for_another_profile_restores_the_everyday_one() {
    let (h, device) = ready();
    daily_prior(&h);
    let everyday = h.w().applied.clone();
    let other = custom("other-950", 950, 0);
    let review = crate::auto_tune::stability::Review::new(
        &device,
        &other,
        crate::auto_tune::stability::Symptom::Mixed,
    )
    .unwrap();
    let result = h.engine().auto_tune(
        &device,
        TuneRequest::Start {
            adaptive: false,
            improve: Some(Box::new((other, review))),
            goals: Vec::new(),
        },
    );
    assert!(
        matches!(result, Ok(Decision::Recommend { .. })),
        "{result:?}"
    );
    assert_eq!(h.w().applied, everyday);
}

#[test]
fn driver_reset_during_trial_rejects_that_point_and_continues() {
    let (h, device) = ready();
    h.w().driver_reset_on = Some(("auto-tune".into(), 2));
    assert!(matches!(start(&h, &device), Ok(Decision::Recommend { .. })));
    assert!(h.w().applied.is_stock());
    assert!(session_applies_only(&h.w().calls));
}

#[test]
fn a_stalled_frame_without_a_driver_reset_rejects_that_point_and_continues() {
    let (h, device) = ready();
    h.w()
        .workload_script
        .insert(("auto-tune".into(), 2), WorkloadFault::Stalled);
    assert!(matches!(start(&h, &device), Ok(Decision::Recommend { .. })));
    assert!(h.w().applied.is_stock());
    assert!(session_applies_only(&h.w().calls));
}

#[test]
fn after_a_driver_reset_the_next_trial_waits_for_an_idle_card() {
    let (h, device) = ready();
    h.w().driver_reset_on = Some(("auto-tune".into(), 2));
    // The driver is still recovering: the card reads busy after the failed trial.
    h.w().hooks.push(Box::new(|_, w| {
        if trial(w) && w.workload_measures.get("auto-tune") == Some(&2) {
            w.gpu_usage_idle = 97.0;
        }
    }));
    let Err(TuneError::Paused(reason)) = start(&h, &device) else {
        panic!("a card that stays busy pauses the search");
    };
    assert!(reason.contains("restart Windows"), "{reason}");
    assert_eq!(
        h.w().workload_measures["auto-tune"],
        2,
        "no launch while busy"
    );
    assert!(h.w().applied.is_stock());
    // Once it reads idle, Resume carries on from the next trial.
    h.w().hooks.clear();
    h.w().gpu_usage_idle = 3.0;
    assert!(matches!(
        h.engine().auto_tune(&device, TuneRequest::Resume),
        Ok(Decision::Recommend { .. })
    ));
}

#[test]
fn stop_mid_screen_kills_child_and_restores_daily() {
    let (h, device) = ready();
    daily_prior(&h);
    let prior = h.w().applied.clone();
    h.w().hooks.push(Box::new(|p, w| {
        if trial(w) && matches!(p.step, BenchStep::Stressing { elapsed_s: 2, .. }) {
            w.schedule(w.now_ms, Src::External, BenchEvent::Abort);
        }
    }));
    assert!(matches!(start(&h, &device), Err(TuneError::Stopped)));
    assert!(!h.w().workload_running);
    assert_eq!(h.w().applied, prior);
    assert!(matches!(
        h.w().state.active_tuning,
        ActiveTuningState::DailyActive { .. }
    ));
    assert!(h.dir.join("auto-tune.json").exists());
}

#[test]
fn a_failed_restore_after_stop_leaves_the_card_at_stock() {
    let (h, device) = ready();
    daily_prior(&h);
    h.w().hooks.push(Box::new(|p, w| {
        if trial(w) && matches!(p.step, BenchStep::Stressing { elapsed_s: 2, .. }) {
            w.schedule(w.now_ms, Src::External, BenchEvent::Abort);
        }
        if matches!(p.step, BenchStep::Restoring) {
            w.mismatch_next_apply = true;
        }
    }));
    assert!(start(&h, &device).is_err());
    assert!(h.w().applied.is_stock());
    assert_eq!(h.w().state.active_tuning, ActiveTuningState::Stock);
}

#[test]
fn stop_keeps_the_trial_queued_and_never_exhausts_the_budget() {
    let (h, device) = ready();
    let mut stops = 0;
    h.w().hooks.push(Box::new(move |p, w| {
        if stops < 4 && trial(w) && matches!(p.step, BenchStep::Stressing { elapsed_s: 2, .. }) {
            stops += 1;
            w.schedule(w.now_ms, Src::External, BenchEvent::Abort);
        }
    }));
    assert!(matches!(start(&h, &device), Err(TuneError::Stopped)));
    for _ in 0..3 {
        assert!(matches!(
            h.engine().auto_tune(&device, TuneRequest::Resume),
            Err(TuneError::Stopped)
        ));
        assert!(h.w().applied.is_stock());
    }
    // Four stops later the same search finishes, with the stopped setting still tested.
    let result = h.engine().auto_tune(&device, TuneRequest::Resume);
    assert!(
        matches!(result, Ok(Decision::Recommend { .. })),
        "{result:?}"
    );
}

#[test]
fn improve_stability_does_not_restore_the_reported_problem_profile() {
    let (h, device) = ready();
    daily_prior(&h);
    let old = h.w().applied.clone();
    let result = h
        .engine()
        .auto_tune(
            &device,
            TuneRequest::Start {
                adaptive: false,

                improve: Some(Box::new((
                    old.clone(),
                    crate::auto_tune::stability::Review::new(
                        &device,
                        &old,
                        crate::auto_tune::stability::Symptom::Mixed,
                    )
                    .unwrap(),
                ))),
                goals: Vec::new(),
            },
        )
        .unwrap();
    let Decision::Recommend { results, .. } = result else {
        panic!("{result:?}")
    };
    assert!(results[0].goals.is_empty());
    assert!(matches!(
        results[0].profile.curve,
        CurveSpec::Custom { max_mv: 925, .. }
    ));
    assert!(h.w().applied.is_stock());
    assert_eq!(h.w().state.daily_profile, Some(old));
}

#[test]
fn interrupted_by_manual_change_stops_at_next_calculation_check() {
    let (h, device) = ready();
    h.w().hooks.push(Box::new(|p, w| {
        if trial(w) && matches!(p.step, BenchStep::Stressing { elapsed_s: 2, .. }) {
            let other = custom("manual", 900, 0);
            w.state.active_tuning = ActiveTuningState::SessionActive {
                profile_id: other.id.clone(),
            };
            w.state.session_profile = Some(other.clone());
            w.applied = other;
        }
        if w.applied.id.as_str() == "manual"
            && matches!(p.step, BenchStep::Stressing { elapsed_s: 6.., .. })
        {
            w.calls.push("late".into());
        }
    }));
    assert!(matches!(
        start(&h, &device),
        Err(TuneError::Recovery(Error::Changed))
    ));
    let w = h.w();
    assert_eq!(w.applied.id.as_str(), "manual");
    assert!(!w.workload_running);
    assert!(!w.calls.iter().any(|c| c == "late"));
}

#[test]
fn incomplete_load_cycle_cannot_advance_as_a_pass() {
    let (h, device) = ready();
    h.w().hooks.push(Box::new(|p, w| {
        if trial(w) && matches!(p.step, BenchStep::Stressing { elapsed_s: 1, .. }) {
            w.scheduled.retain(|(_, _, e)| {
                !matches!(e, BenchEvent::Workload(WorkloadEvent::Phase { phase: 4 }))
            });
        }
    }));
    let Err(TuneError::Paused(reason)) = start(&h, &device) else {
        panic!("a repeated incomplete cycle pauses the search");
    };
    assert!(reason.contains("second time"), "{reason}");
    // Measured again once before pausing.
    assert_eq!(h.w().workload_measures["auto-tune"], 2);
    assert!(h.w().applied.is_stock());
}

#[test]
fn same_boot_session_is_restored_after_a_successful_search() {
    let (h, device) = ready();
    let profile = custom("session", 925, 500);
    MockService(h.world.clone())
        .apply(&profile, ApplyMode::Session)
        .unwrap();
    assert!(matches!(start(&h, &device), Ok(Decision::Recommend { .. })));
    assert_eq!(h.w().applied, profile);
    assert!(session_applies_only(&h.w().calls));
}

#[test]
fn memory_trials_measure_bandwidth_and_efficiency_keeps_stock_memory() {
    let (h, mut device) = ready();
    device.memory_limit = Some(1000);
    h.w().bandwidth_per_mhz = 0.1;
    let result = start(&h, &device).unwrap();
    let Decision::Recommend { results, .. } = &result else {
        panic!("{result:?}")
    };
    use crate::auto_tune::Goal;
    let memory: Vec<_> = results
        .iter()
        .map(|r| (r.goals.clone(), r.profile.memory))
        .collect();
    assert_eq!(
        memory,
        [
            (
                vec![Goal::Balanced, Goal::Performance],
                MemorySpec::OffsetMhz(1000)
            ),
            (vec![Goal::Efficiency], MemorySpec::Stock),
        ]
    );
    assert!(h.w().applied.is_stock());
}

#[test]
fn a_memory_trial_without_a_bandwidth_reading_is_inconclusive() {
    let (h, mut device) = ready();
    device.memory_limit = Some(1000);
    h.w().hooks.push(Box::new(|_, w| {
        w.scheduled.retain(|(_, _, e)| {
            !matches!(e, BenchEvent::Workload(WorkloadEvent::Bandwidth { .. }))
        });
    }));
    assert!(matches!(start(&h, &device), Err(TuneError::Paused(_))));
    assert!(h.w().applied.is_stock());
}

#[test]
fn adaptive_runner_rechecks_bandwidth_and_replays_the_verified_combination() {
    let (h, mut device) = ready();
    device.reference.curve = (0..=100)
        .map(|i| millivolt_shared::StockCurvePoint {
            mv: 500 + i * 6,
            mhz: 180 + i * 30,
        })
        .collect();
    device.memory_limit = Some(1250);
    h.w().bandwidth_per_mhz = 0.1;
    let result = h
        .engine()
        .auto_tune(
            &device,
            TuneRequest::Start {
                adaptive: true,

                improve: None,
                goals: vec![Goal::Performance],
            },
        )
        .unwrap();
    let Decision::Recommend { results, .. } = &result else {
        panic!("{result:?}")
    };
    assert_eq!(results[0].profile.memory, MemorySpec::OffsetMhz(1000));
    assert_eq!(results[0].measured.stock_memory_gbs, Some(900.));
    assert_eq!(results[0].measured.bandwidth_gbs, Some(1000.));
    assert_eq!(
        h.engine().auto_tune(&device, TuneRequest::Resume).unwrap(),
        result
    );
    assert!(h.w().applied.is_stock());
}

#[test]
fn settled_verification_passes_after_three_minutes() {
    let (h, device) = ready();
    start(&h, &device).unwrap();
    let w = h.w();
    // The mock reads the same temperature and clock every minute, and the shared profile sits
    // away from every failure, so its verification ends after three of five minutes.
    let longest = w
        .published
        .iter()
        .filter_map(|p| match p.step {
            BenchStep::Stressing {
                elapsed_s,
                total_s: 300,
                ..
            } => Some(elapsed_s),
            _ => None,
        })
        .max()
        .unwrap();
    assert!((175..200).contains(&longest), "{longest}");
    // Screening trials run the 45-second mix.
    assert!(
        w.published
            .iter()
            .any(|p| matches!(p.step, BenchStep::Stressing { total_s: 45, .. }))
    );
    assert!(
        !w.published
            .iter()
            .any(|p| matches!(p.step, BenchStep::Stressing { total_s: 60, .. }))
    );
}

#[test]
fn auto_tune_pauses_before_trial_when_driver_recovery_protection_is_unavailable() {
    let (h, device) = ready();
    h.w().recovery_protection_error =
        Some("Driver-recovery protection is not running, so Auto-tune paused for safety.".into());
    let err = start(&h, &device).unwrap_err();
    assert!(
        matches!(err, TuneError::Paused(ref msg) if msg.contains("Driver-recovery protection")),
        "expected pause naming driver-recovery protection, got: {err:?}"
    );
    assert!(
        h.w().applied.is_stock(),
        "no trial profile should be applied when driver-recovery protection is unavailable"
    );
}

#[test]
fn startup_problem_keeps_trial_queued_without_counting_against_setting() {
    // TUNE-5: a workload startup failure (Stop::Pause) must not record Event::Skipped against
    // the trial; it retries once and then leaves the trial queued for Resume.
    let (h, device) = ready();
    let failed_once = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = Arc::clone(&failed_once);
    h.w().hooks.push(Box::new(move |p, w| {
        if matches!(p.step, BenchStep::Stressing { total_s: 45, .. })
            && p.profile_name.as_deref() != Some("Stock")
            && !flag.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            // Force launch_workload to return Stop::Pause by marking legacy_workload = true
            // for the first trial's workload starts.
            w.legacy_workload = true;
        }
    }));
    let err = start(&h, &device).unwrap_err();
    assert!(matches!(err, TuneError::Paused(_)), "{err:?}");
    let saved_json = std::fs::read_to_string(h.dir.join("auto-tune.json")).unwrap();
    assert!(
        !saved_json.contains("Skipped"),
        "workload startup error must not record Skipped against the setting: {saved_json}"
    );
    assert!(h.w().applied.is_stock());
}

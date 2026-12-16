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
        h.w().workload_script.insert(("stock".into(), 1), fault);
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

#[test]
fn child_exit_pauses_and_explicit_resume_does_not_repeat_stock() {
    let (h, device) = ready();
    h.w()
        .workload_script
        .insert(("auto-tune".into(), 2), WorkloadFault::Exit);
    assert!(matches!(start(&h, &device), Err(TuneError::Paused(_))));
    assert!(h.w().applied.is_stock());
    assert!(!h.w().workload_running);
    assert_eq!(h.w().workload_measures["auto-tune"], 2);
    assert!(matches!(
        h.engine().auto_tune(&device, TuneRequest::Resume),
        Ok(Decision::Recommend { .. })
    ));
    assert_eq!(h.w().workload_measures["stock"], 2);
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
fn improve_stability_does_not_restore_the_reported_problem_profile() {
    let (h, device) = ready();
    daily_prior(&h);
    let old = h.w().applied.clone();
    let result = h
        .engine()
        .auto_tune(
            &device,
            TuneRequest::Start {
                improve: Some(old.clone()),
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
    assert!(matches!(start(&h, &device), Err(TuneError::Paused(_))));
    assert_eq!(h.w().workload_measures["auto-tune"], 1);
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

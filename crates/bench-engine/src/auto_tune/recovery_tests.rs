use super::*;
use crate::auto_tune::{
    Decision, Evidence, Goal, Score, Stage,
    recovery::{Baseline, Device, Error, Job},
};
use millivolt_shared::StockCurvePoint;

const STOCK: Score = Score::new(120., 250.);
const PASS: Evidence = Evidence::Passed(Score::new(120., 200.));

fn fixture() -> (Harness, MockService, Device, Job) {
    let h = Harness::new("recover-tune");
    let service = MockService(h.world.clone());
    let mut reference: millivolt_shared::ReferenceCurveDocument =
        serde_json::from_str("{}").unwrap();
    reference.gpu_name = Some("Mock RTX".into());
    reference.gpu_pci_ids = Some("mock-id".into());
    reference.curve = (800..=1000)
        .step_by(25)
        .map(|mv| StockCurvePoint { mv, mhz: 1850 + mv })
        .collect();
    let device = Device {
        context: Some(millivolt_shared::MeasurementContext::current(None)),
        reference,
        memory_limit: None,
    };
    let job = Job::create(
        &h.store,
        device.clone(),
        Baseline {
            stock: STOCK,
            screen: STOCK,
            sustained_mhz: 2850,
            review: None,
            improve: None,
            goals: Goal::ALL.to_vec(),
        },
    )
    .unwrap();
    (h, service, device, job)
}

#[test]
fn a_component_list_check_never_pauses_a_trial() {
    use millivolt_shared::{ComponentActivity, ComponentOperation, InstallPhase};
    let activity = |operation| ComponentActivity {
        operation,
        component: None,
        phase: InstallPhase::FetchingManifest,
        bytes_done: 0,
        bytes_total: None,
        started_at_unix_s: 0,
    };
    let (h, service, _device, mut job) = fixture();
    let first = job.begin(&service, BOOT).unwrap();
    h.w().state.component_activity = Some(activity(ComponentOperation::RefreshManifest));
    job.finish(&service, &first, PASS).unwrap();
    assert!(!job.paused());
    // An install still pauses the search until Resume.
    let second = job.begin(&service, BOOT + 70).unwrap();
    h.w().state.component_activity = Some(activity(ComponentOperation::Install));
    assert!(matches!(
        job.finish(&service, &second, PASS),
        Err(Error::Changed)
    ));
    assert!(job.paused());
}

#[test]
fn crash_under_load_returns_to_stock_and_resume_skips_that_trial() {
    let (h, service, device, mut job) = fixture();
    let first = job.begin(&service, BOOT).unwrap();
    job.finish(&service, &first, PASS).unwrap();
    let risky = job.begin(&service, BOOT + 70).unwrap();
    drop(job);
    let mut recovered = Job::recover(&h.store, &device, &service).unwrap().unwrap();
    assert!(recovered.paused());
    assert!(h.w().applied.is_stock());
    assert!(matches!(
        recovered.begin(&service, BOOT + 80),
        Err(Error::NotReady)
    ));
    let Decision::Test(next) = recovered.decision() else {
        panic!()
    };
    // Coarse step from 950 -> 900 crashed: resume bisects to 925 rather than replaying 900.
    assert_eq!(next.stage, Stage::FindVoltage);
    assert_ne!(next.profile, risky.profile);
    assert_ne!(next.profile, first.profile);
    let expected = next.clone();
    drop(recovered);
    let mut recovered = Job::recover(&h.store, &device, &service).unwrap().unwrap();
    recovered.resume(&device, &service).unwrap();
    assert_eq!(recovered.begin(&service, BOOT + 90).unwrap(), expected);
    recovered.discard(&service).unwrap();
    assert!(h.w().applied.is_stock());
    assert!(Job::recover(&h.store, &device, &service).unwrap().is_none());
    assert!(session_applies_only(&h.w().calls));
}

#[test]
fn reboot_between_trials_waits_for_resume_and_preserves_next_step() {
    let (h, service, device, mut job) = fixture();
    let first = job.begin(&service, BOOT).unwrap();
    job.finish(&service, &first, PASS).unwrap();
    let before = job.decision().clone();
    drop(job);
    h.w().state.previous_boot_clean = Some(false);
    let calls = h.w().calls.len();
    let mut job = Job::recover(&h.store, &device, &service).unwrap().unwrap();
    assert_eq!(job.decision(), &before);
    assert!(job.paused());
    assert_eq!(calls, h.w().calls.len());
    job.resume(&device, &service).unwrap();
    assert!(!job.paused());
}

#[test]
fn activation_is_blocked_by_safe_mode_pending_apply_and_insecure_storage() {
    let (h, service, _, mut job) = fixture();
    for safety in [
        SafetyState::SafeMode {
            reason: SafeModeReason::Manual,
            profile: None,
        },
        SafetyState::AutoApplyPending { seconds_left: 10 },
    ] {
        h.w().state.safety = safety;
        assert!(matches!(job.begin(&service, BOOT), Err(Error::Blocked)));
    }
    h.w().state.safety = SafetyState::Normal;
    h.w().state.storage = StorageHealth::Insecure {
        reason: "mock".into(),
    };
    assert!(matches!(job.begin(&service, BOOT), Err(Error::Blocked)));
    assert!(h.w().calls.is_empty());
}

#[test]
fn a_new_reset_overrides_pass_but_a_late_old_event_does_not() {
    for (timestamp, expected_mv) in [(BOOT - 10, 850), (BOOT + 10, 925)] {
        let (h, service, _, mut job) = fixture();
        let first = job.begin(&service, BOOT).unwrap();
        job.finish(&service, &first, PASS).unwrap();
        let trial = job.begin(&service, BOOT + 5).unwrap();
        h.w().state.last_driver_reset_unix_s = Some(timestamp);
        job.finish(&service, &trial, PASS).unwrap();
        let Decision::Test(next) = job.decision() else {
            panic!()
        };
        assert_eq!(next.stage, Stage::FindVoltage);
        assert!(matches!(
            next.profile.curve,
            CurveSpec::Custom { max_mv, .. } if max_mv == expected_mv
        ));
        assert!(h.w().applied.is_stock());
    }
}

#[test]
fn a_confirmed_failure_survives_reload_to_stock() {
    let (h, service, _, mut job) = fixture();
    let trial = job.begin(&service, BOOT).unwrap();
    h.w().state.active_tuning = ActiveTuningState::Stock;
    job.finish(&service, &trial, Evidence::Unstable).unwrap();
    assert!(job.ruled_out(&trial.profile));
}

#[test]
fn manual_changes_win_including_same_id_with_different_settings() {
    let (h, service, device, mut job) = fixture();
    let trial = job.begin(&service, BOOT).unwrap();
    let manual = custom("auto-tune", 875, 0);
    service.apply(&manual, ApplyMode::Session).unwrap();
    assert!(matches!(
        job.finish(&service, &trial, PASS),
        Err(Error::Changed)
    ));
    assert!(job.paused());
    assert!(matches!(job.resume(&device, &service), Err(Error::Blocked)));
    job.discard(&service).unwrap();
    assert_eq!(h.w().applied, manual);
}

#[test]
fn changed_memory_limit_cleans_up_but_never_resumes_a_pending_trial() {
    let (h, service, mut device, mut job) = fixture();
    job.begin(&service, BOOT).unwrap();
    assert!(!h.w().applied.is_stock());
    drop(job);
    device.memory_limit = Some(1500);
    assert!(matches!(
        Job::recover(&h.store, &device, &service),
        Err(Error::Invalid)
    ));
    assert!(h.w().applied.is_stock());
    assert!(matches!(
        Job::recover(&h.store, &device, &service),
        Err(Error::Invalid)
    ));
    device.memory_limit = None;
    let recovered = Job::recover(&h.store, &device, &service).unwrap().unwrap();
    assert!(recovered.paused());
}

#[test]
fn an_unreadable_gpu_identity_asks_for_a_retry_and_keeps_the_search() {
    let (h, service, mut device, job) = fixture();
    job.discard(&service).unwrap();
    let known = Some(("gpu-hash".to_string(), "621.47".to_string()));
    device.context = Some(millivolt_shared::MeasurementContext::current(known));
    let job = Job::create(
        &h.store,
        device.clone(),
        Baseline {
            stock: STOCK,
            screen: STOCK,
            sustained_mhz: 2850,
            review: None,
            improve: None,
            goals: Goal::ALL.to_vec(),
        },
    )
    .unwrap();
    drop(job);
    let mut unread = device.clone();
    unread.context = Some(millivolt_shared::MeasurementContext::current(None));
    assert!(matches!(
        Job::recover(&h.store, &unread, &service),
        Err(Error::Unread)
    ));
    // Once NVML answers again the same search carries on.
    assert!(Job::recover(&h.store, &device, &service).unwrap().is_some());
}

#[test]
fn corrupt_or_foreign_checkpoints_never_apply_anything() {
    let (h, service, mut device, job) = fixture();
    drop(job);
    device.memory_limit = Some(500);
    assert!(matches!(
        Job::recover(&h.store, &device, &service),
        Err(Error::Invalid)
    ));
    device.memory_limit = None;
    let path = h.dir.join("auto-tune.json");
    std::fs::write(&path, b"{").unwrap();
    assert!(matches!(
        Job::recover(&h.store, &device, &service),
        Err(Error::Storage(_))
    ));
    assert!(h.w().calls.is_empty());
}

/// Keeps `path` from being replaced until the returned handle is dropped.
fn block_writes(path: &std::path::Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .unwrap()
}

#[test]
fn no_trial_if_the_write_ahead_record_cannot_be_saved() {
    let (h, service, _, mut job) = fixture();
    let _blocked = block_writes(&h.dir.join("auto-tune.json"));
    assert!(matches!(job.begin(&service, BOOT), Err(Error::Storage(_))));
    assert!(h.w().applied.is_stock());
    assert_eq!(h.w().calls, ["verify"]);
}

#[test]
fn inconclusive_or_mismatched_trials_pause_without_awarding_a_pass() {
    for mismatch in [false, true] {
        let (h, service, _, mut job) = fixture();
        let trial = job.begin(&service, BOOT).unwrap();
        if mismatch {
            h.w().verify_script.insert("auto-tune".into(), vec![false]);
            assert!(matches!(
                job.finish(&service, &trial, PASS),
                Err(Error::Changed)
            ));
        } else {
            job.finish(&service, &trial, Evidence::Inconclusive)
                .unwrap();
            assert_eq!(job.decision(), &Decision::Test(trial));
        }
        assert!(job.paused());
        assert!(h.w().applied.is_stock());
        assert!(!matches!(job.decision(), Decision::Recommend { .. }));
    }
}

#[test]
fn replay_after_every_completed_trial_preserves_the_final_recommendation() {
    let (h, service, device, mut job) = fixture();
    for step in 0..64 {
        let trial = job.begin(&service, BOOT + step * 70).unwrap();
        job.finish(&service, &trial, PASS).unwrap();
        let expected = job.decision().clone();
        drop(job);
        job = Job::recover(&h.store, &device, &service).unwrap().unwrap();
        assert_eq!(job.decision(), &expected);
        assert!(job.paused());
        assert!(h.w().applied.is_stock());
        if matches!(expected, Decision::Recommend { .. }) {
            assert!(session_applies_only(&h.w().calls));
            return;
        }
        job.resume(&device, &service).unwrap();
    }
    panic!("search did not complete");
}

#[path = "runner_tests.rs"]
mod runner;

#[test]
fn interruption_matrix_never_promotes_a_pending_result() {
    // Simulate process loss with the real journal and a disposable service.
    for boundary in [
        "created",
        "pending",
        "applied",
        "restored",
        "write-failed",
        "committed",
    ] {
        let (h, service, device, mut job) = fixture();
        let Decision::Test(first) = job.decision().clone() else {
            panic!()
        };
        let path = h.dir.join("auto-tune.json");
        if boundary == "pending" {
            // Write-ahead is durable but the apply hasn't reached the service.
            let mut doc: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            doc["pending"] = serde_json::to_value(&first).unwrap();
            std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        } else if boundary != "created" {
            job.begin(&service, BOOT).unwrap();
            match boundary {
                "applied" => (),
                "restored" => {
                    service.reset_to_stock().unwrap();
                }
                "write-failed" => {
                    let _blocked = block_writes(&path);
                    assert!(matches!(
                        job.finish(&service, &first, PASS),
                        Err(Error::Storage(_))
                    ));
                }
                "committed" => job.finish(&service, &first, PASS).unwrap(),
                _ => unreachable!(),
            }
        }
        drop(job);
        for _ in 0..2 {
            let mut saved = Job::recover(&h.store, &device, &service).unwrap().unwrap();
            assert!(saved.paused() && h.w().applied.is_stock(), "{boundary}");
            assert!(matches!(
                saved.begin(&service, BOOT + 1),
                Err(Error::NotReady)
            ));
            let doc: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert!(doc["pending"].is_null());
            let events = doc["history"].as_array().unwrap();
            assert_eq!(events.len(), usize::from(boundary != "created"));
            if let Some(event) = events.first() {
                let expected = if boundary == "committed" {
                    serde_json::json!({"Completed":[first,PASS]})
                } else {
                    serde_json::json!({"Skipped":first})
                };
                assert_eq!(*event, expected, "{boundary}");
            }
        }
    }
}

/// Removes the fields version 8 added, as in a checkpoint written by an earlier build.
fn strip(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            map.remove("cycle");
            map.remove("settle_early");
            map.values_mut().for_each(strip);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(strip),
        _ => {}
    }
}

#[test]
fn legacy_checkpoint_is_cleaned_up_without_mixing_methods() {
    let (h, service, device, mut job) = fixture();
    let first = job.begin(&service, BOOT).unwrap();
    job.finish(&service, &first, PASS).unwrap();
    job.begin(&service, BOOT + 70).unwrap();
    drop(job);
    let path = h.dir.join("auto-tune.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    doc["version"] = 4.into();
    strip(&mut doc);
    doc["device"].as_object_mut().unwrap().remove("context");
    std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    assert!(matches!(
        Job::recover(&h.store, &device, &service),
        Err(Error::Invalid)
    ));
    assert!(h.w().applied.is_stock());
}

#[test]
fn adaptive_history_only_orders_trials_and_verified_results_survive_restart() {
    use millivolt_shared::{CurveSpec, MeasurementContext, adaptive};
    let (h, service, mut device, old) = fixture();
    old.discard(&service).unwrap();
    device.reference.curve = (0..=100)
        .map(|i| StockCurvePoint {
            mv: 500 + i * 6,
            mhz: 180 + i * 30,
        })
        .collect();
    device.context = Some(MeasurementContext::current(Some((
        "gpu".into(),
        "driver".into(),
    ))));
    let mut profile = crate::stock_profile();
    profile.curve = adaptive::request(&device.reference, 920, 2580).unwrap();
    let mut record = crate::AutoTuneRecord {
        app_version: None,
        context: Some(MeasurementContext::current(Some((
            "gpu".into(),
            "old".into(),
        )))),
        schema_version: millivolt_shared::BENCH_SCHEMA_VERSION,
        id: "tune-123".into(),
        created_unix_s: 123,
        gpu_name: "Mock RTX".into(),
        duration_s: None,
        stock: STOCK,
        results: vec![crate::auto_tune::Recommendation {
            goals: vec![Goal::Efficiency],
            profile,
            measured: Score::new(999., 1.),
        }],
    };
    let create = || {
        Job::create_policy(
            &h.store,
            device.clone(),
            Baseline {
                stock: STOCK,
                screen: STOCK,
                sustained_mhz: 2579,
                review: None,
                improve: None,
                goals: Goal::ALL.to_vec(),
            },
            true,
        )
        .unwrap()
    };
    h.store.save_auto_tune_record(&record).unwrap();
    let stale = create();
    let Decision::Test(t) = stale.decision() else {
        panic!()
    };
    assert!(!matches!(
        t.profile.curve,
        CurveSpec::AdaptiveV1 { max_mv: 920, .. }
    ));
    stale.discard(&service).unwrap();
    record.context = device.context.clone();
    h.store.save_auto_tune_record(&record).unwrap();
    let mut job = create();
    let Decision::Test(first) = job.decision() else {
        panic!()
    };
    assert!(matches!(
        first.profile.curve,
        CurveSpec::AdaptiveV1 { max_mv: 920, .. }
    ));
    assert!(job.verified().is_empty());
    h.store.delete_auto_tune_record(&record.id).unwrap();
    let mut verified = false;
    for i in 0..60 {
        let trial = job.begin(&service, BOOT + 100 + i).unwrap();
        adaptive::generate(&device.reference, &trial.profile).unwrap();
        let CurveSpec::AdaptiveV1 {
            max_mv, mhz_at_max, ..
        } = trial.profile.curve
        else {
            panic!()
        };
        if trial.stage == Stage::Verify {
            assert_eq!(trial.stress(), Some((5, StressCycle::Full)));
            verified = true;
        }
        let outcome = if max_mv < 890 {
            Evidence::Unstable
        } else {
            Evidence::Passed(Score::new(
                120. + f64::from(mhz_at_max - 2580) / 10.,
                180. + f64::from(max_mv - 890) * 0.6,
            ))
        };
        job.finish(&service, &trial, outcome).unwrap();
        if !job.verified().is_empty() {
            break;
        }
    }
    assert!(verified);
    assert_eq!(job.verified().len(), 1);
    let completed = job.verified().to_vec();
    let next = job.decision().clone();
    assert!(matches!(next, Decision::Test(_)));
    drop(job);
    let recovered = Job::recover(&h.store, &device, &service).unwrap().unwrap();
    assert!(recovered.paused());
    assert_eq!(recovered.verified(), completed);
    assert_eq!(recovered.decision(), &next);
    assert!(h.w().applied.is_stock());
}

#[test]
fn stability_preserves_custom_curve_type_and_tests_artifacts_at_stock_memory() {
    use crate::auto_tune::stability::{Review, Symptom};
    let (_h, _, mut d, _job) = fixture();
    d.memory_limit = Some(1500);
    let mut old = custom("custom", 900, 1000);
    old.curve = CurveSpec::Custom {
        max_mv: 900,
        mhz_at_max: Some(2850),
    };
    for symptom in [Symptom::Menus, Symptom::Launch, Symptom::Heavy] {
        let review = Review::new(&d, &old, symptom).unwrap();
        assert!(matches!(review.candidate.curve, CurveSpec::Custom { .. }));
        review.validate(&d, &old).unwrap();
    }
    old.curve = CurveSpec::Custom {
        max_mv: 900,
        mhz_at_max: None,
    };
    let review = Review::new(&d, &old, Symptom::Artifacts).unwrap();
    assert_eq!(review.candidate.memory, MemorySpec::Stock);
}
#[test]
fn reviewed_stability_is_exact_and_failure_never_queues_another_copy() {
    use crate::auto_tune::stability::{Review, Symptom};
    let (h, service, mut d, job) = fixture();
    job.discard(&service).unwrap();
    d.reference.curve = (0..=100)
        .map(|i| StockCurvePoint {
            mv: 500 + i * 6,
            mhz: 180 + i * 30,
        })
        .collect();
    d.memory_limit = Some(1500);
    let mut old = custom("previous", 920, 1000);
    old.curve = millivolt_shared::adaptive::request(&d.reference, 920, 2580).unwrap();
    assert!(Review::new(&d, &old, Symptom::AtStock).is_err());
    for symptom in [
        Symptom::Heavy,
        Symptom::Menus,
        Symptom::Launch,
        Symptom::Artifacts,
        Symptom::Mixed,
    ] {
        let review = Review::new(&d, &old, symptom).unwrap();
        let expected = review.candidate.clone();
        assert_eq!(
            expected.memory == MemorySpec::Stock,
            matches!(symptom, Symptom::Mixed | Symptom::Artifacts)
        );
        assert_eq!(expected.curve == old.curve, symptom == Symptom::Artifacts);
        let mut changed = review.clone();
        changed.candidate = old.clone();
        assert!(changed.validate(&d, &old).is_err());
        let mut job = Job::create(
            &h.store,
            d.clone(),
            Baseline {
                stock: STOCK,
                screen: STOCK,
                sustained_mhz: 2580,
                improve: Some(old.clone()),
                review: Some(review),
                goals: vec![],
            },
        )
        .unwrap();
        let trial = job.begin(&service, BOOT + 1).unwrap();
        assert_eq!(trial.profile, expected);
        job.finish(&service, &trial, PASS).unwrap();
        let trial = job.begin(&service, BOOT + 75).unwrap();
        assert_eq!(trial.profile, expected);
        assert_eq!(trial.stage, Stage::Verify);
        drop(job);
        let job = Job::recover(&h.store, &d, &service).unwrap().unwrap();
        assert!(job.paused() && job.verified().is_empty());
        assert!(matches!(job.decision(), Decision::KeepStock));
        assert!(h.w().applied.is_stock());
        job.discard(&service).unwrap();
    }
}

#[test]
fn repeated_interruption_budget_survives_restart() {
    let (h, service, device, mut job) = fixture();
    for i in 0..3 {
        let trial = job.begin(&service, BOOT + i * 70).unwrap();
        job.finish(&service, &trial, PASS).unwrap();
    }
    for i in 0..3 {
        job.begin(&service, BOOT + 210 + i * 60).unwrap();
        drop(job);
        job = Job::recover(&h.store, &device, &service).unwrap().unwrap();
        if i < 2 {
            job.resume(&device, &service).unwrap();
        }
    }
    assert!(matches!(job.resume(&device, &service), Err(Error::Budget)));
    assert!(job.paused() && h.w().applied.is_stock());
}

#[test]
fn process_loss_at_each_search_stage_keeps_only_completed_results() {
    let (h, service, mut device, old) = fixture();
    old.discard(&service).unwrap();
    device.memory_limit = Some(1500);
    let mut job = Job::create(
        &h.store,
        device.clone(),
        Baseline {
            stock: STOCK,
            screen: STOCK,
            sustained_mhz: 2850,
            improve: None,
            review: None,
            goals: Goal::ALL.to_vec(),
        },
    )
    .unwrap();
    let mut seen = Vec::new();
    for i in 0..64 {
        if !matches!(job.decision(), Decision::Test(_)) {
            break;
        }
        let trial = job.begin(&service, BOOT + 400 * i).unwrap();
        let crash = Harness::new("stage-crash");
        let other = MockService(crash.world.clone());
        other.apply(&trial.profile, ApplyMode::Session).unwrap();
        std::fs::create_dir_all(&crash.dir).unwrap();
        std::fs::copy(
            h.dir.join("auto-tune.json"),
            crash.dir.join("auto-tune.json"),
        )
        .unwrap();
        let paused = Job::recover(&crash.store, &device, &other)
            .unwrap()
            .unwrap();
        assert!(paused.paused() && crash.w().applied.is_stock());
        assert_eq!(paused.verified(), job.verified());
        assert_ne!(paused.decision(), job.decision());
        seen.push(trial.stage);
        let CurveSpec::Custom {
            max_mv,
            mhz_at_max: Some(clock),
        } = trial.profile.curve
        else {
            panic!()
        };
        let offset = match trial.profile.memory {
            MemorySpec::OffsetMhz(n) => n,
            _ => 0,
        };
        let mut score = Score::new(
            120. + f64::from(clock - 2850) / 10.,
            200. + f64::from(max_mv - 800) / 5.,
        );
        if trial.stage == Stage::TuneMemory {
            score.bandwidth_gbs = Some(700. + f64::from(offset) / 10.);
        }
        if matches!(trial.stage, Stage::Compare | Stage::Confirm)
            && trial.goal != Some(Goal::Performance)
        {
            score.fps = 119.;
        }
        job.finish(
            &service,
            &trial,
            if max_mv < 850 {
                Evidence::Unstable
            } else {
                Evidence::Passed(score)
            },
        )
        .unwrap();
    }
    for stage in [
        Stage::FindVoltage,
        Stage::CheckMargin,
        Stage::ProbeClock,
        Stage::CheckBoost,
        Stage::TuneMemory,
        Stage::Verify,
        Stage::Compare,
        Stage::Confirm,
    ] {
        assert!(seen.contains(&stage), "{stage:?} absent from {seen:?}");
    }
    assert!(!job.verified().is_empty());
}

#[test]
fn a_checkpoint_from_before_the_memory_limit_first_resumes_with_the_faster_search() {
    use millivolt_shared::StressCycle;
    let (h, service, device, mut job) = fixture();
    let first = job.begin(&service, BOOT).unwrap();
    job.finish(&service, &first, PASS).unwrap();
    let Decision::Test(next) = job.decision().clone() else {
        panic!()
    };
    drop(job);
    let path = h.dir.join("auto-tune.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    doc["version"] = 8.into();
    std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    let recovered = Job::recover(&h.store, &device, &service).unwrap().unwrap();
    let Decision::Test(t) = recovered.decision() else {
        panic!()
    };
    assert_eq!(t.cycle, StressCycle::Screening);
    assert_eq!(t.profile, next.profile);
}

#[test]
fn a_checkpoint_from_before_the_faster_search_resumes_with_its_own_rules() {
    use millivolt_shared::StressCycle;
    let (h, service, device, mut job) = fixture();
    let first = job.begin(&service, BOOT).unwrap();
    assert_eq!(first.cycle, StressCycle::Screening);
    job.finish(&service, &first, PASS).unwrap();
    let Decision::Test(next) = job.decision().clone() else {
        panic!()
    };
    drop(job);
    let path = h.dir.join("auto-tune.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    // A version 7 file has no cycle or early-pass fields.
    doc["version"] = 7.into();
    strip(&mut doc);
    std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    let recovered = Job::recover(&h.store, &device, &service).unwrap().unwrap();
    let Decision::Test(t) = recovered.decision() else {
        panic!()
    };
    assert_eq!(t.cycle, StressCycle::Full);
    assert!(!t.settle_early);
    assert_eq!(t.profile, next.profile);
    assert_eq!(t.stress(), Some((1, StressCycle::Full)));
}

#[test]
fn unexpected_reboot_or_driver_reset_during_pending_trial_is_classified_as_unstable() {
    // TUNE-4: unexpected reboot (hang) classifies the interrupted trial as Evidence::Unstable
    // rather than consuming the skip budget as Event::Skipped.
    let (h, service, device, mut job) = fixture();
    let trial = job.begin_with_boot(&service, BOOT + 10, BOOT).unwrap();
    drop(job);
    // Simulate unexpected reboot (different boot time, previous_boot_clean = Some(false)).
    h.reboot_world(BOOT + 86_400, Some(false));
    let recovered = Job::recover_with_boot(&h.store, &device, &service, Some(BOOT + 86_400))
        .unwrap()
        .unwrap();
    assert!(
        recovered.ruled_out(&trial.profile),
        "trial that hung the PC must be ruled out"
    );
    assert!(
        !recovered.budget_exhausted(),
        "classified hang must be Evidence::Unstable, not a skip"
    );
    let saved_json = std::fs::read_to_string(h.dir.join("auto-tune.json")).unwrap();
    assert!(
        saved_json.contains("Unstable"),
        "expected Evidence::Unstable in checkpoint history, got: {saved_json}"
    );
    assert!(
        !saved_json.contains("Skipped"),
        "classified hang must not be stored as Skipped"
    );

    // Same boot with a driver reset since the trial started also classifies as Unstable.
    let (h2, service2, device2, mut job2) = fixture();
    let _trial2 = job2.begin_with_boot(&service2, BOOT + 10, BOOT).unwrap();
    drop(job2);
    h2.w().state.last_driver_reset_unix_s = Some(BOOT + 15);
    let _recovered2 = Job::recover_with_boot(&h2.store, &device2, &service2, Some(BOOT))
        .unwrap()
        .unwrap();
    let saved_json2 = std::fs::read_to_string(h2.dir.join("auto-tune.json")).unwrap();
    assert!(saved_json2.contains("Unstable"), "{saved_json2}");
    assert!(!saved_json2.contains("Skipped"), "{saved_json2}");
}

#[test]
fn ruled_out_rejects_custom_prior_harder_than_confirmed_failure() {
    // TUNE-6: a Custom prior with lower voltage, higher clock, or higher memory offset than a
    // confirmed failure must never be restored.
    let (_h, service, _device, mut job) = fixture();
    let failed = job.begin(&service, BOOT).unwrap();
    job.finish(&service, &failed, Evidence::Unstable).unwrap();
    let millivolt_shared::CurveSpec::Custom {
        max_mv: failed_mv,
        mhz_at_max: failed_mhz,
    } = failed.profile.curve
    else {
        panic!("expected custom trial curve");
    };
    let harder = TuningProfile {
        id: ProfileId::new("harder-prior").unwrap(),
        name: "Harder".into(),
        description: String::new(),
        gpu: GpuSelector::Index(0),
        curve: millivolt_shared::CurveSpec::Custom {
            max_mv: failed_mv - 25,
            mhz_at_max: failed_mhz.map(|m| m + 30),
        },
        memory: millivolt_shared::MemorySpec::OffsetMhz(500),
    };
    assert!(
        job.ruled_out(&harder),
        "prior harder than a confirmed failure must be ruled out"
    );
    let easier = TuningProfile {
        id: ProfileId::new("easier-prior").unwrap(),
        name: "Easier".into(),
        description: String::new(),
        gpu: GpuSelector::Index(0),
        curve: millivolt_shared::CurveSpec::Custom {
            max_mv: failed_mv + 50,
            mhz_at_max: failed_mhz,
        },
        memory: millivolt_shared::MemorySpec::Stock,
    };
    assert!(
        !job.ruled_out(&easier),
        "prior strictly easier than the confirmed failure may still be restored"
    );
}

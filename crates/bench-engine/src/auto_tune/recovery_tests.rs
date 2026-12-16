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
            improve: None,
            goals: Goal::ALL.to_vec(),
        },
    )
    .unwrap();
    (h, service, device, job)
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

#[test]
fn no_trial_if_the_write_ahead_record_cannot_be_saved() {
    let (h, service, _, mut job) = fixture();
    let tmp = h
        .dir
        .join(format!("auto-tune.json.tmp.{}", std::process::id()));
    std::fs::create_dir(&tmp).unwrap();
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

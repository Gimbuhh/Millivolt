//! What the service does with damaged state files.

use super::tests::{TestHarness, daily_uv_profile};
use super::*;
use millivolt_shared::{FileProblem, GpuSelector, ReferenceCurveDocument};

/// The three ways a hard freeze or power loss leaves a file.
const DAMAGE: [&str; 3] = ["empty", "zeros", "cut off"];

fn damage(h: &TestHarness, name: &str, how: &str) -> Vec<u8> {
    let path = h.state_dir.join(name);
    let good = std::fs::read(&path).unwrap();
    let bad = match how {
        "empty" => Vec::new(),
        "zeros" => vec![0; good.len()],
        _ => good[..good.len() / 2].to_vec(),
    };
    std::fs::write(&path, &bad).unwrap();
    bad
}

/// The file and its copy, so nothing can be restored.
fn damage_both(h: &TestHarness, name: &str, how: &str) {
    damage(h, name, how);
    damage(h, &format!("{name}.last-good"), how);
}

fn apply_daily(h: &mut TestHarness) {
    let response = h.engine.handle_request(
        ServiceRequest::ApplyProfile {
            profile: daily_uv_profile(),
            mode: ApplyMode::Daily,
        },
        true,
    );
    assert!(matches!(response, ServiceResponse::ApplyResult { .. }));
}

/// An ordinary restart of the PC with the everyday profile on.
fn shut_down_cleanly(h: &mut TestHarness) {
    h.apply_daily_and_settle();
    h.engine.on_system_shutdown();
    h.tuner.reset_to_stock(GpuSelector::Index(0)).unwrap();
}

/// Nothing is applied at sign-in, and both ways out work.
fn assert_waits_for_the_user(h: &mut TestHarness, what: &str) {
    let applied = h.applied();
    h.engine.on_session_logon();
    h.clock.advance_secs(200);
    h.engine.tick();
    assert_eq!(h.applied(), applied, "{what}: applied by itself");
    assert_eq!(h.engine.state().active_tuning, ActiveTuningState::Stock);
    let reset = h.engine.handle_request(
        ServiceRequest::ResetToStock {
            gpu: GpuSelector::Index(0),
        },
        true,
    );
    assert!(matches!(reset, ServiceResponse::Ok { .. }), "{what}");
    apply_daily(h);
    assert_eq!(h.applied(), applied + 1, "{what}");
}

#[test]
fn a_restored_everyday_profile_or_crash_history_waits_for_the_user() {
    for (name, file) in [
        ("daily.json", StateFileKind::EverydayProfile),
        ("journal.json", StateFileKind::CrashHistory),
    ] {
        for how in DAMAGE {
            let what = format!("{name}, {how}");
            let mut h = TestHarness::new();
            shut_down_cleanly(&mut h);
            let before = h.engine.state();
            let bad = damage(&h, name, how);
            h.restart_service(true);
            let state = h.engine.state();
            assert_eq!(state.daily_profile, Some(daily_uv_profile()), "{what}");
            assert_eq!(state.daily_incidents, before.daily_incidents, "{what}");
            assert!(state.daily_paused && !state.daily_paused_by_reset, "{what}");
            assert_eq!(
                state.file_recovery,
                [FileRecovery {
                    file,
                    problem: FileProblem::Damaged,
                    restored: true,
                    kept_as: Some(format!("{name}.damaged-1")),
                }],
                "{what}"
            );
            let kept = h.state_dir.join(format!("{name}.damaged-1"));
            assert_eq!(std::fs::read(kept).unwrap(), bad, "{what}");
            assert_waits_for_the_user(&mut h, &what);
        }
    }
}

#[test]
fn without_a_usable_copy_the_service_still_starts_and_resets() {
    for how in DAMAGE {
        let mut h = TestHarness::new();
        shut_down_cleanly(&mut h);
        damage_both(&h, "daily.json", how);
        h.restart_service(true);
        let state = h.engine.state();
        assert_eq!(state.daily_profile, None, "{how}");
        assert!(!state.file_recovery[0].restored, "{how}");
        assert_waits_for_the_user(&mut h, how);

        let mut h = TestHarness::new();
        shut_down_cleanly(&mut h);
        damage_both(&h, "journal.json", how);
        h.restart_service(true);
        let state = h.engine.state();
        assert_eq!(state.daily_profile, Some(daily_uv_profile()), "{how}");
        assert!(state.daily_paused, "{how}");
        assert!(!state.file_recovery[0].restored, "{how}");
        assert_waits_for_the_user(&mut h, how);
    }
}

#[test]
fn a_damaged_apply_lock_counts_as_one_interrupted_apply() {
    for how in DAMAGE {
        let mut h = TestHarness::new();
        // A freeze inside the settle window leaves the lock and an open run: one crash.
        apply_daily(&mut h);
        damage(&h, "applying.lock", how);
        h.restart_service(true);
        let state = h.engine.state();
        assert_eq!(state.unclean_stops_24h, 1, "{how}");
        assert_eq!(state.daily_incidents.unwrap().unclean_stops, 1, "{how}");
        assert_eq!(state.safety, SafetyState::Normal, "{how}");
        // The next start is an ordinary one.
        h.restart_service(true);
        assert_eq!(h.engine.state().unclean_stops_24h, 1, "{how}");
        // A second one turns on Safe Mode.
        apply_daily(&mut h);
        damage(&h, "applying.lock", how);
        h.restart_service(true);
        assert!(
            matches!(h.engine.state().safety, SafetyState::SafeMode { .. }),
            "{how}"
        );
    }
}

#[test]
fn a_freeze_that_damages_the_journal_is_still_counted() {
    let mut h = TestHarness::new();
    h.apply_daily_and_settle();
    damage(&h, "journal.json", "zeros");
    h.restart_service(true);
    // The copy still has the open run.
    assert_eq!(h.engine.state().unclean_stops_24h, 1);
    assert!(h.engine.state().daily_paused);
}

#[test]
fn state_from_a_newer_version_is_kept_and_nothing_is_applied() {
    let mut h = TestHarness::new();
    shut_down_cleanly(&mut h);
    let newer = br#"{"schema_version":2,"something":"new"}"#;
    for name in ["daily.json", "daily.json.last-good"] {
        std::fs::write(h.state_dir.join(name), newer).unwrap();
    }
    h.restart_service(true);
    let recovery = &h.engine.state().file_recovery[0];
    assert_eq!(recovery.problem, FileProblem::Newer);
    let kept = h.state_dir.join(recovery.kept_as.as_ref().unwrap());
    assert_eq!(std::fs::read(kept).unwrap(), newer);
    assert_waits_for_the_user(&mut h, "newer");
}

#[test]
fn the_message_stays_until_it_is_dismissed() {
    let mut h = TestHarness::new();
    shut_down_cleanly(&mut h);
    damage(&h, "daily.json", "empty");
    h.restart_service(true);
    h.restart_service(true);
    assert_eq!(h.engine.state().file_recovery.len(), 1);
    // The user has read it. Undervolt still waits.
    h.engine
        .handle_request(ServiceRequest::DismissFileRecovery {}, true);
    assert!(h.engine.state().file_recovery.is_empty());
    h.restart_service(true);
    assert!(h.engine.state().file_recovery.is_empty());
    assert!(h.engine.state().daily_paused);
}

#[test]
fn a_lost_stock_curve_doesnt_block_other_profiles() {
    let curve: ReferenceCurveDocument =
        serde_json::from_str(r#"{"gpuName":"test","gpuPciIds":"ids"}"#).unwrap();
    let mut h = TestHarness::new();
    h.engine
        .storage
        .save_reference_curve(GpuSelector::Index(0), &curve)
        .unwrap();
    shut_down_cleanly(&mut h);
    damage(&h, "reference-curve.gpu0.json", "zeros");
    h.restart_service(true);
    assert!(h.engine.state().reference_curve_stored);
    assert!(h.engine.state().file_recovery[0].restored);
    assert!(!h.engine.state().daily_paused);

    damage_both(&h, "reference-curve.gpu0.json", "zeros");
    h.restart_service(true);
    let state = h.engine.state();
    assert!(!state.reference_curve_stored);
    assert_eq!(state.file_recovery[0].file, StateFileKind::StockCurve);
    assert!(!state.file_recovery[0].restored);
    // Only an adaptive everyday profile needs the curve.
    assert!(!state.daily_paused);
    apply_daily(&mut h);
}

#[test]
fn an_unreadable_tuning_record_is_not_reported_as_stock() {
    let mut h = TestHarness::new();
    h.apply_daily_and_settle();
    h.engine.on_clean_shutdown();
    damage(&h, "active-tuning.json", "cut off");
    // A service restart in the same boot. The copy is confirmed by the read-back.
    h.restart_service(false);
    assert!(matches!(
        h.engine.state().active_tuning,
        ActiveTuningState::DailyActive { .. }
    ));
    h.engine.on_clean_shutdown();
    damage_both(&h, "active-tuning.json", "cut off");
    h.restart_service(false);
    assert!(matches!(
        h.engine.state().active_tuning,
        ActiveTuningState::ApplyMismatch { .. }
    ));
}

#[test]
fn ordinary_hours_of_play_dont_write_the_journal() {
    let mut h = TestHarness::new();
    h.apply_daily_and_settle();
    let path = h.state_dir.join("journal.json");
    std::fs::remove_file(&path).unwrap();
    for _ in 0..3 * 3600 {
        h.clock.advance_secs(1);
        h.engine.tick();
    }
    assert!(!path.exists(), "the journal was written without an event");
}

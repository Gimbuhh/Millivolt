use super::*;
use millivolt_bench_engine::auto_tune::{
    Evidence, Goal, Score,
    recovery::{Baseline, Job},
};
use millivolt_bench_engine::stock_profile;

fn checkpoint(core: &Arc<AppCore>) -> Job {
    core.capture_reference_curve(GpuSelector::Index(0)).unwrap();
    Job::create(
        &core.bench.store,
        core.tune_device().unwrap(),
        Baseline {
            stock: Score::new(300., 230.),
            screen: Score::new(300., 230.),
            sustained_mhz: 2745,
            review: None,
            improve: None,
            goals: Goal::ALL.to_vec(),
        },
    )
    .unwrap()
}

fn reopen(dir: &Path, svc: Arc<MockServiceBridge>) -> Arc<AppCore> {
    let core = AppCore::with_service(
        AppCoreConfig::headless_test(DesktopPaths::from_root(dir.to_path_buf())),
        svc,
    );
    wait_for("startup recovery", || !core.bench_running());
    core
}

#[test]
fn fresh_start_excludes_other_jobs_and_stops_cleanly() {
    let (core, _svc, dir) = temp_core("tune-start");
    core.start_auto_tune(Goal::ALL.to_vec(), false).unwrap();
    wait_for("stock workload", || {
        matches!(
            core.auto_tune_state(),
            AutoTuneState::Running {
                trial: None,
                memory_limit: Some(1500),
                ..
            }
        )
    });
    assert_eq!(core.bench_progress().kind, SessionKind::AutoTune);
    assert!(core.start_quick_capture().is_err());
    assert!(core.start_auto_tune(Goal::ALL.to_vec(), false).is_err());
    assert!(core.start_auto_tune(Vec::new(), true).is_err());
    assert!(
        core.apply_profile(stock_profile(), ApplyMode::Session)
            .is_err()
    );
    assert!(core.abort_benchmark_and_wait());
    assert_eq!(core.auto_tune_state(), AutoTuneState::Idle);
    assert_eq!(tuning(&core), ActiveTuningState::Stock);
    assert!(!Job::exists(&core.bench.store).unwrap());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn recovery_cleans_up_without_launching_and_reset_wins_on_resume() {
    let (core, svc, dir) = temp_core("tune-interrupt");
    let mut job = checkpoint(&core);
    let bridge = CoreBenchService { core: core.clone() };
    let trial = job.begin(&bridge, unix_ms() / 1000).unwrap();
    job.finish(&bridge, &trial, Evidence::Passed(Score::new(310., 210.)))
        .unwrap();
    let interrupted = job.begin(&bridge, unix_ms() / 1000).unwrap();
    assert!(matches!(
        tuning(&core),
        ActiveTuningState::SessionActive { .. }
    ));
    drop(job);
    drop(bridge);
    drop(core);
    let core = reopen(&dir, svc);
    assert_eq!(tuning(&core), ActiveTuningState::Stock);
    let AutoTuneState::Paused { next, .. } = core.auto_tune_state() else {
        panic!("{:?}", core.auto_tune_state())
    };
    assert_ne!(next.profile, interrupted.profile);
    core.resume_auto_tune().unwrap();
    wait_for(
        "resumed trial",
        || matches!(core.auto_tune_state(),AutoTuneState::Running{trial:Some(t),..} if t==next),
    );
    core.reset_to_stock(GpuSelector::Index(0)).unwrap();
    assert!(!core.bench_running());
    assert_eq!(tuning(&core), ActiveTuningState::Stock);
    core.discard_auto_tune().unwrap();
    wait_for("discard", || !core.bench_running());
    assert!(!Job::exists(&core.bench.store).unwrap());
    assert_eq!(core.auto_tune_state(), AutoTuneState::Idle);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn completed_search_reopens_without_applying_recommendation() {
    let (core, _svc, dir) = temp_core("tune-complete");
    let mut job = checkpoint(&core);
    let bridge = CoreBenchService { core };
    for _ in 0..64 {
        if !matches!(job.decision(), AutoTuneDecision::Test(_)) {
            break;
        }
        let trial = job.begin(&bridge, unix_ms() / 1000).unwrap();
        let score = Score {
            bandwidth_gbs: trial.measures_bandwidth().then_some(900.),
            ..Score::new(310., 210.)
        };
        job.finish(&bridge, &trial, Evidence::Passed(score))
            .unwrap();
    }
    assert!(matches!(job.decision(), AutoTuneDecision::Recommend { .. }));
    let svc = Arc::new(MockServiceBridge::new());
    let core = reopen(&dir, svc.clone());
    assert!(
        matches!(core.auto_tune_state(),AutoTuneState::Finished{result,..} if &result==job.decision())
    );
    assert_eq!(tuning(&core), ActiveTuningState::Stock);
    assert!(svc.state().unwrap().daily_profile.is_none());
    let AutoTuneDecision::Recommend { results, .. } = job.decision() else {
        panic!()
    };
    let mut changed = results[0].profile.clone();
    changed.memory = millivolt_shared::MemorySpec::OffsetMhz(1500);
    assert!(core.make_auto_tune_everyday(changed).is_err());
    core.make_auto_tune_everyday(results[0].profile.clone())
        .unwrap();
    wait_for("adoption", || !core.bench_running());
    let daily = svc.state().unwrap().daily_profile.unwrap();
    assert_ne!(daily.id.as_str(), "auto-tune");
    assert!(daily.name.starts_with("Auto-tuned 1 ("), "{}", daily.name);
    assert!(core.snapshot().settings.custom_profiles.contains(&daily));
    assert!(!Job::exists(&core.bench.store).unwrap());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn corrupted_checkpoint_can_be_dismissed_at_confirmed_stock() {
    let (core, svc, dir) = temp_core("tune-corrupt");
    drop(checkpoint(&core));
    let path = core.bench.store.root().join("auto-tune.json");
    std::fs::write(&path, b"{").unwrap();
    let core = reopen(&dir, svc);
    assert!(matches!(
        core.auto_tune_state(),
        AutoTuneState::Error { .. }
    ));
    assert!(core.make_auto_tune_everyday(stock_profile()).is_err());
    core.discard_auto_tune().unwrap();
    wait_for("discard", || !core.bench_running());
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn different_reference_never_resumes_or_applies() {
    let (core, svc, dir) = temp_core("tune-foreign");
    drop(checkpoint(&core));
    let path = core.bench.store.root().join("auto-tune.json");
    let checkpoint = std::fs::read_to_string(&path)
        .unwrap()
        .replace("10DE:2C05", "different-card");
    std::fs::write(&path, checkpoint).unwrap();
    let core = reopen(&dir, svc.clone());
    assert!(matches!(
        core.auto_tune_state(),
        AutoTuneState::Error { .. }
    ));
    core.resume_auto_tune().unwrap();
    wait_for("rejected resume", || !core.bench_running());
    assert!(matches!(
        core.auto_tune_state(),
        AutoTuneState::Error { .. }
    ));
    assert_eq!(svc.state().unwrap().active_tuning, ActiveTuningState::Stock);
    assert!(path.exists());
    let _ = std::fs::remove_dir_all(dir);
}

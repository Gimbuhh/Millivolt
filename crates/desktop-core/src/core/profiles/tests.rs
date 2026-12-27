use super::*;
use crate::core::{AppCoreConfig, AutoTuneGoal, TestDir};
use crate::service_bridge::MockServiceBridge;
use crate::storage::DesktopPaths;
use millivolt_bench_engine::auto_tune::Score;
use millivolt_shared::{CurveSpec, GpuSelector, MemorySpec};
use std::sync::Arc;

fn temp_core(tag: &str) -> (Arc<AppCore>, TestDir) {
    let dir = TestDir::new(&format!("millivolt-profiles-test-{tag}"));
    let core = AppCore::with_service(
        AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
        Arc::new(MockServiceBridge::new()),
    );
    (core, dir)
}

fn profile(id: &str, name: &str, mv: u32, mhz: u32) -> TuningProfile {
    TuningProfile {
        id: ProfileId::new(id).unwrap(),
        name: name.into(),
        description: String::new(),
        gpu: GpuSelector::Index(0),
        curve: CurveSpec::Custom {
            max_mv: mv,
            mhz_at_max: Some(mhz),
        },
        memory: MemorySpec::OffsetMhz(1000),
    }
}

fn file(profiles: Vec<TuningProfile>, favorites: Vec<Option<&str>>) -> ProfileFile {
    ProfileFile {
        runs: vec![],
        revisions: vec![],
        format: FORMAT.into(),
        version: VERSION,
        gpu: None,
        profiles,
        favorites: favorites
            .into_iter()
            .map(|f| f.map(|id| ProfileId::new(id).unwrap()))
            .collect(),
        preferences: None,
        card_salt: None,
        passes: vec![],
    }
}

fn custom(core: &AppCore) -> Vec<TuningProfile> {
    core.state.read().unwrap().settings.custom_profiles.clone()
}

fn favorites(core: &AppCore) -> Vec<Option<String>> {
    core.state
        .read()
        .unwrap()
        .settings
        .favorite_profiles
        .iter()
        .map(|f| f.as_ref().map(|id| id.as_str().to_string()))
        .collect()
}

#[test]
fn an_export_restores_profiles_and_favorites_on_another_install() {
    let (from, dir) = temp_core("export");
    from.save_custom_profile(profile("uv-900", "UV 900", 900, 2800))
        .unwrap();
    from.save_custom_profile(profile("uv-850", "UV 850", 850, 2700))
        .unwrap();
    from.toggle_favorite(&ProfileId::new("uv-850").unwrap())
        .unwrap();
    from.toggle_favorite(&ProfileId::new("stock").unwrap())
        .unwrap();
    let path = dir.join("backup").join("millivolt-profiles.json");
    assert_eq!(from.export_profiles(&path).unwrap(), "Exported 2 profiles");

    let (to, _dir) = temp_core("import");
    let message = to.import_profiles(&path).unwrap();
    assert!(
        message.starts_with("Imported 2 profiles and 2 favorites."),
        "{message}"
    );
    assert_eq!(custom(&to), custom(&from));
    assert_eq!(favorites(&to), favorites(&from));
    // It survives a restart.
    assert_eq!(to.paths().load_settings().custom_profiles, custom(&from));

    // Importing the same file again changes nothing.
    assert_eq!(
        to.import_profiles(&path).unwrap(),
        "Nothing new to import. These profiles are already saved."
    );
    assert_eq!(custom(&to).len(), 2);
}

#[test]
fn an_import_never_replaces_a_saved_profile() {
    let mut settings = AppSettings {
        custom_profiles: vec![profile("uv-900", "UV 900", 900, 2800)],
        ..AppSettings::default()
    };
    let taken: HashSet<String> = ["uv-900".to_string(), "uv-900-2".to_string()].into();
    let report = merge(
        &mut settings,
        file(
            vec![
                // Same ID, other settings: kept as a new profile.
                profile("uv-900", "UV 900", 905, 2800),
                // Same settings under another name: already saved.
                profile("other", "Other", 900, 2800),
            ],
            vec![Some("uv-900"), None, Some("other")],
        ),
        taken,
        &VerifiedPasses::new(),
        None,
    );
    assert_eq!(
        report,
        ImportReport {
            added: 1,
            renamed: 1,
            already_saved: 1,
            starred: 2,
            ..ImportReport::default()
        }
    );
    let added = &settings.custom_profiles[1];
    assert_eq!(added.id.as_str(), "uv-900-3");
    assert_eq!(added.name, "UV 900 (imported)");
    assert_eq!(
        settings.custom_profiles[0],
        profile("uv-900", "UV 900", 900, 2800)
    );
    // Favorites follow the new ID, and the duplicate stars the saved profile.
    assert_eq!(
        settings.favorite_profiles,
        [
            Some(ProfileId::new("uv-900-3").unwrap()),
            None,
            Some(ProfileId::new("uv-900").unwrap()),
        ]
    );
}

#[test]
fn an_import_skips_settings_outside_the_limits_and_says_when_favorites_are_full() {
    let full = ["a", "b", "c"].map(|id| Some(ProfileId::new(id).unwrap()));
    let mut settings = AppSettings {
        favorite_profiles: full.clone(),
        ..AppSettings::default()
    };
    let mut wild = profile("wild", "Wild", 900, 2800);
    wild.curve = CurveSpec::Custom {
        max_mv: 5_000,
        mhz_at_max: None,
    };
    let report = merge(
        &mut settings,
        file(
            vec![wild, profile("uv-900", "UV 900", 900, 2800)],
            vec![Some("uv-900"), Some("wild"), Some("not-in-file")],
        ),
        HashSet::new(),
        &VerifiedPasses::new(),
        None,
    );
    assert_eq!(
        report,
        ImportReport {
            added: 1,
            out_of_bounds: 1,
            favorites_full: 1,
            ..ImportReport::default()
        }
    );
    assert_eq!(settings.favorite_profiles, full);
    let only_bad = ImportReport {
        out_of_bounds: 1,
        ..ImportReport::default()
    };
    assert!(only_bad.message(None).starts_with("Nothing was imported. "));
    assert_eq!(
        report.message(Some("NVIDIA GeForce RTX 4070")),
        "Imported 1 profile. 1 profile was skipped because its settings are outside \
         Millivolt's limits. 1 favorite was not added because your 3 favorites are taken. \
         They were made on NVIDIA GeForce RTX 4070. Run a stress test before you use one \
         every day."
    );
}

#[test]
fn only_a_millivolt_profile_file_is_read() {
    let (core, dir) = temp_core("bad-files");
    fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, body: &str| {
        let path = dir.join(name);
        fs::write(&path, body).unwrap();
        path
    };
    for body in [
        "not json",
        r#"{"format":"something-else","version":1,"profiles":[]}"#,
        r#"{"format":"millivolt-profiles","version":1,"profiles":[{"id":"BAD ID","name":"x","curve":"stock"}]}"#,
        r#"{"format":"millivolt-profiles","version":1,"profiles":[],"favorites":[null,null,null,null]}"#,
    ] {
        assert_eq!(
            core.import_profiles(&write("bad.json", body)).unwrap_err(),
            NOT_A_PROFILE_FILE,
            "{body}"
        );
    }
    let newer = write(
        "newer.json",
        r#"{"format":"millivolt-profiles","version":3,"profiles":{"future":true}}"#,
    );
    assert!(
        core.import_profiles(&newer)
            .unwrap_err()
            .contains("newer Millivolt")
    );
    let big = write("big.json", &" ".repeat(MAX_FILE_BYTES as usize + 1));
    assert_eq!(core.import_profiles(&big).unwrap_err(), NOT_A_PROFILE_FILE);
    assert!(custom(&core).is_empty());
}

#[test]
fn an_auto_tune_result_is_saved_once_as_a_favorite() {
    let (core, _dir) = temp_core("auto-tune-favorite");
    let result = |goals: Vec<AutoTuneGoal>, mv| AutoTuneRecommendation {
        goals,
        profile: profile("auto-tune", "Auto-tune trial", mv, 2800),
        measured: Score::new(600.0, 250.0),
    };
    let balanced = result(vec![AutoTuneGoal::Balanced, AutoTuneGoal::Performance], 890);
    let efficiency = result(vec![AutoTuneGoal::Efficiency], 825);
    assert!(core.save_auto_tune_favorite(&balanced.profile).is_err());
    core.set_tune_state(AutoTuneState::Finished {
        result: AutoTuneDecision::Recommend {
            stock: Score::new(560.0, 300.0),
            results: vec![balanced.clone(), efficiency.clone()],
        },
    });
    assert_eq!(
        core.save_auto_tune_favorite(&balanced.profile).unwrap(),
        "Saved Auto-tuned 1 (Balanced, Performance) as a favorite"
    );
    assert_eq!(
        core.save_auto_tune_favorite(&efficiency.profile).unwrap(),
        "Saved Auto-tuned 2 (Efficiency) as a favorite"
    );
    // Saving again reuses the saved profile.
    core.toggle_favorite(&ProfileId::new("auto-tuned-1").unwrap())
        .unwrap();
    core.save_auto_tune_favorite(&balanced.profile).unwrap();
    assert_eq!(custom(&core).len(), 2);
    assert_eq!(
        favorites(&core),
        vec![
            Some("auto-tuned-1".to_string()),
            Some("auto-tuned-2".to_string()),
            None
        ]
    );
    assert!(same_settings(&custom(&core)[1], &efficiency.profile));
    // A result the search didn't produce can't be saved.
    let other = profile("x", "X", 950, 2900);
    assert!(core.save_auto_tune_favorite(&other).is_err());
    assert!(core.save_auto_tune_profile(&other).is_err());
}

#[test]
fn an_auto_tune_result_can_be_saved_as_a_normal_custom_profile() {
    let (core, _dir) = temp_core("auto-tune-plain");
    let balanced = AutoTuneRecommendation {
        goals: vec![AutoTuneGoal::Balanced],
        profile: profile("auto-tune", "Auto-tune trial", 890, 2820),
        measured: Score::new(589.0, 258.0),
    };
    core.set_tune_state(AutoTuneState::Finished {
        result: AutoTuneDecision::Recommend {
            stock: Score::new(564.0, 298.0),
            results: vec![balanced.clone()],
        },
    });
    assert_eq!(
        core.save_auto_tune_profile(&balanced.profile).unwrap(),
        "Saved Auto-tuned 1 (Balanced) to Custom profiles"
    );
    assert_eq!(custom(&core).len(), 1);
    assert!(custom(&core)[0].id.as_str().starts_with("auto-tuned-"));
    assert_eq!(
        custom(&core)[0].description,
        "890 mV cap @ 2820 MHz \u{b7} +1000 MHz VRAM \u{b7} +4.4% FPS, \u{2212}13.4% power"
    );
    assert_eq!(favorites(&core), vec![None, None, None]);
    // Calling again reuses the existing saved profile without duplicating.
    assert_eq!(
        core.save_auto_tune_profile(&balanced.profile).unwrap(),
        "Already saved as Auto-tuned 1 (Balanced)"
    );
    assert_eq!(custom(&core).len(), 1);
}

fn run_record(n: u64) -> AutoTuneRecord {
    AutoTuneRecord {
        app_version: None,
        context: None,
        schema_version: millivolt_shared::BENCH_SCHEMA_VERSION,
        id: format!("tune-{n}"),
        created_unix_s: n,
        gpu_name: "NVIDIA GeForce RTX 5070 Ti".into(),
        duration_s: Some(2400),
        stock: Score::new(564.0, 298.0),
        results: vec![AutoTuneRecommendation {
            goals: vec![AutoTuneGoal::Balanced],
            profile: profile("auto-tune", "Auto-tune trial", 890, 2820),
            measured: Score::new(589.0, 258.0),
        }],
    }
}

#[test]
fn descriptions_call_power_within_the_noise_the_same_as_stock() {
    let p = profile("auto-tune", "Auto-tune trial", 985, 3037);
    assert_eq!(
        auto_tune_description(&p, Score::new(519.6, 292.9), Score::new(485.7, 289.8)),
        "985 mV cap @ 3037 MHz \u{b7} +1000 MHz VRAM \u{b7} +7.0% FPS, same power as Stock"
    );
}

#[test]
fn exports_remove_card_and_driver_from_local_and_imported_runs() {
    let run = |n| {
        let mut r = run_record(n);
        r.context = Some(millivolt_shared::MeasurementContext::current(Some((
            "card".into(),
            "621.47".into(),
        ))));
        r
    };
    let runs = export_runs(vec![run(1)], std::iter::once(run(2)));
    assert_eq!(runs.len(), 2);
    for r in runs {
        assert_eq!(
            r.context,
            Some(millivolt_shared::MeasurementContext::current(None))
        );
    }
}

#[test]
fn backups_keep_each_auto_tune_run_once_and_the_newest_that_fit() {
    // A same-PC restore used to import copies of local runs, doubling the next backup.
    let local: Vec<_> = (1..=300).map(run_record).collect();
    let runs = export_runs(local.clone(), local.clone().into_iter());
    assert_eq!(runs.len(), 300);
    let many = export_runs((1..=700).map(run_record).collect(), std::iter::empty());
    assert_eq!(many.len(), MAX_PROFILES);
    assert_eq!(many[0].created_unix_s, 700);

    let (core, dir) = temp_core("backup-runs-once");
    for run in local.iter().take(3) {
        core.bench.store.save_auto_tune_record(run).unwrap();
    }
    let path = dir.join("backup.json");
    core.export_settings_backup(&path).unwrap();
    core.import_profiles(&path).unwrap();
    assert!(core.portable_history().is_empty());
    core.export_settings_backup(&path).unwrap();
}

#[test]
fn archived_auto_tune_run_can_be_saved_favorited_and_exported_for_import() {
    let (core, dir) = temp_core("auto-tune-archive-ops");
    let balanced = AutoTuneRecommendation {
        goals: vec![AutoTuneGoal::Balanced],
        profile: profile("auto-tune", "Auto-tune trial", 890, 2820),
        measured: Score::new(589.0, 258.0),
    };
    let efficiency = AutoTuneRecommendation {
        goals: vec![AutoTuneGoal::Efficiency],
        profile: profile("auto-tune", "Auto-tune trial", 825, 2700),
        measured: Score::new(566.0, 215.0),
    };
    let record = AutoTuneRecord {
        app_version: None,
        context: None,
        schema_version: millivolt_shared::BENCH_SCHEMA_VERSION,
        id: "tune-1765000000".into(),
        created_unix_s: 1_765_000_000,
        gpu_name: "NVIDIA GeForce RTX 5070 Ti".into(),
        duration_s: Some(2400),
        stock: Score::new(564.0, 298.0),
        results: vec![balanced.clone(), efficiency.clone()],
    };
    core.bench.store.save_auto_tune_record(&record).unwrap();
    assert_eq!(core.auto_tune_history(), vec![record.clone()]);

    assert_eq!(
        core.save_archived_auto_tune_profile(&record.id, 0).unwrap(),
        "Saved Auto-tuned 1 (Balanced) to Custom profiles"
    );
    assert_eq!(
        core.save_archived_auto_tune_favorite(&record.id, 1)
            .unwrap(),
        "Saved Auto-tuned 2 (Efficiency) as a favorite"
    );
    assert_eq!(custom(&core).len(), 2);
    assert_eq!(
        custom(&core)[0].description,
        "890 mV cap @ 2820 MHz \u{b7} +1000 MHz VRAM \u{b7} +4.4% FPS, \u{2212}13.4% power"
    );
    assert_eq!(
        favorites(&core),
        vec![Some("auto-tuned-2".to_string()), None, None]
    );

    // Export just this archived run and import it on a fresh core.
    let exported = dir.join("single-run.json");
    assert_eq!(
        core.export_auto_tune_record(&record.id, &exported).unwrap(),
        "Exported 2 profiles"
    );
    let (other, _dir) = temp_core("auto-tune-archive-import");
    assert_eq!(
        other.import_profiles(&exported).unwrap(),
        "Imported 2 profiles. Added 1 Auto-tune run. They were made on NVIDIA GeForce RTX 5070 Ti. \
         Run a stress test before you use one every day."
    );
    assert_eq!(other.portable_history(), vec![record.clone()]);
    assert!(other.auto_tune_history().is_empty());
    assert_eq!(custom(&other).len(), 2);
    assert!(same_settings(&custom(&other)[0], &balanced.profile));
    assert!(same_settings(&custom(&other)[1], &efficiency.profile));
    assert_eq!(custom(&other)[0].description, custom(&core)[0].description);

    // Deleting removes it from history without touching saved custom profiles.
    core.delete_auto_tune_record(&record.id).unwrap();
    assert!(core.auto_tune_history().is_empty());
    assert_eq!(custom(&core).len(), 2);

    // An unarchived finished run can be saved manually to Past runs.
    assert!(core.archive_current_auto_tune().is_err());
    core.set_tune_state(AutoTuneState::Finished {
        result: AutoTuneDecision::Recommend {
            stock: Score::new(564.0, 298.0),
            results: vec![balanced],
        },
    });
    assert_eq!(
        core.archive_current_auto_tune().unwrap(),
        "Saved run to Past runs"
    );
    assert_eq!(core.auto_tune_history().len(), 1);
}

#[test]
fn adaptive_copy_preserves_favorites_and_daily_until_explicit_adoption() {
    use millivolt_shared::{ApplyMode, PresetId, adaptive};
    let (core, dir) = temp_core("focus");
    core.capture_reference_curve(GpuSelector::Index(0)).unwrap();
    let device = core.tune_device().unwrap();
    assert_eq!(device.memory_limit, Some(1500));
    let reference = device.reference;
    let preset = PresetId::new("rtx50-gddr7-power-2-moderate").unwrap();
    let original = core
        .resolve_profile(&ProfileId::new(preset.as_str()).unwrap())
        .unwrap();
    core.toggle_favorite(&original.id).unwrap();
    core.apply_profile(original.clone(), ApplyMode::Daily)
        .unwrap();
    let (mv, mhz) = adaptive::preset_target(&reference, &preset).unwrap();
    let mut p = profile("focus", "Focus", mv, mhz);
    p.curve = adaptive::request(&reference, mv, mhz).unwrap();
    core.save_custom_profile(p.clone()).unwrap();
    core.toggle_favorite(&p.id).unwrap();
    assert_eq!(core.resolve_profile(&original.id), Some(original.clone()));
    assert_eq!(
        core.snapshot().service_state.unwrap().daily_profile,
        Some(original.clone())
    );
    let state = core.apply_profile(p.clone(), ApplyMode::Session).unwrap();
    assert_eq!(state.daily_profile, Some(original));
    assert_eq!(state.session_profile, Some(p.clone()));
    assert_eq!(
        core.snapshot().tuner_status.unwrap().tuning.curve,
        adaptive::generate(&reference, &p).unwrap().curve
    );
    let before = favorites(&core);
    let path = dir.join("focus.json");
    core.export_profiles(&path).unwrap();
    let (other, _dir) = temp_core("focus-import");
    other.import_profiles(&path).unwrap();
    assert_eq!(favorites(&other), before);
    assert_eq!(custom(&other), vec![p.clone()]);
    assert_eq!(
        core.apply_profile(p.clone(), ApplyMode::Daily)
            .unwrap()
            .daily_profile,
        Some(p)
    );
}
#[test]
fn import_preview_lists_the_profiles_it_would_add() {
    let (from, dir) = temp_core("incoming-from");
    from.save_custom_profile(profile("same", "Same", 900, 2800))
        .unwrap();
    from.save_custom_profile(profile("named", "Daily", 925, 2850))
        .unwrap();
    from.save_custom_profile(profile("quiet", "Quiet", 875, 2700))
        .unwrap();
    from.toggle_favorite(&ProfileId::new("quiet").unwrap())
        .unwrap();
    let path = dir.join("incoming.json");
    from.export_profiles(&path).unwrap();
    let (to, _dir) = temp_core("incoming-to");
    to.save_custom_profile(profile("same", "Same", 900, 2800))
        .unwrap();
    to.save_custom_profile(profile("mine", "Daily", 950, 2900))
        .unwrap();
    let preview = to.preview_import(&path).unwrap();
    let incoming: Vec<_> = preview
        .incoming
        .iter()
        .map(|p| (p.profile.name.as_str(), p.renamed, p.favorite))
        .collect();
    assert_eq!(
        incoming,
        vec![("Daily (imported)", true, false), ("Quiet", false, true)]
    );
    // No service in tests, so the card checks wait.
    assert_eq!(
        preview.notes,
        "1 profile is already saved, so it is skipped. Card checks wait until the service is \
         connected."
    );
    assert_eq!(custom(&to).len(), 2, "a preview saves nothing");
}
#[test]
fn reimporting_an_own_export_has_nothing_to_confirm() {
    let (core, dir) = temp_core("reimport-own");
    core.save_custom_profile(profile("own-a", "A", 900, 2800))
        .unwrap();
    core.save_custom_profile(profile("own-b", "B", 925, 2850))
        .unwrap();
    let path = dir.join("own.json");
    core.export_profiles(&path).unwrap();
    let preview = core.preview_import(&path).unwrap();
    assert!(!preview.changes, "{}", preview.summary);
    assert_eq!(
        preview.summary,
        "Nothing new to import: 2 profiles in this file are already saved."
    );
}
#[test]
fn import_preview_is_immutable_and_revisions_are_remapped_without_authority() {
    let (from, dir) = temp_core("m9-from");
    let first = profile("family", "First", 900, 2800);
    let next = profile("family", "Next", 925, 2800);
    from.save_custom_profile(first.clone()).unwrap();
    from.save_custom_profile(next.clone()).unwrap();
    let diff = from.compare_revisions(&next.id, 0, 1).unwrap();
    assert!(diff.core_changed && !diff.memory_changed);
    let path = dir.join("m9.json");
    from.export_profiles(&path).unwrap();
    let (to, _dir) = temp_core("m9-to");
    to.save_custom_profile(profile("family", "Existing", 875, 2700))
        .unwrap();
    let preview = to.preview_import(&path).unwrap();
    assert!(preview.changes);
    assert!(preview.summary.starts_with("Adds 1 profile."));
    assert!(
        preview
            .summary
            .contains("Your saved profiles stay as they are.")
    );
    assert_eq!(custom(&to).len(), 1);
    fs::write(&path, "changed").unwrap();
    to.confirm_import(preview).unwrap();
    let local = custom(&to)[1].clone();
    assert_ne!(local.id, next.id);
    let history = to.profile_history(&local.id);
    assert_eq!(history.len(), 2);
    assert!(same_settings(&history[0], &first));
    assert!(same_settings(&history[1], &next));
    assert!(
        to.apply_profile(local, millivolt_shared::ApplyMode::Daily)
            .is_err()
    );
    assert!(to.check_imported(&first, true).is_err());
    let before = to.snapshot().service_state;
    to.restore_revision_copy(&history[0]).unwrap();
    let copy = custom(&to).pop().unwrap();
    assert_ne!(copy.id, history[0].id);
    assert!(same_settings(&copy, &history[0]));
    assert!(to.check_imported(&copy, true).is_err());
    assert_eq!(before, to.snapshot().service_state);
    assert_eq!(to.paths.load_settings().profile_revisions.len(), 1);
}

#[test]
fn duplicate_ids_and_invalid_history_never_enter_a_backup() {
    let p = profile("id", "Name", 900, 2800);
    let mut f = file(vec![p.clone(), p.clone()], vec![]);
    assert!(parse(&serde_json::to_vec(&f).unwrap()).is_err());
    f.profiles.pop();
    f.revisions.push(profile("other", "Orphan", 900, 2800));
    assert!(parse(&serde_json::to_vec(&f).unwrap()).is_err());
}
fn passed_stress(core: &AppCore, p: &TuningProfile, id: &str, driver: &str) {
    let mut context = super::super::bench::measurement_context(true);
    context.driver = Some(driver.into());
    core.bench
        .store
        .save_stress(&millivolt_shared::StressRecord {
            app_version: None,
            context: Some(context),
            workload_revision: Some(2),
            schema_version: millivolt_shared::BENCH_SCHEMA_VERSION,
            id: id.into(),
            created_unix_s: 1,
            finished_unix_s: Some(601),
            profile: p.clone(),
            minutes: 10,
            scene: millivolt_shared::WorkloadScene::ColdCurrent,
            status: millivolt_shared::StressStatus::Passed,
            elapsed_s: 600,
            checks_passed: 120,
            gpu_name: None,
            workload_adapter: None,
            minutes_log: vec![],
            prior: millivolt_shared::PriorTuning::Stock,
            boot_time_unix_s: 0,
            started_unix_s: 1,
            prior_revision: None,
            last_owned_revision: None,
            ownership_lost: false,
            restore_status: millivolt_shared::RestoreStatus::None,
            baseline_driver_reset_unix_s: None,
        })
        .unwrap();
}

#[test]
fn an_export_carries_stress_passes_that_unlock_the_same_card_on_any_driver() {
    let (from, dir) = temp_core("card-pass-from");
    let tested = profile("tested", "Tested", 900, 2800);
    let untested = profile("untested", "Untested", 925, 2800);
    from.save_custom_profile(tested.clone()).unwrap();
    from.save_custom_profile(untested.clone()).unwrap();
    passed_stress(&from, &tested, "stress-1", "an older driver");
    let path = dir.join("card-pass.json");
    from.export_profiles(&path).unwrap();
    let raw = fs::read(&path).unwrap();
    let file = parse(&raw).unwrap();
    assert_eq!(file.passes.len(), 1);
    let salt = file.card_salt.clone().unwrap();
    assert_eq!(salt.len(), SALT_HEX_LEN);
    // The file never holds the card's own identity.
    assert_eq!(file.passes[0].card, card_key(&salt, ""));

    // The same card after a reinstall: no Stock curve and no local stress tests yet.
    let (to, _dir) = temp_core("card-pass-to");
    to.refresh_service_state(false);
    let preview = to.preview_import(&path).unwrap();
    assert!(
        preview
            .summary
            .contains("1 profile passed a full stress test on this card, so it is ready")
    );
    to.confirm_import(preview).unwrap();
    let saved = custom(&to);
    let tested_here = saved.iter().find(|p| p.name == "Tested").unwrap();
    let untested_here = saved.iter().find(|p| p.name == "Untested").unwrap();
    to.apply_profile(tested_here.clone(), millivolt_shared::ApplyMode::Daily)
        .unwrap();
    assert_eq!(
        to.check_imported(untested_here, false).unwrap_err(),
        NEEDS_REFERENCE
    );

    failed_stress(&to, tested_here, "stress-later", 5000);
    assert_eq!(
        to.check_imported(tested_here, true).unwrap_err(),
        NEEDS_STRESS_PASS
    );
    assert!(to.check_imported(tested_here, false).is_ok());

    // Another card: the pass doesn't match, so both stay imported.
    let mut other = parse(&raw).unwrap();
    other.passes[0].card = card_key(&salt, "another card");
    let other_path = dir.join("other-card.json");
    write_profile_file(other, &other_path).unwrap();
    let (third, _dir) = temp_core("card-pass-other");
    third.refresh_service_state(false);
    third.import_profiles(&other_path).unwrap();
    let tested_there = custom(&third)
        .into_iter()
        .find(|p| p.name == "Tested")
        .unwrap();
    assert!(third.check_imported(&tested_there, false).is_err());

    // Importing the original file again unlocks the profile saved from the other one.
    third.import_profiles(&path).unwrap();
    third.check_imported(&tested_there, true).unwrap();
}

#[test]
fn one_profile_exports_alone_with_its_history_and_pass() {
    let (from, dir) = temp_core("one-profile-from");
    let first = profile("tested", "Tested: v1/2?", 900, 2800);
    let mut next = first.clone();
    next.curve = CurveSpec::Custom {
        max_mv: 905,
        mhz_at_max: Some(2800),
    };
    from.save_custom_profile(first).unwrap();
    from.save_custom_profile(next.clone()).unwrap();
    from.save_custom_profile(profile("other", "Other", 925, 2800))
        .unwrap();
    from.toggle_favorite(&next.id).unwrap();
    passed_stress(&from, &next, "stress-1", "driver");
    let suggested = from.default_profile_export_path(&next);
    assert_eq!(
        suggested.file_name().unwrap(),
        "millivolt-profile-Tested- v1-2-.json"
    );
    let path = dir.join("one.json");
    assert_eq!(
        from.export_profile(&next.id, &path).unwrap(),
        "Exported Tested: v1/2?"
    );
    let file = parse(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(file.profiles, vec![next.clone()]);
    assert_eq!(file.revisions.len(), 1);
    assert!(file.favorites.is_empty() && file.runs.is_empty());
    assert_eq!(file.passes.len(), 1);

    let (to, _dir) = temp_core("one-profile-to");
    to.refresh_service_state(false);
    to.import_profiles(&path).unwrap();
    let here = custom(&to);
    assert_eq!(here.len(), 1);
    to.check_imported(&here[0], true).unwrap();
    assert!(
        from.export_profile(&ProfileId::new("gone").unwrap(), &path)
            .is_err()
    );
}

#[test]
fn a_local_pass_with_an_earlier_driver_still_unlocks_imported_settings() {
    let (core, dir) = temp_core("local-pass-driver");
    core.capture_reference_curve(GpuSelector::Index(0)).unwrap();
    let p = profile("imported", "Imported", 900, 2800);
    let path = dir.join("imported.json");
    write_profile_file(file(vec![p.clone()], vec![]), &path).unwrap();
    core.import_profiles(&path).unwrap();
    assert_eq!(
        core.check_imported(&p, true).unwrap_err(),
        NEEDS_STRESS_PASS
    );
    passed_stress(&core, &p, "stress-1", "an older driver");
    core.check_imported(&p, true).unwrap();
}

#[test]
fn imported_settings_on_a_fresh_install_ask_for_the_stock_reference() {
    let (core, dir) = temp_core("fresh-ref");
    core.refresh_service_state(false);
    let p = profile("imported", "Imported", 900, 2800);
    let path = dir.join("imported.json");
    write_profile_file(file(vec![p.clone()], vec![]), &path).unwrap();
    core.import_profiles(&path).unwrap();
    let local = custom(&core).pop().unwrap();
    let err = core
        .apply_profile(local.clone(), millivolt_shared::ApplyMode::Session)
        .unwrap_err()
        .to_string();
    assert_eq!(err, format!("validation error: {NEEDS_REFERENCE}"));
    // Once the curve is saved, the check moves on to the profile itself.
    core.capture_reference_curve(GpuSelector::Index(0)).unwrap();
    core.refresh_service_state(false);
    assert!(core.check_imported(&local, false).is_ok());
}

#[test]
fn only_a_complete_pass_on_this_card_unlocks_imported_settings() {
    let (core, dir) = temp_core("m9-pass");
    core.capture_reference_curve(GpuSelector::Index(0)).unwrap();
    let p = profile("imported", "Imported", 900, 2800);
    let path = dir.join("imported.json");
    write_profile_file(file(vec![p.clone()], vec![]), &path).unwrap();
    core.import_profiles(&path).unwrap();
    assert!(core.check_imported(&p, true).is_err());
    let mut record = millivolt_shared::StressRecord {
        app_version: None,
        context: core.tune_device().unwrap().context,
        workload_revision: Some(2),
        schema_version: millivolt_shared::BENCH_SCHEMA_VERSION,
        id: "stress-123".into(),
        created_unix_s: 1,
        finished_unix_s: Some(601),
        profile: p.clone(),
        minutes: 10,
        scene: millivolt_shared::WorkloadScene::ColdCurrent,
        status: millivolt_shared::StressStatus::Passed,
        elapsed_s: 600,
        checks_passed: 1,
        gpu_name: None,
        workload_adapter: None,
        minutes_log: vec![],
        prior: millivolt_shared::PriorTuning::Stock,
        boot_time_unix_s: 0,
        started_unix_s: 1,
        prior_revision: None,
        last_owned_revision: None,
        ownership_lost: false,
        restore_status: millivolt_shared::RestoreStatus::None,
        baseline_driver_reset_unix_s: None,
    };
    core.bench.store.save_stress(&record).unwrap();
    assert!(core.check_imported(&p, true).is_err());
    record.checks_passed = 110;
    core.bench.store.save_stress(&record).unwrap();
    core.check_imported(&p, true).unwrap();
    let mut later = record.clone();
    later.id = "stress-124".into();
    later.created_unix_s += 700;
    later.status = millivolt_shared::StressStatus::Stopped;
    core.bench.store.save_stress(&later).unwrap();
    core.check_imported(&p, true).unwrap();
    later.status = millivolt_shared::StressStatus::Failed {
        reason: millivolt_shared::StressFailure::DriverReset,
        detail: None,
    };
    core.bench.store.save_stress(&later).unwrap();
    assert!(core.check_imported(&p, true).is_err());
    record.context.as_mut().unwrap().driver = Some("previous".into());
    core.bench.store.save_stress(&record).unwrap();
    assert!(core.check_imported(&p, true).is_err());
}

#[test]
fn a_settings_backup_restores_preferences_but_never_protection_or_tuning_state() {
    use millivolt_shared::{AppTheme, ApplyMode, CollectionView, OverlayShortcut};
    let (from, dir) = temp_core("backup-from");
    from.save_custom_profile(profile("uv-900", "UV 900", 900, 2800))
        .unwrap();
    {
        let mut g = from.state.write().unwrap();
        g.settings.theme = AppTheme::Light;
        g.settings.accent = millivolt_shared::AppAccent::Lavender;
        g.settings.overlay_shortcut = OverlayShortcut::default();
        g.settings.profiles_view = CollectionView::List;
        g.settings.ignored_game_exes = vec!["launcher.exe".into()];
        g.settings.ws_apply_mode = ApplyMode::Daily;
        g.settings.tuning_only = true;
        g.settings.imported_settings = vec!["secret-verification".into()];
        g.settings.known_driver = Some("621.47".into());
        *g.settings.hotkeys.binding_mut(HotkeyAction::ResetToStock) =
            Some("Ctrl+Shift+Alt+S".into());
    }
    let mut custom_layout = from.snapshot().active_layout;
    custom_layout.preset_id = "mine".into();
    custom_layout.name = "Mine".into();
    from.update_overlay_layout(custom_layout.clone()).unwrap();
    let path = dir.join("millivolt-backup.json");
    let written = from.export_settings_backup(&path).unwrap();
    assert!(written.ends_with("and your preferences"), "{written}");
    let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let prefs = &json["preferences"];
    assert!(prefs.get("layouts").is_none());
    assert_eq!(prefs["layouts_v2"][0]["preset_id"], "mine");
    let text = fs::read_to_string(&path).unwrap();
    for absent in [
        "ws_apply_mode",
        "tuning_only",
        "secret-verification",
        "known_driver",
        "auto_apply",
    ] {
        assert!(!text.contains(absent), "{absent} must stay out of a backup");
    }

    let (to, _dir) = temp_core("backup-to");
    *to.state
        .write()
        .unwrap()
        .settings
        .hotkeys
        .binding_mut(HotkeyAction::ResetToStock) = Some("Ctrl+Alt+R".into());
    let preview = to.preview_import(&path).unwrap();
    assert!(
        preview
            .summary
            .contains("Restores the light or dark mode preference"),
        "{}",
        preview.summary
    );
    assert!(
        preview.summary.contains("1 overlay layout"),
        "{}",
        preview.summary
    );
    assert!(
        preview.summary.contains("no GPU settings are applied"),
        "{}",
        preview.summary
    );
    let before = to.snapshot().service_state;
    to.confirm_import(preview).unwrap();
    let s = to.snapshot();
    assert_eq!(s.settings.theme, AppTheme::Light);
    assert_eq!(s.settings.accent, millivolt_shared::AppAccent::Lavender);
    assert_eq!(s.settings.profiles_view, CollectionView::List);
    assert_eq!(
        s.settings.ignored_game_exes,
        vec!["launcher.exe".to_string()]
    );
    assert_eq!(
        s.settings
            .hotkeys
            .binding(HotkeyAction::ResetToStock)
            .map(String::as_str),
        Some("Ctrl+Alt+R")
    );
    assert!(s.layouts.iter().any(|l| l.preset_id == "mine"));
    assert_eq!(custom(&to).len(), 1);
    // Protective and machine state is untouched.
    assert_eq!(s.settings.ws_apply_mode, ApplyMode::Session);
    assert!(!s.settings.tuning_only);
    assert_eq!(s.settings.known_driver, None);
    assert_eq!(
        s.service_state, before,
        "restoring applies nothing to the GPU"
    );
    let imported = &s.settings.imported_settings;
    assert!(!imported.contains(&"secret-verification".to_string()));
    assert_eq!(
        imported.len(),
        1,
        "the restored profile still needs a local check"
    );
}

#[test]
fn a_backup_from_before_v1_4_brings_its_layouts_up_to_date() {
    let (core, _dir) = temp_core("backup-old-layouts");
    let mut mine = core.snapshot().active_layout;
    mine.preset_id = "mine".into();
    mine.margin_x = 40;
    let prefs = Preferences::from_settings(&core.snapshot().settings, std::slice::from_ref(&mine));
    let mut old = serde_json::to_value(&prefs).unwrap();
    old.as_object_mut().unwrap().remove("accent");
    old["layouts"] = old["layouts_v2"].take();
    old.as_object_mut().unwrap().remove("layouts_v2");
    let layout = &mut old["layouts"][0];
    layout["schema_version"] = 1.into();
    layout["opacity"] = 0.88.into();
    layout["sections"]
        .as_object_mut()
        .unwrap()
        .remove("usage_bars");
    layout["sections"]["frametime_graph"]["width_dip"] = 234.into();
    layout["sections"]["frametime_graph"]["height_dip"] = 34.into();

    let read: Preferences = serde_json::from_value(old.clone()).unwrap();
    assert!(read.valid());
    assert_eq!(read.layouts, [mine]);
    assert_eq!(read.accent, millivolt_shared::AppAccent::Jade);

    // One from a newer version is refused, like before.
    old["layouts"][0]["schema_version"] = 99.into();
    assert!(serde_json::from_value::<Preferences>(old).is_err());
}

#[test]
fn a_backup_never_replaces_a_customized_overlay_layout() {
    let (core, _dir) = temp_core("backup-layouts");
    let mut local = core.snapshot().active_layout;
    local.name = "Mine".into();
    local.margin_x += 7;
    let mut incoming = local.clone();
    incoming.margin_x += 5;
    let fresh = local.preset_id.clone();
    let mut new_one = local.clone();
    new_one.preset_id = "brand-new".into();
    let prefs = Preferences {
        theme: millivolt_shared::AppTheme::default(),
        accent: Default::default(),
        hotkeys: HotkeyConfig::default(),
        overlay_shortcut: OverlayShortcut::default(),
        ignored_game_exes: vec!["C:\\bad\\path.exe".into(), "ok.exe".into()],
        layouts: vec![incoming, new_one],
        profiles_view: CollectionView::Cards,
        results_view: CollectionView::Cards,
    };
    let mut settings = AppSettings::default();
    let report = restore_preferences(&mut settings, &[local], &prefs);
    assert!(report.layouts.iter().all(|l| l.preset_id != fresh));
    assert_eq!(report.layouts.len(), 1);
    assert_eq!(report.games_added, 1, "an invalid name is skipped");
}

#[test]
fn profile_history_and_imported_runs_stay_bounded() {
    let (core, _dir) = temp_core("bounded-history");
    for step in 0..(MAX_REVISIONS_PER_PROFILE as u32 + 5) {
        core.save_custom_profile(profile("edited", "Edited", 800 + step, 2700))
            .unwrap();
    }
    let history = core.profile_history(&ProfileId::new("edited").unwrap());
    // The newest earlier versions are kept, plus the current one.
    assert_eq!(history.len(), MAX_REVISIONS_PER_PROFILE + 1);
    assert!(same_settings(&history[0], &profile("e", "E", 804, 2700)));
    assert!(same_settings(
        history.last().unwrap(),
        &profile("e", "E", 824, 2700)
    ));

    let mut settings = AppSettings {
        profile_revisions: (0..MAX_PROFILES + 40)
            .map(|i| profile(&format!("p{}", i % 60), "P", 800 + i as u32 % 200, 2700))
            .collect(),
        portable_runs: (0..MAX_PROFILES + 7)
            .rev()
            .map(|t| serde_json::json!({"created_unix_s": t}))
            .collect(),
        ..Default::default()
    };
    bound_history(&mut settings);
    assert!(settings.profile_revisions.len() <= MAX_PROFILES);
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for rev in &settings.profile_revisions {
        *counts.entry(rev.id.as_str()).or_default() += 1;
    }
    assert!(counts.values().all(|&n| n <= MAX_REVISIONS_PER_PROFILE));
    assert_eq!(settings.portable_runs.len(), MAX_PROFILES);
    assert_eq!(
        settings.portable_runs[0]["created_unix_s"],
        serde_json::Value::from(7)
    );
}

#[test]
fn import_preview_says_in_plain_words_what_is_added_and_skipped() {
    let report = |added, renamed, already_saved, out_of_bounds| ImportReport {
        added,
        renamed,
        already_saved,
        out_of_bounds,
        ..ImportReport::default()
    };
    assert_eq!(
        report(0, 0, 3, 0).preview(false),
        "Nothing new to import: 3 profiles in this file are already saved."
    );
    assert_eq!(
        report(0, 0, 1, 0).preview(false),
        "Nothing new to import: 1 profile in this file is already saved."
    );
    assert_eq!(
        report(2, 1, 1, 1).preview(false),
        "Adds 2 profiles. 1 profile is already saved, so it is skipped. 1 profile gets \
         \"(imported)\" after the name, because you already use that name. 1 profile is \
         skipped because its settings don't fit this card. Your saved profiles stay as \
         they are."
    );
}

#[test]
fn restored_copy_name_preserves_normal_names_and_respects_utf8_limit() {
    assert_eq!(
        restored_copy_name("Auto-tuned 3 (Performance)", "restored"),
        "Auto-tuned 3 (Performance) (restored)"
    );
    let long = "é".repeat(80); // 160 UTF-8 bytes
    let named = restored_copy_name(&long, "restored-2");
    assert!(named.len() <= 128);
    assert!(named.ends_with(" (restored-2)"));
}

fn failed_stress(core: &AppCore, p: &TuningProfile, id: &str, created_unix_s: u64) {
    passed_stress(core, p, id, "a driver");
    let mut record = core.bench.store.load_stress(id).unwrap();
    record.created_unix_s = created_unix_s;
    record.status = StressStatus::Failed {
        reason: millivolt_shared::StressFailure::DriverReset,
        detail: None,
    };
    core.bench.store.save_stress(&record).unwrap();
}

#[test]
fn an_imported_pass_is_kept_for_the_next_export() {
    let (first, dir) = temp_core("pass-kept-1");
    let tested = profile("tested", "Tested", 900, 2800);
    first.save_custom_profile(tested.clone()).unwrap();
    passed_stress(&first, &tested, "stress-1", "a driver");
    let one = dir.join("one.json");
    first.export_profiles(&one).unwrap();
    let written = parse(&fs::read(&one).unwrap()).unwrap();
    assert_eq!(written.passes[0].passed_unix_s, 1);

    // A reinstall, a new export without another test, and a second reinstall.
    let (second, dir) = temp_core("pass-kept-2");
    second.refresh_service_state(false);
    second.import_profiles(&one).unwrap();
    let evidence = |core: &AppCore| {
        stress_evidence(
            &core.stress_results(),
            &core.snapshot().settings.imported_passes,
            &tested,
            "",
        )
    };
    let imported = Some(StressEvidence {
        passed: true,
        at_unix_s: 1,
        imported: true,
    });
    assert_eq!(evidence(&second), imported);
    assert_eq!(
        second.paths().load_settings().imported_passes.len(),
        1,
        "it survives a restart"
    );
    assert!(!second.preview_import(&one).unwrap().changes);
    let two = dir.join("two.json");
    second.export_profiles(&two).unwrap();
    let raw = fs::read_to_string(&two).unwrap();
    assert!(!raw.contains("gpu_hash") && !raw.contains("imported_passes"));

    let (third, _dir) = temp_core("pass-kept-3");
    third.refresh_service_state(false);
    third.import_profiles(&two).unwrap();
    assert_eq!(evidence(&third), imported);
    third
        .apply_profile(custom(&third).remove(0), millivolt_shared::ApplyMode::Daily)
        .unwrap();
}

#[test]
fn a_newer_failure_here_beats_an_older_exported_pass() {
    let (core, dir) = temp_core("pass-then-failure");
    core.capture_reference_curve(GpuSelector::Index(0)).unwrap();
    let tested = profile("tested", "Tested", 900, 2800);
    core.save_custom_profile(tested.clone()).unwrap();
    passed_stress(&core, &tested, "stress-1", "a driver");
    let path = dir.join("one.json");
    core.export_profiles(&path).unwrap();
    failed_stress(&core, &tested, "stress-2", 5000);
    core.delete_custom_profile(&tested.id).unwrap();

    let preview = core.preview_import(&path).unwrap();
    assert!(!preview.summary.contains("ready"), "{}", preview.summary);
    core.confirm_import(preview).unwrap();
    let back = custom(&core).remove(0);
    assert_eq!(
        core.check_imported(&back, true).unwrap_err(),
        NEEDS_STRESS_PASS
    );

    // The same file without dates (v1.2.1 to v1.2.3) loses to the failure too.
    let mut undated = parse(&fs::read(&path).unwrap()).unwrap();
    undated.passes[0].passed_unix_s = 0;
    assert!(core.passed_on_this_card(&undated).is_empty());
    // A date in the future can't outrank failures from now on.
    undated.passes[0].passed_unix_s = u64::MAX;
    let kept = core.passed_on_this_card(&undated);
    let pass = kept.values().next().unwrap().as_ref().unwrap();
    assert!(pass.passed_unix_s < u64::MAX);
}

#[test]
fn adaptive_profiles_are_rebuilt_after_another_capture() {
    use millivolt_shared::{ApplyMode, adaptive};
    let gpu = GpuSelector::Index(0);
    let (from, dir) = temp_core("adaptive-from");
    from.capture_reference_curve(gpu).unwrap();
    let reference = from.tune_device().unwrap().reference;
    let preset = millivolt_shared::PresetId::new("rtx50-gddr7-power-2-moderate").unwrap();
    let (mv, mhz) = adaptive::preset_target(&reference, &preset).unwrap();
    // The curve the profile was made from: one unrelated bin read 1 MHz lower.
    let mut earlier = reference.clone();
    let last = earlier.curve.len() - 1;
    earlier.curve[last].mhz -= 1;
    let mut old = profile("focus", "Focus", mv, mhz);
    old.curve = adaptive::request(&earlier, mv, mhz).unwrap();
    from.save_custom_profile(old.clone()).unwrap();
    passed_stress(&from, &old, "stress-1", "a driver");
    let path = dir.join("focus.json");
    from.export_profiles(&path).unwrap();

    // No Stock curve yet: imported, but never called ready.
    let (to, _dir) = temp_core("adaptive-to");
    to.refresh_service_state(false);
    let preview = to.preview_import(&path).unwrap();
    assert!(!preview.summary.contains("ready"), "{}", preview.summary);
    assert!(preview.summary.contains("Capture"), "{}", preview.summary);
    to.confirm_import(preview).unwrap();
    let saved = custom(&to).remove(0);
    assert_eq!(
        to.check_imported(&saved, true).unwrap_err(),
        ADAPTIVE_NEEDS_REFERENCE
    );

    // After a capture that differs, it says what to do instead of failing in the service.
    to.capture_reference_curve(gpu).unwrap();
    let error = to
        .apply_profile(saved.clone(), ApplyMode::Session)
        .unwrap_err();
    assert!(error.to_string().contains("Choose Rebuild"), "{error}");
    to.rebuild_profile(&saved.id).unwrap();
    let rebuilt = custom(&to).remove(0);
    assert_eq!(rebuilt.id, saved.id);
    assert!(adaptive::made_from(&reference, &rebuilt));
    assert_eq!(to.profile_history(&saved.id), [saved, rebuilt.clone()]);
    // The earlier pass doesn't count for the new settings.
    let s = to.snapshot().settings;
    assert_eq!(
        stress_evidence(&to.stress_results(), &s.imported_passes, &rebuilt, ""),
        None
    );
    to.apply_profile(rebuilt, ApplyMode::Session).unwrap();

    // With a Stock curve already saved, the import keeps the profile and offers the rebuild.
    let (other, _dir) = temp_core("adaptive-other");
    other.capture_reference_curve(gpu).unwrap();
    let preview = other.preview_import(&path).unwrap();
    assert_eq!(preview.incoming.len(), 1);
    assert!(preview.summary.contains("Rebuild"), "{}", preview.summary);
    assert!(!preview.summary.contains("ready"), "{}", preview.summary);
}

#[test]
fn rebuilding_an_untested_import_keeps_it_held_back() {
    use millivolt_shared::adaptive;
    let (core, _dir) = temp_core("adaptive-gated");
    core.capture_reference_curve(GpuSelector::Index(0)).unwrap();
    let reference = core.tune_device().unwrap().reference;
    let preset = millivolt_shared::PresetId::new("rtx50-gddr7-power-2-moderate").unwrap();
    let (mv, mhz) = adaptive::preset_target(&reference, &preset).unwrap();
    let mut earlier = reference.clone();
    let last = earlier.curve.len() - 1;
    earlier.curve[last].mhz -= 1;
    let mut old = profile("focus", "Focus", mv, mhz);
    old.curve = adaptive::request(&earlier, mv, mhz).unwrap();
    core.save_custom_profile(old.clone()).unwrap();
    core.state
        .write()
        .unwrap()
        .settings
        .imported_settings
        .push(millivolt_shared::tuning_fingerprint(&old));
    core.rebuild_profile(&old.id).unwrap();
    assert_eq!(
        core.check_imported(&custom(&core)[0], true).unwrap_err(),
        NEEDS_STRESS_PASS
    );
}

use super::*;
use crate::core::{AppCoreConfig, AutoTuneGoal};
use crate::service_bridge::MockServiceBridge;
use crate::storage::DesktopPaths;
use millivolt_bench_engine::auto_tune::Score;
use millivolt_shared::{CurveSpec, GpuSelector, MemorySpec};
use std::sync::Arc;

fn temp_core(tag: &str) -> (Arc<AppCore>, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "millivolt-profiles-test-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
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
        format: FORMAT.into(),
        version: VERSION,
        gpu: None,
        profiles,
        favorites: favorites
            .into_iter()
            .map(|f| f.map(|id| ProfileId::new(id).unwrap()))
            .collect(),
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

    let (to, _) = temp_core("import");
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
    );
    assert_eq!(
        report,
        ImportReport {
            added: 1,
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
        r#"{"format":"millivolt-profiles","version":2,"profiles":[]}"#,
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
    let (core, _) = temp_core("auto-tune-favorite");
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
    let (core, _) = temp_core("auto-tune-plain");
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
    let (other, _) = temp_core("auto-tune-archive-import");
    assert_eq!(
        other.import_profiles(&exported).unwrap(),
        "Imported 2 profiles. They were made on NVIDIA GeForce RTX 5070 Ti. \
         Run a stress test before you use one every day."
    );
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

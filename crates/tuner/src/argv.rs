//! Strictly typed `CurveSpec` / `MemorySpec` -> argv mapping.
//! No caller strings ever enter this command line.

use std::path::Path;

use millivolt_shared::{CurveSpec, GpuSelector, MemorySpec, TuningProfile};

fn gpu_index(gpu: GpuSelector) -> String {
    match gpu {
        GpuSelector::Index(i) => i.to_string(),
    }
}

fn push_memory_args(args: &mut Vec<String>, memory: MemorySpec) {
    match memory {
        MemorySpec::Stock => {}
        MemorySpec::OffsetMhz(delta) => {
            args.push("--mem-offset".into());
            args.push(delta.to_string());
        }
        MemorySpec::OffsetPct(pct) => {
            args.push("--mem-pct".into());
            // Round to 2 decimal places max so floats serialize cleanly.
            let formatted = format!("{pct:.2}");
            let trimmed = formatted
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string();
            args.push(trimmed);
        }
    }
}

/// Build argv for applying a non-stock [`TuningProfile`].
/// Always suppresses upstream persistence (`--no-persist`) and UAC auto-elevation (`--no-elevate`).
pub fn build_apply_args(profile: &TuningProfile, out_tuning_file: &Path) -> Option<Vec<String>> {
    let mut args = Vec::with_capacity(14);

    let effective_mem = match &profile.curve {
        CurveSpec::AdaptiveV1 { .. } => return None,
        CurveSpec::Stock => profile.memory,
        CurveSpec::Preset { preset_id } => {
            let def = preset_id.definition();
            args.push("--mv".into());
            args.push(def.max_mv.to_string());
            if let Some(mhz_pct) = def.mhz_pct {
                args.push("--mhz-pct".into());
                args.push(mhz_pct.to_string());
            }
            if let Some(peak_mv) = def.peak_mv {
                args.push("--peak-mv".into());
                args.push(peak_mv.to_string());
            }
            match profile.memory {
                MemorySpec::Stock => def.memory,
                explicit => explicit,
            }
        }
        CurveSpec::Custom { max_mv, mhz_at_max } => {
            args.push("--mv".into());
            args.push(max_mv.to_string());
            if let Some(mhz) = mhz_at_max {
                args.push("--mhz".into());
                args.push(mhz.to_string());
            }
            profile.memory
        }
    };

    push_memory_args(&mut args, effective_mem);

    args.push("--gpu".into());
    args.push(gpu_index(profile.gpu));
    args.push("--no-persist".into());
    args.push("--no-elevate".into());
    args.push("--out-tuning-file".into());
    args.push(out_tuning_file.to_string_lossy().into_owned());
    Some(args)
}

pub(crate) fn adaptive_args(gpu: GpuSelector, path: &Path) -> Vec<String> {
    vec![
        "--gpu".into(),
        gpu_index(gpu),
        "--no-persist".into(),
        "--no-elevate".into(),
        "--in-tuning-file".into(),
        path.to_string_lossy().into_owned(),
    ]
}

/// Build argv for read-only status + machine-readable `--out-tuning-file` JSON export.
pub fn build_status_args(gpu: GpuSelector, out_tuning_file: &Path) -> Vec<String> {
    vec![
        "status".into(),
        "--gpu".into(),
        gpu_index(gpu),
        "--out-tuning-file".into(),
        out_tuning_file.to_string_lossy().into_owned(),
    ]
}

/// Build argv for `clear --no-elevate` (reset GPU to stock).
pub fn build_clear_args(gpu: GpuSelector) -> Vec<String> {
    vec![
        "clear".into(),
        "--gpu".into(),
        gpu_index(gpu),
        "--no-elevate".into(),
    ]
}

/// Build argv for `set-reference-curve --no-elevate --out-curve-file <path>`.
pub fn build_capture_reference_args(gpu: GpuSelector, out_curve_file: &Path) -> Vec<String> {
    vec![
        "set-reference-curve".into(),
        "--gpu".into(),
        gpu_index(gpu),
        "--no-elevate".into(),
        "--out-curve-file".into(),
        out_curve_file.to_string_lossy().into_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{PresetId, ProfileId};

    #[test]
    fn custom_profile_maps_to_no_persist_no_elevate_without_display_name() {
        let profile = TuningProfile {
            id: ProfileId::new("daily-925").unwrap(),
            name: "--evil-flag; calc.exe".into(),
            description: "--persist".into(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 925,
                mhz_at_max: Some(2750),
            },
            memory: MemorySpec::OffsetMhz(1000),
        };
        let args = build_apply_args(
            &profile,
            Path::new(r"C:\ProgramData\Millivolt\state\out.json"),
        )
        .unwrap();
        assert!(args.contains(&"--no-persist".to_string()));
        assert!(args.contains(&"--no-elevate".to_string()));
        assert!(args.windows(2).any(|w| w == ["--mv", "925"]));
        assert!(args.windows(2).any(|w| w == ["--mhz", "2750"]));
        assert!(args.windows(2).any(|w| w == ["--mem-offset", "1000"]));
        assert!(args.windows(2).any(|w| w == ["--gpu", "0"]));
        assert!(!args.iter().any(|a| a.contains("calc.exe")));
        assert!(!args.iter().any(|a| a == "--persist"));
    }

    #[test]
    fn preset_profile_expands_typed_fields() {
        let profile = TuningProfile {
            id: ProfileId::new("rtx50-perf2").unwrap(),
            name: "RTX 50 Perf 2".into(),
            description: String::new(),
            gpu: GpuSelector::Index(1),
            curve: CurveSpec::Preset {
                preset_id: PresetId::new("rtx50-gddr7-perf-2-moderate").unwrap(),
            },
            memory: MemorySpec::Stock,
        };
        let args = build_apply_args(&profile, Path::new(r"C:\out.json")).unwrap();
        assert!(args.windows(2).any(|w| w == ["--mv", "1040"]));
        assert!(args.windows(2).any(|w| w == ["--mhz-pct", "3"]));
        assert!(args.windows(2).any(|w| w == ["--peak-mv", "1040"]));
        assert!(args.windows(2).any(|w| w == ["--mem-pct", "6"]));
        assert!(args.windows(2).any(|w| w == ["--gpu", "1"]));
        assert!(args.contains(&"--no-persist".to_string()));
        assert!(args.contains(&"--no-elevate".to_string()));
    }

    #[test]
    fn clear_and_reference_always_include_no_elevate() {
        let clear = build_clear_args(GpuSelector::Index(0));
        assert_eq!(clear, vec!["clear", "--gpu", "0", "--no-elevate"]);

        let capture =
            build_capture_reference_args(GpuSelector::Index(0), Path::new(r"C:\ref.json"));
        assert_eq!(
            capture,
            vec![
                "set-reference-curve",
                "--gpu",
                "0",
                "--no-elevate",
                "--out-curve-file",
                r"C:\ref.json"
            ]
        );
    }
}

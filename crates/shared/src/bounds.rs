//! Hardcoded sanity bounds enforced by `hw-service`.
//! Every constant cites its verified upstream source.

use crate::types::{
    AutoApplySettings, CurveSpec, GpuSelector, MemorySpec, ReferenceCurveDocument, TuningProfile,
    ValidationError,
};

/// Minimum allowed core cap voltage in millivolts.
/// Source: `_reference/simple-nvidia-undervolt/src/TuneRequest.cs:278` (`targetMv is < 400 or > 1200`).
pub const MIN_CAP_MV: u32 = 400;

/// Maximum allowed core cap voltage in millivolts.
/// Source: `_reference/simple-nvidia-undervolt/src/TuneRequest.cs:278` (`targetMv is < 400 or > 1200`).
pub const MAX_CAP_MV: u32 = 1200;

/// Minimum plausible resolved core clock in MHz.
/// Source: `_reference/simple-nvidia-undervolt/src/TuneRequest.cs:243` (`MinPlausibleCoreClockMhz = 200`).
pub const MIN_CORE_CLOCK_MHZ: u32 = 200;

/// Maximum plausible resolved core clock in MHz.
/// Source: `_reference/simple-nvidia-undervolt/src/TuneRequest.cs:245` (`MaxPlausibleCoreClockMhz = 4000`).
pub const MAX_CORE_CLOCK_MHZ: u32 = 4000;

/// Minimum allowed memory clock percentage offset (`--mem-pct`).
/// Source: `_reference/simple-nvidia-undervolt/src/TuneRequest.cs:253` (`baseMemMhz * 3 / 4`, -25%).
pub const MIN_MEM_OFFSET_PCT: f32 = -25.0;

/// Maximum allowed memory clock percentage offset (`--mem-pct`).
/// Source: `_reference/simple-nvidia-undervolt/src/TuneRequest.cs:253` (`baseMemMhz * 5 / 4`, +25%).
pub const MAX_MEM_OFFSET_PCT: f32 = 25.0;

/// Hard service ceiling for absolute memory MHz offsets (`--mem-offset`).
/// Source: Covers 25% of GDDR7 base clocks (e.g. RTX 5070 Ti `14001 MHz * 0.25 ≈ 3500 MHz`,
/// read live from the reference card's `status` output). Upstream additionally enforces ±25%
/// of the live card's base memory clock (`TuneRequest.cs:253`).
pub const MIN_MEM_OFFSET_MHZ: i32 = -3500;
pub const MAX_MEM_OFFSET_MHZ: i32 = 3500;

/// Allowed logon auto-apply delay range in seconds.
/// Settings → Startup offers 0–120 s (`logon_delay_s` bounded `0..=120`).
pub const MIN_LOGON_DELAY_S: u32 = 0;
pub const MAX_LOGON_DELAY_S: u32 = 120;

/// Conservative maximum GPU index accepted by `hw-service`.
/// Source: `_reference/simple-nvidia-undervolt/src/NvApi.cs:59` (`NVAPI_MAX_PHYSICAL_GPUS = 64`).
pub const MAX_GPU_INDEX: u32 = 15;

/// Validate GPU selector against hard service bounds.
pub fn validate_gpu_selector(gpu: GpuSelector) -> Result<(), ValidationError> {
    match gpu {
        GpuSelector::Index(idx) if idx <= MAX_GPU_INDEX => Ok(()),
        GpuSelector::Index(idx) => Err(ValidationError::GpuIndexOutOfBounds(idx, MAX_GPU_INDEX)),
    }
}

/// Validate auto-apply settings against hard service bounds.
pub fn validate_auto_apply(settings: &AutoApplySettings) -> Result<(), ValidationError> {
    if settings.logon_delay_s > MAX_LOGON_DELAY_S {
        return Err(ValidationError::LogonDelayOutOfBounds {
            value: settings.logon_delay_s,
            min: MIN_LOGON_DELAY_S,
            max: MAX_LOGON_DELAY_S,
        });
    }
    Ok(())
}

/// Validate a [`TuningProfile`] against hardcoded sanity bounds and, when available,
/// against the GPU's captured reference curve voltage anchor span (`TuneRequest.cs:291-301`).
pub fn validate_profile(
    profile: &TuningProfile,
    reference_curve: Option<&ReferenceCurveDocument>,
) -> Result<(), ValidationError> {
    if profile.name.trim().is_empty() || profile.name.len() > 128 {
        return Err(ValidationError::InvalidProfileName);
    }

    validate_gpu_selector(profile.gpu)?;

    let effective_mv = match &profile.curve {
        CurveSpec::AdaptiveV1 {
            max_mv, mhz_at_max, ..
        } => {
            crate::adaptive::validate_target(*max_mv, *mhz_at_max, profile.memory)?;
            if let Some(reference) = reference_curve {
                crate::adaptive::generate(reference, profile)?;
            }
            Some(*max_mv)
        }
        CurveSpec::Stock => None,
        CurveSpec::Preset { preset_id } => {
            let def = preset_id.definition();
            validate_memory(def.memory)?;
            Some(def.max_mv)
        }
        CurveSpec::Custom { max_mv, mhz_at_max } => {
            if *max_mv < MIN_CAP_MV || *max_mv > MAX_CAP_MV {
                return Err(ValidationError::VoltageOutOfBounds {
                    value: *max_mv,
                    min: MIN_CAP_MV,
                    max: MAX_CAP_MV,
                });
            }
            if let Some(mhz) = *mhz_at_max
                && !(MIN_CORE_CLOCK_MHZ..=MAX_CORE_CLOCK_MHZ).contains(&mhz)
            {
                return Err(ValidationError::CoreClockOutOfBounds {
                    value: mhz,
                    min: MIN_CORE_CLOCK_MHZ,
                    max: MAX_CORE_CLOCK_MHZ,
                });
            }
            Some(*max_mv)
        }
    };

    validate_memory(profile.memory)?;

    if let (Some(mv), Some(ref_curve)) = (effective_mv, reference_curve)
        && let Some((min_anchor, max_anchor)) = ref_curve.voltage_bounds_mv()
        && (mv < min_anchor || mv > max_anchor)
    {
        return Err(ValidationError::VoltageOutsideReferenceCurve {
            value: mv,
            min: min_anchor,
            max: max_anchor,
        });
    }

    Ok(())
}

pub(crate) fn validate_memory(memory: MemorySpec) -> Result<(), ValidationError> {
    match memory {
        MemorySpec::Stock => Ok(()),
        MemorySpec::OffsetMhz(mhz) => {
            if !(MIN_MEM_OFFSET_MHZ..=MAX_MEM_OFFSET_MHZ).contains(&mhz) {
                return Err(ValidationError::MemoryOffsetMhzOutOfBounds {
                    value: mhz,
                    min: MIN_MEM_OFFSET_MHZ,
                    max: MAX_MEM_OFFSET_MHZ,
                });
            }
            Ok(())
        }
        MemorySpec::OffsetPct(pct) => {
            if !pct.is_finite() || !(MIN_MEM_OFFSET_PCT..=MAX_MEM_OFFSET_PCT).contains(&pct) {
                return Err(ValidationError::MemoryOffsetPctOutOfBounds {
                    value: format!("{pct}"),
                    min: MIN_MEM_OFFSET_PCT as i32,
                    max: MAX_MEM_OFFSET_PCT as i32,
                });
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ProfileId, StockCurvePoint};

    fn custom_profile(mv: u32, mhz: Option<u32>, mem: MemorySpec) -> TuningProfile {
        TuningProfile {
            id: ProfileId::new("test-uv").unwrap(),
            name: "Test UV".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: mv,
                mhz_at_max: mhz,
            },
            memory: mem,
        }
    }

    #[test]
    fn accepts_valid_profile() {
        let p = custom_profile(925, Some(2750), MemorySpec::OffsetMhz(1000));
        assert!(validate_profile(&p, None).is_ok());
    }

    #[test]
    fn rejects_out_of_bounds_voltage_and_clock() {
        let low = custom_profile(399, None, MemorySpec::Stock);
        assert!(matches!(
            validate_profile(&low, None),
            Err(ValidationError::VoltageOutOfBounds { .. })
        ));

        let high = custom_profile(1201, None, MemorySpec::Stock);
        assert!(matches!(
            validate_profile(&high, None),
            Err(ValidationError::VoltageOutOfBounds { .. })
        ));

        let bad_clk = custom_profile(950, Some(4500), MemorySpec::Stock);
        assert!(matches!(
            validate_profile(&bad_clk, None),
            Err(ValidationError::CoreClockOutOfBounds { .. })
        ));
    }

    #[test]
    fn rejects_nan_and_out_of_bounds_memory() {
        let nan_mem = custom_profile(950, None, MemorySpec::OffsetPct(f32::NAN));
        assert!(matches!(
            validate_profile(&nan_mem, None),
            Err(ValidationError::MemoryOffsetPctOutOfBounds { .. })
        ));

        let big_pct = custom_profile(950, None, MemorySpec::OffsetPct(26.0));
        assert!(matches!(
            validate_profile(&big_pct, None),
            Err(ValidationError::MemoryOffsetPctOutOfBounds { .. })
        ));

        let big_mhz = custom_profile(950, None, MemorySpec::OffsetMhz(4000));
        assert!(matches!(
            validate_profile(&big_mhz, None),
            Err(ValidationError::MemoryOffsetMhzOutOfBounds { .. })
        ));
    }

    #[test]
    fn enforces_reference_curve_voltage_span() {
        let ref_curve = ReferenceCurveDocument {
            doc_type: Some("referenceCurve".into()),
            format_version: Some(1),
            app_version: None,
            saved_at: None,
            gpu_name: Some("RTX 5070 Ti".into()),
            gpu_pci_ids: None,
            temp_c: Some(32),
            curve: vec![
                StockCurvePoint { mv: 800, mhz: 1875 },
                StockCurvePoint {
                    mv: 1150,
                    mhz: 2900,
                },
            ],
        };

        let ok_p = custom_profile(925, None, MemorySpec::Stock);
        assert!(validate_profile(&ok_p, Some(&ref_curve)).is_ok());

        let too_low = custom_profile(750, None, MemorySpec::Stock);
        assert!(matches!(
            validate_profile(&too_low, Some(&ref_curve)),
            Err(ValidationError::VoltageOutsideReferenceCurve { .. })
        ));
    }
}

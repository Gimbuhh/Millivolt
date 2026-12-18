//! Adaptive V1 is immutable once shipped. New algorithms need a new profile variant.
use crate::{
    CurvePoint, CurveSpec, MAX_CAP_MV, MAX_CORE_CLOCK_MHZ, MIN_CAP_MV, MIN_CORE_CLOCK_MHZ,
    MemorySpec, ReferenceCurveDocument, TuningDocument, TuningProfile,
    ValidationError::{self, Adaptive},
};
use sha2::{Digest, Sha256};

fn fingerprint(r: &ReferenceCurveDocument) -> [u8; 32] {
    let mut hash = Sha256::new();
    for field in [&r.gpu_name, &r.gpu_pci_ids] {
        let text = field.as_deref().unwrap_or_default();
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text);
    }
    for p in &r.curve {
        hash.update(p.mv.to_le_bytes());
        hash.update(p.mhz.to_le_bytes());
    }
    hash.finalize().into()
}

/// Build an explicit request from a selected target. A preview is never a write authority.
pub fn request(
    r: &ReferenceCurveDocument,
    max_mv: u32,
    mhz_at_max: u32,
) -> Result<CurveSpec, ValidationError> {
    anchors(r, max_mv, mhz_at_max)?;
    Ok(CurveSpec::AdaptiveV1 {
        max_mv,
        mhz_at_max,
        reference_hash: fingerprint(r),
    })
}

pub(crate) fn validate_target(
    mv: u32,
    mhz: u32,
    memory: MemorySpec,
) -> Result<(), ValidationError> {
    if !(MIN_CAP_MV..=MAX_CAP_MV).contains(&mv)
        || !(MIN_CORE_CLOCK_MHZ..=MAX_CORE_CLOCK_MHZ).contains(&mhz)
    {
        return Err(Adaptive("target outside service bounds"));
    }
    if matches!(memory, MemorySpec::OffsetPct(_)) {
        return Err(Adaptive("use a memory offset in MHz"));
    }
    crate::bounds::validate_memory(memory)
}

// Return the last protected anchor and the cap. Never sort or repair a corrupt capture.
fn anchors(
    r: &ReferenceCurveDocument,
    mv: u32,
    mhz: u32,
) -> Result<(usize, usize), ValidationError> {
    validate_target(mv, mhz, MemorySpec::Stock)?;
    let c = &r.curve;
    if [&r.gpu_name, &r.gpu_pci_ids]
        .iter()
        .any(|v| v.as_deref().is_none_or(|s| s.trim().is_empty()))
        || !(16..=512).contains(&c.len())
        || c.iter()
            .any(|p| !(100..=MAX_CORE_CLOCK_MHZ).contains(&p.mhz) || !(100..=2000).contains(&p.mv))
        || c.windows(2)
            .any(|p| p[0].mv >= p[1].mv || p[0].mhz > p[1].mhz)
    {
        return Err(Adaptive("missing identity or malformed reference table"));
    }
    let peak = &c[c.len() - 1];
    if peak.mv - c[0].mv < 200 || peak.mv < 850 || peak.mhz < 1200 || peak.mhz == c[0].mhz {
        return Err(Adaptive("incomplete reference span"));
    }
    let cap = c
        .binary_search_by_key(&mv, |p| p.mv)
        .map_err(|_| Adaptive("unsupported voltage"))?;
    let stock = c[cap].mhz;
    // Conservative policy limits, not estimates of silicon stability.
    if cap + 1 == c.len()
        || mhz < stock
        || mhz - stock > 600.min(stock / 4)
        || c.binary_search_by_key(&mhz, |p| p.mhz).is_err()
    {
        return Err(Adaptive("unsupported or excessive target clock"));
    }
    let floor = c[0].mhz + (peak.mhz - c[0].mhz) * 2 / 5;
    let low = c.partition_point(|p| p.mhz <= floor) - 1;
    if cap < low + 5 || c[cap - 1].mhz >= stock {
        return Err(Adaptive("insufficient transition room"));
    }
    Ok((low, cap))
}

/// The reference must come from protected service storage when applying.
pub fn generate(
    r: &ReferenceCurveDocument,
    profile: &TuningProfile,
) -> Result<TuningDocument, ValidationError> {
    let CurveSpec::AdaptiveV1 {
        max_mv,
        mhz_at_max,
        reference_hash,
    } = profile.curve
    else {
        return Err(Adaptive("wrong profile type"));
    };
    validate_target(max_mv, mhz_at_max, profile.memory)?;
    let (low, cap) = anchors(r, max_mv, mhz_at_max)?;
    if reference_hash != fingerprint(r) {
        return Err(Adaptive("reference changed"));
    }
    let c = &r.curve;
    let span = u64::from(c[cap].mhz - c[low].mhz);
    let lift = u64::from(mhz_at_max - c[cap].mhz);
    let mut curve = Vec::with_capacity(c.len());
    let mut previous = 0;
    for (i, p) in c.iter().enumerate() {
        let clock = if i <= low {
            p.mhz
        } else if i >= cap {
            mhz_at_max
        } else {
            // Smoothstep in stock clock space. Round down to a measured bin.
            let x = u64::from(p.mhz - c[low].mhz);
            let want = p.mhz + (lift * x * x * (3 * span - 2 * x) / span.pow(3)) as u32;
            c[c.partition_point(|q| q.mhz <= want) - 1].mhz
        };
        let offset = clock as i32 - p.mhz as i32;
        if offset > previous + 120 || (i < cap && clock >= mhz_at_max) {
            return Err(Adaptive("excessive transition step"));
        }
        previous = offset;
        curve.push(CurvePoint {
            mv: p.mv,
            offset,
            mhz: Some(clock),
        });
    }
    if curve.iter().all(|p| p.offset == 0) {
        return Err(Adaptive("no effective change"));
    }
    Ok(TuningDocument {
        doc_type: Some("tuning".into()),
        format_version: Some(1),
        app_version: None,
        saved_at: None,
        gpu_name: r.gpu_name.clone(),
        gpu_pci_ids: r.gpu_pci_ids.clone(),
        curve,
        memory_offset: match profile.memory {
            MemorySpec::OffsetMhz(n) => n,
            _ => 0,
        },
    })
}

/// A new explicit target, independent of how the original preset is applied.
/// Stay within one nominal voltage step of the catalog cap and round down to a
/// captured clock bin. No extrapolation or automatic memory overclock.
pub fn preset_target(
    r: &ReferenceCurveDocument,
    id: &crate::PresetId,
) -> Result<(u32, u32), ValidationError> {
    use crate::PresetRiskTier::*;
    let def = id.definition();
    let pct = match def.risk {
        Low => 1,
        Moderate => 2,
        High => 3,
        VeryHigh => 4,
    };
    let mut caps: Vec<_> = r
        .curve
        .iter()
        .filter(|p| p.mv <= def.max_mv && def.max_mv - p.mv <= 25)
        .collect();
    caps.sort_by_key(|p| std::cmp::Reverse(p.mv));
    for cap in caps {
        let ceiling = cap.mhz.saturating_mul(100 + pct) / 100;
        for bin in r
            .curve
            .iter()
            .rev()
            .filter(|p| p.mhz >= cap.mhz && p.mhz <= ceiling)
        {
            let Ok(curve) = request(r, cap.mv, bin.mhz) else {
                continue;
            };
            let profile = TuningProfile {
                id: crate::ProfileId::new("adaptive-preview")?,
                gpu: Default::default(),
                name: "Adaptive preview".into(),
                description: String::new(),
                curve,
                memory: MemorySpec::Stock,
            };
            if generate(r, &profile).is_ok() {
                return Ok((cap.mv, bin.mhz));
            }
        }
    }
    Err(Adaptive("no supported target near this preset"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProfileId, StockCurvePoint};
    fn fixture() -> (ReferenceCurveDocument, TuningProfile) {
        let mut r: ReferenceCurveDocument =
            serde_json::from_str(r#"{"gpuName":"test","gpuPciIds":"ids"}"#).unwrap();
        r.curve = (0..=100)
            .map(|i| StockCurvePoint {
                mv: 500 + i * 6,
                mhz: 180 + i * 30,
            })
            .collect();
        let p = TuningProfile {
            id: ProfileId::new("test").unwrap(),
            gpu: Default::default(),
            name: "test".into(),
            description: String::new(),
            curve: request(&r, 950, 2700).unwrap(),
            memory: MemorySpec::OffsetMhz(500),
        };
        (r, p)
    }
    #[test]
    fn protected_and_flat_regions_survive_round_trip() {
        let (r, p) = fixture();
        let doc = generate(&r, &p).unwrap();
        assert_eq!(doc.memory_offset, 500);
        assert!(doc.curve[..=40].iter().all(|p| p.offset == 0));
        assert!(
            doc.curve[41..75]
                .iter()
                .any(|p| p.offset > 0 && p.offset < 270)
        );
        assert!(doc.curve[75..].iter().all(|p| p.mhz == Some(2700)));
        assert_eq!(
            generate(
                &r,
                &serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap()
            )
            .unwrap(),
            doc
        );
        let mut changed = r.clone();
        changed.curve[1].mhz += 1;
        assert!(generate(&changed, &p).is_err());
        changed = r.clone();
        changed.gpu_pci_ids = None;
        assert!(generate(&changed, &p).is_err());
    }
    #[test]
    fn reject_untrusted_inputs_without_panics() {
        let (r, mut p) = fixture();
        for (mv, mhz) in [
            (951, 2700),
            (950, 2701),
            (950, 3180),
            (1100, 3180),
            (740, 1410),
            (u32::MAX, u32::MAX),
        ] {
            assert!(request(&r, mv, mhz).is_err());
        }
        for (mv, mhz) in [(500, 210), (506, 100), (506, u32::MAX), (u32::MAX, 210)] {
            let mut bad = r.clone();
            bad.curve[1] = StockCurvePoint { mv, mhz };
            assert!(request(&bad, 950, 2700).is_err());
        }
        for mem in [MemorySpec::OffsetPct(1.), MemorySpec::OffsetMhz(i32::MAX)] {
            p.memory = mem;
            assert!(generate(&r, &p).is_err());
        }
    }
}

#[cfg(test)]
mod preset_tests {
    use super::*;
    #[test]
    fn all_catalog_entries_produce_explicit_safe_targets_without_rewriting_the_catalog() {
        let mut r: ReferenceCurveDocument =
            serde_json::from_str(r#"{"gpuName":"test","gpuPciIds":"ids"}"#).unwrap();
        r.curve = (500..=1200)
            .step_by(5)
            .map(|mv| crate::StockCurvePoint {
                mv,
                mhz: if mv <= 800 {
                    180 + (mv - 500) * 6
                } else if mv <= 950 {
                    1980 + (mv - 800) * 5
                } else {
                    2730 + (mv - 950) * 2
                },
            })
            .collect();
        for def in crate::list_presets() {
            let id = crate::PresetId::new(def.id).unwrap();
            let (mv, mhz) = preset_target(&r, &id).unwrap();
            assert!(mv <= def.max_mv && def.max_mv - mv <= 25);
            assert_eq!(preset_target(&r, &id).unwrap(), (mv, mhz));
            assert!(matches!(
                request(&r, mv, mhz).unwrap(),
                CurveSpec::AdaptiveV1 { .. }
            ));
            assert_eq!(id.definition(), def);
        }
        r.gpu_pci_ids = None;
        assert!(
            preset_target(
                &r,
                &crate::PresetId::new(crate::list_presets()[0].id).unwrap()
            )
            .is_err()
        );
    }
}

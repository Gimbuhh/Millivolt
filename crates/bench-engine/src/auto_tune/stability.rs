//! A symptom proposes one copy. Rebuild it on the live device before every replay.
use super::*;
use SearchError::InvalidCurve;
use recovery::{Baseline, Device};

pub use millivolt_shared::StabilitySymptom as Symptom;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub symptom: Symptom,
    pub goal: Option<Goal>,
    pub candidate: TuningProfile,
    context: Option<millivolt_shared::MeasurementContext>,
}

impl Review {
    pub fn new(
        device: &Device,
        original: &TuningProfile,
        symptom: Symptom,
    ) -> Result<Self, SearchError> {
        Self::build(device, original, symptom, true)
    }
    fn build(
        device: &Device,
        original: &TuningProfile,
        symptom: Symptom,
        hardened: bool,
    ) -> Result<Self, SearchError> {
        let r = &device.reference;
        validate_profile(original, Some(r)).map_err(|_| InvalidCurve)?;
        let (mv, mhz) = match &original.curve {
            CurveSpec::Preset { preset_id } => {
                millivolt_shared::adaptive::preset_target(r, preset_id).map_err(|_| InvalidCurve)?
            }
            CurveSpec::Custom {
                max_mv,
                mhz_at_max: None,
            } => (
                *max_mv,
                r.curve
                    .iter()
                    .find(|p| p.mv == *max_mv)
                    .ok_or(InvalidCurve)?
                    .mhz,
            ),
            _ => adaptive::target(original).ok_or(InvalidCurve)?,
        };
        let mut candidate = original.clone();
        candidate.id = ProfileId::new("auto-tune").unwrap();
        candidate.name = "Stability test".into();
        candidate.description.clear();
        let policy = adaptive::Policy::new(r);
        let factory = r.curve.iter().find(|p| p.mv == mv).ok_or(InvalidCurve)?.mhz;
        match symptom {
            Symptom::AtStock => return Err(InvalidCurve),
            Symptom::Artifacts => {
                if matches!(
                    original.memory,
                    MemorySpec::Stock | MemorySpec::OffsetMhz(0)
                ) {
                    return Err(InvalidCurve);
                }
                candidate.memory = MemorySpec::Stock;
                if adaptive::target(original).is_none() {
                    candidate.curve = CurveSpec::Custom {
                        max_mv: mv,
                        mhz_at_max: Some(mhz),
                    };
                }
            }
            Symptom::Menus | Symptom::Launch => {
                // Smoothstep scales all intermediate lifts. Zero lift restores factory bins below the cap.
                let ceiling = if symptom == Symptom::Menus {
                    factory + mhz.saturating_sub(factory) / 2
                } else {
                    factory
                };
                candidate.curve = r
                    .curve
                    .iter()
                    .rev()
                    .filter(|p| p.mhz <= ceiling && p.mhz <= mhz)
                    .find_map(|p| {
                        if hardened && matches!(original.curve, CurveSpec::Custom { .. }) {
                            (p.mhz < mhz).then_some(CurveSpec::Custom {
                                max_mv: mv,
                                mhz_at_max: Some(p.mhz),
                            })
                        } else {
                            policy.curve(mv, p.mhz)
                        }
                    })
                    .ok_or(InvalidCurve)?;
            }
            Symptom::Heavy | Symptom::Mixed => {
                if symptom == Symptom::Mixed {
                    candidate.memory = MemorySpec::Stock;
                }
                candidate.curve = r
                    .curve
                    .iter()
                    .filter(|p| p.mv >= mv + MARGIN_MV)
                    .find_map(|p| {
                        if matches!(
                            original.curve,
                            CurveSpec::Custom {
                                mhz_at_max: Some(_),
                                ..
                            }
                        ) || hardened && matches!(original.curve, CurveSpec::Custom { .. })
                        {
                            Some(CurveSpec::Custom {
                                max_mv: p.mv,
                                mhz_at_max: Some(mhz),
                            })
                        } else {
                            policy.curve(p.mv, mhz)
                        }
                    })
                    .ok_or(InvalidCurve)?;
            }
        }
        if matches!(candidate.memory, MemorySpec::OffsetPct(_)) {
            candidate.memory = MemorySpec::Stock;
        }
        if candidate.curve == original.curve && candidate.memory == original.memory
            || !matches!(candidate.memory, MemorySpec::Stock)
                && !matches!(candidate.memory,MemorySpec::OffsetMhz(v) if (0..=device.memory_limit.unwrap_or(0)).contains(&v))
        {
            return Err(InvalidCurve);
        }
        validate_profile(&candidate, Some(r)).map_err(|_| InvalidCurve)?;
        Ok(Self {
            candidate,
            goal: None,
            symptom,
            context: device.context.clone(),
        })
    }
    pub fn validate(&self, device: &Device, old: &TuningProfile) -> Result<(), SearchError> {
        let mut rebuilt = Self::new(device, old, self.symptom)?;
        rebuilt.goal = self.goal;
        if &rebuilt != self {
            return Err(InvalidCurve);
        }
        Ok(())
    }
    pub(super) fn search(
        &self,
        d: &Device,
        b: &Baseline,
        old: &TuningProfile,
        hardened: bool,
    ) -> Result<Search, SearchError> {
        let mut expected = Self::build(d, old, self.symptom, hardened)?;
        expected.goal = self.goal;
        if expected != *self {
            return Err(InvalidCurve);
        }
        let mut s = Search::start(
            &d.reference,
            b.screen,
            b.stock,
            b.sustained_mhz,
            d.memory_limit,
        )?;
        s.improve = true;
        s.explore = false;
        s.queue.clear();
        let (mv, mhz) = adaptive::target(&self.candidate).ok_or(InvalidCurve)?;
        s.clock = mhz;
        s.reviewed = Some(self.clone());
        s.test(Stage::CheckMargin, None, mv, 0);
        Ok(s)
    }
}

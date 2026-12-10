//! Vetted preset catalog derived from pinned `simple-nvidia-undervolt` v1.0.10
//! `profiles/profiles.json` (MIT License, Copyright (c) 2026 vuplea; see `THIRD_PARTY_NOTICES.md`).
//!
//! Per AGENTS.md H5, presets are stored as typed numeric parameters — never raw CLI strings.

use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

use crate::types::{MemorySpec, ValidationError};

/// Validated preset identifier present in [`VETTED_PRESETS`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct PresetId(String);

impl PresetId {
    pub fn new(raw: impl Into<String>) -> Result<Self, ValidationError> {
        let s = raw.into();
        if find_preset(&s).is_some() {
            Ok(Self(s))
        } else {
            Err(ValidationError::UnknownPresetId(s))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn definition(&self) -> &'static PresetDefinition {
        // Safe invariant: `PresetId` can only be constructed if `find_preset` returned `Some`.
        find_preset(&self.0).unwrap_or(&VETTED_PRESETS[0])
    }
}

impl fmt::Display for PresetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for PresetId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetGoal {
    PerfBoost,
    PowerCutSamePerf,
    DeepPowerCut,
}

impl PresetGoal {
    /// Plain-language goal name shown on the Tuning page.
    pub fn title(self) -> &'static str {
        match self {
            Self::PowerCutSamePerf => "Same speed, less heat",
            Self::DeepPowerCut => "Coolest and quietest",
            Self::PerfBoost => "More speed",
        }
    }

    /// Short goal name for tight spaces (sidebar favorites, tray menu).
    pub fn short_title(self) -> &'static str {
        match self {
            Self::PowerCutSamePerf => "Less heat",
            Self::DeepPowerCut => "Coolest",
            Self::PerfBoost => "More speed",
        }
    }
}

impl PresetDefinition {
    /// Friendly name, e.g. "Same speed, less heat · Balanced".
    pub fn friendly_name(&self) -> String {
        format!("{} · {}", self.goal.title(), self.risk.strength_label())
    }

    /// Short friendly name, e.g. "Less heat · Balanced".
    pub fn short_name(&self) -> String {
        format!(
            "{} · {}",
            self.goal.short_title(),
            self.risk.strength_label()
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetRiskTier {
    Low,
    Moderate,
    High,
    VeryHigh,
}

impl PresetRiskTier {
    /// Plain-language strength name shown in the UI and tray ("Gentle" .. "Max").
    pub fn strength_label(self) -> &'static str {
        match self {
            Self::Low => "Gentle",
            Self::Moderate => "Balanced",
            Self::High => "Strong",
            Self::VeryHigh => "Max",
        }
    }
}

/// Typed tuning parameters for a vetted preset (H5: no CLI strings).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PresetDefinition {
    pub id: &'static str,
    pub family: &'static str,
    pub display_name: &'static str,
    pub goal: PresetGoal,
    pub risk: PresetRiskTier,
    pub max_mv: u32,
    pub mhz_pct: Option<i32>,
    pub peak_mv: Option<u32>,
    pub memory: MemorySpec,
}

macro_rules! define_vetted_presets {
    ($(
        family(
            $prefix:literal, $family:literal, $peak:literal,
            perf: [
                ($p1_mv:literal, $p1_mem:literal),
                ($p2_mv:literal, $p2_mhz:literal, $p2_mem:literal),
                ($p3_mv:literal, $p3_mhz:literal, $p3_mem:literal),
                ($p4_mv:literal, $p4_mhz:literal, $p4_mem:literal)$(,)?
            ],
            power: [
                $pw1_mv:literal,
                $pw2_mv:literal,
                ($pw3_mv:literal, $pw3_mhz:literal),
                ($pw4_mv:literal, $pw4_mhz:literal)$(,)?
            ],
            deep: [$d1_mv:literal, $d2_mv:literal, $d3_mv:literal, $d4_mv:literal$(,)?]
        )
    ),* $(,)?) => {
        /// Complete vetted preset catalog mirroring `simple-nvidia-undervolt` v1.0.10 `profiles/profiles.json`.
        pub const VETTED_PRESETS: &[PresetDefinition] = &[
            $(
                PresetDefinition {
                    id: concat!($prefix, "-perf-1-low"),
                    family: $family,
                    display_name: "Perf boost - 1 low risk",
                    goal: PresetGoal::PerfBoost,
                    risk: PresetRiskTier::Low,
                    max_mv: $p1_mv,
                    mhz_pct: None,
                    peak_mv: None,
                    memory: MemorySpec::OffsetPct($p1_mem as f32),
                },
                PresetDefinition {
                    id: concat!($prefix, "-perf-2-moderate"),
                    family: $family,
                    display_name: "Perf boost - 2 moderate risk",
                    goal: PresetGoal::PerfBoost,
                    risk: PresetRiskTier::Moderate,
                    max_mv: $p2_mv,
                    mhz_pct: Some($p2_mhz),
                    peak_mv: Some($peak),
                    memory: MemorySpec::OffsetPct($p2_mem as f32),
                },
                PresetDefinition {
                    id: concat!($prefix, "-perf-3-high"),
                    family: $family,
                    display_name: "Perf boost - 3 high risk",
                    goal: PresetGoal::PerfBoost,
                    risk: PresetRiskTier::High,
                    max_mv: $p3_mv,
                    mhz_pct: Some($p3_mhz),
                    peak_mv: Some($peak),
                    memory: MemorySpec::OffsetPct($p3_mem as f32),
                },
                PresetDefinition {
                    id: concat!($prefix, "-perf-4-very-high"),
                    family: $family,
                    display_name: "Perf boost - 4 very high risk",
                    goal: PresetGoal::PerfBoost,
                    risk: PresetRiskTier::VeryHigh,
                    max_mv: $p4_mv,
                    mhz_pct: Some($p4_mhz),
                    peak_mv: Some($peak),
                    memory: MemorySpec::OffsetPct($p4_mem as f32),
                },
                PresetDefinition {
                    id: concat!($prefix, "-power-1-low"),
                    family: $family,
                    display_name: "Power cut, same perf - 1 low risk",
                    goal: PresetGoal::PowerCutSamePerf,
                    risk: PresetRiskTier::Low,
                    max_mv: $pw1_mv,
                    mhz_pct: None,
                    peak_mv: None,
                    memory: MemorySpec::Stock,
                },
                PresetDefinition {
                    id: concat!($prefix, "-power-2-moderate"),
                    family: $family,
                    display_name: "Power cut, same perf - 2 moderate risk",
                    goal: PresetGoal::PowerCutSamePerf,
                    risk: PresetRiskTier::Moderate,
                    max_mv: $pw2_mv,
                    mhz_pct: None,
                    peak_mv: None,
                    memory: MemorySpec::Stock,
                },
                PresetDefinition {
                    id: concat!($prefix, "-power-3-high"),
                    family: $family,
                    display_name: "Power cut, same perf - 3 high risk",
                    goal: PresetGoal::PowerCutSamePerf,
                    risk: PresetRiskTier::High,
                    max_mv: $pw3_mv,
                    mhz_pct: Some($pw3_mhz),
                    peak_mv: Some($peak),
                    memory: MemorySpec::Stock,
                },
                PresetDefinition {
                    id: concat!($prefix, "-power-4-very-high"),
                    family: $family,
                    display_name: "Power cut, same perf - 4 very high risk",
                    goal: PresetGoal::PowerCutSamePerf,
                    risk: PresetRiskTier::VeryHigh,
                    max_mv: $pw4_mv,
                    mhz_pct: Some($pw4_mhz),
                    peak_mv: Some($peak),
                    memory: MemorySpec::Stock,
                },
                PresetDefinition {
                    id: concat!($prefix, "-deep-1-low"),
                    family: $family,
                    display_name: "Deep power cut - 1 low risk",
                    goal: PresetGoal::DeepPowerCut,
                    risk: PresetRiskTier::Low,
                    max_mv: $d1_mv,
                    mhz_pct: None,
                    peak_mv: None,
                    memory: MemorySpec::Stock,
                },
                PresetDefinition {
                    id: concat!($prefix, "-deep-2-moderate"),
                    family: $family,
                    display_name: "Deep power cut - 2 moderate risk",
                    goal: PresetGoal::DeepPowerCut,
                    risk: PresetRiskTier::Moderate,
                    max_mv: $d2_mv,
                    mhz_pct: None,
                    peak_mv: None,
                    memory: MemorySpec::Stock,
                },
                PresetDefinition {
                    id: concat!($prefix, "-deep-3-high"),
                    family: $family,
                    display_name: "Deep power cut - 3 high risk",
                    goal: PresetGoal::DeepPowerCut,
                    risk: PresetRiskTier::High,
                    max_mv: $d3_mv,
                    mhz_pct: None,
                    peak_mv: None,
                    memory: MemorySpec::Stock,
                },
                PresetDefinition {
                    id: concat!($prefix, "-deep-4-very-high"),
                    family: $family,
                    display_name: "Deep power cut - 4 very high risk",
                    goal: PresetGoal::DeepPowerCut,
                    risk: PresetRiskTier::VeryHigh,
                    max_mv: $d4_mv,
                    mhz_pct: None,
                    peak_mv: None,
                    memory: MemorySpec::Stock,
                },
            )*
        ];
    };
}

define_vetted_presets!(
    family(
        "gtx10-gddr5", "GTX 10 series (Pascal, GDDR5) - 1050, 1050 Ti, 1060, 1070, 1070 Ti", 1050,
        perf: [(1000, 5), (1000, 3, 8), (1000, 5, 10), (1000, 8, 12)],
        power: [925, 900, (875, -2), (850, -2)],
        deep: [900, 875, 850, 825]
    ),
    family(
        "gtx10-gddr5x", "GTX 10 series (Pascal, GDDR5X) - 1080, 1080 Ti", 1050,
        perf: [(1000, 3), (1000, 3, 5), (1000, 5, 6), (1000, 8, 8)],
        power: [925, 900, (875, -2), (850, -2)],
        deep: [900, 875, 850, 825]
    ),
    family(
        "gtx16-gddr5", "GTX 16 series (Turing, GDDR5) - 1630, 1650, 1660", 1030,
        perf: [(1030, 4), (1030, 3, 6), (1030, 5, 7), (1030, 8, 8)],
        power: [925, 900, (875, -5), (850, -5)],
        deep: [900, 875, 850, 825]
    ),
    family(
        "gtx16-gddr6", "GTX 16 series (Turing, GDDR6) - 1650 GDDR6, 1650 Super, 1660 Super, 1660 Ti", 1030,
        perf: [(1030, 8), (1030, 3, 12), (1030, 5, 16), (1030, 8, 20)],
        power: [925, 900, (875, -5), (850, -5)],
        deep: [900, 875, 850, 825]
    ),
    family(
        "rtx20", "RTX 20 series (Turing) - 2060, 2070, 2080, 2080 Ti", 1030,
        perf: [(1030, 5), (1030, 3, 6), (1030, 5, 8), (1030, 8, 10)],
        power: [925, 900, (875, -5), (850, -5)],
        deep: [900, 875, 850, 825]
    ),
    family(
        "rtx30-gddr6", "RTX 30 series (Ampere, GDDR6) - 3050, 3060, 3060 Ti GDDR6, 3070", 1050,
        perf: [(1050, 10), (1050, 3, 12), (1050, 4, 14), (1050, 5, 16)],
        power: [925, 900, (875, -3), (850, -3)],
        deep: [900, 875, 850, 825]
    ),
    family(
        "rtx30-gddr6x", "RTX 30 series (Ampere, GDDR6X) - 3060 Ti GDDR6X, 3070 Ti, 3080", 1050,
        perf: [(1050, 5), (1050, 3, 6), (1050, 4, 7), (1050, 5, 8)],
        power: [900, 875, (850, -3), (825, -3)],
        deep: [900, 875, 850, 825]
    ),
    family(
        "rtx30-gddr6x-flagship", "RTX 30 series (Ampere, GDDR6X flagship) - 3080 Ti, 3090, 3090 Ti", 1050,
        perf: [(1050, 3), (1050, 3, 4), (1050, 4, 5), (1050, 5, 6)],
        power: [900, 875, (850, -3), (825, -3)],
        deep: [875, 850, 825, 800]
    ),
    family(
        "rtx40-128bit", "RTX 40 series (Ada, GDDR6 128-bit) - 4060, 4060 Ti", 1050,
        perf: [(1050, 11), (1050, 3, 13), (1050, 6, 15), (1050, 8, 17)],
        power: [975, 950, (925, -5), (900, -5)],
        deep: [925, 900, 885, 875]
    ),
    family(
        "rtx40", "RTX 40 series (Ada) - 4070, 4070 Ti, 4080, 4090", 1050,
        perf: [(1050, 5), (1050, 3, 6), (1050, 6, 8), (1050, 8, 10)],
        power: [975, 950, (925, -5), (900, -5)],
        deep: [925, 900, 875, 850]
    ),
    family(
        "rtx50-gddr6", "RTX 50 series (Blackwell, GDDR6) - 5050 8GB", 1040,
        perf: [(1040, 9), (1040, 3, 11), (1040, 7, 13), (1040, 10, 15)],
        power: [975, 950, (925, -1), (900, -1)],
        deep: [925, 900, 875, 850]
    ),
    family(
        "rtx50-gddr7", "RTX 50 series (Blackwell, GDDR7) - 5060, 5070, 5080, 5090", 1040,
        perf: [(1040, 5), (1040, 3, 6), (1040, 7, 8), (1040, 10, 10)],
        power: [975, 950, (925, -1), (900, -1)],
        deep: [925, 900, 875, 850]
    ),
);

pub fn find_preset(id: &str) -> Option<&'static PresetDefinition> {
    VETTED_PRESETS.iter().find(|p| p.id == id)
}

pub fn list_presets() -> &'static [PresetDefinition] {
    VETTED_PRESETS
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn preset_ids_are_unique_and_valid() {
        let mut seen = HashSet::new();
        for p in VETTED_PRESETS {
            assert!(seen.insert(p.id), "duplicate preset id {}", p.id);
            assert!(PresetId::new(p.id).is_ok());
            assert!(p.id.len() <= 48);
            assert!(
                p.id.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            );
        }
        assert_eq!(VETTED_PRESETS.len(), 12 * 12);
    }

    #[test]
    fn rtx50_gddr7_matches_upstream_profiles_json() {
        let p = find_preset("rtx50-gddr7-power-3-high").expect("preset exists");
        assert_eq!(p.max_mv, 925);
        assert_eq!(p.mhz_pct, Some(-1));
        assert_eq!(p.peak_mv, Some(1040));
        assert_eq!(p.memory, MemorySpec::Stock);

        let boost = find_preset("rtx50-gddr7-perf-4-very-high").expect("preset exists");
        assert_eq!(boost.max_mv, 1040);
        assert_eq!(boost.mhz_pct, Some(10));
        assert_eq!(boost.peak_mv, Some(1040));
        assert_eq!(boost.memory, MemorySpec::OffsetPct(10.0));
    }

    #[test]
    fn rejects_unknown_preset() {
        assert!(PresetId::new("not-a-real-preset").is_err());
        assert!(PresetId::new("--mv 900; calc.exe").is_err());
    }
}

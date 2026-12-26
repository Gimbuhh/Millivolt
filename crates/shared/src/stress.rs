//! Stress test contracts.
//!
//! A stress test runs one profile, applied as `Session`, under a repeating one-minute load mix
//! in `millivolt-bench.exe` and fails on the first sign of instability. Passing is evidence, not
//! proof: the UI says "passed a 30-minute stress test", never "stable".
//!
//! Results are stored by the desktop backend as
//! `%LOCALAPPDATA%\Millivolt\benchmarks\stress\<id>.json`, next to benchmark sessions.

use serde::{Deserialize, Serialize};

use crate::bench::{BenchTelemetrySample, PriorTuning};
use crate::types::{GpuSelector, TuningProfile};

/// Test lengths offered in the UI (minutes).
pub const STRESS_LENGTHS_MIN: [u32; 3] = [10, 30, 60];
pub const DEFAULT_STRESS_MIN: u32 = 30;
/// The calculation check is read back this often (instead of once per phase as in Mode B).
pub const STRESS_CHECK_INTERVAL_MS: u32 = 5_000;

/// One part of the repeating load mix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StressLoad {
    /// Sustained heavy load: power, heat and the clock the card holds under them.
    #[default]
    Sustained,
    /// Seeded transient load steps (100–800 ms heavy/light), like Mode B's Phase 1.
    Steps,
    /// Light work with no frame cap: low power, so the card runs at the top of its curve.
    /// Undervolts often fail here (menus, light games), which a heavy load barely touches.
    LightBoost,
    /// Evenly paced medium frames that also move memory, like a game with a frame cap: the
    /// driver settles the card at medium clocks, the lower curve points that an undervolt
    /// also raises, which the other parts (all at the top clock) never use. The minute then
    /// starts again with sustained load, a jump from a medium clock to the top.
    GameLike,
}

/// The load mix, repeated every minute so the minutes are comparable: `(load, ms)`.
pub const STRESS_CYCLE: [(StressLoad, u32); 4] = [
    (StressLoad::Sustained, 25_000),
    (StressLoad::Steps, 10_000),
    (StressLoad::LightBoost, 10_000),
    (StressLoad::GameLike, 15_000),
];

/// Which load mix a stress run repeats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StressCycle {
    /// [`STRESS_CYCLE`], one minute: stress tests, Stock screening and Auto-tune verification.
    #[default]
    Full,
    /// [`SCREENING_CYCLE`], 45 s: Auto-tune's screening trials.
    Screening,
}

/// Auto-tune's screening mix. The scored sustained part is the full minute's, so screening
/// scores compare with Stock's one-minute screening. The other three loads keep every pattern
/// at a shorter length: one 5 s load-step pattern, a shorter light burst and three shorter
/// game-like holds. Failed screening trials on the reference card ended within about 14 to 26 s
/// of load (2026-12-18), and each verification still runs full minutes.
pub const SCREENING_CYCLE: [(StressLoad, u32); 4] = [
    (StressLoad::Sustained, 25_000),
    (StressLoad::Steps, 5_000),
    (StressLoad::LightBoost, 5_000),
    (StressLoad::GameLike, 10_000),
];

impl StressCycle {
    pub const fn is_full(&self) -> bool {
        matches!(self, Self::Full)
    }

    pub const fn parts(self) -> [(StressLoad, u32); 4] {
        match self {
            Self::Full => STRESS_CYCLE,
            Self::Screening => SCREENING_CYCLE,
        }
    }

    /// Length of one repetition.
    pub const fn ms(self) -> u32 {
        let p = self.parts();
        p[0].1 + p[1].1 + p[2].1 + p[3].1
    }

    /// Length of the scored sustained part.
    pub const fn sustained_ms(self) -> u32 {
        self.parts()[0].1
    }

    /// The game-like part's holds, in order: the first walks the clock down from the top, the
    /// others step it back up.
    pub const fn game_like_holds_ms(self) -> [u32; 3] {
        match self {
            Self::Full => [8_000, 3_500, 3_500],
            Self::Screening => [5_000, 2_500, 2_500],
        }
    }

    /// Which part of the repeating mix runs `t_ms` into the run, and how far into it.
    pub fn at(self, t_ms: u64) -> (StressLoad, u32) {
        let mut t = t_ms % u64::from(self.ms());
        for (load, ms) in self.parts() {
            if t < u64::from(ms) {
                return (load, t as u32);
            }
            t -= u64::from(ms);
        }
        (StressLoad::Sustained, 0)
    }
}

impl StressLoad {
    /// Phase number on the workload pipe (`WorkloadEvent::Phase`, `Frames`, `Checksum`).
    pub fn phase(self) -> u8 {
        match self {
            Self::Steps => 1,
            Self::Sustained => 2,
            Self::LightBoost => 3,
            Self::GameLike => 4,
        }
    }

    pub fn from_phase(phase: u8) -> Option<Self> {
        match phase {
            1 => Some(Self::Steps),
            2 => Some(Self::Sustained),
            3 => Some(Self::LightBoost),
            4 => Some(Self::GameLike),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sustained => "Sustained load",
            Self::Steps => "Load steps",
            Self::LightBoost => "Light load at full boost",
            Self::GameLike => "Game-like load",
        }
    }

    /// One line for the UI: what this part of the mix looks for.
    pub fn purpose(self) -> &'static str {
        match self {
            Self::Sustained => "Full power and heat, like a demanding game",
            Self::Steps => "Sudden jumps between light and heavy work",
            Self::LightBoost => "Top boost clock at low power, like menus and light games",
            Self::GameLike => "Medium clocks with a frame cap, where most games run",
        }
    }
}

/// What the user asked to stress.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StressDefinition {
    pub profile: TuningProfile,
    pub minutes: u32,
    #[serde(default)]
    pub scene: crate::WorkloadScene,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StressDefinitionError {
    #[error("the stress test lasts 10, 30 or 60 minutes")]
    LengthOutOfRange,
    #[error("profile '{0}' is not for GPU 0")]
    UnsupportedGpu(String),
}

impl StressDefinition {
    /// Validates bounds; the profile itself is validated again by `hw-service`.
    pub fn validate(&self) -> Result<(), StressDefinitionError> {
        if !STRESS_LENGTHS_MIN.contains(&self.minutes) {
            return Err(StressDefinitionError::LengthOutOfRange);
        }
        if self.profile.gpu != GpuSelector::Index(0) {
            return Err(StressDefinitionError::UnsupportedGpu(
                self.profile.id.to_string(),
            ));
        }
        Ok(())
    }

    pub fn duration_ms(&self) -> u32 {
        self.minutes * 60_000
    }
}

/// Why a stress test failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StressFailure {
    /// The workload's graphics device was lost.
    DeviceLost,
    /// Windows reported a display-driver reset during the test.
    DriverReset,
    /// The calculation check gave a wrong result.
    CalculationErrors,
    /// The card was back at stock after the test (silent revert, e.g. a driver reload).
    SettingsReverted,
    /// The test program crashed or stopped responding.
    WorkloadCrashed,
    /// Windows restarted unexpectedly during the test.
    UnexpectedRestart,
}

impl StressFailure {
    pub fn describe(self) -> &'static str {
        match self {
            Self::DeviceLost => "The graphics device was lost",
            Self::DriverReset => "The graphics driver reset",
            Self::CalculationErrors => "The GPU calculated wrong results",
            Self::SettingsReverted => "The settings didn't stick (the card went back to stock)",
            Self::WorkloadCrashed => "The test program crashed or stopped responding",
            Self::UnexpectedRestart => "Windows restarted unexpectedly",
        }
    }
}

/// Where a stress test stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StressStatus {
    Running,
    /// Ran the full length with every check passing and the settings still applied.
    Passed,
    Failed {
        reason: StressFailure,
        #[serde(default)]
        detail: Option<String>,
    },
    /// The user stopped it.
    Stopped,
    /// Millivolt closed (or couldn't continue) without any sign of instability.
    Interrupted {
        #[serde(default)]
        detail: Option<String>,
    },
}

/// Readings of one minute of the test. Every sensor value is `Option`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StressMinute {
    #[serde(default)]
    pub coverage: Option<ClockCoverage>,
    /// 1-based.
    pub minute: u32,
    /// Frame rate during this minute's sustained-load part.
    pub sustained_fps: Option<f64>,
    pub avg_gpu_w: Option<f64>,
    /// Reported (not effective) graphics clock.
    pub avg_clock_mhz: Option<f64>,
    pub max_clock_mhz: Option<f64>,
    pub max_temp_c: Option<f64>,
    pub avg_fan_pct: Option<f64>,
}

/// Observed time below 60%, at 60 to 90%, and at or above 90% of
/// this minute's peak clock. Rows follow STRESS_CYCLE. Gaps are uncredited.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClockCoverage {
    pub peak_mhz: u32,
    pub band_ms: [[u64; 3]; 4],
    pub transitions: u32,
}
impl ClockCoverage {
    pub fn measure(samples: &[BenchTelemetrySample]) -> Option<Self> {
        let peak = samples
            .iter()
            .filter_map(|s| s.gpu_clock_mhz)
            .max()
            .filter(|v| *v > 0)?;
        let mut result = Self {
            peak_mhz: peak,
            ..Default::default()
        };
        let band = |mhz: u32| match u64::from(mhz) * 100 / u64::from(peak) {
            0..60 => 0,
            60..90 => 1,
            _ => 2,
        };
        for pair in samples.windows(2) {
            let [a, b] = pair else { continue };
            let dt = b.t_ms.saturating_sub(a.t_ms);
            if !(1..=750).contains(&dt) {
                continue;
            }
            if let (Some(x), Some(y), Some(row)) = (
                a.gpu_clock_mhz.filter(|x| *x > 0),
                b.gpu_clock_mhz.filter(|x| *x > 0),
                STRESS_CYCLE
                    .iter()
                    .position(|(l, _)| Some(l.phase()) == a.phase),
            ) {
                result.band_ms[row][band(x)] += dt;
                result.transitions += u32::from(band(x) != band(y));
            }
        }
        (result.band_ms.iter().flatten().sum::<u64>() > 0).then_some(result)
    }
}
impl StressMinute {
    /// Summarises one minute of telemetry and its sustained-load frames.
    pub fn from_samples(
        minute: u32,
        telemetry: &[BenchTelemetrySample],
        sustained_frames: u64,
        sustained_ms: f64,
    ) -> Self {
        fn avg(v: impl Iterator<Item = f64>) -> Option<f64> {
            let (sum, n) = v.fold((0.0, 0u32), |(s, n), x| (s + x, n + 1));
            (n > 0).then(|| sum / f64::from(n))
        }
        fn max(v: impl Iterator<Item = f64>) -> Option<f64> {
            v.fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))))
        }
        Self {
            coverage: ClockCoverage::measure(telemetry),
            minute,
            sustained_fps: (sustained_frames > 0 && sustained_ms > 0.0)
                .then(|| sustained_frames as f64 * 1_000.0 / sustained_ms),
            avg_gpu_w: avg(telemetry.iter().filter_map(|s| s.gpu_w.map(f64::from))),
            avg_clock_mhz: avg(telemetry
                .iter()
                .filter_map(|s| s.gpu_clock_mhz.map(f64::from))),
            max_clock_mhz: max(telemetry
                .iter()
                .filter_map(|s| s.gpu_clock_mhz.map(f64::from))),
            max_temp_c: max(telemetry.iter().filter_map(|s| s.gpu_temp_c.map(f64::from))),
            avg_fan_pct: avg(telemetry.iter().filter_map(|s| s.fan_pct.map(f64::from))),
        }
    }
}

/// A stress test (`benchmarks\stress\<id>.json`). Written when it starts (status `Running`),
/// every minute, and when it ends, so an interrupted test is found at the next start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StressRecord {
    #[serde(default)]
    pub context: Option<crate::MeasurementContext>,
    /// The Millivolt version that recorded it, for reading only (comparisons go by `context`).
    /// Absent on records from before v1.2.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(default)]
    pub workload_revision: Option<u32>,
    pub schema_version: u32,
    pub id: String,
    pub created_unix_s: u64,
    #[serde(default)]
    pub finished_unix_s: Option<u64>,
    pub profile: TuningProfile,
    pub minutes: u32,
    #[serde(default)]
    pub scene: crate::WorkloadScene,
    pub status: StressStatus,
    /// Seconds of load completed.
    #[serde(default)]
    pub elapsed_s: u32,
    /// Calculation checks that matched the CPU reference.
    #[serde(default)]
    pub checks_passed: u32,
    #[serde(default)]
    pub gpu_name: Option<String>,
    #[serde(default)]
    pub workload_adapter: Option<String>,
    #[serde(default)]
    pub minutes_log: Vec<StressMinute>,
    /// The tuning to restore afterwards (also after an interruption).
    pub prior: PriorTuning,
    /// Boot time of the Windows session that ran the test (detects a reboot).
    pub boot_time_unix_s: u64,
    /// When the profile was applied (driver resets at or after it count).
    pub started_unix_s: u64,
    /// Service tuning revision captured before the test started.
    #[serde(default)]
    pub prior_revision: Option<u64>,
    /// Last service tuning revision returned by this test's own apply/reset.
    #[serde(default)]
    pub last_owned_revision: Option<u64>,
    /// True once another tuning action intervened and superseded this test's cleanup.
    #[serde(default)]
    pub ownership_lost: bool,
    /// Durable restoration state, tracked separately from test results.
    #[serde(default)]
    pub restore_status: crate::bench::RestoreStatus,
    /// Service `last_driver_reset_unix_s` captured right before applying the tested profile.
    #[serde(default)]
    pub baseline_driver_reset_unix_s: Option<u64>,
}

/// A read-back can delay the next check. Allow one missed interval per cycle.
pub fn minimum_stress_checks(duration_ms: u32, cycles: u32) -> u32 {
    (duration_ms / STRESS_CHECK_INTERVAL_MS).saturating_sub(cycles)
}

impl StressRecord {
    /// Older versions could report a full pass after a single calculation check.
    pub fn full_pass(&self) -> bool {
        self.status == StressStatus::Passed
            && matches!(self.minutes, 10 | 30 | 60)
            && self.elapsed_s == self.minutes * 60
            && self.checks_passed >= minimum_stress_checks(self.minutes * 60_000, self.minutes)
    }

    /// Worst full minute's sustained-load frame rate as a percentage of the best one
    /// (100 % = perfectly even). `None` with fewer than two minutes.
    pub fn fps_consistency_pct(&self) -> Option<f64> {
        let fps: Vec<f64> = self
            .minutes_log
            .iter()
            .filter_map(|m| m.sustained_fps)
            .collect();
        if fps.len() < 2 {
            return None;
        }
        let best = fps.iter().copied().fold(f64::MIN, f64::max);
        let worst = fps.iter().copied().fold(f64::MAX, f64::min);
        (best > 0.0).then(|| worst / best * 100.0)
    }

    pub fn avg_clock_mhz(&self) -> Option<f64> {
        mean(self.minutes_log.iter().filter_map(|m| m.avg_clock_mhz))
    }

    pub fn avg_gpu_w(&self) -> Option<f64> {
        mean(self.minutes_log.iter().filter_map(|m| m.avg_gpu_w))
    }

    pub fn max_temp_c(&self) -> Option<f64> {
        self.minutes_log
            .iter()
            .filter_map(|m| m.max_temp_c)
            .fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))))
    }
}

fn mean(v: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = v.fold((0.0, 0u32), |(s, n), x| (s + x, n + 1));
    (n > 0).then(|| sum / f64::from(n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{CurveSpec, MemorySpec, ProfileId};

    fn profile() -> TuningProfile {
        TuningProfile {
            id: ProfileId::new("p").unwrap(),
            name: "P".into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve: CurveSpec::Custom {
                max_mv: 900,
                mhz_at_max: None,
            },
            memory: MemorySpec::Stock,
        }
    }

    #[test]
    fn coverage_counts_observed_clock_changes_only() {
        let samples =
            [(0, 1000), (250, 2100), (500, 3000), (1500, 1000), (1750, 0)].map(|(t_ms, c)| {
                BenchTelemetrySample {
                    t_ms,
                    phase: Some(StressLoad::Sustained.phase()),
                    gpu_clock_mhz: Some(c),
                    ..Default::default()
                }
            });
        let coverage = ClockCoverage::measure(&samples).unwrap();
        assert_eq!(coverage.band_ms[0], [250, 250, 0]);
        assert_eq!(coverage.transitions, 2);
        assert!(ClockCoverage::measure(&[]).is_none());
    }
    #[test]
    fn cycle_is_one_minute_with_distinct_phases() {
        assert_eq!(STRESS_CYCLE.iter().map(|(_, ms)| ms).sum::<u32>(), 60_000);
        assert_eq!(StressCycle::Full.ms(), 60_000);
        assert_eq!(StressCycle::Screening.ms(), 45_000);
        for cycle in [StressCycle::Full, StressCycle::Screening] {
            // Same load order and the same scored sustained part in both mixes.
            assert_eq!(cycle.sustained_ms(), STRESS_CYCLE[0].1);
            assert_eq!(
                cycle.parts().map(|(load, _)| load),
                STRESS_CYCLE.map(|(load, _)| load)
            );
            let game_like = cycle.parts()[3].1;
            assert_eq!(cycle.game_like_holds_ms().iter().sum::<u32>(), game_like);
        }
        assert_eq!(
            StressCycle::Screening.at(24_999),
            (StressLoad::Sustained, 24_999)
        );
        assert_eq!(StressCycle::Screening.at(25_000), (StressLoad::Steps, 0));
        assert_eq!(
            StressCycle::Screening.at(30_000),
            (StressLoad::LightBoost, 0)
        );
        assert_eq!(StressCycle::Screening.at(35_000), (StressLoad::GameLike, 0));
        assert_eq!(
            StressCycle::Screening.at(45_000),
            (StressLoad::Sustained, 0)
        );
        for (load, _) in STRESS_CYCLE {
            assert_eq!(StressLoad::from_phase(load.phase()), Some(load));
        }
    }

    #[test]
    fn definition_bounds() {
        let mut d = StressDefinition {
            scene: Default::default(),
            profile: profile(),
            minutes: 30,
        };
        assert!(d.validate().is_ok());
        d.minutes = 5;
        assert_eq!(d.validate(), Err(StressDefinitionError::LengthOutOfRange));
    }

    #[test]
    fn consistency_compares_worst_and_best_minute() {
        let minute = |n, fps| StressMinute {
            minute: n,
            sustained_fps: Some(fps),
            ..Default::default()
        };
        let mut r = StressRecord {
            app_version: None,
            context: None,
            workload_revision: None,
            scene: Default::default(),
            schema_version: 1,
            id: "s".into(),
            created_unix_s: 0,
            finished_unix_s: None,
            profile: profile(),
            minutes: 10,
            status: StressStatus::Passed,
            elapsed_s: 0,
            checks_passed: 0,
            gpu_name: None,
            workload_adapter: None,
            minutes_log: vec![minute(1, 200.0)],
            prior: PriorTuning::Stock,
            boot_time_unix_s: 0,
            started_unix_s: 0,
            prior_revision: None,
            last_owned_revision: None,
            ownership_lost: false,
            restore_status: crate::bench::RestoreStatus::None,
            baseline_driver_reset_unix_s: None,
        };
        assert_eq!(r.fps_consistency_pct(), None);
        r.minutes_log.push(minute(2, 190.0));
        assert!((r.fps_consistency_pct().unwrap() - 95.0).abs() < 1e-9);
    }

    #[test]
    fn minute_without_sensors_stays_none() {
        let m = StressMinute::from_samples(1, &[BenchTelemetrySample::default()], 0, 0.0);
        assert_eq!(m.sustained_fps, None);
        assert_eq!(m.avg_gpu_w, None);
        assert_eq!(m.max_temp_c, None);
    }
}

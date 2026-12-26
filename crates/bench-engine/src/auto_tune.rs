//! Pure Auto-tune search. No hardware, service calls, persistence or automatic retries.
//! The caller supplies measured Stock data and returns evidence for each requested trial.
mod adaptive;
mod memory;
pub mod recovery;
pub mod stability;

use crate::{analysis::SINGLE_RUN_NOISE_PCT, stock_profile};
use millivolt_shared::{
    CurveSpec, MAX_CAP_MV, MAX_CORE_CLOCK_MHZ, MAX_MEM_OFFSET_MHZ, MIN_CAP_MV, MIN_CORE_CLOCK_MHZ,
    MemorySpec, ProfileId, ReferenceCurveDocument, StressCycle, TuningProfile, WorkloadScene,
    validate_profile,
};
use serde::{Deserialize, Serialize};

const MARGIN_MV: u32 = 20;
const STEP_MV: u32 = 25;
const COARSE_STEP_MV: u32 = 50;
pub(crate) const MEMORY_STEP_MHZ: i32 = 500;
const MEMORY_COARSE_STEP_MHZ: i32 = 1000;
const CLOCK_STEP: u32 = 60;
const CLOCK_RESERVE: u32 = 30;
const MAX_BOOST: u32 = 300;
/// The card is already warm from screening when verification starts: on the reference card
/// every verification minute read the same temperature and clock from minute one (2026-12-13).
const VERIFY_MINUTES: u32 = 5;
/// A verification away from every observed failure may end after this many minutes, once the
/// last two minutes read the same temperature and clock (see `Trial::settle_early`).
pub const SETTLED_VERIFY_MINUTES: u32 = 3;
/// The memory bandwidth load after each memory trial's stress minute.
pub(crate) const BANDWIDTH_MS: u32 = 5_000;
/// Run-to-run spread of the sustained power reading. Repeated trials of one profile on the
/// reference card varied by up to 1.5 % (2026-12-12), so a saving must exceed this.
const POWER_NOISE_PCT: f64 = 2.0;
/// Run-to-run spread of the bandwidth load is about 0.1 % on the reference card, while each
/// 500 MHz memory step gained 2.4–3.5 % (2026-12-13).
const BANDWIDTH_NOISE_PCT: f64 = 1.0;
/// Verified candidates per goal. A goal that fails twice is left out of the result.
const ATTEMPTS: u8 = 2;

/// Sustained load only. Missing power cannot be treated as zero watts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Score {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section_fps: Option<[f64; 5]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one_pct_low_fps: Option<f64>,
    pub fps: f64,
    pub watts: f64,
    /// Median core clock and highest GPU temperature of the scored load. They explain a
    /// reading. Thermal drift can require another comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_c: Option<f32>,
    /// Memory throughput of the bandwidth load in GB/s. Only memory trials measure it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bandwidth_gbs: Option<f64>,
    /// Same core with Stock memory, archived for the verified comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_memory_gbs: Option<f64>,
}

impl Score {
    pub const fn new(fps: f64, watts: f64) -> Self {
        Self {
            section_fps: None,
            one_pct_low_fps: None,
            fps,
            watts,
            clock_mhz: None,
            temp_c: None,
            bandwidth_gbs: None,
            stock_memory_gbs: None,
        }
    }
    pub fn valid(self) -> bool {
        self.one_pct_low_fps
            .is_none_or(|v| v.is_finite() && v > 0.0)
            && [self.fps, self.watts, self.fps / self.watts]
                .into_iter()
                .all(|v| v.is_finite() && v > 0.0)
    }
    fn valid_bandwidth(self) -> bool {
        self.bandwidth_gbs.is_some_and(|g| g.is_finite() && g > 0.0)
    }
    fn slower(self, base: Self) -> bool {
        self.fps < base.fps * (1.0 - SINGLE_RUN_NOISE_PCT / 100.0)
    }
    fn faster(self, base: Self) -> bool {
        self.fps > base.fps * (1.0 + SINGLE_RUN_NOISE_PCT / 100.0)
    }
    fn saves_power(self, base: Self) -> bool {
        self.watts < base.watts * (1.0 - POWER_NOISE_PCT / 100.0)
    }
    fn within_power(self, base: Self) -> bool {
        self.watts <= base.watts * (1.0 + POWER_NOISE_PCT / 100.0)
    }
    /// A memory offset counts only when the bandwidth load measured a real gain.
    fn more_bandwidth(self, base: Self) -> bool {
        match (self.bandwidth_gbs, base.bandwidth_gbs) {
            (Some(new), Some(old)) => new > old * (1.0 + BANDWIDTH_NOISE_PCT / 100.0),
            _ => false,
        }
    }
    fn less_bandwidth(self, base: Self) -> bool {
        match (self.bandwidth_gbs, base.bandwidth_gbs) {
            (Some(new), Some(old)) => new < old * (1.0 - BANDWIDTH_NOISE_PCT / 100.0),
            _ => false,
        }
    }
}

/// Efficiency: the lowest power that keeps Stock's speed. Performance: the fastest within
/// Stock's power. Balanced: the fastest at no more than halfway between those two powers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Goal {
    Balanced,
    Efficiency,
    Performance,
}

impl Goal {
    /// Verification order, independent of display order.
    pub const ALL: [Self; 3] = [Self::Balanced, Self::Efficiency, Self::Performance];

    /// The name the desktop shows.
    pub fn name(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::Efficiency => "Efficiency",
            Self::Performance => "Performance",
        }
    }

    /// Balanced and Performance need the clock and memory search. Efficiency stays at the
    /// Stock clock with Stock memory.
    pub(crate) fn needs_boost(self) -> bool {
        self != Self::Efficiency
    }

    /// The same rule screens points against the Stock screening and judges the
    /// comparisons against the Stock benchmark.
    fn accepts(self, score: Score, stock: Score) -> bool {
        match self {
            Self::Efficiency | Self::Balanced => !score.slower(stock) && score.saves_power(stock),
            // Power within the measurement noise of Stock counts as Stock's power.
            Self::Performance => score.faster(stock) && score.within_power(stock),
        }
    }

    /// Passes with an extra noise margin on both speed and power, so a second
    /// confirmation benchmark is unnecessary.
    fn clearly_accepts(self, score: Score, stock: Score) -> bool {
        match self {
            Self::Efficiency | Self::Balanced => {
                score.fps >= stock.fps
                    && score.watts < stock.watts * (1.0 - 2.0 * POWER_NOISE_PCT / 100.0)
            }
            Self::Performance => {
                score.fps > stock.fps * (1.0 + 2.0 * SINGLE_RUN_NOISE_PCT / 100.0)
                    && score.watts <= stock.watts
            }
        }
    }
}

/// What results say when their power is within the measurement noise of Stock's.
pub const SAME_POWER_AS_STOCK: &str = "Same power as Stock";

/// A power change against Stock, in percent, that the readings can't tell from Stock's own
/// power. Performance may draw this much more and still counts as within Stock's power.
pub fn same_power_as_stock(power_pct: f64) -> bool {
    power_pct.abs() <= POWER_NOISE_PCT
}

/// Rough length of a search in minutes, for the start screen. Based on the default-search
/// runs on the reference card (2026-12-18: 48 min 40 s and 48 min 32 s with one-minute
/// screening and five-minute verification), with each screening trial 15 s shorter.
/// Budget full verification for every goal. Memory checks always need the full run.
pub fn estimated_minutes(goals: &[Goal]) -> u32 {
    const STOCK: u32 = 4;
    const VOLTAGE: u32 = 5;
    const CLOCK: u32 = 10;
    const MEMORY: u32 = 3;
    const COMPARE: u32 = 3;
    if goals.is_empty() {
        return 0;
    }
    let boost = if goals.iter().any(|g| g.needs_boost()) {
        CLOCK + MEMORY
    } else {
        0
    };
    let results: u32 = Goal::ALL
        .iter()
        .filter(|g| goals.contains(g))
        .map(|_| COMPARE + VERIFY_MINUTES)
        .sum();
    STOCK + VOLTAGE + boost + results
}

/// Improve stability adds voltage, so it may not save power. It must not cost speed or
/// exceed Stock's power.
fn improved(score: Score, stock: Score) -> bool {
    !score.slower(stock) && score.within_power(stock)
}

fn clearly_improved(score: Score, stock: Score) -> bool {
    score.fps >= stock.fps && score.watts <= stock.watts
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    mv: u32,
    mhz: u32,
    score: Score,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    FindVoltage,
    CheckMargin,
    ProbeClock,
    CheckBoost,
    TuneMemory,
    Verify,
    Compare,
    Confirm,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    pub stage: Stage,
    /// The goal a verification trial is for. `None` while screening and for Improve stability.
    pub goal: Option<Goal>,
    pub profile: TuningProfile,
    /// The load mix a screening trial repeats. Verification always runs full minutes.
    #[serde(default, skip_serializing_if = "StressCycle::is_full")]
    pub cycle: StressCycle,
    /// Verification may pass after `SETTLED_VERIFY_MINUTES` full minutes when the last two
    /// minutes read the same temperature and clock. Only for settings away from every observed
    /// failure; otherwise, and while the readings still move, it runs all `VERIFY_MINUTES`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub settle_early: bool,
}

/// Every Auto-tune run uses background Cold Current. The desktop runs a keepalive beside it,
/// because a failed trial's driver recovery stayed light only while another process was busy on
/// the card (hardware-notes, "Driver recovery after a failed trial").
pub const SCENE: WorkloadScene = WorkloadScene::ColdCurrent;

impl Trial {
    pub fn scene(&self) -> WorkloadScene {
        SCENE
    }

    /// How many repetitions of which load mix the trial runs; `None` for a benchmark.
    /// Every repetition includes all four loads. Compare is a benchmark.
    /// Stock memory's TuneMemory baseline runs only the 5-second bandwidth load because
    /// the core curve at Stock memory was just stressed.
    pub fn stress(&self) -> Option<(u32, StressCycle)> {
        match self.stage {
            Stage::Verify => Some((VERIFY_MINUTES, StressCycle::Full)),
            Stage::Compare | Stage::Confirm => None,
            Stage::TuneMemory if self.is_bandwidth_only() => Some((0, self.cycle)),
            _ => Some((1, self.cycle)),
        }
    }

    /// The longest the stress part can take, in seconds, without the bandwidth load.
    pub fn stress_seconds(&self) -> Option<u32> {
        self.stress().map(|(n, cycle)| n * cycle.ms() / 1000)
    }

    /// Final verification repeats the bandwidth check with the selected offset.
    pub fn measures_bandwidth(&self) -> bool {
        self.stage == Stage::TuneMemory
            || (self.stage == Stage::Verify
                && matches!(self.profile.memory,MemorySpec::OffsetMhz(n) if n>0))
    }

    /// Stock memory's baseline needs only the bandwidth load; the core settings already passed.
    pub fn is_bandwidth_only(&self) -> bool {
        self.stage == Stage::TuneMemory && self.profile.memory == MemorySpec::Stock
    }

    pub(crate) fn valid_score(&self, score: Score) -> bool {
        if self.is_bandwidth_only() {
            score.valid_bandwidth()
        } else {
            score.valid()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Evidence {
    /// Complete load cycle(s), calculation checks and read-back all passed.
    Passed(Score),
    /// Confirmed instability only. A timeout or interrupted job is inconclusive.
    Unstable,
    Inconclusive,
}

/// One verified profile. Goals that chose the same settings share it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recommendation {
    /// Empty for an Improve stability result.
    pub goals: Vec<Goal>,
    pub profile: TuningProfile,
    /// Mean of the two comparisons.
    pub measured: Score,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Test(Trial),
    /// Proposals only, in verification order. The caller must never apply one as Daily
    /// automatically.
    Recommend {
        stock: Score,
        results: Vec<Recommendation>,
    },
    KeepStock,
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SearchError {
    #[error("Missing or invalid Stock measurements")]
    InvalidStock,
    #[error("The reference curve has no usable stock clock anchor")]
    InvalidCurve,
    #[error("This result does not match the outstanding trial")]
    UnexpectedTrial,
    #[error("Choose at least one result")]
    NoGoals,
}

/// The settings being verified for one goal (`None`: Improve stability).
#[derive(Clone, Copy, Debug)]
struct Candidate {
    goal: Option<Goal>,
    mv: u32,
    mhz: u32,
}

/// Each observation must match the pending trial.
pub struct Search {
    hardened: bool,
    /// Checkpoint v11 rechecks earlier results and handles interrupted screens conservatively.
    recheck: bool,
    limit_candidate: Option<(i32, Score)>,
    // Balanced has a different core and checks its own combined power on verification.
    balanced_memory: Option<(i32, Score)>,
    lower_memory: Option<i32>,
    adaptive: Option<adaptive::Policy>,
    /// Stock's 1-minute screening, the yardstick for screening points.
    stock: Score,
    /// Stock's benchmark, the yardstick for the comparisons.
    bench: Score,
    anchors: Vec<u32>,
    voltage_high: u32,
    voltage_low: Option<u32>,
    clock: u32,
    stock_clock: u32,
    improve: bool,
    reviewed: Option<stability::Review>,
    explore: bool,
    failed_probes: u8,
    /// Passing FindVoltage points at the Stock clock, kept for ranking once the margin is known.
    floor: Vec<Point>,
    points: Vec<Point>,
    /// Points that failed verification. They also rule out harder settings nearby.
    unstable: Vec<(u32, u32)>,
    /// Points whose comparisons missed a goal's target.
    rejected: Vec<(Goal, u32, u32)>,
    sweep: Option<memory::Sweep>,
    memory_limit: i32,
    memory_point: Option<(u32, u32)>,
    memory_base: Option<Score>,
    memory_refine: bool,
    /// The best offset so far and its reading, while the sweep runs.
    memory: Option<(i32, Score)>,
    /// The offset Balanced and Performance use once the sweep has ended.
    memory_offset: i32,
    /// Try the card's memory limit right after the baseline, and step up from +1000 MHz below
    /// it only when the limit fails or doesn't gain. Checkpoints from earlier builds replay
    /// without.
    limit_first: bool,
    /// The memory limit is being tried.
    limit_probe: bool,
    /// The highest offset the fallback steps may reach after the limit failed or didn't gain.
    memory_ceiling: Option<i32>,
    queue: Vec<Goal>,
    attempts: u8,
    /// Searches started since v1.2.0 screen with the 45 s mix, may end verification early and
    /// stop the clock search past Stock's power. Checkpoints from earlier builds replay without.
    fast: bool,
    /// Failed or interrupted trials, `(mV, MHz, memory offset)`. Verification near one runs in full.
    failures: Vec<(u32, u32, i32)>,
    current: Option<Candidate>,
    comparison: Option<Score>,
    results: Vec<Recommendation>,
    decision: Decision,
}

impl Search {
    /// `stock` is Stock's screening, `bench` its benchmark. memory_limit is the verified
    /// device limit in offset MHz. Unknown disables memory tuning.
    pub fn start(
        reference: &ReferenceCurveDocument,
        stock: Score,
        bench: Score,
        sustained_mhz: u32,
        memory_limit: Option<i32>,
    ) -> Result<Self, SearchError> {
        if !stock.valid()
            || !bench.valid()
            || !(MIN_CORE_CLOCK_MHZ..=MAX_CORE_CLOCK_MHZ).contains(&sustained_mhz)
        {
            return Err(SearchError::InvalidStock);
        }
        let mut points = reference.curve.clone();
        points.sort_unstable_by_key(|p| p.mv);
        if points.windows(2).any(|p| p[0].mv == p[1].mv) {
            return Err(SearchError::InvalidCurve);
        }
        points.retain(|p| {
            (MIN_CAP_MV..=MAX_CAP_MV).contains(&p.mv)
                && (MIN_CORE_CLOCK_MHZ..=MAX_CORE_CLOCK_MHZ).contains(&p.mhz)
        });
        let ceiling = points
            .iter()
            .find(|p| p.mhz >= sustained_mhz)
            .ok_or(SearchError::InvalidCurve)?
            .mv;
        let anchors = points
            .into_iter()
            .map(|p| p.mv)
            .take_while(|&mv| mv < ceiling)
            .collect();
        let mut search = Self {
            adaptive: None,
            stock,
            bench,
            anchors,
            voltage_high: ceiling,
            voltage_low: None,
            clock: sustained_mhz,
            stock_clock: sustained_mhz,
            improve: false,
            reviewed: None,
            explore: true,
            failed_probes: 0,
            floor: Vec::new(),
            points: Vec::new(),
            unstable: Vec::new(),
            rejected: Vec::new(),
            sweep: None,
            memory_limit: memory_limit.unwrap_or(0).clamp(0, MAX_MEM_OFFSET_MHZ),
            memory_point: None,
            memory_base: None,
            memory_refine: false,
            memory: None,
            memory_offset: 0,
            hardened: true,
            recheck: true,
            limit_candidate: None,
            balanced_memory: None,
            lower_memory: None,
            limit_first: true,
            limit_probe: false,
            memory_ceiling: None,
            queue: Goal::ALL.to_vec(),
            attempts: 0,
            fast: true,
            failures: Vec::new(),
            current: None,
            comparison: None,
            results: Vec::new(),
            decision: Decision::KeepStock,
        };
        search.descend(ceiling);
        Ok(search)
    }

    /// Search and verify only the chosen goals. Without Balanced or Performance it skips
    /// the clock and memory search. Balanced is still ranked against the other two goals'
    /// screening readings, which cost nothing extra.
    pub fn for_goals(mut self, goals: &[Goal]) -> Result<Self, SearchError> {
        if goals.is_empty() || self.improve {
            return Err(SearchError::NoGoals);
        }
        self.queue = Goal::ALL
            .into_iter()
            .filter(|g| goals.contains(g))
            .collect();
        self.explore = self.queue.iter().any(|g| g.needs_boost());
        Ok(self)
    }

    /// Replay a checkpoint written before v1.2.0's faster search: full-minute screening, full
    /// verification and no stop at Stock's power, so its saved trials match again.
    pub fn legacy(mut self) -> Self {
        self.fast = false;
        self.hardened = false;
        self.recheck = false;
        self.limit_first = false;
        if let Decision::Test(trial) = &mut self.decision {
            trial.cycle = StressCycle::Full;
            trial.settle_early = false;
        }
        self
    }

    /// Replay a checkpoint written before the memory search tried the card's limit first.
    pub fn memory_ladder(mut self) -> Self {
        self.hardened = false;
        self.recheck = false;
        self.limit_first = false;
        self
    }

    /// Recheck a previous recommendation at a higher voltage with stock memory.
    /// No new search below the reported problem point.
    pub fn improve_stability(
        reference: &ReferenceCurveDocument,
        stock: Score,
        bench: Score,
        sustained_mhz: u32,
        previous: &TuningProfile,
    ) -> Result<Self, SearchError> {
        let Some((max_mv, clock)) = adaptive::target(previous) else {
            return Err(SearchError::InvalidCurve);
        };
        let mut search = Self::start(reference, stock, bench, sustained_mhz, None)?;
        if matches!(previous.curve, CurveSpec::AdaptiveV1 { .. }) {
            millivolt_shared::adaptive::generate(reference, previous)
                .map_err(|_| SearchError::InvalidCurve)?;
            search.adaptive = Some(adaptive::Policy::new(reference));
        }
        search.improve = true;
        search.explore = false;
        search.queue.clear();
        search.clock = clock;
        if search.anchors.binary_search(&max_mv).is_err() {
            return Err(SearchError::InvalidCurve);
        }
        search.back_off(max_mv);
        Ok(search)
    }

    pub fn decision(&self) -> &Decision {
        &self.decision
    }

    fn cycle(&self, stage: Stage) -> StressCycle {
        if self.fast && stage != Stage::Verify {
            StressCycle::Screening
        } else {
            StressCycle::Full
        }
    }

    /// A verification may end early only for a new default search, and only away from every
    /// observed failure: none within two voltage steps below at a similar or higher clock, and
    /// no memory failure within one memory step above the offset.
    fn settles_early(&self, stage: Stage, mv: u32, mhz: u32, memory: i32) -> bool {
        stage == Stage::Verify
            && self.fast
            && (!self.hardened || memory == 0)
            && !self.improve
            && self.reviewed.is_none()
            && self.adaptive.is_none()
            && !self.failures.iter().any(|&(f_mv, f_mhz, f_mem)| {
                (f_mhz + CLOCK_STEP >= mhz && f_mv + 2 * STEP_MV > mv)
                    || (memory > 0 && f_mem > 0 && f_mem <= memory + MEMORY_STEP_MHZ)
            })
    }

    fn test(&mut self, stage: Stage, goal: Option<Goal>, mv: u32, memory: i32) {
        if let Some(review) = &self.reviewed {
            self.decision = Decision::Test(Trial {
                stage,
                goal: review.goal,
                profile: review.candidate.clone(),
                cycle: self.cycle(stage),
                settle_early: false,
            });
            return;
        }
        let mut profile = stock_profile();
        profile.id = ProfileId::new("auto-tune").expect("fixed profile ID");
        profile.name = "Auto-tuned".into();
        profile.description.clear();
        profile.curve = if let Some(policy) = &self.adaptive {
            let Some(curve) = policy.curve(mv, self.clock) else {
                self.decision = Decision::KeepStock;
                return;
            };
            curve
        } else {
            CurveSpec::Custom {
                max_mv: mv,
                mhz_at_max: Some(self.clock),
            }
        };
        if memory > 0 {
            profile.memory = MemorySpec::OffsetMhz(memory);
        }
        // Membership is stricter than the service's reference-curve span check.
        self.decision = if self.anchors.binary_search(&mv).is_ok()
            && memory <= self.memory_limit
            && validate_profile(&profile, None).is_ok()
        {
            Decision::Test(Trial {
                stage,
                goal,
                profile,
                cycle: self.cycle(stage),
                settle_early: self.settles_early(stage, mv, self.clock, memory),
            })
        } else {
            Decision::KeepStock
        };
    }

    fn descend(&mut self, from: u32) {
        let lower = self
            .anchors
            .iter()
            .copied()
            .rev()
            .find(|&v| v + COARSE_STEP_MV <= from)
            .or_else(|| {
                self.anchors
                    .iter()
                    .copied()
                    .rev()
                    .find(|&v| v + STEP_MV <= from)
            })
            .or_else(|| self.anchors.first().copied().filter(|&v| v < from));
        if let Some(mv) = lower {
            self.test(Stage::FindVoltage, None, mv, 0);
        } else {
            // Even reaching the floor without a failure requires headroom.
            self.back_off(from);
        }
    }

    /// Narrow a coarse 50 mV failure bracket to at most STEP_MV (25 mV) before adding margin.
    fn bisect_voltage(&mut self) {
        let Some(low) = self.voltage_low else {
            return;
        };
        if self.voltage_high > low + if self.adaptive.is_some() { 12 } else { STEP_MV } {
            let mid = low + (self.voltage_high - low) / 2;
            if let Some(mv) = self
                .anchors
                .iter()
                .copied()
                .filter(|&v| v > low && v < self.voltage_high)
                .min_by_key(|&v| v.abs_diff(mid))
            {
                self.test(Stage::FindVoltage, None, mv, 0);
                return;
            }
        }
        self.back_off(low);
    }

    fn back_off(&mut self, from: u32) {
        if let Some(policy) = &self.adaptive {
            let floor = self
                .floor
                .iter()
                .map(|p| p.mv)
                .min()
                .unwrap_or(from)
                .max(from);
            if let Some(mv) = self
                .anchors
                .iter()
                .copied()
                .find(|&v| v >= floor + MARGIN_MV && policy.curve(v, self.clock).is_some())
            {
                if let Some(point) = self.floor.iter().find(|p| p.mv == mv) {
                    self.margin_passed(mv, point.score);
                } else {
                    self.test(Stage::CheckMargin, None, mv, 0);
                }
            } else {
                self.decision = Decision::KeepStock;
            }
            return;
        }
        if let Some(mv) = self
            .anchors
            .iter()
            .copied()
            .find(|&v| v >= from + MARGIN_MV)
        {
            self.test(Stage::CheckMargin, None, mv, 0);
        } else {
            self.decision = Decision::KeepStock;
        }
    }

    fn next_voltage(&self, mv: u32) -> Option<u32> {
        self.anchors.iter().copied().find(|&v| v >= mv + STEP_MV)
    }

    /// Keep clean FindVoltage readings at or above the margin so a post-failure reading
    /// never overwrites an already-measured anchor. When the margin lands on a lower anchor
    /// that FindVoltage stepped past (e.g. 815 mV below 825 mV), include it so Efficiency
    /// can use the true lowest safe voltage.
    fn margin_passed(&mut self, mv: u32, score: Score) {
        if self.improve {
            self.current = Some(Candidate {
                goal: None,
                mv,
                mhz: self.clock,
            });
            self.test(Stage::Verify, None, mv, 0);
            return;
        }
        let clean: Vec<Point> = self.floor.iter().copied().filter(|p| p.mv >= mv).collect();
        let already_measured = clean.iter().any(|p| p.mv == mv);
        self.points.extend(clean);
        if !already_measured {
            self.points.push(Point {
                mv,
                mhz: self.clock,
                score,
            });
        }
        self.probe(mv, self.clock + CLOCK_STEP);
    }

    // Only propose a boost after screening a harder point at lower voltage AND
    // higher frequency. The exact proposed pair is then screened separately.
    fn probe(&mut self, mv: u32, target: u32) {
        if self.adaptive.is_some() {
            return self.adaptive_probe(mv, target);
        }
        if self.explore
            && self.failed_probes < 2
            && target <= self.stock_clock + MAX_BOOST
            && target + CLOCK_RESERVE <= MAX_CORE_CLOCK_MHZ
            && self.next_voltage(mv).is_some()
        {
            self.clock = target + CLOCK_RESERVE;
            self.test(Stage::ProbeClock, None, mv, 0);
        } else {
            self.end_screening();
        }
    }

    fn record_point(&mut self, mv: u32, score: Score) {
        self.points.push(Point {
            mv,
            mhz: self.clock,
            score,
        });
        // Higher points only draw more power, which neither Performance nor Balanced may use.
        let over_power = !score.within_power(self.stock);
        let adaptive_stop = self.adaptive.is_some()
            && (over_power
                || !adaptive::consistent(score, self.stock)
                || score
                    .temp_c
                    .zip(self.stock.temp_c)
                    .is_some_and(|(t, b)| t > b + 5.0));
        if (self.fast && over_power) || adaptive_stop {
            self.end_screening();
        } else {
            self.probe(mv, self.clock + CLOCK_STEP);
        }
    }

    fn eligible(&self, goal: Goal, p: &Point) -> bool {
        !self
            .unstable
            .iter()
            .any(|&(mv, mhz)| p.mhz >= mhz && p.mv < mv + MARGIN_MV)
            && !self.rejected.contains(&(goal, p.mv, p.mhz))
            && self.qualifies(goal, p.score, self.stock)
    }

    /// Ties go to the lower voltage, so goals with equal readings share one verification.
    fn best_by(&self, goal: Goal, better: impl Fn(&Point, &Point) -> bool) -> Option<Point> {
        let mut sorted = self.points.clone();
        sorted.sort_by_key(|p| (p.mv, p.mhz));
        sorted
            .into_iter()
            .filter(|p| self.eligible(goal, p))
            .reduce(|a, b| if better(&b, &a) { b } else { a })
    }

    fn balanced_budget(&self) -> Option<f64> {
        let low = self
            .points
            .iter()
            .filter(|p| self.eligible(Goal::Efficiency, p))
            .map(|p| p.score.watts)
            .reduce(f64::min)?;
        let high = self
            .winner(Goal::Performance)
            .map_or(self.stock.watts, |p| p.score.watts);
        Some((low + high) / 2.0)
    }
    fn winner(&self, goal: Goal) -> Option<Point> {
        let fastest = |b: &Point, a: &Point| {
            if self.adaptive.is_some()
                || self.hardened
                    && b.mhz != a.mhz
                    && (a.score.fps - b.score.fps).abs() <= a.score.fps * 0.005
            {
                adaptive::faster(b, a)
            } else {
                b.score.fps > a.score.fps
            }
        };
        match goal {
            // At Stock speed, lower voltage physically draws less power. Preferring lower
            // voltage over a single screening watt reading prevents a noisy power spike
            // (observed at 825 mV in run 3) from pushing Efficiency up to a higher voltage.
            Goal::Efficiency if self.adaptive.is_some() => {
                self.best_by(goal, |b, a| b.score.watts < a.score.watts)
            }
            Goal::Efficiency => self.best_by(goal, |b, a| b.mv < a.mv),
            Goal::Performance => self.best_by(goal, fastest),
            Goal::Balanced => {
                // Anchor the low end of the power budget to the lowest measured wattage among
                // eligible Efficiency points so a post-failure watt spike at the lowest voltage
                // cannot inflate Balanced's power budget.
                let budget = self.balanced_budget()?;
                self.best_by(goal, |b, a| {
                    b.score.watts <= budget && (a.score.watts > budget || fastest(b, a))
                })
                .filter(|p| p.score.watts <= budget)
            }
        }
    }

    /// Memory is tuned once, at the Performance point: the hottest, fastest settings.
    /// The sweep starts with a bandwidth-only baseline at Stock memory and then tries the
    /// card's limit. If the limit fails or doesn't gain, it steps by +1000 MHz below the limit
    /// and backtracks +500 MHz only if a coarse step fails or stops gaining.
    fn end_screening(&mut self) {
        self.explore = false;
        if self.memory_limit >= MEMORY_STEP_MHZ
            && self.memory_point.is_none()
            && self
                .queue
                .iter()
                .any(|g| g.needs_boost() && (self.adaptive.is_none() || *g == Goal::Performance))
            && let Some(point) = self.winner(Goal::Performance)
        {
            self.memory_point = Some((point.mv, point.mhz));
            self.memory_base = Some(point.score);
            self.memory_refine = false;
            self.clock = point.mhz;
            self.test(Stage::TuneMemory, None, point.mv, 0);
            return;
        }
        self.next_goal();
    }

    /// The highest offset the memory steps may try.
    fn memory_max(&self) -> i32 {
        let limit = (self.memory_limit / MEMORY_STEP_MHZ) * MEMORY_STEP_MHZ;
        self.memory_ceiling.map_or(limit, |c| c.min(limit))
    }

    /// The limit failed or didn't gain: step up from Stock memory, staying below it.
    fn memory_fallback(&mut self, limit: i32) {
        self.memory_ceiling = Some(limit - MEMORY_STEP_MHZ);
        let next = MEMORY_COARSE_STEP_MHZ.min(self.memory_max());
        let (mv, _) = self.memory_point.expect("memory point");
        if next > 0 {
            self.test(Stage::TuneMemory, None, mv, next);
        } else {
            self.end_memory();
        }
    }

    fn refine_or_end_memory(&mut self, failed_offset: i32) {
        if !self.memory_refine
            && let Some((best_offset, _)) = self.memory
            && failed_offset - best_offset > MEMORY_STEP_MHZ
        {
            self.memory_refine = true;
            let (mv, _) = self.memory_point.expect("memory point");
            self.test(Stage::TuneMemory, None, mv, best_offset + MEMORY_STEP_MHZ);
        } else {
            self.end_memory();
        }
    }

    /// Keep the offset with the last real bandwidth gain. Stock memory wins ties.
    fn end_memory(&mut self) {
        self.memory_offset = self.memory.take().map_or(0, |(offset, score)| {
            if self.adaptive.is_some()
                && self.memory_base.is_some_and(|base| {
                    score.watts > self.stock.watts
                        || !adaptive::consistent(score, base)
                        || (score.fps <= base.fps * 1.01 && score.watts > base.watts * 1.02)
                })
            {
                0
            } else {
                offset
            }
        });
        self.next_goal();
    }

    /// Efficiency keeps Stock memory, which draws the least power.
    fn memory_for(&self, goal: Goal) -> i32 {
        match goal {
            Goal::Efficiency => 0,
            Goal::Balanced if self.adaptive.is_some() => 0,
            Goal::Balanced if self.hardened => self
                .balanced_memory
                .map_or(self.memory_offset, |(offset, _)| offset),
            _ => self.memory_offset,
        }
    }

    fn next_goal(&mut self) {
        while let Some(&goal) = self.queue.first() {
            let Some(point) = self.winner(goal) else {
                self.queue.remove(0);
                self.attempts = 0;
                continue;
            };
            let memory = if self.sweep.is_some() && self.memory_point != Some((point.mv, point.mhz))
            {
                0
            } else {
                self.memory_for(goal)
            };
            let profile_matches = |r: &Recommendation| {
                adaptive::target(&r.profile) == Some((point.mv, point.mhz))
                    && r.profile.memory
                        == if memory > 0 {
                            MemorySpec::OffsetMhz(memory)
                        } else {
                            MemorySpec::Stock
                        }
            };
            // Settings verified for an earlier goal are not tested again.
            if let Some(index) = self.results.iter().position(profile_matches) {
                let measured = self.results[index].measured;
                let shared = if self.adaptive.is_some() || self.hardened {
                    self.acceptable(Some(goal), measured)
                } else {
                    goal.accepts(measured, self.bench)
                };
                if shared {
                    self.results[index].goals.push(goal);
                    self.queue.remove(0);
                    self.attempts = 0;
                } else {
                    self.rejected.push((goal, point.mv, point.mhz));
                }
                continue;
            }
            self.current = Some(Candidate {
                goal: Some(goal),
                mv: point.mv,
                mhz: point.mhz,
            });
            self.clock = point.mhz;
            self.test(Stage::Verify, Some(goal), point.mv, memory);
            return;
        }
        self.decision = if self.results.is_empty() {
            Decision::KeepStock
        } else {
            Decision::Recommend {
                stock: self.bench,
                results: self.results.clone(),
            }
        };
    }

    fn acceptable(&self, goal: Option<Goal>, score: Score) -> bool {
        // Compare relative savings because screening and the benchmark draw different power.
        if (self.adaptive.is_some() || self.hardened && self.reviewed.is_none())
            && goal == Some(Goal::Balanced)
            && self.balanced_budget().is_none_or(|budget| {
                score.watts / self.bench.watts > budget / self.stock.watts * 1.02
            })
        {
            return false;
        }

        if let Some(base) = self.bench.section_fps
            && !score.section_fps.is_some_and(|fps| {
                fps.iter()
                    .zip(base)
                    .all(|(f, b)| f.is_finite() && *f >= 0.97 * b)
            })
        {
            return false;
        }
        if let Some(low) = self.bench.one_pct_low_fps
            && !score
                .one_pct_low_fps
                .is_some_and(|v| v.is_finite() && v >= low * 0.97)
        {
            return false;
        }
        if self.hardened && self.reviewed.is_some() {
            return improved(score, self.bench);
        }
        match goal {
            Some(goal) => self.qualifies(goal, score, self.bench),
            None => improved(score, self.bench),
        }
    }

    fn clearly_acceptable(&self, goal: Option<Goal>, score: Score) -> bool {
        if self.adaptive.is_some()
            && score
                .temp_c
                .zip(self.bench.temp_c)
                .is_none_or(|(t, b)| (t - b).abs() > 5.0)
        {
            return false;
        }
        if let Some(base) = self.bench.section_fps
            && !score.section_fps.is_some_and(|fps| {
                fps.iter()
                    .zip(base)
                    .all(|(f, b)| f.is_finite() && *f >= 0.99 * b)
            })
        {
            return false;
        }
        if let Some(low) = self.bench.one_pct_low_fps
            && !score.one_pct_low_fps.is_some_and(|v| v >= low)
        {
            return false;
        }
        if self.hardened && self.reviewed.is_some() {
            return clearly_improved(score, self.bench);
        }
        match goal {
            Some(goal) => goal.clearly_accepts(score, self.bench),
            None => clearly_improved(score, self.bench),
        }
    }

    fn finish_goal(&mut self, trial: &Trial, mut measured: Score) {
        if let Some(sweep) = &self.sweep
            && matches!(trial.profile.memory,MemorySpec::OffsetMhz(n) if n>0)
        {
            sweep.annotate(&mut measured);
        }
        self.results.push(Recommendation {
            goals: trial
                .goal
                .filter(|_| !(self.hardened && self.reviewed.is_some()))
                .into_iter()
                .collect(),
            profile: trial.profile.clone(),
            measured,
        });
        self.current = None;
        if self.adaptive.is_some() {
            self.consolidate();
        }
        if self.improve {
            self.queue.clear();
        } else {
            self.queue.remove(0);
        }
        self.attempts = 0;
        self.next_goal();
    }

    pub fn advance(&mut self, trial: &Trial, evidence: Evidence) -> Result<(), SearchError> {
        if !matches!(&self.decision, Decision::Test(expected) if expected == trial) {
            return Err(SearchError::UnexpectedTrial);
        }
        let Some((mv, _)) = adaptive::target(&trial.profile) else {
            return Err(SearchError::UnexpectedTrial);
        };
        let offset = match trial.profile.memory {
            MemorySpec::OffsetMhz(v) => v,
            _ => 0,
        };
        let score = match evidence {
            Evidence::Passed(s) if trial.valid_score(s) => s,
            Evidence::Unstable => {
                self.reject(trial, mv, offset, true);
                return Ok(());
            }
            _ => {
                self.decision = Decision::Interrupted;
                return Ok(());
            }
        };
        match trial.stage {
            Stage::FindVoltage => {
                self.floor.push(Point {
                    mv,
                    mhz: self.clock,
                    score,
                });
                self.voltage_high = mv;
                if self.voltage_low.is_some() {
                    self.bisect_voltage();
                } else {
                    self.descend(mv);
                }
            }
            Stage::CheckMargin => self.margin_passed(mv, score),
            Stage::CheckBoost => self.record_point(mv, score),
            Stage::ProbeClock => {
                self.clock = self
                    .adaptive
                    .as_ref()
                    .map_or(self.clock - CLOCK_RESERVE, |p| p.pending_clock);
                let next = self.next_voltage(mv).expect("probe requires headroom");
                self.test(Stage::CheckBoost, None, next, 0);
            }
            Stage::TuneMemory if self.sweep.is_some() => self.advance_memory(offset, Some(score)),
            Stage::TuneMemory => {
                let max_offset = self.memory_max();
                let (mv, _) = self.memory_point.expect("memory point");
                if offset == 0 {
                    let base = self.memory_base.expect("memory base score");
                    let merged = Score {
                        bandwidth_gbs: score.bandwidth_gbs,
                        ..base
                    };
                    self.memory = Some((0, merged));
                    if self.limit_first && max_offset > MEMORY_COARSE_STEP_MHZ {
                        self.limit_probe = true;
                        self.test(Stage::TuneMemory, None, mv, max_offset);
                        return Ok(());
                    }
                    let next = MEMORY_COARSE_STEP_MHZ.min(max_offset);
                    if next > 0 {
                        self.test(Stage::TuneMemory, None, mv, next);
                    } else {
                        self.end_memory();
                    }
                    return Ok(());
                }
                if self.hardened
                    && let Some(base) = self.memory_base
                {
                    let clean = adaptive::consistent(score, base) && !score.slower(base);
                    // A power miss on the highest clock need not disqualify a lower clock.
                    // Keep the better measured bandwidth, preferring less memory on ties.
                    if clean
                        && let Some((_, baseline)) = self.memory
                        && score.more_bandwidth(baseline)
                    {
                        if let Some((prev, _)) = self.balanced_memory {
                            self.lower_memory = Some(prev.min(offset));
                        }
                        if self.balanced_memory.is_none_or(|(prev, best)| {
                            score.more_bandwidth(best)
                                || offset < prev && !best.more_bandwidth(score)
                        }) {
                            self.balanced_memory = Some((offset, score));
                        }
                    }
                    if !clean || score.watts > self.stock.watts {
                        self.reject(trial, mv, offset, false);
                        return Ok(());
                    }
                }
                if let Some((limit, top)) = self.limit_candidate.take() {
                    let (_, base) = self.memory.expect("memory baseline");
                    self.memory = Some(
                        if score.more_bandwidth(base) && !top.more_bandwidth(score) {
                            (offset, score)
                        } else {
                            (limit, top)
                        },
                    );
                    self.end_memory();
                    return Ok(());
                }
                if std::mem::take(&mut self.limit_probe) {
                    // Keep the limit only for a real gain at no cost; otherwise step up below it.
                    match self.memory {
                        Some((_, base))
                            if score.more_bandwidth(base)
                                && !score.slower(base)
                                && !score.less_bandwidth(base) =>
                        {
                            if self.hardened {
                                self.limit_candidate = Some((offset, score));
                                self.test(
                                    Stage::TuneMemory,
                                    None,
                                    mv,
                                    offset - MEMORY_COARSE_STEP_MHZ,
                                );
                            } else {
                                self.memory = Some((offset, score));
                                self.end_memory();
                            }
                        }
                        _ => self.memory_fallback(offset),
                    }
                    return Ok(());
                }
                match self.memory {
                    // Past the stable range, error retries can cost bandwidth before
                    // anything crashes. Backtrack +500 MHz if we stepped by +1000.
                    Some((_, best)) if score.slower(best) || score.less_bandwidth(best) => {
                        self.refine_or_end_memory(offset);
                        return Ok(());
                    }
                    Some((_, best)) if score.more_bandwidth(best) => {
                        self.memory = Some((offset, score));
                        if self.memory_refine {
                            self.end_memory();
                            return Ok(());
                        }
                    }
                    Some(_) => {
                        self.refine_or_end_memory(offset);
                        return Ok(());
                    }
                    None => {
                        self.end_memory();
                        return Ok(());
                    }
                }
                let next = (offset + MEMORY_COARSE_STEP_MHZ).min(max_offset);
                if next > offset {
                    self.test(Stage::TuneMemory, None, mv, next);
                } else {
                    self.end_memory();
                }
            }
            Stage::Verify => {
                if offset > 0
                    && self
                        .sweep
                        .as_mut()
                        .is_some_and(|s| !s.verify(offset, score, self.stock))
                {
                    self.reject(trial, mv, offset, false);
                } else {
                    self.test(Stage::Compare, trial.goal, mv, offset);
                }
            }
            Stage::Compare => {
                if !self.acceptable(trial.goal, score) {
                    self.reject(trial, mv, offset, false);
                } else if self.clearly_acceptable(trial.goal, score) {
                    self.finish_goal(trial, score);
                } else {
                    self.comparison = Some(score);
                    self.test(Stage::Confirm, trial.goal, mv, offset);
                }
            }
            Stage::Confirm => {
                let first = self
                    .comparison
                    .take()
                    .expect("comparison precedes confirmation");
                if !self.acceptable(trial.goal, score) {
                    self.reject(trial, mv, offset, false);
                    return Ok(());
                }
                self.finish_goal(
                    trial,
                    Score {
                        clock_mhz: first
                            .clock_mhz
                            .zip(score.clock_mhz)
                            .filter(|_| self.hardened)
                            .map(|(a, b)| a.midpoint(b)),
                        temp_c: first
                            .temp_c
                            .zip(score.temp_c)
                            .filter(|_| self.hardened)
                            .map(|(a, b)| a.max(b)),
                        section_fps: first
                            .section_fps
                            .zip(score.section_fps)
                            .map(|(a, b)| std::array::from_fn(|i| (a[i] + b[i]) * 0.5)),
                        one_pct_low_fps: first
                            .one_pct_low_fps
                            .zip(score.one_pct_low_fps)
                            .map(|(a, b)| (a + b) * 0.5),
                        ..Score::new(
                            first.fps * 0.5 + score.fps * 0.5,
                            first.watts * 0.5 + score.watts * 0.5,
                        )
                    },
                );
            }
        }
        Ok(())
    }

    // Never replay a point that was in flight at a hard interruption. The journal
    // distinguishes this precaution from an observed instability.
    fn skip_interrupted(&mut self, trial: &Trial) -> Result<(), SearchError> {
        let Some((max_mv, mhz)) = adaptive::target(&trial.profile) else {
            return Err(SearchError::UnexpectedTrial);
        };
        let offset = match trial.profile.memory {
            MemorySpec::OffsetMhz(mhz) => mhz,
            _ => 0,
        };
        if self.recheck {
            // Require full verification nearby without reporting a measured instability.
            self.failures.push((max_mv, mhz, offset));
            if trial.stage == Stage::TuneMemory && self.limit_candidate.take().is_some() {
                // Losing the lower comparison cannot establish that the higher limit is safe.
                self.balanced_memory = None;
                self.lower_memory = None;
                self.memory_fallback(offset);
                return Ok(());
            }
        }
        if self.hardened
            && matches!(trial.stage, Stage::Verify | Stage::Compare | Stage::Confirm)
            && let Some(candidate) = self.current
        {
            // Exclude the interrupted point across goals without inventing a failure band.
            for goal in Goal::ALL {
                self.rejected.push((goal, candidate.mv, candidate.mhz));
            }
            self.lower_memory = None;
        }
        if trial.stage == Stage::ProbeClock {
            self.end_screening();
        } else {
            self.reject(
                trial,
                max_mv,
                if self.hardened
                    && matches!(trial.stage, Stage::Verify | Stage::Compare | Stage::Confirm)
                {
                    0
                } else {
                    offset
                },
                !self.hardened,
            );
        }
        Ok(())
    }

    fn requeue_results(&mut self, invalid: impl Fn(&TuningProfile) -> bool) {
        if self.recheck {
            self.results.retain(|result| {
                if invalid(&result.profile) {
                    self.queue.extend(result.goals.iter().copied());
                    false
                } else {
                    true
                }
            });
        }
    }

    /// `unstable`: the trial failed or was cut short, not just missed a target.
    fn reject(&mut self, trial: &Trial, mv: u32, offset: i32, unstable: bool) {
        self.comparison = None;
        if unstable && let Some((_, mhz)) = adaptive::target(&trial.profile) {
            self.failures.push((mv, mhz, offset));
        }
        if self.reviewed.is_some() {
            self.decision = Decision::KeepStock;
            return;
        }
        match trial.stage {
            Stage::ProbeClock => {
                self.failed_probes += 1;
                let next = self.next_voltage(mv).expect("probe requires headroom");
                let target = self
                    .adaptive
                    .as_ref()
                    .map_or(self.clock - CLOCK_RESERVE, |p| p.pending_clock);
                self.probe(next, target);
            }
            Stage::CheckBoost => self.end_screening(),
            Stage::TuneMemory if self.sweep.is_some() => {
                if offset == 0 {
                    self.unstable.push((mv, self.clock));
                }
                self.advance_memory(offset, None)
            }
            Stage::TuneMemory => {
                if self.recheck && offset == 0 {
                    if unstable {
                        self.unstable.push((mv, self.clock));
                    } else {
                        self.rejected
                            .extend(Goal::ALL.map(|goal| (goal, mv, self.clock)));
                    }
                }
                if unstable && self.balanced_memory.is_some_and(|(m, _)| m >= offset) {
                    self.balanced_memory = None;
                    self.lower_memory = None;
                }
                if let Some(top) = self.limit_candidate.take() {
                    if unstable {
                        self.memory_fallback(offset);
                    } else {
                        self.memory = Some(top);
                        self.end_memory();
                    }
                } else if std::mem::take(&mut self.limit_probe) {
                    self.memory_fallback(offset);
                } else if offset > 0 {
                    self.refine_or_end_memory(offset);
                } else {
                    self.end_memory();
                }
            }
            Stage::FindVoltage => {
                self.points.clear();
                self.voltage_low = Some(mv);
                self.bisect_voltage();
            }
            Stage::CheckMargin => {
                self.points.clear();
                self.back_off(mv);
            }
            Stage::Verify | Stage::Compare | Stage::Confirm => {
                let Some(candidate) = self.current else {
                    self.decision = Decision::KeepStock;
                    return;
                };
                if offset > 0 {
                    // A comparison outside budget can try a lower screened offset once.
                    // An actual failure rules out memory for the remaining goals.
                    if !unstable
                        && candidate.goal == Some(Goal::Balanced)
                        && let Some(lower) = self.lower_memory.take().filter(|n| *n < offset)
                    {
                        self.test(Stage::Verify, candidate.goal, mv, lower);
                        return;
                    }
                    if unstable {
                        self.memory_offset = 0;
                        self.balanced_memory = None;
                        self.requeue_results(
                            |p| matches!(p.memory, MemorySpec::OffsetMhz(n) if n > 0),
                        );
                    }
                    self.test(Stage::Verify, candidate.goal, mv, 0);
                    return;
                }
                let Some(goal) = candidate.goal else {
                    self.decision = Decision::KeepStock;
                    return;
                };
                if unstable {
                    self.unstable.push((candidate.mv, candidate.mhz));
                    self.requeue_results(|p| {
                        adaptive::target(p).is_some_and(|(mv, mhz)| {
                            mhz >= candidate.mhz && mv < candidate.mv + MARGIN_MV
                        })
                    });
                } else {
                    self.rejected.push((goal, candidate.mv, candidate.mhz));
                }
                self.current = None;
                self.attempts += 1;
                if self.attempts >= ATTEMPTS {
                    self.queue.remove(0);
                    self.attempts = 0;
                }
                self.next_goal();
            }
        }
    }
}

#[cfg(test)]
mod tests;

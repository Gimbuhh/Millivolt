//! Pure Auto-tune search. No hardware, service calls, persistence or automatic retries.
//! The caller supplies measured Stock data and returns evidence for each requested trial.
pub mod recovery;

use crate::{analysis::SINGLE_RUN_NOISE_PCT, stock_profile};
use millivolt_shared::{
    CurveSpec, MAX_CAP_MV, MAX_CORE_CLOCK_MHZ, MAX_MEM_OFFSET_MHZ, MIN_CAP_MV, MIN_CORE_CLOCK_MHZ,
    MemorySpec, ProfileId, ReferenceCurveDocument, TuningProfile, WorkloadScene, validate_profile,
};
use serde::{Deserialize, Serialize};

const MARGIN_MV: u32 = 20;
const STEP_MV: u32 = 25;
pub(crate) const MEMORY_STEP_MHZ: i32 = 500;
const CLOCK_STEP: u32 = 60;
const CLOCK_RESERVE: u32 = 30;
const MAX_BOOST: u32 = 300;
/// The card is already warm from screening when verification starts: on the reference card
/// every verification minute read the same temperature and clock from minute one (2026-12-13).
const VERIFY_MINUTES: u32 = 5;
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
    pub fps: f64,
    pub watts: f64,
    /// Median core clock and highest GPU temperature of the scored load. They explain a
    /// reading and are never ranked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_c: Option<f32>,
    /// Memory throughput of the bandwidth load in GB/s. Only memory trials measure it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bandwidth_gbs: Option<f64>,
}

impl Score {
    pub const fn new(fps: f64, watts: f64) -> Self {
        Self {
            fps,
            watts,
            clock_mhz: None,
            temp_c: None,
            bandwidth_gbs: None,
        }
    }
    fn valid(self) -> bool {
        [self.fps, self.watts, self.fps / self.watts]
            .into_iter()
            .all(|v| v.is_finite() && v > 0.0)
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
    /// Verification order. Balanced is the recommended result.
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
            Self::Performance => score.faster(stock) && score.within_power(stock),
        }
    }
}

/// Rough length of a search in minutes, for the start screen. Measured on the reference card
/// in the second live run (2026-12-13): the Stock measurement took about 7 minutes, each
/// screening trial about 70 seconds and each result about 16 (its check plus two benchmarks).
/// It assumes the memory sweep runs. Failed settings add time; shared results save some.
pub fn estimated_minutes(goals: &[Goal]) -> u32 {
    const STOCK: u32 = 7;
    const VOLTAGE: u32 = 11;
    const CLOCK: u32 = 12;
    const MEMORY: u32 = 8;
    const RESULT: u32 = 6 + VERIFY_MINUTES + 5;
    if goals.is_empty() {
        return 0;
    }
    let boost = if goals.iter().any(|g| g.needs_boost()) {
        CLOCK + MEMORY
    } else {
        0
    };
    let results = Goal::ALL.iter().filter(|g| goals.contains(g)).count() as u32;
    STOCK + VOLTAGE + boost + results * RESULT
}

/// Improve stability adds voltage, so it may not save power. It must not cost speed or
/// exceed Stock's power.
fn improved(score: Score, stock: Score) -> bool {
    !score.slower(stock) && score.within_power(stock)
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
}

impl Trial {
    pub fn scene(&self) -> WorkloadScene {
        WorkloadScene::ColdCurrent
    }

    /// Every screening minute includes all four loads. Compare is a benchmark.
    pub fn stress_minutes(&self) -> Option<u32> {
        match self.stage {
            Stage::Verify => Some(VERIFY_MINUTES),
            Stage::Compare | Stage::Confirm => None,
            _ => Some(1),
        }
    }

    /// Memory trials add the bandwidth load after the stress minute.
    pub fn measures_bandwidth(&self) -> bool {
        self.stage == Stage::TuneMemory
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
#[derive(Clone, Debug, PartialEq)]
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
    /// Stock's 1-minute screening, the yardstick for screening points.
    stock: Score,
    /// Stock's benchmark, the yardstick for the comparisons.
    bench: Score,
    anchors: Vec<u32>,
    clock: u32,
    stock_clock: u32,
    improve: bool,
    explore: bool,
    failed_probes: u8,
    /// Passing FindVoltage points at the Stock clock, kept for ranking once the margin is known.
    floor: Vec<Point>,
    points: Vec<Point>,
    /// Points that failed verification. They also rule out harder settings nearby.
    unstable: Vec<(u32, u32)>,
    /// Points whose comparisons missed a goal's target.
    rejected: Vec<(Goal, u32, u32)>,
    memory_limit: i32,
    memory_point: Option<(u32, u32)>,
    /// The best offset so far and its reading, while the sweep runs.
    memory: Option<(i32, Score)>,
    /// The offset Balanced and Performance use once the sweep has ended.
    memory_offset: i32,
    queue: Vec<Goal>,
    attempts: u8,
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
            stock,
            bench,
            anchors,
            clock: sustained_mhz,
            stock_clock: sustained_mhz,
            improve: false,
            explore: true,
            failed_probes: 0,
            floor: Vec::new(),
            points: Vec::new(),
            unstable: Vec::new(),
            rejected: Vec::new(),
            memory_limit: memory_limit.unwrap_or(0).clamp(0, MAX_MEM_OFFSET_MHZ),
            memory_point: None,
            memory: None,
            memory_offset: 0,
            queue: Goal::ALL.to_vec(),
            attempts: 0,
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

    /// Recheck a previous recommendation at a higher voltage with stock memory.
    /// No new search below the reported problem point.
    pub fn improve_stability(
        reference: &ReferenceCurveDocument,
        stock: Score,
        bench: Score,
        sustained_mhz: u32,
        previous: &TuningProfile,
    ) -> Result<Self, SearchError> {
        let CurveSpec::Custom {
            max_mv,
            mhz_at_max: Some(clock),
        } = previous.curve
        else {
            return Err(SearchError::InvalidCurve);
        };
        let mut search = Self::start(reference, stock, bench, sustained_mhz, None)?;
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

    fn test(&mut self, stage: Stage, goal: Option<Goal>, mv: u32, memory: i32) {
        let mut profile = stock_profile();
        profile.id = ProfileId::new("auto-tune").expect("fixed profile ID");
        profile.name = "Auto-tuned".into();
        profile.description.clear();
        profile.curve = CurveSpec::Custom {
            max_mv: mv,
            mhz_at_max: Some(self.clock),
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
            .find(|&v| v + STEP_MV <= from)
            .or_else(|| self.anchors.first().copied().filter(|&v| v < from));
        if let Some(mv) = lower {
            self.test(Stage::FindVoltage, None, mv, 0);
        } else {
            // Even reaching the floor without a failure requires headroom.
            self.back_off(from);
        }
    }

    fn back_off(&mut self, from: u32) {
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

    /// The margin point always follows a failure, and the first reading after a driver
    /// reset can be off (815 mV once drew 28 W more than 825 mV). Rank the clean FindVoltage
    /// readings at or above the margin instead, and the margin point only without them.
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
        if clean.is_empty() {
            self.points.push(Point {
                mv,
                mhz: self.clock,
                score,
            });
        } else {
            self.points.extend(clean);
        }
        self.probe(mv, self.clock + CLOCK_STEP);
    }

    // Only propose a boost after screening a harder point at lower voltage AND
    // higher frequency. The exact proposed pair is then screened separately.
    fn probe(&mut self, mv: u32, target: u32) {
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
        self.probe(mv, self.clock + CLOCK_STEP);
    }

    fn eligible(&self, goal: Goal, p: &Point) -> bool {
        !self
            .unstable
            .iter()
            .any(|&(mv, mhz)| p.mhz >= mhz && p.mv < mv + MARGIN_MV)
            && !self.rejected.contains(&(goal, p.mv, p.mhz))
            && goal.accepts(p.score, self.stock)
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

    fn winner(&self, goal: Goal) -> Option<Point> {
        let fastest = |b: &Point, a: &Point| b.score.fps > a.score.fps;
        match goal {
            Goal::Efficiency => self.best_by(goal, |b, a| b.score.watts < a.score.watts),
            Goal::Performance => self.best_by(goal, fastest),
            Goal::Balanced => {
                let low = self.winner(Goal::Efficiency)?.score.watts;
                let high = self
                    .winner(Goal::Performance)
                    .map_or(self.stock.watts, |p| p.score.watts);
                let budget = (low + high) / 2.0;
                self.best_by(goal, |b, a| {
                    b.score.watts <= budget && (a.score.watts > budget || fastest(b, a))
                })
                .filter(|p| p.score.watts <= budget)
            }
        }
    }

    /// Memory is tuned once, at the Performance point: the hottest, fastest settings.
    /// The sweep starts at Stock memory to measure the bandwidth it is compared with.
    fn end_screening(&mut self) {
        self.explore = false;
        if self.memory_limit >= MEMORY_STEP_MHZ
            && self.memory_point.is_none()
            && self.queue.iter().any(|g| g.needs_boost())
            && let Some(point) = self.winner(Goal::Performance)
        {
            self.memory_point = Some((point.mv, point.mhz));
            self.clock = point.mhz;
            self.test(Stage::TuneMemory, None, point.mv, 0);
            return;
        }
        self.next_goal();
    }

    /// Keep the offset with the last real bandwidth gain. Stock memory wins ties.
    fn end_memory(&mut self) {
        self.memory_offset = self.memory.take().map_or(0, |(offset, _)| offset);
        self.next_goal();
    }

    /// Efficiency keeps Stock memory, which draws the least power.
    fn memory_for(&self, goal: Goal) -> i32 {
        match goal {
            Goal::Efficiency => 0,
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
            let memory = self.memory_for(goal);
            let profile_matches = |r: &Recommendation| {
                r.profile.curve
                    == CurveSpec::Custom {
                        max_mv: point.mv,
                        mhz_at_max: Some(point.mhz),
                    }
                    && r.profile.memory
                        == if memory > 0 {
                            MemorySpec::OffsetMhz(memory)
                        } else {
                            MemorySpec::Stock
                        }
            };
            // Settings verified for an earlier goal are not tested again.
            if let Some(index) = self.results.iter().position(profile_matches) {
                if goal.accepts(self.results[index].measured, self.bench) {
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
        match goal {
            Some(goal) => goal.accepts(score, self.bench),
            None => improved(score, self.bench),
        }
    }

    pub fn advance(&mut self, trial: &Trial, evidence: Evidence) -> Result<(), SearchError> {
        if !matches!(&self.decision, Decision::Test(expected) if expected == trial) {
            return Err(SearchError::UnexpectedTrial);
        }
        let CurveSpec::Custom { max_mv: mv, .. } = trial.profile.curve else {
            return Err(SearchError::UnexpectedTrial);
        };
        let offset = match trial.profile.memory {
            MemorySpec::OffsetMhz(v) => v,
            _ => 0,
        };
        let score = match evidence {
            Evidence::Passed(s) if s.valid() => s,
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
                self.descend(mv);
            }
            Stage::CheckMargin => self.margin_passed(mv, score),
            Stage::CheckBoost => self.record_point(mv, score),
            Stage::ProbeClock => {
                self.clock -= CLOCK_RESERVE;
                let next = self.next_voltage(mv).expect("probe requires headroom");
                self.test(Stage::CheckBoost, None, next, 0);
            }
            Stage::TuneMemory => {
                match self.memory {
                    None => self.memory = Some((offset, score)),
                    // Past the stable range, error retries can cost bandwidth before
                    // anything crashes. Stop at the first loss.
                    Some((_, best)) if score.slower(best) || score.less_bandwidth(best) => {
                        self.end_memory();
                        return Ok(());
                    }
                    Some((_, best)) if score.more_bandwidth(best) => {
                        self.memory = Some((offset, score));
                    }
                    Some(_) => {}
                }
                let next = offset + MEMORY_STEP_MHZ;
                if next <= self.memory_limit {
                    let (mv, _) = self.memory_point.expect("memory point");
                    self.test(Stage::TuneMemory, None, mv, next);
                } else {
                    self.end_memory();
                }
            }
            Stage::Verify => self.test(Stage::Compare, trial.goal, mv, offset),
            Stage::Compare => {
                if self.acceptable(trial.goal, score) {
                    self.comparison = Some(score);
                    self.test(Stage::Confirm, trial.goal, mv, offset);
                } else {
                    self.reject(trial, mv, offset, false);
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
                self.results.push(Recommendation {
                    goals: trial.goal.into_iter().collect(),
                    profile: trial.profile.clone(),
                    measured: Score::new(
                        first.fps * 0.5 + score.fps * 0.5,
                        first.watts * 0.5 + score.watts * 0.5,
                    ),
                });
                self.current = None;
                if self.improve {
                    self.queue.clear();
                } else {
                    self.queue.remove(0);
                }
                self.attempts = 0;
                self.next_goal();
            }
        }
        Ok(())
    }

    // Never replay a point that was in flight at a hard interruption. The journal
    // distinguishes this precaution from an observed instability.
    fn skip_interrupted(&mut self, trial: &Trial) -> Result<(), SearchError> {
        let CurveSpec::Custom { max_mv, .. } = trial.profile.curve else {
            return Err(SearchError::UnexpectedTrial);
        };
        let offset = match trial.profile.memory {
            MemorySpec::OffsetMhz(mhz) => mhz,
            _ => 0,
        };
        if trial.stage == Stage::ProbeClock {
            self.end_screening();
        } else {
            self.reject(trial, max_mv, offset, true);
        }
        Ok(())
    }

    /// `unstable`: the trial failed or was cut short, not just missed a target.
    fn reject(&mut self, trial: &Trial, mv: u32, offset: i32, unstable: bool) {
        self.comparison = None;
        match trial.stage {
            Stage::ProbeClock => {
                self.failed_probes += 1;
                let next = self.next_voltage(mv).expect("probe requires headroom");
                self.probe(next, self.clock - CLOCK_RESERVE);
            }
            Stage::CheckBoost => self.end_screening(),
            Stage::TuneMemory => self.end_memory(),
            Stage::FindVoltage | Stage::CheckMargin => {
                self.points.clear();
                self.back_off(mv);
            }
            Stage::Verify | Stage::Compare | Stage::Confirm => {
                let Some(candidate) = self.current else {
                    self.decision = Decision::KeepStock;
                    return;
                };
                if offset > 0 {
                    // Retry without memory. Memory that fails here is unsafe for every goal.
                    if unstable {
                        self.memory_offset = 0;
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

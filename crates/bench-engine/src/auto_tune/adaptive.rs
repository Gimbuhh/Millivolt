//! Candidate selection for new adaptive searches. No measurements come from history.
use super::*;
use millivolt_shared::adaptive::{generate, request};

pub(super) struct Policy {
    reference: ReferenceCurveDocument,
    pub(super) pending_clock: u32,
}
impl Policy {
    pub(super) fn new(reference: &ReferenceCurveDocument) -> Self {
        Self {
            reference: reference.clone(),
            pending_clock: 0,
        }
    }
    pub(super) fn curve(&self, mv: u32, mhz: u32) -> Option<CurveSpec> {
        let mut profile = stock_profile();
        profile.curve = request(&self.reference, mv, mhz).ok()?;
        generate(&self.reference, &profile).ok()?;
        Some(profile.curve)
    }
}
pub(super) fn target(p: &TuningProfile) -> Option<(u32, u32)> {
    match p.curve {
        CurveSpec::Custom {
            max_mv,
            mhz_at_max: Some(mhz),
        }
        | CurveSpec::AdaptiveV1 {
            max_mv,
            mhz_at_max: mhz,
            ..
        } => Some((max_mv, mhz)),
        _ => None,
    }
}

pub(super) fn consistent(score: Score, base: Score) -> bool {
    base.one_pct_low_fps
        .is_none_or(|low| score.one_pct_low_fps.is_some_and(|v| v >= low * 0.97))
}

pub(super) fn faster(b: &Point, a: &Point) -> bool {
    if (b.score.fps - a.score.fps).abs() > a.score.fps * 0.01 {
        return b.score.fps > a.score.fps;
    }
    if let Some((x, y)) = b.score.one_pct_low_fps.zip(a.score.one_pct_low_fps)
        && (x - y).abs() > y * 0.01
    {
        return x > y;
    }
    b.score.watts < a.score.watts
}
impl Search {
    /// Select only observed bins. A compatible prior can change the first probe,
    /// but a failure still brackets the entire region above it.
    pub fn adaptive(
        reference: &ReferenceCurveDocument,
        stock: Score,
        bench: Score,
        sustained: u32,
        limit: Option<i32>,
        goals: &[Goal],
        hint: Option<u32>,
    ) -> Result<Self, SearchError> {
        if !(MIN_CORE_CLOCK_MHZ..=MAX_CORE_CLOCK_MHZ).contains(&sustained)
            || reference.curve.len() > 512
        {
            return Err(SearchError::InvalidCurve);
        }
        let clock = reference
            .curve
            .iter()
            .find(|p| p.mhz >= sustained)
            .ok_or(SearchError::InvalidCurve)?
            .mhz;
        let mut search =
            Self::start(reference, stock, bench, sustained, limit)?.for_goals(goals)?;
        let policy = Policy::new(reference);
        search
            .anchors
            .retain(|&mv| policy.curve(mv, clock).is_some());
        if search.anchors.is_empty() {
            return Err(SearchError::InvalidCurve);
        }
        search.clock = clock;
        search.stock_clock = clock;
        search.adaptive = Some(policy);
        search.sweep = Some(memory::Sweep::default());
        let ceiling = search.voltage_high;
        let start = hint
            .filter(|&mv| search.anchors.contains(&mv) && mv + STEP_MV <= ceiling)
            .unwrap_or(ceiling.saturating_sub(100));
        let mv = *search
            .anchors
            .iter()
            .min_by_key(|v| v.abs_diff(start))
            .unwrap();
        search.test(Stage::FindVoltage, None, mv, 0);
        Ok(search)
    }

    pub(super) fn adaptive_probe(&mut self, from: u32, target: u32) {
        if !self.explore || self.failed_probes >= 2 || target > self.stock_clock + MAX_BOOST {
            return self.end_screening();
        }
        let policy = self.adaptive.as_ref().unwrap();
        let cap = self.stock_clock + MAX_BOOST;
        // Reduce the step near the upper boundary when the coarse bin has no support.
        for desired in [target, target.saturating_sub(CLOCK_STEP / 2)] {
            let Some(clock) = policy
                .reference
                .curve
                .iter()
                .find(|p| p.mhz >= desired && p.mhz <= cap)
                .map(|p| p.mhz)
            else {
                continue;
            };
            if self.points.iter().any(|p| p.mhz >= clock) {
                continue;
            }
            let Some(probe) = policy
                .reference
                .curve
                .iter()
                .find(|p| p.mhz >= clock + CLOCK_RESERVE)
                .map(|p| p.mhz)
            else {
                continue;
            };
            for &mv in self.anchors.iter().filter(|&&v| v >= from) {
                let Some(next) = self.next_voltage(mv) else {
                    break;
                };
                if policy.curve(mv, probe).is_some() && policy.curve(next, clock).is_some() {
                    self.adaptive.as_mut().unwrap().pending_clock = clock;
                    self.clock = probe;
                    self.test(Stage::ProbeClock, None, mv, 0);
                    return;
                }
            }
        }
        self.end_screening();
    }
    pub(super) fn qualifies(&self, goal: Goal, score: Score, base: Score) -> bool {
        if self.adaptive.is_none() {
            return goal.accepts(score, base);
        }
        if !consistent(score, base) || score.fps < base.fps * 0.99 {
            return false;
        }
        match goal {
            Goal::Performance => score.fps > base.fps * 1.01 && score.watts <= base.watts,
            _ => score.saves_power(base),
        }
    }
    pub(super) fn consolidate(&mut self) {
        let Some(last) = self.results.last() else {
            return;
        };
        let Some(&goal) = last.goals.first() else {
            return;
        };
        let score = last.measured;
        let prior = self.results[..self.results.len() - 1].iter().position(|r| {
            let other = r.measured;
            (score.fps - other.fps).abs() <= score.fps * 0.01
                && (score.watts - other.watts).abs() <= score.watts * 0.02
                && score
                    .one_pct_low_fps
                    .zip(other.one_pct_low_fps)
                    .is_some_and(|(x, y)| (x - y).abs() <= x * 0.01)
                && self.acceptable(Some(goal), other)
                && (goal != Goal::Efficiency || r.profile.memory == MemorySpec::Stock)
        });
        if let Some(i) = prior {
            self.results.pop();
            self.results[i].goals.push(goal);
        }
    }
}

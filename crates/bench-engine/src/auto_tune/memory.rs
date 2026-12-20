//! Adaptive memory search. Compare every step with the same core at Stock memory.
use super::*;

#[derive(Default)]
pub(super) struct Sweep {
    pub(super) hint: Option<i32>,
    baseline: Option<Score>,
    best: Option<(i32, Score)>,
    confirming: bool,
    refining: bool,
    verified: Option<f64>,
}

fn rendering_ok(score: Score, base: Score, stock: Score) -> bool {
    score.fps >= base.fps * 0.99
        && adaptive::consistent(score, base)
        && score.watts <= stock.watts
        && (score.watts <= base.watts * 1.02
            || score.fps > base.fps * 1.01
            || score
                .bandwidth_gbs
                .zip(base.bandwidth_gbs)
                .is_some_and(|(new, old)| new / score.watts > 1.01 * old / base.watts))
}

impl Sweep {
    // All offsets are positive multiples of the fine step. Never cross a failed
    // point, even when the device advertises a higher ceiling.
    fn observe(
        &mut self,
        offset: i32,
        reading: Option<Score>,
        core: Score,
        stock: Score,
        limit: i32,
    ) -> Option<i32> {
        let ceiling = limit / MEMORY_STEP_MHZ * MEMORY_STEP_MHZ;
        if offset == 0 {
            let bandwidth = reading.filter(|s| s.valid_bandwidth())?.bandwidth_gbs;
            self.baseline = Some(Score {
                bandwidth_gbs: bandwidth,
                ..core
            });
            let step = if self.hint == Some(MEMORY_STEP_MHZ) {
                MEMORY_STEP_MHZ
            } else {
                MEMORY_COARSE_STEP_MHZ
            };
            return (ceiling > 0).then_some(step.min(ceiling));
        }
        let base = self.baseline?;
        let (previous, best) = self.best.unwrap_or((0, base));
        let confirmed = std::mem::take(&mut self.confirming);
        let Some(score) = reading.filter(|s| {
            s.valid_bandwidth()
                && s.more_bandwidth(best)
                && rendering_ok(*s, base, stock)
                && s.fps >= best.fps * 0.99
                && adaptive::consistent(*s, best)
        }) else {
            if !self.refining && offset - previous > MEMORY_STEP_MHZ {
                self.refining = true;
                return Some(previous + MEMORY_STEP_MHZ);
            }
            return None;
        };
        let gain = score.bandwidth_gbs? / best.bandwidth_gbs?;
        // A small gain must clear the threshold in two complete independent cycles.
        if !confirmed && (gain <= 1.02 || score.fps < base.fps * 0.995) {
            self.confirming = true;
            return Some(offset);
        }
        self.best = Some((offset, score));
        if self.refining || offset >= ceiling {
            return None;
        }
        let step = if gain <= 1.02
            || self
                .hint
                .is_some_and(|h| h > offset && h < offset + MEMORY_COARSE_STEP_MHZ)
        {
            MEMORY_STEP_MHZ
        } else {
            MEMORY_COARSE_STEP_MHZ
        };
        Some((offset + step).min(ceiling))
    }

    pub(super) fn verify(&mut self, offset: i32, score: Score, stock: Score) -> bool {
        let (Some(base), Some((selected, best))) = (self.baseline, self.best) else {
            return false;
        };
        if selected != offset
            || !score.valid_bandwidth()
            || !score.more_bandwidth(base)
            || score.less_bandwidth(best)
            || !rendering_ok(score, base, stock)
            || score.fps < best.fps * 0.99
            || !adaptive::consistent(score, best)
        {
            return false;
        }
        self.verified = score.bandwidth_gbs;
        true
    }

    pub(super) fn annotate(&self, measured: &mut Score) {
        measured.stock_memory_gbs = self.baseline.and_then(|s| s.bandwidth_gbs);
        measured.bandwidth_gbs = self.verified;
    }
}

impl Search {
    /// A compatible historical offset only changes probe spacing.
    pub fn with_memory_hint(mut self, hint: Option<i32>) -> Self {
        if let Some(sweep) = &mut self.sweep {
            sweep.hint =
                hint.filter(|&n| n > 0 && n <= self.memory_limit && n % MEMORY_STEP_MHZ == 0);
        }
        self
    }

    pub(super) fn advance_memory(&mut self, offset: i32, score: Option<Score>) {
        let sweep = self.sweep.as_mut().expect("adaptive memory policy");
        let (mv, _) = self.memory_point.expect("screened core");
        if let Some(next) = sweep.observe(
            offset,
            score,
            self.memory_base.expect("core evidence"),
            self.stock,
            self.memory_limit,
        ) {
            self.test(Stage::TuneMemory, None, mv, next);
        } else {
            self.memory_offset = sweep.best.map_or(0, |(offset, _)| offset);
            self.next_goal();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reading(bw: f64) -> Score {
        Score {
            one_pct_low_fps: Some(80.),
            bandwidth_gbs: Some(bw),
            ..Score::new(110., 210.)
        }
    }
    fn feed(s: &mut Sweep, n: i32, r: Option<Score>) -> Option<i32> {
        s.observe(n, r, reading(800.), Score::new(100., 250.), 2750)
    }
    #[test]
    fn borderline_needs_two_gains_at_the_same_offset() {
        let mut s = Sweep::default();
        assert_eq!(feed(&mut s, 0, Some(reading(800.))), Some(1000));
        assert_eq!(feed(&mut s, 1000, Some(reading(812.))), Some(1000));
        assert!(s.best.is_none());
        assert_eq!(feed(&mut s, 1000, Some(reading(806.))), Some(500));
        assert_eq!(feed(&mut s, 500, Some(reading(810.))), Some(500));
        assert_eq!(feed(&mut s, 500, Some(reading(811.))), None);
        assert_eq!(s.best.unwrap().0, 500);
    }
    #[test]
    fn scaling_history_never_skips_baseline_or_exceeds_device_limit() {
        let mut s = Sweep {
            hint: Some(500),
            ..Default::default()
        };
        assert_eq!(feed(&mut s, 0, Some(reading(800.))), Some(500));
        assert_eq!(feed(&mut s, 500, Some(reading(840.))), Some(1500));
        assert_eq!(feed(&mut s, 1500, Some(reading(880.))), Some(2500));
        assert_eq!(feed(&mut s, 2500, None), Some(2000));
        assert_eq!(feed(&mut s, 2000, Some(reading(900.))), None);
        assert_eq!(s.best.unwrap().0, 2000);
    }
    #[test]
    fn more_bandwidth_cannot_hide_regressions() {
        for r in [
            Score {
                fps: 107.,
                ..reading(920.)
            },
            Score {
                one_pct_low_fps: Some(75.),
                ..reading(920.)
            },
            Score {
                watts: 251.,
                ..reading(920.)
            },
            Score {
                bandwidth_gbs: None,
                ..reading(920.)
            },
            reading(800.),
        ] {
            let mut s = Sweep::default();
            feed(&mut s, 0, Some(reading(800.)));
            assert_eq!(feed(&mut s, 1000, Some(r)), Some(500));
            assert_eq!(feed(&mut s, 500, Some(r)), None);
            assert!(s.best.is_none());
        }
    }

    fn setup() -> Search {
        let mut r: ReferenceCurveDocument =
            serde_json::from_str(r#"{"gpuName":"test","gpuPciIds":"ids"}"#).unwrap();
        r.curve = (0..=100)
            .map(|i| millivolt_shared::StockCurvePoint {
                mv: 500 + i * 6,
                mhz: 180 + i * 30,
            })
            .collect();
        let stock = Score::new(100., 250.);
        let mut s = Search::adaptive(
            &r,
            stock,
            stock,
            2580,
            Some(1000),
            &[Goal::Performance],
            None,
        )
        .unwrap();
        s.points.push(Point {
            mv: 920,
            mhz: 2580,
            score: reading(800.),
        });
        s.end_screening();
        submit(
            &mut s,
            Stage::TuneMemory,
            0,
            Evidence::Passed(reading(800.)),
        );
        submit(
            &mut s,
            Stage::TuneMemory,
            1000,
            Evidence::Passed(reading(850.)),
        );
        s
    }
    fn submit(s: &mut Search, stage: Stage, n: i32, e: Evidence) {
        let Decision::Test(t) = s.decision().clone() else {
            panic!()
        };
        assert_eq!(t.stage, stage);
        assert_eq!(
            t.profile.memory,
            if n == 0 {
                MemorySpec::Stock
            } else {
                MemorySpec::OffsetMhz(n)
            }
        );
        if stage == Stage::Verify {
            assert_eq!(t.measures_bandwidth(), n > 0);
            assert_eq!(t.stress(), Some((5, StressCycle::Full)));
        }
        s.advance(&t, e).unwrap();
    }
    #[test]
    fn combined_failure_restarts_full_verification_without_memory() {
        for e in [
            Evidence::Unstable,
            Evidence::Passed(reading(810.)),
            Evidence::Passed(Score {
                fps: 99.,
                ..reading(850.)
            }),
        ] {
            let mut s = setup();
            submit(&mut s, Stage::Verify, 1000, e);
            assert!(s.results.is_empty());
            submit(
                &mut s,
                Stage::Verify,
                0,
                Evidence::Passed(Score::new(110., 210.)),
            );
            submit(
                &mut s,
                Stage::Compare,
                0,
                Evidence::Passed(Score::new(110., 210.)),
            );
            submit(
                &mut s,
                Stage::Confirm,
                0,
                Evidence::Passed(Score::new(110., 210.)),
            );
            assert_eq!(s.results[0].profile.memory, MemorySpec::Stock);
            assert_eq!(s.results[0].measured.stock_memory_gbs, None);
        }
    }
    #[test]
    fn archived_scaling_uses_final_bandwidth_and_matching_baseline() {
        let mut s = setup();
        submit(&mut s, Stage::Verify, 1000, Evidence::Passed(reading(849.)));
        for stage in [Stage::Compare, Stage::Confirm] {
            submit(
                &mut s,
                stage,
                1000,
                Evidence::Passed(Score::new(110., 210.)),
            );
        }
        let measured = s.results[0].measured;
        assert_eq!(measured.bandwidth_gbs, Some(849.));
        assert_eq!(measured.stock_memory_gbs, Some(800.));
    }
}

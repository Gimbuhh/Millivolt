use super::*;
use millivolt_shared::StockCurvePoint;

const STOCK: Score = Score::new(100., 250.);
const PASS: Evidence = Evidence::Passed(Score::new(100., 200.));

fn curve() -> ReferenceCurveDocument {
    let mut doc: ReferenceCurveDocument = serde_json::from_str("{}").unwrap();
    // A deliberately irregular grid, including a gap across the margin.
    doc.curve = [925, 900, 875, 869, 863, 850, 844, 837, 825, 800]
        .into_iter()
        .map(|mv| StockCurvePoint {
            mv,
            mhz: 2850 + mv - 925,
        })
        .collect();
    doc
}

fn new(memory: Option<i32>) -> Search {
    Search::start(&curve(), STOCK, STOCK, 2850, memory).unwrap()
}

fn score(fps: f64, watts: f64) -> Evidence {
    Evidence::Passed(Score::new(fps, watts))
}

fn fps(fps: f64) -> Evidence {
    score(fps, 205.)
}

fn bandwidth(gbs: f64) -> Evidence {
    Evidence::Passed(Score {
        bandwidth_gbs: Some(gbs),
        ..Score::new(110., 200.)
    })
}

fn pair(trial: &Trial) -> (u32, u32) {
    let CurveSpec::Custom {
        max_mv,
        mhz_at_max: Some(mhz),
    } = trial.profile.curve
    else {
        panic!()
    };
    (max_mv, mhz)
}

fn offset(trial: &Trial) -> i32 {
    match trial.profile.memory {
        MemorySpec::OffsetMhz(mhz) => mhz,
        _ => 0,
    }
}

/// These tests model a card without extra core headroom.
fn fail_probes(s: &mut Search) {
    while let Decision::Test(probe) = s.decision().clone() {
        if probe.stage != Stage::ProbeClock {
            break;
        }
        s.advance(&probe, Evidence::Unstable).unwrap();
    }
}

fn step(s: &mut Search, stage: Stage, mv: u32, memory: i32, evidence: Evidence) {
    fail_probes(s);
    let Decision::Test(t) = s.decision().clone() else {
        panic!("{:?}", s.decision())
    };
    assert_eq!((t.stage, pair(&t), offset(&t)), (stage, (mv, 2850), memory));
    assert_eq!(t.scene(), WorkloadScene::ColdCurrent);
    assert_eq!(
        t.measures_bandwidth(),
        stage == Stage::TuneMemory || stage == Stage::Verify && memory > 0
    );
    assert_eq!(
        t.stress(),
        match stage {
            Stage::Compare | Stage::Confirm => None,
            Stage::Verify => Some((5, StressCycle::Full)),
            Stage::TuneMemory if memory == 0 => Some((0, StressCycle::Screening)),
            _ => Some((1, StressCycle::Screening)),
        }
    );
    validate_profile(&t.profile, Some(&curve())).unwrap();
    s.advance(&t, evidence).unwrap();
    assert_eq!(s.advance(&t, evidence), Err(SearchError::UnexpectedTrial));
}

/// Verify and Compare one goal at `mv` / 2850 MHz (plus Confirm if Compare is borderline).
fn verify(s: &mut Search, goal: Goal, mv: u32, memory: i32, evidence: Evidence) {
    fail_probes(s);
    let Decision::Test(t) = s.decision().clone() else {
        panic!("{:?}", s.decision())
    };
    assert_eq!(t.goal, Some(goal));
    step(s, Stage::Verify, mv, memory, evidence);
    step(s, Stage::Compare, mv, memory, evidence);
    if matches!(s.decision(), Decision::Test(t) if t.stage == Stage::Confirm) {
        step(s, Stage::Confirm, mv, memory, evidence);
    }
}

fn results(s: &Search) -> Vec<(Vec<Goal>, (u32, u32), i32)> {
    let Decision::Recommend { results, .. } = s.decision() else {
        panic!("{:?}", s.decision())
    };
    results
        .iter()
        .map(|r| {
            let trial = Trial {
                stage: Stage::Verify,
                goal: None,
                profile: r.profile.clone(),
                cycle: StressCycle::Full,
                settle_early: false,
            };
            (r.goals.clone(), pair(&trial), offset(&trial))
        })
        .collect()
}

fn at_margin(memory: Option<i32>, evidence: Evidence) -> Search {
    let mut s = new(memory);
    // Coarse -50 mV descent from ceiling 925: 875 passes, 825 fails, bisects to 850 (passes),
    // leaving a 25 mV bracket [825, 850] -> CheckMargin at 850.
    step(&mut s, Stage::FindVoltage, 875, 0, evidence);
    step(&mut s, Stage::FindVoltage, 825, 0, Evidence::Unstable);
    step(&mut s, Stage::FindVoltage, 850, 0, evidence);
    s
}

#[test]
fn margin_rounds_up_and_a_second_failure_moves_it_again() {
    let mut s = at_margin(None, PASS);
    step(&mut s, Stage::CheckMargin, 850, 0, Evidence::Unstable);
    step(&mut s, Stage::CheckMargin, 875, 0, PASS);
    // No point is faster than Stock, so there is no Performance result.
    verify(&mut s, Goal::Balanced, 875, 0, PASS);
    assert_eq!(
        results(&s),
        [(vec![Goal::Balanced, Goal::Efficiency], (875, 2850), 0)]
    );
    let Decision::Recommend { results, .. } = s.decision() else {
        panic!()
    };
    let mut improved =
        Search::improve_stability(&curve(), STOCK, STOCK, 2850, &results[0].profile).unwrap();
    step(&mut improved, Stage::CheckMargin, 900, 0, PASS);
    step(&mut improved, Stage::Verify, 900, 0, Evidence::Unstable);
    assert_eq!(improved.decision(), &Decision::KeepStock);
}

#[test]
fn improve_stability_may_cost_power_but_not_speed() {
    let mut s = at_margin(None, PASS);
    step(&mut s, Stage::CheckMargin, 850, 0, PASS);
    let mut previous = stock_profile();
    previous.curve = CurveSpec::Custom {
        max_mv: 850,
        mhz_at_max: Some(2850),
    };
    let mut improved = Search::improve_stability(&curve(), STOCK, STOCK, 2850, &previous).unwrap();
    step(&mut improved, Stage::CheckMargin, 875, 0, PASS);
    // 252 W is slightly above Stock (250 W) within noise, so Improve stability runs Confirm.
    for stage in [Stage::Verify, Stage::Compare, Stage::Confirm] {
        step(&mut improved, stage, 875, 0, score(100., 252.));
    }
    assert_eq!(results(&improved), [(vec![], (875, 2850), 0)]);
}

#[test]
fn the_reading_right_after_a_failure_is_not_ranked() {
    let mut s = at_margin(None, PASS);
    // The margin point follows a driver reset and reads 40 W high.
    step(&mut s, Stage::CheckMargin, 850, 0, score(100., 240.));
    assert!(s.points.iter().all(|p| p.score.watts == 200.));
    assert_eq!(s.points.iter().map(|p| p.mv).min(), Some(850));
    verify(&mut s, Goal::Balanced, 850, 0, PASS);
    assert!(matches!(s.decision(), Decision::Recommend { .. }));
}

#[test]
fn a_failed_margin_check_drops_the_clean_readings_below_it() {
    let mut s = new(None);
    // Coarse 875 passes, 825 fails, bisect 850 fails -> bracket [850, 875] -> CheckMargin 875.
    step(&mut s, Stage::FindVoltage, 875, 0, PASS);
    step(&mut s, Stage::FindVoltage, 825, 0, Evidence::Unstable);
    step(&mut s, Stage::FindVoltage, 850, 0, Evidence::Unstable);
    step(&mut s, Stage::CheckMargin, 875, 0, Evidence::Unstable);
    // 875 mV failed its margin check, so its FindVoltage reading is no longer ranked.
    step(&mut s, Stage::CheckMargin, 900, 0, score(100., 210.));
    assert_eq!(s.points.len(), 1);
    assert_eq!((s.points[0].mv, s.points[0].score.watts), (900, 210.));
}

#[test]
fn without_a_clean_reading_the_margin_point_is_ranked() {
    // Coarse 875 fails, bisect 900 fails, leaving 920 mV as an unmeasured margin anchor.
    let mut doc = curve();
    doc.curve = [925, 920, 910, 900, 875]
        .into_iter()
        .map(|mv| StockCurvePoint {
            mv,
            mhz: 2850 + mv - 925,
        })
        .collect();
    let mut s = Search::start(&doc, STOCK, STOCK, 2850, None).unwrap();
    for expected in [875, 900] {
        let Decision::Test(t) = s.decision().clone() else {
            panic!()
        };
        assert_eq!((t.stage, pair(&t)), (Stage::FindVoltage, (expected, 2850)));
        s.advance(&t, Evidence::Unstable).unwrap();
    }
    let Decision::Test(t) = s.decision().clone() else {
        panic!()
    };
    assert_eq!((t.stage, pair(&t)), (Stage::CheckMargin, (920, 2850)));
    s.advance(&t, score(100., 210.)).unwrap();
    assert_eq!(s.points.len(), 1);
    assert_eq!((s.points[0].mv, s.points[0].score.watts), (920, 210.));
}

#[test]
fn memory_sweep_starts_at_stock_memory_and_stays_within_the_limit() {
    for (limit, offsets) in [
        (None, vec![]),
        (Some(499), vec![]),
        (Some(1499), vec![0, 1000, 500]),
        (Some(3000), vec![0, 3000, 1000, 500]),
        // The service's bound caps a higher device limit.
        (Some(6000), vec![0, 3500, 1000, 500]),
    ] {
        let fast = score(110., 200.);
        let mut s = at_margin(limit, fast);
        step(&mut s, Stage::CheckMargin, 850, 0, fast);
        for mhz in offsets {
            // Flat bandwidth: the limit gains nothing, coarse +1000 gains nothing, backtracks
            // once to +500, then ends.
            step(&mut s, Stage::TuneMemory, 850, mhz, bandwidth(900.));
        }
        // No measured bandwidth gain, so every goal uses Stock memory.
        verify(&mut s, Goal::Balanced, 850, 0, fast);
        assert_eq!(
            results(&s),
            [(Goal::ALL.to_vec(), (850, 2850), 0)],
            "{limit:?}"
        );
    }
}

#[test]
fn memory_keeps_the_last_real_bandwidth_gain_and_stops_at_a_loss() {
    let fast = score(110., 200.);
    let mut s = at_margin(Some(3000), fast);
    step(&mut s, Stage::CheckMargin, 850, 0, fast);
    // The limit loses bandwidth (error retries), coarse +1000 gains, +2000 drops bandwidth ->
    // backtracks to +1500 which gains again.
    for (mhz, gbs) in [
        (0, 900.),
        (3000, 800.),
        (1000, 955.),
        (2000, 800.),
        (1500, 990.),
    ] {
        step(&mut s, Stage::TuneMemory, 850, mhz, bandwidth(gbs));
    }
    verify(&mut s, Goal::Balanced, 850, 1500, fast);
    // Efficiency keeps Stock memory, which draws the least power.
    verify(&mut s, Goal::Efficiency, 850, 0, fast);
    assert_eq!(
        results(&s),
        [
            (vec![Goal::Balanced, Goal::Performance], (850, 2850), 1500),
            (vec![Goal::Efficiency], (850, 2850), 0),
        ]
    );
}

#[test]
fn memory_that_fails_verification_is_dropped_for_every_goal() {
    let fast = score(110., 200.);
    let mut s = at_margin(Some(1000), fast);
    step(&mut s, Stage::CheckMargin, 850, 0, fast);
    for (mhz, gbs) in [(0, 900.), (1000, 1000.)] {
        step(&mut s, Stage::TuneMemory, 850, mhz, bandwidth(gbs));
    }
    step(&mut s, Stage::Verify, 850, 1000, Evidence::Unstable);
    verify(&mut s, Goal::Balanced, 850, 0, fast);
    assert_eq!(results(&s), [(Goal::ALL.to_vec(), (850, 2850), 0)]);
}

#[test]
fn bad_memory_data_or_missing_bandwidth_never_counts_as_a_gain() {
    let fast = score(110., 200.);
    let mut s = at_margin(Some(1000), fast);
    step(&mut s, Stage::CheckMargin, 850, 0, fast);
    step(&mut s, Stage::TuneMemory, 850, 0, bandwidth(900.));
    // Missing bandwidth at +1000 is no gain -> backtracks to +500 which is unstable.
    step(&mut s, Stage::TuneMemory, 850, 1000, fast);
    step(&mut s, Stage::TuneMemory, 850, 500, Evidence::Unstable);
    verify(&mut s, Goal::Balanced, 850, 0, fast);
}

#[test]
fn comparisons_need_more_than_noise() {
    // 2 % less power is within the noise of the power reading.
    let mut s = at_margin(None, PASS);
    step(&mut s, Stage::CheckMargin, 850, 0, PASS);
    step(&mut s, Stage::Verify, 850, 0, PASS);
    step(&mut s, Stage::Compare, 850, 0, score(100., 245.));
    // The next candidate is tried once more; a borderline Compare triggers Confirm.
    step(&mut s, Stage::Verify, 875, 0, PASS);
    step(&mut s, Stage::Compare, 875, 0, score(99.5, 220.));
    step(&mut s, Stage::Confirm, 875, 0, score(96., 200.));
    // Efficiency had no failures of its own and starts with the best point again.
    verify(&mut s, Goal::Efficiency, 850, 0, PASS);
    assert_eq!(results(&s), [(vec![Goal::Efficiency], (850, 2850), 0)]);
}

#[test]
fn no_failure_still_requires_headroom_and_a_power_saving() {
    let mut s = new(Some(0));
    for mv in [875, 825, 800] {
        step(&mut s, Stage::FindVoltage, mv, 0, PASS);
    }
    step(&mut s, Stage::CheckMargin, 825, 0, PASS);
    step(&mut s, Stage::Verify, 825, 0, PASS);
    step(&mut s, Stage::Compare, 825, 0, Evidence::Passed(STOCK));
    step(&mut s, Stage::Verify, 875, 0, PASS);
    step(&mut s, Stage::Compare, 875, 0, Evidence::Passed(STOCK));
    // Efficiency tries the same settings; a borderline Compare triggers Confirm which fails.
    for mv in [825, 875] {
        step(&mut s, Stage::Verify, mv, 0, PASS);
        step(&mut s, Stage::Compare, mv, 0, score(99.5, 220.));
        step(&mut s, Stage::Confirm, mv, 0, Evidence::Passed(STOCK));
    }
    assert_eq!(s.decision(), &Decision::KeepStock);
}

#[test]
fn interruptions_are_not_instability() {
    for e in [Evidence::Inconclusive, fps(f64::NAN), fps(0.)] {
        let mut s = new(None);
        step(&mut s, Stage::FindVoltage, 875, 0, e);
        assert_eq!(s.decision(), &Decision::Interrupted);
    }
}

#[test]
fn refuses_missing_or_ambiguous_baselines() {
    let mut doc = curve();
    assert!(Search::start(&doc, STOCK, STOCK, 3000, None).is_err());
    let none = Score { watts: 0., ..STOCK };
    assert!(Search::start(&doc, none, STOCK, 2850, None).is_err());
    assert!(Search::start(&doc, STOCK, none, 2850, None).is_err());
    doc.curve.push(doc.curve[0].clone());
    assert!(Search::start(&doc, STOCK, STOCK, 2850, None).is_err());
    doc.curve.clear();
    assert!(Search::start(&doc, STOCK, STOCK, 2850, None).is_err());
}

#[test]
fn every_failure_boundary_terminates_within_service_limits() {
    for threshold in 790..=930 {
        let mut s = new(Some(i32::MAX));
        for _ in 0..60 {
            let Decision::Test(t) = s.decision().clone() else {
                break;
            };
            validate_profile(&t.profile, Some(&curve())).unwrap();
            let (mv, _) = pair(&t);
            let evidence = match t.stage {
                _ if mv <= threshold => Evidence::Unstable,
                Stage::TuneMemory => bandwidth(900. + f64::from(offset(&t)) / 10.),
                _ => score(110., 200.),
            };
            s.advance(&t, evidence).unwrap();
        }
        match s.decision() {
            Decision::Recommend { results, .. } => {
                for r in results {
                    let CurveSpec::Custom { max_mv, .. } = r.profile.curve else {
                        panic!()
                    };
                    assert!(max_mv > threshold);
                }
            }
            Decision::KeepStock => (),
            other => panic!("{threshold}: {other:?}"),
        }
    }
}

fn doc_for_boost() -> ReferenceCurveDocument {
    let mut doc = curve();
    doc.curve = (800..=1000)
        .step_by(25)
        .map(|mv| StockCurvePoint { mv, mhz: 1850 + mv })
        .collect();
    doc
}

/// Every pair's reading in screening and in the comparisons.
fn boosted(mv: u32, mhz: u32) -> Evidence {
    match (mv, mhz) {
        (_, 2850) => PASS,
        (900, 2910) => fps(102.),
        (925, 2970) => score(107., 212.),
        (950, 3030) => score(108., 236.),
        (975, 3090) => score(115., 260.),
        _ => panic!("unexpected pair {mv}/{mhz}"),
    }
}

/// Runs to the end, failing FindVoltage at 850 mV, and lists the verified pairs.
fn simulate_boost(
    verify: impl Fn(Stage, (u32, u32)) -> Option<Evidence>,
) -> (Search, Vec<(Goal, u32, u32)>) {
    let (s, verified, _) = simulate_goals(&Goal::ALL, None, verify);
    (s, verified)
}

/// [`simulate_boost`] for the chosen goals, also listing every stage tested.
fn simulate_goals(
    goals: &[Goal],
    memory: Option<i32>,
    verify: impl Fn(Stage, (u32, u32)) -> Option<Evidence>,
) -> (Search, Vec<(Goal, u32, u32)>, Vec<Stage>) {
    let mut s = Search::start(&doc_for_boost(), STOCK, STOCK, 2850, memory)
        .unwrap()
        .for_goals(goals)
        .unwrap();
    let mut verified = Vec::new();
    let mut stages = Vec::new();
    for _ in 0..80 {
        let Decision::Test(t) = s.decision().clone() else {
            break;
        };
        stages.push(t.stage);
        let (mv, mhz) = pair(&t);
        let evidence = match t.stage {
            Stage::TuneMemory => bandwidth(900. + f64::from(offset(&t)) / 10.),
            Stage::FindVoltage if mv <= 850 => Evidence::Unstable,
            Stage::ProbeClock => PASS,
            Stage::Verify => {
                verified.push((t.goal.unwrap(), mv, mhz));
                verify(t.stage, (mv, mhz)).unwrap_or_else(|| boosted(mv, mhz))
            }
            stage => verify(stage, (mv, mhz)).unwrap_or_else(|| boosted(mv, mhz)),
        };
        s.advance(&t, evidence).unwrap();
    }
    (s, verified, stages)
}

#[test]
fn only_the_chosen_goals_are_verified() {
    let boost = |stages: &[Stage]| {
        stages
            .iter()
            .filter(|s| matches!(s, Stage::ProbeClock | Stage::CheckBoost | Stage::TuneMemory))
            .count()
    };
    // Efficiency alone skips the clock and memory search.
    let (s, verified, stages) = simulate_goals(&[Goal::Efficiency], Some(1000), |_, _| None);
    assert_eq!(verified, [(Goal::Efficiency, 875, 2850)]);
    assert_eq!(boost(&stages), 0);
    assert!(matches!(s.decision(), Decision::Recommend { results, .. } if results.len() == 1));
    // Balanced alone still ranks against the other goals' screening readings.
    let (_, verified, stages) = simulate_goals(&[Goal::Balanced], Some(1000), |_, _| None);
    assert_eq!(verified, [(Goal::Balanced, 925, 2970)]);
    assert!(stages.contains(&Stage::TuneMemory));
    // Two goals, verified in the usual order whatever order they were chosen in.
    let (_, verified, _) =
        simulate_goals(&[Goal::Performance, Goal::Efficiency], None, |_, _| None);
    assert_eq!(
        verified,
        [
            (Goal::Efficiency, 875, 2850),
            (Goal::Performance, 950, 3030)
        ]
    );
    assert_eq!(
        Search::start(&doc_for_boost(), STOCK, STOCK, 2850, None)
            .unwrap()
            .for_goals(&[])
            .err(),
        Some(SearchError::NoGoals)
    );
}

#[test]
fn the_estimate_follows_the_chosen_goals() {
    assert_eq!(estimated_minutes(&[]), 0);
    assert_eq!(estimated_minutes(&[Goal::Efficiency]), 17);
    assert_eq!(estimated_minutes(&[Goal::Balanced]), 30);
    assert_eq!(estimated_minutes(&[Goal::Balanced, Goal::Efficiency]), 38);
    assert_eq!(estimated_minutes(&Goal::ALL), 46);
}

#[test]
fn the_second_live_run_keeps_the_full_memory_offset() {
    // Bandwidth readings from the reference card at 965 mV / 2992 MHz (2026-12-13). The limit
    // takes two stress trials after the 5-second Stock baseline; the earlier +1000 MHz steps
    // took three.
    let fast = score(110., 200.);
    let mut s = at_margin(Some(3000), fast);
    step(&mut s, Stage::CheckMargin, 850, 0, fast);
    for (mhz, gbs) in [(0, 781.5), (3000, 926.0), (2000, 882.2)] {
        step(&mut s, Stage::TuneMemory, 850, mhz, bandwidth(gbs));
    }
    verify(&mut s, Goal::Balanced, 850, 3000, fast);
}

#[test]
fn lower_memory_offset_wins_when_the_limit_regresses() {
    let fast = score(110., 200.);
    let mut s = at_margin(Some(3000), fast);
    step(&mut s, Stage::CheckMargin, 850, 0, fast);
    for (offset, gbs) in [(0, 780.), (3000, 850.), (2000, 890.)] {
        step(&mut s, Stage::TuneMemory, 850, offset, bandwidth(gbs));
    }
    verify(&mut s, Goal::Balanced, 850, 2000, fast);
}
#[test]
fn balanced_rechecks_a_lower_offset_when_the_limit_exceeds_its_budget() {
    let fast = score(110., 200.);
    let mut s = at_margin(Some(3000), fast);
    step(&mut s, Stage::CheckMargin, 850, 0, fast);
    for (mhz, gbs) in [(0, 780.), (3000, 920.), (2000, 880.)] {
        step(&mut s, Stage::TuneMemory, 850, mhz, bandwidth(gbs));
    }
    step(&mut s, Stage::Verify, 850, 3000, fast);
    step(&mut s, Stage::Compare, 850, 3000, score(110., 235.));
    verify(&mut s, Goal::Balanced, 850, 2000, fast);
}
#[test]
fn a_failed_memory_limit_steps_up_below_it() {
    let fast = score(110., 200.);
    let mut s = at_margin(Some(3000), fast);
    step(&mut s, Stage::CheckMargin, 850, 0, fast);
    step(&mut s, Stage::TuneMemory, 850, 0, bandwidth(781.5));
    step(&mut s, Stage::TuneMemory, 850, 3000, Evidence::Unstable);
    // Steps never reach the failed limit: +2500 is the highest left.
    for (mhz, gbs) in [(1000, 831.7), (2000, 882.2), (2500, 905.0)] {
        step(&mut s, Stage::TuneMemory, 850, mhz, bandwidth(gbs));
    }
    verify(&mut s, Goal::Balanced, 850, 2500, fast);
}

#[test]
fn an_earlier_checkpoint_keeps_the_memory_steps() {
    let fast = score(110., 200.);
    let mut s = at_margin(Some(3000), fast).memory_ladder();
    step(&mut s, Stage::CheckMargin, 850, 0, fast);
    for (mhz, gbs) in [(0, 781.5), (1000, 831.7), (2000, 882.2), (3000, 926.0)] {
        step(&mut s, Stage::TuneMemory, 850, mhz, bandwidth(gbs));
    }
    verify(&mut s, Goal::Balanced, 850, 3000, fast);
}

#[test]
fn run_three_efficiency_picks_lowest_safe_voltage_despite_watt_spike() {
    // Run 3 (2026-12-13): 825 mV had a transient +14 W screening spike (233.9 W vs 850 mV's
    // 220.3 W), while CheckMargin passed cleanly at 815 mV (202.4 W). Even if 815 mV itself
    // spiked to 232.7 W (as in runs 1 & 2), Efficiency still picks 815 mV and Balanced stays
    // anchored to the lowest clean wattage (205.3 W).
    for (mv815_w, mv825_w) in [(202.4, 233.9), (232.7, 205.3)] {
        let mut s = new(None);
        s.stock = Score::new(614.8, 292.2);
        s.points = [
            (815, 2700, 615.9, mv815_w),
            (825, 2700, 611.8, mv825_w),
            (850, 2700, 613.4, 220.3),
            (865, 2760, 627.4, 223.5),
            (890, 2820, 635.3, 239.4),
            (915, 2880, 646.9, 261.1),
            (940, 2940, 654.8, 280.5),
            (965, 3000, 664.5, 292.3),
        ]
        .into_iter()
        .map(|(mv, mhz, fps, watts)| Point {
            mv,
            mhz,
            score: Score::new(fps, watts),
        })
        .collect();
        assert_eq!(s.winner(Goal::Efficiency).unwrap().mv, 815);
        assert_eq!(s.winner(Goal::Balanced).unwrap().mv, 890);
        // 965 mV drew 0.1 W more than Stock, within the measurement noise.
        assert_eq!(s.winner(Goal::Performance).unwrap().mv, 965);
    }
}

#[test]
fn borderline_comparison_runs_confirm_while_clear_pass_skips_it() {
    // Clear pass: Balanced at 105 FPS / 200 W vs Stock 100 / 250 finishes right after Compare.
    let mut clear = at_margin(None, PASS);
    step(&mut clear, Stage::CheckMargin, 850, 0, PASS);
    step(&mut clear, Stage::Verify, 850, 0, PASS);
    step(&mut clear, Stage::Compare, 850, 0, score(105., 200.));
    assert!(matches!(clear.decision(), Decision::Recommend { .. }));

    // Borderline pass: 99.5 FPS / 220 W is within 1x noise of Stock thresholds -> runs Confirm.
    let mut borderline = at_margin(None, PASS);
    step(&mut borderline, Stage::CheckMargin, 850, 0, PASS);
    step(&mut borderline, Stage::Verify, 850, 0, PASS);
    step(&mut borderline, Stage::Compare, 850, 0, score(99.5, 220.));
    step(&mut borderline, Stage::Confirm, 850, 0, score(100.5, 218.));
    let Decision::Recommend { results, .. } = borderline.decision() else {
        panic!()
    };
    assert_eq!(results[0].measured, Score::new(100., 219.));
}

#[test]
fn performance_allows_power_within_the_noise_of_stock() {
    // The two supervised M12 runs (2026-12-18) read Performance at +1.1 % and +1.2 % of
    // Stock's power: the same power as far as the readings can tell (2026-12-18 decision).
    let stock = Score::new(485.7, 289.8);
    let p = Goal::Performance;
    assert!(p.accepts(Score::new(519.6, 292.9), stock));
    assert!(!p.accepts(Score::new(519.6, 296.0), stock));
    // Above Stock's power, even within the noise, a second comparison has to agree.
    assert!(!p.clearly_accepts(Score::new(519.6, 292.9), stock));
    assert!(p.clearly_accepts(Score::new(519.6, 289.8), stock));
    // Results say so instead of showing +1.1 %.
    assert!(same_power_as_stock((292.9 / 289.8 - 1.0) * 100.0));
    assert!(same_power_as_stock(-2.0) && !same_power_as_stock(-2.5));
    assert!(!same_power_as_stock(2.1));
}

#[test]
fn each_goal_gets_its_own_verified_profile() {
    let (s, verified) = simulate_boost(|_, _| None);
    // Efficiency: least power at Stock speed. Performance: fastest within Stock's power
    // (975 mV draws more). Balanced: fastest within (200 + 236) / 2 = 218 W.
    assert_eq!(
        verified,
        [
            (Goal::Balanced, 925, 2970),
            (Goal::Efficiency, 875, 2850),
            (Goal::Performance, 950, 3030)
        ]
    );
    let Decision::Recommend { stock, results } = s.decision() else {
        panic!()
    };
    assert_eq!(*stock, STOCK);
    assert_eq!(results[0].measured, Score::new(107., 212.));
    let improved =
        Search::improve_stability(&doc_for_boost(), STOCK, STOCK, 2850, &results[0].profile)
            .unwrap();
    let Decision::Test(t) = improved.decision() else {
        panic!()
    };
    assert_eq!(pair(t), (950, 2970));
}

#[test]
fn a_failed_verification_rules_out_harder_settings_nearby() {
    let (_, verified) = simulate_boost(|stage, pair| {
        (stage == Stage::Verify && pair == (925, 2970)).then_some(Evidence::Unstable)
    });
    // Balanced falls back to 900 mV / 2910 MHz. 950 mV at 3030 MHz is 25 mV above the
    // failure, outside its margin, so Performance keeps it.
    assert_eq!(
        verified,
        [
            (Goal::Balanced, 925, 2970),
            (Goal::Balanced, 900, 2910),
            (Goal::Efficiency, 875, 2850),
            (Goal::Performance, 950, 3030),
        ]
    );
}

#[test]
fn an_interrupted_comparison_skips_without_recording_a_failure() {
    let mut s = at_margin(None, PASS);
    step(&mut s, Stage::CheckMargin, 850, 0, PASS);
    step(&mut s, Stage::Verify, 850, 0, PASS);
    let Decision::Test(t) = s.decision().clone() else {
        panic!()
    };
    s.skip_interrupted(&t).unwrap();
    assert!(s.unstable.is_empty());
    assert!(s.rejected.contains(&(Goal::Balanced, 850, 2850)));
    step(&mut s, Stage::Verify, 875, 0, PASS);
}

#[test]
fn illustrative_tradeoff_spreads_the_three_goals() {
    let stock = Score::new(140., 280.);
    let samples = [
        (140., 195.),
        (143., 207.),
        (148., 220.),
        (150., 245.),
        (151., 265.),
    ];
    for (goal, index) in [
        (Goal::Efficiency, 0),
        (Goal::Balanced, 2),
        (Goal::Performance, 4),
    ] {
        let mut s = new(None);
        s.stock = stock;
        s.points = samples
            .iter()
            .enumerate()
            .map(|(i, &(fps, watts))| Point {
                mv: 875 + 25 * i as u32,
                mhz: [2850, 2910, 3000, 3060, 3090][i],
                score: Score::new(fps, watts),
            })
            .collect();
        assert_eq!(s.winner(goal).unwrap().mv, s.points[index].mv);
    }
}

#[test]
fn the_first_live_run_now_spreads_the_goals() {
    // Screening readings from the reference card (2026-12-12), against a Stock screening
    // estimated from the FindVoltage points at the Stock clock.
    let mut s = new(None);
    s.stock = Score::new(600., 298.);
    s.points = [
        (825, 2692, 612.4, 205.3),
        (850, 2692, 612.1, 215.4),
        (865, 2752, 627.1, 227.8),
        (890, 2812, 634.8, 237.4),
        (915, 2872, 646.1, 260.5),
        (940, 2932, 655.3, 281.3),
        (965, 2992, 663.1, 288.7),
    ]
    .into_iter()
    .map(|(mv, mhz, fps, watts)| Point {
        mv,
        mhz,
        score: Score::new(fps, watts),
    })
    .collect();
    let mv = |goal| s.winner(goal).unwrap().mv;
    assert_eq!(
        (
            mv(Goal::Efficiency),
            mv(Goal::Balanced),
            mv(Goal::Performance)
        ),
        (825, 890, 965)
    );
}

#[test]
fn repeated_probe_failures_end_exploration() {
    let mut s = new(None);
    let mut failures = 0;
    for _ in 0..20 {
        let Decision::Test(t) = s.decision().clone() else {
            break;
        };
        let e = if t.stage == Stage::ProbeClock {
            failures += 1;
            Evidence::Unstable
        } else {
            PASS
        };
        s.advance(&t, e).unwrap();
    }
    assert_eq!(failures, 2);
    assert!(matches!(s.decision(), Decision::Recommend { .. }));
}

#[test]
fn section_regressions_cannot_hide_behind_the_route_average() {
    let mut search = new(None);
    search.bench.section_fps = Some([100.; 5]);
    let mut candidate = Score::new(search.bench.fps * 1.1, search.bench.watts * 0.9);
    assert!(!search.acceptable(None, candidate));
    candidate.section_fps = Some([110., 110., 96., 110., 110.]);
    assert!(!search.acceptable(None, candidate));
    candidate.section_fps = Some([110., 110., 98., 110., 110.]);
    assert!(search.acceptable(None, candidate));
    assert!(!search.clearly_acceptable(None, candidate));
}
#[test]
fn faster_throughput_cannot_hide_a_low_fps_regression() {
    let mut search = new(None);
    search.bench.one_pct_low_fps = Some(100.);
    let mut candidate = Score::new(search.bench.fps * 1.1, search.bench.watts * 0.9);
    assert!(!search.acceptable(None, candidate));
    candidate.one_pct_low_fps = Some(96.);
    assert!(!search.acceptable(None, candidate));
    candidate.one_pct_low_fps = Some(98.);
    assert!(search.acceptable(None, candidate));
    assert!(!search.clearly_acceptable(None, candidate));
}

#[test]
fn adaptive_ranking_requires_frame_quality_and_rechecks_thermal_drift() {
    let mut search = new(None);
    search.adaptive = Some(adaptive::Policy::new(&curve()));
    search.stock.one_pct_low_fps = Some(80.);
    search.stock.temp_c = Some(70.);
    search.bench = search.stock;
    let point = |mv, fps, watts, low| Point {
        mv,
        mhz: 2850,
        score: Score {
            one_pct_low_fps: Some(low),
            temp_c: Some(70.),
            ..Score::new(fps, watts)
        },
    };
    search.points = vec![
        point(800, 120., 180., 75.),
        point(825, 102., 210., 80.),
        point(850, 102.5, 205., 83.),
        point(875, 110., 251., 87.),
    ];
    for goal in Goal::ALL {
        assert_eq!(search.winner(goal).unwrap().mv, 850);
    }
    let mut score = search.points[2].score;
    assert!(search.clearly_acceptable(Some(Goal::Efficiency), score));
    score.temp_c = Some(76.);
    assert!(!search.clearly_acceptable(Some(Goal::Efficiency), score));
    score.one_pct_low_fps = None;
    assert!(!search.acceptable(Some(Goal::Efficiency), score));
}

#[test]
fn adaptive_improve_preserves_binding_and_never_retries_the_problem_point() {
    let mut r = curve();
    r.gpu_name = Some("test".into());
    r.gpu_pci_ids = Some("id".into());
    r.curve = (0..=100)
        .map(|i| StockCurvePoint {
            mv: 500 + i * 6,
            mhz: 180 + i * 30,
        })
        .collect();
    let mut old = stock_profile();
    old.curve = millivolt_shared::adaptive::request(&r, 920, 2580).unwrap();
    let search = Search::improve_stability(&r, STOCK, STOCK, 2580, &old).unwrap();
    let Decision::Test(t) = search.decision() else {
        panic!()
    };
    assert!(adaptive::target(&t.profile).unwrap().0 >= 940);
    millivolt_shared::adaptive::generate(&r, &t.profile).unwrap();
    r.gpu_name = Some("changed".into());
    assert!(Search::improve_stability(&r, STOCK, STOCK, 2580, &old).is_err());
}

/// Runs the boost scenario of [`simulate_goals`] and lists each verification with whether it
/// may settle early.
fn verification_lengths(
    search: Search,
    verify: impl Fn(Stage, (u32, u32)) -> Option<Evidence>,
) -> Vec<(Goal, u32, bool)> {
    let mut s = search;
    let mut seen = Vec::new();
    for _ in 0..80 {
        let Decision::Test(t) = s.decision().clone() else {
            break;
        };
        let (mv, mhz) = pair(&t);
        assert_eq!(
            t.cycle,
            if t.stage == Stage::Verify || !s.fast {
                StressCycle::Full
            } else {
                StressCycle::Screening
            }
        );
        let evidence = match t.stage {
            Stage::TuneMemory => bandwidth(900. + f64::from(offset(&t)) / 10.),
            Stage::FindVoltage if mv <= 850 => Evidence::Unstable,
            Stage::ProbeClock => PASS,
            Stage::Verify => {
                seen.push((t.goal.unwrap(), mv, t.settle_early));
                verify(t.stage, (mv, mhz)).unwrap_or_else(|| boosted(mv, mhz))
            }
            stage => verify(stage, (mv, mhz)).unwrap_or_else(|| boosted(mv, mhz)),
        };
        s.advance(&t, evidence).unwrap();
    }
    seen
}

fn boost_search() -> Search {
    Search::start(&doc_for_boost(), STOCK, STOCK, 2850, None).unwrap()
}

#[test]
fn verification_settles_early_only_away_from_failures() {
    // 850 mV failed at the Stock clock. Efficiency sits 25 mV above it, so it runs all five
    // minutes; Balanced and Performance are well clear and may pass after three.
    assert_eq!(
        verification_lengths(boost_search(), |_, _| None),
        [
            (Goal::Balanced, 925, true),
            (Goal::Efficiency, 875, false),
            (Goal::Performance, 950, true),
        ]
    );
    // Once 925 mV / 2970 MHz fails its verification, every candidate near it runs in full.
    assert_eq!(
        verification_lengths(boost_search(), |stage, pair| {
            (stage == Stage::Verify && pair == (925, 2970)).then_some(Evidence::Unstable)
        }),
        [
            (Goal::Balanced, 925, true),
            (Goal::Balanced, 900, false),
            (Goal::Efficiency, 875, false),
            (Goal::Performance, 950, false),
        ]
    );
    // A checkpoint from an earlier build replays with full minutes throughout.
    assert!(
        verification_lengths(boost_search().legacy(), |_, _| None)
            .iter()
            .all(|(_, _, early)| !early)
    );
}

#[test]
fn a_memory_failure_keeps_the_offset_s_verification_in_full() {
    let mut s = boost_search();
    s.failures.push((800, 2850, 3000));
    assert!(!s.settles_early(Stage::Verify, 950, 3030, 2500));
    assert!(!s.settles_early(Stage::Verify, 950, 3030, 2000));
    assert!(s.settles_early(Stage::Verify, 950, 3030, 0));
    assert!(!s.settles_early(Stage::Compare, 950, 3030, 0));
}

#[test]
fn the_clock_search_stops_past_stocks_power() {
    // 925 mV / 2970 MHz draws 4 % more than Stock in screening: no higher point can serve
    // Performance or Balanced, so the search moves on to verification.
    let over = score(107., 260.);
    let mut s = boost_search();
    let mut stages = Vec::new();
    for _ in 0..80 {
        let Decision::Test(t) = s.decision().clone() else {
            break;
        };
        let (mv, mhz) = pair(&t);
        stages.push((t.stage, mv, mhz));
        let evidence = match (t.stage, mv, mhz) {
            (Stage::FindVoltage, 850, _) => Evidence::Unstable,
            (Stage::ProbeClock, ..) => PASS,
            (_, 925, 2970) => over,
            _ => boosted(mv, mhz),
        };
        s.advance(&t, evidence).unwrap();
    }
    let probes: Vec<_> = stages
        .iter()
        .filter(|(stage, ..)| *stage == Stage::ProbeClock)
        .map(|&(_, mv, mhz)| (mv, mhz))
        .collect();
    assert_eq!(probes, [(875, 2940), (900, 3000)]);
    assert!(!stages.contains(&(Stage::CheckBoost, 950, 3030)));
    // The same readings without the stop: a legacy replay keeps climbing.
    let mut legacy = boost_search().legacy();
    let mut climbed = false;
    for _ in 0..80 {
        let Decision::Test(t) = legacy.decision().clone() else {
            break;
        };
        let (mv, mhz) = pair(&t);
        climbed |= t.stage == Stage::CheckBoost && (mv, mhz) == (950, 3030);
        let evidence = match (t.stage, mv, mhz) {
            (Stage::FindVoltage, 850, _) => Evidence::Unstable,
            (Stage::ProbeClock, ..) => PASS,
            (_, 925, 2970) => over,
            _ => boosted(mv, mhz),
        };
        legacy.advance(&t, evidence).unwrap();
    }
    assert!(climbed);
}

#[test]
fn later_failure_reopens_verified_goals_inside_the_margin() {
    for gap in 1..=25 {
        let mut s = new(None);
        s.anchors.push(825 + gap);
        s.anchors.sort_unstable();
        s.anchors.dedup();
        s.points = [
            (825, 100., 190.),
            (825 + gap, 104., 200.),
            (875, 110., 235.),
        ]
        .map(|(mv, fps, watts)| Point {
            mv,
            mhz: 2850,
            score: Score::new(fps, watts),
        })
        .to_vec();
        s.next_goal();
        let mut failed = false;
        for _ in 0..30 {
            let Decision::Test(t) = s.decision().clone() else {
                break;
            };
            let evidence = if pair(&t).0 == 825 {
                assert_eq!(s.results[0].goals, [Goal::Balanced]);
                failed = true;
                Evidence::Unstable
            } else {
                Evidence::Passed(s.points.iter().find(|p| p.mv == pair(&t).0).unwrap().score)
            };
            s.advance(&t, evidence).unwrap();
        }
        assert!(failed);
        let final_results = results(&s);
        assert!(
            final_results
                .iter()
                .all(|(_, (mv, mhz), _)| *mhz < 2850 || *mv >= 825 + MARGIN_MV)
        );
        assert_eq!(
            final_results.iter().any(|(_, (mv, _), _)| *mv == 825 + gap),
            gap >= MARGIN_MV
        );
    }
}

fn memory_screen() -> Search {
    let fast = score(110., 200.);
    let mut s = at_margin(Some(3000), fast);
    step(&mut s, Stage::CheckMargin, 850, 0, fast);
    fail_probes(&mut s);
    s
}

#[test]
fn failed_or_interrupted_memory_baseline_excludes_the_core() {
    for skip in [false, true] {
        let mut s = memory_screen();
        let Decision::Test(t) = s.decision().clone() else {
            panic!()
        };
        if skip {
            s.skip_interrupted(&t).unwrap();
        } else {
            s.advance(&t, Evidence::Unstable).unwrap();
        }
        assert_eq!(s.unstable.is_empty(), skip);
        assert!(
            Goal::ALL
                .into_iter()
                .all(|g| s.winner(g).is_none_or(|p| p.mv != 850))
        );
        assert!(!s.settles_early(Stage::Verify, 875, 2850, 0));
    }
}

#[test]
fn interrupted_lower_memory_check_never_promotes_the_limit() {
    let mut s = memory_screen();
    step(&mut s, Stage::TuneMemory, 850, 0, bandwidth(780.));
    step(&mut s, Stage::TuneMemory, 850, 3000, bandwidth(920.));
    let Decision::Test(t) = s.decision().clone() else {
        panic!()
    };
    assert_eq!(offset(&t), 2000);
    s.skip_interrupted(&t).unwrap();
    assert!(s.balanced_memory.is_none());
    assert!(s.memory_max() < 2000);
    step(&mut s, Stage::TuneMemory, 850, 1000, bandwidth(830.));
}

#[test]
fn memory_screen_keeps_strict_stock_power_cap() {
    for (watts, accepted) in [(250., true), (251., false)] {
        let mut s = memory_screen();
        step(&mut s, Stage::TuneMemory, 850, 0, bandwidth(780.));
        let Evidence::Passed(mut reading) = bandwidth(920.) else {
            unreachable!()
        };
        reading.watts = watts;
        step(
            &mut s,
            Stage::TuneMemory,
            850,
            3000,
            Evidence::Passed(reading),
        );
        assert_eq!(s.limit_candidate.is_some(), accepted);
    }
}

#[test]
fn memory_failure_reopens_verified_goals_with_offset() {
    let mut s = new(Some(3000));
    s.points = [(825, 100., 190.), (850, 104., 210.), (875, 110., 235.)]
        .map(|(mv, fps, watts)| Point {
            mv,
            mhz: 2850,
            score: Score::new(fps, watts),
        })
        .to_vec();
    s.memory_offset = 1500;
    s.next_goal();
    let mut mem_failed = false;
    for _ in 0..40 {
        let Decision::Test(t) = s.decision().clone() else {
            break;
        };
        let evidence = if t.goal == Some(Goal::Performance) && offset(&t) > 0 {
            assert!(s.results.iter().any(|r| {
                r.goals.contains(&Goal::Balanced)
                    && matches!(r.profile.memory, MemorySpec::OffsetMhz(1500))
            }));
            mem_failed = true;
            Evidence::Unstable
        } else {
            Evidence::Passed(s.points.iter().find(|p| p.mv == pair(&t).0).unwrap().score)
        };
        s.advance(&t, evidence).unwrap();
    }
    assert!(mem_failed);
    let final_results = results(&s);
    assert!(!final_results.is_empty());
    assert!(final_results.iter().all(|(_, _, mem)| *mem == 0));
}

#[test]
fn random_failures_never_recommend_within_margin_or_failed_memory() {
    for seed in 0_u64..200 {
        let mut rng = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let mut next_u32 = || {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (rng >> 32) as u32
        };
        let mut s = new(Some(3000));
        // Exercise realistic anchor spacing around the reference card's operating range.
        let voltages = [825, 837, 844, 850, 863, 875];
        s.points = voltages
            .into_iter()
            .enumerate()
            .map(|(i, mv)| {
                let mhz = 2850 + (i as u32 / 3) * 60;
                let fps = 100.0 + (i as f64) * 2.0;
                let watts = 185.0 + (i as f64) * 10.0;
                Point {
                    mv,
                    mhz,
                    score: Score::new(fps, watts),
                }
            })
            .collect();
        s.memory_offset = if seed % 2 == 0 { 1500 } else { 0 };
        s.next_goal();

        let mut core_failures: Vec<(u32, u32)> = Vec::new();
        let mut memory_failed = false;
        let mut steps = 0;
        while let Decision::Test(t) = s.decision().clone() {
            steps += 1;
            assert!(steps < 200, "search did not terminate on seed {seed}");
            let (mv, mhz) = pair(&t);
            let mem = offset(&t);
            let roll = next_u32() % 10;
            if roll == 0 {
                s.skip_interrupted(&t).unwrap();
            } else if roll < 4 {
                if mem > 0 {
                    memory_failed = true;
                } else {
                    core_failures.push((mv, mhz));
                }
                s.advance(&t, Evidence::Unstable).unwrap();
            } else {
                let base = s
                    .points
                    .iter()
                    .find(|p| p.mv == mv && p.mhz == mhz)
                    .map_or(Score::new(102.0, 210.0), |p| p.score);
                s.advance(&t, Evidence::Passed(base)).unwrap();
            }
        }
        if let Decision::Recommend { .. } = s.decision() {
            for (_, (mv, mhz), mem) in results(&s) {
                if memory_failed {
                    assert_eq!(
                        mem, 0,
                        "seed {seed} kept memory offset after memory failure"
                    );
                }
                for &(fail_mv, fail_mhz) in &core_failures {
                    assert!(
                        !(mhz >= fail_mhz && mv < fail_mv + MARGIN_MV),
                        "seed {seed} recommended ({mv} mV, {mhz} MHz) within {MARGIN_MV} mV of failure ({fail_mv} mV, {fail_mhz} MHz)"
                    );
                }
            }
        }
    }
}

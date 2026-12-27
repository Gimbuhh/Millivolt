//! Averages, Perf-vs-Stock and heuristic regression flags.
//!
//! Effective clock is unavailable on NVIDIA, so clock stretching cannot be measured
//! directly: [`RegressionFlag::PossibleClockStretching`] is inferred from FPS dropping while the
//! *reported* clock holds. Memory error-replay is only evaluated between profiles that share a
//! curve and differ in memory offset.

use millivolt_shared::{
    BenchSession, CurveSpec, MemorySpec, ProfileResult, ProfileSummary, RegressionFlag, RunMetrics,
    SessionAnalysis, TuningProfile,
};

use crate::metrics::{mean, stddev};
use millivolt_shared::{BenchMode, Comparison, SessionStatus, tuning_fingerprint};

/// Floor of the noise threshold, in percent.
pub const MIN_NOISE_PCT: f64 = 1.5;
/// Noise threshold when no profile has two runs (low confidence).
pub const SINGLE_RUN_NOISE_PCT: f64 = 3.0;
/// "Same reported clock" tolerance for the clock-stretching heuristic, in percent.
pub const CLOCK_HOLD_TOLERANCE_PCT: f64 = 1.0;

// Two-sided 95% Student interval for a fixed plan of 2 to 5 paired rounds.
// Decide against a practical margin, not just against zero.
fn paired(deltas: &[f64]) -> (Comparison, Option<[f64; 2]>) {
    let critical = match deltas.len() {
        2 => 12.707,
        3 => 4.303,
        4 => 3.183,
        5 => 2.777,
        _ => return (Comparison::Inconclusive, None),
    };
    let n = deltas.len() as f64;
    let center = deltas.iter().sum::<f64>() / n;
    let radius = critical * stddev(deltas).unwrap() / n.sqrt();
    let (lo, hi) = (center - radius, center + radius);
    let verdict = if lo > 1.0 {
        Comparison::Improvement
    } else if hi < -1.0 {
        Comparison::Regression
    } else if lo >= -1.0 && hi <= 1.0 {
        Comparison::Equivalent
    } else {
        Comparison::Inconclusive
    };
    (verdict, Some([lo, hi]))
}

fn clean(result: &ProfileResult, count: u32) -> bool {
    result.unstable.is_none()
        && result.runs.len() == count as usize
        && result.runs.iter().enumerate().all(|(i, r)| {
            r.run_number as usize == i + 1
                && r.thermally_settled
                && !r.metrics.interference
                && r.metrics.avg_gpu_w.is_some()
                && r.metrics.avg_fps > 0.0
                && r.metrics.one_pct_low_fps.is_some()
        })
}

/// Compare the same settings across completed built-in sessions. The game route
/// and graphics settings cannot be verified for manual captures.
pub fn historical_fps_delta_pct(
    old: &BenchSession,
    new: &BenchSession,
    profile: &TuningProfile,
) -> Option<f64> {
    let ctx = old.context.as_ref()?;
    if ctx.gpu_hash.as_ref()?.is_empty()
        || ctx.driver.as_ref()?.is_empty()
        || old.context != new.context
        || old.workload_adapter.as_ref()?.is_empty()
        || old.workload_adapter != new.workload_adapter
        || old.definition.scene != new.definition.scene
        || old.definition.workload != new.definition.workload
    {
        return None;
    }
    let fps = |session: &BenchSession| {
        if session.status != SessionStatus::Completed
            || session.definition.mode != BenchMode::Workload
        {
            return None;
        }
        let result = session
            .results
            .iter()
            .find(|r| tuning_fingerprint(&r.profile) == tuning_fingerprint(profile))?;
        if !clean(result, session.definition.runs_per_profile) {
            return None;
        }
        mean(result.runs.iter().map(|r| Some(r.metrics.avg_fps)))
    };
    Some(100.0 * (fps(new)? / fps(old)? - 1.0))
}

/// Old sessions may contain different games, or lack an executable altogether.
/// Retain individual runs but never compare them or reuse stale conclusions.
pub(crate) fn incompatible_game(session: &BenchSession, candidate: Option<&str>) -> bool {
    if session.definition.mode != BenchMode::GameCapture {
        return false;
    }
    let mut game = candidate;
    for run in session.results.iter().flat_map(|r| &r.runs) {
        let Some(exe) = run.game_exe.as_deref().filter(|s| !s.trim().is_empty()) else {
            return true;
        };
        if game.is_some_and(|g| !g.eq_ignore_ascii_case(exe)) {
            return true;
        }
        game = Some(exe);
    }
    false
}

/// Recomputes every summary, the noise threshold and all regression flags.
pub fn analyze_session(session: &mut BenchSession) {
    if incompatible_game(session, None) {
        session.analysis = Default::default();
        for result in &mut session.results {
            result.summary = None;
            result.flags.clear();
        }
        return;
    }
    for result in &mut session.results {
        result.summary = summarize(result);
        result.flags.clear();
    }

    // Noise threshold from the run-to-run variation of profiles with two or more runs.
    let cvs: Vec<f64> = session
        .results
        .iter()
        .filter_map(|r| {
            let s = r.summary.as_ref()?;
            let sd = s.fps_stddev?;
            (s.mean.avg_fps > 0.0).then(|| sd / s.mean.avg_fps)
        })
        .collect();
    let (noise, low_confidence) = if cvs.is_empty() {
        (SINGLE_RUN_NOISE_PCT, true)
    } else {
        let pooled = (cvs.iter().map(|c| c * c).sum::<f64>() / cvs.len() as f64).sqrt();
        ((2.0 * pooled * 100.0).max(MIN_NOISE_PCT), false)
    };

    let count = session.definition.runs_per_profile;
    let baseline = session
        .results
        .iter()
        .find(|r| r.profile.is_stock() && clean(r, count))
        .filter(|_| {
            session.status == SessionStatus::Completed
                && session.definition.mode == BenchMode::Workload
                && session.context.is_some()
        })
        .map(|r| r.runs.iter().map(|r| r.metrics.avg_fps).collect::<Vec<_>>());
    let stock = session
        .results
        .iter()
        .find(|r| r.profile.is_stock() && r.unstable.is_none())
        .and_then(|r| r.summary.as_ref())
        .map(|s| s.mean.clone());

    for result in &mut session.results {
        let is_stock = result.profile.is_stock();
        let eligible = clean(result, count);
        let Some(summary) = result.summary.as_mut() else {
            continue;
        };
        if !is_stock
            && eligible
            && let Some(base) = &baseline
        {
            let deltas = result
                .runs
                .iter()
                .zip(base)
                .map(|(r, b)| 100.0 * (r.metrics.avg_fps / b - 1.0))
                .collect::<Vec<_>>();
            (summary.comparison, summary.fps_interval_pct) = paired(&deltas);
        }
        if let Some(stock) = stock.as_ref() {
            if stock.avg_fps > 0.0 {
                let perf = (summary.mean.avg_fps / stock.avg_fps - 1.0) * 100.0;
                summary.perf_vs_stock_pct = Some(perf);
                summary.within_noise = perf.abs() < noise;
            }
            summary.power_delta_w = match (summary.mean.avg_gpu_w, stock.avg_gpu_w) {
                (Some(a), Some(b)) => Some(a - b),
                _ => None,
            };
        }
        if is_stock || result.unstable.is_some() {
            continue;
        }
        // Clock stretching (heuristic): the reported clock holds but FPS drops beyond noise.
        if let (Some(stock), Some(perf)) = (stock.as_ref(), summary.perf_vs_stock_pct)
            && let (Some(clk), Some(stock_clk)) =
                (summary.mean.avg_gpu_clock_mhz, stock.avg_gpu_clock_mhz)
            && stock_clk > 0.0
        {
            let clock_delta_pct = (clk / stock_clk - 1.0) * 100.0;
            if clock_delta_pct >= -CLOCK_HOLD_TOLERANCE_PCT && perf < -noise {
                result.flags.push(RegressionFlag::PossibleClockStretching {
                    fps_delta_pct: perf,
                    clock_delta_pct,
                });
            }
        }
    }

    // Memory error-replay: same curve, higher memory offset, lower FPS beyond noise.
    let mut memory_check_evaluated = false;
    let candidates: Vec<(usize, String, MemoryKey, f64)> = session
        .results
        .iter()
        .enumerate()
        .filter(|(_, r)| r.unstable.is_none())
        .filter_map(|(i, r)| {
            let fps = r.summary.as_ref()?.mean.avg_fps;
            (fps > 0.0).then(|| (i, curve_key(&r.profile), memory_key(&r.profile), fps))
        })
        .collect();
    for (lo_idx, lo_curve, lo_mem, lo_fps) in &candidates {
        for (hi_idx, hi_curve, hi_mem, hi_fps) in &candidates {
            if lo_idx == hi_idx || lo_curve != hi_curve {
                continue;
            }
            let Some(higher) = hi_mem.is_higher_than(lo_mem) else {
                continue;
            };
            memory_check_evaluated = true;
            if !higher {
                continue;
            }
            let delta = (hi_fps / lo_fps - 1.0) * 100.0;
            if delta < -noise {
                let compared_to = session.results[*lo_idx].profile.id.clone();
                session.results[*hi_idx].flags.push(
                    RegressionFlag::PossibleMemoryErrorCorrection {
                        compared_to,
                        fps_delta_pct: delta,
                    },
                );
            }
        }
    }

    session.analysis = SessionAnalysis {
        noise_threshold_pct: noise,
        low_confidence,
        memory_check_evaluated,
    };
}

fn summarize(result: &ProfileResult) -> Option<ProfileSummary> {
    if result.runs.is_empty() {
        return None;
    }
    let runs: Vec<&RunMetrics> = result.runs.iter().map(|r| &r.metrics).collect();
    let fps: Vec<f64> = runs.iter().map(|m| m.avg_fps).collect();
    let avg = |f: fn(&RunMetrics) -> Option<f64>| mean(runs.iter().map(|m| f(m)));
    let mean_metrics = RunMetrics {
        section_fps: runs.iter().all(|m| m.section_fps.is_some()).then(|| {
            std::array::from_fn(|i| {
                runs.iter().map(|m| m.section_fps.unwrap()[i]).sum::<f64>() / runs.len() as f64
            })
        }),
        interference: runs.iter().any(|m| m.interference),
        point_one_pct_low_fps: avg(|m| m.point_one_pct_low_fps),
        spikes_per_minute: avg(|m| m.spikes_per_minute),
        joules_per_frame: avg(|m| m.joules_per_frame),
        duration_s: runs.iter().map(|m| m.duration_s).sum::<f64>() / runs.len() as f64,
        frames: runs.iter().map(|m| m.frames).sum::<u64>() / runs.len() as u64,
        avg_fps: fps.iter().sum::<f64>() / fps.len() as f64,
        one_pct_low_fps: avg(|m| m.one_pct_low_fps),
        avg_frametime_ms: runs.iter().map(|m| m.avg_frametime_ms).sum::<f64>() / runs.len() as f64,
        avg_gpu_w: avg(|m| m.avg_gpu_w),
        peak_gpu_w: crate::metrics::max(runs.iter().map(|m| m.peak_gpu_w)),
        fps_per_w: avg(|m| m.fps_per_w),
        avg_gpu_clock_mhz: avg(|m| m.avg_gpu_clock_mhz),
        peak_gpu_clock_mhz: crate::metrics::max(runs.iter().map(|m| m.peak_gpu_clock_mhz)),
        avg_effective_clock_mhz: avg(|m| m.avg_effective_clock_mhz),
        avg_gpu_temp_c: avg(|m| m.avg_gpu_temp_c),
        max_gpu_temp_c: crate::metrics::max(runs.iter().map(|m| m.max_gpu_temp_c)),
        avg_fan_pct: avg(|m| m.avg_fan_pct),
        avg_fan_rpm: avg(|m| m.avg_fan_rpm),
        avg_cpu_w: avg(|m| m.avg_cpu_w),
        avg_cpu_temp_c: avg(|m| m.avg_cpu_temp_c),
    };
    Some(ProfileSummary {
        comparison: Comparison::Inconclusive,
        fps_interval_pct: None,
        runs: runs.len() as u32,
        mean: mean_metrics,
        fps_stddev: stddev(&fps),
        perf_vs_stock_pct: None,
        power_delta_w: None,
        within_noise: false,
    })
}

/// Profiles compare for memory only when their core curve is identical.
fn curve_key(profile: &TuningProfile) -> String {
    match &profile.curve {
        CurveSpec::Stock => "stock".into(),
        CurveSpec::Preset { preset_id } => {
            let def = preset_id.definition();
            format!("v{}-p{:?}-k{:?}", def.max_mv, def.mhz_pct, def.peak_mv)
        }
        CurveSpec::AdaptiveV1 { .. } => format!("{:?}", profile.curve),
        CurveSpec::Custom { max_mv, mhz_at_max } => format!("c{max_mv}-{mhz_at_max:?}"),
    }
}

/// Effective memory setting: a preset's own memory applies when the profile keeps it at stock.
#[derive(Clone, Copy, Debug, PartialEq)]
enum MemoryKey {
    Stock,
    Mhz(i32),
    Pct(f32),
}

impl MemoryKey {
    /// `Some(true)` if `self` is a higher offset than `other`, `Some(false)` if lower or equal,
    /// `None` if the two can't be compared (MHz vs %).
    fn is_higher_than(&self, other: &Self) -> Option<bool> {
        let (a, b) = match (self, other) {
            (Self::Stock, Self::Stock) => (0.0, 0.0),
            (Self::Mhz(a), Self::Mhz(b)) => (f64::from(*a), f64::from(*b)),
            (Self::Pct(a), Self::Pct(b)) => (f64::from(*a), f64::from(*b)),
            (Self::Mhz(a), Self::Stock) => (f64::from(*a), 0.0),
            (Self::Stock, Self::Mhz(b)) => (0.0, f64::from(*b)),
            (Self::Pct(a), Self::Stock) => (f64::from(*a), 0.0),
            (Self::Stock, Self::Pct(b)) => (0.0, f64::from(*b)),
            _ => return None,
        };
        if a == b {
            // Same memory and same curve: nothing to learn about memory.
            return None;
        }
        Some(a > b)
    }
}

fn memory_key(profile: &TuningProfile) -> MemoryKey {
    let mem = match (&profile.memory, &profile.curve) {
        (MemorySpec::Stock, CurveSpec::Preset { preset_id }) => preset_id.definition().memory,
        (m, _) => *m,
    };
    match mem {
        MemorySpec::Stock => MemoryKey::Stock,
        MemorySpec::OffsetMhz(0) => MemoryKey::Stock,
        MemorySpec::OffsetMhz(m) => MemoryKey::Mhz(m),
        MemorySpec::OffsetPct(0.0) => MemoryKey::Stock,
        MemorySpec::OffsetPct(p) => MemoryKey::Pct(p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{
        BENCH_SCHEMA_VERSION, BenchMode, BenchQueueDefinition, GpuSelector, ProfileId, RunRecord,
        SessionKind, SessionStatus, UnstableReason, WorkloadPreset,
    };

    fn profile(id: &str, curve: CurveSpec, memory: MemorySpec) -> TuningProfile {
        TuningProfile {
            id: ProfileId::new(id).unwrap(),
            name: id.into(),
            description: String::new(),
            gpu: GpuSelector::Index(0),
            curve,
            memory,
        }
    }

    fn run(fps: f64, w: f64, clock: f64) -> RunRecord {
        RunRecord {
            run_id: "r".into(),
            run_number: 1,
            started_unix_s: 0,
            start_gpu_temp_c: None,
            thermally_settled: true,
            game_exe: None,
            metrics: RunMetrics {
                avg_fps: fps,
                avg_gpu_w: Some(w),
                avg_gpu_clock_mhz: Some(clock),
                ..Default::default()
            },
        }
    }

    fn session(results: Vec<ProfileResult>) -> BenchSession {
        BenchSession {
            app_version: None,
            context: None,
            schema_version: BENCH_SCHEMA_VERSION,
            id: "t".into(),
            kind: SessionKind::Queue,
            created_unix_s: 0,
            finished_unix_s: None,
            status: SessionStatus::Completed,
            definition: BenchQueueDefinition {
                mode: BenchMode::Workload,
                profiles: Vec::new(),
                runs_per_profile: 2,
                capture_s: None,
                workload: WorkloadPreset::Standard,
                scene: Default::default(),
            },
            gpu_name: None,
            workload_adapter: None,
            results,
            analysis: SessionAnalysis::default(),
        }
    }

    #[test]
    fn csv_names_the_version_and_driver_that_measured_it() {
        let mut s = session(Vec::new());
        let head = |s: &BenchSession| {
            let csv = crate::session_to_csv(s);
            let mut lines = csv.lines();
            let first = lines.next().unwrap().to_owned();
            assert!(lines.next().unwrap().starts_with("row,profile_id,"));
            first
        };
        // A session from before versions were stored, with no context.
        assert!(head(&s).ends_with("1970-01-01 00:00 UTC, Before v1.2.0"));

        // The version that measured it, not the one exporting.
        s.app_version = Some("1.2.0".into());
        let identity = |driver: &str| Some(("gpu".to_owned(), driver.to_owned()));
        s.context = Some(millivolt_shared::MeasurementContext::current(identity(
            "610.88",
        )));
        assert!(head(&s).ends_with("UTC, v1.2.0, driver 610.88"));
        // The card's identity hash stays out of the table.
        assert!(!head(&s).contains("gpu"));

        // An unreadable driver version is left out, never guessed.
        for identity in [None, identity("")] {
            s.context = Some(millivolt_shared::MeasurementContext::current(identity));
            assert!(head(&s).ends_with("UTC, v1.2.0"));
        }
    }

    fn custom(mv: u32) -> CurveSpec {
        CurveSpec::Custom {
            max_mv: mv,
            mhz_at_max: Some(2600),
        }
    }

    fn with_runs(p: TuningProfile, runs: Vec<RunRecord>) -> ProfileResult {
        let mut r = ProfileResult::new(p);
        r.runs = runs;
        r
    }

    #[test]
    fn paired_results_distinguish_small_differences_from_missing_precision() {
        assert_eq!(paired(&[2., 2.1, 2.]).0, Comparison::Improvement);
        assert_eq!(paired(&[-2., -2.1, -2.]).0, Comparison::Regression);
        assert_eq!(paired(&[0., 0.1, 0.]).0, Comparison::Equivalent);
        assert_eq!(paired(&[-3., 3., 0.]).0, Comparison::Inconclusive);
        assert_eq!(paired(&[0.]).0, Comparison::Inconclusive);
    }

    #[test]
    fn historical_results_require_matching_settings_and_clean_evidence() {
        let p = profile("stock", CurveSpec::Stock, MemorySpec::Stock);
        let mut one = run(100., 200., 2700.);
        one.metrics.one_pct_low_fps = Some(70.);
        let mut two = one.clone();
        two.run_number = 2;
        let mut a = session(vec![with_runs(p.clone(), vec![one, two])]);
        a.context = Some(millivolt_shared::MeasurementContext::current(Some((
            "gpu".into(),
            "driver".into(),
        ))));
        a.workload_adapter = Some("adapter".into());
        let delta = |b: &BenchSession| historical_fps_delta_pct(&a, b, &p);
        assert_eq!(delta(&a), Some(0.));
        let mut b = a.clone();
        b.context.as_mut().unwrap().driver = None;
        assert_eq!(delta(&b), None);
        b.context = None;
        assert_eq!(delta(&b), None);
        b = a.clone();
        b.definition.workload = WorkloadPreset::Quick;
        assert_eq!(delta(&b), None);
        b = a.clone();
        b.results[0].runs[1].metrics.interference = true;
        assert_eq!(delta(&b), None);
    }

    #[test]
    fn mixed_games_preserve_only_raw_results() {
        let mut s = session(vec![with_runs(
            profile("stock", CurveSpec::Stock, MemorySpec::Stock),
            vec![run(100., 250., 2800.), run(110., 251., 2800.)],
        )]);
        s.definition.mode = BenchMode::GameCapture;
        for r in &mut s.results[0].runs {
            r.game_exe = Some("Game.exe".into());
        }
        assert!(!incompatible_game(&s, Some("GAME.EXE")));
        assert!(incompatible_game(&s, Some("other.exe")));
        analyze_session(&mut s);
        assert!(s.results[0].summary.is_some());
        s.results[0].runs[1].game_exe = Some("other.exe".into());
        analyze_session(&mut s);
        assert!(s.results[0].summary.is_none());
        assert_eq!(s.results[0].runs.len(), 2);
    }

    #[test]
    fn averages_runs_and_compares_with_stock() {
        let mut s = session(vec![
            with_runs(
                profile("stock", CurveSpec::Stock, MemorySpec::Stock),
                vec![run(100.0, 250.0, 2800.0), run(102.0, 252.0, 2800.0)],
            ),
            with_runs(
                profile("uv-900", custom(900), MemorySpec::Stock),
                vec![run(99.0, 200.0, 2650.0), run(101.0, 202.0, 2650.0)],
            ),
        ]);
        analyze_session(&mut s);
        let uv = s.results[1].summary.as_ref().unwrap();
        assert_eq!(uv.runs, 2);
        assert!((uv.mean.avg_fps - 100.0).abs() < 1e-9);
        assert!((uv.perf_vs_stock_pct.unwrap() - (100.0 / 101.0 - 1.0) * 100.0).abs() < 1e-9);
        assert!((uv.power_delta_w.unwrap() - (201.0 - 251.0)).abs() < 1e-9);
        assert!(uv.within_noise, "a 1% difference is below the 1.5% floor");
        assert!(uv.fps_stddev.is_some());
        assert!(!s.analysis.low_confidence);
        assert!(
            s.results[1].flags.is_empty(),
            "the clock dropped, so no stretching flag"
        );
    }

    #[test]
    fn flags_possible_clock_stretching_from_fps_at_same_reported_clock() {
        let mut s = session(vec![
            with_runs(
                profile("stock", CurveSpec::Stock, MemorySpec::Stock),
                vec![run(100.0, 250.0, 2700.0), run(100.4, 250.0, 2700.0)],
            ),
            with_runs(
                profile("uv-850", custom(850), MemorySpec::Stock),
                vec![run(92.0, 210.0, 2705.0), run(92.4, 210.0, 2705.0)],
            ),
        ]);
        analyze_session(&mut s);
        assert!(matches!(
            s.results[1].flags.as_slice(),
            [RegressionFlag::PossibleClockStretching { .. }]
        ));
    }

    #[test]
    fn flags_memory_error_correction_only_between_profiles_on_the_same_curve() {
        let mut s = session(vec![
            with_runs(
                profile("stock", CurveSpec::Stock, MemorySpec::Stock),
                vec![run(100.0, 250.0, 2700.0), run(100.2, 250.0, 2700.0)],
            ),
            with_runs(
                profile("uv-mem-500", custom(900), MemorySpec::OffsetMhz(500)),
                vec![run(104.0, 215.0, 2600.0), run(104.2, 215.0, 2600.0)],
            ),
            with_runs(
                profile("uv-mem-1500", custom(900), MemorySpec::OffsetMhz(1500)),
                vec![run(98.0, 216.0, 2600.0), run(98.2, 216.0, 2600.0)],
            ),
            // Different curve: never compared for memory.
            with_runs(
                profile("uv-850-mem-2000", custom(850), MemorySpec::OffsetMhz(2000)),
                vec![run(90.0, 200.0, 2500.0), run(90.2, 200.0, 2500.0)],
            ),
        ]);
        analyze_session(&mut s);
        assert!(s.analysis.memory_check_evaluated);
        assert!(s.results[1].flags.is_empty());
        assert!(matches!(
            s.results[2].flags.as_slice(),
            [RegressionFlag::PossibleMemoryErrorCorrection { compared_to, .. }]
                if compared_to.as_str() == "uv-mem-500"
        ));
        assert!(
            !s.results[3]
                .flags
                .iter()
                .any(|f| matches!(f, RegressionFlag::PossibleMemoryErrorCorrection { .. }))
        );
    }

    #[test]
    fn single_runs_use_a_fixed_low_confidence_threshold_and_skip_unstable_profiles() {
        let mut unstable = with_runs(
            profile("uv-800", custom(800), MemorySpec::Stock),
            vec![run(50.0, 150.0, 2800.0)],
        );
        unstable.unstable = Some(UnstableReason::DeviceLost);
        let mut s = session(vec![
            with_runs(
                profile("stock", CurveSpec::Stock, MemorySpec::Stock),
                vec![run(100.0, 250.0, 2800.0)],
            ),
            unstable,
        ]);
        analyze_session(&mut s);
        assert!(s.analysis.low_confidence);
        assert_eq!(s.analysis.noise_threshold_pct, SINGLE_RUN_NOISE_PCT);
        assert!(!s.analysis.memory_check_evaluated);
        // Its earlier committed run is still summarized, but no regression flags are raised.
        assert!(s.results[1].summary.is_some());
        assert!(s.results[1].flags.is_empty());
    }
}

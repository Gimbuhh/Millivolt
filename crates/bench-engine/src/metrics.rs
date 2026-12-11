//! Per-run metrics from captured frames and 4 Hz telemetry (§8.B output). Unavailable sensors
//! stay `None` (H9); effective clock is always `None` on NVIDIA (§9 O-8).

use millivolt_shared::{BenchTelemetrySample, FrameSample, RunMetrics};

/// Fewest frames for a meaningful 1% low.
pub const MIN_FRAMES_FOR_ONE_PCT_LOW: usize = 100;

/// Computes a run's metrics. `telemetry` feeds the averages; `peak_clock_telemetry` (e.g. Mode B
/// Phase 1 + 2) feeds the peak clock, which shows how high the profile boosted.
pub fn compute_run_metrics(
    frames: &[FrameSample],
    telemetry: &[BenchTelemetrySample],
    peak_clock_telemetry: &[BenchTelemetrySample],
) -> RunMetrics {
    let mut frametimes: Vec<f64> = frames
        .iter()
        .map(|f| f64::from(f.frametime_ms))
        .filter(|ft| ft.is_finite() && *ft > 0.0)
        .collect();
    let total_ms: f64 = frametimes.iter().sum();
    let n = frametimes.len();
    let avg_fps = if total_ms > 0.0 {
        n as f64 * 1_000.0 / total_ms
    } else {
        0.0
    };
    let one_pct_low_fps = (n >= MIN_FRAMES_FOR_ONE_PCT_LOW).then(|| {
        frametimes.sort_by(f64::total_cmp);
        let idx = ((n as f64 * 0.99).ceil() as usize).clamp(1, n) - 1;
        1_000.0 / frametimes[idx]
    });

    let avg_gpu_w = mean(telemetry.iter().map(|s| s.gpu_w.map(f64::from)));
    let fps_per_w = avg_gpu_w
        .filter(|w| *w > 0.0 && avg_fps > 0.0)
        .map(|w| avg_fps / w);
    RunMetrics {
        duration_s: total_ms / 1_000.0,
        frames: n as u64,
        avg_fps,
        one_pct_low_fps,
        avg_frametime_ms: if n > 0 { total_ms / n as f64 } else { 0.0 },
        avg_gpu_w,
        peak_gpu_w: max(telemetry.iter().map(|s| s.gpu_w.map(f64::from))),
        fps_per_w,
        avg_gpu_clock_mhz: mean(telemetry.iter().map(|s| s.gpu_clock_mhz.map(f64::from))),
        peak_gpu_clock_mhz: max(peak_clock_telemetry
            .iter()
            .map(|s| s.gpu_clock_mhz.map(f64::from))),
        avg_effective_clock_mhz: None,
        avg_gpu_temp_c: mean(telemetry.iter().map(|s| s.gpu_temp_c.map(f64::from))),
        max_gpu_temp_c: max(telemetry.iter().map(|s| s.gpu_temp_c.map(f64::from))),
        avg_fan_pct: mean(telemetry.iter().map(|s| s.fan_pct.map(f64::from))),
        avg_fan_rpm: mean(telemetry.iter().map(|s| s.fan_rpm.map(f64::from))),
        avg_cpu_w: mean(telemetry.iter().map(|s| s.cpu_w.map(f64::from))),
        avg_cpu_temp_c: mean(telemetry.iter().map(|s| s.cpu_temp_c.map(f64::from))),
    }
}

/// Mean of the available values; `None` when none are available (H9).
pub fn mean(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    let (sum, count) = values
        .flatten()
        .filter(|v| v.is_finite())
        .fold((0.0, 0u32), |(s, c), v| (s + v, c + 1));
    (count > 0).then(|| sum / f64::from(count))
}

/// Largest available value.
pub fn max(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    values
        .flatten()
        .filter(|v| v.is_finite())
        .fold(None, |acc: Option<f64>, v| {
            Some(acc.map_or(v, |a| a.max(v)))
        })
}

/// Sample standard deviation (n − 1); `None` with fewer than two values.
pub fn stddev(values: &[f64]) -> Option<f64> {
    if values.len() < 2 {
        return None;
    }
    let m = values.iter().sum::<f64>() / values.len() as f64;
    let var = values.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (values.len() - 1) as f64;
    Some(var.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(ft: &[f32]) -> Vec<FrameSample> {
        let mut t = 0.0;
        ft.iter()
            .map(|&f| {
                t += f64::from(f);
                FrameSample {
                    t_ms: t,
                    frametime_ms: f,
                }
            })
            .collect()
    }

    #[test]
    fn fps_one_percent_low_and_power_efficiency() {
        // 99 frames at 5 ms and 1 spike at 20 ms.
        let mut ft = vec![5.0f32; 99];
        ft.push(20.0);
        let telemetry = vec![
            BenchTelemetrySample {
                gpu_w: Some(200.0),
                gpu_clock_mhz: Some(2700),
                ..Default::default()
            },
            BenchTelemetrySample {
                gpu_w: Some(220.0),
                gpu_clock_mhz: None,
                ..Default::default()
            },
        ];
        let m = compute_run_metrics(&frames(&ft), &telemetry, &telemetry);
        assert_eq!(m.frames, 100);
        assert!((m.duration_s - 0.515).abs() < 1e-9);
        assert!((m.avg_fps - 100.0 / 0.515).abs() < 1e-6);
        // p99 of 100 frames = the 99th sorted value = 5 ms -> 200 FPS.
        assert_eq!(m.one_pct_low_fps, Some(200.0));
        assert_eq!(m.avg_gpu_w, Some(210.0));
        assert_eq!(m.peak_gpu_w, Some(220.0));
        assert_eq!(m.avg_gpu_clock_mhz, Some(2700.0));
        assert!((m.fps_per_w.unwrap() - m.avg_fps / 210.0).abs() < 1e-9);
        // H9: nothing reported -> None, never 0.
        assert_eq!(m.avg_cpu_w, None);
        assert_eq!(m.avg_effective_clock_mhz, None);
    }

    #[test]
    fn too_few_frames_have_no_one_percent_low() {
        let m = compute_run_metrics(&frames(&[5.0; 50]), &[], &[]);
        assert_eq!(m.one_pct_low_fps, None);
        assert_eq!(m.avg_gpu_w, None);
        assert_eq!(m.fps_per_w, None);
    }
}

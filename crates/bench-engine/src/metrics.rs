//! Per-run metrics from captured frames and 4 Hz telemetry. Unavailable sensors
//! stay `None`; effective clock is always `None` on NVIDIA.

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

    let point_one_pct_low_fps =
        (n >= 1000).then(|| 1000.0 / frametimes[(999 * n).div_ceil(1000) - 1]);
    let spikes_per_minute = (n >= 100).then(|| {
        let threshold = (3.0 * frametimes[n / 2]).max(16.67);
        frametimes.iter().filter(|&&ms| ms > threshold).count() as f64 * 60_000.0 / total_ms
    });
    let avg_gpu_w = weighted_power(telemetry, total_ms);
    let fps_per_w = avg_gpu_w
        .filter(|w| *w > 0.0 && avg_fps > 0.0)
        .map(|w| avg_fps / w);
    let usage = telemetry
        .iter()
        .filter(|s| s.phase == Some(2))
        .filter_map(|s| s.gpu_usage_pct.filter(|u| u.is_finite()));
    let count = usage.clone().count();
    RunMetrics {
        section_fps: None,
        interference: count >= 8 && usage.filter(|u| *u < 85.0).count() * 5 > count,
        point_one_pct_low_fps,
        spikes_per_minute,
        joules_per_frame: fps_per_w.map(f64::recip),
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

/// Bin completed frame intervals, including a boundary frame in the section
/// where it began. Phase 1 and warm-up are excluded by the caller.
pub(crate) fn section_fps(
    frames: &[FrameSample],
    preset: millivolt_shared::WorkloadPreset,
) -> Option<[f64; 5]> {
    let span = f64::from(preset.phase_durations_ms().1) / 5.;
    let mut time = 0.;
    let mut bins = [(0u32, 0.); 5];
    for frame in frames {
        let i = ((time / span) as usize).min(4);
        let ms = f64::from(frame.frametime_ms);
        bins[i].0 += 1;
        bins[i].1 += ms;
        time += ms;
    }
    bins.iter()
        .all(|&(n, t)| n > 0 && (t / span - 1.).abs() < 0.1)
        .then(|| bins.map(|(n, t)| 1000. * f64::from(n) / t))
}

/// Samples are relative to the scored interval. Hold the nearest reading at
/// each edge for at most two ticks, and reject interior gaps over three ticks.
pub(crate) fn weighted_power(samples: &[BenchTelemetrySample], duration_ms: f64) -> Option<f64> {
    if !duration_ms.is_finite() || duration_ms <= 0.0 {
        return None;
    }
    let mut readings = samples.iter().filter_map(|s| {
        s.gpu_w
            .filter(|w| w.is_finite() && *w > 0.0)
            .map(|w| (s.t_ms as f64, f64::from(w)))
    });
    let (mut t, mut w) = readings.next()?;
    if t > 500.0 || t >= duration_ms {
        return None;
    }
    let mut area = t * w;
    let mut pairs = 0;
    for (next, power) in readings {
        let dt = next - t;
        if dt <= 0.0 || dt > 750.0 {
            return None;
        }
        let span = dt.min(duration_ms - t);
        area += span * (w + (power - w) * 0.5 * span / dt);
        pairs += 1;
        t = next;
        w = power;
        if t >= duration_ms {
            break;
        }
    }
    if pairs == 0 || duration_ms - t > 500.0 {
        return None;
    }
    Some((area + (duration_ms - t).max(0.0) * w) / duration_ms)
}

#[derive(Default)]
pub(crate) struct ThermalWindow(std::collections::VecDeque<(u64, f32, u32)>);
impl ThermalWindow {
    pub fn push(&mut self, now: u64, temp: Option<f32>, clock: Option<u32>) {
        if let (Some(t), Some(c)) = (temp.filter(|v| v.is_finite()), clock.filter(|v| *v > 0)) {
            self.0.push_back((now, t, c));
        }
        while self
            .0
            .front()
            .is_some_and(|s| now.saturating_sub(s.0) > 30_000)
        {
            self.0.pop_front();
        }
    }
    pub fn settled(&self, now: u64) -> bool {
        let mut bins = [(0u32, 0f64, 0f64); 3];
        let mut previous = now;
        for &(at, temp, clock) in self.0.iter().rev() {
            let age = now.saturating_sub(at);
            if age >= 30_000 {
                break;
            }
            if at > previous || previous - at > 1000 {
                return false;
            }
            previous = at;
            let b = &mut bins[(age / 10_000) as usize];
            b.0 += 1;
            b.1 += f64::from(temp);
            b.2 += f64::from(clock);
        }
        if bins.iter().any(|b| b.0 < 30) || now.saturating_sub(previous) < 29_000 {
            return false;
        }
        let means = bins.map(|(n, t, c)| (t / f64::from(n), c / f64::from(n)));
        means.iter().all(|a| {
            means
                .iter()
                .all(|b| (a.0 - b.0).abs() <= 1.0 && (a.1 / b.1 - 1.0).abs() <= 0.01)
        })
    }
}

/// Mean of the available values; `None` when none are available.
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

    #[test]
    fn energy_uses_elapsed_time_and_rejects_gaps() {
        let reading = |t_ms, w| BenchTelemetrySample {
            t_ms,
            gpu_w: Some(w),
            ..Default::default()
        };
        let samples = [
            reading(0, 100.),
            reading(100, 200.),
            reading(200, 100.),
            reading(900, 100.),
        ];
        assert_eq!(weighted_power(&samples, 1000.), Some(110.));
        assert_eq!(weighted_power(&samples, 1500.), None);
        assert_eq!(
            weighted_power(&[samples[0].clone(), samples[3].clone()], 900.),
            None
        );
        assert_eq!(
            weighted_power(&[reading(200, 200.), reading(150, 100.)], 500.),
            None
        );
        let m = compute_run_metrics(&frames(&[1.; 1000]), &samples, &[]);
        assert_eq!(m.point_one_pct_low_fps, Some(1000.));
        assert!((m.joules_per_frame.unwrap() - 0.11).abs() < 1e-10);
    }

    #[test]
    fn settling_needs_dense_flat_temperature_and_clock_windows() {
        for (rise, drift, gap, expected) in [
            (0., 0, false, true),
            (3., 0, false, false),
            (0., 100, false, false),
            (0., 0, true, false),
        ] {
            let mut window = ThermalWindow::default();
            for t in (0..=30000).step_by(250) {
                if gap && (15000..17000).contains(&t) {
                    continue;
                }
                let late = t > 20000;
                window.push(
                    t,
                    Some(if late { 70. + rise } else { 70. }),
                    Some(if late { 2700 + drift } else { 2700 }),
                );
            }
            assert_eq!(window.settled(30000), expected);
        }
    }

    #[test]
    fn sustained_underutilization_flags_only_the_builtin_route() {
        let mut samples = vec![
            BenchTelemetrySample {
                gpu_usage_pct: Some(50.),
                phase: Some(2),
                ..Default::default()
            };
            12
        ];
        assert!(compute_run_metrics(&[], &samples, &[]).interference);
        for s in &mut samples {
            s.phase = None
        }
        assert!(!compute_run_metrics(&[], &samples, &[]).interference);
    }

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
                t_ms: 515,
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
        // Nothing reported -> None, never 0 (no fake sensor data).
        assert_eq!(m.avg_cpu_w, None);
        assert_eq!(m.avg_effective_clock_mhz, None);
    }

    #[test]
    fn section_rates_preserve_a_local_regression() {
        let mut times = vec![5.; 1200];
        times.extend([10.; 600]);
        times.extend([5.; 3600]);
        assert_eq!(
            section_fps(&frames(&times), millivolt_shared::WorkloadPreset::Quick),
            Some([200., 100., 200., 200., 200.])
        );
        assert_eq!(
            section_fps(
                &frames(&times[..1200]),
                millivolt_shared::WorkloadPreset::Quick
            ),
            None
        );
    }

    #[test]
    fn too_few_frames_have_no_one_percent_low() {
        let m = compute_run_metrics(&frames(&[5.0; 50]), &[], &[]);
        assert_eq!(m.one_pct_low_fps, None);
        assert_eq!(m.avg_gpu_w, None);
        assert_eq!(m.fps_per_w, None);
    }
}

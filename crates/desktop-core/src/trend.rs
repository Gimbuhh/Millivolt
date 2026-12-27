//! Recent GPU temperature and power for the desktop's graphs: the last minute in the footer, and
//! up to ten minutes while a test runs, long enough to see the temperature level off.
//!
//! The backend keeps one so a newly opened window can draw it straight away; the window keeps its
//! own copy and appends the snapshots it receives. Thinned to one sample per second, so it holds
//! at most ~600 entries. Unavailable readings stay `None`.

use std::collections::VecDeque;

use millivolt_shared::TelemetrySnapshot;

/// How much history is kept.
pub const TREND_KEEP_MS: u64 = 600_000;
/// How much of it the footer's graph shows.
pub const TREND_WINDOW_MS: u64 = 60_000;
/// Minimum spacing between kept samples.
pub const TREND_STEP_MS: u64 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrendSample {
    pub t_ms: u64,
    pub temp_c: Option<f32>,
    pub power_w: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct GpuTrend {
    samples: VecDeque<TrendSample>,
}

impl GpuTrend {
    /// Record a telemetry snapshot (ignored if it lands within a second of the last one).
    pub fn push(&mut self, snap: &TelemetrySnapshot) {
        self.push_sample(TrendSample {
            t_ms: snap.timestamp_ms,
            temp_c: snap.gpu.temp_c.filter(|v| v.is_finite()),
            power_w: snap.gpu.power_w.filter(|v| v.is_finite()),
        });
    }

    fn push_sample(&mut self, sample: TrendSample) {
        if let Some(last) = self.samples.back() {
            if sample.t_ms < last.t_ms {
                // Clock restarted (e.g. the telemetry source was recreated): start over.
                self.samples.clear();
            } else if sample.t_ms - last.t_ms < TREND_STEP_MS {
                return;
            }
        }
        self.samples.push_back(sample);
        while self
            .samples
            .front()
            .is_some_and(|f| sample.t_ms - f.t_ms > TREND_KEEP_MS)
        {
            self.samples.pop_front();
        }
    }

    pub fn samples(&self) -> impl ExactSizeIterator<Item = &TrendSample> + '_ {
        self.samples.iter()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t_ms: u64, temp: Option<f32>) -> TrendSample {
        TrendSample {
            t_ms,
            temp_c: temp,
            power_w: None,
        }
    }

    #[test]
    fn thins_to_one_sample_per_second_and_keeps_ten_minutes() {
        let mut trend = GpuTrend::default();
        for i in 0..2_800 {
            trend.push_sample(s(i * 250, Some(50.0)));
        }
        // 0..699_750 ms at 1 s spacing, last 600 s kept (inclusive edges).
        assert_eq!(trend.len(), 601);
        let first = trend.samples().next().map(|x| x.t_ms);
        assert_eq!(first, Some(99_000));
    }

    #[test]
    fn clock_going_backwards_restarts_history() {
        let mut trend = GpuTrend::default();
        trend.push_sample(s(10_000, Some(50.0)));
        trend.push_sample(s(11_000, Some(51.0)));
        trend.push_sample(s(500, None));
        assert_eq!(trend.len(), 1);
        assert_eq!(trend.samples().next().and_then(|x| x.temp_c), None);
    }

    #[test]
    fn non_finite_readings_are_dropped() {
        let mut snap = millivolt_shared::mocks::MockTelemetry::default().snapshot;
        snap.gpu.temp_c = Some(f32::NAN);
        snap.gpu.power_w = Some(200.0);
        let mut trend = GpuTrend::default();
        trend.push(&snap);
        let first = trend.samples().next().copied();
        assert_eq!(first.and_then(|x| x.temp_c), None);
        assert_eq!(first.and_then(|x| x.power_w), Some(200.0));
    }
}

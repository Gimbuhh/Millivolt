//! Frametime graph display cursor (`GraphCursor`), Y-axis scaler (`GraphYAxisScaler`),
//! and invariant fixed-time bucket downsampling (AGENTS.md §8.A).

use millivolt_shared::{
    DEFAULT_GRAPH_BUCKET_MS, DEFAULT_GRAPH_WINDOW_MS, FixedTimeBucket, FrameRingBuffer,
    GraphYAxisMode,
};

/// Minimum render-behind lag (1 complete 25 ms bucket) behind `latest_sample_t_ms`.
/// Strictly prevents right-edge blank gaps, partial-bucket jitter, and Alt-Tab scroll-off.
pub const GRAPH_MIN_LAG_MS: f64 = DEFAULT_GRAPH_BUCKET_MS;

/// Minimum target render-behind lag (ms) when PresentMon ETW flushes smoothly (~16-32 ms).
pub const GRAPH_MIN_TARGET_LAG_MS: f64 = 75.0;

/// Maximum target render-behind lag (ms) when Windows ETW / D3D12 Independent Flip delivers
/// frames in heavy ~500-1000 ms bursts.
pub const GRAPH_MAX_TARGET_LAG_MS: f64 = 1_250.0;

/// Maximum inter-batch wall-clock gap (ms) treated as active streaming burstiness.
/// Longer silences are treated as game pauses / Alt-Tab / loading screens so they do not inflate
/// the adaptive jitter buffer.
const MAX_STREAMING_BURST_GAP_MS: f64 = 1_500.0;

/// Slow time-based decay constant (ms) for shrinking `observed_burst_ms` back down once bursts
/// subside, ensuring alternating 500 ms / 1000 ms cycles never shrink prematurely.
const BURST_DECAY_TAU_MS: f64 = 15_000.0;

/// Adaptive jitter-buffer playout cursor for the frametime graph.
///
/// Measures the real inter-batch arrival cadence from PresentMon and automatically sizes its
/// render-behind buffer (`75 ms` when ETW flushes smoothly, up to `1250 ms` if ETW bursts every
/// ~1000 ms). Advances at constant `1.00x` real-time speed inside the buffer band so motion is
/// completely free of freezes, lurches, and speed rubber-banding, while clamping strictly to
/// `<= latest_sample_t_ms - GRAPH_MIN_LAG_MS` so Alt-Tab / pauses never scroll the graph off screen.
#[derive(Clone, Debug)]
pub struct GraphCursor {
    latest_sample_t_ms: Option<f64>,
    display_t_ms: Option<f64>,
    last_step_local_ms: Option<f64>,
    last_batch_local_ms: Option<f64>,
    observed_burst_ms: f64,
}

impl Default for GraphCursor {
    fn default() -> Self {
        Self {
            latest_sample_t_ms: None,
            display_t_ms: None,
            last_step_local_ms: None,
            last_batch_local_ms: None,
            observed_burst_ms: 40.0,
        }
    }
}

impl GraphCursor {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Current adaptive render-behind lag target (ms) derived from observed ETW arrival cadence.
    pub fn target_lag_ms(&self) -> f64 {
        (self.observed_burst_ms * 1.15 + GRAPH_MIN_LAG_MS)
            .clamp(GRAPH_MIN_TARGET_LAG_MS, GRAPH_MAX_TARGET_LAG_MS)
    }

    /// Record the newest sample timestamp from a newly arrived PresentMon batch at monotonic
    /// `now_local_ms`.
    pub fn observe_batch(&mut self, sample_t_ms: f64, now_local_ms: f64) {
        if !sample_t_ms.is_finite() || !now_local_ms.is_finite() {
            return;
        }
        let advanced = match self.latest_sample_t_ms {
            Some(prev) if sample_t_ms > prev => {
                self.latest_sample_t_ms = Some(sample_t_ms);
                true
            }
            Some(prev) if (prev - sample_t_ms) > 2_000.0 => {
                // Major backward clock reset (session/game restart).
                self.reset();
                self.latest_sample_t_ms = Some(sample_t_ms);
                self.last_batch_local_ms = Some(now_local_ms);
                return;
            }
            Some(_) => false,
            None => {
                self.latest_sample_t_ms = Some(sample_t_ms);
                self.last_batch_local_ms = Some(now_local_ms);
                return;
            }
        };

        if advanced {
            if let Some(prev_arrival) = self.last_batch_local_ms {
                let gap = now_local_ms - prev_arrival;
                if gap > 0.0 && gap <= MAX_STREAMING_BURST_GAP_MS {
                    if gap > self.observed_burst_ms {
                        // Instant rise so a single large ETW burst immediately widens the runway.
                        self.observed_burst_ms = gap;
                    } else {
                        // Slow time-based exponential decay back toward smooth low-latency mode.
                        let alpha = 1.0 - (-gap / BURST_DECAY_TAU_MS).exp();
                        self.observed_burst_ms += (gap - self.observed_burst_ms) * alpha;
                    }
                }
            }
            self.last_batch_local_ms = Some(now_local_ms);
        }
    }

    /// Advance the display cursor for a render tick at monotonic `now_local_ms`.
    /// Returns `(head_t_ms, should_animate)`.
    pub fn step(&mut self, now_local_ms: f64) -> (Option<f64>, bool) {
        let Some(latest) = self.latest_sample_t_ms else {
            return (None, false);
        };

        let dt_ms = self
            .last_step_local_ms
            .map(|prev| (now_local_ms - prev).clamp(0.0, 100.0))
            .unwrap_or(16.67);
        self.last_step_local_ms = Some(now_local_ms);

        let target_lag = self.target_lag_ms();
        let target = latest - target_lag;
        let max_head = latest - GRAPH_MIN_LAG_MS;

        let next = match self.display_t_ms {
            None => target,
            Some(prev) => {
                let actual_lag = latest - prev;
                if actual_lag > target_lag + 2_000.0 || actual_lag < -2_000.0 {
                    // Resumed after a long Alt-Tab or loading screen: re-anchor cleanly.
                    target
                } else if actual_lag > target_lag + 30.0 {
                    // Excess buffered lag (e.g. bursts subsided): trim gently at up to 1.08x so
                    // scroll speed looks completely steady while gradually reclaiming latency.
                    let excess = actual_lag - target_lag;
                    let rate = (1.0 + excess / 3_000.0).clamp(1.0, 1.08);
                    (prev + dt_ms * rate).min(max_head)
                } else if actual_lag >= GRAPH_MIN_LAG_MS + 15.0 {
                    // Inside the normal sawtooth jitter band: pure 1.00x real-time glide.
                    (prev + dt_ms).min(max_head)
                } else {
                    // Approaching `max_head` (game paused / Alt-Tabbed, or cold-start first burst):
                    // ease smoothly through the final cushion, then park cleanly at `max_head`.
                    let cushion = (max_head - prev).max(0.0);
                    if cushion > 0.5 {
                        prev + (dt_ms * 0.5).min(cushion)
                    } else {
                        prev.min(max_head)
                    }
                }
            }
        };

        self.display_t_ms = Some(next);
        let should_animate = (max_head - next) > 0.5;
        (Some(next), should_animate)
    }

    /// Peek current cursor state without mutating `last_step_local_ms` (used by scheduler polling).
    pub fn has_runway(&self) -> bool {
        let (Some(latest), Some(cur)) = (self.latest_sample_t_ms, self.display_t_ms) else {
            return self.latest_sample_t_ms.is_some();
        };
        let max_head = latest - GRAPH_MIN_LAG_MS;
        (max_head - cur) > 0.5
    }
}

/// Stateful time-based Y-axis range controller preventing vertical jitter in `Auto` mode while
/// recovering smoothly after a transient spike (e.g. Alt-Tab / loading hitch).
#[derive(Clone, Debug)]
pub struct GraphYAxisScaler {
    current_max_ms: f32,
    below_since_ms: Option<f64>,
    last_update_ms: Option<f64>,
}

impl Default for GraphYAxisScaler {
    fn default() -> Self {
        Self {
            current_max_ms: 16.7,
            below_since_ms: None,
            last_update_ms: None,
        }
    }
}

impl GraphYAxisScaler {
    /// Update and return `(min_ms, max_ms)` for the current frame at monotonic `now_ms`.
    pub fn update(
        &mut self,
        mode: GraphYAxisMode,
        observed_max_ms: Option<f32>,
        now_ms: f64,
    ) -> (f32, f32) {
        let dt_ms = self
            .last_update_ms
            .map(|prev| (now_ms - prev).clamp(0.0, 500.0))
            .unwrap_or(16.6);
        self.last_update_ms = Some(now_ms);

        match mode {
            GraphYAxisMode::Fixed { min_ms, max_ms } => {
                self.current_max_ms = max_ms;
                self.below_since_ms = None;
                (min_ms, max_ms.max(min_ms + 0.5))
            }
            GraphYAxisMode::Auto {
                headroom_factor,
                min_ceiling_ms,
            } => {
                let floor = min_ceiling_ms.clamp(4.0, 250.0);
                let target = observed_max_ms
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|peak| (peak * headroom_factor).max(floor))
                    .unwrap_or(floor)
                    .min(250.0);

                if target > self.current_max_ms {
                    // Expand immediately so spikes never clip off the top.
                    self.current_max_ms = snap_ceiling(target);
                    self.below_since_ms = None;
                } else if target < self.current_max_ms * 0.85 {
                    // Hold steady for 1.0 s after a spike leaves the visible window, then ease
                    // smoothly down (~350 ms time constant) so a 150 ms hitch recovers in ~1.5 s.
                    let since = *self.below_since_ms.get_or_insert(now_ms);
                    if now_ms - since >= 1_000.0 {
                        let alpha = (1.0 - (-dt_ms / 350.0).exp()) as f32;
                        let target_snapped = snap_ceiling(target.max(floor));
                        let next = self.current_max_ms
                            + (target_snapped - self.current_max_ms) * alpha.clamp(0.02, 0.5);
                        if (next - target_snapped).abs() < 0.25 {
                            self.current_max_ms = target_snapped;
                            self.below_since_ms = None;
                        } else {
                            self.current_max_ms = next.max(floor);
                        }
                    }
                } else {
                    self.below_since_ms = None;
                }

                (0.0, self.current_max_ms.max(floor))
            }
        }
    }

    pub fn current_ceiling_ms(&self) -> f32 {
        self.current_max_ms
    }
}

const CEILING_STEPS: &[f32] = &[
    6.0, 10.0, 16.7, 20.0, 25.0, 33.3, 50.0, 66.7, 100.0, 150.0, 250.0,
];

/// Snap auto ceiling up to neat steps (6 / 10 / 16.7 / 20 / 25 / 33.3 / 50 / ...).
fn snap_ceiling(raw_ms: f32) -> f32 {
    for &step in CEILING_STEPS {
        if raw_ms <= step {
            return step;
        }
    }
    250.0
}

/// Downsample `ring` into invariant 25 ms absolute-time buckets over a 5.0-second rolling window
/// anchored at `t_head_ms` for flicker-free sub-pixel scrolling while preserving every spike.
pub fn graph_fixed_time_buckets(
    ring: &FrameRingBuffer,
    t_head_ms: Option<f64>,
) -> Vec<FixedTimeBucket> {
    let Some(head) = t_head_ms.or_else(|| ring.latest().map(|s| s.t_ms)) else {
        return Vec::new();
    };
    ring.downsample_fixed_buckets(head, DEFAULT_GRAPH_WINDOW_MS, DEFAULT_GRAPH_BUCKET_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_cursor_glides_smoothly_under_smooth_etw_cadence_and_pauses_cleanly() {
        let mut cur = GraphCursor::default();
        let mut local = 1_000.0;
        let mut pm_t = 50_000.0;

        // 500 consecutive 60 Hz ticks (8+ seconds) with smooth 33.3 ms ETW cadence:
        // stays at minimum ~75 ms lag, zero freezes, never drifts past `pm_t - 25 ms`.
        let mut prev_head = None;
        for tick in 0..500 {
            local += 16.67;
            if tick % 2 == 0 {
                pm_t += 33.34;
                cur.observe_batch(pm_t, local);
            }
            let (head, active) = cur.step(local);
            let h = head.unwrap();
            assert!(h <= pm_t - GRAPH_MIN_LAG_MS + 1e-6);
            if let Some(p) = prev_head {
                assert!(h > p, "tick {tick}: cursor froze unexpectedly ({h} <= {p})");
            }
            assert!(active, "tick {tick}: cursor went idle during active stream");
            prev_head = Some(h);
        }
        assert!(
            cur.target_lag_ms() <= 80.0,
            "smooth ETW should stay near minimum latency (got {:.1} ms)",
            cur.target_lag_ms()
        );

        // Pause game (0 new frames for 4 seconds): glides smoothly to `pm_t - 25 ms` then idles.
        for _ in 0..20 {
            local += 16.67;
            cur.step(local);
        }
        local += 4_000.0;
        let (paused_head, active_paused) = cur.step(local);
        assert!((paused_head.unwrap() - (pm_t - GRAPH_MIN_LAG_MS)).abs() < 0.5);
        assert!(!active_paused);

        // Resume after 4 s Alt-Tab: gap > 1.5 s must NOT inflate `target_lag_ms`, and cursor
        // re-anchors cleanly without blank gap.
        let lag_before_resume = cur.target_lag_ms();
        pm_t += 4_000.0;
        cur.observe_batch(pm_t, local);
        assert!(
            (cur.target_lag_ms() - lag_before_resume).abs() < 1e-6,
            "Alt-Tab silence must not inflate adaptive burst buffer"
        );
        let (resumed_head, active_resumed) = cur.step(local);
        assert!(active_resumed);
        assert!((pm_t - resumed_head.unwrap() - cur.target_lag_ms()).abs() < 1.0);
    }

    #[test]
    fn graph_cursor_adapts_to_500ms_and_1000ms_etw_bursts_without_freezing() {
        let mut cur = GraphCursor::default();
        let mut local = 0.0;
        let mut pm_t = 10_000.0;

        // Replicate exact observed Hades 2 burst pattern: 1018 ms, 485 ms, 490 ms repeating.
        let burst_pattern_ms = [1_018.0, 485.0, 490.0];
        let mut pattern_idx = 0usize;
        let mut next_burst_at = burst_pattern_ms[0];

        // Seed initial batch at t=0.
        cur.observe_batch(pm_t, local);
        let _ = cur.step(local);

        let mut prev_head = None;
        let mut steady_ticks = 0usize;
        // Run 15 seconds at 60 Hz (900 ticks).
        for tick in 1..=900 {
            local += 16.67;
            if local >= next_burst_at {
                let burst_span = burst_pattern_ms[pattern_idx % burst_pattern_ms.len()];
                pm_t += burst_span;
                cur.observe_batch(pm_t, local);
                pattern_idx += 1;
                next_burst_at += burst_pattern_ms[pattern_idx % burst_pattern_ms.len()];
            }
            let (head, active) = cur.step(local);
            let h = head.unwrap();
            assert!(h <= pm_t - GRAPH_MIN_LAG_MS + 1e-6);

            // After the very first 1018 ms burst warms up the adaptive jitter buffer (tick > 65),
            // every single 60 Hz tick for the remaining 14 seconds must advance smoothly at ~1.0x!
            if tick > 65 {
                steady_ticks += 1;
                assert!(active, "tick {tick}: froze during 500/1000 ms burst cycle");
                if let Some(p) = prev_head {
                    let step_ms = h - p;
                    assert!(
                        step_ms > 15.0 && step_ms < 19.0,
                        "tick {tick}: non-uniform scroll step {step_ms:.2} ms"
                    );
                }
            }
            prev_head = Some(h);
        }
        assert!(steady_ticks > 800);
        assert!(
            cur.target_lag_ms() >= 1_100.0 && cur.target_lag_ms() <= GRAPH_MAX_TARGET_LAG_MS,
            "expected adaptive lag ~1.15-1.20 s, got {:.1} ms",
            cur.target_lag_ms()
        );
    }

    #[test]
    fn auto_scaler_expands_immediately_and_recovers_smoothly_after_1s_hold() {
        let mut scaler = GraphYAxisScaler::default();
        let mode = GraphYAxisMode::Auto {
            headroom_factor: 1.25,
            min_ceiling_ms: 10.0,
        };

        let mut now = 0.0;
        let (_, max0) = scaler.update(mode, Some(3.0), now);
        assert_eq!(max0, 16.7);

        now += 16.0;
        let (_, max_spike) = scaler.update(mode, Some(120.0), now);
        assert_eq!(max_spike, 150.0);

        for _ in 0..30 {
            now += 16.0;
            let (_, m) = scaler.update(mode, Some(3.0), now);
            assert_eq!(m, 150.0);
        }

        for _ in 0..160 {
            now += 16.0;
            scaler.update(mode, Some(3.0), now);
        }
        assert!(scaler.current_ceiling_ms() <= 12.0);
    }

    #[test]
    fn fixed_mode_returns_exact_bounds() {
        let mut scaler = GraphYAxisScaler::default();
        let bounds = scaler.update(
            GraphYAxisMode::Fixed {
                min_ms: 0.0,
                max_ms: 33.3,
            },
            Some(90.0),
            100.0,
        );
        assert_eq!(bounds, (0.0, 33.3));
    }
}

//! The frame-time graph: which moment is at its right edge (`GraphCursor`), where its columns of
//! frames stand on screen (`GraphGrid`), and the range of its Y axis (`GraphYAxisScaler`).

use millivolt_shared::{DEFAULT_GRAPH_WINDOW_MS, FrameRingBuffer, GraphColumn, GraphYAxisMode};

/// Narrowest stretch of time in one column. Narrower ones hold so few frames that a steady
/// line looks dotted.
const COLUMN_MS: f64 = 40.0;

/// [`GraphGrid::margin_ms`] before the graph has been drawn.
pub const DEFAULT_GRAPH_MARGIN_MS: f64 = COLUMN_MS * 2.0;

/// Frames that came late once may do so again: the longest delay is kept for a while, then fades.
const LATE_KEEP_MS: f64 = 5_000.0;
const LATE_FADE_MS: f64 = 10_000.0;

/// Longest delivery delay the graph waits for.
const MOST_LATE_MS: f64 = 1_500.0;

/// The graph closes in on where it should be with this time constant.
const FOLLOW_MS: f64 = 250.0;

/// Slowest the graph runs while it falls back to wait for later frames, as a share of real time.
const SLOWEST: f64 = 0.35;

/// The Y axis makes room for a spike with this time constant.
const RISE_MS: f64 = 50.0;

/// A source's clock that steps back by this much, or ahead by [`CLOCK_AHEAD_MS`], is a new clock.
const CLOCK_BACK_MS: f64 = 2_000.0;
const CLOCK_AHEAD_MS: f64 = 20_000.0;

/// Chooses the moment at the graph's right edge.
///
/// Frames arrive in groups and late, so the graph runs a little behind them: as far as frames have
/// recently been late, and no further. It moves at the speed of real time, waits at the newest
/// frame while none arrive, and slides after them when they do.
#[derive(Clone, Debug, Default)]
pub struct GraphCursor {
    /// Present time of the newest frame, on the source's clock.
    newest_ms: Option<f64>,
    /// Smallest difference seen between our clock and the source's when a frame arrived.
    offset_ms: f64,
    late_ms: f64,
    /// When frames were last about that late.
    late_at_ms: f64,
    last_arrival_ms: f64,
    head_ms: Option<f64>,
    last_step_ms: f64,
    /// Distance to keep from the newest frame, so the last column is finished.
    margin_ms: f64,
}

impl GraphCursor {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Note frames that arrived at `now_ms`, oldest first. Returns `true` if they are on another
    /// clock than the ones before, which then don't belong on the same graph.
    pub fn observe(&mut self, present_times: &[f64], now_ms: f64) -> bool {
        let Some(&newest) = present_times.last().filter(|t| t.is_finite()) else {
            return false;
        };
        let offset = now_ms - newest;
        let Some(previous) = self.newest_ms else {
            self.newest_ms = Some(newest);
            self.offset_ms = offset;
            self.last_arrival_ms = now_ms;
            return false;
        };
        let waited = now_ms - self.last_arrival_ms;
        if newest < previous - CLOCK_BACK_MS || newest > previous + waited + CLOCK_AHEAD_MS {
            self.reset();
            self.observe(present_times, now_ms);
            return true;
        }
        self.newest_ms = Some(newest.max(previous));
        self.offset_ms = self.offset_ms.min(offset);
        self.last_arrival_ms = now_ms;

        // A frame is reported once the next one is presented, so the second one tells how long
        // this group had to wait. A game that hangs sends nothing, which is not a late delivery.
        let ready = present_times.get(1).copied().unwrap_or(newest);
        let late = (now_ms - self.offset_ms - ready)
            .min(waited)
            .clamp(0.0, MOST_LATE_MS);
        if late >= self.late_ms * 0.9 {
            self.late_ms = self.late_ms.max(late);
            self.late_at_ms = now_ms;
        } else if now_ms - self.late_at_ms > LATE_KEEP_MS {
            self.late_ms += (late - self.late_ms) * (1.0 - (-waited / LATE_FADE_MS).exp());
        }
        false
    }

    /// How far behind the newest possible frame the graph runs.
    pub fn delay_ms(&self) -> f64 {
        self.late_ms * 1.1 + self.margin_ms
    }

    /// The moment at the right edge at `now_ms`. `margin_ms` is the distance to keep from the
    /// newest frame.
    pub fn step(&mut self, now_ms: f64, margin_ms: f64) -> Option<f64> {
        let newest = self.newest_ms?;
        self.margin_ms = margin_ms;
        let limit = newest - margin_ms;
        let goal = (now_ms - self.offset_ms - self.delay_ms()).min(limit);
        let elapsed = (now_ms - self.last_step_ms).max(0.0);
        self.last_step_ms = now_ms;
        let head = match self.head_ms {
            Some(head) if (goal - head).abs() < DEFAULT_GRAPH_WINDOW_MS => {
                let moved = head + elapsed;
                let follow = 1.0 - (-elapsed / FOLLOW_MS).exp();
                (moved + (goal - moved) * follow)
                    .max(head + elapsed * SLOWEST)
                    .min(limit)
                    .max(head)
            }
            _ => goal,
        };
        self.head_ms = Some(head);
        Some(head)
    }

    /// Whether the graph still has frames to move on to.
    pub fn has_runway(&self) -> bool {
        match (self.newest_ms, self.head_ms) {
            (Some(newest), Some(head)) => newest - self.margin_ms - head > 0.5,
            (newest, _) => newest.is_some(),
        }
    }
}

/// Where the graph's columns stand, in whole pixels.
///
/// A column is a whole number of pixels wide and the graph moves by whole pixels, so every point
/// is drawn exactly alike in each picture. Thin lines that move by fractions of a pixel change
/// their brightness each time and shimmer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphGrid {
    width_px: i64,
    ms_per_px: f64,
    column_px: i64,
}

impl GraphGrid {
    pub fn new(width_px: u32) -> Self {
        let width_px = i64::from(width_px.max(1));
        let ms_per_px = DEFAULT_GRAPH_WINDOW_MS / width_px as f64;
        Self {
            width_px,
            ms_per_px,
            column_px: ((COLUMN_MS / ms_per_px).round() as i64).max(1),
        }
    }

    pub fn column_ms(&self) -> f64 {
        self.ms_per_px * self.column_px as f64
    }

    /// Distance the right edge keeps from the newest frame, so that only finished columns show.
    pub fn margin_ms(&self) -> f64 {
        self.column_ms() * 2.0
    }

    /// The columns in view with `head_ms` at the right edge, and one more on either side. Each
    /// comes with the distance of its middle from the left edge in pixels.
    pub fn columns(&self, ring: &FrameRingBuffer, head_ms: f64) -> Vec<(f32, GraphColumn)> {
        let Some(newest) = ring.latest().map(|s| s.t_ms) else {
            return Vec::new();
        };
        if !head_ms.is_finite() || !newest.is_finite() {
            return Vec::new();
        }
        let middle = |index: i64| (index as f64 + 0.5) * self.column_px as f64;
        let finished = (newest / self.column_ms()).floor() as i64 - 1;
        let right_px = ((head_ms / self.ms_per_px).floor()).min(middle(finished).floor()) as i64;
        let left_px = right_px - self.width_px;
        let first = left_px.div_euclid(self.column_px) - 1;
        let last = (right_px.div_euclid(self.column_px) + 1).min(finished);
        ring.graph_columns(self.column_ms(), first, last)
            .into_iter()
            .map(|c| ((middle(c.index) - left_px as f64) as f32, c))
            .collect()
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
        let since_last_ms = self.last_update_ms.map(|prev| now_ms - prev);
        let dt_ms = since_last_ms.unwrap_or(16.6).clamp(0.0, 500.0);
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
                    // Rise fast but not in one jump, which would flash. A picture that doesn't
                    // follow another one gets its range at once.
                    let ceiling = snap_ceiling(target);
                    let follows = since_last_ms.is_some_and(|ms| ms > 0.0 && ms < 500.0);
                    let next = ease_range(self.current_max_ms, ceiling, dt_ms / RISE_MS);
                    self.current_max_ms = if follows && next < ceiling * 0.98 {
                        next
                    } else {
                        ceiling
                    };
                    self.below_since_ms = None;
                } else if target < self.current_max_ms * 0.85 {
                    // Hold steady for 1.0 s after a spike leaves the visible window, then ease
                    // smoothly down (~350 ms time constant) so a 150 ms hitch recovers in ~1.5 s.
                    let since = *self.below_since_ms.get_or_insert(now_ms);
                    if now_ms - since >= 1_000.0 {
                        let target_snapped = snap_ceiling(target.max(floor));
                        let next = ease_range(self.current_max_ms, target_snapped, dt_ms / 350.0);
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

/// Move a range from `from` towards `to`, by the same ratio in the same time. The line on screen
/// then moves evenly, however far apart they are.
fn ease_range(from: f32, to: f32, time_constants: f64) -> f32 {
    to * (from / to).powf((-time_constants).exp() as f32)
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

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::FrameSample;

    const MARGIN: f64 = 50.0;
    const TICK: f64 = 16.67;

    /// Frames of a game with frame times from `frametime`, delivered at the times in `arrivals`.
    /// Returns the right edge's distance from now at each tick, and each step it made.
    fn play(
        cursor: &mut GraphCursor,
        seconds: f64,
        frametime: impl Fn(f64) -> f64,
        delivers: impl Fn(f64) -> bool,
    ) -> Vec<(f64, f64, f64)> {
        const CLOCK: f64 = 50_000.0;
        let (mut now, mut presented, mut waiting) = (0.0, 0.0, Vec::new());
        let mut heads: Vec<(f64, f64, f64)> = Vec::new();
        while now < seconds * 1_000.0 {
            now += TICK;
            while presented + frametime(presented) <= now {
                presented += frametime(presented);
                waiting.push(presented + CLOCK);
            }
            if delivers(now) && !waiting.is_empty() {
                assert!(!cursor.observe(&waiting, now));
                waiting.clear();
            }
            if let Some(head) = cursor.step(now, MARGIN) {
                let head = head - CLOCK;
                let step = heads
                    .last()
                    .map_or(TICK, |(_, previous, _)| head - previous);
                heads.push((now, head, step));
            }
        }
        heads
    }

    #[test]
    fn a_steady_game_moves_at_the_speed_of_time_just_behind_the_newest_frame() {
        let mut cursor = GraphCursor::default();
        let heads = play(&mut cursor, 10.0, |_| 8.3, |_| true);
        for (now, head, step) in heads.iter().filter(|h| h.0 > 2_000.0) {
            assert!((step - TICK).abs() < 0.5, "step {step} at {now}");
            assert!(now - head < 100.0, "{} behind at {now}", now - head);
        }
    }

    #[test]
    fn frames_that_come_in_bursts_dont_stop_the_graph() {
        // Seen with Hades II: 1,018, 485 and 490 ms between deliveries.
        let due = |now: f64| {
            let t = now % 1_993.0;
            [0.0, 1_018.0, 1_503.0]
                .iter()
                .any(|d| (0.0..TICK).contains(&(t - d)))
        };
        let mut cursor = GraphCursor::default();
        let heads = play(&mut cursor, 20.0, |_| 4.2, due);
        for (now, _, step) in heads.iter().filter(|h| h.0 > 5_000.0) {
            assert!((step - TICK).abs() < 1.5, "step {step} at {now}");
        }
        assert!((900.0..1_300.0).contains(&cursor.delay_ms()));
    }

    #[test]
    fn a_hitch_is_caught_up_with_at_once_and_doesnt_delay_the_graph() {
        // One frame of 1.5 s, as when a game loads.
        let mut cursor = GraphCursor::default();
        let slow = |t: f64| {
            if (3_000.0..3_008.0).contains(&t) {
                1_500.0
            } else {
                8.0
            }
        };
        let heads = play(&mut cursor, 8.0, slow, |_| true);
        assert!(heads.iter().all(|(_, _, step)| *step >= 0.0));
        for (now, head, _) in heads.iter().filter(|h| h.0 > 5_800.0) {
            assert!(now - head < 110.0, "{} behind at {now}", now - head);
        }
        assert!(cursor.delay_ms() < 110.0, "{}", cursor.delay_ms());
    }

    #[test]
    fn older_frames_sent_at_the_start_dont_count_as_late() {
        let mut cursor = GraphCursor::default();
        for part in 0..5 {
            let times: Vec<f64> = (0..250)
                .map(|i| 1_000.0 + f64::from(part * 250 + i) * 4.0)
                .collect();
            assert!(!cursor.observe(&times, 100.0));
        }
        assert!(cursor.has_runway());
        assert_eq!(cursor.step(100.0, MARGIN), Some(5_996.0 - MARGIN));
        assert!(!cursor.has_runway());
    }

    #[test]
    fn another_clock_starts_the_graph_again() {
        let mut cursor = GraphCursor::default();
        assert!(!cursor.observe(&[90_000.0], 0.0));
        cursor.step(16.0, MARGIN);
        assert!(!cursor.observe(&[89_990.0], 16.0), "slightly out of order");
        assert!(cursor.observe(&[500.0], 32.0));
        assert_eq!(cursor.step(32.0, MARGIN), Some(450.0));
        assert!(cursor.observe(&[39_641_616.0], 48.0));
    }

    fn steady(frames: u32, ms: f32) -> FrameRingBuffer {
        let mut ring = FrameRingBuffer::default();
        for i in 0..frames {
            ring.push(FrameSample {
                t_ms: 7_000.0 + f64::from(i) * f64::from(ms),
                frametime_ms: ms,
            });
        }
        ring
    }

    #[test]
    fn the_graph_reaches_both_edges_at_every_width() {
        for width in [56, 88, 110, 176, 212, 265, 318, 424, 742] {
            let grid = GraphGrid::new(width);
            for ms in [2.0, 8.33, 16.7, 40.0, 120.0] {
                let ring = steady((8_000.0 / ms) as u32, ms);
                let newest = ring.latest().unwrap().t_ms;
                for late in [0.0, grid.margin_ms(), 90.0, 1_100.0] {
                    let columns = grid.columns(&ring, newest - late);
                    let (first, last) = (columns[0].0, columns.last().unwrap().0);
                    assert!(first <= 0.0, "{width} px, {ms} ms: starts at {first}");
                    assert!(last >= width as f32, "{width} px, {ms} ms: ends at {last}");
                    let gaps = columns.windows(2).map(|w| w[1].0 - w[0].0);
                    assert!(gaps.into_iter().all(|gap| gap == grid.column_px as f32));
                }
            }
        }
    }

    #[test]
    fn points_move_by_whole_pixels_and_keep_their_values() {
        for width in [88, 212, 265, 318] {
            let grid = GraphGrid::new(width);
            let mut ring = steady(1_200, 8.33);
            for spike in [300, 700, 1_000] {
                ring.push(FrameSample {
                    t_ms: 17_000.0 + f64::from(spike),
                    frametime_ms: 21.0,
                });
            }
            let head = ring.latest().unwrap().t_ms - 400.0;
            let before = grid.columns(&ring, head);
            for ahead in [3.0, 16.7, 50.0, 133.0] {
                let after = grid.columns(&ring, head + ahead);
                let moved: Vec<f32> = after
                    .iter()
                    .filter_map(|(x, c)| {
                        let (was, _) = before.iter().find(|(_, b)| b == c)?;
                        Some(was - x)
                    })
                    .collect();
                assert!(moved.len() > 40, "{width} px: most points are the same");
                assert!(moved.iter().all(|m| *m == moved[0] && m.fract() == 0.0));
            }
        }
    }

    #[test]
    fn auto_scaler_makes_room_within_a_moment_and_recovers_smoothly_after_1s_hold() {
        let mut scaler = GraphYAxisScaler::default();
        let mode = GraphYAxisMode::Auto {
            headroom_factor: 1.25,
            min_ceiling_ms: 10.0,
        };

        let mut now = 0.0;
        let (_, max0) = scaler.update(mode, Some(3.0), now);
        assert_eq!(max0, 16.7);

        now += 16.0;
        let (_, first) = scaler.update(mode, Some(120.0), now);
        assert!((17.0..50.0).contains(&first), "{first}");
        for _ in 0..16 {
            now += 16.0;
            scaler.update(mode, Some(120.0), now);
        }
        assert_eq!(scaler.current_ceiling_ms(), 150.0);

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

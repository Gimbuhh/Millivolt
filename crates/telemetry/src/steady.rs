//! Longer time windows for the two live readings that jump because of how they are calculated:
//! the 1 % low, which a frame or two decide within a single second, and the CPU usage.

use std::collections::VecDeque;

use millivolt_shared::FrameSample;

use crate::presentmon::FRAME_STALL_MS;

/// The 1 % low covers this much time. Time instead of a number of frames, so the value behaves
/// the same at 60 and at 240 FPS.
const LOW_WINDOW_MS: f64 = 10_000.0;

/// Fewest frames for a 1 % low before the window is full, as in the benchmark: with fewer, the
/// single slowest frame would be the value.
const MIN_FRAMES: usize = 100;

/// Frames this far behind the newest one come from another source, which counts time differently.
const RESTART_BACKWARDS_MS: f64 = 1_000.0;

/// CPU usage is averaged over this much time.
const CPU_WINDOW_MS: u64 = 2_000;

/// 1 % low of the tracked game's last ten seconds, from its per-frame data.
///
/// The PresentMon Service could calculate it in a second query, but its client library keeps at
/// most 4,096 frames per swap chain (`Middleware.cpp` at v2.6.1), so above 409 FPS such a query
/// would silently cover less than ten seconds. Both frame sources deliver every frame anyway.
#[derive(Debug, Default)]
pub struct OnePercentLow {
    frames: VecDeque<FrameSample>,
    /// Frames have already left the window, so it covers the full ten seconds.
    full: bool,
}

impl OnePercentLow {
    pub fn clear(&mut self) {
        self.frames.clear();
        self.full = false;
    }

    /// Add new frames in the order they were shown. After a pause as long as a stall the window
    /// starts again, without the frame that spans the pause.
    pub fn push(&mut self, samples: &[FrameSample]) {
        for &sample in samples {
            if !sample.t_ms.is_finite()
                || !sample.frametime_ms.is_finite()
                || sample.frametime_ms <= 0.0
            {
                continue;
            }
            if let Some(last) = self.frames.back() {
                let step = sample.t_ms - last.t_ms;
                if step > FRAME_STALL_MS as f64 {
                    self.clear();
                    continue;
                }
                if step < -RESTART_BACKWARDS_MS {
                    self.clear();
                }
            }
            self.frames.push_back(sample);
            while self
                .frames
                .front()
                .is_some_and(|f| sample.t_ms - f.t_ms >= LOW_WINDOW_MS)
            {
                self.frames.pop_front();
                self.full = true;
            }
        }
    }

    /// The frame rate that 99 % of the frames reach (nearest rank, as in the benchmark). `None`
    /// until there are enough frames for it to mean something.
    pub fn fps(&self) -> Option<f32> {
        if self.frames.is_empty() || (!self.full && self.frames.len() < MIN_FRAMES) {
            return None;
        }
        let mut times: Vec<f32> = self.frames.iter().map(|f| f.frametime_ms).collect();
        let rank = (times.len() * 99).div_ceil(100) - 1;
        let (_, slow, _) = times.select_nth_unstable_by(rank, f32::total_cmp);
        Some(1_000.0 / *slow)
    }
}

/// CPU usage averaged over the last two seconds. Each reading already covers the time since the
/// one before it, so together they cover the whole window.
#[derive(Debug, Default)]
pub struct CpuUsageAverage {
    readings: VecDeque<(u64, f32)>,
}

impl CpuUsageAverage {
    /// Add the newest reading and return the average. A missing reading stays missing: older
    /// ones never stand in for it.
    pub fn add(&mut self, now_ms: u64, usage_pct: Option<f32>) -> Option<f32> {
        let Some(usage) = usage_pct.filter(|u| u.is_finite()) else {
            self.readings.clear();
            return None;
        };
        self.readings
            .retain(|&(t, _)| t <= now_ms && now_ms - t < CPU_WINDOW_MS);
        self.readings.push_back((now_ms, usage));
        let sum: f32 = self.readings.iter().map(|&(_, u)| u).sum();
        Some(sum / self.readings.len() as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(start_ms: f64, count: u32, ms: f32) -> Vec<FrameSample> {
        (0..count)
            .map(|i| FrameSample {
                t_ms: start_ms + f64::from(i) * f64::from(ms),
                frametime_ms: ms,
            })
            .collect()
    }

    #[test]
    fn one_slow_second_counts_for_ten_seconds_and_then_leaves() {
        let mut low = OnePercentLow::default();
        // 20 slow frames of 1,200 are more than 1 %.
        let mut frames = run(0.0, 3_000, 8.0);
        for f in &mut frames[300..320] {
            f.frametime_ms = 20.0;
        }
        low.push(&frames[..1_250]);
        assert_eq!(low.frames.len(), 1_250, "exactly ten seconds at 125 FPS");
        assert_eq!(low.fps(), Some(50.0));
        low.push(&frames[1_250..1_540]);
        assert_eq!(low.fps(), Some(50.0), "still inside the window");
        low.push(&frames[1_540..1_600]);
        assert_eq!(low.fps(), Some(125.0));
    }

    #[test]
    fn a_single_slow_frame_does_not_decide_the_value() {
        let mut low = OnePercentLow::default();
        let mut frames = run(0.0, 100, 8.0);
        frames[50].frametime_ms = 80.0;
        low.push(&frames);
        assert_eq!(low.fps(), Some(125.0));
    }

    #[test]
    fn it_waits_for_enough_frames_but_not_forever() {
        let mut low = OnePercentLow::default();
        let frames = run(0.0, 100, 10.0);
        low.push(&frames[..99]);
        assert_eq!(low.fps(), None);
        low.push(&frames[99..]);
        assert_eq!(low.fps(), Some(100.0));

        // At 5 FPS ten seconds never hold 100 frames; a full window is enough.
        low.clear();
        let frames = run(0.0, 60, 200.0);
        low.push(&frames[..50]);
        assert_eq!(low.fps(), None);
        low.push(&frames[50..]);
        assert_eq!(low.fps(), Some(5.0));
    }

    #[test]
    fn it_starts_again_after_a_pause_or_another_source() {
        let mut low = OnePercentLow::default();
        low.push(&run(0.0, 200, 10.0));
        assert!(low.fps().is_some());
        // The first frame after a pause carries the pause as its frame time.
        let mut after = run(6_000.0, 101, 10.0);
        after[0].frametime_ms = 4_000.0;
        low.push(&after[..100]);
        assert_eq!(low.fps(), None);
        low.push(&after[100..]);
        assert_eq!(low.fps(), Some(100.0));

        low.push(&run(0.0, 50, 10.0));
        assert_eq!(low.frames.len(), 50, "an earlier clock is another source");

        low.push(&[FrameSample {
            t_ms: f64::NAN,
            frametime_ms: 1.0,
        }]);
        assert_eq!(low.frames.len(), 50);
    }

    #[test]
    fn cpu_usage_covers_two_seconds() {
        let mut cpu = CpuUsageAverage::default();
        assert_eq!(cpu.add(0, Some(8.0)), Some(8.0));
        assert_eq!(cpu.add(500, Some(20.0)), Some(14.0));
        assert_eq!(cpu.add(1_000, Some(8.0)), Some(12.0));
        assert_eq!(cpu.add(1_500, Some(12.0)), Some(12.0));
        // The reading from two seconds ago leaves.
        assert_eq!(cpu.add(2_000, Some(20.0)), Some(15.0));
    }

    #[test]
    fn a_missing_cpu_reading_is_never_filled_in() {
        let mut cpu = CpuUsageAverage::default();
        cpu.add(0, Some(50.0));
        assert_eq!(cpu.add(500, None), None);
        assert_eq!(cpu.add(1_000, Some(10.0)), Some(10.0));
        // After sleep, or a clock set back, old readings don't count.
        assert_eq!(cpu.add(60_000, Some(30.0)), Some(30.0));
        assert_eq!(cpu.add(5_000, Some(70.0)), Some(70.0));
    }
}

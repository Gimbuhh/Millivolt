//! Which step the telemetry worker is in, so a step that never returns can be named.
//!
//! The worker marks each step as it enters it. Another thread that already runs (the desktop's
//! service poller) reads the mark and logs a step that has not finished in time. Nothing here
//! times out or retries: a driver call that never returns cannot be cancelled from user mode.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

/// A step of one telemetry worker pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
    /// Waiting for the next pass. Never reported as stalled.
    Idle = 0,
    Controls,
    Overlay,
    ServiceState,
    GpuSensors,
    CpuSensors,
    Memory,
    GameWatch,
    PresentMon,
    GraphicsApi,
    Publish,
    Frames,
}

impl Stage {
    fn from_u8(v: u8) -> Self {
        use Stage::*;
        [
            Idle,
            Controls,
            Overlay,
            ServiceState,
            GpuSensors,
            CpuSensors,
            Memory,
            GameWatch,
            PresentMon,
            GraphicsApi,
            Publish,
            Frames,
        ]
        .get(usize::from(v))
        .copied()
        .unwrap_or(Idle)
    }
}

/// One worker's current step and when it started.
#[derive(Debug, Default)]
pub struct StageMark {
    stage: AtomicU8,
    since_ms: AtomicU64,
}

fn now_ms() -> u64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = EPOCH.get_or_init(std::time::Instant::now);
    // Start at 1 ms so `since != 0` always distinguishes a busy step from an uninitialized mark.
    u64::try_from(start.elapsed().as_millis())
        .unwrap_or(u64::MAX - 1)
        .saturating_add(1)
}

impl StageMark {
    pub const fn new() -> Self {
        Self {
            stage: AtomicU8::new(0),
            since_ms: AtomicU64::new(0),
        }
    }

    pub fn enter(&self, stage: Stage) {
        self.since_ms.store(now_ms(), Ordering::Relaxed);
        self.stage.store(stage as u8, Ordering::Relaxed);
    }

    /// The step the worker has been in for at least `min_ms`, with how long, if any.
    pub fn stalled(&self, min_ms: u64) -> Option<(Stage, u64)> {
        let stage = Stage::from_u8(self.stage.load(Ordering::Relaxed));
        let since = self.since_ms.load(Ordering::Relaxed);
        let held = now_ms().saturating_sub(since);
        (stage != Stage::Idle && since != 0 && held >= min_ms).then_some((stage, held))
    }
}

/// The desktop telemetry worker's mark. One worker runs per process.
pub static HUB_STAGE: StageMark = StageMark::new();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_busy_step_held_long_enough_counts_as_stalled() {
        let mark = StageMark::new();
        assert_eq!(mark.stalled(0), None, "nothing entered yet");
        mark.enter(Stage::GpuSensors);
        assert_eq!(mark.stalled(0).map(|(s, _)| s), Some(Stage::GpuSensors));
        assert_eq!(mark.stalled(60_000), None, "not held long enough");
        mark.enter(Stage::Idle);
        assert_eq!(mark.stalled(0), None, "waiting is not a stall");
        for v in 0..=u8::MAX {
            let _ = Stage::from_u8(v);
        }
        assert_eq!(Stage::from_u8(Stage::Frames as u8), Stage::Frames);
    }
}

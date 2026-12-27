//! Deterministic cadence controller for the overlay present loop.
//!
//! Uses [`Clock`] so cadence switching (60/30/15/4 Hz, 2-4 Hz when graph hidden, zero presents
//! when HUD hidden) is unit-tested without sleeps or hardware.

use std::sync::Arc;

use millivolt_shared::{Clock, OverlayLayout};

/// Decision returned by [`RenderScheduler::evaluate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleDecision {
    /// HUD is hidden (`visible == false`) or no redraw is pending: sleep until a pipe/window event
    /// wakes the thread. Zero DXGI presents.
    SleepUntilEvent,
    /// Wait up to `wait_ms` milliseconds for the next cadence slot (waking early on pipe events).
    WaitMs(u32),
    /// A present is due now: wait on the swapchain waitable object, render, and call `Present`.
    PresentNow,
}

/// Pure cadence state machine owned by the overlay main loop.
pub struct RenderScheduler<C: Clock> {
    clock: Arc<C>,
    visible: bool,
    effective_hz: u32,
    dirty: bool,
    last_slot_ms: Option<u64>,
}

impl<C: Clock> RenderScheduler<C> {
    pub fn new(clock: Arc<C>, layout: &OverlayLayout, visible: bool) -> Self {
        Self {
            clock,
            visible,
            effective_hz: layout.effective_visible_hz(),
            dirty: visible,
            last_slot_ms: None,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn effective_hz(&self) -> u32 {
        if self.visible { self.effective_hz } else { 0 }
    }

    /// Apply a new layout (recomputes effective cadence and marks dirty for immediate redraw).
    pub fn apply_layout(&mut self, layout: &OverlayLayout) {
        self.effective_hz = layout.effective_visible_hz();
        if self.visible {
            self.dirty = true;
            // Allow an immediate redraw on layout/preset switch.
            self.last_slot_ms = None;
        }
    }

    /// Toggle HUD visibility. Hiding clears pending presents; showing triggers an immediate present.
    pub fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.dirty = visible;
            if visible {
                self.last_slot_ms = None;
            }
        }
    }

    /// Mark that new telemetry, frame samples, geometry, or pixel-shift state requires a redraw.
    pub fn mark_dirty(&mut self) {
        if self.visible {
            self.dirty = true;
        }
    }

    /// Record that a frame was just presented at the current clock time.
    pub fn record_presented(&mut self) {
        let now = self.clock.monotonic_ms();
        let period = self.period_ms();
        // Keep the cadence anchored across late wakes, skipping any missed slots.
        self.last_slot_ms = Some(match self.last_slot_ms {
            Some(last) if now.saturating_sub(last) >= period => now - (now - last) % period,
            _ => now,
        });
        self.dirty = false;
    }

    fn period_ms(&self) -> u64 {
        (1_000u64 / u64::from(self.effective_hz.max(1))).max(1)
    }

    /// Decide whether to sleep indefinitely, wait for the next cadence tick, or present now.
    pub fn evaluate(&self) -> ScheduleDecision {
        if !self.visible {
            return ScheduleDecision::SleepUntilEvent;
        }
        if !self.dirty {
            return ScheduleDecision::SleepUntilEvent;
        }

        let Some(last_ms) = self.last_slot_ms else {
            return ScheduleDecision::PresentNow;
        };

        let period_ms = self.period_ms();
        let now_ms = self.clock.monotonic_ms();
        let next_due = last_ms.saturating_add(period_ms);

        if now_ms >= next_due {
            ScheduleDecision::PresentNow
        } else {
            let wait = (next_due - now_ms).min(u64::from(u32::MAX)) as u32;
            ScheduleDecision::WaitMs(wait.max(1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{GraphCadenceHz, MockClock};

    #[test]
    fn hidden_hud_never_presents() {
        let clock = Arc::new(MockClock::new(100));
        let layout = OverlayLayout::classic_compact();
        let mut sched = RenderScheduler::new(Arc::clone(&clock), &layout, false);

        assert_eq!(sched.effective_hz(), 0);
        assert_eq!(sched.evaluate(), ScheduleDecision::SleepUntilEvent);

        sched.mark_dirty();
        assert_eq!(sched.evaluate(), ScheduleDecision::SleepUntilEvent);

        sched.set_visible(true);
        assert_eq!(sched.effective_hz(), 60);
        assert_eq!(sched.evaluate(), ScheduleDecision::PresentNow);
    }

    #[test]
    fn switches_between_60hz_graph_and_2hz_text_only() {
        let clock = Arc::new(MockClock::new(100));
        let mut layout = OverlayLayout::classic_compact();
        layout.graph_hz = GraphCadenceHz::Hz60;
        layout.text_hz = 2;

        let mut sched = RenderScheduler::new(Arc::clone(&clock), &layout, true);
        assert_eq!(sched.evaluate(), ScheduleDecision::PresentNow);
        sched.record_presented();

        // Not dirty -> sleeps until next event (no idle spinning).
        assert_eq!(sched.evaluate(), ScheduleDecision::SleepUntilEvent);

        // New frame batch arrives 5 ms later -> waits ~11 ms for 60 Hz slot (16 ms period).
        clock.advance_ms(5);
        sched.mark_dirty();
        assert_eq!(sched.evaluate(), ScheduleDecision::WaitMs(11));

        clock.advance_ms(11);
        assert_eq!(sched.evaluate(), ScheduleDecision::PresentNow);
        sched.record_presented();

        clock.advance_ms(39);
        sched.record_presented();
        sched.mark_dirty();
        assert_eq!(sched.evaluate(), ScheduleDecision::WaitMs(9));

        // Hide the frametime graph -> cadence drops to 2 Hz (500 ms period).
        layout.sections.frametime_graph.enabled = false;
        sched.apply_layout(&layout);
        assert_eq!(sched.effective_hz(), 2);
        // Immediate present on layout change:
        assert_eq!(sched.evaluate(), ScheduleDecision::PresentNow);
        sched.record_presented();

        // Next dirty update after 100 ms waits 400 ms.
        clock.advance_ms(100);
        sched.mark_dirty();
        assert_eq!(sched.evaluate(), ScheduleDecision::WaitMs(400));

        clock.advance_ms(400);
        assert_eq!(sched.evaluate(), ScheduleDecision::PresentNow);
    }

    #[test]
    fn wall_clock_step_back_never_freezes_scheduler() {
        struct SkewClock {
            wall_ms: std::sync::atomic::AtomicU64,
            mono_ms: std::sync::atomic::AtomicU64,
        }
        impl Clock for SkewClock {
            fn now_unix_s(&self) -> u64 {
                self.wall_ms.load(std::sync::atomic::Ordering::SeqCst) / 1_000
            }
            fn now_unix_ms(&self) -> u64 {
                self.wall_ms.load(std::sync::atomic::Ordering::SeqCst)
            }
            fn monotonic_ms(&self) -> u64 {
                self.mono_ms.load(std::sync::atomic::Ordering::SeqCst)
            }
        }
        let clock = Arc::new(SkewClock {
            wall_ms: std::sync::atomic::AtomicU64::new(10_000_000),
            mono_ms: std::sync::atomic::AtomicU64::new(1_000),
        });
        let layout = OverlayLayout::classic_compact();
        let mut sched = RenderScheduler::new(Arc::clone(&clock), &layout, true);
        sched.mark_dirty();
        assert_eq!(sched.evaluate(), ScheduleDecision::PresentNow);
        sched.record_presented();

        // Wall clock steps back 1 hour while monotonic time advances 20 ms.
        clock
            .wall_ms
            .store(10_000_000 - 3_600_000, std::sync::atomic::Ordering::SeqCst);
        clock
            .mono_ms
            .store(1_020, std::sync::atomic::Ordering::SeqCst);
        sched.mark_dirty();
        assert_eq!(sched.evaluate(), ScheduleDecision::PresentNow);
    }
}

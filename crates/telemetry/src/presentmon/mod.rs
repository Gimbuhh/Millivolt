//! Intel PresentMon 2.x SDK client with automatic reconnect backoff and PID re-tracking.

pub mod ffi;

use std::sync::Arc;

use millivolt_shared::{
    Clock, FrameBatch, FrameSample, FrameStats, GraphicsApi, PresentMode, PresentMonStatus,
};
use tracing::{info, warn};

/// Exponential reconnect backoff steps in milliseconds (2s -> 5s -> 10s -> 30s cap).
const RECONNECT_BACKOFF_MS: &[u64] = &[2_000, 5_000, 10_000, 30_000];

/// How long a tracked game may go without a new frame before its frame stats count as stale.
/// PresentMon's dynamic query keeps reporting the last window's FPS when a game stops
/// presenting (seen live 2026-12-11: Hades II hung after a driver reset and the overlay kept
/// showing 240 FPS), so stats are dropped once the per-frame stream has been silent this long.
pub(crate) const FRAME_STALL_MS: u64 = 2_000;

/// Errors returned by [`PresentMonBackend`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PresentMonError {
    #[error("PresentMon unavailable: {0}")]
    Unavailable(String),
    #[error("PresentMon session dropped: {0}")]
    SessionDropped(String),
    #[error("PresentMon reported invalid PID")]
    InvalidPid,
    #[error("PresentMon API failure: {0}")]
    ApiFailure(String),
}

/// Decoded dynamic query sample for the active swapchain of a tracked process.
#[derive(Clone, Debug, PartialEq)]
pub struct DynamicPollSample {
    pub swapchain_address: u64,
    pub frames: FrameStats,
    pub present_mode: PresentMode,
    pub graphics_api: GraphicsApi,
}

/// Low-level PresentMon session operations (implemented by [`ffi::NativePresentMonBackend`] and mocks).
pub trait PresentMonBackend: Send {
    fn connect(&mut self) -> Result<String, PresentMonError>;
    fn disconnect(&mut self);
    /// Disconnect and release the middleware DLL so an installer can replace it.
    fn unload(&mut self) {
        self.disconnect();
    }
    fn start_tracking(&mut self, pid: u32) -> Result<(), PresentMonError>;
    fn stop_tracking(&mut self, pid: u32) -> Result<(), PresentMonError>;
    fn poll_dynamic(&mut self, pid: u32) -> Result<Option<DynamicPollSample>, PresentMonError>;
    fn consume_frames(
        &mut self,
        pid: u32,
        preferred_swapchain: Option<u64>,
    ) -> Result<Vec<FrameSample>, PresentMonError>;
}

/// Output of polling [`PresentMonClient`] for a target PID.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PresentMonPollOutput {
    pub frames: Option<FrameStats>,
    pub present_mode: PresentMode,
    pub graphics_api: GraphicsApi,
    pub batch: Option<FrameBatch>,
}

/// Resilient PresentMon client managing service availability, exponential backoff reconnects,
/// target PID switches, and dynamic + per-frame queries.
pub struct PresentMonClient<B: PresentMonBackend, C: Clock> {
    backend: B,
    clock: Arc<C>,
    status: PresentMonStatus,
    connected: bool,
    tracked_pid: Option<u32>,
    probed_pid: Option<u32>,
    active_swapchain: Option<u64>,
    backoff_step: usize,
    next_connect_attempt_ms: u64,
    /// Set while a PresentMon Service update runs: no session, DLL unloaded.
    paused: bool,
    /// When the per-frame stream last delivered a frame for `tracked_pid`, or when tracking
    /// began if it hasn't yet: the stats can already be stale by then.
    last_frame_ms: Option<u64>,
}

impl<B: PresentMonBackend, C: Clock> PresentMonClient<B, C> {
    pub fn new(backend: B, clock: Arc<C>) -> Self {
        Self {
            backend,
            clock,
            status: PresentMonStatus::Unavailable {
                reason: "connecting".into(),
            },
            connected: false,
            tracked_pid: None,
            probed_pid: None,
            active_swapchain: None,
            backoff_step: 0,
            next_connect_attempt_ms: 0,
            paused: false,
            last_frame_ms: None,
        }
    }

    /// Remember when the per-frame stream last delivered frames for the tracked game.
    fn note_frames(&mut self, delivered: bool) {
        if delivered {
            self.last_frame_ms = Some(self.clock.monotonic_ms());
        }
    }

    /// True once the tracked game has delivered no frame for [`FRAME_STALL_MS`].
    fn frames_stalled(&self) -> bool {
        self.last_frame_ms
            .is_some_and(|t| self.clock.monotonic_ms().saturating_sub(t) > FRAME_STALL_MS)
    }

    /// Pause (release the session and unload the DLL) or resume (reconnect on the next poll).
    pub fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        if paused {
            info!("pausing PresentMon client");
            self.backend.unload();
            self.connected = false;
            self.tracked_pid = None;
            self.probed_pid = None;
            self.active_swapchain = None;
            self.last_frame_ms = None;
            self.status = PresentMonStatus::Unavailable {
                reason: "frame monitoring paused".into(),
            };
        } else {
            info!("resuming PresentMon client");
            self.backoff_step = 0;
            self.next_connect_attempt_ms = 0;
            self.status = PresentMonStatus::Unavailable {
                reason: "connecting".into(),
            };
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn status(&self) -> PresentMonStatus {
        self.status.clone()
    }

    pub fn is_connected(&mut self) -> bool {
        self.ensure_connected()
    }

    fn ensure_connected(&mut self) -> bool {
        if self.paused {
            return false;
        }
        if self.connected {
            return true;
        }
        let now_ms = self.clock.monotonic_ms();
        if now_ms < self.next_connect_attempt_ms {
            return false;
        }

        match self.backend.connect() {
            Ok(api_version) => {
                info!(api_version = %api_version, "connected to PresentMon Service");
                self.connected = true;
                self.backoff_step = 0;
                self.next_connect_attempt_ms = 0;
                self.tracked_pid = None;
                self.probed_pid = None;
                self.active_swapchain = None;
                self.last_frame_ms = None;
                self.status = PresentMonStatus::Connected { api_version };
                true
            }
            Err(err) => {
                let delay =
                    RECONNECT_BACKOFF_MS[self.backoff_step.min(RECONNECT_BACKOFF_MS.len() - 1)];
                self.backoff_step = (self.backoff_step + 1).min(RECONNECT_BACKOFF_MS.len() - 1);
                self.next_connect_attempt_ms = now_ms.saturating_add(delay);
                let reason = err.to_string();
                match err {
                    PresentMonError::Unavailable(_) => {
                        self.status = PresentMonStatus::Unavailable { reason };
                    }
                    _ => {
                        self.status = PresentMonStatus::Reconnecting { reason };
                    }
                }
                false
            }
        }
    }

    fn handle_session_drop(&mut self, reason: String) {
        warn!(reason = %reason, "PresentMon Service session lost; scheduling reconnect");
        self.backend.disconnect();
        self.connected = false;
        self.tracked_pid = None;
        self.probed_pid = None;
        self.active_swapchain = None;
        self.last_frame_ms = None;
        let now_ms = self.clock.monotonic_ms();
        let delay = RECONNECT_BACKOFF_MS[0];
        self.backoff_step = 1;
        self.next_connect_attempt_ms = now_ms.saturating_add(delay);
        self.status = PresentMonStatus::Reconnecting { reason };
    }

    fn sync_target_pid(&mut self, target_pid: Option<u32>) -> bool {
        if self.tracked_pid == target_pid {
            return true;
        }
        if let Some(old_pid) = self.tracked_pid.take() {
            self.active_swapchain = None;
            self.last_frame_ms = None;
            if let Err(PresentMonError::SessionDropped(reason)) =
                self.backend.stop_tracking(old_pid)
            {
                self.handle_session_drop(reason);
                return false;
            }
        }
        if let Some(new_pid) = target_pid {
            // If `new_pid` was already being probed, promote it directly without restarting tracking.
            if self.probed_pid == Some(new_pid) {
                self.probed_pid = None;
                self.tracked_pid = Some(new_pid);
                self.active_swapchain = None;
                self.last_frame_ms = Some(self.clock.monotonic_ms());
                return true;
            }
            match self.backend.start_tracking(new_pid) {
                Ok(()) => {
                    self.tracked_pid = Some(new_pid);
                    self.active_swapchain = None;
                    self.last_frame_ms = Some(self.clock.monotonic_ms());
                }
                Err(PresentMonError::SessionDropped(reason)) => {
                    self.handle_session_drop(reason);
                    return false;
                }
                Err(PresentMonError::InvalidPid) => {
                    return false;
                }
                Err(e) => {
                    warn!(pid = new_pid, error = %e, "PresentMon start_tracking failed");
                    return false;
                }
            }
        }
        true
    }

    /// Poll PresentMon for `target_pid`, handling connection/reconnection, PID switches, dynamic
    /// window stats, and incremental per-frame samples.
    pub fn poll(&mut self, target_pid: Option<u32>) -> PresentMonPollOutput {
        if !self.ensure_connected() {
            return PresentMonPollOutput::default();
        }
        if !self.sync_target_pid(target_pid) {
            return PresentMonPollOutput::default();
        }
        let Some(pid) = self.tracked_pid else {
            return PresentMonPollOutput::default();
        };

        let dynamic = match self.backend.poll_dynamic(pid) {
            Ok(sample) => sample,
            Err(PresentMonError::SessionDropped(reason)) => {
                self.handle_session_drop(reason);
                return PresentMonPollOutput::default();
            }
            Err(PresentMonError::InvalidPid) => {
                self.tracked_pid = None;
                self.last_frame_ms = None;
                return PresentMonPollOutput::default();
            }
            Err(e) => {
                warn!(pid, error = %e, "PresentMon dynamic poll failed");
                None
            }
        };

        if let Some(ref d) = dynamic
            && d.swapchain_address != 0
        {
            self.active_swapchain = Some(d.swapchain_address);
        }

        let samples = match self.backend.consume_frames(pid, self.active_swapchain) {
            Ok(s) => s,
            Err(PresentMonError::SessionDropped(reason)) => {
                self.handle_session_drop(reason);
                return PresentMonPollOutput::default();
            }
            Err(_) => Vec::new(),
        };

        self.note_frames(!samples.is_empty());
        let batch = (!samples.is_empty()).then_some(FrameBatch { pid, samples });
        // A hung game keeps PresentMon's last window stats; report no frame data instead.
        let dynamic = dynamic.filter(|_| !self.frames_stalled());

        match dynamic {
            Some(d) => PresentMonPollOutput {
                frames: Some(d.frames),
                present_mode: d.present_mode,
                graphics_api: d.graphics_api,
                batch,
            },
            None => PresentMonPollOutput {
                frames: None,
                present_mode: PresentMode::Unknown,
                graphics_api: GraphicsApi::Unknown,
                batch,
            },
        }
    }

    /// Probe a foreground candidate PID via PresentMon *without* disturbing `tracked_pid`.
    /// Returns `Some(DynamicPollSample)` if the candidate currently has an active presenting
    /// swapchain. Prevents non-3D desktop apps (even unlisted ones) from stealing tracking.
    pub fn probe_candidate(&mut self, candidate_pid: u32) -> Option<DynamicPollSample> {
        if !self.ensure_connected() {
            return None;
        }
        if self.tracked_pid == Some(candidate_pid) {
            return None;
        }
        if self.probed_pid != Some(candidate_pid) {
            self.clear_probe();
            match self.backend.start_tracking(candidate_pid) {
                Ok(()) => {
                    self.probed_pid = Some(candidate_pid);
                }
                Err(PresentMonError::SessionDropped(reason)) => {
                    self.handle_session_drop(reason);
                    return None;
                }
                Err(_) => return None,
            }
        }
        match self.backend.poll_dynamic(candidate_pid) {
            Ok(sample) => sample,
            Err(PresentMonError::SessionDropped(reason)) => {
                self.handle_session_drop(reason);
                None
            }
            Err(PresentMonError::InvalidPid) => {
                self.probed_pid = None;
                None
            }
            Err(_) => None,
        }
    }

    /// Whether `pid` is currently being probed by [`Self::probe_candidate`].
    pub fn is_probing(&self, pid: u32) -> bool {
        self.connected && self.probed_pid == Some(pid)
    }

    /// New frames of the app that [`Self::probe_candidate`] is probing.
    pub fn consume_probe_frames(&mut self, swapchain: u64) -> Vec<FrameSample> {
        let Some(pid) = self.probed_pid.filter(|_| self.connected) else {
            return Vec::new();
        };
        let preferred = Some(swapchain).filter(|&s| s != 0);
        match self.backend.consume_frames(pid, preferred) {
            Ok(samples) => samples,
            Err(PresentMonError::SessionDropped(reason)) => {
                self.handle_session_drop(reason);
                Vec::new()
            }
            Err(_) => Vec::new(),
        }
    }

    /// Stop tracking any currently probed candidate PID (leaving `tracked_pid` untouched).
    pub fn clear_probe(&mut self) {
        if let Some(old_probe) = self.probed_pid.take()
            && self.connected
            && self.tracked_pid != Some(old_probe)
            && let Err(PresentMonError::SessionDropped(reason)) =
                self.backend.stop_tracking(old_probe)
        {
            self.handle_session_drop(reason);
        }
    }

    /// Lightweight fast-path: drain newly completed per-frame samples for the currently tracked
    /// PID without issuing a dynamic query or touching NVML/CPU sensors. Intended for driving
    /// smooth 15-60 Hz frametime graph updates while slow snapshots stay at 2-4 Hz.
    pub fn consume_frames_only(&mut self) -> Option<FrameBatch> {
        if !self.connected {
            return None;
        }
        let pid = self.tracked_pid?;
        let samples = match self.backend.consume_frames(pid, self.active_swapchain) {
            Ok(s) => s,
            Err(PresentMonError::SessionDropped(reason)) => {
                self.handle_session_drop(reason);
                return None;
            }
            Err(_) => return None,
        };
        self.note_frames(!samples.is_empty());
        (!samples.is_empty()).then_some(FrameBatch { pid, samples })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::MockClock;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct MockPmBackend {
        connect_results: VecDeque<Result<String, PresentMonError>>,
        poll_results: VecDeque<Result<Option<DynamicPollSample>, PresentMonError>>,
        frame_results: VecDeque<Result<Vec<FrameSample>, PresentMonError>>,
        tracked_history: Vec<u32>,
        disconnects: usize,
    }

    impl PresentMonBackend for MockPmBackend {
        fn connect(&mut self) -> Result<String, PresentMonError> {
            self.connect_results
                .pop_front()
                .unwrap_or_else(|| Ok("3.5.0".into()))
        }

        fn disconnect(&mut self) {
            self.disconnects += 1;
        }

        fn start_tracking(&mut self, pid: u32) -> Result<(), PresentMonError> {
            self.tracked_history.push(pid);
            Ok(())
        }

        fn stop_tracking(&mut self, _pid: u32) -> Result<(), PresentMonError> {
            Ok(())
        }

        fn poll_dynamic(
            &mut self,
            _pid: u32,
        ) -> Result<Option<DynamicPollSample>, PresentMonError> {
            self.poll_results.pop_front().unwrap_or(Ok(None))
        }

        fn consume_frames(
            &mut self,
            _pid: u32,
            _preferred_swapchain: Option<u64>,
        ) -> Result<Vec<FrameSample>, PresentMonError> {
            self.frame_results.pop_front().unwrap_or(Ok(Vec::new()))
        }
    }

    #[test]
    fn paused_client_never_connects_and_resumes_immediately() {
        let clock = Arc::new(MockClock::new(10));
        let mut backend = MockPmBackend::default();
        backend.connect_results.push_back(Ok("3.4.0".into()));
        backend.connect_results.push_back(Ok("3.4.0".into()));
        let mut client = PresentMonClient::new(backend, Arc::clone(&clock));
        let _ = client.poll(Some(7));
        assert!(matches!(
            client.status(),
            PresentMonStatus::Connected { .. }
        ));

        client.set_paused(true);
        assert!(client.is_paused());
        clock.advance_ms(60_000);
        assert!(client.poll(Some(7)).frames.is_none());
        assert!(client.consume_frames_only().is_none());
        assert!(matches!(
            client.status(),
            PresentMonStatus::Unavailable { .. }
        ));
        assert_eq!(
            client.backend.connect_results.len(),
            1,
            "no reconnect while paused"
        );

        client.set_paused(false);
        let _ = client.poll(Some(7));
        assert!(matches!(
            client.status(),
            PresentMonStatus::Connected { .. }
        ));
    }

    #[test]
    fn missing_service_backs_off_then_connects_cleanly() {
        let clock = Arc::new(MockClock::new(10));
        let mut backend = MockPmBackend::default();
        backend
            .connect_results
            .push_back(Err(PresentMonError::Unavailable("not installed".into())));
        backend.connect_results.push_back(Ok("3.5.0".into()));

        let mut client = PresentMonClient::new(backend, Arc::clone(&clock));
        assert!(client.poll(Some(100)).frames.is_none());
        assert!(matches!(
            client.status(),
            PresentMonStatus::Unavailable { .. }
        ));

        // Within 2s backoff: should not retry yet.
        clock.advance_ms(1_000);
        assert!(client.poll(Some(100)).frames.is_none());
        assert!(matches!(
            client.status(),
            PresentMonStatus::Unavailable { .. }
        ));

        // Past 2s backoff: connects and tracks PID 100.
        clock.advance_ms(1_000);
        let _ = client.poll(Some(100));
        assert_eq!(
            client.status(),
            PresentMonStatus::Connected {
                api_version: "3.5.0".into()
            }
        );
        assert_eq!(client.backend.tracked_history, vec![100]);
    }

    #[test]
    fn service_restart_drops_session_reconnects_and_retracks_pid() {
        let clock = Arc::new(MockClock::new(10));
        let mut backend = MockPmBackend::default();
        backend.connect_results.push_back(Ok("3.5.0".into()));
        backend
            .poll_results
            .push_back(Err(PresentMonError::SessionDropped(
                "PM_STATUS_SESSION_NOT_OPEN".into(),
            )));
        backend.connect_results.push_back(Ok("3.5.0".into()));
        backend.poll_results.push_back(Ok(Some(DynamicPollSample {
            swapchain_address: 0xDEAD_BEEF,
            frames: FrameStats {
                fps: 240.0,
                frametime_ms: 4.16,
                one_pct_low_fps: Some(195.0),
            },
            present_mode: PresentMode::HardwareComposedIndependentFlip,
            graphics_api: GraphicsApi::Dxgi,
        })));
        backend.frame_results.push_back(Ok(vec![FrameSample {
            t_ms: 100.0,
            frametime_ms: 4.16,
        }]));

        let mut client = PresentMonClient::new(backend, Arc::clone(&clock));
        // First poll connects, tracks 4242, then hits SessionDropped (service restarted).
        let out1 = client.poll(Some(4242));
        assert!(out1.frames.is_none());
        assert!(matches!(
            client.status(),
            PresentMonStatus::Reconnecting { .. }
        ));
        assert_eq!(client.backend.disconnects, 1);

        // Advance past 2s reconnect backoff -> reconnects, re-tracks 4242, delivers frames & batch.
        clock.advance_ms(2_000);
        let out2 = client.poll(Some(4242));
        assert_eq!(out2.frames.unwrap().fps, 240.0);
        assert_eq!(
            out2.present_mode,
            PresentMode::HardwareComposedIndependentFlip
        );
        assert_eq!(out2.batch.unwrap().samples.len(), 1);
        assert_eq!(client.backend.tracked_history, vec![4242, 4242]);
    }

    fn sample_240() -> DynamicPollSample {
        DynamicPollSample {
            swapchain_address: 0xBEEF,
            frames: FrameStats {
                fps: 240.0,
                frametime_ms: 4.16,
                one_pct_low_fps: Some(200.0),
            },
            present_mode: PresentMode::HardwareComposedIndependentFlip,
            graphics_api: GraphicsApi::Dxgi,
        }
    }

    fn frame() -> Vec<FrameSample> {
        vec![FrameSample {
            t_ms: 1.0,
            frametime_ms: 4.16,
        }]
    }

    #[test]
    fn hung_game_drops_stale_dynamic_stats_and_recovers() {
        let clock = Arc::new(MockClock::new(10));
        let mut backend = MockPmBackend::default();
        // PresentMon keeps reporting 240 FPS although the game stopped presenting.
        for _ in 0..4 {
            backend.poll_results.push_back(Ok(Some(sample_240())));
        }
        backend.frame_results.push_back(Ok(frame()));
        backend.frame_results.push_back(Ok(Vec::new()));
        backend.frame_results.push_back(Ok(Vec::new()));
        backend.frame_results.push_back(Ok(frame()));

        let mut client = PresentMonClient::new(backend, Arc::clone(&clock));
        assert_eq!(client.poll(Some(9)).frames.unwrap().fps, 240.0);

        // Silent for less than the stall limit: still shown.
        clock.advance_ms(FRAME_STALL_MS);
        assert!(client.poll(Some(9)).frames.is_some());

        // Silent for longer: no frame data instead of a frozen 240 FPS.
        clock.advance_ms(1);
        assert!(client.poll(Some(9)).frames.is_none());

        // Frames flow again: stats come back.
        clock.advance_ms(500);
        assert_eq!(client.poll(Some(9)).frames.unwrap().fps, 240.0);
    }

    /// Seen live on Parsec's display (2026-12-22): PresentMon had a few frames of the game while
    /// it was only a candidate and none afterwards, and the overlay stayed at 9.8 FPS.
    #[test]
    fn stats_from_before_tracking_began_go_stale_too() {
        let clock = Arc::new(MockClock::new(10));
        let mut backend = MockPmBackend::default();
        for _ in 0..3 {
            backend.poll_results.push_back(Ok(Some(sample_240())));
        }

        let mut client = PresentMonClient::new(backend, Arc::clone(&clock));
        assert!(client.probe_candidate(9).is_some());
        clock.advance_ms(60_000);
        assert!(client.poll(Some(9)).frames.is_some());
        clock.advance_ms(FRAME_STALL_MS + 1);
        assert!(client.poll(Some(9)).frames.is_none());
    }
}

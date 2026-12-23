//! Frames of a game on a virtual display, captured by `hw-service`.
//!
//! The PresentMon Service has none there (see `TelemetryHub`), so the hub asks the service
//! instead, over a connection of its own: the capture ends when that connection closes.

use std::collections::VecDeque;

use millivolt_shared::{
    ClientKind, FrameBatch, FrameCaptureState, FrameSample, FrameStats, GameFrames, GraphicsApi,
    PROTOCOL_VERSION, SERVICE_NAME, ServiceRequest, ServiceResponse, read_frame, write_frame,
};
use millivolt_win32::pipe::VerifiedPipeStream;
use tracing::warn;

use crate::presentmon::FRAME_STALL_MS;

/// FPS and 1 % low cover this much time, like the PresentMon Service's query.
const STATS_WINDOW_MS: f64 = 1_000.0;

/// The console program writes about every 100 ms, so asking more often gains nothing.
const READ_PERIOD_MS: u64 = 50;

/// Wait before asking again for a game the service couldn't capture.
const RETRY_MS: u64 = 30_000;

/// The same after a capture that had been giving frames, at most once per [`RETRY_MS`] so a
/// program that keeps ending isn't restarted every second.
const QUICK_RETRY_MS: u64 = 1_000;

/// Source of a game's frames other than the PresentMon Service.
pub trait GameFrameClient: Send {
    /// Frames of `pid` since the last call. The first call starts the capture. `None` if the
    /// service can't be reached.
    fn read(&mut self, pid: u32) -> Option<GameFrames>;
    /// End the capture.
    fn stop(&mut self);
}

/// Asks `hw-service` over the verified named pipe.
pub struct PipeGameFrameClient {
    pipe_name: String,
    client_kind: ClientKind,
    stream: Option<VerifiedPipeStream>,
}

impl PipeGameFrameClient {
    pub fn new(pipe_name: impl Into<String>, client_kind: ClientKind) -> Self {
        Self {
            pipe_name: pipe_name.into(),
            client_kind,
            stream: None,
        }
    }

    fn connect(&self) -> Result<VerifiedPipeStream, String> {
        let mut stream = VerifiedPipeStream::connect_verified(&self.pipe_name, SERVICE_NAME)
            .map_err(|e| e.to_string())?;
        let hello = ServiceRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client: self.client_kind,
        };
        write_frame(&mut stream, &hello).map_err(|e| e.to_string())?;
        match read_frame(&mut stream).map_err(|e| e.to_string())? {
            ServiceResponse::HelloAck { .. } => Ok(stream),
            other => Err(format!("{other:?}")),
        }
    }
}

impl GameFrameClient for PipeGameFrameClient {
    fn read(&mut self, pid: u32) -> Option<GameFrames> {
        if self.stream.is_none() {
            match self.connect() {
                Ok(stream) => self.stream = Some(stream),
                Err(error) => warn!(error, "cannot ask hw-service for the game's frames"),
            }
        }
        let stream = self.stream.as_mut()?;
        let response = write_frame(stream, &ServiceRequest::ReadGameFrames { pid })
            .and_then(|()| read_frame::<_, ServiceResponse>(stream));
        match response {
            Ok(ServiceResponse::GameFrames { frames }) => Some(frames),
            other => {
                warn!(?other, "no game frames from hw-service");
                self.stream = None;
                None
            }
        }
    }

    fn stop(&mut self) {
        self.stream = None;
    }
}

/// Follows one game's frames and summarises the last second.
pub struct VirtualDisplayFrames {
    client: Box<dyn GameFrameClient>,
    pid: Option<u32>,
    window: VecDeque<FrameSample>,
    graphics_api: GraphicsApi,
    last_frame_ms: u64,
    next_read_ms: u64,
    /// The capture gave frames since it was last asked for.
    working: bool,
    /// No quick retry before this.
    next_quick_retry_ms: u64,
}

impl VirtualDisplayFrames {
    pub fn new(client: Box<dyn GameFrameClient>) -> Self {
        Self {
            client,
            pid: None,
            window: VecDeque::new(),
            graphics_api: GraphicsApi::Unknown,
            last_frame_ms: 0,
            next_read_ms: 0,
            working: false,
            next_quick_retry_ms: 0,
        }
    }

    pub fn stop(&mut self) {
        if self.pid.take().is_some() {
            self.client.stop();
            self.window.clear();
            self.graphics_api = GraphicsApi::Unknown;
            self.next_read_ms = 0;
            self.working = false;
            self.next_quick_retry_ms = 0;
        }
    }

    /// New frames of `pid`, if any arrived.
    pub fn poll(&mut self, pid: u32, now_ms: u64) -> Option<FrameBatch> {
        if self.pid != Some(pid) {
            self.stop();
            self.pid = Some(pid);
        }
        if now_ms < self.next_read_ms {
            return None;
        }
        let frames = self.client.read(pid).unwrap_or_default();
        if frames.state == FrameCaptureState::Unavailable {
            self.client.stop();
            let quick = self.working && now_ms >= self.next_quick_retry_ms;
            self.working = false;
            self.next_read_ms = now_ms
                + if quick {
                    self.next_quick_retry_ms = now_ms + RETRY_MS;
                    QUICK_RETRY_MS
                } else {
                    RETRY_MS
                };
        } else {
            self.next_read_ms = now_ms + READ_PERIOD_MS;
        }
        let newest = frames.samples.last()?.t_ms;
        self.working = frames.state == FrameCaptureState::Running;
        self.last_frame_ms = now_ms;
        self.graphics_api = frames.graphics_api;
        self.window.extend(&frames.samples);
        while self
            .window
            .front()
            .is_some_and(|s| newest - s.t_ms >= STATS_WINDOW_MS)
        {
            self.window.pop_front();
        }
        Some(FrameBatch {
            pid,
            samples: frames.samples,
        })
    }

    /// The last second's frames, unless they stopped coming.
    pub fn stats(&self, now_ms: u64) -> Option<FrameStats> {
        if self.window.is_empty() || now_ms.saturating_sub(self.last_frame_ms) > FRAME_STALL_MS {
            return None;
        }
        let mut times: Vec<f32> = self.window.iter().map(|s| s.frametime_ms).collect();
        let average = times.iter().sum::<f32>() / times.len() as f32;
        times.sort_by(f32::total_cmp);
        // Nearest rank: the frame time that 99 % of the frames stay within.
        let slow = times[(times.len() * 99).div_ceil(100) - 1];
        Some(FrameStats {
            fps: 1_000.0 / average,
            frametime_ms: average,
            one_pct_low_fps: Some(1_000.0 / slow),
        })
    }

    pub fn graphics_api(&self) -> GraphicsApi {
        self.graphics_api
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Scripted service: hands out `frames`, and records what it was asked.
    #[derive(Default)]
    pub(crate) struct Script {
        pub frames: Option<GameFrames>,
        pub reads: Vec<u32>,
        pub stops: usize,
    }

    #[derive(Clone, Default)]
    pub(crate) struct ScriptedClient(pub Arc<Mutex<Script>>);

    impl GameFrameClient for ScriptedClient {
        fn read(&mut self, pid: u32) -> Option<GameFrames> {
            let mut s = self.0.lock().unwrap();
            s.reads.push(pid);
            s.frames.clone()
        }
        fn stop(&mut self) {
            self.0.lock().unwrap().stops += 1;
        }
    }

    pub(crate) fn running(samples: Vec<FrameSample>) -> Option<GameFrames> {
        Some(GameFrames {
            state: FrameCaptureState::Running,
            graphics_api: GraphicsApi::Dxgi,
            samples,
        })
    }

    pub(crate) fn frames(start_ms: f64, count: u32, ms: f32) -> Vec<FrameSample> {
        (0..count)
            .map(|i| FrameSample {
                t_ms: start_ms + f64::from(i) * f64::from(ms),
                frametime_ms: ms,
            })
            .collect()
    }

    fn setup() -> (VirtualDisplayFrames, ScriptedClient) {
        let client = ScriptedClient::default();
        (VirtualDisplayFrames::new(Box::new(client.clone())), client)
    }

    #[test]
    fn fps_and_one_percent_low_cover_the_last_second() {
        let (mut v, client) = setup();
        client.0.lock().unwrap().frames = running(frames(0.0, 60, 16.0));
        assert_eq!(v.poll(7, 1_000).unwrap().samples.len(), 60);
        let stats = v.stats(1_000).unwrap();
        assert_eq!((stats.fps, stats.frametime_ms), (62.5, 16.0));
        assert_eq!(stats.one_pct_low_fps, Some(62.5));

        // A second later at 100 FPS with one slow frame, the old frames no longer count.
        let mut next = frames(2_000.0, 100, 10.0);
        next[40].frametime_ms = 50.0;
        next[60].frametime_ms = 40.0;
        client.0.lock().unwrap().frames = running(next);
        v.poll(7, 2_000);
        let stats = v.stats(2_000).unwrap();
        assert_eq!(v.window.len(), 100);
        assert!((stats.frametime_ms - 10.7).abs() < 0.01);
        assert_eq!(stats.one_pct_low_fps, Some(25.0));
    }

    #[test]
    fn frames_that_stop_coming_are_never_shown_as_current() {
        let (mut v, client) = setup();
        assert!(v.stats(0).is_none());
        client.0.lock().unwrap().frames = running(frames(0.0, 60, 16.0));
        v.poll(7, 1_000);
        client.0.lock().unwrap().frames = running(Vec::new());
        assert!(v.poll(7, 1_100).is_none());
        assert!(v.stats(1_000 + FRAME_STALL_MS).is_some());
        assert!(v.stats(1_001 + FRAME_STALL_MS).is_none());
    }

    #[test]
    fn the_service_is_asked_at_most_every_50_ms_and_rarely_after_a_failure() {
        let (mut v, client) = setup();
        client.0.lock().unwrap().frames = running(Vec::new());
        for now in 0..100 {
            v.poll(7, now);
        }
        assert_eq!(client.0.lock().unwrap().reads.len(), 2);

        client.0.lock().unwrap().frames = None;
        for now in (100..RETRY_MS).step_by(50) {
            assert!(v.poll(7, now).is_none());
        }
        assert_eq!(client.0.lock().unwrap().reads.len(), 3);
        // Another game is asked for at once.
        v.poll(8, RETRY_MS);
        assert_eq!(client.0.lock().unwrap().reads.last(), Some(&8));
    }

    #[test]
    fn a_capture_that_worked_is_asked_for_again_after_a_second_but_not_over_and_over() {
        let (mut v, client) = setup();
        let answer = |frames| client.0.lock().unwrap().frames = frames;
        let reads = || client.0.lock().unwrap().reads.len();
        answer(running(frames(0.0, 60, 16.0)));
        v.poll(7, 1_000);

        // It ends: one second later it is asked for again, before the old frames expire.
        answer(None);
        v.poll(7, 1_050);
        v.poll(7, 2_049);
        assert_eq!(reads(), 2);
        assert!(v.stats(2_050).is_some());
        answer(running(frames(1_050.0, 60, 16.0)));
        assert!(v.poll(7, 2_050).is_some());

        // It ends again soon after: this time the wait is long.
        answer(None);
        v.poll(7, 2_100);
        v.poll(7, 2_099 + RETRY_MS);
        assert_eq!(reads(), 4);
        answer(running(frames(40_000.0, 60, 16.0)));
        assert!(v.poll(7, 2_100 + RETRY_MS).is_some());

        // Much later, a single drop is quick again.
        answer(None);
        v.poll(7, 90_000);
        v.poll(7, 91_000);
        assert_eq!(reads(), 7);
    }
}

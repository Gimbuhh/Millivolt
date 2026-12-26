#![windows_subsystem = "windows"]
#![forbid(unsafe_code)]

//! `millivolt-bench.exe` — Millivolt's Mode B efficiency & screening workload.
//!
//! Runs as a separate, unelevated child of the desktop backend so a lost device, a driver
//! reset or a hang can never take down the tray app. It talks only over inherited anonymous
//! pipes (stdin: [`WorkloadCommand`], stdout: [`WorkloadEvent`], length-prefixed JSON) and
//! exits when stdin closes. It opens no network connection or file. In the visible scene it
//! opens one window of its own and presents Cold Current into it straight from GPU memory
//! (`display.rs`); otherwise it opens no window.
//!
//! Flow: `Ready` → `WarmUp` (unscored heavy load until the next command) → `Measure`
//! (Phase 1: seeded transient load steps; Phase 2: sustained heavy load; a calculation check
//! after each phase) → `Finished` → exit. A stress test instead sends `Stress`: the one-minute
//! load mix of `STRESS_CYCLE` (sustained load, load steps, light load at full boost, game-like
//! paced frames at medium clocks) repeated for the whole test, with the calculation check read
//! back every few seconds. Auto-tune's memory trials add the memory bandwidth load after it
//! (`bandwidth.rs`).

mod bandwidth;
mod check;
mod cold_current;
mod display;
mod gpu;
mod keepalive;
mod present;
#[cfg(test)]
mod route_check;
#[cfg(test)]
mod software_adapter;

use std::io::Write;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use millivolt_shared::{
    FrameSample, STRESS_CHECK_INTERVAL_MS, StressCycle, StressLoad, WORKLOAD_SEED, WorkloadCommand,
    WorkloadEvent,
};

use crate::display::{Display, DisplayCommand};
use crate::gpu::{FrameLoad, Gpu, GpuFailure};

/// Frames per message (keeps every frame well under the 64 KiB limit).
const MAX_BATCH: usize = 512;
const BATCH_INTERVAL: Duration = Duration::from_millis(250);
/// Frames in flight; completion-to-completion intervals then equal the GPU frame time.
const IN_FLIGHT: usize = 2;
const FRAME_IDLE: Duration = Duration::from_micros(16_667);
/// Longest stress test the workload accepts (the UI offers up to 60 minutes).
const MAX_STRESS_MS: u32 = 60 * 60_000;
/// Longest memory bandwidth load the workload accepts (Auto-tune asks for 5 s).
const MAX_BANDWIDTH_MS: u32 = 60_000;
/// Stress test light load: uncapped light frames for this long, then [`LIGHT_GAP`] idle.
/// Measured 2026-12-11 (RTX 5070 Ti, driver 621.47, stock): uncapped light frames kept the GPU
/// 99 % busy at 245 W (heavy: 261 W, 2767 MHz); evenly paced frames let the driver drop to
/// P5/P8 (600–2480 MHz); 30 ms bursts + 20 ms gaps held P0 at 2805 MHz and 165 W. Shorter
/// bursts (5/10 ms) let the clock sag to ~2300 MHz. Those were Classic's light frames; Cold
/// Current's light-size frames hold the same clock with the same burst and gap (`LIGHT_DIVISOR`).
const LIGHT_BURST: Duration = Duration::from_millis(30);
const LIGHT_GAP: Duration = Duration::from_millis(20);

fn main() {
    millivolt_shared::log_privacy::install_panic_log("workload");
    let code = match run() {
        Ok(()) => 0,
        Err(code) => code,
    };
    std::process::exit(code);
}

/// While the window is open, a waiting workload still presents at this rate.
const IDLE_PRESENT: Duration = Duration::from_millis(16);

pub(crate) fn send(event: &WorkloadEvent) -> Result<(), i32> {
    let mut out = std::io::stdout().lock();
    millivolt_shared::write_frame(&mut out, event).map_err(|_| 10)?;
    out.flush().map_err(|_| 10)
}

/// Reads stdin on its own thread. Window and HUD commands go to the display, beside the load;
/// everything else goes to the runner.
fn spawn_stdin_reader() -> (Receiver<Option<WorkloadCommand>>, Receiver<DisplayCommand>) {
    let (tx, rx) = mpsc::channel();
    let (display_tx, display_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        loop {
            match millivolt_shared::read_frame::<_, WorkloadCommand>(&mut stdin) {
                Ok(WorkloadCommand::Window { window }) => {
                    let _ = display_tx.send(DisplayCommand::Window(window));
                }
                Ok(WorkloadCommand::Hud { hud }) => {
                    let _ = display_tx.send(DisplayCommand::Hud(hud));
                }
                Ok(cmd) => {
                    if tx.send(Some(cmd)).is_err() {
                        return;
                    }
                }
                Err(_) => {
                    // Parent gone (pipe closed) or garbage: stop.
                    let _ = tx.send(None);
                    return;
                }
            }
        }
    });
    (rx, display_rx)
}

fn fail(f: GpuFailure) -> i32 {
    match f {
        GpuFailure::DeviceLost(reason) => {
            let _ = send(&WorkloadEvent::DeviceLost { reason });
            3
        }
        GpuFailure::Stalled(reason) => {
            let _ = send(&WorkloadEvent::Stalled { reason });
            5
        }
        GpuFailure::Error(message) => {
            let _ = send(&WorkloadEvent::Error { message });
            4
        }
    }
}

fn run() -> Result<(), i32> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == millivolt_shared::WorkloadScene::KEEPALIVE_ARG)
    {
        return keepalive::run();
    }
    let (commands, display_commands) = spawn_stdin_reader();
    let expected = check::check_reference(
        check::check_seed(WORKLOAD_SEED),
        gpu::CHECK_COUNT,
        gpu::CHECK_ROUNDS,
    );
    let scene = match std::env::args_os().nth(1) {
        None => millivolt_shared::WorkloadScene::Classic,
        Some(arg) if arg == millivolt_shared::WorkloadScene::COLD_CURRENT_ARG => {
            millivolt_shared::WorkloadScene::ColdCurrent
        }
        Some(arg) if arg == millivolt_shared::WorkloadScene::VISIBLE_ARG => {
            millivolt_shared::WorkloadScene::ColdCurrentVisible
        }
        Some(_) => return Err(2),
    };
    let gpu = Gpu::new(WORKLOAD_SEED, &expected)
        .map_err(GpuFailure::Error)
        .and_then(|gpu| gpu.with_scene(scene))
        .map_err(fail)?;
    send(&WorkloadEvent::Ready {
        revision: scene.revision(),
        scene,
        adapter: gpu.adapter_name.clone(),
        backend: gpu.backend.clone(),
    })?;

    let mut runner = Runner::new(&gpu);
    if scene == millivolt_shared::WorkloadScene::ColdCurrentVisible {
        runner.display = Some(Display::new(display_commands));
    }
    loop {
        match runner.next_command(&commands) {
            Some(WorkloadCommand::WarmUp) => match runner.warm_up(&commands)? {
                Some(next) => {
                    if runner.handle(next, &commands)? {
                        return Ok(());
                    }
                }
                None => return Ok(()),
            },
            Some(cmd) => {
                if runner.handle(cmd, &commands)? {
                    return Ok(());
                }
            }
            None => return Ok(()),
        }
    }
}

struct Runner<'a> {
    gpu: &'a Gpu,
    start: Instant,
    pending: std::collections::VecDeque<Option<wgpu::SubmissionIndex>>,
    last_done: Option<Instant>,
    /// The Cold Current window (visible scene only).
    display: Option<Display>,
}

impl<'a> Runner<'a> {
    fn new(gpu: &'a Gpu) -> Self {
        Self {
            gpu,
            start: Instant::now(),
            pending: std::collections::VecDeque::new(),
            last_done: None,
            display: None,
        }
    }

    /// Waits for the next load command (`None`: stdin closed), presenting meanwhile.
    fn next_command(
        &mut self,
        commands: &Receiver<Option<WorkloadCommand>>,
    ) -> Option<WorkloadCommand> {
        loop {
            let Some(display) = &mut self.display else {
                return commands.recv().ok().flatten();
            };
            match commands.recv_timeout(IDLE_PRESENT) {
                Ok(cmd) => return cmd,
                Err(mpsc::RecvTimeoutError::Timeout) => display.tick(self.gpu),
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    /// The load changed (Workload FPS starts over in the window).
    fn load_changed(&mut self) {
        if let Some(display) = &mut self.display {
            display.load_changed();
        }
    }

    /// After every frame: counts it for the window's frame rate and presents when due.
    fn after_frame(&mut self, frame_ms: Option<f32>) {
        if let Some(display) = &mut self.display {
            if let Some(ms) = frame_ms {
                display.frame_done(ms);
            }
            display.tick(self.gpu);
        }
    }

    /// Handles a command; returns `true` when the process should exit.
    fn handle(
        &mut self,
        cmd: WorkloadCommand,
        commands: &Receiver<Option<WorkloadCommand>>,
    ) -> Result<bool, i32> {
        match cmd {
            WorkloadCommand::Stop => Ok(true),
            WorkloadCommand::WarmUp => match self.warm_up(commands)? {
                Some(next) => self.handle(next, commands),
                None => Ok(true),
            },
            WorkloadCommand::Measure {
                phase1_ms,
                phase2_ms,
            } => {
                self.measure(phase1_ms, phase2_ms, commands)?;
                send(&WorkloadEvent::Finished)?;
                Ok(true)
            }
            WorkloadCommand::Stress {
                duration_ms,
                bandwidth_ms,
                cycle,
            } => {
                if duration_ms > 0 {
                    self.stress(duration_ms.min(MAX_STRESS_MS), cycle, commands)?;
                }
                if bandwidth_ms > 0 {
                    self.bandwidth(bandwidth_ms.min(MAX_BANDWIDTH_MS), commands)?;
                }
                send(&WorkloadEvent::Finished)?;
                Ok(true)
            }
            // The stdin reader hands these to the display.
            WorkloadCommand::Window { .. } | WorkloadCommand::Hud { .. } => Ok(false),
        }
    }

    /// Heavy, unscored load until the next command arrives (`None` = stdin closed).
    fn warm_up(
        &mut self,
        commands: &Receiver<Option<WorkloadCommand>>,
    ) -> Result<Option<WorkloadCommand>, i32> {
        let mut frames = 0u32;
        let mut duration_ms = 0.0;
        self.load_changed();
        loop {
            match commands.try_recv() {
                Ok(Some(cmd)) => {
                    self.drain()?;
                    if matches!(cmd, WorkloadCommand::Measure { .. })
                        && self.gpu.read_errors().map_err(fail)? != 0
                    {
                        send(&WorkloadEvent::Checksum {
                            phase: 0,
                            ok: false,
                        })?;
                        return Ok(None);
                    }
                    return Ok(Some(cmd));
                }
                Ok(None) | Err(TryRecvError::Disconnected) => return Ok(None),
                Err(TryRecvError::Empty) => {}
            }
            if let Some(ms) = self.frame(FrameLoad::Heavy)? {
                frames += 1;
                duration_ms += ms;
                if duration_ms >= 500.0 {
                    send(&WorkloadEvent::WarmUpFps {
                        fps: frames as f32 * 1000.0 / duration_ms,
                    })?;
                    frames = 0;
                    duration_ms = 0.0;
                }
            }
        }
    }

    fn measure(
        &mut self,
        phase1_ms: u32,
        phase2_ms: u32,
        commands: &Receiver<Option<WorkloadCommand>>,
    ) -> Result<(), i32> {
        let schedule = check::phase1_schedule(WORKLOAD_SEED, phase1_ms);
        let t0 = Instant::now();
        for (phase, duration_ms) in [(1u8, phase1_ms), (2u8, phase2_ms)] {
            send(&WorkloadEvent::Phase { phase })?;
            self.load_changed();
            self.gpu.reset_errors();
            let phase_start = Instant::now();
            if self.gpu.has_route() {
                self.start = phase_start;
            }
            let mut batch: Vec<FrameSample> = Vec::new();
            let mut last_flush = Instant::now();
            self.last_done = None;
            while phase_start.elapsed() < Duration::from_millis(u64::from(duration_ms)) {
                match commands.try_recv() {
                    Ok(Some(WorkloadCommand::Stop) | None) | Err(TryRecvError::Disconnected) => {
                        return Err(0);
                    }
                    _ => {}
                }
                let heavy = phase == 2
                    || check::heavy_at(&schedule, phase_start.elapsed().as_millis() as u32);
                let load = if phase == 2 && self.gpu.has_route() {
                    FrameLoad::Scored(
                        (phase_start.elapsed().as_millis() * 5 / u128::from(duration_ms)).min(4)
                            as u8,
                    )
                } else if heavy {
                    FrameLoad::Heavy
                } else {
                    FrameLoad::Light
                };
                if let Some(ft) = self.frame(load)? {
                    batch.push(FrameSample {
                        t_ms: t0.elapsed().as_secs_f64() * 1_000.0,
                        frametime_ms: ft,
                    });
                }
                if batch.len() >= MAX_BATCH || last_flush.elapsed() >= BATCH_INTERVAL {
                    send(&WorkloadEvent::Frames {
                        phase,
                        samples: std::mem::take(&mut batch),
                    })?;
                    last_flush = Instant::now();
                }
            }
            self.drain()?;
            if !batch.is_empty() {
                send(&WorkloadEvent::Frames {
                    phase,
                    samples: batch,
                })?;
            }
            let errors = self.gpu.read_errors().map_err(fail)?;
            send(&WorkloadEvent::Checksum {
                phase,
                ok: errors == 0,
            })?;
        }
        Ok(())
    }

    /// Stress test: repeats `cycle`'s load mix for `duration_ms`.
    /// Exits early (without `Finished`) on `Stop` or a closed stdin.
    fn stress(
        &mut self,
        duration_ms: u32,
        cycle: StressCycle,
        commands: &Receiver<Option<WorkloadCommand>>,
    ) -> Result<(), i32> {
        let steps = check::phase1_schedule(WORKLOAD_SEED, check::stress_steps_ms(cycle));
        let holds = cycle.game_like_holds_ms();
        let total = Duration::from_millis(u64::from(duration_ms));
        let check_every = Duration::from_millis(u64::from(STRESS_CHECK_INTERVAL_MS));
        let t0 = Instant::now();
        let mut current: Option<StressLoad> = None;
        let mut batch: Vec<FrameSample> = Vec::new();
        let mut last_flush = Instant::now();
        let mut last_check = Instant::now();
        let mut burst_start: Option<Instant> = None;
        // When the next game-like frame is due.
        let mut next_paced: Option<Instant> = None;
        self.gpu.reset_errors();
        self.last_done = None;
        while t0.elapsed() < total {
            match commands.try_recv() {
                Ok(Some(WorkloadCommand::Stop) | None) | Err(TryRecvError::Disconnected) => {
                    return Err(0);
                }
                _ => {}
            }
            let (load, into_ms) = cycle.at(t0.elapsed().as_millis() as u64);
            if current != Some(load) {
                if load == StressLoad::Sustained && self.gpu.has_route() {
                    self.start = Instant::now();
                }
                if let Some(prev) = current
                    && !batch.is_empty()
                {
                    send(&WorkloadEvent::Frames {
                        phase: prev.phase(),
                        samples: std::mem::take(&mut batch),
                    })?;
                }
                // A new minute can end verification. Flush all GPU errors first.
                if load == StressLoad::Sustained
                    && let Some(prev) = current
                {
                    self.stress_check(prev)?;
                    last_check = Instant::now();
                }
                send(&WorkloadEvent::Phase {
                    phase: load.phase(),
                })?;
                self.load_changed();
                current = Some(load);
                self.last_done = None;
            }
            // Two menu-like intervals. Submit one light frame at a time so
            // the GPU idles between frames while the camera keeps moving.
            if self.gpu.has_route()
                && load == StressLoad::Steps
                && (1200..2000).contains(&(into_ms % 5000))
            {
                self.paced_frame(FrameLoad::LightChecked, Instant::now() + FRAME_IDLE)?;
                self.last_done = None;
                burst_start = None;
                continue;
            }
            let frame_load = match load {
                StressLoad::Sustained if self.gpu.has_route() => {
                    FrameLoad::Scored(((into_ms / 5000) % 5) as u8)
                }
                StressLoad::Sustained => FrameLoad::Heavy,
                StressLoad::Steps if self.gpu.has_route() && into_ms % 5000 >= 4000 => {
                    if (into_ms / 100).is_multiple_of(2) {
                        FrameLoad::Heavy
                    } else {
                        FrameLoad::LightChecked
                    }
                }
                StressLoad::Steps if check::heavy_at(&steps, into_ms) => FrameLoad::Heavy,
                StressLoad::Steps if self.gpu.has_route() => FrameLoad::LightChecked,
                StressLoad::Steps => FrameLoad::Light,
                StressLoad::LightBoost => FrameLoad::LightChecked,
                StressLoad::GameLike => FrameLoad::Paced {
                    steps: check::game_like_steps(holds, into_ms),
                },
            };
            // Light frames run in short bursts with idle gaps, so the card stays at its top
            // clock (P0) at well below full power instead of light frames keeping it 99 % busy.
            // Game-like frames are paced one at a time instead.
            let paced = matches!(frame_load, FrameLoad::Paced { .. });
            if matches!(frame_load, FrameLoad::Heavy | FrameLoad::Scored(_)) || paced {
                burst_start = None;
            } else {
                let started = *burst_start.get_or_insert_with(Instant::now);
                if started.elapsed() >= LIGHT_BURST {
                    self.drain()?;
                    std::thread::sleep(LIGHT_GAP);
                    // The gap isn't a frame interval.
                    self.last_done = None;
                    burst_start = Some(Instant::now());
                }
            }
            if !paced {
                next_paced = None;
            }
            let ft = if paced {
                // Frames start one period apart; after a stall (a check read-back) start over.
                let game_like_period = Duration::from_micros(if self.gpu.has_route() {
                    check::COLD_CURRENT_GAME_LIKE_US[check::game_like_hold(holds, into_ms)]
                } else {
                    check::GAME_LIKE_PERIOD_US
                });
                let now = Instant::now();
                let start = next_paced
                    .filter(|due| now.saturating_duration_since(*due) < game_like_period)
                    .unwrap_or(now);
                let due = start + game_like_period;
                next_paced = Some(due);
                self.paced_frame(frame_load, due)?
            } else {
                self.frame(frame_load)?
            };
            if let Some(ft) = ft {
                batch.push(FrameSample {
                    t_ms: t0.elapsed().as_secs_f64() * 1_000.0,
                    frametime_ms: ft,
                });
            }
            if batch.len() >= MAX_BATCH || last_flush.elapsed() >= BATCH_INTERVAL {
                send(&WorkloadEvent::Frames {
                    phase: load.phase(),
                    samples: std::mem::take(&mut batch),
                })?;
                last_flush = Instant::now();
            }
            if last_check.elapsed() >= check_every {
                self.stress_check(load)?;
                last_check = Instant::now();
            }
        }
        let load = current.unwrap_or_default();
        self.drain()?;
        if !batch.is_empty() {
            send(&WorkloadEvent::Frames {
                phase: load.phase(),
                samples: batch,
            })?;
        }
        self.stress_check(load)
    }

    /// Memory bandwidth load: whole-buffer copies for `duration_ms`, then the data check.
    /// Exits early (without a result) on `Stop` or a closed stdin.
    fn bandwidth(
        &mut self,
        duration_ms: u32,
        commands: &Receiver<Option<WorkloadCommand>>,
    ) -> Result<(), i32> {
        self.drain()?;
        self.gpu.reset_errors();
        self.last_done = None;
        let total = Duration::from_millis(u64::from(duration_ms));
        let t0 = Instant::now();
        let mut frames = Vec::new();
        while t0.elapsed() < total {
            match commands.try_recv() {
                Ok(Some(WorkloadCommand::Stop) | None) | Err(TryRecvError::Disconnected) => {
                    return Err(0);
                }
                _ => {}
            }
            let index = self.gpu.submit_bandwidth();
            if let Some(ft) = self.track(index).map_err(fail)? {
                frames.push(ft);
            }
            self.after_frame(None);
        }
        self.drain()?;
        let errors = self.gpu.read_bandwidth_errors().map_err(fail)?;
        self.last_done = None;
        let Some(gbs) = bandwidth::throughput_gbs(&frames) else {
            return Err(fail(GpuFailure::Error(
                "The memory bandwidth load completed no frames.".into(),
            )));
        };
        send(&WorkloadEvent::Bandwidth {
            gbs,
            ok: errors == 0,
        })
    }

    /// Reads the calculation check, reports it and starts counting again.
    fn stress_check(&mut self, load: StressLoad) -> Result<(), i32> {
        self.drain()?;
        let errors = self.gpu.read_errors().map_err(fail)?;
        send(&WorkloadEvent::Checksum {
            phase: load.phase(),
            ok: errors == 0,
        })?;
        self.gpu.reset_errors();
        // The wait above isn't a frame interval.
        self.last_done = None;
        Ok(())
    }

    /// Submits a frame; once `IN_FLIGHT` frames are queued, waits for the oldest and returns
    /// the completion-to-completion interval in ms.
    fn frame(&mut self, load: FrameLoad) -> Result<Option<f32>, i32> {
        let index = self
            .gpu
            .submit_frame(self.start.elapsed(), load)
            .map_err(fail)?;
        let ft = self.track(index).map_err(fail)?;
        self.after_frame(ft);
        Ok(ft)
    }

    fn track(&mut self, index: Option<wgpu::SubmissionIndex>) -> Result<Option<f32>, GpuFailure> {
        self.pending.push_back(index);
        if self.pending.len() <= IN_FLIGHT {
            return Ok(None);
        }
        let Some(oldest) = self.pending.pop_front() else {
            return Ok(None);
        };
        self.gpu.wait(oldest)?;
        let now = Instant::now();
        let ft = self
            .last_done
            .map(|prev| now.duration_since(prev).as_secs_f32() * 1_000.0);
        self.last_done = Some(now);
        Ok(ft)
    }

    /// One evenly paced frame, like a game with a frame cap: submits it alone, waits for it,
    /// then sleeps until `due`. Returns the completion-to-completion interval in ms.
    fn paced_frame(&mut self, load: FrameLoad, due: Instant) -> Result<Option<f32>, i32> {
        self.drain()?;
        let index = self
            .gpu
            .submit_frame(self.start.elapsed(), load)
            .map_err(fail)?;
        self.gpu.wait(index).map_err(fail)?;
        let now = Instant::now();
        let ft = self
            .last_done
            .map(|prev| now.duration_since(prev).as_secs_f32() * 1_000.0);
        self.last_done = Some(now);
        self.after_frame(ft);
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        }
        Ok(ft)
    }

    /// Waits for everything in flight.
    fn drain(&mut self) -> Result<(), i32> {
        while let Some(index) = self.pending.pop_front() {
            self.gpu.wait(index).map_err(fail)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live GPU run (manual, see DEVELOPMENT.md for the exact filter).
    #[test]
    #[ignore = "needs an NVIDIA GPU"]
    fn live_workload_measures_and_passes_the_calculation_check() {
        let expected = check::check_reference(
            check::check_seed(WORKLOAD_SEED),
            gpu::CHECK_COUNT,
            gpu::CHECK_ROUNDS,
        );
        let gpu = Gpu::new(WORKLOAD_SEED, &expected).expect("NVIDIA adapter");
        let mut runner = Runner::new(&gpu);
        let mut frames = 0;
        let t0 = Instant::now();
        gpu.reset_errors();
        while t0.elapsed() < Duration::from_secs(3) {
            if runner.frame(FrameLoad::Heavy).expect("frame").is_some() {
                frames += 1;
            }
        }
        runner.drain().expect("drain");
        assert_eq!(gpu.read_errors().ok(), Some(0));
        assert!(frames > 10, "{frames} frames");
        println!(
            "{} ({}): {frames} heavy frames in 3 s",
            gpu.adapter_name, gpu.backend
        );
    }
}

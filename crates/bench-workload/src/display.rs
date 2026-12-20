//! The Cold Current window (visible scene only).
//!
//! The workload owns the window and presents straight from GPU memory at up to 60 frames per
//! second, independent of the load's own frame rate. The window keeps presenting while it is
//! hidden (into an off-screen target instead), so hiding or showing it never changes the load
//! a benchmark measures.
//!
//! Everything here is best effort: a display problem stops the picture, never the test.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use millivolt_overlay::bench_hud::{BenchHudPainter, HudButton, HudContent, HudImage};
use millivolt_shared::{HudVoltageCap, WorkloadEvent, WorkloadHud, WorkloadWindow};
use millivolt_win32::bench_window::{BenchWindow, BenchWindowEvent};

use crate::gpu::Gpu;
use crate::present::Presenter;

/// 60 frames per second.
const FRAME: Duration = Duration::from_nanos(16_666_667);
/// Ordinary HUD updates (readings, time left) are painted at most this often.
const HUD_INTERVAL: Duration = Duration::from_millis(250);
/// The off-screen target's size before the window ever had one.
const DEFAULT_SIZE: (u32, u32) = (1280, 720);

const BUTTON_FULLSCREEN: u32 = 1;
const BUTTON_HIDE: u32 = 2;
const BUTTON_LAYOUT: u32 = 4;
const BUTTON_HUD: u32 = 5;
const BUTTON_STOP: u32 = 3;
const CYAN: u32 = 0x38BDF8;

/// Commands from Millivolt for the window.
#[derive(Debug)]
pub enum DisplayCommand {
    Window(WorkloadWindow),
    Hud(WorkloadHud),
}

/// Frames per second over half-second windows.
#[derive(Default)]
struct FpsMeter {
    frames: u32,
    ms: f32,
    fps: Option<f32>,
}

impl FpsMeter {
    fn add(&mut self, frame_ms: f32) {
        self.frames += 1;
        self.ms += frame_ms;
        if self.ms >= 500.0 {
            self.fps = Some(self.frames as f32 * 1000.0 / self.ms);
            self.frames = 0;
            self.ms = 0.0;
        }
    }
}

struct HudJob {
    width: u32,
    height: u32,
    scale: f32,
    content: HudContent,
}

/// Paints the HUD on its own thread (Direct2D on WARP), newest job first.
struct HudWorker {
    jobs: Sender<HudJob>,
    images: Receiver<(u32, u32, HudImage)>,
}

impl HudWorker {
    fn spawn() -> Option<Self> {
        let (jobs, job_rx) = mpsc::channel::<HudJob>();
        let (image_tx, images) = mpsc::channel();
        std::thread::Builder::new()
            .name("cold-current-hud".into())
            .spawn(move || {
                // COM objects stay on this thread.
                let Ok(mut painter) = BenchHudPainter::new() else {
                    return;
                };
                while let Ok(mut job) = job_rx.recv() {
                    while let Ok(newer) = job_rx.try_recv() {
                        job = newer;
                    }
                    if let Ok(image) = painter.paint(job.width, job.height, job.scale, &job.content)
                        && image_tx.send((job.width, job.height, image)).is_err()
                    {
                        return;
                    }
                }
            })
            .ok()?;
        Some(Self { jobs, images })
    }
}

struct Offscreen {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

pub struct Display {
    commands: Receiver<DisplayCommand>,
    /// Where window events for Millivolt go (stdout; tests collect them).
    report: fn(&WorkloadEvent),
    events_tx: Sender<BenchWindowEvent>,
    events: Receiver<BenchWindowEvent>,
    // The surface is declared (and so dropped) before the window it presents into.
    surface: Option<wgpu::Surface<'static>>,
    window: Option<Arc<BenchWindow>>,
    config: Option<wgpu::SurfaceConfiguration>,
    reconfigure: bool,
    presenter: Option<Presenter>,
    offscreen: Option<Offscreen>,
    format: wgpu::TextureFormat,
    present_mode: wgpu::PresentMode,
    size: (u32, u32),
    last_size: (u32, u32),
    scale: f32,
    state: WorkloadWindow,
    hud: WorkloadHud,
    hovered: Option<u32>,
    fps: FpsMeter,
    painter: Option<HudWorker>,
    painted: Option<(u32, u32, u32, HudContent)>,
    last_paint: Option<Instant>,
    activity: Instant,
    next_present: Instant,
    /// Why the picture stopped (the test carries on).
    failed: Option<String>,
}

impl Display {
    pub fn new(commands: Receiver<DisplayCommand>) -> Self {
        let (events_tx, events) = mpsc::channel();
        let now = Instant::now();
        Self {
            commands,
            report: |event| {
                let _ = crate::send(event);
            },
            events_tx,
            events,
            surface: None,
            window: None,
            config: None,
            reconfigure: false,
            presenter: None,
            offscreen: None,
            format: wgpu::TextureFormat::Bgra8Unorm,
            present_mode: wgpu::PresentMode::Fifo,
            size: (0, 0),
            last_size: DEFAULT_SIZE,
            scale: 1.0,
            state: WorkloadWindow::default(),
            hud: WorkloadHud::default(),
            hovered: None,
            fps: FpsMeter::default(),
            painter: None,
            painted: None,
            last_paint: None,
            activity: now,
            next_present: now,
            failed: None,
        }
    }

    /// The load changed: Workload FPS starts over, so it shows the new load's rate.
    pub fn load_changed(&mut self) {
        self.fps = FpsMeter::default();
    }

    /// One completed workload frame took `ms`.
    pub fn frame_done(&mut self, ms: f32) {
        self.fps.add(ms);
    }

    /// Handles commands and window events, and presents when the next frame is due. Called
    /// after every workload frame and while the workload waits for a command.
    pub fn tick(&mut self, gpu: &Gpu) {
        while let Ok(cmd) = self.commands.try_recv() {
            match cmd {
                DisplayCommand::Window(window) => self.window_command(gpu, window),
                DisplayCommand::Hud(hud) => self.hud = hud,
            }
        }
        while let Ok(event) = self.events.try_recv() {
            self.window_event(event);
        }
        if self.window.is_none() || self.failed.is_some() {
            return;
        }
        let now = Instant::now();
        if now < self.next_present {
            return;
        }
        self.next_present = if now.duration_since(self.next_present) > FRAME {
            now + FRAME
        } else {
            self.next_present + FRAME
        };
        self.request_hud(now);
        self.present(gpu);
    }

    fn window_command(&mut self, gpu: &Gpu, window: WorkloadWindow) {
        match &self.window {
            None => self.scoped(gpu, |display, gpu| display.open(gpu, window)),
            Some(open) => {
                if window.visible != self.state.visible {
                    open.set_visible(window.visible);
                }
            }
        }
    }

    fn open(&mut self, gpu: &Gpu, state: WorkloadWindow) {
        if self.failed.is_some() {
            return;
        }
        let Some(instance) = gpu.instance() else {
            self.failed = Some("no wgpu instance".into());
            return;
        };
        let window = match BenchWindow::open(
            "Cold Current II - Millivolt",
            &state,
            self.events_tx.clone(),
        ) {
            Ok(w) => w,
            Err(e) => {
                self.failed = Some(format!("window: {e}"));
                return;
            }
        };
        let surface = match instance.create_surface(Arc::clone(&window)) {
            Ok(s) => s,
            Err(e) => {
                self.window = Some(window);
                self.failed = Some(format!("surface: {e}"));
                return;
            }
        };
        let caps = surface.get_capabilities(gpu.adapter());
        let Some(format) = caps
            .formats
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .or_else(|| caps.formats.first().copied())
        else {
            self.window = Some(window);
            self.failed = Some("the surface offers no format".into());
            return;
        };
        // Mailbox and Immediate never wait for the display, so presenting can't slow the load.
        self.present_mode = [
            wgpu::PresentMode::Mailbox,
            wgpu::PresentMode::Immediate,
            wgpu::PresentMode::Fifo,
        ]
        .into_iter()
        .find(|m| caps.present_modes.contains(m))
        .unwrap_or(wgpu::PresentMode::Fifo);
        self.format = format;
        let Some(scenes) = gpu.scene_views() else {
            self.window = Some(window);
            self.failed = Some("no Cold Current picture".into());
            return;
        };
        self.presenter = Some(Presenter::new(gpu.device(), scenes, format));
        self.painter = HudWorker::spawn();
        self.state = state;
        self.surface = Some(surface);
        self.window = Some(window);
        self.reconfigure = true;
    }

    fn window_event(&mut self, event: BenchWindowEvent) {
        match event {
            BenchWindowEvent::Resized {
                width,
                height,
                scale,
            } => {
                self.size = (width, height);
                if width > 0 && height > 0 {
                    self.last_size = (width, height);
                }
                self.scale = scale;
                self.reconfigure = true;
            }
            BenchWindowEvent::Placement(mut state) => {
                state.layout = self.state.layout;
                state.hide_hud = self.state.hide_hud;
                self.activity = Instant::now();
                (self.report)(&WorkloadEvent::Window {
                    window: state.clone(),
                });
                self.state = state;
            }
            BenchWindowEvent::Clicked(BUTTON_FULLSCREEN) => {
                if let Some(w) = &self.window {
                    w.set_fullscreen(!self.state.fullscreen);
                }
            }
            BenchWindowEvent::Clicked(BUTTON_HIDE) => {
                if let Some(w) = &self.window {
                    w.set_visible(false);
                }
            }
            BenchWindowEvent::Clicked(BUTTON_STOP) => {
                (self.report)(&WorkloadEvent::StopRequested);
            }
            BenchWindowEvent::Activity => self.activity = Instant::now(),
            BenchWindowEvent::CycleHud | BenchWindowEvent::Clicked(BUTTON_LAYOUT | BUTTON_HUD) => {
                if event == BenchWindowEvent::Clicked(BUTTON_HUD) {
                    self.state.hide_hud = !self.state.hide_hud;
                } else {
                    self.state.layout = self.state.layout.next_layout();
                    self.state.hide_hud = false;
                }
                self.activity = Instant::now();
                (self.report)(&WorkloadEvent::Window {
                    window: self.state.clone(),
                });
            }
            BenchWindowEvent::Clicked(_) => {}
            BenchWindowEvent::Hover(hovered) => self.hovered = hovered,
        }
    }

    /// Asks the HUD thread for a new image when what it shows changed: at once for size,
    /// and button changes, at most every [`HUD_INTERVAL`] for new readings.
    fn request_hud(&mut self, now: Instant) {
        if !self.state.visible {
            return;
        }
        let Some(worker) = &self.painter else { return };
        let (width, height) = self.size;
        if width == 0 || height == 0 {
            return;
        }
        let controls = now.duration_since(self.activity) < Duration::from_secs(3);
        // Skip text formatting at display rate. Input and size changes bypass this gate.
        if let Some((w, h, s, old)) = &self.painted
            && (*w, *h, *s) == (width, height, self.scale.to_bits())
            && controls != old.buttons.is_empty()
            && old.hovered == self.hovered
            && self
                .last_paint
                .is_some_and(|t| t >= self.activity && now.duration_since(t) < HUD_INTERVAL)
        {
            return;
        }
        let mut content = hud_content(&self.hud, self.fps.fps, self.state.fullscreen, self.hovered);
        style_hud(&mut content, &self.state, controls);
        let scale = self.scale.to_bits();
        let urgent = match &self.painted {
            None => true,
            Some((w, h, s, old)) if *w == width && *h == height && *s == scale => {
                if *old == content {
                    return;
                }
                old.hovered != content.hovered || old.buttons != content.buttons
            }
            Some(_) => true,
        };
        if !urgent
            && self
                .last_paint
                .is_some_and(|t| now.duration_since(t) < HUD_INTERVAL)
        {
            return;
        }
        self.last_paint = Some(now);
        self.painted = Some((width, height, scale, content.clone()));
        let _ = worker.jobs.send(HudJob {
            width,
            height,
            scale: self.scale,
            content,
        });
    }

    fn receive_hud(&mut self, gpu: &Gpu) {
        let Some(worker) = &self.painter else { return };
        let mut latest = None;
        while let Ok(image) = worker.images.try_recv() {
            latest = Some(image);
        }
        // Images for an old window size would put the parts in the wrong place.
        let Some((_, _, image)) = latest.filter(|(w, h, _)| (*w, *h) == self.size) else {
            return;
        };
        if let Some(presenter) = &mut self.presenter {
            presenter.set_hud(
                gpu.device(),
                gpu.queue(),
                image.width,
                image.height,
                &image.bgra,
                &image.parts,
            );
        }
        if let Some(window) = &self.window {
            window.set_hit_regions(image.buttons);
        }
    }

    fn present(&mut self, gpu: &Gpu) {
        self.scoped(gpu, |display, gpu| {
            display.receive_hud(gpu);
            display.present_frame(gpu);
        });
    }

    /// Runs display work in wgpu error scopes: a display problem stops the picture but must
    /// never reach the uncaptured-error handler, which fails the test.
    fn scoped(&mut self, gpu: &Gpu, work: impl FnOnce(&mut Self, &Gpu)) {
        let device = gpu.device();
        let scopes = [
            device.push_error_scope(wgpu::ErrorFilter::Validation),
            device.push_error_scope(wgpu::ErrorFilter::OutOfMemory),
            device.push_error_scope(wgpu::ErrorFilter::Internal),
        ];
        work(self, gpu);
        for scope in scopes.into_iter().rev() {
            if let Some(e) = pollster::block_on(scope.pop()) {
                self.failed.get_or_insert_with(|| e.to_string());
            }
        }
    }

    fn present_frame(&mut self, gpu: &Gpu) {
        let (device, queue) = (gpu.device(), gpu.queue());
        let Some(presenter) = &self.presenter else {
            return;
        };
        let limit = device.limits().max_texture_dimension_2d;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("present"),
        });
        let (width, height) = (self.size.0.min(limit), self.size.1.min(limit));
        if self.state.visible
            && width > 0
            && height > 0
            && let Some(surface) = &self.surface
        {
            if self.reconfigure
                || self
                    .config
                    .as_ref()
                    .is_none_or(|c| (c.width, c.height) != (width, height))
            {
                let Some(mut config) = surface.get_default_config(gpu.adapter(), width, height)
                else {
                    self.failed = Some("no surface configuration".into());
                    return;
                };
                config.format = self.format;
                config.present_mode = self.present_mode;
                config.desired_maximum_frame_latency = 2;
                config.view_formats = Vec::new();
                surface.configure(device, &config);
                self.config = Some(config);
                self.reconfigure = false;
            }
            match surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                    let view = frame
                        .texture
                        .create_view(&wgpu::TextureViewDescriptor::default());
                    presenter.encode(
                        queue,
                        &mut encoder,
                        &view,
                        (width, height),
                        gpu.light_latest(),
                    );
                    queue.submit([encoder.finish()]);
                    queue.present(frame);
                    return;
                }
                wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                    self.reconfigure = true;
                }
                wgpu::CurrentSurfaceTexture::Validation => {
                    self.failed = Some("the surface texture failed validation".into());
                    return;
                }
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {}
            }
        }
        // Hidden or minimized: draw the same picture off screen, so the load stays the same.
        let size = (self.last_size.0.min(limit), self.last_size.1.min(limit));
        if self.offscreen.as_ref().is_none_or(|o| o.size != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("present-offscreen"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.offscreen = Some(Offscreen {
                _texture: texture,
                view,
                size,
            });
        }
        if let Some(offscreen) = &self.offscreen {
            presenter.encode(
                queue,
                &mut encoder,
                &offscreen.view,
                size,
                gpu.light_latest(),
            );
            queue.submit([encoder.finish()]);
        }
    }
}

/// `m:ss`, as on Millivolt's pages.
fn clock(s: u32) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

fn reading(v: Option<f32>, unit: &str) -> String {
    v.filter(|x| x.is_finite())
        .map_or_else(|| "n/a".into(), |x| format!("{x:.0}{unit}"))
}

/// What the HUD shows.
fn style_hud(c: &mut HudContent, state: &WorkloadWindow, controls: bool) {
    use millivolt_shared::HudLayout;
    let label = match state.layout {
        HudLayout::Cinematic => {
            c.metrics.truncate(3);
            "Cinematic"
        }
        HudLayout::Compact => {
            c.metrics.truncate(1);
            c.title.clear();
            c.profile.clear();
            "Compact"
        }
        HudLayout::Detailed => "Detailed",
    };
    if state.hide_hud {
        c.metrics.clear();
        c.title.clear();
        c.profile.clear();
        c.phase.clear();
        c.remaining.clear();
        c.progress = 0.;
    }
    if controls {
        c.buttons.insert(
            1,
            HudButton {
                id: BUTTON_LAYOUT,
                label: format!("{label} (H)"),
                danger: false,
            },
        );
        c.buttons.insert(
            2,
            HudButton {
                id: BUTTON_HUD,
                label: if state.hide_hud {
                    "Show HUD"
                } else {
                    "Hide HUD"
                }
                .into(),
                danger: false,
            },
        );
    } else {
        c.buttons.clear();
        c.hovered = None;
    }
}

fn hud_content(
    hud: &WorkloadHud,
    fps: Option<f32>,
    fullscreen: bool,
    hovered: Option<u32>,
) -> HudContent {
    let remaining = if hud.total_s == 0 {
        String::new()
    } else {
        format!(
            "{}{} left",
            if hud.up_to { "Up to " } else { "" },
            clock(hud.total_s.saturating_sub(hud.elapsed_s))
        )
    };
    let button = |id, label: &str, danger| HudButton {
        id,
        label: label.into(),
        danger,
    };
    HudContent {
        title: "Cold Current II".into(),
        profile: hud.profile.clone(),
        buttons: vec![
            button(
                BUTTON_FULLSCREEN,
                if fullscreen {
                    "Exit fullscreen"
                } else {
                    "Fullscreen"
                },
                false,
            ),
            button(BUTTON_HIDE, "Hide window", false),
            button(BUTTON_STOP, "Stop", true),
        ],
        hovered,
        metrics: vec![
            ("Workload FPS".into(), reading(fps, "")),
            ("GPU temp".into(), reading(hud.gpu_temp_c, "\u{b0}C")),
            ("Power".into(), reading(hud.gpu_w, " W")),
            (
                "Clock".into(),
                reading(hud.clock_mhz.map(|v| v as f32), " MHz"),
            ),
            (
                "Voltage cap".into(),
                match hud.voltage_cap {
                    HudVoltageCap::Stock => "Stock".into(),
                    HudVoltageCap::Capped(mv) => format!("{mv} mV"),
                    HudVoltageCap::Unknown => "n/a".into(),
                },
            ),
        ],
        progress: hud.elapsed_s.min(hud.total_s) as f32 / hud.total_s.max(1) as f32,
        accent: CYAN,
        phase: hud.phase.clone(),
        remaining,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hud() -> WorkloadHud {
        WorkloadHud {
            profile: "Everyday".into(),
            phase: "Light load at full boost".into(),
            elapsed_s: 75,
            total_s: 300,
            up_to: false,
            gpu_temp_c: Some(64.4),
            gpu_w: Some(181.6),
            clock_mhz: Some(2805),
            voltage_cap: HudVoltageCap::Unknown,
        }
    }

    #[test]
    fn the_voltage_cap_says_stock_at_stock() {
        let cap = |voltage_cap| {
            let hud = WorkloadHud {
                voltage_cap,
                ..hud()
            };
            hud_content(&hud, None, false, None).metrics[4].1.clone()
        };
        assert_eq!(cap(HudVoltageCap::Stock), "Stock");
        assert_eq!(cap(HudVoltageCap::Capped(860)), "860 mV");
        assert_eq!(cap(HudVoltageCap::Unknown), "n/a");
    }

    #[test]
    fn layouts_cycle_and_hidden_controls_return_without_readings() {
        use millivolt_shared::HudLayout;
        let mut state = WorkloadWindow::default();
        for n in [3, 1, 5] {
            let mut c = hud_content(&hud(), Some(120.), false, None);
            style_hud(&mut c, &state, false);
            assert!(c.buttons.is_empty());
            assert_eq!(c.metrics.len(), n);
            assert_eq!(c.metrics[0].0, "Workload FPS");
            state.layout = state.layout.next_layout();
        }
        assert_eq!(state.layout, HudLayout::Cinematic);
        state.hide_hud = true;
        for controls in [false, true] {
            let mut c = hud_content(&hud(), None, false, None);
            style_hud(&mut c, &state, controls);
            assert!(c.title.is_empty() && c.metrics.is_empty());
            assert_eq!(c.buttons.iter().any(|b| b.id == BUTTON_STOP), controls);
        }
    }

    #[test]
    fn the_hud_shows_readings_progress_and_the_buttons() {
        let c = hud_content(&hud(), Some(538.7), false, None);
        assert_eq!(c.remaining, "3:45 left");
        assert!((c.progress - 0.25).abs() < 1e-6);
        assert_eq!(c.accent, CYAN);
        assert_eq!(
            c.metrics,
            vec![
                ("Workload FPS".to_string(), "539".to_string()),
                ("GPU temp".into(), "64\u{b0}C".into()),
                ("Power".into(), "182 W".into()),
                ("Clock".into(), "2805 MHz".into()),
                ("Voltage cap".into(), "n/a".into()),
            ]
        );
        assert_eq!(c.buttons[0].label, "Fullscreen");

        let mut warm = hud();
        warm.up_to = true;
        let full = hud_content(&warm, None, true, Some(BUTTON_STOP));
        assert_eq!(full.remaining, "Up to 3:45 left");
        assert_eq!(full.buttons[0].label, "Exit fullscreen");
        assert_eq!(full.hovered, Some(BUTTON_STOP));
    }

    static REPORTED: std::sync::Mutex<Vec<WorkloadEvent>> = std::sync::Mutex::new(Vec::new());

    /// The whole display path on the DX12 software adapter: a real window and surface, the
    /// HUD thread, hiding (off-screen drawing) and the reported window state.
    #[test]
    #[ignore = "requires the DX12 software adapter; shows a window for about two seconds"]
    fn software_window_presents_hides_and_reports() {
        use crate::gpu::FrameLoad;
        let _turn = crate::software_adapter::TURN
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (instance, adapter) =
            crate::software_adapter::software_instance().expect("No software adapter");
        let expected = crate::check::check_reference(
            crate::check::check_seed(millivolt_shared::WORKLOAD_SEED),
            crate::gpu::CHECK_COUNT,
            crate::gpu::CHECK_ROUNDS,
        );
        let gpu = Gpu::from_adapter(&adapter, millivolt_shared::WORKLOAD_SEED, &expected)
            .unwrap()
            .with_instance(instance)
            .with_scene(millivolt_shared::WorkloadScene::ColdCurrentVisible)
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let mut display = Display::new(rx);
        display.report = |event| REPORTED.lock().unwrap().push(event.clone());
        tx.send(DisplayCommand::Window(WorkloadWindow {
            visible: true,
            layout: Default::default(),
            hide_hud: false,
            fullscreen: false,
            rect: Some([120, 120, 960, 600]),
        }))
        .unwrap();
        tx.send(DisplayCommand::Hud(hud())).unwrap();
        // Light frames only: a full frame takes seconds on the software adapter, close to the
        // frame timeout. `route_check::software_route` covers the picture itself.
        let run = |display: &mut Display, seconds| {
            display.load_changed();
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs_f32(seconds) {
                let index = gpu.submit_frame(start.elapsed(), FrameLoad::Light).unwrap();
                gpu.wait(index).unwrap();
                display.tick(&gpu);
            }
        };
        run(&mut display, 1.0);
        assert_eq!(display.failed, None);
        assert!(display.config.is_some(), "the surface was configured");
        assert!(display.size.0 > 0 && display.size.1 > 0);
        assert!(display.painted.is_some(), "the HUD was painted");
        run(&mut display, 0.5);
        tx.send(DisplayCommand::Window(WorkloadWindow {
            visible: false,
            layout: Default::default(),
            hide_hud: false,
            fullscreen: false,
            rect: None,
        }))
        .unwrap();
        run(&mut display, 0.5);
        assert_eq!(display.failed, None);
        assert!(!display.state.visible);
        assert!(display.offscreen.is_some(), "hidden, it draws off screen");
        gpu.health().expect("no uncaptured wgpu errors");
        let reported = REPORTED.lock().unwrap().clone();
        assert!(
            matches!(reported.first(), Some(WorkloadEvent::Window { window }) if window.visible)
        );
        assert!(
            matches!(reported.last(), Some(WorkloadEvent::Window { window }) if !window.visible)
        );
        drop(display);
    }

    #[test]
    fn the_frame_rate_is_measured_over_half_a_second() {
        let mut fps = FpsMeter::default();
        for _ in 0..249 {
            fps.add(2.0);
        }
        assert_eq!(fps.fps, None);
        fps.add(2.0);
        assert_eq!(fps.fps, Some(500.0));
    }
}

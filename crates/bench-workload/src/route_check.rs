//! Opt-in integration checks. No WorkloadEvent output, profile writes or scores.
use super::{
    Runner, check,
    cold_current::FRAMES,
    gpu::{self, FrameLoad, Gpu},
};
use gpu::route_frame;
use millivolt_shared::{WORKLOAD_SEED, WorkloadScene};
use std::time::{Duration, Instant};

fn reference() -> Vec<u32> {
    check::check_reference(
        check::check_seed(WORKLOAD_SEED),
        gpu::CHECK_COUNT,
        gpu::CHECK_ROUNDS,
    )
}

#[test]
fn route_clock_wraps_at_sixteen_seconds() {
    for (ms, expected) in [
        (0, 1),
        (16, 1),
        (17, 2),
        (33, 2),
        (34, 3),
        (8199, 492),
        (8200, 493),
        (15999, 960),
        (16000, 1),
    ] {
        assert_eq!(route_frame(Duration::from_millis(ms)), expected);
    }
}

#[test]
#[ignore = "requires the DX12 software adapter"]
fn software_route() {
    let _turn = super::software_adapter::TURN
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let adapter = super::software_adapter::software_adapter().expect("No software adapter");
    let mut expected = reference();
    // Two known bad words distinguish full, partial and skipped checks.
    expected[0] ^= 1;
    expected[gpu::CHECK_COUNT as usize - 1] ^= 1;
    let gpu = Gpu::from_adapter(&adapter, WORKLOAD_SEED, &expected)
        .unwrap()
        .with_scene(WorkloadScene::ColdCurrentVisible)
        .unwrap();
    let window = Window::new(&gpu);
    let mut last_scene: Option<Vec<[u8; 4]>> = None;
    for (frame, load, mismatches) in [
        (1, FrameLoad::Heavy, 2),
        (492, FrameLoad::Light, 0),
        (493, FrameLoad::LightChecked, 1),
        (709, FrameLoad::Paced { steps: 96 }, 1),
        (960, FrameLoad::Heavy, 2),
    ] {
        gpu.reset_errors();
        gpu.wait(
            gpu.submit_frame(
                Duration::from_millis(((frame - 1) * 1000u64).div_ceil(60)),
                load,
            )
            .unwrap(),
        )
        .expect("software submission");
        assert_eq!(gpu.read_errors().unwrap(), mismatches, "frame {frame}");
        // Every load draws Cold Current, light frames at the light size, and the window shows
        // the latest frame.
        let light = matches!(load, FrameLoad::Light | FrameLoad::LightChecked);
        assert_eq!(gpu.light_latest(), light, "frame {frame}");
        let pixels = window.picture(&gpu);
        assert!(pixels.iter().any(|p| p != &pixels[0]), "frame {frame}");
        if let Some(last) = &last_scene {
            assert_ne!(&pixels, last, "frame {frame}");
        }
        last_scene = Some(pixels);
    }
    // The light-size picture of a frame looks like the full-size one, only softer.
    let at = Duration::from_millis(492 * 1000 / 60);
    let brightness = |p: &[[u8; 4]]| {
        p.iter()
            .map(|c| c[0] as u64 + c[1] as u64 + c[2] as u64)
            .sum::<u64>() as f64
    };
    gpu.wait(gpu.submit_frame(at, FrameLoad::Light).unwrap())
        .unwrap();
    let small = brightness(&window.picture(&gpu));
    gpu.wait(
        gpu.submit_frame(at, FrameLoad::Paced { steps: 96 })
            .unwrap(),
    )
    .unwrap();
    assert!(!gpu.light_latest());
    let full = window.picture(&gpu);
    let ratio = small / brightness(&full);
    assert!((0.8..1.25).contains(&ratio), "brightness ratio {ratio}");
    // The HUD is drawn over the scene.
    let mut window = window;
    window.add_hud(&gpu);
    let with_hud = window.picture(&gpu);
    assert_ne!(with_hud, full);
    // The HUD leaves the middle of the scene alone.
    let middle = (Window::H / 2 * Window::W + Window::W / 2) as usize;
    assert_eq!(with_hud[middle], full[middle]);
    gpu.reset_errors();
    assert_eq!(gpu.read_errors().unwrap(), 0);
}

/// The window's picture, drawn off screen and read back.
struct Window {
    presenter: crate::present::Presenter,
    texture: wgpu::Texture,
    readback: wgpu::Buffer,
}

impl Window {
    const W: u32 = 1280;
    const H: u32 = 720;

    fn new(gpu: &Gpu) -> Self {
        let device = gpu.device();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: Self::W,
                height: Self::H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(Self::W * Self::H * 4),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            presenter: crate::present::Presenter::new(
                device,
                gpu.scene_views().expect("Cold Current"),
                wgpu::TextureFormat::Bgra8Unorm,
            ),
            texture,
            readback,
        }
    }

    fn add_hud(&mut self, gpu: &Gpu) {
        use millivolt_overlay::bench_hud::{BenchHudPainter, HudContent};
        let image = BenchHudPainter::new()
            .expect("WARP Direct2D")
            .paint(
                Self::W,
                Self::H,
                1.0,
                &HudContent {
                    title: "Cold Current".into(),
                    profile: "Stock".into(),
                    buttons: Vec::new(),
                    hovered: None,
                    metrics: vec![("Clock".into(), "2805 MHz".into())],
                    progress: 0.5,
                    accent: 0x38BDF8,
                    phase: "Sustained load".into(),
                    remaining: "1:00 left".into(),
                },
            )
            .unwrap();
        self.presenter.set_hud(
            gpu.device(),
            gpu.queue(),
            image.width,
            image.height,
            &image.bgra,
            &image.parts,
        );
    }

    fn picture(&self, gpu: &Gpu) -> Vec<[u8; 4]> {
        let (device, queue) = (gpu.device(), gpu.queue());
        let mut encoder = device.create_command_encoder(&Default::default());
        let view = self.texture.create_view(&Default::default());
        self.presenter.encode(
            queue,
            &mut encoder,
            &view,
            (Self::W, Self::H),
            gpu.light_latest(),
        );
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(Self::W * 4),
                    rows_per_image: None,
                },
            },
            self.texture.size(),
        );
        let index = queue.submit([encoder.finish()]);
        let slice = self.readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
        gpu.wait(index).expect("present");
        let pixels = slice
            .get_mapped_range()
            .expect("mapped")
            .as_chunks::<4>()
            .0
            .to_vec();
        self.readback.unmap();
        pixels
    }
}

#[test]
#[ignore = "manual NVIDIA rendering check"]
fn nvidia_route() {
    let gpu = Gpu::new(WORKLOAD_SEED, &reference()).expect("NVIDIA adapter");
    let gpu = gpu.with_scene(WorkloadScene::ColdCurrent).unwrap();
    println!("{} ({}) 2560x1440", gpu.adapter_name, gpu.backend);
    let start = Instant::now();
    for (name, duration) in [("warmup", 2), ("route", 16)] {
        let mut runner = Runner::new(&gpu);
        gpu.reset_errors();
        let mut times = Vec::new();
        let mut visited = [false; FRAMES];
        let mut submitted = 0;
        let phase = Instant::now();
        loop {
            let elapsed = phase.elapsed();
            if elapsed >= Duration::from_secs(duration) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(24),
                "rendering budget exceeded"
            );
            let frame = route_frame(elapsed);
            visited[frame - 1] = true;
            let index = gpu.submit_frame(elapsed, FrameLoad::Heavy).unwrap();
            submitted += 1;
            if let Some(ms) = runner.track(index).expect("frame completion") {
                times.push(ms);
            }
        }
        runner.drain().expect("drain");
        let seconds = phase.elapsed().as_secs_f64();
        assert_eq!(gpu.read_errors().expect("read check"), 0, "{name}");
        assert!(!times.is_empty());
        times.sort_unstable_by(f32::total_cmp);
        let poses = visited.iter().filter(|v| **v).count();
        println!(
            "{name}: {submitted} frames in {seconds:.3} s, {:.1} FPS, median {:.3} ms, p95 {:.3} ms, {poses} poses, zero mismatches",
            submitted as f64 / seconds,
            times[times.len() / 2],
            times[times.len() * 95 / 100]
        );
    }
}

/// `(seconds since start, MHz, W, usage %)`.
type Sample = (f32, u32, f32, f32);

/// Clock, power and usage samples from NVML while a load runs.
struct Sampler {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<Vec<Sample>>>,
}

impl Sampler {
    /// Samples GPU 0 every 200 ms: `(seconds since start, MHz, W, usage %)`.
    fn start() -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let nvml = millivolt_win32::nvml::NvmlSession::open().expect("NVML");
            let start = Instant::now();
            let mut out = Vec::new();
            while !flag.load(Ordering::Relaxed) {
                if let Ok(s) = nvml.read_gpu_stats(0)
                    && let (Some(mhz), Some(w)) = (s.clock_mhz, s.power_w)
                {
                    out.push((
                        start.elapsed().as_secs_f32(),
                        mhz,
                        w,
                        s.usage_pct.unwrap_or(f32::NAN),
                    ));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            out
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }

    /// Medians over the last `settled` seconds: `(MHz, W, usage %)`.
    fn finish(mut self, settled: f32) -> (u32, f32, f32) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let samples = self.thread.take().unwrap().join().unwrap();
        let end = samples.last().map_or(0.0, |s| s.0);
        let tail: Vec<_> = samples.iter().filter(|s| s.0 >= end - settled).collect();
        assert!(!tail.is_empty(), "no NVML samples");
        let mut mhz: Vec<u32> = tail.iter().map(|s| s.1).collect();
        let mut w: Vec<f32> = tail.iter().map(|s| s.2).collect();
        let mut usage: Vec<f32> = tail.iter().map(|s| s.3).collect();
        mhz.sort_unstable();
        w.sort_unstable_by(f32::total_cmp);
        usage.sort_unstable_by(f32::total_cmp);
        (mhz[mhz.len() / 2], w[w.len() / 2], usage[usage.len() / 2])
    }
}

/// A list of numbers from an environment variable, or `default`.
fn env_list<T: std::str::FromStr + Clone>(name: &str, default: &[T]) -> Vec<T> {
    std::env::var(name)
        .ok()
        .map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .filter(|v: &Vec<T>| !v.is_empty())
        .unwrap_or_else(|| default.to_vec())
}

/// Runs one load the way the stress test does for `seconds` and reports the settled clock.
fn calibrate(gpu: &Gpu, name: &str, load: FrameLoad, period_us: Option<u64>, seconds: u64) {
    let sampler = Sampler::start();
    let mut runner = Runner::new(gpu);
    let start = Instant::now();
    let mut burst = Instant::now();
    let mut frames = 0u32;
    while start.elapsed() < Duration::from_secs(seconds) {
        match period_us {
            Some(us) => {
                let due = Instant::now() + Duration::from_micros(us);
                runner.paced_frame(load, due).expect("paced frame");
            }
            None => {
                if load != FrameLoad::Heavy && burst.elapsed() >= super::LIGHT_BURST {
                    runner.drain().expect("drain");
                    std::thread::sleep(super::LIGHT_GAP);
                    burst = Instant::now();
                }
                runner.frame(load).expect("frame");
            }
        }
        frames += 1;
    }
    runner.drain().expect("drain");
    assert_eq!(gpu.read_errors().expect("read check"), 0, "{name}");
    let settled = (seconds as f32 / 2.0).min(5.0);
    let (mhz, w, usage) = sampler.finish(settled);
    println!(
        "{name:<34} {:>7.0} FPS {mhz:>6} MHz {w:>6.0} W {usage:>4.0} % busy (median of the last {settled:.0} s)",
        frames as f64 / start.elapsed().as_secs_f64()
    );
}

/// Measures the stress test's loads on the NVIDIA card: Classic's measured light and game-like
/// loads for reference, then Cold Current's light sizes (`MILLIVOLT_LIGHT_DIVISORS`, default
/// `4,3,2`) and game-like periods (`MILLIVOLT_GAME_LIKE_US`, default `6000,5000,4000,3000,2500`).
/// Run it at the card's current settings; it applies no tuning:
/// `cargo test -p millivolt-bench-workload --release -- --ignored --nocapture nvidia_loads`
#[test]
#[ignore = "manual NVIDIA load calibration; about four minutes of GPU load"]
fn nvidia_loads() {
    let divisors = env_list("MILLIVOLT_LIGHT_DIVISORS", &[4u32, 3, 2]);
    let periods = env_list("MILLIVOLT_GAME_LIKE_US", &[6000u64, 5000, 4000, 3000, 2500]);
    let light_s = env_list("MILLIVOLT_LIGHT_SECONDS", &[12u64])[0];
    let paced_s = env_list("MILLIVOLT_PACED_SECONDS", &[15u64])[0];

    let classic = Gpu::new(WORKLOAD_SEED, &reference()).expect("NVIDIA adapter");
    println!("{} ({})", classic.adapter_name, classic.backend);
    calibrate(&classic, "Classic heavy", FrameLoad::Heavy, None, 10);
    calibrate(
        &classic,
        "Classic light bursts",
        FrameLoad::LightChecked,
        None,
        light_s,
    );
    for (_, steps) in check::GAME_LIKE_HOLDS {
        calibrate(
            &classic,
            &format!("Classic game-like {steps} steps"),
            FrameLoad::Paced { steps },
            Some(check::GAME_LIKE_PERIOD_US),
            paced_s,
        );
    }
    drop(classic);

    for (i, divisor) in divisors.iter().enumerate() {
        let gpu = Gpu::new(WORKLOAD_SEED, &reference())
            .expect("NVIDIA adapter")
            .with_scene_at(WorkloadScene::ColdCurrent, *divisor)
            .unwrap();
        if i == 0 {
            calibrate(&gpu, "Cold Current heavy", FrameLoad::Heavy, None, 10);
            for us in &periods {
                calibrate(
                    &gpu,
                    &format!("Cold Current game-like {us} us"),
                    FrameLoad::Paced { steps: 0 },
                    Some(*us),
                    paced_s,
                );
            }
        }
        calibrate(
            &gpu,
            &format!("Cold Current light bursts 1/{divisor}"),
            FrameLoad::LightChecked,
            None,
            light_s,
        );
    }
}

#[test]
fn bundled_route_covers_both_rooms() {
    use crate::cold_current;
    let bytes = cold_current::load(&include_bytes!("cold_current/passage.ccz")[..]).unwrap();
    let scene = cold_current::Scene::decode(&bytes).unwrap();
    // Check that the intermediate samples are real camera moves.
    let stride = scene.poses.len() / FRAMES;
    assert!(
        (1..FRAMES).all(|i| scene.poses[(i - 1) * stride..(i - 1) * stride + 64]
            != scene.poses[i * stride..i * stride + 64])
    );
    assert!(scene.rooms[..492].iter().all(|&r| r == 1));
    assert!(scene.rooms[492..].iter().all(|&r| r == 2));
    for layer in 0..=2 {
        assert!(scene.draws.iter().any(|d| d.layer == layer));
    }
}

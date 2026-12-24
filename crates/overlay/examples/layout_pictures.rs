//! Pictures of the overlay's layouts, painted by the real renderer.
//!
//! `cargo run --release -p millivolt-overlay --example layout_pictures -- <folder> [scale]`
//!
//! Writes one PNG with a transparent background per layout and state. Needs a graphics card.
//! With `cost` instead of a folder it measures how long a frame takes to paint.

use std::error::Error;
use std::path::Path;
use std::time::Instant;

use millivolt_overlay::renderer::OffscreenHud;
use millivolt_shared::{
    AppTheme, BarStyle, CaptureIndicator, FrameRingBuffer, FrameSample, FrameStats, GraphYAxisMode,
    MockTelemetry, OverlayAnchor, OverlayBlockId, OverlayLayout, OverlayOrientation,
    SafeModeReason, SafetyState, TelemetrySnapshot, TelemetrySource, UndervoltIndicator,
};

/// Width of the display the layouts are for (DIP).
const DISPLAY: f32 = 2560.0;

fn usual() -> TelemetrySnapshot {
    let mut s = MockTelemetry::default().poll_snapshot();
    s.frames = Some(FrameStats {
        fps: 120.0,
        frametime_ms: 8.4,
        one_pct_low_fps: Some(82.0),
    });
    s.undervolt_indicator = Some(UndervoltIndicator::CappedMv { mv: 835 });
    s.gpu.name = "NVIDIA GeForce RTX 5070 Ti".into();
    s.gpu.usage_pct = Some(53.0);
    s.gpu.temp_c = Some(45.0);
    s.gpu.power_w = Some(120.0);
    s.gpu.clock_mhz = Some(2_722);
    s.gpu.fan_rpm = Some(1_450);
    s.gpu.vram_used_mb = Some(7_370);
    s.cpu.name = "AMD Ryzen 7 9800X3D 8-Core Processor".into();
    s.cpu.usage_pct = Some(26.0);
    s.cpu.temp_c = Some(61.0);
    s.cpu.package_w = Some(62.0);
    s.cpu.clock_mhz = Some(5_220);
    s.mem.ram_used_mb = 22_016;
    s.mem.ram_total_mb = 31 * 1_024;
    s
}

fn longest() -> TelemetrySnapshot {
    let mut s = usual();
    s.frames = Some(FrameStats {
        fps: 1_288.0,
        frametime_ms: 128.8,
        one_pct_low_fps: Some(1_088.0),
    });
    s.gpu.name = "NVIDIA GeForce RTX 4070 Ti SUPER Founders Edition Special".into();
    s.gpu.usage_pct = Some(100.0);
    s.gpu.temp_c = Some(100.0);
    s.gpu.power_w = Some(588.0);
    s.gpu.fan_rpm = Some(3_888);
    s.gpu.vram_used_mb = Some(30 * 1_024);
    s.cpu.name = "AMD Ryzen Threadripper PRO 9995WX 96-Cores with a long name".into();
    s.cpu.usage_pct = Some(100.0);
    s.cpu.temp_c = Some(105.0);
    s.cpu.package_w = Some(288.0);
    s.mem.ram_used_mb = 188 * 1_024;
    s.mem.ram_total_mb = 256 * 1_024;
    s
}

fn missing() -> TelemetrySnapshot {
    let mut s = usual();
    s.frames = None;
    s.gpu = Default::default();
    s.cpu = Default::default();
    s.undervolt_indicator = None;
    s.active_profile = None;
    s
}

/// Four seconds of frames at about 120 FPS, with a slow frame now and then if `spikes`.
fn frames(spikes: bool) -> FrameRingBuffer {
    let mut ring = FrameRingBuffer::default();
    let mut t = 0.0f64;
    for i in 0..600 {
        let wave = (i as f32 * 1.7).sin() * 0.25 + (i as f32 * 0.31).sin() * 0.2;
        let spike = match i % 170 {
            90 if spikes => 9.0,
            35 if spikes => 4.0,
            _ => 0.0,
        };
        let ms = 8.33 + wave + spike;
        t += f64::from(ms);
        ring.push_slice(&[FrameSample {
            t_ms: t,
            frametime_ms: ms,
        }]);
    }
    ring
}

type Change = fn(&mut OverlayLayout);
type State = fn(&mut TelemetrySnapshot);

/// Changes that apply to every shape.
const COMMON: &[(&str, Change)] = &[
    ("default", |_| {}),
    ("hidden-graph", |l| {
        l.sections.frametime_graph.enabled = false
    }),
    ("fan", |l| l.sections.gpu.show_fan_rpm = true),
    ("names", |l| {
        l.sections.gpu.show_name = true;
        l.sections.cpu.show_name = true;
    }),
    ("everything", |l| {
        l.sections.fps = true;
        l.sections.one_pct_low = true;
        l.sections.frametime_ms = true;
        l.sections.gpu.enabled = true;
        l.sections.gpu.show_name = true;
        l.sections.gpu.show_fan_rpm = true;
        l.sections.gpu.show_clock = true;
        l.sections.gpu.show_vram = true;
        l.sections.cpu.enabled = true;
        l.sections.cpu.show_name = true;
        l.sections.cpu.show_clock = true;
        l.sections.ram = true;
        l.show_undervolt_indicator = true;
        l.sections.usage_bars = true;
    }),
    ("usage-bars", |l| l.sections.usage_bars = true),
    ("only-fps", |l| only(l, OverlayBlockId::FpsHeader)),
    ("only-gpu", |l| only(l, OverlayBlockId::Gpu)),
    ("only-memory", |l| only(l, OverlayBlockId::Memory)),
    ("only-undervolt", |l| {
        only(l, OverlayBlockId::UndervoltBadge)
    }),
    ("reversed", |l| l.section_order.reverse()),
    ("undervolt-first", |l| {
        l.section_order
            .retain(|b| *b != OverlayBlockId::UndervoltBadge);
        l.section_order.insert(0, OverlayBlockId::UndervoltBadge);
    }),
    ("opacity-25", |l| l.opacity = 0.25),
    ("opacity-100", |l| l.opacity = 1.0),
    ("size-75", |l| l.scale = 0.75),
    ("size-175", |l| l.scale = 1.75),
    ("graphite", |l| l.theme = AppTheme::Graphite),
    ("obsidian", |l| l.theme = AppTheme::Obsidian),
    ("fixed-range", |l| {
        l.sections.frametime_graph.y_axis = GraphYAxisMode::Fixed {
            min_ms: 0.0,
            max_ms: 33.3,
        }
    }),
];

const STATES: &[(&str, State)] = &[
    // The readings of the README's picture.
    ("readme", |s| {
        s.frames = Some(FrameStats {
            fps: 187.0,
            frametime_ms: 5.3,
            one_pct_low_fps: Some(154.0),
        });
        s.gpu.usage_pct = Some(97.0);
        s.gpu.temp_c = Some(58.0);
        s.gpu.power_w = Some(225.0);
        s.gpu.clock_mhz = Some(2_700);
        s.gpu.vram_used_mb = Some(9 * 1_024);
        s.cpu.usage_pct = Some(38.0);
        s.cpu.temp_c = Some(60.0);
        s.cpu.package_w = Some(70.0);
        s.cpu.clock_mhz = Some(5_270);
        s.mem.ram_used_mb = 16 * 1_024;
    }),
    ("stock", |s| {
        s.undervolt_indicator = Some(UndervoltIndicator::Stock)
    }),
    ("profile", |s| {
        s.undervolt_indicator = None;
        s.active_profile = millivolt_shared::ProfileId::new("quiet-evening-profile").ok();
    }),
    ("safe-mode", |s| {
        s.safety = SafetyState::SafeMode {
            reason: SafeModeReason::Manual,
            profile: None,
        }
    }),
    ("pending", |s| {
        s.safety = SafetyState::AutoApplyPending { seconds_left: 45 }
    }),
    ("recording", |s| {
        s.capture = Some(CaptureIndicator {
            recording: true,
            elapsed_s: 83,
            total_s: Some(120),
            step: "2/4 · run 1/3".into(),
        })
    }),
    ("ready", |s| {
        s.capture = Some(CaptureIndicator {
            recording: false,
            elapsed_s: 0,
            total_s: None,
            step: "2/4 · run 1/3".into(),
        })
    }),
];

fn only(layout: &mut OverlayLayout, block: OverlayBlockId) {
    let s = &mut layout.sections;
    let is = |b| b == block;
    let header = is(OverlayBlockId::FpsHeader);
    (s.fps, s.one_pct_low, s.frametime_ms) = (header, header, header);
    s.frametime_graph.enabled = is(OverlayBlockId::FrametimeGraph);
    s.gpu.enabled = is(OverlayBlockId::Gpu);
    s.cpu.enabled = is(OverlayBlockId::Cpu);
    (s.gpu.show_vram, s.ram) = (is(OverlayBlockId::Memory), is(OverlayBlockId::Memory));
    layout.show_undervolt_indicator = is(OverlayBlockId::UndervoltBadge);
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let folder = args.next().ok_or("name a folder, or `cost`")?;
    if folder == "cost" {
        return cost(&mut OffscreenHud::new()?);
    }
    let folder = Path::new(&folder);
    std::fs::create_dir_all(folder)?;
    let scale: f32 = args.next().map_or(Ok(2.0), |s| s.parse())?;

    let mut attached = OverlayLayout::top_bar();
    attached.bar_style = BarStyle::CompactFlush;
    let mut attached_corner = attached.clone();
    attached_corner.anchor = OverlayAnchor::BottomRight;
    let shapes = [
        ("card", OverlayLayout::classic_compact()),
        ("bar", OverlayLayout::top_bar()),
        ("minimal", OverlayLayout::minimal()),
        ("attached", attached),
        ("attached-corner", attached_corner),
    ];
    let save = |name: String,
                layout: &OverlayLayout,
                snapshot: &TelemetrySnapshot,
                ring: &FrameRingBuffer|
     -> Result<(), Box<dyn Error>> {
        // A new one for each picture: the graph's range follows from one to the next.
        let image = OffscreenHud::new()?.render(layout, Some(snapshot), ring, scale, DISPLAY)?;
        let mut rgba = image.bgra;
        for px in rgba.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        image::RgbaImage::from_raw(image.width, image.height, rgba)
            .ok_or("bad picture size")?
            .save(folder.join(format!("{name}.png")))?;
        Ok(())
    };
    let (steady, spiky, empty) = (frames(false), frames(true), FrameRingBuffer::default());
    // The memory line under every choice of columns, in the states that change it.
    for bits in 0..16u32 {
        let names = ["usage", "temp", "power", "clock"];
        let columns: Vec<&str> = (0..4)
            .filter(|b| bits >> b & 1 != 0)
            .map(|b| names[b])
            .collect();
        for (memory, vram, ram) in [
            ("", true, true),
            ("vram-", true, false),
            ("ram-", false, true),
        ] {
            for state in ["", "stock", "safe-mode", "profile", "hidden"] {
                let mut layout = OverlayLayout::classic_compact();
                let s = &mut layout.sections;
                let on = |b: u32| bits >> b & 1 != 0;
                (s.gpu.show_usage, s.cpu.show_usage) = (on(0), on(0));
                (s.gpu.show_temp, s.cpu.show_temp) = (on(1), on(1));
                (s.gpu.show_power, s.cpu.show_power) = (on(2), on(2));
                (s.gpu.show_clock, s.cpu.show_clock) = (on(3), on(3));
                (s.gpu.show_vram, s.ram) = (vram, ram);
                s.frametime_graph.enabled = false;
                layout.show_undervolt_indicator = state != "hidden";
                let mut snapshot = usual();
                if let Some((_, change)) = STATES.iter().find(|(name, _)| *name == state) {
                    change(&mut snapshot);
                }
                save(
                    format!("columns_{memory}{}_{state}", columns.join("-")),
                    &layout,
                    &snapshot,
                    &empty,
                )?;
            }
        }
    }
    for (shape, base) in &shapes {
        for (name, change) in COMMON {
            let mut layout = base.clone();
            change(&mut layout);
            save(format!("{shape}_{name}"), &layout, &usual(), &spiky)?;
        }
        save(format!("{shape}_steady"), base, &usual(), &steady)?;
        save(format!("{shape}_missing"), base, &missing(), &empty)?;
        save(format!("{shape}_longest"), base, &longest(), &spiky)?;
        let mut all = base.clone();
        COMMON
            .iter()
            .filter(|(name, _)| *name == "everything")
            .for_each(|(_, change)| change(&mut all));
        save(
            format!("{shape}_everything-longest"),
            &all,
            &longest(),
            &spiky,
        )?;
        save(
            format!("{shape}_everything-missing"),
            &all,
            &missing(),
            &empty,
        )?;
        for (name, state) in STATES {
            let mut snapshot = usual();
            state(&mut snapshot);
            save(format!("{shape}_{name}"), base, &snapshot, &spiky)?;
        }
        if base.orientation == OverlayOrientation::Vertical {
            let mut layout = base.clone();
            only(&mut layout, OverlayBlockId::UndervoltBadge);
            for (name, state) in STATES {
                let mut snapshot = usual();
                state(&mut snapshot);
                save(format!("{shape}_alone-{name}"), &layout, &snapshot, &spiky)?;
            }
        }
    }
    // The card in the README's picture: usage bars on and a more solid background.
    let mut layout = OverlayLayout::classic_compact();
    layout.sections.usage_bars = true;
    layout.opacity = 0.7;
    let mut snapshot = usual();
    STATES
        .iter()
        .filter(|(name, _)| *name == "readme")
        .for_each(|(_, state)| state(&mut snapshot));
    save("card_readme-picture".into(), &layout, &snapshot, &spiky)?;
    Ok(())
}

/// Average time to paint and read back one picture: unchanged readings, and changed ones.
fn cost(hud: &mut OffscreenHud) -> Result<(), Box<dyn Error>> {
    let ring = frames(true);
    for layout in [OverlayLayout::classic_compact(), OverlayLayout::top_bar()] {
        for changing in [false, true] {
            let mut snapshot = usual();
            let mut time = |n: u32| -> Result<f64, Box<dyn Error>> {
                let start = Instant::now();
                for i in 0..n {
                    if changing {
                        snapshot.gpu.clock_mhz = Some(2_000 + i % 900);
                    }
                    hud.render(&layout, Some(&snapshot), &ring, 1.5, DISPLAY)?;
                }
                Ok(start.elapsed().as_secs_f64() * 1e6 / f64::from(n))
            };
            time(200)?;
            println!(
                "{:16} {:18} {:7.0} us",
                layout.name,
                if changing {
                    "changing readings"
                } else {
                    "same readings"
                },
                time(3_000)?
            );
        }
    }
    Ok(())
}

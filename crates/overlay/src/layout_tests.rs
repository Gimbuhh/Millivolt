//! Every layout a user can put together, with short, missing and very long readings: nothing is
//! cut off, nothing overlaps, and the space around the content is even.
//!
//! Only DirectWrite is used, so these run without a graphics card.

use millivolt_shared::{
    CaptureIndicator, FrameStats, MockTelemetry, OverlayBlockId, OverlayLayout, SafeModeReason,
    SafetyState, TelemetrySnapshot, TelemetrySource, UndervoltIndicator, default_section_order,
};
use windows::Win32::Graphics::DirectWrite::{DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory};
use windows::core::w;

use crate::format::{build_horizontal_view, build_vertical_view};
use crate::scene::{Font, Fonts, Item, Scene};
use crate::{bar, card};

/// Both fonts the overlay can end up with: Windows 11's and Windows 10's.
fn both_fonts() -> [Fonts; 2] {
    // SAFETY: Creates the shared factory; the names are static strings.
    [w!("Segoe UI Variable Text"), w!("Segoe UI")].map(|family| unsafe {
        Fonts::with_family(
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap(),
            family,
        )
        .unwrap()
    })
}

fn usual() -> TelemetrySnapshot {
    let mut snap = MockTelemetry::default().poll_snapshot();
    snap.frames = Some(FrameStats {
        fps: 120.0,
        frametime_ms: 8.4,
        one_pct_low_fps: Some(82.0),
    });
    snap.gpu.fan_rpm = Some(1450);
    snap
}

fn longest() -> TelemetrySnapshot {
    let mut snap = usual();
    snap.frames = Some(FrameStats {
        fps: 2_888.0,
        frametime_ms: 288.8,
        one_pct_low_fps: Some(2_888.0),
    });
    snap.gpu.name = "NVIDIA GeForce RTX 4070 Ti SUPER Founders Edition Special".into();
    snap.gpu.temp_c = Some(100.0);
    snap.gpu.usage_pct = Some(100.0);
    snap.gpu.power_w = Some(888.0);
    snap.gpu.clock_mhz = Some(2_888);
    snap.gpu.fan_rpm = Some(8_888);
    snap.gpu.vram_used_mb = Some(88 * 1_024 + 800);
    snap.cpu.name = "AMD Ryzen Threadripper PRO 9995WX 96-Cores with a long name".into();
    snap.cpu.temp_c = Some(108.0);
    snap.cpu.usage_pct = Some(100.0);
    snap.cpu.package_w = Some(388.0);
    snap.cpu.clock_mhz = Some(5_880);
    snap.mem.ram_total_mb = 256 * 1_024;
    snap.mem.ram_used_mb = 188 * 1_024 + 800;
    snap
}

fn readings() -> Vec<(&'static str, Option<TelemetrySnapshot>)> {
    let mut missing = usual();
    missing.frames = None;
    missing.gpu = Default::default();
    missing.cpu = Default::default();
    missing.undervolt_indicator = None;
    missing.active_profile = None;
    vec![
        ("usual", Some(usual())),
        ("missing", Some(missing)),
        ("longest", Some(longest())),
        ("none", None),
    ]
}

/// Every undervolt state, each with the longest other readings.
fn states() -> Vec<(&'static str, Option<TelemetrySnapshot>)> {
    let with = |change: &dyn Fn(&mut TelemetrySnapshot)| {
        let mut snap = longest();
        change(&mut snap);
        Some(snap)
    };
    let capture = |recording, step: &str| CaptureIndicator {
        recording,
        elapsed_s: 5_999,
        total_s: recording.then_some(5_999),
        step: step.into(),
    };
    vec![
        (
            "voltage",
            with(&|s| s.undervolt_indicator = Some(UndervoltIndicator::CappedMv { mv: 1_088 })),
        ),
        (
            "stock",
            with(&|s| s.undervolt_indicator = Some(UndervoltIndicator::Stock)),
        ),
        (
            "unknown",
            with(&|s| {
                s.undervolt_indicator = None;
                s.active_profile = None;
            }),
        ),
        (
            "profile",
            with(&|s| {
                s.undervolt_indicator = Some(UndervoltIndicator::Profile {
                    profile_id: millivolt_shared::ProfileId::new("wwwwwwwwwwwwwwwwww").unwrap(),
                });
            }),
        ),
        (
            "safe mode",
            with(&|s| {
                s.safety = SafetyState::SafeMode {
                    reason: SafeModeReason::Manual,
                    profile: None,
                };
            }),
        ),
        (
            "pending",
            with(&|s| s.safety = SafetyState::AutoApplyPending { seconds_left: 120 }),
        ),
        (
            "recording",
            with(&|s| s.capture = Some(capture(true, "12/14 · run 10/10 · warm-up"))),
        ),
        (
            "ready",
            with(&|s| s.capture = Some(capture(false, "2/4 · run 1/3"))),
        ),
        ("none", None),
    ]
}

/// `apart` is the least space before a memory reading: smaller in the bar, which has separators.
fn check(scene: &Scene, pad: (f32, f32), apart: f32, what: &dyn Fn() -> String) {
    let is_leading_bar_fps = |idx: usize, item: &Item| {
        idx == 0
            && matches!(
                item,
                Item::Text {
                    font: Font::BarFps,
                    ..
                }
            )
    };
    let boxes: Vec<_> = scene.items.iter().map(|i| (i, i.bounds())).collect();
    for (idx, (item, b)) in boxes.iter().enumerate() {
        let min_left = if is_leading_bar_fps(idx, item) {
            4.0
        } else {
            pad.0
        };
        assert!(
            b.left >= min_left - 0.01 && b.right <= scene.width - pad.0 + 0.01,
            "{}: past the side: {item:?} in {}",
            what(),
            scene.width
        );
        assert!(
            b.top >= pad.1 - 0.51 && b.bottom <= scene.height - pad.1 + 0.51,
            "{}: past the top or bottom: {item:?} in {}",
            what(),
            scene.height
        );
        if let Item::Text { text, .. } = item {
            assert!(!text.is_empty() && text != "…", "{}: empty text", what());
        }
    }
    // On the memory line, a reading keeps more space to what comes before it than to its value.
    for (item, b) in &boxes {
        if !matches!(item, Item::Text { text, .. } if text == "RAM" || text == "VRAM") {
            continue;
        }
        let before = boxes
            .iter()
            .filter(|(_, o)| o.right <= b.left && o.top < b.bottom && b.top < o.bottom)
            .map(|(_, o)| o.right)
            .fold(f32::MIN, f32::max);
        let after = boxes
            .iter()
            .filter(|(_, o)| o.left >= b.right && o.top < b.bottom && b.top < o.bottom)
            .map(|(_, o)| o.left)
            .fold(f32::MAX, f32::min);
        assert!(
            b.left - before >= apart - 0.01,
            "{}: {item:?} too close",
            what()
        );
        assert!(after - b.right >= 3.99, "{}: value too close", what());
    }
    for (i, (a, ra)) in boxes.iter().enumerate() {
        for (b, rb) in &boxes[i + 1..] {
            let gap_x = (rb.left - ra.right).max(ra.left - rb.right);
            let gap_y = (rb.top - ra.bottom).max(ra.top - rb.bottom);
            assert!(
                gap_x >= 3.0 || gap_y >= 3.0,
                "{}: too close: {a:?} and {b:?}",
                what()
            );
            if let (
                Item::Text { baseline: base, .. },
                Item::Text {
                    baseline: other, ..
                },
            ) = (a, b)
                && gap_y < 0.0
            {
                assert!(
                    (base - other).abs() < 0.01,
                    "{}: not on one line: {a:?} and {b:?}",
                    what()
                );
            }
        }
    }
}

fn check_card(layout: &OverlayLayout, snaps: &[(&str, Option<TelemetrySnapshot>)], fonts: &Fonts) {
    let build = |snap: Option<&TelemetrySnapshot>| {
        card::build(layout, &build_vertical_view(layout, snap, None), fonts)
    };
    let size = build(None);
    for (name, snap) in snaps {
        let scene = build(snap.as_ref());
        let what = || {
            format!(
                "{name}, {:?}, order {:?}, undervolt {}",
                layout.sections, layout.section_order, layout.show_undervolt_indicator
            )
        };
        assert_eq!(
            (scene.width, scene.height),
            (size.width, size.height),
            "{}: the card changes size with its readings",
            what()
        );
        if scene.items.is_empty() {
            continue;
        }
        check(&scene, (card::PAD, card::PAD), 11.0, &what);
        let top = scene
            .items
            .iter()
            .map(|i| i.bounds().top)
            .fold(f32::MAX, f32::min);
        let bottom = scene
            .items
            .iter()
            .map(|i| i.bounds().bottom)
            .fold(0.0, f32::max);
        let (above, below) = (top, scene.height - bottom);
        assert!(
            (above - below).abs() <= 1.6,
            "{}: {above} above and {below} below",
            what()
        );
    }
}

fn check_bar(layout: &OverlayLayout, snaps: &[(&str, Option<TelemetrySnapshot>)], fonts: &Fonts) {
    let graph = layout.sections.frametime_graph.width_dip as f32;
    let widest = bar::widest(layout, graph, fonts);
    for (name, snap) in snaps {
        let scene = bar::build(
            layout,
            &build_horizontal_view(layout, snap.as_ref(), None),
            graph,
            fonts,
        );
        let what = || format!("bar, {name}, {:?}", layout.sections);
        assert!(
            scene.width <= widest + 0.01,
            "{}: {} is wider than its window, {widest}",
            what(),
            scene.width
        );
        if !scene.items.is_empty() {
            check(&scene, (bar::PAD_X, 6.0), 6.0, &what);
        }
    }
}

fn set_gpu(layout: &mut OverlayLayout, bits: u32) {
    let gpu = &mut layout.sections.gpu;
    gpu.enabled = bits & 1 != 0;
    gpu.show_name = bits & 2 != 0;
    gpu.show_temp = bits & 4 != 0;
    gpu.show_usage = bits & 8 != 0;
    gpu.show_clock = bits & 16 != 0;
    gpu.show_power = bits & 32 != 0;
    gpu.show_fan_rpm = bits & 64 != 0;
}

fn set_cpu(layout: &mut OverlayLayout, bits: u32) {
    let cpu = &mut layout.sections.cpu;
    cpu.enabled = bits & 1 != 0;
    cpu.show_name = bits & 2 != 0;
    cpu.show_temp = bits & 4 != 0;
    cpu.show_usage = bits & 8 != 0;
    cpu.show_clock = bits & 16 != 0;
    cpu.show_power = bits & 32 != 0;
}

#[test]
fn every_choice_of_hardware_readings_fits() {
    let snaps = readings();
    std::thread::scope(|threads| {
        for part in 0..4 {
            let snaps = &snaps;
            threads.spawn(move || {
                for fonts in both_fonts() {
                    for gpu in (0..128u32).filter(|g| g % 4 == part) {
                        for cpu in 0..64 {
                            let mut card = OverlayLayout::classic_compact();
                            let mut bar = OverlayLayout::top_bar();
                            for layout in [&mut card, &mut bar] {
                                set_gpu(layout, gpu);
                                set_cpu(layout, cpu);
                            }
                            check_card(&card, snaps, &fonts);
                            card.sections.usage_bars = true;
                            check_card(&card, snaps, &fonts);
                            check_bar(&bar, snaps, &fonts);
                        }
                    }
                }
            });
        }
    });
}

/// The logo ends the line in every state, so it stays in place when the state changes.
#[test]
fn the_logo_stands_last_in_every_state() {
    let mut card = OverlayLayout::classic_compact();
    card.sections.ram = false;
    let bar = OverlayLayout::top_bar();
    let graph = bar.sections.frametime_graph.width_dip as f32;
    for fonts in both_fonts() {
        for (name, snap) in states() {
            let snap = snap.as_ref();
            for scene in [
                card::build(&card, &build_vertical_view(&card, snap, None), &fonts),
                bar::build(
                    &bar,
                    &build_horizontal_view(&bar, snap, None),
                    graph,
                    &fonts,
                ),
            ] {
                let mark = scene
                    .items
                    .iter()
                    .find(|i| matches!(i, Item::Mark { .. }))
                    .unwrap_or_else(|| panic!("{name}: no logo"))
                    .bounds();
                let after = scene
                    .items
                    .iter()
                    .map(Item::bounds)
                    .find(|b| b.left > mark.left && b.top < mark.bottom && mark.top < b.bottom);
                assert_eq!(after, None, "{name}: something after the logo");
            }
        }
    }
}

/// The renderer moves both to the same whole pixel, so the logo is level with its text at every
/// size.
#[test]
fn the_logo_shares_the_baseline_of_its_text() {
    let (card, bar) = (OverlayLayout::classic_compact(), OverlayLayout::top_bar());
    for fonts in both_fonts() {
        for (name, snap) in states() {
            let snap = snap.as_ref();
            for scene in [
                card::build(&card, &build_vertical_view(&card, snap, None), &fonts),
                bar::build(&bar, &build_horizontal_view(&bar, snap, None), 88.0, &fonts),
            ] {
                for pair in scene.items.windows(2) {
                    if let Item::Mark { baseline: mark, .. } = &pair[1] {
                        let Item::Text { baseline: text, .. } = &pair[0] else {
                            panic!("{name}: no text before the logo");
                        };
                        assert_eq!(mark, text, "{name}");
                    }
                }
            }
        }
    }
}

/// The state that matters most is never shortened, whether it stands before or after the memory.
#[test]
fn safe_mode_is_written_in_full() {
    let card = OverlayLayout::classic_compact();
    let mut reversed = card.clone();
    reversed.section_order.reverse();
    let mut snap = usual();
    snap.safety = SafetyState::SafeMode {
        reason: SafeModeReason::Manual,
        profile: None,
    };
    for fonts in both_fonts() {
        for layout in [&card, &reversed] {
            let vm = build_vertical_view(layout, Some(&snap), None);
            let written = card::build(layout, &vm, &fonts)
                .items
                .iter()
                .any(|i| matches!(i, Item::Text { text, .. } if text == "SAFE MODE"));
            assert!(written, "order {:?}", layout.section_order);
        }
    }
}

/// Everything that shares lines and columns with the memory readings, in every combination.
#[test]
fn every_choice_next_to_memory_fits() {
    // Without a row, its readings make no difference.
    let gpus: Vec<u32> = (0..128).filter(|g| g & 1 != 0 || *g == 0).collect();
    let mut snaps = states();
    let mut short = usual();
    short.undervolt_indicator = Some(UndervoltIndicator::Stock);
    snaps.push(("short", Some(short)));
    std::thread::scope(|threads| {
        for part in gpus.chunks(gpus.len().div_ceil(8)) {
            let snaps = &snaps;
            threads.spawn(move || {
                for fonts in both_fonts() {
                    for &gpu in part {
                        for cpu in (0..64).filter(|c| c & 1 != 0 || *c == 0) {
                            for bits in 0..16u32 {
                                let mut card = OverlayLayout::classic_compact();
                                set_gpu(&mut card, gpu);
                                set_cpu(&mut card, cpu);
                                card.sections.gpu.show_vram = bits & 1 != 0;
                                card.sections.ram = bits & 2 != 0;
                                card.sections.usage_bars = bits & 4 != 0;
                                card.show_undervolt_indicator = bits & 8 != 0;
                                check_card(&card, snaps, &fonts);
                            }
                        }
                    }
                }
            });
        }
    });
}

#[test]
fn every_choice_of_frame_readings_fits() {
    let snaps = readings();
    for fonts in both_fonts() {
        for bits in 0..16 {
            for alone in [false, true] {
                for mut layout in [OverlayLayout::classic_compact(), OverlayLayout::top_bar()] {
                    if alone {
                        set_gpu(&mut layout, 0);
                        set_cpu(&mut layout, 0);
                        layout.sections.gpu.show_vram = false;
                        layout.sections.ram = false;
                        layout.show_undervolt_indicator = false;
                    }
                    layout.sections.fps = bits & 1 != 0;
                    layout.sections.one_pct_low = bits & 2 != 0;
                    layout.sections.frametime_ms = bits & 4 != 0;
                    layout.sections.frametime_graph.enabled = bits & 8 != 0;
                    match layout.orientation {
                        millivolt_shared::OverlayOrientation::Vertical => {
                            check_card(&layout, &snaps, &fonts);
                        }
                        millivolt_shared::OverlayOrientation::Horizontal => {
                            check_bar(&layout, &snaps, &fonts);
                        }
                    }
                }
            }
        }
    }
}

/// Every order of the six groups.
fn orders() -> Vec<Vec<OverlayBlockId>> {
    fn grow(done: &mut Vec<OverlayBlockId>, out: &mut Vec<Vec<OverlayBlockId>>) {
        if done.len() == 6 {
            out.push(done.clone());
            return;
        }
        for block in default_section_order() {
            if !done.contains(&block) {
                done.push(block);
                grow(done, out);
                done.pop();
            }
        }
    }
    let mut out = Vec::new();
    grow(&mut Vec::new(), &mut out);
    out
}

#[test]
fn every_order_and_undervolt_state_fits() {
    let snaps = states();
    let orders = orders();
    assert_eq!(orders.len(), 720);
    std::thread::scope(|threads| {
        for part in orders.chunks(180) {
            let snaps = &snaps;
            threads.spawn(move || {
                for fonts in both_fonts() {
                    for order in part {
                        for bits in 0..8 {
                            let mut card = OverlayLayout::classic_compact();
                            let mut bar = OverlayLayout::top_bar();
                            for layout in [&mut card, &mut bar] {
                                layout.section_order = order.clone();
                                layout.sections.ram = bits & 1 != 0;
                                layout.sections.gpu.show_vram = bits & 2 != 0;
                                layout.show_undervolt_indicator = bits & 4 != 0;
                            }
                            check_card(&card, snaps, &fonts);
                            check_bar(&bar, snaps, &fonts);
                        }
                    }
                }
            });
        }
    });
}

#[test]
fn hardware_columns_line_up() {
    let right_edges = |scene: &Scene, texts: &[&str]| -> Vec<f32> {
        texts
            .iter()
            .map(|t| {
                scene
                    .items
                    .iter()
                    .find(|i| matches!(i, Item::Text { text, .. } if text == t))
                    .map(|i| i.bounds().right)
                    .unwrap_or_else(|| panic!("{t} is missing"))
            })
            .collect()
    };
    let mut snap = usual();
    snap.gpu.temp_c = Some(45.0);
    snap.gpu.usage_pct = Some(53.0);
    snap.gpu.power_w = Some(120.0);
    snap.gpu.clock_mhz = Some(2_722);
    snap.cpu.temp_c = Some(61.0);
    snap.cpu.usage_pct = Some(8.0);
    snap.cpu.package_w = None;
    snap.cpu.clock_mhz = Some(5_220);
    for fonts in both_fonts() {
        let layout = OverlayLayout::classic_compact();
        let scene = card::build(
            &layout,
            &build_vertical_view(&layout, Some(&snap), None),
            &fonts,
        );
        let gpu = right_edges(&scene, &["53%", "45°C", "120W", "2722 MHz"]);
        let cpu = right_edges(&scene, &["8%", "61°C", "n/a", "5.22 GHz"]);
        for (g, c) in gpu.iter().zip(&cpu) {
            assert!((g - c).abs() < 0.01, "{gpu:?} and {cpu:?}");
        }
    }
}

#[test]
fn memory_stands_in_the_columns_above() {
    let right = |scene: &Scene, wanted: &str| {
        scene
            .items
            .iter()
            .find(|i| matches!(i, Item::Text { text, .. } if text == wanted))
            .map(|i| i.bounds().right)
            .unwrap_or_else(|| panic!("{wanted} is missing"))
    };
    let mut layout = OverlayLayout::classic_compact();
    for (fonts, undervolt) in both_fonts()
        .into_iter()
        .zip([true, false])
        .chain(both_fonts().into_iter().zip([false, true]))
    {
        layout.show_undervolt_indicator = undervolt;
        for (vram_gb, ram_gb) in [(7, 9), (12, 21), (30, 188)] {
            for (state, snap) in states() {
                if !["voltage", "stock", "unknown", "pending"].contains(&state) {
                    continue;
                }
                let mut snap = snap.unwrap();
                snap.gpu.usage_pct = Some(90.0);
                snap.gpu.temp_c = Some(55.0);
                snap.gpu.power_w = Some(225.0);
                snap.gpu.vram_used_mb = Some(vram_gb * 1_024);
                snap.mem.ram_used_mb = ram_gb * 1_024;
                let scene = card::build(
                    &layout,
                    &build_vertical_view(&layout, Some(&snap), None),
                    &fonts,
                );
                for (below, above) in [
                    (&*format!("{vram_gb}.0G"), "90%"),
                    ("RAM", "55°C"),
                    (&*format!("{ram_gb}.0G"), "225W"),
                ] {
                    let (b, a) = (right(&scene, below), right(&scene, above));
                    assert!(
                        (a - b).abs() < 0.01,
                        "{state}: {below} at {b}, {above} at {a}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_lone_undervolt_row_is_centred() {
    let mut layout = OverlayLayout::classic_compact();
    layout.sections.fps = false;
    layout.sections.one_pct_low = false;
    layout.sections.frametime_ms = false;
    layout.sections.frametime_graph.enabled = false;
    set_gpu(&mut layout, 0);
    set_cpu(&mut layout, 0);
    layout.sections.gpu.show_vram = false;
    layout.sections.ram = false;
    for fonts in both_fonts() {
        check_card(&layout, &states(), &fonts);
        let scene = card::build(&layout, &build_vertical_view(&layout, None, None), &fonts);
        assert_eq!(scene.height, 29.0);
    }
    layout.show_undervolt_indicator = false;
    let nothing = card::build(
        &layout,
        &build_vertical_view(&layout, None, None),
        &both_fonts()[0],
    );
    assert!(nothing.items.is_empty());
}

#[test]
fn top_bar_puts_usage_before_temperature() {
    let layout = OverlayLayout::top_bar();
    let (_, snap) = states().into_iter().next().unwrap();
    let vm = build_horizontal_view(&layout, snap.as_ref(), None);
    let gpu = vm.gpu.as_ref().unwrap();
    let cpu = vm.cpu.as_ref().unwrap();
    let (gpu_usage, gpu_temp) = (gpu.usage.as_deref().unwrap(), gpu.temp.as_deref().unwrap());
    let (cpu_usage, cpu_temp) = (cpu.usage.as_deref().unwrap(), cpu.temp.as_deref().unwrap());
    let x_of = |scene: &Scene, needle: &str| {
        scene
            .items
            .iter()
            .find_map(|item| match item {
                Item::Text { text, x, .. } if text == needle => Some(*x),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {needle:?} in bar"))
    };
    for fonts in both_fonts() {
        let scene = bar::build(&layout, &vm, 120.0, &fonts);
        assert!(
            x_of(&scene, gpu_usage) < x_of(&scene, gpu_temp),
            "GPU usage ({gpu_usage}) should precede temp ({gpu_temp})"
        );
        assert!(
            x_of(&scene, cpu_usage) < x_of(&scene, cpu_temp),
            "CPU usage ({cpu_usage}) should precede temp ({cpu_temp})"
        );
    }
}

#[test]
fn top_bar_spacing_is_even_across_hardware_and_memory_readings() {
    let layout = OverlayLayout::top_bar();
    let mut snap = usual();
    snap.gpu.usage_pct = Some(33.0);
    snap.gpu.temp_c = Some(59.0);
    snap.gpu.power_w = Some(85.0);
    snap.gpu.vram_used_mb = Some(3_584); // 3.5G
    snap.cpu.usage_pct = Some(17.0);
    snap.cpu.temp_c = Some(53.0);
    snap.cpu.package_w = Some(48.0);
    snap.mem.ram_used_mb = 13_312; // 13.0G
    let vm = build_horizontal_view(&layout, Some(&snap), None);
    let bounds_of = |scene: &Scene, needle: &str| {
        scene
            .items
            .iter()
            .find(|item| matches!(item, Item::Text { text, .. } if text == needle))
            .map(Item::bounds)
            .unwrap_or_else(|| panic!("missing {needle:?} in bar"))
    };
    for fonts in both_fonts() {
        let scene = bar::build(&layout, &vm, 88.0, &fonts);
        let gpu_u = bounds_of(&scene, "33%");
        let gpu_t = bounds_of(&scene, "59°");
        let gpu_w = bounds_of(&scene, "85W");
        let gap_ut = gpu_t.left - gpu_u.right;
        let gap_tw = gpu_w.left - gpu_t.right;
        assert!(
            (gap_ut - gap_tw).abs() < 0.5,
            "GPU gaps should match: {gap_ut} vs {gap_tw}"
        );

        let cpu_u = bounds_of(&scene, "17%");
        let cpu_t = bounds_of(&scene, "53°");
        let cpu_w = bounds_of(&scene, "48W");
        let cpu_ut = cpu_t.left - cpu_u.right;
        let cpu_tw = cpu_w.left - cpu_t.right;
        assert!(
            (cpu_ut - cpu_tw).abs() < 0.5,
            "CPU gaps should match: {cpu_ut} vs {cpu_tw}"
        );

        let vram_l = bounds_of(&scene, "VRAM");
        let vram_v = bounds_of(&scene, "3.5G");
        let ram_l = bounds_of(&scene, "RAM");
        let ram_v = bounds_of(&scene, "13.0G");
        let vram_gap = vram_v.left - vram_l.right;
        let ram_gap = ram_v.left - ram_l.right;
        let pair_gap = ram_l.left - vram_v.right;
        assert!(
            (vram_gap - ram_gap).abs() < 0.5,
            "VRAM and RAM label-value gaps should match: {vram_gap} vs {ram_gap}"
        );
        assert!(
            pair_gap > vram_gap + 4.0,
            "VRAM-to-RAM gap ({pair_gap}) should clearly exceed label-value gap ({vram_gap})"
        );
    }
}

#[test]
fn card_width_follows_enabled_columns_in_both_rows() {
    for fonts in both_fonts() {
        let width = |layout: &OverlayLayout| {
            card::build(layout, &build_vertical_view(layout, None, None), &fonts).width
        };
        let mut layout = OverlayLayout::classic_compact();
        layout.show_undervolt_indicator = false;
        layout.sections.cpu.show_clock = false;
        let four = width(&layout);
        layout.sections.gpu.show_clock = false;
        let three = width(&layout);
        layout.sections.cpu.show_power = false;
        assert_eq!(width(&layout), three);
        layout.sections.gpu.show_power = false;
        let two = width(&layout);
        layout.sections.one_pct_low = false;
        let reduced = width(&layout);
        assert!((190.0..=205.0).contains(&three));
        assert!(four > three && three >= two && two > reduced);
        layout.sections.frametime_graph.width_dip = 300;
        assert_eq!(width(&layout), 300.0 + 2.0 * card::PAD);
    }
}

#[test]
fn top_bar_keeps_reading_edges_and_graph_fixed() {
    let mut layout = OverlayLayout::top_bar();
    layout.show_undervolt_indicator = false;
    layout.sections.gpu.show_fan_rpm = true;
    layout.sections.gpu.show_clock = true;
    layout.sections.cpu.show_clock = true;
    for fonts in both_fonts() {
        let build = |snap: Option<&TelemetrySnapshot>| {
            bar::build(
                &layout,
                &build_horizontal_view(&layout, snap, None),
                88.0,
                &fonts,
            )
        };
        let reference = build(None);
        for (name, snap) in readings() {
            let scene = build(snap.as_ref());
            assert_eq!(reference.items.len(), scene.items.len());
            assert_eq!(reference.width, scene.width, "{name}");
            for (a, b) in reference.items.iter().zip(&scene.items) {
                assert!(
                    (a.bounds().right - b.bounds().right).abs() < 0.01,
                    "{name}: {a:?} moved to {b:?}"
                );
            }
        }
    }
}

#[test]
fn bar_leading_fps_balances_padding_and_shares_baseline() {
    for layout in [OverlayLayout::minimal(), OverlayLayout::top_bar()] {
        for fonts in both_fonts() {
            let mut vm = build_horizontal_view(&layout, Some(&usual()), None);
            let reference = bar::build(&layout, &vm, 88.0, &fonts);
            for fps in ["--", "9", "60", "180", "1000", "9999"] {
                vm.fps_value = Some(fps.into());
                let scene = bar::build(&layout, &vm, 88.0, &fonts);
                let number = scene.items[0].bounds();
                let label = scene.items[1].bounds();
                assert!((number.bottom - label.bottom).abs() < 0.01);
                assert!(number.left >= 4.0);
                if fps == "180" {
                    assert!((number.left - bar::PAD_X).abs() < 0.1);
                }
                assert_eq!(scene.width, reference.width);
                assert_eq!(scene.items[1..], reference.items[1..]);
            }
        }
    }
}

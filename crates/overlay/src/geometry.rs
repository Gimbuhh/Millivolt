//! Pure DIP layout measurement, physical pixel sizing, monitor anchoring, and OLED pixel-shift
//! math.
//!
//! Ensures the HWND is always tightly sized around visible HUD elements (never full-screen) and
//! handles Per-Monitor DPI v2 scaling cleanly.

use millivolt_shared::{BarStyle, OverlayAnchor, OverlayLayout, OverlayOrientation};
use millivolt_win32::monitor::{MonitorDescriptor, ScreenRect};

/// Tight HUD dimensions in device-independent pixels (DIPs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DipSize {
    pub width: f32,
    pub height: f32,
}

/// Computed physical-pixel window placement on a resolved monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub monitor_index: u32,
    pub dip_width: u32,
    pub dip_height: u32,
}

/// Height of the optional hardware-name line above a CPU/GPU row in the vertical card (DIP).
pub const HW_NAME_LINE_DIP: f32 = 13.0;

/// Fixed height (in DIPs) of the horizontal capsule Top Bar (within the 28-36 px design range).
pub const HORIZONTAL_BAR_HEIGHT_DIP: f32 = 32.0;

/// Compute tight DIP bounds for `layout` given the target monitor's available DIP width.
/// `bar_width_dip` is the Top Bar width the renderer measured with the real fonts; without it
/// (before the renderer exists) the width is estimated.
pub fn measure_layout_dip(
    layout: &OverlayLayout,
    available_width_dip: f32,
    bar_width_dip: Option<f32>,
) -> DipSize {
    let pad_x = 12.0f32;

    match layout.orientation {
        OverlayOrientation::Vertical => {
            let s = &layout.sections;
            let has_header = s.fps || s.one_pct_low || s.frametime_ms;
            let mut height = 10.0f32 + 8.0f32; // top + bottom padding
            let mut prev: Option<millivolt_shared::OverlayBlockId> = None;

            for block in layout.effective_section_order() {
                match block {
                    millivolt_shared::OverlayBlockId::FpsHeader => {
                        if !has_header {
                            continue;
                        }
                        if prev.is_some() {
                            height += 8.0;
                        }
                        height += 36.0;
                        prev = Some(block);
                    }
                    millivolt_shared::OverlayBlockId::FrametimeGraph => {
                        if !s.frametime_graph.enabled {
                            continue;
                        }
                        if prev.is_some() {
                            height += 8.0;
                        }
                        height += (s.frametime_graph.height_dip as f32).clamp(20.0, 120.0);
                        prev = Some(block);
                    }
                    millivolt_shared::OverlayBlockId::Gpu => {
                        if !s.gpu.enabled {
                            continue;
                        }
                        if let Some(p) = prev {
                            height += if p == millivolt_shared::OverlayBlockId::Cpu {
                                9.0
                            } else {
                                10.0
                            };
                        }
                        height += 25.0
                            + if s.gpu.show_name {
                                HW_NAME_LINE_DIP
                            } else {
                                0.0
                            };
                        prev = Some(block);
                    }
                    millivolt_shared::OverlayBlockId::Cpu => {
                        if !s.cpu.enabled {
                            continue;
                        }
                        if let Some(p) = prev {
                            height += if p == millivolt_shared::OverlayBlockId::Gpu {
                                9.0
                            } else {
                                10.0
                            };
                        }
                        height += 25.0
                            + if s.cpu.show_name {
                                HW_NAME_LINE_DIP
                            } else {
                                0.0
                            };
                        prev = Some(block);
                    }
                    millivolt_shared::OverlayBlockId::Memory => {
                        if !(s.ram || s.gpu.show_vram) {
                            continue;
                        }
                        if prev.is_some() {
                            height += 8.0 + 22.0;
                        } else {
                            height += 16.0;
                        }
                        prev = Some(block);
                    }
                    millivolt_shared::OverlayBlockId::UndervoltBadge => {
                        if !layout.show_undervolt_indicator {
                            continue;
                        }
                        if prev.is_some() {
                            height += 8.0 + 22.0;
                        } else {
                            height += 18.0;
                        }
                        prev = Some(block);
                    }
                }
            }

            let min_w = if s.frametime_graph.enabled {
                (s.frametime_graph.width_dip as f32 + pad_x * 2.0).max(268.0)
            } else {
                268.0
            };
            let width = min_w.min((available_width_dip - 16.0).max(220.0));
            DipSize {
                width: width.ceil(),
                height: height.max(48.0).ceil(),
            }
        }
        OverlayOrientation::Horizontal => {
            let height = HORIZONTAL_BAR_HEIGHT_DIP;
            let flush = layout.bar_style == BarStyle::CompactFlush;
            let max_w = if flush {
                available_width_dip.max(240.0)
            } else {
                (available_width_dip - (layout.margin_x.abs() as f32 * 2.0)).max(240.0)
            };

            if let Some(measured) = bar_width_dip {
                return DipSize {
                    width: measured.clamp(220.0, max_w).ceil(),
                    height,
                };
            }
            let s = &layout.sections;
            let mut est = 28.0f32; // horizontal bar padding
            let mut groups = 0usize;

            if s.fps || s.frametime_ms || s.frametime_graph.enabled {
                if s.fps {
                    est += 58.0;
                }
                if s.frametime_ms {
                    est += 44.0;
                }
                if s.frametime_graph.enabled {
                    est += 10.0 + s.frametime_graph.width_dip as f32;
                }
                groups += 1;
            }
            if s.cpu.enabled {
                est += if s.cpu.show_clock { 172.0 } else { 126.0 };
                groups += 1;
            }
            if s.gpu.enabled {
                est += if s.gpu.show_clock { 174.0 } else { 126.0 };
                if s.gpu.show_fan_rpm {
                    est += 62.0;
                }
                groups += 1;
            }
            if s.ram || s.gpu.show_vram {
                est += 4.0 + f32::from(u8::from(s.ram) + u8::from(s.gpu.show_vram)) * 68.0;
                groups += 1;
            }
            if layout.show_undervolt_indicator {
                est += 98.0; // headroom for "UV SAFE MODE" while bar hugs actual content width
                groups += 1;
            }
            if groups > 1 {
                est += ((groups - 1) as f32) * 18.0;
            }
            let width = est.clamp(220.0, max_w);
            DipSize {
                width: width.ceil(),
                height,
            }
        }
    }
}

/// Resolve physical-pixel HWND placement from `layout`, target `monitor`, `target_rect`, and `dpi`.
pub fn compute_window_placement(
    layout: &OverlayLayout,
    monitor: MonitorDescriptor,
    target_rect: ScreenRect,
    dpi_override: Option<u32>,
    bar_width_dip: Option<f32>,
) -> WindowPlacement {
    let dpi = dpi_override.unwrap_or(monitor.dpi).max(96);
    let total_scale = (dpi as f32 / 96.0) * layout.scale.clamp(0.75, 2.0);
    let avail_w_dip = (target_rect.width().max(320) as f32) / total_scale;

    let dip = measure_layout_dip(layout, avail_w_dip, bar_width_dip);
    let phys_w = ((dip.width * total_scale).ceil() as u32)
        .max(120)
        .min(target_rect.width().max(120) as u32);
    let phys_h = ((dip.height * total_scale).ceil() as u32)
        .max(24)
        .min(target_rect.height().max(24) as u32);

    let flush_bar = layout.orientation == OverlayOrientation::Horizontal
        && layout.bar_style == BarStyle::CompactFlush;
    let margin_x = if flush_bar {
        0
    } else {
        (layout.margin_x as f32 * total_scale).round() as i32
    };
    let margin_y = if flush_bar {
        0
    } else {
        (layout.margin_y as f32 * total_scale).round() as i32
    };

    let max_x = target_rect.right - phys_w as i32;
    let max_y = target_rect.bottom - phys_h as i32;

    let raw_x = match layout.anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::BottomLeft => target_rect.left + margin_x,
        OverlayAnchor::TopCenter | OverlayAnchor::BottomCenter => {
            target_rect.left + (target_rect.width() - phys_w as i32) / 2
        }
        OverlayAnchor::TopRight | OverlayAnchor::BottomRight => {
            target_rect.right - phys_w as i32 - margin_x
        }
    };

    let raw_y = match layout.anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::TopCenter | OverlayAnchor::TopRight => {
            target_rect.top + margin_y
        }
        OverlayAnchor::BottomLeft | OverlayAnchor::BottomCenter | OverlayAnchor::BottomRight => {
            target_rect.bottom - phys_h as i32 - margin_y
        }
    };

    let x = raw_x.clamp(target_rect.left, max_x.max(target_rect.left));
    let y = raw_y.clamp(target_rect.top, max_y.max(target_rect.top));

    WindowPlacement {
        x,
        y,
        width: phys_w,
        height: phys_h,
        dpi,
        monitor_index: monitor.index,
        dip_width: dip.width as u32,
        dip_height: dip.height as u32,
    }
}

/// Bounded OLED anti-burn-in pixel shift in DIPs (+/- 2 DIPs cycling every 60 seconds).
pub fn oled_pixel_shift_offset(enabled: bool, elapsed_secs: u64) -> (f32, f32) {
    if !enabled {
        return (0.0, 0.0);
    }
    const PATTERN: &[(f32, f32)] = &[
        (0.0, 0.0),
        (1.0, 0.0),
        (2.0, 1.0),
        (1.0, 2.0),
        (0.0, 1.0),
        (-1.0, 1.0),
        (-2.0, 0.0),
        (-1.0, -1.0),
    ];
    let step = ((elapsed_secs / 60) as usize) % PATTERN.len();
    PATTERN[step]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_profile_row_has_its_own_space() {
        let mut layout = OverlayLayout::classic_compact();
        let height = |l: &OverlayLayout| measure_layout_dip(l, 1920., None).height;
        let full = height(&layout);
        layout.show_undervolt_indicator = false;
        assert_eq!(full - height(&layout), 30.);
    }

    fn primary_1440p() -> MonitorDescriptor {
        MonitorDescriptor {
            index: 0,
            is_primary: true,
            monitor_rect: ScreenRect {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 1440,
            },
            work_rect: ScreenRect {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 1392,
            },
            dpi: 96,
        }
    }

    #[test]
    fn top_bar_height_stays_tightly_bounded_and_centered() {
        let mon = primary_1440p();
        let layout = OverlayLayout::top_bar();
        let placed = compute_window_placement(&layout, mon, mon.monitor_rect, None, None);

        assert_eq!(placed.height, 32);
        assert!(placed.width < 2560); // never full-screen in Auto mode
        assert_eq!(placed.x, (2560 - placed.width as i32) / 2); // horizontally centered
        assert_eq!(placed.y, 6);
    }

    #[test]
    fn high_dpi_scales_physical_bounds_proportionally() {
        let mon = primary_1440p();
        let layout = OverlayLayout::classic_compact();
        let p96 = compute_window_placement(&layout, mon, mon.monitor_rect, Some(96), None);
        let p144 = compute_window_placement(&layout, mon, mon.monitor_rect, Some(144), None);

        assert_eq!(p144.dpi, 144);
        assert!(p144.width > p96.width);
        assert!(p144.height > p96.height);
        // 144 / 96 = 1.5x
        assert!((p144.height as f32 / p96.height as f32 - 1.5).abs() < 0.05);
    }

    #[test]
    fn oled_shift_is_zero_when_disabled_and_bounded_when_enabled() {
        assert_eq!(oled_pixel_shift_offset(false, 120), (0.0, 0.0));
        for min in 0..16 {
            let (dx, dy) = oled_pixel_shift_offset(true, min * 60);
            assert!(dx.abs() <= 2.0 && dy.abs() <= 2.0);
        }
    }
}

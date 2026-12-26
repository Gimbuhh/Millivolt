//! Pure DIP layout measurement, physical pixel sizing, monitor anchoring, and OLED pixel-shift
//! math.
//!
//! Ensures the HWND is always tightly sized around visible HUD elements (never full-screen) and
//! handles Per-Monitor DPI v2 scaling cleanly.

use millivolt_shared::{BarStyle, OverlayAnchor, OverlayLayout, OverlayOrientation};
use millivolt_win32::monitor::{MonitorDescriptor, ScreenRect};

use crate::format::build_vertical_view;
use crate::renderer::Canvas;
use crate::scene::Fonts;
use crate::{bar, card};

/// Tight HUD dimensions in device-independent pixels (DIPs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DipSize {
    pub width: f32,
    pub height: f32,
}

/// How large the HUD is on a display of a given width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HudSize {
    /// Before `fit` is applied.
    pub width: f32,
    pub height: f32,
    /// Below 1 only when the HUD is wider than its display or the game's window; then all of it
    /// is drawn smaller.
    pub fit: f32,
    /// Graph width of the top bar, which gives way before the whole bar shrinks.
    pub bar_graph_width: f32,
}

/// Computed physical-pixel window placement on a resolved monitor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub monitor_index: u32,
    /// The area the window has to stay inside: the display, or the inside of the game's window.
    pub bounds: ScreenRect,
    /// How much smaller than its set size the content is drawn to fit there. 1 if it fits.
    pub fit: f32,
    /// DPI of the content: `dpi`, times the layout's size, times the shrink to fit.
    pub content_dpi: f32,
    pub bar_graph_width: f32,
}

impl WindowPlacement {
    pub fn canvas(&self) -> Canvas {
        Canvas {
            width_px: self.width,
            height_px: self.height,
            dpi: self.content_dpi,
            bar_graph_width: self.bar_graph_width,
        }
    }

    /// Whether there is too little room to show anything that can be read.
    pub fn too_small(&self) -> bool {
        self.fit < SMALLEST_FIT
    }

    /// The same window moved by a burn-in shift (DIP), still inside its area.
    pub fn shifted(self, (dx, dy): (f32, f32)) -> Self {
        let px = |v: f32| (v * self.content_dpi / 96.0).round() as i32;
        let max_x = self.bounds.right - self.width as i32;
        let max_y = self.bounds.bottom - self.height as i32;
        Self {
            x: (self.x + px(dx)).clamp(self.bounds.left, max_x.max(self.bounds.left)),
            y: (self.y + px(dy)).clamp(self.bounds.top, max_y.max(self.bounds.top)),
            ..self
        }
    }
}

/// The overlay hides rather than being drawn smaller than this part of its size.
const SMALLEST_FIT: f32 = 0.5;

/// A bar attached to the edge of its area. It stays there, so its content shifts inside it.
pub fn is_attached_bar(layout: &OverlayLayout) -> bool {
    layout.orientation == OverlayOrientation::Horizontal
        && layout.bar_style == BarStyle::CompactFlush
}

/// Size of `layout`, measured with the fonts it is drawn in. It depends on the layout and the
/// display only, so the window never resizes while readings change.
pub fn measure_hud(layout: &OverlayLayout, available_width_dip: f32, fonts: &Fonts) -> HudSize {
    let graph = &layout.sections.frametime_graph;
    match layout.orientation {
        OverlayOrientation::Vertical => {
            let scene = card::build(layout, &build_vertical_view(layout, None, None), fonts);
            // A layout that shows nothing still has a (transparent) window.
            let width = scene.width.max(16.0);
            HudSize {
                width,
                height: scene.height.max(16.0),
                fit: (available_width_dip / width).min(1.0),
                bar_graph_width: 0.0,
            }
        }
        OverlayOrientation::Horizontal => {
            let room = if is_attached_bar(layout) {
                available_width_dip
            } else {
                available_width_dip - layout.margin_x.abs() as f32 * 2.0
            }
            .max(1.0);
            let full = graph.width_dip as f32;
            // Half a DIP on each side for the outline.
            let needed = (bar::widest(layout, full, fonts) + 1.0).ceil().max(16.0);
            let spare = if graph.enabled {
                (full - bar::MIN_GRAPH).max(0.0)
            } else {
                0.0
            };
            let given = (needed - room).clamp(0.0, spare).ceil().min(spare);
            let width = needed - given;
            HudSize {
                width,
                height: bar::HEIGHT,
                fit: (room / width).min(1.0),
                bar_graph_width: full - given,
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
    fonts: &Fonts,
) -> WindowPlacement {
    let dpi = dpi_override.unwrap_or(monitor.dpi).max(96);
    let total_scale = (dpi as f32 / 96.0) * layout.scale.clamp(0.75, 2.0);
    let avail_w_dip = (target_rect.width().max(1) as f32) / total_scale;
    let avail_h_dip = (target_rect.height().max(1) as f32) / total_scale;

    let size = measure_hud(layout, avail_w_dip, fonts);
    let fit = size.fit.min(avail_h_dip / size.height);
    let content_scale = total_scale * fit;
    let phys_w = ((size.width * content_scale).ceil() as u32)
        .max(16)
        .min(target_rect.width().max(16) as u32);
    let phys_h = ((size.height * content_scale).ceil() as u32)
        .max(16)
        .min(target_rect.height().max(16) as u32);

    let (margin_x, margin_y) = if is_attached_bar(layout) {
        (0, 0)
    } else {
        (
            (layout.margin_x as f32 * total_scale).round() as i32,
            (layout.margin_y as f32 * total_scale).round() as i32,
        )
    };

    let x = match layout.anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::BottomLeft => target_rect.left + margin_x,
        OverlayAnchor::TopCenter | OverlayAnchor::BottomCenter => {
            target_rect.left + (target_rect.width() - phys_w as i32) / 2
        }
        OverlayAnchor::TopRight | OverlayAnchor::BottomRight => {
            target_rect.right - phys_w as i32 - margin_x
        }
    };
    let y = match layout.anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::TopCenter | OverlayAnchor::TopRight => {
            target_rect.top + margin_y
        }
        OverlayAnchor::BottomLeft | OverlayAnchor::BottomCenter | OverlayAnchor::BottomRight => {
            target_rect.bottom - phys_h as i32 - margin_y
        }
    };

    WindowPlacement {
        x,
        y,
        width: phys_w,
        height: phys_h,
        dpi,
        monitor_index: monitor.index,
        bounds: target_rect,
        fit,
        content_dpi: content_scale * 96.0,
        bar_graph_width: size.bar_graph_width,
    }
    // Keeps it inside its area.
    .shifted((0.0, 0.0))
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

    fn placed(layout: &OverlayLayout, dpi: u32) -> WindowPlacement {
        let mon = primary_1440p();
        let fonts = Fonts::new().unwrap();
        compute_window_placement(layout, mon, mon.monitor_rect, Some(dpi), &fonts)
    }

    #[test]
    fn classic_compact_is_as_small_as_planned() {
        let p = placed(&OverlayLayout::classic_compact(), 96);
        assert_eq!((p.width, p.height), (242, 115));
        assert_eq!((p.x, p.y), (6, 6));
    }

    #[test]
    fn top_bar_height_stays_tightly_bounded_and_centered() {
        let p = placed(&OverlayLayout::top_bar(), 96);
        assert_eq!(p.height, 32);
        assert!(p.width < 2560); // never full-screen
        assert_eq!(p.x, (2560 - p.width as i32) / 2);
        assert_eq!(p.y, 6);
    }

    #[test]
    fn high_dpi_scales_physical_bounds_proportionally() {
        let layout = OverlayLayout::classic_compact();
        let p96 = placed(&layout, 96);
        let p144 = placed(&layout, 144);
        assert_eq!(p144.dpi, 144);
        assert_eq!((p144.width, p144.height), (363, 173));
        assert!(p144.width > p96.width);
    }

    #[test]
    fn a_bar_wider_than_the_display_shrinks_instead_of_being_cut_off() {
        let fonts = Fonts::new().unwrap();
        let mut layout = OverlayLayout::top_bar();
        layout.sections.gpu.show_clock = true;
        layout.sections.gpu.show_fan_rpm = true;
        layout.sections.cpu.show_clock = true;
        let full = measure_hud(&layout, 4_000.0, &fonts);
        assert_eq!((full.fit, full.bar_graph_width), (1.0, 88.0));

        // A little too wide: only the graph gives way.
        let near = measure_hud(&layout, full.width - 8.0, &fonts);
        assert_eq!(near.fit, 1.0);
        assert!(near.bar_graph_width < 88.0 && near.bar_graph_width >= bar::MIN_GRAPH);

        // Much too wide: the graph is at its minimum and everything is drawn smaller.
        let narrow = measure_hud(&layout, 500.0, &fonts);
        assert_eq!(narrow.bar_graph_width, bar::MIN_GRAPH);
        assert!(narrow.fit < 1.0);
        assert!(narrow.width * narrow.fit <= 500.0 - 12.0 + 0.01);
    }

    #[test]
    fn burn_in_shift_moves_the_whole_window_and_stays_on_the_display() {
        for scale in [1.0, 1.75] {
            for margin in [0, 6, 120] {
                for anchor in [
                    OverlayAnchor::TopLeft,
                    OverlayAnchor::TopCenter,
                    OverlayAnchor::TopRight,
                    OverlayAnchor::BottomLeft,
                    OverlayAnchor::BottomCenter,
                    OverlayAnchor::BottomRight,
                ] {
                    let mut layout = OverlayLayout::classic_compact();
                    (layout.margin_x, layout.margin_y) = (margin, margin);
                    (layout.anchor, layout.scale) = (anchor, scale);
                    let base = placed(&layout, 96);
                    let mut places = std::collections::HashSet::new();
                    for minute in 0..8 {
                        let p = base.shifted(oled_pixel_shift_offset(true, minute * 60));
                        assert_eq!((p.width, p.height), (base.width, base.height));
                        assert!(p.x >= 0 && p.x + p.width as i32 <= 2560);
                        assert!(p.y >= 0 && p.y + p.height as i32 <= 1440);
                        places.insert((p.x, p.y));
                    }
                    assert!(places.len() >= 4, "{anchor:?} at {margin} px");
                }
            }
        }
    }

    #[test]
    fn in_a_window_the_overlay_sits_in_its_corner_and_shrinks_only_when_it_must() {
        let fonts = Fonts::new().unwrap();
        let mon = primary_1440p();
        let place = |layout: &OverlayLayout, left, top, width, height| {
            let area = ScreenRect {
                left,
                top,
                right: left + width,
                bottom: top + height,
            };
            let p = compute_window_placement(layout, mon, area, None, &fonts);
            assert!(p.x >= area.left && p.x + p.width as i32 <= area.right.max(area.left + 16));
            assert!(p.y >= area.top && p.y + p.height as i32 <= area.bottom.max(area.top + 16));
            p
        };
        let mut card = OverlayLayout::classic_compact();
        let p = place(&card, 300, 200, 1280, 720);
        assert_eq!((p.x, p.y, p.width, p.height), (306, 206, 242, 115));
        assert_eq!((p.fit, p.too_small()), (1.0, false));
        card.anchor = OverlayAnchor::BottomRight;
        let p = place(&card, 300, 200, 1280, 720);
        assert_eq!((p.x, p.y), (1580 - 242 - 6, 920 - 115 - 6));

        // Too narrow or too low: smaller at first, then not shown.
        let narrow = place(&card, 300, 200, 200, 720);
        assert!(narrow.fit < 1.0 && !narrow.too_small());
        let low = place(&card, 300, 200, 1280, 90);
        assert!(low.fit < 1.0 && !low.too_small());
        assert!(place(&card, 300, 200, 1280, 50).too_small());
        assert!(place(&card, 300, 200, 100, 720).too_small());
        assert!(place(&card, 300, 200, 0, 0).too_small());
        assert!(place(&OverlayLayout::top_bar(), 300, 200, 60, 720).too_small());
        assert!(!place(&OverlayLayout::top_bar(), 300, 200, 800, 600).too_small());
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

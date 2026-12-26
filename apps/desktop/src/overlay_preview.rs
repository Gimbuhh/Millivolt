//! Live HUD preview for the Overlay page. The HUD is painted by the overlay's own renderer into
//! an off-screen bitmap, so it always matches what `millivolt-overlay.exe` shows for the current
//! layout and telemetry. Also the mock game scene it sits on.

use std::sync::Arc;

use gpui::{App, Bounds, Canvas, PathBuilder, Pixels, RenderImage, Window, canvas, point};
use millivolt_overlay::renderer::OffscreenHud;
use millivolt_shared::{
    AppTheme, BarStyle, FrameRingBuffer, OverlayLayout, OverlayOrientation, TelemetrySnapshot,
};
use tracing::warn;

use crate::theme::c;

/// Room the page leaves for its content: sidebar and page padding.
const PAGE_CHROME_WIDTH: f32 = crate::sidebar::SIDEBAR_WIDTH + 56.0;
/// Widest the page content gets (see `MainView::render`).
const PAGE_MAX_WIDTH: f32 = 760.0;
/// Width of the controls column beside the preview screen, and the gap before it.
pub const PREVIEW_SIDE_WIDTH: f32 = 200.0;
pub const PREVIEW_GAP: f32 = 16.0;
/// Smallest preview screen width (the window's minimum width leaves about 440).
const PREVIEW_MIN_WIDTH: f32 = 320.0;
/// Room the HUD keeps from the screen's edges when a wide Top Bar is shrunk to fit.
const HUD_FIT_MARGIN: f32 = 16.0;

/// Size of the 16:9 preview screen for a window width (logical pixels).
pub fn preview_screen_size(viewport_width: f32) -> (f32, f32) {
    let content = (viewport_width - PAGE_CHROME_WIDTH).min(PAGE_MAX_WIDTH);
    let width = (content - PREVIEW_SIDE_WIDTH - PREVIEW_GAP).max(PREVIEW_MIN_WIDTH);
    (width, width * 9.0 / 16.0)
}
/// Monitor width (DIP) the preview is laid out for; only matters for very wide Top Bars.
const PREVIEW_MONITOR_WIDTH_DIP: f32 = 2560.0;

/// Off-screen renderer plus the last image it produced. Exists only while the Overlay page is
/// open (it holds a D3D device).
#[derive(Default)]
pub struct HudPreview {
    renderer: Option<OffscreenHud>,
    image: Option<Arc<RenderImage>>,
    /// Displayed size in logical pixels.
    size: (f32, f32),
    /// Preview logical pixels per unscaled layout margin DIP (`preview_ratio * layout.scale`).
    margin_scale: f32,
    dirty: bool,
    consecutive_failures: u8,
}

const MAX_PREVIEW_FAILURES: u8 = 5;

impl HudPreview {
    /// Something the preview shows changed; it is re-rendered before the next frame.
    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Whether the next [`Self::prepare`] call will actually re-render the preview bitmap.
    pub fn needs_render(&self) -> bool {
        self.consecutive_failures < MAX_PREVIEW_FAILURES && (self.dirty || self.image.is_none())
    }

    /// Re-render if anything changed since the last frame.
    pub fn prepare(
        &mut self,
        layout: &OverlayLayout,
        theme: AppTheme,
        snapshot: Option<&TelemetrySnapshot>,
        frames: &FrameRingBuffer,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.needs_render() {
            return;
        }
        self.dirty = false;
        let mut themed_layout = layout.clone();
        themed_layout.theme = theme;
        let layout = &themed_layout;
        let renderer = match self.renderer.as_mut() {
            Some(r) => r,
            None => match OffscreenHud::new() {
                Ok(r) => self.renderer.insert(r),
                Err(err) => {
                    warn!(error = %err, "overlay preview renderer unavailable");
                    self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                    return;
                }
            },
        };
        let scale = window.scale_factor();
        let (screen_w, screen_h) = preview_screen_size(f32::from(window.viewport_size().width));
        let room = (screen_w - HUD_FIT_MARGIN, screen_h - HUD_FIT_MARGIN);
        // Scale the preview proportionally to the miniature 16:9 mock monitor so Classic Compact
        // sits realistically in the corner instead of filling half the preview, while still
        // reflecting the user's Scale slider cleanly. Measure first so we render only once.
        let base_preview_scale = match layout.orientation {
            OverlayOrientation::Vertical => (screen_w / 780.0).clamp(0.56, 0.72),
            OverlayOrientation::Horizontal => 1.0,
        };
        let dip = renderer.measure_dip(layout, PREVIEW_MONITOR_WIDTH_DIP);
        let desired = (
            dip.width * base_preview_scale,
            dip.height * base_preview_scale,
        );
        let preview_ratio = base_preview_scale * fit_scale(desired, room);
        let margin_scale = preview_ratio * layout.scale.clamp(0.75, 2.0);
        let hud = renderer.render(
            layout,
            snapshot,
            frames,
            preview_ratio * scale,
            PREVIEW_MONITOR_WIDTH_DIP,
        );
        let hud = match hud {
            Ok(hud) => {
                self.consecutive_failures = 0;
                hud
            }
            Err(err) => {
                warn!(error = %err, "overlay preview render failed; dropping renderer for retry");
                self.renderer = None;
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                return;
            }
        };
        let Some(buffer) = image::RgbaImage::from_raw(hud.width, hud.height, hud.bgra) else {
            return;
        };
        let next = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.size = (hud.width as f32 / scale, hud.height as f32 / scale);
        self.margin_scale = margin_scale;
        // Every frame is a new atlas entry; release the previous one.
        if let Some(old) = self.image.replace(next) {
            cx.drop_image(old, Some(window));
        }
    }

    /// The current image and its logical size, once one has been rendered.
    pub fn image(&self) -> Option<(Arc<RenderImage>, f32, f32)> {
        self.image
            .clone()
            .map(|img| (img, self.size.0, self.size.1))
    }

    /// Preview logical pixels per unscaled layout margin DIP for the last rendered image.
    pub fn margin_scale(&self) -> f32 {
        self.margin_scale
    }

    /// Free the renderer and image (leaving the Overlay page).
    pub fn release(&mut self, cx: &mut App) {
        if let Some(old) = self.image.take() {
            cx.drop_image(old, None);
        }
        self.renderer = None;
        self.margin_scale = 0.0;
        self.dirty = false;
        self.consecutive_failures = 0;
    }
}

/// Path through points given as fractions of `bounds` (x, y in 0..=1).
fn fractional_path(
    mut builder: PathBuilder,
    bounds: Bounds<Pixels>,
    shape: &[(f32, f32)],
    close: bool,
) -> PathBuilder {
    for (i, (fx, fy)) in shape.iter().enumerate() {
        let p = point(
            bounds.origin.x + bounds.size.width * *fx,
            bounds.origin.y + bounds.size.height * *fy,
        );
        if i == 0 {
            builder.move_to(p);
        } else {
            builder.line_to(p);
        }
    }
    if close {
        builder.close();
    }
    builder
}

/// A light sky and a dark tree line for checking contrast at either edge.
pub fn mountains() -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut facet = |color, shape: &[(f32, f32)]| {
                if let Ok(path) = fractional_path(PathBuilder::fill(), bounds, shape, true).build()
                {
                    window.paint_path(path, c(color));
                }
            };
            facet(
                0x879FB5,
                &[
                    (0., 0.46),
                    (0.14, 0.31),
                    (0.33, 0.59),
                    (0.48, 0.44),
                    (0.57, 0.58),
                    (0.72, 0.40),
                    (0.83, 0.61),
                    (1., 0.41),
                    (1., 1.),
                    (0., 1.),
                ],
            );
            // Snow, sunlit east faces and shadowed gullies.
            for (x, y, w) in [(0.96, 0.40, 0.23), (0.51, 0.47, 0.20), (0.73, 0.24, 0.31)] {
                let mut face = |color, points: &[(f32, f32)]| {
                    let vertices = points
                        .iter()
                        .map(|(u, v)| (x + u * w, y + v * (1. - y)))
                        .collect::<Vec<_>>();
                    facet(color, &vertices);
                };
                face(
                    0x415B79,
                    &[
                        (-1., 1.),
                        (-0.88, 0.63),
                        (-0.46, 0.36),
                        (-0.25, 0.14),
                        (-0.15, 0.13),
                        (0., 0.),
                        (0.42, 0.37),
                        (1., 1.),
                    ],
                );
                face(
                    0x263F5F,
                    &[
                        (-0.95, 1.),
                        (-0.32, 0.38),
                        (-0.51, 0.68),
                        (-0.12, 0.32),
                        (0., 0.06),
                        (-0.22, 1.),
                    ],
                );
                face(
                    0xA1B8CE,
                    &[
                        (0., 0.),
                        (0.27, 0.24),
                        (0.38, 0.28),
                        (0.54, 0.5),
                        (1., 0.87),
                        (1., 1.),
                        (-0.13, 1.),
                    ],
                );
                face(
                    0x708DAA,
                    &[
                        (0., 0.),
                        (0.19, 0.43),
                        (0.33, 0.53),
                        (0.28, 0.66),
                        (0.4, 1.),
                        (-0.02, 1.),
                        (0.09, 0.49),
                        (-0.06, 0.77),
                    ],
                );
                face(
                    0xC2D3E1,
                    &[
                        (-0.69, 0.51),
                        (-0.46, 0.36),
                        (-0.25, 0.14),
                        (-0.15, 0.13),
                        (0., 0.),
                        (-0.13, 0.42),
                        (-0.1, 0.19),
                        (-0.36, 0.5),
                        (-0.23, 0.22),
                    ],
                );
                face(
                    0xFFF6DE,
                    &[
                        (0., 0.),
                        (0.27, 0.24),
                        (0.38, 0.28),
                        (0.54, 0.5),
                        (0.27, 0.32),
                        (0.34, 0.54),
                        (0.08, 0.14),
                        (0.11, 0.33),
                    ],
                );
                face(
                    0xEDF3F5,
                    &[(0., 0.), (-0.14, 0.24), (-0.11, 0.13), (-0.25, 0.16)],
                );
            }
            for (layer, color) in [0x395572, 0x203C56, 0x142C44].into_iter().enumerate() {
                let mut ridge = vec![(0., 1.)];
                for i in 0..=180 {
                    let x = i as f32 / 180.;
                    let z = layer as f32;
                    let y = 0.56 + 0.13 * z + x * 0.25 + 0.07 * (7. * x + z).sin();
                    let tree = 0.016 + 0.035 * ((i * 37 + layer * 11) % 23) as f32 / 23.;
                    ridge.extend([(x, y), (x + 0.0027, y - tree)]);
                }
                ridge.push((1., 1.));
                facet(color, &ridge);
            }
        },
    )
}

/// Scale (at most 1) that fits a HUD of `size` into `room`, both in logical pixels.
fn fit_scale(size: (f32, f32), room: (f32, f32)) -> f32 {
    let w = if size.0 > 0.0 { room.0 / size.0 } else { 1.0 };
    let h = if size.1 > 0.0 { room.1 / size.1 } else { 1.0 };
    w.min(h).min(1.0)
}

/// Logical `(x, y)` edge margins for the HUD inside the preview screen, proportional to the
/// rendered preview HUD so `0 px` sits flush against the edge and larger values stay inside bounds.
pub fn preview_margins(
    layout: &OverlayLayout,
    screen: (f32, f32),
    hud: (f32, f32),
    margin_scale: f32,
) -> (f32, f32) {
    let flush = layout.orientation == OverlayOrientation::Horizontal
        && layout.bar_style == BarStyle::CompactFlush;
    if flush || margin_scale <= 0.0 {
        return (0.0, 0.0);
    }
    let max_x = (screen.0 - hud.0).max(0.0);
    let max_y = (screen.1 - hud.1).max(0.0);
    let mx = (layout.margin_x.max(0) as f32 * margin_scale).clamp(0.0, max_x);
    let my = (layout.margin_y.max(0) as f32 * margin_scale).clamp(0.0, max_y);
    (mx, my)
}

#[cfg(test)]
mod tests {
    use super::{PREVIEW_MIN_WIDTH, fit_scale, preview_margins, preview_screen_size};
    use millivolt_shared::{BarStyle, OverlayLayout};

    #[test]
    fn the_preview_screen_is_16_by_9_and_leaves_room_for_the_side_column() {
        // Widest page: 760 - 200 side - 16 gap.
        let (w, h) = preview_screen_size(1600.0);
        assert_eq!(w, 544.0);
        assert!((w / h - 16.0 / 9.0).abs() < 1e-4);
        // Minimum window width (900).
        let (w, _) = preview_screen_size(900.0);
        assert_eq!(w, 900.0 - 240.0 - 216.0);
        assert_eq!(preview_screen_size(300.0).0, PREVIEW_MIN_WIDTH);
    }

    #[test]
    fn a_hud_is_shrunk_only_when_it_does_not_fit() {
        assert_eq!(fit_scale((260.0, 190.0), (528.0, 290.0)), 1.0);
        assert_eq!(fit_scale((1056.0, 32.0), (528.0, 290.0)), 0.5);
        assert_eq!(fit_scale((260.0, 580.0), (528.0, 290.0)), 0.5);
    }

    #[test]
    fn preview_margins_match_hud_scale_and_honor_zero_and_flush() {
        let mut classic = OverlayLayout::classic_compact();
        classic.margin_x = 0;
        classic.margin_y = 0;
        assert_eq!(
            preview_margins(&classic, (544.0, 306.0), (187.0, 140.0), 0.7),
            (0.0, 0.0)
        );

        classic.margin_x = 8;
        classic.margin_y = 8;
        let (mx, my) = preview_margins(&classic, (544.0, 306.0), (187.0, 140.0), 0.7);
        assert!((mx - 5.6).abs() < 1e-4 && (my - 5.6).abs() < 1e-4);

        let mut flush = OverlayLayout::top_bar();
        flush.bar_style = BarStyle::CompactFlush;
        assert_eq!(
            preview_margins(&flush, (544.0, 306.0), (420.0, 28.0), 0.8),
            (0.0, 0.0)
        );
    }
}

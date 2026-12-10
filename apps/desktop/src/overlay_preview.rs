//! Live HUD preview for the Overlay page. The HUD is painted by the overlay's own renderer into
//! an off-screen bitmap, so it always matches what `millivolt-overlay.exe` shows for the current
//! layout and telemetry. Also the mock game scene it sits on.

use std::sync::Arc;

use gpui::{App, Bounds, Canvas, PathBuilder, Pixels, RenderImage, Window, canvas, point};
use millivolt_overlay::renderer::OffscreenHud;
use millivolt_shared::{FrameRingBuffer, OverlayLayout, TelemetrySnapshot};
use tracing::warn;

use crate::theme::c;

/// Room the page leaves for the preview screen: sidebar, page padding and the HUD margin.
const PAGE_CHROME_WIDTH: f32 = 184.0 + 56.0 + 16.0;
/// Widest the page content gets (see `MainView::render`).
const PAGE_MAX_WIDTH: f32 = 760.0;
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
    dirty: bool,
    failed: bool,
}

impl HudPreview {
    /// Something the preview shows changed; it is re-rendered before the next frame.
    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Re-render if anything changed since the last frame.
    pub fn prepare(
        &mut self,
        layout: &OverlayLayout,
        snapshot: Option<&TelemetrySnapshot>,
        frames: &FrameRingBuffer,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.failed || (!self.dirty && self.image.is_some()) {
            return;
        }
        self.dirty = false;
        let renderer = match self.renderer.as_mut() {
            Some(r) => r,
            None => match OffscreenHud::new() {
                Ok(r) => self.renderer.insert(r),
                Err(err) => {
                    warn!(error = %err, "overlay preview renderer unavailable");
                    self.failed = true;
                    return;
                }
            },
        };
        let scale = window.scale_factor();
        // True size, like in a game; a Top Bar wider than the preview screen is shrunk to fit.
        let room = (f32::from(window.viewport_size().width) - PAGE_CHROME_WIDTH)
            .clamp(120.0, PAGE_MAX_WIDTH - 16.0);
        let mut render = |size: f32| {
            renderer.render(
                layout,
                snapshot,
                frames,
                size * scale,
                PREVIEW_MONITOR_WIDTH_DIP,
            )
        };
        let hud = render(1.0).and_then(|hud| {
            let width = hud.width as f32 / scale;
            if width > room {
                render(room / width)
            } else {
                Ok(hud)
            }
        });
        let hud = match hud {
            Ok(hud) => hud,
            Err(err) => {
                warn!(error = %err, "overlay preview render failed");
                self.failed = true;
                return;
            }
        };
        let Some(buffer) = image::RgbaImage::from_raw(hud.width, hud.height, hud.bgra) else {
            return;
        };
        let next = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.size = (hud.width as f32 / scale, hud.height as f32 / scale);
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

    /// Free the renderer and image (leaving the Overlay page).
    pub fn release(&mut self, cx: &mut App) {
        if let Some(old) = self.image.take() {
            cx.drop_image(old, None);
        }
        self.renderer = None;
        self.dirty = false;
        self.failed = false;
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

/// Silhouette of two mountain ridges for the mock game scene.
pub fn mountains() -> Canvas<()> {
    const FAR: [(f32, f32); 12] = [
        (0.0, 0.53),
        (0.12, 0.46),
        (0.22, 0.52),
        (0.35, 0.40),
        (0.48, 0.50),
        (0.58, 0.45),
        (0.70, 0.53),
        (0.82, 0.43),
        (0.92, 0.49),
        (1.0, 0.45),
        (1.0, 0.69),
        (0.0, 0.69),
    ];
    const NEAR: [(f32, f32); 9] = [
        (0.0, 0.62),
        (0.15, 0.59),
        (0.30, 0.64),
        (0.45, 0.58),
        (0.62, 0.64),
        (0.78, 0.60),
        (1.0, 0.64),
        (1.0, 0.69),
        (0.0, 0.69),
    ];
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for (shape, color) in [(&FAR[..], 0x1B2133), (&NEAR[..], 0x11141D)] {
                if let Ok(path) = fractional_path(PathBuilder::fill(), bounds, shape, true).build()
                {
                    window.paint_path(path, c(color));
                }
            }
        },
    )
}

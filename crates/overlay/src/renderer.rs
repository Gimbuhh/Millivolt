//! DirectComposition + DXGI flip-discard + Direct2D/DirectWrite overlay renderer.
//!
//! - Uses `CreateSwapChainForComposition`, `DXGI_SWAP_EFFECT_FLIP_DISCARD`,
//!   `DXGI_ALPHA_MODE_PREMULTIPLIED`, 2 buffers, `DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT`
//!   with max latency 1.
//! - Uses `Segoe UI Variable Text` (falling back to `Segoe UI` on Windows 10) with OpenType tabular
//!   numerals (`tnum`) and `DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC` grayscale AA for razor-sharp
//!   glyphs over premultiplied alpha.
//! - Zero `unwrap()` / `expect()` on runtime data.
//! - Cleanly handles `resize` (DPI / preset / monitor change) and `DXGI_ERROR_DEVICE_REMOVED` /
//!   `DXGI_ERROR_DEVICE_RESET` recovery.

use std::rc::Rc;

use millivolt_shared::{
    AppAccent, BarStyle, FrameRingBuffer, GraphColumn, OverlayAnchor, OverlayLayout,
    OverlayOrientation, TelemetrySnapshot,
};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{CloseHandle, D2DERR_RECREATE_TARGET, HANDLE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_OPTIONS,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_FLAT, D2D1_DASH_STYLE_SOLID,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_NO_SNAP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_LINE_JOIN_ROUND, D2D1_MAP_OPTIONS_READ,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1, D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
    ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1PathGeometry,
    ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory, IDWriteFactory1, IDWriteRenderingParams,
    IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_ERROR_DEVICE_HUNG,
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
    IDXGISwapChain2,
};
use windows::core::{Interface, PCWSTR, w};

use crate::format::{
    HorizontalViewModel, VerticalViewModel, build_horizontal_view, build_vertical_view,
};
use crate::geometry::{DipSize, measure_hud};
use crate::graph::{DEFAULT_GRAPH_MARGIN_MS, GraphGrid, GraphYAxisScaler};
use crate::scene::{Fonts, Ink, Item, Rect, Scene};
use crate::{bar, card};

/// Errors produced by [`DCompRenderer`].
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("DXGI device lost or reset ({0})")]
    DeviceLost(String),
    #[error("DirectComposition/Direct2D error: {0}")]
    Graphics(String),
}

impl RenderError {
    pub(crate) fn from_win(err: windows::core::Error) -> Self {
        let code = err.code();
        if code == DXGI_ERROR_DEVICE_REMOVED
            || code == DXGI_ERROR_DEVICE_RESET
            || code == DXGI_ERROR_DEVICE_HUNG
            || code == DXGI_ERROR_DRIVER_INTERNAL_ERROR
            || code == D2DERR_RECREATE_TARGET
        {
            Self::DeviceLost(err.to_string())
        } else {
            Self::Graphics(err.to_string())
        }
    }
}

/// Direct2D state and every HUD drawing routine. It draws into any D2D bitmap, so the same code
/// paints the overlay's swapchain and the desktop app's off-screen preview.
///
/// Where things go is decided in [`crate::card`] and [`crate::bar`]. Everything but the graph
/// changes a few times a second at most, so it is kept as a picture and copied under the graph.
pub struct HudPainter {
    mark: [ID2D1PathGeometry; 2],
    round_joins: ID2D1StrokeStyle,
    d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_ctx: ID2D1DeviceContext,
    fonts: Rc<Fonts>,
    brush: ID2D1SolidColorBrush,
    still: Option<Still>,
    y_scaler: GraphYAxisScaler,
}

/// The picture of everything that doesn't move, and what it was made from.
struct Still {
    layout: OverlayLayout,
    view: View,
    canvas: Canvas,
    content_dx: f32,
    graph: Option<Rect>,
    picture: ID2D1Bitmap1,
}

/// The readings as text, for either shape.
#[derive(PartialEq)]
enum View {
    Card(VerticalViewModel),
    Bar(HorizontalViewModel),
}

/// The surface to paint on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Canvas {
    pub width_px: u32,
    pub height_px: u32,
    /// DPI of the content: the display's, times the layout's size, times the shrink to fit.
    pub dpi: f32,
    /// Graph width of the top bar (DIP).
    pub bar_graph_width: f32,
}

/// What to paint.
#[derive(Clone, Copy)]
pub struct HudFrame<'a> {
    pub layout: &'a OverlayLayout,
    pub snapshot: Option<&'a TelemetrySnapshot>,
    pub ring: &'a FrameRingBuffer,
    pub graph_t_head_ms: Option<f64>,
    pub now_local_ms: f64,
    /// Burn-in shift of the content inside an attached bar (DIP). Everything else shifts with
    /// its window.
    pub content_dx: f32,
}

/// Owns the D3D11 device, DXGI composition swapchain and DirectComposition tree; drawing is
/// delegated to its [`HudPainter`].
pub struct DCompRenderer {
    _d3d_device: ID3D11Device,
    dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    swap_chain: IDXGISwapChain2,
    waitable: HANDLE,
    painter: HudPainter,
    canvas: Canvas,
}

/// A hardware D3D11 device that can back Direct2D (BGRA support).
fn create_d3d_device() -> Result<(ID3D11Device, IDXGIDevice), RenderError> {
    let mut device: Option<ID3D11Device> = None;
    let levels = [D3D_FEATURE_LEVEL_11_0];
    // SAFETY: Out-pointer is a valid local; the HRESULT is checked.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
        .map_err(RenderError::from_win)?;
    }
    let device = device
        .ok_or_else(|| RenderError::Graphics("D3D11CreateDevice returned null device".into()))?;
    let dxgi: IDXGIDevice = device.cast().map_err(RenderError::from_win)?;
    Ok((device, dxgi))
}

impl HudPainter {
    fn new(dxgi_device: &IDXGIDevice, fonts: Rc<Fonts>) -> Result<Self, RenderError> {
        // SAFETY: All COM interfaces are created in dependency order and every HRESULT is checked.
        unsafe {
            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(RenderError::from_win)?;
            let d2d_device = d2d_factory
                .CreateDevice(dxgi_device)
                .map_err(RenderError::from_win)?;
            let d2d_ctx = d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .map_err(RenderError::from_win)?;
            d2d_ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            // Grayscale, natural-symmetric text: premultiplied-alpha surfaces can't take ClearType,
            // and grayscale also suits OLED panels whose subpixels aren't an RGB stripe. Grayscale
            // enhanced contrast firms up light-on-dark stems so small text doesn't look washed out.
            let dwrite_factory = fonts.factory();
            let params = dwrite_factory
                .cast::<IDWriteFactory1>()
                .and_then(|f1| {
                    f1.CreateCustomRenderingParams(
                        1.8,
                        0.5,
                        1.0,
                        0.0,
                        DWRITE_PIXEL_GEOMETRY_FLAT,
                        DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                    )
                    .and_then(|p| p.cast::<IDWriteRenderingParams>())
                })
                .or_else(|_| {
                    dwrite_factory.CreateCustomRenderingParams(
                        1.8,
                        0.5,
                        0.0,
                        DWRITE_PIXEL_GEOMETRY_FLAT,
                        DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                    )
                });
            if let Ok(params) = params {
                d2d_ctx.SetTextRenderingParams(&params);
            }

            let round_joins: ID2D1StrokeStyle = d2d_factory
                .CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES1 {
                        startCap: D2D1_CAP_STYLE_FLAT,
                        endCap: D2D1_CAP_STYLE_FLAT,
                        dashCap: D2D1_CAP_STYLE_FLAT,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        miterLimit: 10.0,
                        dashStyle: D2D1_DASH_STYLE_SOLID,
                        dashOffset: 0.0,
                        transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
                    },
                    None,
                )
                .and_then(|s| s.cast())
                .map_err(RenderError::from_win)?;
            let brush = d2d_ctx
                .CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 0.0), None)
                .map_err(RenderError::from_win)?;

            Ok(Self {
                mark: crate::bench_hud::logo_paths(&d2d_factory)?,
                round_joins,
                d2d_factory,
                _d2d_device: d2d_device,
                d2d_ctx,
                fonts,
                brush,
                still: None,
                y_scaler: GraphYAxisScaler::default(),
            })
        }
    }

    /// Draw one HUD frame into `target`, a bitmap of the size `canvas` says.
    fn paint(
        &mut self,
        target: &ID2D1Bitmap1,
        canvas: Canvas,
        frame: HudFrame<'_>,
    ) -> Result<(), RenderError> {
        self.update_still(canvas, &frame)?;
        let Some(still) = &self.still else {
            return Ok(());
        };
        let graph = still.graph;
        // SAFETY: Both bitmaps have the same size and format; the target is always unbound again
        // before returning.
        unsafe {
            target
                .CopyFromBitmap(None, &still.picture, None)
                .map_err(RenderError::from_win)?;
            let Some(rect) = graph else {
                return Ok(());
            };
            self.d2d_ctx.SetDpi(canvas.dpi, canvas.dpi);
            self.d2d_ctx.SetTarget(target);
            self.d2d_ctx.BeginDraw();
            let drawn = self.draw_graph(&frame, rect, canvas.dpi);
            let ended = self
                .d2d_ctx
                .EndDraw(None, None)
                .map_err(RenderError::from_win);
            self.d2d_ctx.SetTarget(None);
            drawn?;
            ended
        }
    }

    /// Repaint everything but the graph if a reading, the layout or the surface changed.
    fn update_still(&mut self, canvas: Canvas, frame: &HudFrame<'_>) -> Result<(), RenderError> {
        let layout = frame.layout;
        let latest_ms = frame.ring.latest().map(|s| s.frametime_ms);
        let view = match layout.orientation {
            OverlayOrientation::Vertical => {
                View::Card(build_vertical_view(layout, frame.snapshot, latest_ms))
            }
            OverlayOrientation::Horizontal => {
                View::Bar(build_horizontal_view(layout, frame.snapshot, latest_ms))
            }
        };
        if self.still.as_ref().is_some_and(|s| {
            s.canvas == canvas
                && s.content_dx == frame.content_dx
                && s.view == view
                && s.layout == *layout
        }) {
            return Ok(());
        }

        let picture = match self.still.take() {
            Some(old) if old.canvas == canvas => old.picture,
            // SAFETY: Valid context; the HRESULT is checked.
            _ => unsafe {
                self.d2d_ctx
                    .CreateBitmap(
                        D2D_SIZE_U {
                            width: canvas.width_px,
                            height: canvas.height_px,
                        },
                        None,
                        0,
                        &bitmap_properties(canvas.dpi, D2D1_BITMAP_OPTIONS_TARGET),
                    )
                    .map_err(RenderError::from_win)?
            },
        };

        let to_dip = 96.0 / canvas.dpi;
        let surface = (
            canvas.width_px as f32 * to_dip,
            canvas.height_px as f32 * to_dip,
        );
        let mut scene = match &view {
            View::Card(vm) => card::build(layout, vm, &self.fonts),
            View::Bar(vm) => bar::build(layout, vm, canvas.bar_graph_width, &self.fonts),
        };
        let colors = Palette::new(layout.voltage_color);
        let opacity = layout.opacity.clamp(0.2, 1.0);

        // SAFETY: Valid COM objects; the target is always unbound again before returning.
        unsafe {
            self.d2d_ctx.SetDpi(canvas.dpi, canvas.dpi);
            self.d2d_ctx.SetTarget(&picture);
            self.d2d_ctx.BeginDraw();
            self.d2d_ctx.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
            let drawn = if scene.items.is_empty() {
                Ok(())
            } else {
                match layout.orientation {
                    OverlayOrientation::Vertical => {
                        self.color(colors.background, opacity);
                        self.d2d_ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: 0.0,
                                    top: 0.0,
                                    right: surface.0,
                                    bottom: surface.1,
                                },
                                radiusX: CARD_RADIUS,
                                radiusY: CARD_RADIUS,
                            },
                            &self.brush,
                        );
                        scene.offset(
                            (surface.0 - scene.width) * 0.5,
                            (surface.1 - scene.height) * 0.5,
                        );
                        Ok(())
                    }
                    OverlayOrientation::Horizontal => {
                        let shell = bar_shell(layout, scene.width, surface, to_dip);
                        // The swapchain height rounds up to a whole pixel, so centre the scene
                        // inside the painted surface instead of leaving extra space at the bottom.
                        let dy = (surface.1 - scene.height) * 0.5
                            + if layout.bar_style == BarStyle::CompactFlush {
                                // Centred between the screen edge and the one visible border.
                                flush_content_dy(layout.anchor)
                            } else {
                                0.0
                            };
                        scene.offset(shell.left - 0.5 + frame.content_dx, dy);
                        self.draw_bar_shell(layout, shell, surface, &colors, opacity)
                    }
                }
                .and_then(|()| self.draw_items(&scene, &colors, canvas.dpi / 96.0))
            };
            let ended = self
                .d2d_ctx
                .EndDraw(None, None)
                .map_err(RenderError::from_win);
            self.d2d_ctx.SetTarget(None);
            drawn?;
            ended?;
        }

        self.still = Some(Still {
            layout: layout.clone(),
            view,
            canvas,
            content_dx: frame.content_dx,
            graph: scene.items.iter().find_map(|item| match item {
                Item::Graph { rect } => Some(*rect),
                _ => None,
            }),
            picture,
        });
        Ok(())
    }

    /// Set the shared brush for the next drawing call.
    fn color(&self, (r, g, b): Rgb, alpha: f32) {
        // SAFETY: A valid brush; the colour is copied.
        unsafe { self.brush.SetColor(&rgba(r, g, b, alpha)) };
    }

    /// Every dark edge first, then what they belong to, so no edge covers a neighbour.
    fn draw_items(
        &self,
        scene: &Scene,
        colors: &Palette,
        px_per_dip: f32,
    ) -> Result<(), RenderError> {
        let snap = |v: f32| (v * px_per_dip).round() / px_per_dip;
        // About one DIP, in whole pixels so every side is equally dark.
        let step = (px_per_dip * 0.8).round().max(1.0) / px_per_dip;
        let mut texts = Vec::new();
        for item in &scene.items {
            if let Item::Text {
                text,
                font,
                ink,
                x,
                baseline,
                ..
            } = item
            {
                let origin = (snap(*x), snap(*baseline) - self.fonts.baseline(*font));
                texts.push((self.fonts.text_layout(text, *font)?, origin, *ink));
            }
        }
        // SAFETY: Called inside active `BeginDraw` / `EndDraw`.
        unsafe {
            let draw_text = |layout: &IDWriteTextLayout, x: f32, y: f32| {
                self.d2d_ctx.DrawTextLayout(
                    D2D_POINT_2F { x, y },
                    layout,
                    &self.brush,
                    // Positions are on whole pixels already; snapping would make edges uneven.
                    D2D1_DRAW_TEXT_OPTIONS_NO_SNAP,
                );
            };
            let edge = EDGE.map(|(steps, alpha)| (steps * step, alpha));
            for (distance, alpha) in SHADE.into_iter().chain(edge) {
                self.color(EDGE_COLOR, alpha);
                for (dx, dy) in DIRECTIONS {
                    let (dx, dy) = (dx * distance, dy * distance);
                    for (layout, (x, y), _) in &texts {
                        draw_text(layout, x + dx, y + dy);
                    }
                    for item in &scene.items {
                        if let Item::Mark { x, baseline, .. } = item {
                            self.draw_mark(snap(*x) + dx, snap(*baseline) + dy);
                        }
                    }
                }
            }
            let fill = |rect: &Rect, grow: f32| {
                let radius = rect.width().min(rect.height()) * 0.5 + grow;
                self.d2d_ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: rect.left - grow,
                            top: rect.top - grow,
                            right: rect.right + grow,
                            bottom: rect.bottom + grow,
                        },
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &self.brush,
                );
            };
            for item in &scene.items {
                match item {
                    Item::UsageBar { rect, ratio, ink } => {
                        self.color(EDGE_COLOR, 0.45);
                        fill(rect, 0.75);
                        self.color(colors.line, 0.22);
                        fill(rect, 0.0);
                        if let Some(ratio) = ratio {
                            // Never narrower than its round ends.
                            let width = (rect.width() * ratio).max(rect.height());
                            self.color(colors.ink(*ink), 1.0);
                            fill(
                                &Rect {
                                    right: rect.left + width,
                                    ..*rect
                                },
                                0.0,
                            );
                        }
                    }
                    Item::Tick { rect, ink } => {
                        self.color(EDGE_COLOR, 0.45);
                        fill(rect, 0.75);
                        self.color(colors.ink(*ink), 1.0);
                        fill(rect, 0.0);
                    }
                    Item::Separator { rect } => {
                        let x = snap(rect.left);
                        self.color(colors.line, 0.13);
                        self.d2d_ctx.FillRectangle(
                            &D2D_RECT_F {
                                left: x,
                                top: rect.top,
                                right: x + rect.width(),
                                bottom: rect.bottom,
                            },
                            &self.brush,
                        );
                    }
                    Item::Mark { x, baseline, ink } => {
                        self.color(colors.ink(*ink), 1.0);
                        self.draw_mark(snap(*x), snap(*baseline));
                    }
                    Item::Text { .. } | Item::Graph { .. } => {}
                }
            }
            for (layout, (x, y), ink) in &texts {
                self.color(colors.ink(*ink), 1.0);
                draw_text(layout, *x, *y);
            }
        }
        Ok(())
    }

    /// The mV logo with its left edge at `x`, the feet of its m on `baseline`, in the current colour.
    fn draw_mark(&self, x: f32, baseline: f32) {
        // SAFETY: Both cached paths belong to this factory; the transform is restored.
        unsafe {
            let mut previous = Matrix3x2::default();
            self.d2d_ctx.GetTransform(&mut previous);
            let scale = 0.1;
            let local = Matrix3x2 {
                M11: scale,
                M22: scale,
                M31: x - 3.8,
                // The m ends at 176 in `logo_paths`.
                M32: baseline - 17.6,
                ..Default::default()
            };
            self.d2d_ctx.SetTransform(&(local * previous));
            self.d2d_ctx.PushAxisAlignedClip(
                &D2D_RECT_F {
                    left: 0.0,
                    top: 83.0,
                    right: 256.0,
                    bottom: 193.0,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
            for path in &self.mark {
                self.d2d_ctx
                    .DrawGeometry(path, &self.brush, 15.5, &self.round_joins);
            }
            self.d2d_ctx.PopAxisAlignedClip();
            self.d2d_ctx.SetTransform(&previous);
        }
    }

    fn draw_bar_shell(
        &self,
        layout: &OverlayLayout,
        shell: Rect,
        surface: (f32, f32),
        colors: &Palette,
        opacity: f32,
    ) -> Result<(), RenderError> {
        let round = shell.height() * 0.5;
        let (rect, radii) = match layout.bar_style {
            BarStyle::FloatingPill => (shell, [round.min(16.0); 4]),
            BarStyle::CompactFlush => {
                // Square corners on the screen's edges, slightly round ones towards the game.
                let r = 7.0;
                let radii = match layout.anchor {
                    OverlayAnchor::TopLeft => [0.0, 0.0, r, 0.0],
                    OverlayAnchor::TopCenter => [0.0, 0.0, r, r],
                    OverlayAnchor::TopRight => [0.0, 0.0, 0.0, r],
                    OverlayAnchor::BottomLeft => [0.0, r, 0.0, 0.0],
                    OverlayAnchor::BottomCenter => [r, r, 0.0, 0.0],
                    OverlayAnchor::BottomRight => [r, 0.0, 0.0, 0.0],
                };
                (
                    flush_bar_rect(shell, surface.0, surface.1, layout.anchor),
                    radii,
                )
            }
        };
        let path = self.rounded_path(rect, radii)?;
        // SAFETY: Called inside active `BeginDraw` / `EndDraw` with a closed path.
        unsafe {
            self.color(colors.background, opacity);
            self.d2d_ctx.FillGeometry(&path, &self.brush, None);
            self.color(colors.line, 0.16 * opacity);
            self.d2d_ctx.DrawGeometry(&path, &self.brush, 1.0, None);
        }
        Ok(())
    }

    /// A rectangle with its own radius per corner, clockwise from the top left.
    fn rounded_path(&self, rect: Rect, radii: [f32; 4]) -> Result<ID2D1PathGeometry, RenderError> {
        let max = (rect.width().min(rect.height()) * 0.5).max(0.0);
        let [tl, tr, br, bl] = radii.map(|r| r.clamp(0.0, max));
        let point = |x, y| D2D_POINT_2F { x, y };
        // SAFETY: The path is opened, closed and only then returned.
        unsafe {
            let path = self
                .d2d_factory
                .CreatePathGeometry()
                .map_err(RenderError::from_win)?;
            let sink = path.Open().map_err(RenderError::from_win)?;
            let corner = |r: f32, end: D2D_POINT_2F| {
                if r > 0.0 {
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: end,
                        size: D2D_SIZE_F {
                            width: r,
                            height: r,
                        },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: D2D1_ARC_SIZE_SMALL,
                    });
                }
            };
            sink.BeginFigure(point(rect.left + tl, rect.top), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(point(rect.right - tr, rect.top));
            corner(tr, point(rect.right, rect.top + tr));
            sink.AddLine(point(rect.right, rect.bottom - br));
            corner(br, point(rect.right - br, rect.bottom));
            sink.AddLine(point(rect.left + bl, rect.bottom));
            corner(bl, point(rect.left, rect.bottom - bl));
            sink.AddLine(point(rect.left, rect.top + tl));
            corner(tl, point(rect.left + tl, rect.top));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().map_err(RenderError::from_win)?;
            Ok(path.into())
        }
    }

    /// A path through `points`, closed to an area or left open as a line.
    fn path_through(
        &self,
        points: impl Iterator<Item = D2D_POINT_2F>,
        closed: bool,
    ) -> Result<ID2D1PathGeometry, RenderError> {
        // SAFETY: The path is opened, closed and only then returned.
        unsafe {
            let path = self
                .d2d_factory
                .CreatePathGeometry()
                .map_err(RenderError::from_win)?;
            let sink = path.Open().map_err(RenderError::from_win)?;
            let mut open = false;
            for point in points {
                if open {
                    sink.AddLine(point);
                } else {
                    sink.BeginFigure(
                        point,
                        if closed {
                            D2D1_FIGURE_BEGIN_FILLED
                        } else {
                            D2D1_FIGURE_BEGIN_HOLLOW
                        },
                    );
                    open = true;
                }
            }
            if open {
                sink.EndFigure(if closed {
                    D2D1_FIGURE_END_CLOSED
                } else {
                    D2D1_FIGURE_END_OPEN
                });
            }
            sink.Close().map_err(RenderError::from_win)?;
            Ok(path.into())
        }
    }

    /// The grid of the graph as it was last drawn.
    fn graph_grid(&self) -> Option<GraphGrid> {
        let still = self.still.as_ref()?;
        Some(graph_grid(still.graph?, still.canvas.dpi).0)
    }

    fn draw_graph(
        &mut self,
        frame: &HudFrame<'_>,
        rect: Rect,
        dpi: f32,
    ) -> Result<(), RenderError> {
        const PAD: f32 = 2.0;
        let (grid, left_px) = graph_grid(rect, dpi);
        let to_dip = 96.0 / dpi;
        let points: Vec<(f32, GraphColumn)> = frame
            .graph_t_head_ms
            .map(|head_ms| grid.columns(frame.ring, head_ms))
            .unwrap_or_default()
            .into_iter()
            .map(|(x_px, column)| ((left_px + x_px) * to_dip, column))
            .collect();
        let observed_max = points
            .iter()
            .map(|(_, c)| c.max_ms)
            .fold(f32::NEG_INFINITY, f32::max);
        let (min_ms, max_ms) = self.y_scaler.update(
            frame.layout.sections.frametime_graph.y_axis,
            observed_max.is_finite().then_some(observed_max),
            frame.now_local_ms,
        );
        if points.len() < 2 {
            return Ok(());
        }
        let range_ms = (max_ms - min_ms).max(0.5);
        let plot_h = (rect.height() - PAD * 2.0).max(1.0);
        let at = |x: f32, ms: f32| D2D_POINT_2F {
            x,
            y: rect.bottom - PAD - ((ms - min_ms) / range_ms).clamp(0.0, 1.0) * plot_h,
        };
        // A spike shows at its full height; otherwise the line follows the average.
        let line = || {
            points.iter().map(|(x, c)| {
                let spike = c.max_ms - c.avg_ms > 1.5;
                at(*x, if spike { c.max_ms } else { c.avg_ms })
            })
        };
        let (start, end) = (points[0].0, points[points.len() - 1].0);
        let ends = [end, start].map(|x| D2D_POINT_2F { x, y: rect.bottom });
        let area = self.path_through(line().chain(ends), true)?;
        // Fastest to slowest frame of each slice, so single slow frames are never lost.
        let band = self.path_through(
            points
                .iter()
                .map(|(x, c)| at(*x, c.max_ms))
                .chain(points.iter().rev().map(|(x, c)| at(*x, c.min_ms))),
            true,
        )?;
        let curve = self.path_through(line(), false)?;
        let colors = Palette::new(None);
        // SAFETY: Called inside active `BeginDraw` / `EndDraw`; the clip is balanced.
        unsafe {
            self.d2d_ctx.PushAxisAlignedClip(
                &D2D_RECT_F {
                    left: rect.left,
                    top: rect.top,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
            self.color(EDGE_COLOR, 0.6);
            self.d2d_ctx
                .DrawGeometry(&curve, &self.brush, 3.2, &self.round_joins);
            self.color(colors.graph, 0.13);
            self.d2d_ctx.FillGeometry(&area, &self.brush, None);
            self.color(colors.graph, 0.24);
            self.d2d_ctx.FillGeometry(&band, &self.brush, None);
            self.color(colors.graph, 1.0);
            self.d2d_ctx
                .DrawGeometry(&curve, &self.brush, 1.4, &self.round_joins);
            self.d2d_ctx.PopAxisAlignedClip();
        }
        Ok(())
    }
}

/// The columns of a graph drawn in `rect`, and its left edge in pixels.
fn graph_grid(rect: Rect, dpi: f32) -> (GraphGrid, f32) {
    let px = |dip: f32| (dip * dpi / 96.0).round();
    let (left, right) = (px(rect.left), px(rect.right));
    (GraphGrid::new((right - left).max(1.0) as u32), left)
}

fn bitmap_properties(dpi: f32, options: D2D1_BITMAP_OPTIONS) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: dpi,
        dpiY: dpi,
        bitmapOptions: options,
        ..Default::default()
    }
}

impl DCompRenderer {
    pub fn new(hwnd: HWND, canvas: Canvas, fonts: Rc<Fonts>) -> Result<Self, RenderError> {
        let (d3d_device, dxgi_device) = create_d3d_device()?;

        // SAFETY: All COM interfaces are created in dependency order and every HRESULT is checked.
        unsafe {
            let dxgi_factory: IDXGIFactory2 =
                CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(RenderError::from_win)?;

            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: canvas.width_px,
                Height: canvas.height_px,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
            };

            let swap_chain1: IDXGISwapChain1 = dxgi_factory
                .CreateSwapChainForComposition(&dxgi_device, &desc, None)
                .map_err(RenderError::from_win)?;
            let swap_chain: IDXGISwapChain2 = swap_chain1.cast().map_err(RenderError::from_win)?;
            swap_chain
                .SetMaximumFrameLatency(1)
                .map_err(RenderError::from_win)?;
            let waitable = swap_chain.GetFrameLatencyWaitableObject();
            if waitable.is_invalid() {
                return Err(RenderError::Graphics(
                    "GetFrameLatencyWaitableObject returned invalid handle".into(),
                ));
            }

            let dcomp_device: IDCompositionDevice =
                DCompositionCreateDevice(&dxgi_device).map_err(RenderError::from_win)?;
            let dcomp_target = dcomp_device
                .CreateTargetForHwnd(hwnd, true)
                .map_err(RenderError::from_win)?;
            let dcomp_visual = dcomp_device.CreateVisual().map_err(RenderError::from_win)?;
            dcomp_visual
                .SetContent(&swap_chain)
                .map_err(RenderError::from_win)?;
            dcomp_target
                .SetRoot(&dcomp_visual)
                .map_err(RenderError::from_win)?;
            dcomp_device.Commit().map_err(RenderError::from_win)?;

            Ok(Self {
                _d3d_device: d3d_device,
                dcomp_device,
                _dcomp_target: dcomp_target,
                _dcomp_visual: dcomp_visual,
                swap_chain,
                waitable,
                painter: HudPainter::new(&dxgi_device, fonts)?,
                canvas,
            })
        }
    }

    pub fn waitable_handle(&self) -> HANDLE {
        self.waitable
    }

    /// Distance the graph's right edge keeps from the newest frame.
    pub fn graph_margin_ms(&self) -> f64 {
        self.painter
            .graph_grid()
            .map_or(DEFAULT_GRAPH_MARGIN_MS, |grid| grid.margin_ms())
    }

    /// Fit the swapchain to a new surface (DPI change, preset switch, or monitor hot-plug).
    pub fn resize(&mut self, canvas: Canvas) -> Result<(), RenderError> {
        if (canvas.width_px, canvas.height_px) != (self.canvas.width_px, self.canvas.height_px) {
            // SAFETY: The painter unbinds its target after every frame, so no back-buffer
            // references remain when `ResizeBuffers` runs.
            unsafe {
                self.swap_chain
                    .ResizeBuffers(
                        2,
                        canvas.width_px,
                        canvas.height_px,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
                    )
                    .map_err(RenderError::from_win)?;
                self.dcomp_device.Commit().map_err(RenderError::from_win)?;
            }
        }
        self.canvas = canvas;
        Ok(())
    }

    /// Recreate the full D3D11/DXGI/DirectComposition/D2D stack in place after device loss.
    ///
    /// Drops the old renderer *before* creating the replacement so its `IDCompositionTarget` is
    /// unbound from `hwnd`; otherwise `CreateTargetForHwnd` fails with
    /// `DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED` (OVL-3). Uses `canvas` directly so a failed
    /// resize recreates at the new size rather than the stale one.
    pub fn recreate_in_place(
        slot: &mut Option<Self>,
        hwnd: HWND,
        canvas: Canvas,
        fonts: Rc<Fonts>,
    ) -> Result<(), RenderError> {
        *slot = None;
        *slot = Some(Self::new(hwnd, canvas, fonts)?);
        Ok(())
    }
}

impl Drop for DCompRenderer {
    fn drop(&mut self) {
        if !self.waitable.is_invalid() {
            // SAFETY: `self.waitable` is owned by `DCompRenderer` and returned by
            // `GetFrameLatencyWaitableObject`.
            unsafe {
                let _ = CloseHandle(self.waitable);
            }
            self.waitable = HANDLE::default();
        }
    }
}

impl DCompRenderer {
    /// Render a single frame into the composition swapchain and call `Present(0, 0)`.
    /// Caller must have waited on [`Self::waitable_handle`] before invoking this method.
    pub fn render_frame(&mut self, frame: HudFrame<'_>) -> Result<(), RenderError> {
        // SAFETY: Valid COM objects; the back buffer bitmap is released before `Present`.
        unsafe {
            let surface: IDXGISurface = self
                .swap_chain
                .GetBuffer(0)
                .map_err(RenderError::from_win)?;
            let props = bitmap_properties(
                self.canvas.dpi,
                D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            );
            let bitmap = self
                .painter
                .d2d_ctx
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))
                .map_err(RenderError::from_win)?;
            self.painter.paint(&bitmap, self.canvas, frame)?;
            drop(bitmap);
            self.swap_chain
                .Present(0, Default::default())
                .ok()
                .map_err(RenderError::from_win)
        }
    }
}

/// A rendered HUD image in straight-alpha BGRA, top row first.
pub struct HudImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

struct CachedOffscreenBitmaps {
    canvas: Canvas,
    target: ID2D1Bitmap1,
    readback: ID2D1Bitmap1,
}

/// Paints the HUD into an off-screen bitmap instead of a window, using exactly the overlay's
/// drawing code, so a preview always matches what the overlay shows.
pub struct OffscreenHud {
    _d3d_device: ID3D11Device,
    painter: HudPainter,
    cached: Option<CachedOffscreenBitmaps>,
}

impl OffscreenHud {
    pub fn new() -> Result<Self, RenderError> {
        let (d3d_device, dxgi_device) = create_d3d_device()?;
        Ok(Self {
            painter: HudPainter::new(&dxgi_device, Rc::new(Fonts::new()?))?,
            _d3d_device: d3d_device,
            cached: None,
        })
    }

    /// Logical DIP size of `layout` at its own `layout.scale` (before any preview fit scaling).
    pub fn measure_dip(&self, layout: &OverlayLayout, available_width_dip: f32) -> DipSize {
        let scale = layout.scale.clamp(0.75, 2.0);
        let size = measure_hud(layout, available_width_dip / scale, &self.painter.fonts);
        DipSize {
            width: (size.width * size.fit * scale).ceil(),
            height: (size.height * size.fit * scale).ceil(),
        }
    }

    /// Render `layout` sized exactly as the overlay window would be, at `pixels_per_dip` image
    /// pixels per overlay DIP (`available_width_dip`: width of the monitor it sits on).
    pub fn render(
        &mut self,
        layout: &OverlayLayout,
        snapshot: Option<&TelemetrySnapshot>,
        ring: &FrameRingBuffer,
        pixels_per_dip: f32,
        available_width_dip: f32,
    ) -> Result<HudImage, RenderError> {
        let scale = layout.scale.clamp(0.75, 2.0);
        let size = measure_hud(layout, available_width_dip / scale, &self.painter.fonts);
        let dpi = 96.0 * pixels_per_dip.clamp(0.25, 4.0) * scale * size.fit;
        let px = |dip: f32| ((dip * dpi / 96.0).ceil() as u32).clamp(16, 4096);
        let canvas = Canvas {
            width_px: px(size.width),
            height_px: px(size.height),
            dpi,
            bar_graph_width: size.bar_graph_width,
        };
        let (width, height) = (canvas.width_px, canvas.height_px);
        let head = ring.latest().map(|s| s.t_ms);

        // SAFETY: Valid COM objects; the readback bitmap stays mapped only while its rows are
        // copied, and `pitch`/`height` bound every read.
        unsafe {
            if self.cached.as_ref().is_none_or(|c| c.canvas != canvas) {
                let bitmap = |options| {
                    self.painter
                        .d2d_ctx
                        .CreateBitmap(
                            D2D_SIZE_U { width, height },
                            None,
                            0,
                            &bitmap_properties(dpi, options),
                        )
                        .map_err(RenderError::from_win)
                };
                self.cached = Some(CachedOffscreenBitmaps {
                    canvas,
                    target: bitmap(D2D1_BITMAP_OPTIONS_TARGET)?,
                    readback: bitmap(
                        D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    )?,
                });
            }
            let cached = self
                .cached
                .as_ref()
                .ok_or_else(|| RenderError::Graphics("missing offscreen cache".into()))?;
            let target = cached.target.clone();
            let readback = cached.readback.clone();
            self.painter.paint(
                &target,
                canvas,
                HudFrame {
                    layout,
                    snapshot,
                    ring,
                    graph_t_head_ms: head,
                    now_local_ms: head.unwrap_or(0.0),
                    content_dx: 0.0,
                },
            )?;
            readback
                .CopyFromBitmap(None, &target, None)
                .map_err(RenderError::from_win)?;
            let mapped = readback
                .Map(D2D1_MAP_OPTIONS_READ)
                .map_err(RenderError::from_win)?;
            let row_bytes = width as usize * 4;
            let mut bgra = Vec::with_capacity(row_bytes * height as usize);
            if !mapped.bits.is_null() {
                for row in 0..height as usize {
                    let src = std::slice::from_raw_parts(
                        mapped.bits.add(row * mapped.pitch as usize),
                        row_bytes,
                    );
                    bgra.extend_from_slice(src);
                }
            }
            let _ = readback.Unmap();
            if bgra.len() != row_bytes * height as usize {
                return Err(RenderError::Graphics("preview readback was empty".into()));
            }
            unpremultiply_bgra(&mut bgra);
            Ok(HudImage {
                width,
                height,
                bgra,
            })
        }
    }
}

/// Premultiplied to straight alpha, in place.
fn unpremultiply_bgra(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
            }
        }
    }
}

const CARD_RADIUS: f32 = 10.0;

/// The dark edge around text and logo: distance (in steps of about one DIP) and strength of each
/// ring. A firm inner ring and a faint outer one keep text readable on a bright game.
const EDGE: [(f32, f32); 2] = [(1.6, 0.08), (1.0, 0.26)];
/// A soft shade further out, distance in DIP: it darkens the game right behind the readings, so
/// what shines through the background competes less with them.
const SHADE: [(f32, f32); 1] = [(2.5, 0.04)];
const EDGE_COLOR: Rgb = (0.012, 0.018, 0.032);
const DIAGONAL: f32 = std::f32::consts::FRAC_1_SQRT_2;
const DIRECTIONS: [(f32, f32); 8] = [
    (1.0, 0.0),
    (DIAGONAL, DIAGONAL),
    (0.0, 1.0),
    (-DIAGONAL, DIAGONAL),
    (-1.0, 0.0),
    (-DIAGONAL, -DIAGONAL),
    (0.0, -1.0),
    (DIAGONAL, -DIAGONAL),
];

type Rgb = (f32, f32, f32);

const fn hex(rgb: u32) -> Rgb {
    (
        ((rgb >> 16) & 0xFF) as f32 / 255.0,
        ((rgb >> 8) & 0xFF) as f32 / 255.0,
        (rgb & 0xFF) as f32 / 255.0,
    )
}

/// Overlay colours. Text is HDR/OLED-safe off-white, never `#FFFFFF`, and nothing but
/// the background and its border fades with **Opacity**.
struct Palette {
    background: Rgb,
    text: Rgb,
    secondary: Rgb,
    label: Rgb,
    gpu: Rgb,
    cpu: Rgb,
    voltage: Rgb,
    slate: Rgb,
    graph: Rgb,
    /// Border, separators and empty usage bars.
    line: Rgb,
}

impl Palette {
    /// `voltage`: the hub sends the color **Auto** stands for, so `None` only means that no app is
    /// behind the overlay (`overlay-test`).
    fn new(voltage: Option<AppAccent>) -> Self {
        Self {
            background: hex(0x141414),
            text: hex(0xE7EDF5),
            secondary: hex(0xD0D7E2),
            label: hex(0xC6CFDC),
            gpu: hex(0x8EC5EE),
            cpu: hex(0xB5A8E8),
            voltage: hex(voltage.unwrap_or_default().on_dark()),
            slate: hex(0xA3AFC0),
            graph: hex(0xADD9FA),
            line: hex(0xDBEBFA),
        }
    }

    fn ink(&self, ink: Ink) -> Rgb {
        match ink {
            Ink::Text => self.text,
            Ink::Secondary => self.secondary,
            Ink::Label => self.label,
            Ink::Gpu => self.gpu,
            Ink::Cpu => self.cpu,
            Ink::Voltage => self.voltage,
            Ink::Slate => self.slate,
            Ink::Amber => hex(0xF59E0B),
            Ink::Coral => hex(0xF87171),
        }
    }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// The bar's outline inside its window, which is as wide as the widest readings need. The outline
/// hugs what is shown now, on the side the bar is anchored to.
fn bar_shell(
    layout: &OverlayLayout,
    content_width: f32,
    (surface_w, surface_h): (f32, f32),
    dip_per_px: f32,
) -> Rect {
    let room = surface_w - 1.0;
    let width = (content_width).min(room);
    let snap = |v: f32| (v / dip_per_px).floor() * dip_per_px;
    let left = match layout.anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::BottomLeft => 0.5,
        OverlayAnchor::TopRight | OverlayAnchor::BottomRight => snap(room - width) + 0.5,
        OverlayAnchor::TopCenter | OverlayAnchor::BottomCenter => snap((room - width) * 0.5) + 0.5,
    };
    Rect {
        left,
        top: 0.5,
        right: match layout.anchor {
            OverlayAnchor::TopRight | OverlayAnchor::BottomRight => surface_w - 0.5,
            _ => left + width,
        },
        bottom: surface_h - 0.5,
    }
}

/// An attached bar has a border on one long side only, which moves its visible middle.
fn flush_content_dy(anchor: OverlayAnchor) -> f32 {
    match anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::TopCenter | OverlayAnchor::TopRight => -0.5,
        OverlayAnchor::BottomLeft | OverlayAnchor::BottomCenter | OverlayAnchor::BottomRight => 0.5,
    }
}

/// The outline of an attached bar: 1 DIP past every edge it is attached to, so the fill reaches
/// the screen's edge and the border there falls outside.
fn flush_bar_rect(shell: Rect, dip_w: f32, dip_h: f32, anchor: OverlayAnchor) -> Rect {
    use OverlayAnchor as A;
    Rect {
        left: if matches!(anchor, A::TopLeft | A::BottomLeft) {
            -0.5
        } else {
            shell.left
        },
        top: if matches!(anchor, A::TopLeft | A::TopCenter | A::TopRight) {
            -0.5
        } else {
            shell.top
        },
        right: if matches!(anchor, A::TopRight | A::BottomRight) {
            dip_w + 0.5
        } else {
            shell.right
        },
        bottom: if matches!(anchor, A::BottomLeft | A::BottomCenter | A::BottomRight) {
            dip_h + 0.5
        } else {
            shell.bottom
        },
    }
}

/// Prefer Windows 11's `Segoe UI Variable` (optical-size variable font tuned for crisp grayscale
/// rendering), falling back gracefully to `Segoe UI` on Windows 10 22H2.
pub(crate) unsafe fn resolve_ui_font_family(factory: &IDWriteFactory) -> PCWSTR {
    let mut collection = None;
    // SAFETY: `factory` is a valid `IDWriteFactory`.
    if unsafe { factory.GetSystemFontCollection(&mut collection, false) }.is_ok()
        && let Some(coll) = collection
    {
        // Windows 11's variable UI font is exposed as "Segoe UI Variable Text/Small/Display";
        // "Text" is the optical size for 9-20 pt.
        let mut index = 0u32;
        let mut exists = windows::Win32::Foundation::FALSE;
        if unsafe { coll.FindFamilyName(w!("Segoe UI Variable Text"), &mut index, &mut exists) }
            .is_ok()
            && exists.as_bool()
        {
            return w!("Segoe UI Variable Text");
        }
    }
    w!("Segoe UI")
}

pub(crate) unsafe fn create_text_format(
    factory: &IDWriteFactory,
    family: PCWSTR,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> Result<IDWriteTextFormat, RenderError> {
    // SAFETY: Caller passes valid `IDWriteFactory` and null-terminated font family literal.
    let fmt = unsafe {
        factory
            .CreateTextFormat(
                family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-US"),
            )
            .map_err(RenderError::from_win)?
    };
    // SAFETY: `fmt` is a valid `IDWriteTextFormat`.
    unsafe {
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }
    Ok(fmt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attached_bar_reaches_past_the_edges_it_is_attached_to() {
        let shell = Rect {
            left: 0.5,
            top: 0.5,
            right: 599.5,
            bottom: 31.5,
        };
        let top = flush_bar_rect(shell, 600.0, 32.0, OverlayAnchor::TopCenter);
        assert_eq!(top.top, -0.5);
        assert_eq!(
            (top.left, top.right, top.bottom),
            (shell.left, shell.right, shell.bottom)
        );
        let corner = flush_bar_rect(shell, 600.0, 32.0, OverlayAnchor::TopLeft);
        assert_eq!((corner.left, corner.top), (-0.5, -0.5));
        let corner = flush_bar_rect(shell, 600.0, 32.0, OverlayAnchor::BottomRight);
        assert_eq!((corner.right, corner.bottom), (600.5, 32.5));
    }

    #[test]
    fn the_bar_hugs_its_content_on_the_side_it_is_anchored_to() {
        let mut layout = OverlayLayout::top_bar();
        let surface = (500.0, 32.0);
        for (anchor, left, right) in [
            (OverlayAnchor::TopLeft, 0.5, 400.5),
            (OverlayAnchor::BottomCenter, 49.5, 449.5),
            (OverlayAnchor::TopRight, 99.5, 499.5),
        ] {
            layout.anchor = anchor;
            let shell = bar_shell(&layout, 400.0, surface, 1.0);
            assert_eq!((shell.left, shell.right), (left, right), "{anchor:?}");
        }
    }

    #[test]
    fn the_voltage_color_changes_nothing_else() {
        let default = Palette::new(None);
        for accent in AppAccent::ALL {
            let colors = Palette::new(Some(accent));
            assert_eq!(colors.ink(Ink::Voltage), hex(accent.on_dark()));
            for ink in [
                Ink::Text,
                Ink::Secondary,
                Ink::Label,
                Ink::Gpu,
                Ink::Cpu,
                Ink::Slate,
                Ink::Amber,
                Ink::Coral,
            ] {
                assert_eq!(colors.ink(ink), default.ink(ink));
            }
        }
    }

    #[test]
    fn device_loss_hresults_map_to_recreateable_error() {
        for hr in [
            DXGI_ERROR_DEVICE_REMOVED,
            DXGI_ERROR_DEVICE_RESET,
            DXGI_ERROR_DEVICE_HUNG,
            DXGI_ERROR_DRIVER_INTERNAL_ERROR,
            D2DERR_RECREATE_TARGET,
        ] {
            let err = RenderError::from_win(windows::core::Error::from_hresult(hr));
            assert!(
                matches!(err, RenderError::DeviceLost(_)),
                "HRESULT {hr:?} must map to RenderError::DeviceLost, got {err:?}"
            );
        }
    }
}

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

use millivolt_shared::{
    BarStyle, FrameRingBuffer, OverlayAnchor, OverlayBlockId, OverlayLayout, OverlayOrientation,
    TelemetrySnapshot,
};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_MAP_OPTIONS_READ, D2D1_ROUNDED_RECT,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
    ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteFactory1, IDWriteRenderingParams, IDWriteTextFormat, IDWriteTextLayout,
    IDWriteTypography,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_DEVICE_RESET, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
    IDXGISwapChain2,
};
use windows::core::{Interface, PCWSTR, w};

use crate::format::{
    BadgeTone, HardwareRowModel, HeaderBadge, HorizontalHwChip, HorizontalViewModel, MemoryStat,
    build_horizontal_view, build_vertical_view,
};
use crate::geometry::{HW_NAME_LINE_DIP, measure_layout_dip};
use crate::graph::{GraphYAxisScaler, graph_fixed_time_buckets};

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
        if code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET {
            Self::DeviceLost(err.to_string())
        } else {
            Self::Graphics(err.to_string())
        }
    }
}

/// Direct2D/DirectWrite state and every HUD drawing routine. It draws into any D2D bitmap, so
/// the same code paints the overlay's swapchain and the desktop app's off-screen preview.
pub struct HudPainter {
    d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_ctx: ID2D1DeviceContext,
    dwrite_factory: IDWriteFactory,
    tnum_typography: IDWriteTypography,
    font_hero: IDWriteTextFormat,
    font_bar_fps: IDWriteTextFormat,
    font_value: IDWriteTextFormat,
    font_value_semi: IDWriteTextFormat,
    font_sub: IDWriteTextFormat,
    font_label: IDWriteTextFormat,
    font_clock: IDWriteTextFormat,
    font_micro: IDWriteTextFormat,
    y_scaler: GraphYAxisScaler,
}

/// Owns the D3D11 device, DXGI composition swapchain and DirectComposition tree; drawing is
/// delegated to its [`HudPainter`].
pub struct DCompRenderer {
    hwnd: HWND,
    _d3d_device: ID3D11Device,
    dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    swap_chain: IDXGISwapChain2,
    waitable: HANDLE,
    painter: HudPainter,
    width_px: u32,
    height_px: u32,
    dpi: u32,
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
    fn new(dxgi_device: &IDXGIDevice) -> Result<Self, RenderError> {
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

            let dwrite_factory: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).map_err(RenderError::from_win)?;

            // Grayscale, natural-symmetric text: premultiplied-alpha surfaces can't take ClearType,
            // and grayscale also suits OLED panels whose subpixels aren't an RGB stripe. Grayscale
            // enhanced contrast firms up light-on-dark stems so small text doesn't look washed out.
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

            let tnum_typography = dwrite_factory
                .CreateTypography()
                .map_err(RenderError::from_win)?;
            tnum_typography
                .AddFontFeature(DWRITE_FONT_FEATURE {
                    nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                    parameter: 1,
                })
                .map_err(RenderError::from_win)?;

            let family = resolve_ui_font_family(&dwrite_factory);
            let font = |weight, size| create_text_format(&dwrite_factory, family, weight, size);

            Ok(Self {
                font_hero: font(DWRITE_FONT_WEIGHT_SEMI_BOLD, 23.0)?,
                font_bar_fps: font(DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0)?,
                font_value: font(DWRITE_FONT_WEIGHT_MEDIUM, 11.5)?,
                font_value_semi: font(DWRITE_FONT_WEIGHT_SEMI_BOLD, 11.5)?,
                font_sub: font(DWRITE_FONT_WEIGHT_NORMAL, 10.5)?,
                // Category labels (`FPS`, `1%`, `GPU`, `CPU`, `VRAM`, `RAM`, `UV`, `UNDERVOLT`)
                // share one size/weight/brightness tier so they read as a consistent set; GPU/CPU
                // are additionally tinted with their accent colour.
                font_label: font(DWRITE_FONT_WEIGHT_SEMI_BOLD, 10.5)?,
                font_clock: font(DWRITE_FONT_WEIGHT_NORMAL, 9.5)?,
                font_micro: font(DWRITE_FONT_WEIGHT_SEMI_BOLD, 8.5)?,
                d2d_factory,
                _d2d_device: d2d_device,
                d2d_ctx,
                dwrite_factory,
                tnum_typography,
                y_scaler: GraphYAxisScaler::default(),
            })
        }
    }

    /// Draw one HUD frame into `target`, a `size_px` D2D bitmap; `base_dpi` is the monitor DPI
    /// before the layout's own scale is applied.
    #[allow(clippy::too_many_arguments)]
    fn paint(
        &mut self,
        target: &ID2D1Bitmap1,
        size_px: (u32, u32),
        effective_dpi: f32,
        layout: &OverlayLayout,
        snapshot: Option<&TelemetrySnapshot>,
        ring: &FrameRingBuffer,
        graph_t_head_ms: Option<f64>,
        now_local_ms: f64,
        pixel_shift: (f32, f32),
    ) -> Result<(), RenderError> {
        let dip_w = (size_px.0 as f32) * 96.0 / effective_dpi;
        let dip_h = (size_px.1 as f32) * 96.0 / effective_dpi;
        let opacity = layout.opacity.clamp(0.2, 1.0);

        // Restrained smoked-glass palette (HDR/OLED-safe off-white, never pure #FFFFFF):
        let bg_color = rgba(0.055, 0.063, 0.078, 0.84 * opacity); // #0E1014
        let border_color = rgba(0.92, 0.94, 0.98, 0.095 * opacity);
        let divider_color = rgba(0.92, 0.94, 0.98, 0.075 * opacity);
        let graph_bg_color = rgba(0.92, 0.94, 0.98, 0.032 * opacity);
        let graph_border_color = rgba(0.92, 0.94, 0.98, 0.048 * opacity);
        let track_color = rgba(0.92, 0.94, 0.98, 0.090 * opacity);

        let text_primary = rgba(0.902, 0.918, 0.945, 0.96 * opacity); // #E6EAF1
        let text_secondary = rgba(0.608, 0.647, 0.710, 0.94 * opacity); // #9BA5B5
        let text_muted = rgba(0.525, 0.565, 0.631, 0.90 * opacity); // #8690A1
        let text_micro = rgba(0.471, 0.510, 0.573, 0.90 * opacity); // #788292
        let text_label = rgba(0.663, 0.698, 0.757, 0.96 * opacity); // #A9B2C1 category labels

        let cpu_accent = rgba(0.604, 0.588, 0.722, 0.95 * opacity); // #9A96B8 soft slate-violet
        let gpu_accent = rgba(0.486, 0.651, 0.788, 0.95 * opacity); // #7CA6C9 steel-blue
        let uv_white = rgba(0.878, 0.902, 0.937, 0.95 * opacity); // #E0E6EF crisp warm-white spine
        let stock_slate = rgba(0.365, 0.404, 0.467, 0.92 * opacity); // #5D6777 muted spine
        let amber_color = rgba(0.961, 0.620, 0.043, 0.96 * opacity); // #F59E0B
        let coral_color = rgba(0.973, 0.443, 0.443, 0.96 * opacity); // #F87171

        let graph_line = rgba(0.886, 0.910, 0.949, 0.90 * opacity); // #E2E8F2 neutral white trace
        let graph_area = rgba(0.878, 0.906, 0.949, 0.12 * opacity);
        let graph_env = rgba(0.878, 0.906, 0.949, 0.22 * opacity);

        // SAFETY: Valid COM objects; the target is always unbound again before returning.
        unsafe {
            self.d2d_ctx.SetDpi(effective_dpi, effective_dpi);
            self.d2d_ctx.SetTarget(target);

            let brush_bg = self.solid_brush(bg_color)?;
            let brush_border = self.solid_brush(border_color)?;
            let brush_divider = self.solid_brush(divider_color)?;
            let brush_graph_bg = self.solid_brush(graph_bg_color)?;
            let brush_graph_border = self.solid_brush(graph_border_color)?;
            let brush_track = self.solid_brush(track_color)?;
            let brush_text = self.solid_brush(text_primary)?;
            let brush_secondary = self.solid_brush(text_secondary)?;
            let brush_muted = self.solid_brush(text_muted)?;
            let brush_micro = self.solid_brush(text_micro)?;
            let brush_label = self.solid_brush(text_label)?;
            let brush_cpu = self.solid_brush(cpu_accent)?;
            let brush_gpu = self.solid_brush(gpu_accent)?;
            let brush_uv_white = self.solid_brush(uv_white)?;
            let brush_stock_slate = self.solid_brush(stock_slate)?;
            let brush_amber = self.solid_brush(amber_color)?;
            let brush_coral = self.solid_brush(coral_color)?;
            let brush_graph_line = self.solid_brush(graph_line)?;
            let brush_graph_area = self.solid_brush(graph_area)?;
            let brush_graph_env = self.solid_brush(graph_env)?;

            let brushes = Brushes {
                divider: &brush_divider,
                graph_bg: &brush_graph_bg,
                graph_border: &brush_graph_border,
                track: &brush_track,
                text: &brush_text,
                secondary: &brush_secondary,
                muted: &brush_muted,
                micro: &brush_micro,
                label: &brush_label,
                cpu: &brush_cpu,
                gpu: &brush_gpu,
                uv_white: &brush_uv_white,
                stock_slate: &brush_stock_slate,
                amber: &brush_amber,
                coral: &brush_coral,
                graph_line: &brush_graph_line,
                graph_area: &brush_graph_area,
                graph_env: &brush_graph_env,
            };

            self.d2d_ctx.BeginDraw();
            self.d2d_ctx.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));

            let (sx, sy) = pixel_shift;
            let card_rect = D2D_RECT_F {
                left: (0.5 + sx).max(0.5),
                top: (0.5 + sy).max(0.5),
                right: (dip_w - 0.5 + sx).min(dip_w - 0.5),
                bottom: (dip_h - 0.5 + sy).min(dip_h - 0.5),
            };

            let latest_ft = ring.latest().map(|s| s.frametime_ms);
            let draw_res = match layout.orientation {
                OverlayOrientation::Vertical => {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: card_rect,
                        radiusX: 10.0,
                        radiusY: 10.0,
                    };
                    self.d2d_ctx.FillRoundedRectangle(&rr, &brush_bg);
                    self.d2d_ctx
                        .DrawRoundedRectangle(&rr, &brush_border, 1.0, None);
                    self.draw_vertical(
                        layout,
                        snapshot,
                        ring,
                        graph_t_head_ms,
                        now_local_ms,
                        latest_ft,
                        card_rect,
                        &brushes,
                    )
                }
                OverlayOrientation::Horizontal => self.draw_horizontal(
                    layout,
                    snapshot,
                    ring,
                    graph_t_head_ms,
                    now_local_ms,
                    latest_ft,
                    card_rect,
                    &brush_bg,
                    &brush_border,
                    &brushes,
                ),
            };

            let end_res = self
                .d2d_ctx
                .EndDraw(None, None)
                .map_err(RenderError::from_win);
            self.d2d_ctx.SetTarget(None);

            draw_res?;
            end_res
        }
    }
}

impl DCompRenderer {
    pub fn new(hwnd: HWND, width_px: u32, height_px: u32, dpi: u32) -> Result<Self, RenderError> {
        let width_px = width_px.max(16);
        let height_px = height_px.max(16);
        let dpi = dpi.max(96);
        let (d3d_device, dxgi_device) = create_d3d_device()?;

        // SAFETY: All COM interfaces are created in dependency order and every HRESULT is checked.
        unsafe {
            let dxgi_factory: IDXGIFactory2 =
                CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(RenderError::from_win)?;

            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width_px,
                Height: height_px,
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
                hwnd,
                _d3d_device: d3d_device,
                dcomp_device,
                _dcomp_target: dcomp_target,
                _dcomp_visual: dcomp_visual,
                swap_chain,
                waitable,
                painter: HudPainter::new(&dxgi_device)?,
                width_px,
                height_px,
                dpi,
            })
        }
    }

    pub fn waitable_handle(&self) -> HANDLE {
        self.waitable
    }

    /// See [`HudPainter::horizontal_bar_width_dip`].
    pub fn horizontal_bar_width_dip(&self, layout: &OverlayLayout) -> Result<f32, RenderError> {
        self.painter.horizontal_bar_width_dip(layout)
    }

    /// Resize the composition swapchain (DPI change, preset switch, or monitor hot-plug).
    pub fn resize(&mut self, width_px: u32, height_px: u32, dpi: u32) -> Result<(), RenderError> {
        let width_px = width_px.max(16);
        let height_px = height_px.max(16);
        let dpi = dpi.max(96);

        if width_px == self.width_px && height_px == self.height_px && dpi == self.dpi {
            return Ok(());
        }

        if width_px != self.width_px || height_px != self.height_px {
            // SAFETY: The painter unbinds its target after every frame, so no back-buffer
            // references remain when `ResizeBuffers` runs.
            unsafe {
                self.swap_chain
                    .ResizeBuffers(
                        2,
                        width_px,
                        height_px,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
                    )
                    .map_err(RenderError::from_win)?;
                self.dcomp_device.Commit().map_err(RenderError::from_win)?;
            }
        }

        self.width_px = width_px;
        self.height_px = height_px;
        self.dpi = dpi;
        Ok(())
    }

    /// Recreate the full D3D11/DXGI/DirectComposition/D2D stack after `DXGI_ERROR_DEVICE_REMOVED`.
    pub fn recreate(&mut self) -> Result<(), RenderError> {
        let replacement = Self::new(self.hwnd, self.width_px, self.height_px, self.dpi)?;
        *self = replacement;
        Ok(())
    }

    /// Render a single frame into the composition swapchain and call `Present(0, 0)`.
    /// Caller must have waited on [`Self::waitable_handle`] before invoking this method.
    pub fn render_frame(
        &mut self,
        layout: &OverlayLayout,
        snapshot: Option<&TelemetrySnapshot>,
        ring: &FrameRingBuffer,
        graph_t_head_ms: Option<f64>,
        now_local_ms: f64,
        pixel_shift: (f32, f32),
    ) -> Result<(), RenderError> {
        let effective_dpi = (self.dpi as f32) * layout.scale.clamp(0.75, 2.0);
        // SAFETY: Valid COM objects; the back buffer bitmap is released before `Present`.
        unsafe {
            let surface: IDXGISurface = self
                .swap_chain
                .GetBuffer(0)
                .map_err(RenderError::from_win)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: effective_dpi,
                dpiY: effective_dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bitmap = self
                .painter
                .d2d_ctx
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))
                .map_err(RenderError::from_win)?;
            self.painter.paint(
                &bitmap,
                (self.width_px, self.height_px),
                effective_dpi,
                layout,
                snapshot,
                ring,
                graph_t_head_ms,
                now_local_ms,
                pixel_shift,
            )?;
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

/// Paints the HUD into an off-screen bitmap instead of a window, using exactly the overlay's
/// drawing code, so a preview always matches what the overlay shows.
pub struct OffscreenHud {
    _d3d_device: ID3D11Device,
    painter: HudPainter,
}

impl OffscreenHud {
    pub fn new() -> Result<Self, RenderError> {
        let (d3d_device, dxgi_device) = create_d3d_device()?;
        Ok(Self {
            painter: HudPainter::new(&dxgi_device)?,
            _d3d_device: d3d_device,
        })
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
        let effective_dpi = 96.0 * pixels_per_dip.clamp(0.25, 4.0) * scale;
        let bar_width = match layout.orientation {
            OverlayOrientation::Horizontal => Some(self.painter.horizontal_bar_width_dip(layout)?),
            OverlayOrientation::Vertical => None,
        };
        let dip = measure_layout_dip(layout, available_width_dip / scale, bar_width);
        let width = ((dip.width * effective_dpi / 96.0).ceil() as u32).clamp(16, 4096);
        let height = ((dip.height * effective_dpi / 96.0).ceil() as u32).clamp(16, 4096);
        let size = D2D_SIZE_U { width, height };
        let format = D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        };
        let head = ring.latest().map(|s| s.t_ms);

        // SAFETY: Valid COM objects; the readback bitmap stays mapped only while its rows are
        // copied, and `pitch`/`height` bound every read.
        unsafe {
            let ctx = &self.painter.d2d_ctx;
            let target = ctx
                .CreateBitmap(
                    size,
                    None,
                    0,
                    &D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: format,
                        dpiX: effective_dpi,
                        dpiY: effective_dpi,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                        ..Default::default()
                    },
                )
                .map_err(RenderError::from_win)?;
            let readback = ctx
                .CreateBitmap(
                    size,
                    None,
                    0,
                    &D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: format,
                        dpiX: effective_dpi,
                        dpiY: effective_dpi,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ
                            | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                        ..Default::default()
                    },
                )
                .map_err(RenderError::from_win)?;
            self.painter.paint(
                &target,
                (width, height),
                effective_dpi,
                layout,
                snapshot,
                ring,
                head,
                head.unwrap_or(0.0),
                (0.0, 0.0),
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

impl HudPainter {
    fn solid_brush(&self, color: D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush, RenderError> {
        // SAFETY: `self.d2d_ctx` is a valid initialized `ID2D1DeviceContext`.
        unsafe {
            self.d2d_ctx
                .CreateSolidColorBrush(&color, None)
                .map_err(RenderError::from_win)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_vertical(
        &mut self,
        layout: &OverlayLayout,
        snapshot: Option<&TelemetrySnapshot>,
        ring: &FrameRingBuffer,
        graph_t_head_ms: Option<f64>,
        now_local_ms: f64,
        latest_ft: Option<f32>,
        card: D2D_RECT_F,
        brushes: &Brushes<'_>,
    ) -> Result<(), RenderError> {
        let vm = build_vertical_view(layout, snapshot, latest_ft);
        let left = (card.left + 11.5).round();
        let right = (card.right - 11.5).round();
        let mut y = (card.top + 9.5).round();

        let has_header = vm.fps_value.is_some()
            || vm.one_pct_low.is_some()
            || vm.frametime_text.is_some()
            || vm.badge.is_some();

        let mut prev_block: Option<OverlayBlockId> = None;
        let mut badge_drawn = false;

        for block in layout.effective_section_order() {
            match block {
                OverlayBlockId::FpsHeader => {
                    if !has_header {
                        continue;
                    }
                    if prev_block.is_some() {
                        y += 8.0;
                    }
                    if let Some(ref fps) = vm.fps_value {
                        let fps_w = self.draw_text(
                            fps,
                            &self.font_hero,
                            left,
                            y - 3.0,
                            92.0,
                            28.0,
                            brushes.text,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                            true,
                        )?;
                        self.draw_text(
                            "FPS",
                            &self.font_label,
                            left + fps_w + 4.0,
                            y + 8.5,
                            30.0,
                            14.0,
                            brushes.label,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                            false,
                        )?;
                    }

                    // Subline under FPS (`1% 318 · 2.8 ms`)
                    let mut sx = left;
                    let sy = y + 23.0;
                    if let Some(ref low) = vm.one_pct_low {
                        let w1 = self.draw_text(
                            "1% ",
                            &self.font_label,
                            sx,
                            sy,
                            24.0,
                            14.0,
                            brushes.label,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                            false,
                        )?;
                        sx += w1;
                        let w2 = self.draw_text(
                            low,
                            &self.font_sub,
                            sx,
                            sy,
                            44.0,
                            14.0,
                            brushes.text,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                            true,
                        )?;
                        sx += w2;
                    }
                    if let Some(ref ft) = vm.frametime_text {
                        if vm.one_pct_low.is_some() {
                            let wd = self.draw_text(
                                "  ·  ",
                                &self.font_sub,
                                sx,
                                sy,
                                22.0,
                                14.0,
                                brushes.micro,
                                DWRITE_TEXT_ALIGNMENT_LEADING,
                                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                                false,
                            )?;
                            sx += wd;
                        }
                        self.draw_text(
                            ft,
                            &self.font_sub,
                            sx,
                            sy,
                            60.0,
                            14.0,
                            brushes.secondary,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                            true,
                        )?;
                    }

                    if let Some(ref badge) = vm.badge {
                        self.draw_vertical_spine_badge(badge, right, y + 1.0, brushes)?;
                        badge_drawn = true;
                    }

                    y += 38.0;
                    prev_block = Some(OverlayBlockId::FpsHeader);
                }
                OverlayBlockId::FrametimeGraph => {
                    if !layout.sections.frametime_graph.enabled {
                        continue;
                    }
                    if prev_block.is_some() {
                        y += 7.0;
                    }
                    let gh = (layout.sections.frametime_graph.height_dip as f32).clamp(20.0, 120.0);
                    let graph_rect = D2D_RECT_F {
                        left,
                        top: y,
                        right,
                        bottom: y + gh,
                    };
                    self.draw_frametime_graph(
                        layout,
                        ring,
                        graph_t_head_ms,
                        now_local_ms,
                        graph_rect,
                        brushes,
                        true,
                        true,
                    )?;
                    y += gh;
                    prev_block = Some(OverlayBlockId::FrametimeGraph);
                }
                OverlayBlockId::Cpu => {
                    let Some(ref cpu) = vm.cpu else {
                        continue;
                    };
                    if let Some(prev) = prev_block {
                        y += if prev == OverlayBlockId::Gpu {
                            8.0
                        } else {
                            9.0
                        };
                    }
                    y += self.draw_hardware_row(cpu, left, right, y, brushes.cpu, brushes)?;
                    prev_block = Some(OverlayBlockId::Cpu);
                }
                OverlayBlockId::Gpu => {
                    let Some(ref gpu) = vm.gpu else {
                        continue;
                    };
                    if let Some(prev) = prev_block {
                        y += if prev == OverlayBlockId::Cpu {
                            8.0
                        } else {
                            9.0
                        };
                    }
                    y += self.draw_hardware_row(gpu, left, right, y, brushes.gpu, brushes)?;
                    prev_block = Some(OverlayBlockId::Gpu);
                }
                OverlayBlockId::Memory => {
                    if vm.vram.is_none() && vm.ram.is_none() {
                        continue;
                    }
                    if prev_block.is_some() {
                        y += 8.0;
                    }
                    // Subtle hairline divider
                    let div_y = y.floor() + 0.5;
                    // SAFETY: Called inside active `BeginDraw` / `EndDraw`.
                    unsafe {
                        self.d2d_ctx.DrawLine(
                            D2D_POINT_2F { x: left, y: div_y },
                            D2D_POINT_2F { x: right, y: div_y },
                            brushes.divider,
                            1.0,
                            None,
                        );
                    }
                    let mem_y = y + 5.0;
                    if let Some(ref vram) = vm.vram {
                        self.draw_memory_stat(vram, left, mem_y, false, brushes)?;
                    }
                    if let Some(ref ram) = vm.ram {
                        self.draw_memory_stat(ram, right, mem_y, true, brushes)?;
                    }
                    y += 18.0;
                    prev_block = Some(OverlayBlockId::Memory);
                }
                OverlayBlockId::UndervoltBadge => {
                    if !badge_drawn && let Some(ref badge) = vm.badge {
                        if prev_block.is_some() {
                            y += 8.0;
                        }
                        self.draw_vertical_spine_badge(badge, right, y + 1.0, brushes)?;
                        y += 26.0;
                        badge_drawn = true;
                        prev_block = Some(OverlayBlockId::UndervoltBadge);
                    }
                }
            }
        }

        Ok(())
    }

    fn draw_vertical_spine_badge(
        &self,
        badge: &HeaderBadge,
        right: f32,
        top: f32,
        brushes: &Brushes<'_>,
    ) -> Result<(), RenderError> {
        let (text_brush, spine_brush) = match badge.tone {
            BadgeTone::Undervolt => (brushes.uv_white, brushes.uv_white),
            BadgeTone::Neutral => (brushes.secondary, brushes.stock_slate),
            BadgeTone::Pending => (brushes.amber, brushes.amber),
            BadgeTone::SafeMode | BadgeTone::Recording => (brushes.coral, brushes.coral),
            BadgeTone::CaptureReady => (brushes.amber, brushes.amber),
        };

        let bar_w = 2.5;
        let bar_h = 22.0;
        let bar_rect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: right - bar_w,
                top: top + 1.0,
                right,
                bottom: top + 1.0 + bar_h,
            },
            radiusX: 1.25,
            radiusY: 1.25,
        };
        // SAFETY: Called inside active `BeginDraw` / `EndDraw`.
        unsafe {
            self.d2d_ctx.FillRoundedRectangle(&bar_rect, spine_brush);
        }

        let text_right = right - bar_w - 6.0;
        let box_w = 96.0;
        self.draw_text(
            &badge.label,
            &self.font_value_semi,
            text_right - box_w,
            top - 1.0,
            box_w,
            15.0,
            text_brush,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            true,
        )?;
        self.draw_text(
            &badge.sublabel,
            &self.font_label,
            text_right - box_w,
            top + 12.0,
            box_w,
            14.0,
            brushes.label,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            false,
        )?;
        Ok(())
    }

    /// Draw a CPU/GPU row (with its optional name line above) and return the height it used.
    fn draw_hardware_row(
        &self,
        row: &HardwareRowModel,
        left: f32,
        right: f32,
        mut top: f32,
        accent: &ID2D1SolidColorBrush,
        brushes: &Brushes<'_>,
    ) -> Result<f32, RenderError> {
        let start = top;
        if let Some(ref name) = row.name_text {
            self.draw_text(
                name,
                &self.font_clock,
                left,
                top - 2.0,
                right - left,
                13.0,
                brushes.muted,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                false,
            )?;
            top += HW_NAME_LINE_DIP;
        }

        // 2.5 DIP vertical accent strip
        let bar = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left,
                top: top + 1.0,
                right: left + 2.5,
                bottom: top + 23.0,
            },
            radiusX: 1.25,
            radiusY: 1.25,
        };
        // SAFETY: Called inside active `BeginDraw` / `EndDraw`.
        unsafe {
            self.d2d_ctx.FillRoundedRectangle(&bar, accent);
        }

        // Tag (`CPU` / `GPU`) tinted with the row accent so the two rows are distinct at a glance.
        self.draw_text(
            row.tag,
            &self.font_label,
            left + 9.0,
            top + 4.5,
            30.0,
            14.0,
            accent,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            false,
        )?;

        // Right column: Power on top, Clock below
        let right_col_w = 60.0;
        let right_col_x = right - right_col_w;
        if let Some(ref pwr) = row.power_text {
            self.draw_text(
                pwr,
                &self.font_value,
                right_col_x,
                top - 1.0,
                right_col_w,
                15.0,
                brushes.text,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?;
        }
        if let Some(ref clk) = row.clock_text {
            self.draw_text(
                clk,
                &self.font_clock,
                right_col_x,
                top + 13.0,
                right_col_w,
                13.0,
                brushes.muted,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?;
        }

        // Optional fan column (GPU only): RPM value on top, `RPM` caption below.
        let mut mid_limit = right_col_x;
        if let Some(ref fan) = row.fan_text {
            let fan_col_w = 40.0;
            let fan_x = right_col_x - 8.0 - fan_col_w;
            self.draw_text(
                fan,
                &self.font_value,
                fan_x,
                top - 1.0,
                fan_col_w,
                15.0,
                brushes.text,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?;
            self.draw_text(
                "RPM",
                &self.font_label,
                fan_x,
                top + 13.0,
                fan_col_w,
                13.0,
                brushes.label,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                false,
            )?;
            mid_limit = fan_x;
        }

        // Middle column: Temp (left) + Usage % (right) above slim 2.5 DIP load track
        let mid_left = left + 40.0;
        let mid_right = (mid_limit - 10.0).max(mid_left + 44.0);
        let mid_w = mid_right - mid_left;

        if let Some(ref temp) = row.temp_text {
            self.draw_text(
                temp,
                &self.font_value,
                mid_left,
                top - 1.0,
                mid_w * 0.6,
                15.0,
                brushes.text,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?;
        }
        if let Some(ref usage) = row.usage_text {
            self.draw_text(
                usage,
                &self.font_sub,
                mid_left + mid_w * 0.4,
                top,
                mid_w * 0.6,
                14.0,
                brushes.secondary,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?;
        }

        let track_y = top + 18.0;
        let track_h = 2.5;
        let track_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: mid_left,
                top: track_y,
                right: mid_right,
                bottom: track_y + track_h,
            },
            radiusX: 1.25,
            radiusY: 1.25,
        };
        // SAFETY: Called inside active `BeginDraw` / `EndDraw`.
        unsafe {
            self.d2d_ctx.FillRoundedRectangle(&track_rr, brushes.track);
            if let Some(ratio) = row.usage_ratio {
                let fill_w = (mid_w * ratio).clamp(0.0, mid_w);
                if fill_w >= 1.5 {
                    let fill_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: mid_left,
                            top: track_y,
                            right: mid_left + fill_w,
                            bottom: track_y + track_h,
                        },
                        radiusX: 1.25,
                        radiusY: 1.25,
                    };
                    self.d2d_ctx.FillRoundedRectangle(&fill_rr, accent);
                }
            }
        }
        Ok(top + 25.0 - start)
    }

    fn draw_memory_stat(
        &self,
        stat: &MemoryStat,
        anchor_x: f32,
        top: f32,
        align_right: bool,
        brushes: &Brushes<'_>,
    ) -> Result<(), RenderError> {
        let label_str = format!("{} ", stat.label);
        let total_str = stat
            .total_suffix
            .as_deref()
            .map(|s| format!(" {s}"))
            .unwrap_or_default();

        let w_lbl = self.measure_text_width(&label_str, &self.font_label, false)?;
        let w_used = self.measure_text_width(&stat.used, &self.font_sub, true)?;
        let w_tot = if total_str.is_empty() {
            0.0
        } else {
            self.measure_text_width(&total_str, &self.font_sub, true)?
        };
        let total_w = w_lbl + w_used + w_tot;
        let mut x = if align_right {
            anchor_x - total_w
        } else {
            anchor_x
        };

        self.draw_text(
            &label_str,
            &self.font_label,
            x,
            top,
            w_lbl + 4.0,
            14.0,
            brushes.label,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            false,
        )?;
        x += w_lbl;
        self.draw_text(
            &stat.used,
            &self.font_sub,
            x,
            top,
            w_used + 4.0,
            14.0,
            brushes.text,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            true,
        )?;
        x += w_used;
        if !total_str.is_empty() {
            self.draw_text(
                &total_str,
                &self.font_sub,
                x,
                top,
                w_tot + 4.0,
                14.0,
                brushes.muted,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                true,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_horizontal(
        &mut self,
        layout: &OverlayLayout,
        snapshot: Option<&TelemetrySnapshot>,
        ring: &FrameRingBuffer,
        graph_t_head_ms: Option<f64>,
        now_local_ms: f64,
        latest_ft: Option<f32>,
        bounds: D2D_RECT_F,
        brush_bg: &ID2D1SolidColorBrush,
        brush_border: &ID2D1SolidColorBrush,
        brushes: &Brushes<'_>,
    ) -> Result<(), RenderError> {
        let vm = build_horizontal_view(layout, snapshot, latest_ft);
        let avail_w = (bounds.right - bounds.left).max(120.0);
        let h = bounds.bottom - bounds.top;
        let cy = bounds.top + h * 0.5;
        let pad_x = BAR_PAD_X;

        // Fixed-width tabular slot widths so numbers swinging across 1/2/3 digits (e.g. 8% -> 20%,
        // 99W -> 105W, 99 -> 240 FPS) never shift separators, chips, UV text, or capsule edges.
        let slots = self.bar_slots()?;
        let BarSlots {
            fps_num: slot_fps_num,
            fps_unit: slot_fps_unit,
            ft: slot_ft,
            temp: slot_temp,
            usage: slot_usage,
            power: slot_power,
            cpu_clk: slot_cpu_clk,
            gpu_clk: slot_gpu_clk,
            fan: slot_fan,
            vram_tag: slot_vram_tag,
            ram_tag: slot_ram_tag,
            mem_val: slot_mem_val,
            cpu_tag: slot_cpu_tag,
            gpu_tag: slot_gpu_tag,
            uv_tag: slot_uv_tag,
        } = slots;
        let graph_enabled = layout.sections.frametime_graph.enabled;
        let has_frame_group =
            vm.fps_value.is_some() || vm.frametime_text.is_some() || graph_enabled;
        let full_graph_w = layout.sections.frametime_graph.width_dip as f32;
        let badge_label_w = match &vm.badge {
            Some(b) => self.measure_text_width(&b.label, &self.font_value_semi, true)?,
            None => 0.0,
        };
        let full_w = bar_content_width(&vm, &slots, graph_enabled, full_graph_w, badge_label_w);
        // The window is sized for this content (`horizontal_bar_width_dip`); if it is narrower
        // anyway (a small monitor), the graph gives up the difference first.
        let graph_w = if graph_enabled {
            (full_graph_w - (full_w + pad_x * 2.0 - avail_w).max(0.0)).max(56.0)
        } else {
            0.0
        };
        let content_w = bar_content_width(&vm, &slots, graph_enabled, graph_w, badge_label_w);

        let target_w = (content_w + pad_x * 2.0).min(avail_w);
        let pill_left = match layout.anchor {
            OverlayAnchor::TopLeft | OverlayAnchor::BottomLeft => bounds.left,
            OverlayAnchor::TopRight | OverlayAnchor::BottomRight => {
                (bounds.right - target_w).floor() + 0.5
            }
            OverlayAnchor::TopCenter | OverlayAnchor::BottomCenter => {
                (bounds.left + (avail_w - target_w) * 0.5).floor() + 0.5
            }
        };
        let pill_right = (pill_left + target_w).min(bounds.right);
        let pill_rect = D2D_RECT_F {
            left: pill_left.max(bounds.left),
            top: bounds.top,
            right: pill_right,
            bottom: bounds.bottom,
        };

        match layout.bar_style {
            BarStyle::FloatingPill => {
                let radius = ((pill_rect.bottom - pill_rect.top) * 0.5).min(16.0);
                let rr = D2D1_ROUNDED_RECT {
                    rect: pill_rect,
                    radiusX: radius,
                    radiusY: radius,
                };
                // SAFETY: Called inside active `BeginDraw` / `EndDraw`.
                unsafe {
                    self.d2d_ctx.FillRoundedRectangle(&rr, brush_bg);
                    self.d2d_ctx
                        .DrawRoundedRectangle(&rr, brush_border, 1.0, None);
                }
            }
            BarStyle::CompactFlush => {
                // Flush against monitor edge(s): sharp 0 DIP corners on screen edges, subtle
                // 7 DIP inner corners facing the game viewport.
                let r = 7.0f32;
                let (tl, tr, br, bl) = match layout.anchor {
                    OverlayAnchor::TopLeft => (0.0, 0.0, r, 0.0),
                    OverlayAnchor::TopCenter => (0.0, 0.0, r, r),
                    OverlayAnchor::TopRight => (0.0, 0.0, 0.0, r),
                    OverlayAnchor::BottomLeft => (0.0, r, 0.0, 0.0),
                    OverlayAnchor::BottomCenter => (r, r, 0.0, 0.0),
                    OverlayAnchor::BottomRight => (r, 0.0, 0.0, 0.0),
                };
                self.draw_selective_rounded_rect(
                    pill_rect,
                    (tl, tr, br, bl),
                    brush_bg,
                    brush_border,
                )?;
            }
        }

        // Exact centered Y (`pill_rect.top - 0.5` = `0.0`): sits directly between the earlier
        // `+1.0` (too low) and `-1.0` (too high) so labels, values, `"Stock"`, and pips align.
        let val_y = pill_rect.top - 0.5;
        let lbl_y = pill_rect.top - 0.5;

        let mut x = (pill_rect.left + pad_x).round();
        let content_limit = pill_rect.right - pad_x + 2.0;
        let mut need_sep = false;
        let mut drew_frame_group = false;

        for block in layout.effective_section_order() {
            match block {
                OverlayBlockId::FpsHeader | OverlayBlockId::FrametimeGraph => {
                    if drew_frame_group || !has_frame_group || x + 24.0 >= content_limit {
                        continue;
                    }
                    if need_sep {
                        x = self.draw_bar_separator(x, cy, brushes.divider);
                    }
                    let mut drew_text = false;
                    if let Some(ref fps) = vm.fps_value {
                        self.draw_text(
                            fps,
                            &self.font_bar_fps,
                            x,
                            val_y,
                            slot_fps_num,
                            h,
                            brushes.text,
                            DWRITE_TEXT_ALIGNMENT_TRAILING,
                            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            true,
                        )?;
                        x += slot_fps_num + 3.5;
                        self.draw_text(
                            "FPS",
                            &self.font_label,
                            x,
                            lbl_y,
                            slot_fps_unit + 2.0,
                            h,
                            brushes.label,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            false,
                        )?;
                        x += slot_fps_unit;
                        drew_text = true;
                    }
                    if let Some(ref ft) = vm.frametime_text {
                        if drew_text {
                            x += 6.0;
                        }
                        self.draw_text(
                            ft,
                            &self.font_sub,
                            x,
                            lbl_y,
                            slot_ft,
                            h,
                            brushes.secondary,
                            DWRITE_TEXT_ALIGNMENT_TRAILING,
                            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            true,
                        )?;
                        x += slot_ft;
                        drew_text = true;
                    }
                    if graph_enabled {
                        if drew_text {
                            x += 9.0;
                        }
                        let graph_rect = D2D_RECT_F {
                            left: x,
                            top: pill_rect.top + 6.5,
                            right: (x + graph_w).min(content_limit),
                            bottom: pill_rect.bottom - 6.5,
                        };
                        if graph_rect.right > graph_rect.left + 8.0 {
                            self.draw_frametime_graph(
                                layout,
                                ring,
                                graph_t_head_ms,
                                now_local_ms,
                                graph_rect,
                                brushes,
                                false,
                                false,
                            )?;
                        }
                        x += graph_w;
                    }
                    drew_frame_group = true;
                    need_sep = true;
                }
                OverlayBlockId::Cpu => {
                    if let Some(ref cpu_chip) = vm.cpu
                        && x + 24.0 < content_limit
                    {
                        if need_sep {
                            x = self.draw_bar_separator(x, cy, brushes.divider);
                        }
                        x = self.draw_bar_hw_chip(
                            "CPU",
                            slot_cpu_tag,
                            cpu_chip,
                            [slot_temp, slot_usage, slot_power, slot_cpu_clk, slot_fan],
                            x,
                            lbl_y,
                            val_y,
                            h,
                            cy,
                            brushes.cpu,
                            brushes,
                        )?;
                        need_sep = true;
                    }
                }
                OverlayBlockId::Gpu => {
                    if let Some(ref gpu_chip) = vm.gpu
                        && x + 24.0 < content_limit
                    {
                        if need_sep {
                            x = self.draw_bar_separator(x, cy, brushes.divider);
                        }
                        x = self.draw_bar_hw_chip(
                            "GPU",
                            slot_gpu_tag,
                            gpu_chip,
                            [slot_temp, slot_usage, slot_power, slot_gpu_clk, slot_fan],
                            x,
                            lbl_y,
                            val_y,
                            h,
                            cy,
                            brushes.gpu,
                            brushes,
                        )?;
                        need_sep = true;
                    }
                }
                OverlayBlockId::Memory => {
                    if (vm.vram.is_some() || vm.ram.is_some()) && x + 24.0 < content_limit {
                        if need_sep {
                            x = self.draw_bar_separator(x, cy, brushes.divider);
                        }
                        let mut first = true;
                        for (stat, tag_w) in [(&vm.vram, slot_vram_tag), (&vm.ram, slot_ram_tag)] {
                            let Some(stat) = stat else { continue };
                            if !first {
                                x += 9.0;
                            }
                            self.draw_text(
                                stat.label,
                                &self.font_label,
                                x,
                                lbl_y,
                                tag_w + 2.0,
                                h,
                                brushes.label,
                                DWRITE_TEXT_ALIGNMENT_LEADING,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                                false,
                            )?;
                            x += tag_w + 4.5;
                            self.draw_text(
                                &stat.used,
                                &self.font_value,
                                x,
                                val_y,
                                slot_mem_val,
                                h,
                                brushes.text,
                                DWRITE_TEXT_ALIGNMENT_TRAILING,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                                true,
                            )?;
                            x += slot_mem_val;
                            first = false;
                        }
                        need_sep = true;
                    }
                }
                OverlayBlockId::UndervoltBadge => {
                    if let Some(ref badge) = vm.badge
                        && x + 24.0 < content_limit
                    {
                        if need_sep {
                            x = self.draw_bar_separator(x, cy, brushes.divider);
                        }
                        let (txt_brush, pip_brush) = match badge.tone {
                            BadgeTone::Undervolt => (brushes.uv_white, brushes.uv_white),
                            BadgeTone::Neutral => (brushes.secondary, brushes.stock_slate),
                            BadgeTone::Pending => (brushes.amber, brushes.amber),
                            BadgeTone::SafeMode | BadgeTone::Recording => {
                                (brushes.coral, brushes.coral)
                            }
                            BadgeTone::CaptureReady => (brushes.amber, brushes.amber),
                        };
                        self.draw_bar_pip(x, cy, pip_brush);
                        x += 7.0;
                        self.draw_text(
                            "UV",
                            &self.font_label,
                            x,
                            lbl_y,
                            slot_uv_tag + 2.0,
                            h,
                            brushes.label,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            false,
                        )?;
                        x += slot_uv_tag + 5.5;
                        self.draw_text(
                            &badge.label,
                            &self.font_value_semi,
                            x,
                            val_y,
                            (content_limit - x).max(20.0),
                            h,
                            txt_brush,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            true,
                        )?;
                        x += badge_label_w;
                        need_sep = true;
                    }
                }
            }
        }

        Ok(())
    }

    /// Widths of the Top Bar's fixed tabular slots, measured with the bar fonts.
    fn bar_slots(&self) -> Result<BarSlots, RenderError> {
        Ok(BarSlots {
            fps_num: self.measure_text_width("999", &self.font_bar_fps, true)?,
            fps_unit: self.measure_text_width("FPS", &self.font_label, false)?,
            ft: self.measure_text_width("99.9ms", &self.font_sub, true)?,
            temp: self.measure_text_width("99°", &self.font_value, true)?,
            usage: self.measure_text_width("100%", &self.font_value, true)?,
            power: self.measure_text_width("999W", &self.font_value, true)?,
            cpu_clk: self.measure_text_width("9.99 GHz", &self.font_value, true)?,
            gpu_clk: self.measure_text_width("9999 MHz", &self.font_value, true)?,
            fan: self.measure_text_width("9999 RPM", &self.font_value, true)?,
            vram_tag: self.measure_text_width("VRAM", &self.font_label, false)?,
            ram_tag: self.measure_text_width("RAM", &self.font_label, false)?,
            mem_val: self.measure_text_width("99.9G", &self.font_value, true)?,
            cpu_tag: self.measure_text_width("CPU", &self.font_label, false)?,
            gpu_tag: self.measure_text_width("GPU", &self.font_label, false)?,
            uv_tag: self.measure_text_width("UV", &self.font_label, false)?,
        })
    }

    /// Width (DIP) the Top Bar window needs for `layout`: every enabled slot at its fixed width
    /// and the undervolt chip at its widest label, so values changing never clip the bar.
    pub fn horizontal_bar_width_dip(&self, layout: &OverlayLayout) -> Result<f32, RenderError> {
        let vm = build_horizontal_view(layout, None, None);
        let mut badge_label_w = 0.0f32;
        if vm.badge.is_some() {
            for label in ["SAFE MODE", "9999 mV", "Stock", "120s"] {
                badge_label_w = badge_label_w.max(self.measure_text_width(
                    label,
                    &self.font_value_semi,
                    true,
                )?);
            }
        }
        let graph = &layout.sections.frametime_graph;
        let content = bar_content_width(
            &vm,
            &self.bar_slots()?,
            graph.enabled,
            graph.width_dip as f32,
            badge_label_w,
        );
        Ok((content + BAR_PAD_X * 2.0 + 2.0).ceil())
    }

    fn draw_selective_rounded_rect(
        &self,
        rect: D2D_RECT_F,
        radii: (f32, f32, f32, f32),
        fill: &ID2D1SolidColorBrush,
        stroke: &ID2D1SolidColorBrush,
    ) -> Result<(), RenderError> {
        let max_r = ((rect.right - rect.left).min(rect.bottom - rect.top) * 0.5).max(0.0);
        let (tl, tr, br, bl) = (
            radii.0.clamp(0.0, max_r),
            radii.1.clamp(0.0, max_r),
            radii.2.clamp(0.0, max_r),
            radii.3.clamp(0.0, max_r),
        );
        let arc = |end: D2D_POINT_2F, r: f32| D2D1_ARC_SEGMENT {
            point: end,
            size: D2D_SIZE_F {
                width: r,
                height: r,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        };

        // SAFETY: Called inside active `BeginDraw` / `EndDraw`; geometry is closed before drawing.
        unsafe {
            let path = self
                .d2d_factory
                .CreatePathGeometry()
                .map_err(RenderError::from_win)?;
            let sink = path.Open().map_err(RenderError::from_win)?;
            sink.BeginFigure(
                D2D_POINT_2F {
                    x: rect.left + tl,
                    y: rect.top,
                },
                D2D1_FIGURE_BEGIN_FILLED,
            );
            sink.AddLine(D2D_POINT_2F {
                x: rect.right - tr,
                y: rect.top,
            });
            if tr > 0.0 {
                sink.AddArc(&arc(
                    D2D_POINT_2F {
                        x: rect.right,
                        y: rect.top + tr,
                    },
                    tr,
                ));
            }
            sink.AddLine(D2D_POINT_2F {
                x: rect.right,
                y: rect.bottom - br,
            });
            if br > 0.0 {
                sink.AddArc(&arc(
                    D2D_POINT_2F {
                        x: rect.right - br,
                        y: rect.bottom,
                    },
                    br,
                ));
            }
            sink.AddLine(D2D_POINT_2F {
                x: rect.left + bl,
                y: rect.bottom,
            });
            if bl > 0.0 {
                sink.AddArc(&arc(
                    D2D_POINT_2F {
                        x: rect.left,
                        y: rect.bottom - bl,
                    },
                    bl,
                ));
            }
            sink.AddLine(D2D_POINT_2F {
                x: rect.left,
                y: rect.top + tl,
            });
            if tl > 0.0 {
                sink.AddArc(&arc(
                    D2D_POINT_2F {
                        x: rect.left + tl,
                        y: rect.top,
                    },
                    tl,
                ));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().map_err(RenderError::from_win)?;
            self.d2d_ctx.FillGeometry(&path, fill, None);
            self.d2d_ctx.DrawGeometry(&path, stroke, 1.0, None);
        }
        Ok(())
    }

    fn draw_bar_separator(&self, x: f32, cy: f32, brush: &ID2D1SolidColorBrush) -> f32 {
        let sx = (x + 9.0).floor() + 0.5;
        // SAFETY: Called inside active `BeginDraw` / `EndDraw`.
        unsafe {
            self.d2d_ctx.DrawLine(
                D2D_POINT_2F { x: sx, y: cy - 6.0 },
                D2D_POINT_2F { x: sx, y: cy + 6.0 },
                brush,
                1.0,
                None,
            );
        }
        x + BAR_SEP_W
    }

    fn draw_bar_pip(&self, x: f32, cy: f32, brush: &ID2D1SolidColorBrush) {
        let pip = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: x,
                top: cy - 6.0,
                right: x + 2.5,
                bottom: cy + 6.0,
            },
            radiusX: 1.25,
            radiusY: 1.25,
        };
        // SAFETY: Called inside active `BeginDraw` / `EndDraw`.
        unsafe {
            self.d2d_ctx.FillRoundedRectangle(&pip, brush);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bar_hw_chip(
        &self,
        tag: &str,
        tag_w: f32,
        chip: &HorizontalHwChip,
        slot_widths: [f32; 5],
        mut x: f32,
        lbl_y: f32,
        val_y: f32,
        h: f32,
        cy: f32,
        accent: &ID2D1SolidColorBrush,
        brushes: &Brushes<'_>,
    ) -> Result<f32, RenderError> {
        self.draw_bar_pip(x, cy, accent);
        x += 7.0;
        self.draw_text(
            tag,
            &self.font_label,
            x,
            lbl_y,
            tag_w + 2.0,
            h,
            accent,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
        )?;
        x += tag_w + 5.0;

        let fields = [
            chip.temp.as_deref(),
            chip.usage.as_deref(),
            chip.power.as_deref(),
            chip.clock.as_deref(),
            chip.fan.as_deref(),
        ];
        let mut first = true;
        for (val_opt, sw) in fields.into_iter().zip(slot_widths) {
            if let Some(val) = val_opt {
                if !first {
                    x += 4.5;
                }
                self.draw_text(
                    val,
                    &self.font_value,
                    x,
                    val_y,
                    sw,
                    h,
                    brushes.text,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    true,
                )?;
                x += sw;
                first = false;
            }
        }
        Ok(x)
    }

    /// Build a DirectWrite `IDWriteTextLayout` (with OpenType `tnum` when `tabular` is true), draw
    /// it on pixel-snapped DIP coordinates, and return its measured width.
    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        x: f32,
        y: f32,
        max_w: f32,
        max_h: f32,
        brush: &ID2D1SolidColorBrush,
        h_align: DWRITE_TEXT_ALIGNMENT,
        v_align: DWRITE_PARAGRAPH_ALIGNMENT,
        tabular: bool,
    ) -> Result<f32, RenderError> {
        if text.is_empty() || max_w <= 0.0 || max_h <= 0.0 {
            return Ok(0.0);
        }
        let layout =
            self.build_text_layout(text, format, max_w, max_h, h_align, v_align, tabular)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: `layout` is a valid `IDWriteTextLayout`; `DrawTextLayout` is called inside `BeginDraw`.
        unsafe {
            layout
                .GetMetrics(&mut metrics)
                .map_err(RenderError::from_win)?;
            self.d2d_ctx.DrawTextLayout(
                D2D_POINT_2F {
                    x: x.round(),
                    y: y.round(),
                },
                &layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
        Ok(metrics.widthIncludingTrailingWhitespace)
    }

    fn measure_text_width(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        tabular: bool,
    ) -> Result<f32, RenderError> {
        if text.is_empty() {
            return Ok(0.0);
        }
        let layout = self.build_text_layout(
            text,
            format,
            512.0,
            32.0,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            tabular,
        )?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: `layout` is a valid `IDWriteTextLayout`.
        unsafe {
            layout
                .GetMetrics(&mut metrics)
                .map_err(RenderError::from_win)?;
        }
        Ok(metrics.widthIncludingTrailingWhitespace)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_text_layout(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        max_w: f32,
        max_h: f32,
        h_align: DWRITE_TEXT_ALIGNMENT,
        v_align: DWRITE_PARAGRAPH_ALIGNMENT,
        tabular: bool,
    ) -> Result<IDWriteTextLayout, RenderError> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: `self.dwrite_factory`, `format`, and `self.tnum_typography` are valid COM objects.
        unsafe {
            let layout = self
                .dwrite_factory
                .CreateTextLayout(&wide, format, max_w, max_h)
                .map_err(RenderError::from_win)?;
            let _ = layout.SetTextAlignment(h_align);
            let _ = layout.SetParagraphAlignment(v_align);
            if tabular && !wide.is_empty() {
                let range = DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: wide.len() as u32,
                };
                let _ = layout.SetTypography(&self.tnum_typography, range);
            }
            Ok(layout)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_frametime_graph(
        &mut self,
        layout: &OverlayLayout,
        ring: &FrameRingBuffer,
        graph_t_head_ms: Option<f64>,
        now_local_ms: f64,
        rect: D2D_RECT_F,
        brushes: &Brushes<'_>,
        show_well: bool,
        show_scale_label: bool,
    ) -> Result<(), RenderError> {
        let span_x = (rect.right - rect.left).max(1.0);
        let span_y = (rect.bottom - rect.top).max(1.0);
        let pad_v = 2.0f32;
        let plot_h = (span_y - pad_v * 2.0).max(1.0);

        let points = graph_fixed_time_buckets(ring, graph_t_head_ms);
        let observed_max = points
            .iter()
            .map(|p| p.max_ms)
            .fold(f32::NEG_INFINITY, f32::max);
        let observed_max = observed_max.is_finite().then_some(observed_max);
        let (min_ms, max_ms) = self.y_scaler.update(
            layout.sections.frametime_graph.y_axis,
            observed_max,
            now_local_ms,
        );
        let range_ms = (max_ms - min_ms).max(0.5);

        let bg_rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 6.0,
            radiusY: 6.0,
        };

        // SAFETY: Called only inside active `BeginDraw` / `EndDraw`; Push/PopAxisAlignedClip are balanced.
        unsafe {
            if show_well {
                self.d2d_ctx.FillRoundedRectangle(&bg_rr, brushes.graph_bg);
                self.d2d_ctx
                    .DrawRoundedRectangle(&bg_rr, brushes.graph_border, 1.0, None);
            }
            self.d2d_ctx
                .PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            if points.len() >= 2 {
                // 1. Soft translucent area fill beneath the main curve.
                let area_path = self
                    .d2d_factory
                    .CreatePathGeometry()
                    .map_err(RenderError::from_win)?;
                let area_sink = area_path.Open().map_err(RenderError::from_win)?;
                let mut first_x = rect.left;
                let mut last_x = rect.right;
                for (idx, p) in points.iter().enumerate() {
                    let x = rect.left + p.x_norm * span_x;
                    let display_ms = if p.max_ms - p.avg_ms > 1.5 {
                        p.max_ms
                    } else {
                        p.avg_ms
                    };
                    let y = rect.bottom
                        - pad_v
                        - ((display_ms - min_ms) / range_ms).clamp(0.0, 1.0) * plot_h;
                    if idx == 0 {
                        first_x = x;
                        area_sink.BeginFigure(D2D_POINT_2F { x, y }, D2D1_FIGURE_BEGIN_FILLED);
                    } else {
                        area_sink.AddLine(D2D_POINT_2F { x, y });
                    }
                    last_x = x;
                }
                area_sink.AddLine(D2D_POINT_2F {
                    x: last_x,
                    y: rect.bottom,
                });
                area_sink.AddLine(D2D_POINT_2F {
                    x: first_x,
                    y: rect.bottom,
                });
                area_sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                area_sink.Close().map_err(RenderError::from_win)?;
                self.d2d_ctx
                    .FillGeometry(&area_path, brushes.graph_area, None);

                // 2. Min/max spike envelope band: ensures single-frame spikes are never lost.
                let env_path = self
                    .d2d_factory
                    .CreatePathGeometry()
                    .map_err(RenderError::from_win)?;
                let env_sink = env_path.Open().map_err(RenderError::from_win)?;
                for (idx, p) in points.iter().enumerate() {
                    let x = rect.left + p.x_norm * span_x;
                    let y_max = rect.bottom
                        - pad_v
                        - ((p.max_ms - min_ms) / range_ms).clamp(0.0, 1.0) * plot_h;
                    if idx == 0 {
                        env_sink
                            .BeginFigure(D2D_POINT_2F { x, y: y_max }, D2D1_FIGURE_BEGIN_FILLED);
                    } else {
                        env_sink.AddLine(D2D_POINT_2F { x, y: y_max });
                    }
                }
                for p in points.iter().rev() {
                    let x = rect.left + p.x_norm * span_x;
                    let y_min = rect.bottom
                        - pad_v
                        - ((p.min_ms - min_ms) / range_ms).clamp(0.0, 1.0) * plot_h;
                    env_sink.AddLine(D2D_POINT_2F { x, y: y_min });
                }
                env_sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                env_sink.Close().map_err(RenderError::from_win)?;
                self.d2d_ctx
                    .FillGeometry(&env_path, brushes.graph_env, None);

                // 3. Crisp neutral-white main frametime curve.
                let line_path = self
                    .d2d_factory
                    .CreatePathGeometry()
                    .map_err(RenderError::from_win)?;
                let line_sink = line_path.Open().map_err(RenderError::from_win)?;
                for (idx, p) in points.iter().enumerate() {
                    let x = rect.left + p.x_norm * span_x;
                    let display_ms = if p.max_ms - p.avg_ms > 1.5 {
                        p.max_ms
                    } else {
                        p.avg_ms
                    };
                    let y = rect.bottom
                        - pad_v
                        - ((display_ms - min_ms) / range_ms).clamp(0.0, 1.0) * plot_h;
                    if idx == 0 {
                        line_sink.BeginFigure(D2D_POINT_2F { x, y }, D2D1_FIGURE_BEGIN_HOLLOW);
                    } else {
                        line_sink.AddLine(D2D_POINT_2F { x, y });
                    }
                }
                line_sink.EndFigure(D2D1_FIGURE_END_OPEN);
                line_sink.Close().map_err(RenderError::from_win)?;
                self.d2d_ctx
                    .DrawGeometry(&line_path, brushes.graph_line, 1.4, None);
            }

            self.d2d_ctx.PopAxisAlignedClip();

            if show_scale_label {
                let label = format!("{max_ms:.0}ms");
                self.draw_text(
                    &label,
                    &self.font_micro,
                    rect.right - 40.0,
                    rect.top + 1.5,
                    35.0,
                    12.0,
                    brushes.muted,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                    true,
                )?;
            }
        }
        Ok(())
    }
}

struct Brushes<'a> {
    divider: &'a ID2D1SolidColorBrush,
    graph_bg: &'a ID2D1SolidColorBrush,
    graph_border: &'a ID2D1SolidColorBrush,
    track: &'a ID2D1SolidColorBrush,
    text: &'a ID2D1SolidColorBrush,
    secondary: &'a ID2D1SolidColorBrush,
    muted: &'a ID2D1SolidColorBrush,
    micro: &'a ID2D1SolidColorBrush,
    label: &'a ID2D1SolidColorBrush,
    cpu: &'a ID2D1SolidColorBrush,
    gpu: &'a ID2D1SolidColorBrush,
    uv_white: &'a ID2D1SolidColorBrush,
    stock_slate: &'a ID2D1SolidColorBrush,
    amber: &'a ID2D1SolidColorBrush,
    coral: &'a ID2D1SolidColorBrush,
    graph_line: &'a ID2D1SolidColorBrush,
    graph_area: &'a ID2D1SolidColorBrush,
    graph_env: &'a ID2D1SolidColorBrush,
}

/// Horizontal padding inside the Top Bar, each side (DIP).
const BAR_PAD_X: f32 = 14.0;
/// Width of a separator between Top Bar groups (DIP).
const BAR_SEP_W: f32 = 18.0;

#[derive(Clone, Copy)]
struct BarSlots {
    fps_num: f32,
    fps_unit: f32,
    ft: f32,
    temp: f32,
    usage: f32,
    power: f32,
    cpu_clk: f32,
    gpu_clk: f32,
    fan: f32,
    vram_tag: f32,
    ram_tag: f32,
    mem_val: f32,
    cpu_tag: f32,
    gpu_tag: f32,
    uv_tag: f32,
}

/// Width of the Top Bar's content (without the outer padding); `draw_horizontal` advances `x`
/// by exactly these amounts.
fn bar_content_width(
    vm: &HorizontalViewModel,
    s: &BarSlots,
    graph_enabled: bool,
    graph_w: f32,
    badge_label_w: f32,
) -> f32 {
    let mut frame_group_w = 0.0f32;
    if vm.fps_value.is_some() {
        frame_group_w += s.fps_num + 3.5 + s.fps_unit;
    }
    if vm.frametime_text.is_some() {
        if frame_group_w > 0.0 {
            frame_group_w += 6.0;
        }
        frame_group_w += s.ft;
    }
    if graph_enabled {
        if frame_group_w > 0.0 {
            frame_group_w += 9.0;
        }
        frame_group_w += graph_w;
    }

    let hw_w = |chip: &HorizontalHwChip, tag_w: f32, clk_w: f32| -> f32 {
        let mut w = 7.0 + tag_w + 5.0;
        let mut first = true;
        for (present, sw) in [
            (chip.temp.is_some(), s.temp),
            (chip.usage.is_some(), s.usage),
            (chip.power.is_some(), s.power),
            (chip.clock.is_some(), clk_w),
            (chip.fan.is_some(), s.fan),
        ] {
            if present {
                if !first {
                    w += 4.5;
                }
                w += sw;
                first = false;
            }
        }
        w
    };
    let cpu_w = vm
        .cpu
        .as_ref()
        .map_or(0.0, |c| hw_w(c, s.cpu_tag, s.cpu_clk));
    let gpu_w = vm
        .gpu
        .as_ref()
        .map_or(0.0, |g| hw_w(g, s.gpu_tag, s.gpu_clk));
    let mut mem_w = 0.0f32;
    if vm.vram.is_some() {
        mem_w += s.vram_tag + 4.5 + s.mem_val;
    }
    if vm.ram.is_some() {
        if mem_w > 0.0 {
            mem_w += 9.0;
        }
        mem_w += s.ram_tag + 4.5 + s.mem_val;
    }
    let badge_w = if vm.badge.is_some() {
        7.0 + s.uv_tag + 5.5 + badge_label_w
    } else {
        0.0
    };

    let groups = [frame_group_w, cpu_w, gpu_w, mem_w, badge_w];
    let active = groups.iter().filter(|&&w| w > 0.0).count();
    groups.iter().sum::<f32>() + active.saturating_sub(1) as f32 * BAR_SEP_W
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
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

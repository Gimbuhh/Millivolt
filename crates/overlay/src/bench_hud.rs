//! The Cold Current window's header and status strip, painted with Direct2D and
//! DirectWrite on a WARP (software) device. Software drawing keeps the text independent of the
//! graphics card under test: a driver reset can't take it down, and it adds no GPU load beyond
//! one small texture upload per change.
//!
//! [`BenchHudPainter::paint`] returns one premultiplied BGRA image holding the parts that are
//! visible, plus where each part goes in the window and where its buttons are. The workload
//! blends the parts over the scene.

use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_FLAT, D2D1_DASH_STYLE_SOLID,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_LINE_JOIN_ROUND,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_MAP_OPTIONS_READ, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES1, D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
    ID2D1Brush, ID2D1DeviceContext, ID2D1Factory1, ID2D1PathGeometry, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    IDWriteTextLayout, IDWriteTypography,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::Interface;

use crate::renderer::{RenderError, create_text_format, resolve_ui_font_family};

/// Theme colours (`apps/desktop/src/theme.rs`).
const APP_BG: u32 = 0x080A0E;
const TEXT_STRONG: u32 = 0xEEF3FB;
const TEXT: u32 = 0xE2EAF6;
const SECTION: u32 = 0xACB8CA;
const CORAL: u32 = 0xF87171;
const CORAL_SOFT: u32 = 0xFCA5A5;
const WHITE: u32 = 0xFFFFFF;

/// Layout in DIPs.
const INSET_X: f32 = 16.0;
const INSET_Y: f32 = 14.0;
const HEADER_PANEL_H: f32 = 42.0;
const HEADER_H: f32 = INSET_Y + HEADER_PANEL_H + 4.0;
const STRIP_PAD_X: f32 = 18.0;
const STRIP_PAD_Y: f32 = 12.0;
const METRICS_H: f32 = 36.0;
const STRIP_H: f32 = STRIP_PAD_Y * 2.0 + METRICS_H + 10.0 + 3.0 + 10.0 + 16.0;
const FOOTER_H: f32 = 4.0 + STRIP_H + INSET_Y;
const BUTTON_H: f32 = 30.0;
const RADIUS: f32 = 8.0;

/// A header button.
#[derive(Clone, Debug, PartialEq)]
pub struct HudButton {
    pub id: u32,
    pub label: String,
    /// Coral, for Stop.
    pub danger: bool,
}

/// Everything the HUD shows.
#[derive(Clone, Debug, PartialEq)]
pub struct HudContent {
    pub title: String,
    pub profile: String,
    pub buttons: Vec<HudButton>,
    pub hovered: Option<u32>,
    /// `(label, value)` pairs, left to right.
    pub metrics: Vec<(String, String)>,
    /// 0.0–1.0.
    pub progress: f32,
    /// `0xRRGGBB` of the progress bar and the phase.
    pub accent: u32,
    pub phase: String,
    pub remaining: String,
}

/// One part of the image and where it goes in the window, in pixels: `[x, y, width, height]`
/// in the image, and the top-left corner in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudPart {
    pub src: [u32; 4],
    pub dst: [i32; 2],
}

/// A painted HUD: premultiplied BGRA, top row first.
pub struct HudImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub parts: Vec<HudPart>,
    /// Button regions in window pixels: `(id, [left, top, right, bottom])`.
    pub buttons: Vec<(u32, [i32; 4])>,
}

pub struct BenchHudPainter {
    _d3d: ID3D11Device,
    ctx: ID2D1DeviceContext,
    dwrite: IDWriteFactory,
    tnum: IDWriteTypography,
    logo: [ID2D1PathGeometry; 2],
    logo_stroke: ID2D1StrokeStyle,
    font_title: IDWriteTextFormat,
    font_profile: IDWriteTextFormat,
    font_button: IDWriteTextFormat,
    font_label: IDWriteTextFormat,
    font_value: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
}

fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha,
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

fn point(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

impl BenchHudPainter {
    pub fn new() -> Result<Self, RenderError> {
        let mut device: Option<ID3D11Device> = None;
        // SAFETY: Out-pointer is a valid local; the HRESULT is checked. COM objects are created
        // in dependency order and every HRESULT is checked.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .map_err(RenderError::from_win)?;
            let d3d = device.ok_or_else(|| RenderError::Graphics("no WARP device".into()))?;
            let dxgi: IDXGIDevice = d3d.cast().map_err(RenderError::from_win)?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(RenderError::from_win)?;
            let ctx = factory
                .CreateDevice(&dxgi)
                .and_then(|d| d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE))
                .map_err(RenderError::from_win)?;
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let dwrite: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).map_err(RenderError::from_win)?;
            let tnum = dwrite.CreateTypography().map_err(RenderError::from_win)?;
            tnum.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })
            .map_err(RenderError::from_win)?;
            let family = resolve_ui_font_family(&dwrite);
            let font = |weight, size| create_text_format(&dwrite, family, weight, size);
            let logo_stroke = factory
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
            Ok(Self {
                logo: logo_paths(&factory)?,
                logo_stroke,
                font_title: font(DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0)?,
                font_profile: font(DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
                font_button: font(DWRITE_FONT_WEIGHT_MEDIUM, 13.0)?,
                font_label: font(DWRITE_FONT_WEIGHT_NORMAL, 11.0)?,
                font_value: font(DWRITE_FONT_WEIGHT_SEMI_BOLD, 16.0)?,
                font_small: font(DWRITE_FONT_WEIGHT_NORMAL, 12.0)?,
                _d3d: d3d,
                ctx,
                dwrite,
                tnum,
            })
        }
    }

    /// Paints the HUD for a `width` × `height` pixel window at `scale` pixels per DIP.
    pub fn paint(
        &mut self,
        width: u32,
        height: u32,
        scale: f32,
        content: &HudContent,
    ) -> Result<HudImage, RenderError> {
        let scale = scale.clamp(0.5, 4.0);
        let px = |dip: f32| (dip * scale).ceil() as u32;
        let header_h = px(HEADER_H);
        let footer_h = px(FOOTER_H);
        let image_w = width.max(1);
        let image_h = header_h + footer_h;
        let parts = vec![
            HudPart {
                src: [0, 0, width, header_h],
                dst: [0, 0],
            },
            HudPart {
                src: [0, header_h, width, footer_h],
                dst: [0, height as i32 - footer_h as i32],
            },
        ];
        let dpi = 96.0 * scale;
        let format = D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        };
        let size = D2D_SIZE_U {
            width: image_w,
            height: image_h,
        };
        let mut buttons = Vec::new();
        // SAFETY: Valid COM objects; drawing happens between `BeginDraw` and `EndDraw`, the
        // target is unbound afterwards, and the readback bitmap stays mapped only while its rows
        // are copied (`pitch` and `image_h` bound every read).
        unsafe {
            let props = |options| D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: format,
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: options,
                ..Default::default()
            };
            let target = self
                .ctx
                .CreateBitmap(size, None, 0, &props(D2D1_BITMAP_OPTIONS_TARGET))
                .map_err(RenderError::from_win)?;
            let readback = self
                .ctx
                .CreateBitmap(
                    size,
                    None,
                    0,
                    &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW),
                )
                .map_err(RenderError::from_win)?;
            self.ctx.SetDpi(dpi, dpi);
            self.ctx.SetTarget(&target);
            self.ctx.BeginDraw();
            self.ctx.Clear(Some(&color(0, 0.0)));
            let width_dip = width as f32 / scale;
            let drawn = self
                .header(width_dip, content)
                .map(|hits| {
                    buttons = hits
                        .into_iter()
                        .map(|(id, r)| {
                            (
                                id,
                                [
                                    (r.left * scale).round() as i32,
                                    (r.top * scale).round() as i32,
                                    (r.right * scale).round() as i32,
                                    (r.bottom * scale).round() as i32,
                                ],
                            )
                        })
                        .collect();
                })
                .and_then(|_| {
                    self.ctx
                        .SetTransform(&Matrix3x2::translation(0.0, header_h as f32 / scale));
                    if content.metrics.is_empty() {
                        Ok(())
                    } else {
                        self.footer(width_dip, content)
                    }
                });
            self.ctx.SetTransform(&Matrix3x2::identity());
            let ended = self.ctx.EndDraw(None, None).map_err(RenderError::from_win);
            self.ctx.SetTarget(None);
            drawn?;
            ended?;
            readback
                .CopyFromBitmap(None, &target, None)
                .map_err(RenderError::from_win)?;
            let mapped = readback
                .Map(D2D1_MAP_OPTIONS_READ)
                .map_err(RenderError::from_win)?;
            let row = image_w as usize * 4;
            let mut bgra = Vec::with_capacity(row * image_h as usize);
            if !mapped.bits.is_null() {
                for y in 0..image_h as usize {
                    bgra.extend_from_slice(std::slice::from_raw_parts(
                        mapped.bits.add(y * mapped.pitch as usize),
                        row,
                    ));
                }
            }
            let _ = readback.Unmap();
            if bgra.len() != row * image_h as usize {
                return Err(RenderError::Graphics("the HUD readback was empty".into()));
            }
            Ok(HudImage {
                width: image_w,
                height: image_h,
                bgra,
                parts,
                buttons,
            })
        }
    }

    fn brush(&self, rgb: u32, alpha: f32) -> Result<ID2D1Brush, RenderError> {
        // SAFETY: `self.ctx` is a valid device context.
        unsafe {
            self.ctx
                .CreateSolidColorBrush(&color(rgb, alpha), None)
                .and_then(|b| b.cast())
                .map_err(RenderError::from_win)
        }
    }

    fn fill(&self, r: D2D_RECT_F, radius: f32, rgb: u32, alpha: f32) -> Result<(), RenderError> {
        let brush = self.brush(rgb, alpha)?;
        // SAFETY: Called between `BeginDraw` and `EndDraw`.
        unsafe {
            self.ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn layout(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        max_w: f32,
        max_h: f32,
        align: DWRITE_TEXT_ALIGNMENT,
        tabular: bool,
        ellipsis: bool,
    ) -> Result<IDWriteTextLayout, RenderError> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: Valid DirectWrite objects; `wide` outlives the call.
        unsafe {
            let layout = self
                .dwrite
                .CreateTextLayout(&wide, format, max_w.max(1.0), max_h.max(1.0))
                .map_err(RenderError::from_win)?;
            let _ = layout.SetTextAlignment(align);
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if tabular && !wide.is_empty() {
                let _ = layout.SetTypography(
                    &self.tnum,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    },
                );
            }
            if ellipsis && let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(format) {
                let _ = layout.SetTrimming(
                    &DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    },
                    &sign,
                );
            }
            Ok(layout)
        }
    }

    fn width(&self, text: &str, format: &IDWriteTextFormat) -> Result<f32, RenderError> {
        let layout = self.layout(
            text,
            format,
            4096.0,
            64.0,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
            false,
        )?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: `layout` is valid; `metrics` is a valid out-pointer.
        unsafe { layout.GetMetrics(&mut metrics) }.map_err(RenderError::from_win)?;
        Ok(metrics.widthIncludingTrailingWhitespace.ceil())
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        r: D2D_RECT_F,
        rgb: u32,
        align: DWRITE_TEXT_ALIGNMENT,
        tabular: bool,
        ellipsis: bool,
    ) -> Result<(), RenderError> {
        if text.is_empty() || r.right <= r.left {
            return Ok(());
        }
        let layout = self.layout(
            text,
            format,
            r.right - r.left,
            r.bottom - r.top,
            align,
            tabular,
            ellipsis,
        )?;
        let brush = self.brush(rgb, 1.0)?;
        // SAFETY: Called between `BeginDraw` and `EndDraw`.
        unsafe {
            self.ctx.DrawTextLayout(
                point(r.left.round(), r.top.round()),
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
        Ok(())
    }

    /// Logo, name and profile on the left; the buttons on the right. Returns the button rects.
    fn header(
        &self,
        width: f32,
        content: &HudContent,
    ) -> Result<Vec<(u32, D2D_RECT_F)>, RenderError> {
        let top = INSET_Y;
        let bottom = top + HEADER_PANEL_H;
        // Buttons, right to left.
        let mut widths = Vec::new();
        for b in &content.buttons {
            widths.push(self.width(&b.label, &self.font_button)? + 24.0);
        }
        let buttons_w = widths.iter().sum::<f32>() + 8.0 * widths.len().saturating_sub(1) as f32;
        let mut hits = Vec::new();
        if !content.buttons.is_empty() {
            let panel = rect(
                width - INSET_X - buttons_w - 12.0,
                top,
                width - INSET_X,
                bottom,
            );
            self.fill(panel, RADIUS, APP_BG, 0.92)?;
            let mut x = panel.left + 6.0;
            let y = top + (HEADER_PANEL_H - BUTTON_H) / 2.0;
            for (b, w) in content.buttons.iter().zip(widths) {
                let r = rect(x, y, x + w, y + BUTTON_H);
                let hover = content.hovered == Some(b.id);
                let (bg, alpha, fg) = if b.danger {
                    (CORAL, if hover { 0.24 } else { 0.14 }, CORAL_SOFT)
                } else {
                    (WHITE, if hover { 0.11 } else { 0.07 }, TEXT)
                };
                self.fill(r, RADIUS, bg, alpha)?;
                self.text(
                    &b.label,
                    &self.font_button,
                    r,
                    fg,
                    windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER,
                    false,
                    false,
                )?;
                hits.push((b.id, r));
                x += w + 8.0;
            }
        }
        if content.title.is_empty() || width - buttons_w < 180. {
            return Ok(hits);
        }
        // Logo panel.
        let left = INSET_X;
        let room = width - INSET_X * 2.0 - buttons_w - 12.0 - 16.0;
        let title_w = self.width(&content.title, &self.font_title)?;
        let profile_w = if content.profile.is_empty() {
            0.0
        } else {
            self.width(&content.profile, &self.font_profile)?.min(230.0)
        };
        let logo_w = 32.0;
        let mut panel_w = 14.0 + logo_w + 12.0 + title_w + 14.0;
        if profile_w > 0.0 {
            panel_w += 12.0 + profile_w;
        }
        let panel_w = panel_w.min(room.max(14.0 + logo_w + 14.0));
        self.fill(rect(left, top, left + panel_w, bottom), RADIUS, APP_BG, 0.9)?;
        self.draw_logo(left + 14.0, top + (HEADER_PANEL_H - 17.2) / 2.0, logo_w)?;
        let text_left = left + 14.0 + logo_w + 12.0;
        let text_right = left + panel_w - 14.0;
        self.text(
            &content.title,
            &self.font_title,
            rect(text_left, top, text_right, bottom),
            TEXT_STRONG,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
            true,
        )?;
        if profile_w > 0.0 {
            let profile_left = text_left + title_w + 12.0;
            self.text(
                &content.profile,
                &self.font_profile,
                rect(profile_left, top, text_right, bottom),
                SECTION,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
                true,
            )?;
        }
        Ok(hits)
    }

    /// The `mV` mark from `apps/desktop/icons/src/app-icon.svg`, `width` DIPs wide.
    fn draw_logo(&self, x: f32, y: f32, width: f32) -> Result<(), RenderError> {
        // The mark's viewBox is `38 80 186 99`.
        let s = width / 186.0;
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: color(0xACD8FF, 1.0),
            },
            D2D1_GRADIENT_STOP {
                position: 0.55,
                color: color(0xA0CFFF, 1.0),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: color(0x89B9FF, 1.0),
            },
        ];
        // SAFETY: Called between `BeginDraw` and `EndDraw`; the transform is restored after.
        unsafe {
            let mut previous = Matrix3x2::default();
            self.ctx.GetTransform(&mut previous);
            let local = Matrix3x2 {
                M11: s,
                M12: 0.0,
                M21: 0.0,
                M22: s,
                M31: x - 38.0 * s,
                M32: y - 80.0 * s,
            };
            self.ctx.SetTransform(&(local * previous));
            // The `ID2D1RenderTarget` overload (the device context adds a six-argument one).
            let collection = std::ops::Deref::deref(&self.ctx)
                .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                .map_err(RenderError::from_win)?;
            let brush = self
                .ctx
                .CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: point(40.0, 128.0),
                        endPoint: point(216.0, 128.0),
                    },
                    None,
                    &collection,
                )
                .map_err(RenderError::from_win)?;
            self.ctx.PushAxisAlignedClip(
                &rect(0.0, 83.0, 256.0, 193.0),
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
            for path in &self.logo {
                self.ctx.DrawGeometry(path, &brush, 15.5, &self.logo_stroke);
            }
            self.ctx.PopAxisAlignedClip();
            self.ctx.SetTransform(&previous);
        }
        Ok(())
    }

    /// Readings, progress bar, phase and time left.
    fn footer(&self, width: f32, content: &HudContent) -> Result<(), RenderError> {
        // Compact hugs the corner. Cinematic leaves the scene visible on both sides.
        let available = width - 2. * INSET_X;
        let span = match content.metrics.len() {
            1 => available.min(320.),
            3 => available.min(590.),
            _ => available,
        };
        let left = if content.metrics.len() == 1 {
            INSET_X
        } else {
            (width - span) * 0.5
        };
        let right = left + span;
        let top = 4.0;
        self.fill(rect(left, top, right, top + STRIP_H), RADIUS, APP_BG, 0.92)?;
        let inner_l = left + STRIP_PAD_X;
        let inner_r = right - STRIP_PAD_X;
        let y = top + STRIP_PAD_Y;
        // Readings spread evenly, first and last flush with the edges.
        let mut widths = Vec::new();
        for (label, value) in &content.metrics {
            widths.push(
                self.width(label, &self.font_label)?
                    .max(self.width(value, &self.font_value)?),
            );
        }
        let gaps = widths.len().saturating_sub(1).max(1) as f32;
        let gap = ((inner_r - inner_l) - widths.iter().sum::<f32>()).max(0.0) / gaps;
        let mut x = inner_l;
        for ((label, value), w) in content.metrics.iter().zip(&widths) {
            self.text(
                label,
                &self.font_label,
                rect(x, y, x + w + 1.0, y + 15.0),
                SECTION,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
                false,
            )?;
            self.text(
                value,
                &self.font_value,
                rect(x, y + 15.0, x + w + 1.0, y + METRICS_H),
                TEXT_STRONG,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                true,
                false,
            )?;
            x += w + gap;
        }
        // Progress bar.
        let bar_y = y + METRICS_H + 10.0;
        self.fill(
            rect(inner_l, bar_y, inner_r, bar_y + 3.0),
            1.5,
            SECTION,
            0.25,
        )?;
        let fraction = content.progress.clamp(0.0, 1.0);
        if fraction > 0.0 {
            self.fill(
                rect(
                    inner_l,
                    bar_y,
                    inner_l + (inner_r - inner_l) * fraction,
                    bar_y + 3.0,
                ),
                1.5,
                content.accent,
                1.0,
            )?;
        }
        let text_y = bar_y + 3.0 + 10.0;
        let half = (inner_r - inner_l) / 2.0;
        self.text(
            &content.phase,
            &self.font_small,
            rect(inner_l, text_y, inner_l + half, text_y + 16.0),
            content.accent,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
            true,
        )?;
        self.text(
            &content.remaining,
            &self.font_small,
            rect(inner_l + half, text_y, inner_r, text_y + 16.0),
            TEXT_STRONG,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
            true,
            false,
        )
    }
}

/// The two stroked paths of the `mV` mark, in the SVG's coordinates.
pub(crate) fn logo_paths(factory: &ID2D1Factory1) -> Result<[ID2D1PathGeometry; 2], RenderError> {
    let arc = |x: f32, y: f32| D2D1_ARC_SEGMENT {
        point: point(x, y),
        size: D2D_SIZE_F {
            width: 25.5,
            height: 25.5,
        },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    // SAFETY: Valid factory; each sink is closed before the geometry is returned.
    unsafe {
        let m = factory
            .CreatePathGeometry()
            .map_err(RenderError::from_win)?;
        let sink = m.Open().map_err(RenderError::from_win)?;
        // M 48 176 L 48 117 A 25.5 25.5 0 0 1 99 117 L 99 176
        sink.BeginFigure(point(48.0, 176.0), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLine(point(48.0, 117.0));
        sink.AddArc(&arc(99.0, 117.0));
        sink.AddLine(point(99.0, 176.0));
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        // M 99 117 A 25.5 25.5 0 0 1 148 106 L 155.5 124.5
        sink.BeginFigure(point(99.0, 117.0), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&arc(148.0, 106.0));
        sink.AddLine(point(155.5, 124.5));
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close().map_err(RenderError::from_win)?;
        let v = factory
            .CreatePathGeometry()
            .map_err(RenderError::from_win)?;
        let sink = v.Open().map_err(RenderError::from_win)?;
        // M 159.5 134 L 175.5 171 L 214 78
        sink.BeginFigure(point(159.5, 134.0), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLine(point(175.5, 171.0));
        sink.AddLine(point(214.0, 78.0));
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close().map_err(RenderError::from_win)?;
        Ok([m.into(), v.into()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content() -> HudContent {
        HudContent {
            title: "Cold Current".into(),
            profile: "Everyday".into(),
            buttons: vec![
                HudButton {
                    id: 1,
                    label: "Fullscreen".into(),
                    danger: false,
                },
                HudButton {
                    id: 3,
                    label: "Stop".into(),
                    danger: true,
                },
            ],
            hovered: Some(3),
            metrics: vec![("Clock".into(), "2805 MHz".into())],
            progress: 0.4,
            accent: 0xACD8FF,
            phase: "Sustained load".into(),
            remaining: "4:12 left".into(),
        }
    }

    /// Software drawing only (WARP), so it runs without a graphics card.
    #[test]
    fn paints_every_part_and_places_the_buttons_in_the_header() {
        let mut painter = BenchHudPainter::new().expect("WARP Direct2D");
        let image = painter.paint(1280, 720, 1.0, &content()).unwrap();
        assert_eq!(image.bgra.len(), (image.width * image.height * 4) as usize);
        assert_eq!(image.parts.len(), 2);
        // The footer sits at the bottom of the window.
        let footer = image.parts[1];
        assert_eq!(footer.dst[1] + footer.src[3] as i32, 720);
        assert_eq!(image.buttons.len(), 2);
        let stop = image.buttons[1].1;
        assert!(stop[2] <= 1280 - 16 && stop[1] >= 14 && stop[3] as u32 <= image.parts[0].src[3]);
        // Something was drawn, and the scene shows through the gaps.
        assert!(image.bgra.chunks(4).any(|p| p[3] == 0));
        assert!(image.bgra.chunks(4).any(|p| p[3] > 200));
        let scaled = painter.paint(1280, 720, 1.5, &content()).unwrap();
        assert_eq!(scaled.parts.len(), 2);
        assert_eq!(scaled.width, 1280);
    }
}

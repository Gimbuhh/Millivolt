//! Colour tokens for the desktop UI. The palette is Millivolt's brand palette; the neutral greys and
//! the GPU/CPU accents match the native overlay so the in-app preview looks like the real HUD.

use std::sync::OnceLock;

use gpui::{App, Hsla, Rgba, SharedString, rgb};

static UI_FONT: OnceLock<SharedString> = OnceLock::new();

/// Half the gap between the UI font's line box and its cap height, per pixel of font size
/// (see [`cap_centered_line_height`]), measured at start-up.
static CAP_LIFT_PER_PX: OnceLock<f32> = OnceLock::new();

/// Segoe UI's ratio, used until [`init_ui_font`] has measured the font (0.70 px at 11 px).
const DEFAULT_CAP_LIFT_PER_PX: f32 = 0.064;

/// Picks the UI font once at start-up: Windows 11's "Segoe UI Variable Text" (the optical size
/// drawn for 9-20 pt, noticeably crisper at small sizes) when installed, else "Segoe UI".
pub fn init_ui_font(cx: &App) {
    let variable = "Segoe UI Variable Text";
    let family = if cx
        .text_system()
        .all_font_names()
        .iter()
        .any(|name| name == variable)
    {
        variable
    } else {
        "Segoe UI"
    };
    let _ = UI_FONT.set(family.into());

    let ts = cx.text_system();
    let font_id = ts.resolve_font(&gpui::font(family));
    let size = gpui::px(100.);
    let lift =
        (ts.ascent(font_id, size) - ts.descent(font_id, size).abs() - ts.cap_height(font_id, size))
            / 2.;
    let per_px = lift / size;
    if per_px.is_finite() && (0.0..0.2).contains(&per_px) {
        let _ = CAP_LIFT_PER_PX.set(per_px);
    }
}

/// Line height that centres a single line's capitals and digits in a box of `box_height` px.
///
/// GPUI puts the baseline `(line height - ascent - descent) / 2 + ascent` below the top of the
/// line, which centres the font's whole line box, not its letters: capitals and digits span only
/// the baseline to the cap height, so a label sits `(ascent - descent - cap height) / 2` low
/// (about 0.7 px for 11 px Segoe UI). A line box `box_height - 2 * that` tall, starting at the
/// top of the box, puts the cap height's middle exactly at the box's middle. Moving the label
/// instead doesn't work: GPUI snaps box edges and glyph baselines to whole pixels, so a fractional
/// offset is rounded twice.
pub fn cap_centered_line_height(font_size: f32, box_height: f32) -> gpui::Pixels {
    let per_px = CAP_LIFT_PER_PX
        .get()
        .copied()
        .unwrap_or(DEFAULT_CAP_LIFT_PER_PX);
    gpui::px(box_height - 2. * font_size * per_px)
}

/// The UI font family chosen by [`init_ui_font`].
pub fn ui_font() -> SharedString {
    UI_FONT.get().cloned().unwrap_or_else(|| "Segoe UI".into())
}

/// Window background when Mica is unavailable (and the base tint over Mica).
pub const APP_BG: u32 = 0x0D1015;
/// Alpha of [`APP_BG`] painted over the Mica backdrop: enough to keep the obsidian look while
/// still letting the wallpaper tint show through.
pub const MICA_TINT: f32 = 0.62;
/// Grouped-list card fill.
pub const CARD: u32 = 0x161B23;
/// Field / inset fill (text fields, segmented control track).
pub const INSET: u32 = 0x0E1217;
pub const TEXT: u32 = 0xE4E8EE;
pub const TEXT_STRONG: u32 = 0xF1F4F7;
pub const TEXT_SOFT: u32 = 0xC9D1DB;
pub const MUTED: u32 = 0x8B95A4;
pub const FAINT: u32 = 0x5C6573;
pub const SECTION: u32 = 0xAEB7C3;
pub const GPU_ACCENT: u32 = 0x7CA6C9;
pub const CPU_ACCENT: u32 = 0x9A96B8;
pub const MEM_ACCENT: u32 = 0x8FA3B8;
pub const CYAN: u32 = 0x38BDF8;
pub const MINT: u32 = 0x34D399;
pub const AMBER: u32 = 0xF59E0B;
pub const AMBER_TEXT: u32 = 0xFDE68A;
pub const CORAL: u32 = 0xF87171;
pub const CORAL_SOFT: u32 = 0xFCA5A5;
pub const SLATE: u32 = 0x94A3B8;
/// Windows 11 caption close-button hover red.
pub const CLOSE_RED: u32 = 0xC42B1C;

/// Opaque colour from a `0xRRGGBB` value.
pub fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// `0xRRGGBB` with an alpha in `0.0..=1.0`.
pub fn ca(hex: u32, alpha: f32) -> Hsla {
    let mut color: Rgba = rgb(hex);
    color.a = alpha;
    color.into()
}

/// White at the given alpha (hairlines, hover fills).
pub fn white(alpha: f32) -> Hsla {
    ca(0xFFFFFF, alpha)
}

/// Hairline used between rows and around cards.
pub fn line() -> Hsla {
    white(0.065)
}

/// Slightly stronger hairline (hover borders, segmented separators).
pub fn line_strong() -> Hsla {
    white(0.11)
}

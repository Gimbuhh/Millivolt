//! Colour tokens for the desktop UI. The palette is Millivolt's brand palette; the neutral greys and
//! the GPU/CPU accents match the native overlay so the in-app preview looks like the real HUD.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{App, Background, Hsla, Pixels, Rgba, SharedString, px, rgb};
use millivolt_shared::AppTheme;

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

/// Active desktop theme (always read and written on the GPUI UI thread).
static ACTIVE_THEME: AtomicU8 = AtomicU8::new(0);

fn theme_to_u8(theme: AppTheme) -> u8 {
    match theme {
        AppTheme::Glacial => 0,
        AppTheme::Graphite => 1,
        AppTheme::Obsidian => 2,
        AppTheme::Classic => 3,
    }
}

fn theme_from_u8(v: u8) -> AppTheme {
    match v {
        1 => AppTheme::Graphite,
        2 => AppTheme::Obsidian,
        3 => AppTheme::Classic,
        _ => AppTheme::Glacial,
    }
}

/// Set the theme used for subsequent UI rendering.
pub fn set_active_theme(theme: AppTheme) {
    ACTIVE_THEME.store(theme_to_u8(theme), Ordering::Relaxed);
}

/// Currently active desktop theme.
pub fn active_theme() -> AppTheme {
    theme_from_u8(ACTIVE_THEME.load(Ordering::Relaxed))
}

/// Colour, surface and control-shape tokens for one desktop theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub app_bg: u32,
    pub mica_tint: f32,
    pub card: u32,
    pub card_alpha: f32,
    pub inset: u32,
    pub sidebar_bg: u32,
    pub sidebar_alpha: f32,
    pub menu_bg: u32,
    pub notice_bg: u32,
    pub tooltip_bg: u32,
    pub text: u32,
    pub text_strong: u32,
    pub text_soft: u32,
    pub muted: u32,
    pub faint: u32,
    pub section: u32,
    pub gpu_accent: u32,
    pub cpu_accent: u32,
    pub cyan: u32,
    pub mint: u32,
    pub line_hex: u32,
    pub line_alpha: f32,
    pub line_strong_hex: u32,
    pub line_strong_alpha: f32,
    pub card_radius: f32,
    pub control_radius: f32,
    pub goal_radius: f32,
    pub primary_hover: u32,
    pub primary_text: u32,
    pub secondary_hover_hex: u32,
    pub secondary_hover_alpha: f32,
    pub glacial_logo: bool,
    pub show_wire: bool,
    pub wire_start: u32,
    pub wire_end: u32,
    pub wire_alpha: f32,
}

const GLACIAL_PALETTE: Palette = Palette {
    app_bg: 0x080A0E,
    mica_tint: 0.91,
    card: 0x121A26,
    card_alpha: 0.68,
    inset: 0x090E16,
    sidebar_bg: 0x111720,
    sidebar_alpha: 0.55,
    menu_bg: 0x171C24,
    notice_bg: 0x1F2630,
    tooltip_bg: 0x1E242E,
    text: 0xE2EAF6,
    text_strong: 0xEEF3FB,
    text_soft: 0xC2CFE1,
    muted: 0xACB8CA,
    faint: 0x899BB4,
    section: 0xD9E6F8,
    gpu_accent: 0x9CDAFF,
    cpu_accent: 0xCAB9FF,
    cyan: 0xACD8FF,
    mint: 0x68DCC1,
    line_hex: 0xC8DFFF,
    line_alpha: 0.105,
    line_strong_hex: 0xC8DFFF,
    line_strong_alpha: 0.24,
    card_radius: 16.,
    control_radius: 999.,
    goal_radius: 20.,
    primary_hover: 0xC9E8FF,
    primary_text: 0x04202D,
    secondary_hover_hex: 0x324760,
    secondary_hover_alpha: 1.0,
    glacial_logo: true,
    show_wire: true,
    wire_start: 0x689BFF,
    wire_end: 0xC4E8FF,
    wire_alpha: 1.0,
};

const GRAPHITE_PALETTE: Palette = Palette {
    app_bg: 0x15181D,
    mica_tint: 0.96,
    card: 0x1E2229,
    card_alpha: 0.88,
    inset: 0x0E1217,
    sidebar_bg: 0x111419,
    sidebar_alpha: 0.72,
    menu_bg: 0x1E2229,
    notice_bg: 0x232831,
    tooltip_bg: 0x232831,
    text: 0xE4E8EE,
    text_strong: 0xF1F4F7,
    text_soft: 0xC9D1DB,
    muted: 0xB9C1CD,
    faint: 0xA1ABB9,
    section: 0xC2CAD6,
    gpu_accent: 0x7CA6C9,
    cpu_accent: 0x9A96B8,
    cyan: 0x76CFF8,
    mint: 0x34D399,
    line_hex: 0xFFFFFF,
    line_alpha: 0.095,
    line_strong_hex: 0xFFFFFF,
    line_strong_alpha: 0.14,
    card_radius: 12.,
    control_radius: 8.,
    goal_radius: 12.,
    primary_hover: 0x95DCFA,
    primary_text: 0x04202D,
    secondary_hover_hex: 0xFFFFFF,
    secondary_hover_alpha: 0.12,
    glacial_logo: false,
    show_wire: true,
    wire_start: 0x4E85B3,
    wire_end: 0x76CFF8,
    wire_alpha: 0.62,
};

const OBSIDIAN_PALETTE: Palette = Palette {
    app_bg: 0x0D1015,
    mica_tint: 0.62,
    card: 0x161B23,
    card_alpha: 0.78,
    inset: 0x0E1217,
    sidebar_bg: 0x0A0D12,
    sidebar_alpha: 0.48,
    menu_bg: 0x171C24,
    notice_bg: 0x1F2630,
    tooltip_bg: 0x1E242E,
    text: 0xE4E8EE,
    text_strong: 0xF1F4F7,
    text_soft: 0xC9D1DB,
    muted: 0x8B95A4,
    faint: 0x7C8796,
    section: 0xAEB7C3,
    gpu_accent: 0x7CA6C9,
    cpu_accent: 0x9A96B8,
    cyan: 0x38BDF8,
    mint: 0x34D399,
    line_hex: 0xFFFFFF,
    line_alpha: 0.065,
    line_strong_hex: 0xFFFFFF,
    line_strong_alpha: 0.11,
    card_radius: 12.,
    control_radius: 8.,
    goal_radius: 12.,
    primary_hover: 0x5CCBF9,
    primary_text: 0x04202D,
    secondary_hover_hex: 0xFFFFFF,
    secondary_hover_alpha: 0.12,
    glacial_logo: false,
    show_wire: true,
    wire_start: 0x38BDF8,
    wire_end: 0x34D399,
    wire_alpha: 0.68,
};

const CLASSIC_PALETTE: Palette = Palette {
    app_bg: 0x0D1015,
    mica_tint: 0.62,
    card: 0x161B23,
    card_alpha: 0.78,
    inset: 0x0E1217,
    sidebar_bg: 0x0A0D12,
    sidebar_alpha: 0.48,
    menu_bg: 0x171C24,
    notice_bg: 0x1F2630,
    tooltip_bg: 0x1E242E,
    text: 0xE4E8EE,
    text_strong: 0xF1F4F7,
    text_soft: 0xC9D1DB,
    muted: 0x8B95A4,
    faint: 0x7C8796,
    section: 0xAEB7C3,
    gpu_accent: 0x7CA6C9,
    cpu_accent: 0x9A96B8,
    cyan: 0x38BDF8,
    mint: 0x34D399,
    line_hex: 0xFFFFFF,
    line_alpha: 0.065,
    line_strong_hex: 0xFFFFFF,
    line_strong_alpha: 0.11,
    card_radius: 12.,
    control_radius: 8.,
    goal_radius: 12.,
    primary_hover: 0x5CCBF9,
    primary_text: 0x04202D,
    secondary_hover_hex: 0xFFFFFF,
    secondary_hover_alpha: 0.12,
    glacial_logo: false,
    show_wire: false,
    wire_start: 0x38BDF8,
    wire_end: 0x34D399,
    wire_alpha: 0.0,
};

impl Palette {
    pub const fn for_theme(theme: AppTheme) -> &'static Self {
        match theme {
            AppTheme::Glacial => &GLACIAL_PALETTE,
            AppTheme::Graphite => &GRAPHITE_PALETTE,
            AppTheme::Obsidian => &OBSIDIAN_PALETTE,
            AppTheme::Classic => &CLASSIC_PALETTE,
        }
    }
}

/// Active theme's palette.
pub fn palette() -> &'static Palette {
    Palette::for_theme(active_theme())
}

/// Window background when Mica is unavailable (and the base tint over Mica).
pub fn app_bg() -> u32 {
    palette().app_bg
}

/// Alpha of [`app_bg`] painted over the Mica backdrop.
pub fn mica_tint() -> f32 {
    palette().mica_tint
}

/// Grouped-list card fill.
pub fn card() -> u32 {
    palette().card
}

/// Alpha for grouped-list cards.
pub fn card_alpha() -> f32 {
    palette().card_alpha
}

/// Field / inset fill (text fields, segmented control track).
pub fn inset() -> u32 {
    palette().inset
}

pub fn text() -> u32 {
    palette().text
}

pub fn text_strong() -> u32 {
    palette().text_strong
}

pub fn text_soft() -> u32 {
    palette().text_soft
}

pub fn muted() -> u32 {
    palette().muted
}

pub fn faint() -> u32 {
    palette().faint
}

pub fn section() -> u32 {
    palette().section
}

pub fn gpu_accent() -> u32 {
    palette().gpu_accent
}

pub fn cpu_accent() -> u32 {
    palette().cpu_accent
}

pub fn cyan() -> u32 {
    palette().cyan
}

pub fn mint() -> u32 {
    palette().mint
}

// Theme-invariant semantic constants.
pub const MEM_ACCENT: u32 = 0x8FA3B8;
pub const AMBER: u32 = 0xF59E0B;
pub const AMBER_TEXT: u32 = 0xFDE68A;
pub const CORAL: u32 = 0xF87171;
pub const CORAL_SOFT: u32 = 0xFCA5A5;
pub const SLATE: u32 = 0x94A3B8;
/// A switch that is on, in every theme. Glacial's and Graphite's pale selection blue looked
/// washed out on a filled track.
pub const SWITCH_ON: u32 = 0x38BDF8;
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
    let p = palette();
    ca(p.line_hex, p.line_alpha)
}

/// Slightly stronger hairline (hover borders, segmented separators).
pub fn line_strong() -> Hsla {
    let p = palette();
    ca(p.line_strong_hex, p.line_strong_alpha)
}

/// Sidebar translucent surface.
pub fn sidebar_bg() -> Hsla {
    let p = palette();
    ca(p.sidebar_bg, p.sidebar_alpha)
}

/// Corner radius for cards and banners.
pub fn card_radius() -> Pixels {
    px(palette().card_radius)
}

/// Corner radius for buttons, segmented tracks and sidebar nav items.
pub fn control_radius() -> Pixels {
    px(palette().control_radius)
}

/// Corner radius for inner segmented items (2 px tighter than the outer track, or pill).
pub fn control_inner_radius() -> Pixels {
    let r = palette().control_radius;
    px(if r >= 900. { r } else { (r - 2.).max(4.) })
}

/// Corner radius for Tuning goal rows.
pub fn goal_radius() -> Pixels {
    px(palette().goal_radius)
}

/// Selected surface for Trace glass (Glacial) or crisp elevated fill (Graphite / Obsidian / Classic).
pub fn glass() -> Background {
    match active_theme() {
        AppTheme::Glacial => gpui::linear_gradient(
            155.,
            gpui::linear_color_stop(c(0x31445E), 0.),
            gpui::linear_color_stop(c(0x152031), 0.78),
        ),
        AppTheme::Graphite => c(0x28303B).into(),
        AppTheme::Obsidian | AppTheme::Classic => ca(0x38BDF8, 0.14).into(),
    }
}

/// Primary button fill: ice gradient in Glacial, solid accent in other themes.
pub fn ice() -> Background {
    match active_theme() {
        AppTheme::Glacial => gpui::linear_gradient(
            155.,
            gpui::linear_color_stop(c(0xDBF0FF), 0.),
            gpui::linear_color_stop(c(0x97CAFF), 1.),
        ),
        AppTheme::Graphite => c(GRAPHITE_PALETTE.cyan).into(),
        AppTheme::Obsidian => c(OBSIDIAN_PALETTE.cyan).into(),
        AppTheme::Classic => c(CLASSIC_PALETTE.cyan).into(),
    }
}

/// Secondary button fill.
pub fn secondary_btn_bg() -> Background {
    match active_theme() {
        AppTheme::Glacial => glass(),
        AppTheme::Graphite => white(0.08).into(),
        AppTheme::Obsidian | AppTheme::Classic => white(0.07).into(),
    }
}

/// Secondary button border.
pub fn secondary_btn_border() -> Hsla {
    match active_theme() {
        AppTheme::Glacial => ca(cyan(), 0.32),
        AppTheme::Graphite => white(0.11),
        AppTheme::Obsidian | AppTheme::Classic => white(0.08),
    }
}

/// Secondary button hover fill.
pub fn secondary_btn_hover() -> Hsla {
    let p = palette();
    ca(p.secondary_hover_hex, p.secondary_hover_alpha)
}

/// Active segment fill inside a segmented control.
pub fn segmented_active_bg() -> Background {
    match active_theme() {
        AppTheme::Glacial => glass(),
        AppTheme::Graphite => c(0x28303B).into(),
        AppTheme::Obsidian | AppTheme::Classic => c(0x252D38).into(),
    }
}

/// Active border for sidebar nav pills and Tuning goal rows.
pub fn active_border() -> Hsla {
    match active_theme() {
        AppTheme::Glacial => ca(cyan(), 0.44),
        AppTheme::Graphite => white(0.12),
        AppTheme::Obsidian | AppTheme::Classic => ca(OBSIDIAN_PALETTE.cyan, 0.30),
    }
}

/// Subtle top-right ambient window glow (Glacial only).
pub fn ambient_glow() -> Option<Background> {
    match active_theme() {
        AppTheme::Glacial => Some(gpui::linear_gradient(
            215.,
            gpui::linear_color_stop(ca(0x254375, 0.42), 0.),
            gpui::linear_color_stop(ca(0x142035, 0.), 0.48),
        )),
        AppTheme::Graphite | AppTheme::Obsidian | AppTheme::Classic => None,
    }
}

/// Wire surface gradient endpoints and alpha scale for the Tuning hero.
pub fn wire_stops() -> (u32, u32, f32) {
    let p = palette();
    (p.wire_start, p.wire_end, p.wire_alpha)
}

pub fn menu_bg() -> Hsla {
    c(palette().menu_bg)
}

pub fn notice_bg() -> Hsla {
    c(palette().notice_bg)
}

pub fn tooltip_bg() -> Hsla {
    c(palette().tooltip_bg)
}

/// Short human-readable label for Settings.
pub fn theme_label(theme: AppTheme) -> &'static str {
    match theme {
        AppTheme::Glacial => "Glacial",
        AppTheme::Graphite => "Graphite",
        AppTheme::Obsidian => "Obsidian",
        AppTheme::Classic => "Classic",
    }
}

/// One-line description shown under the App theme setting.
pub fn theme_description(theme: AppTheme) -> &'static str {
    match theme {
        AppTheme::Glacial => "Near-black surfaces, ice-blue glass and ambient glow.",
        AppTheme::Graphite => "Neutral charcoal surfaces with high-contrast text.",
        AppTheme::Obsidian => "Dark surfaces with cyan and mint accents.",
        AppTheme::Classic => "The original look with Mica, crisp cards and a plain status panel.",
    }
}

/// One-line description shown under the Overlay theme setting.
pub fn overlay_theme_description(choice: Option<AppTheme>) -> &'static str {
    match choice {
        None => "Follows the app theme.",
        Some(AppTheme::Glacial) => "Near-black slate card with subtle cool accents.",
        Some(AppTheme::Graphite) => "Neutral charcoal card with soft cyan accents.",
        Some(AppTheme::Obsidian | AppTheme::Classic) => {
            "Smoked obsidian glass with neutral white graph."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palettes_match_each_themes_visual_identity() {
        let g = Palette::for_theme(AppTheme::Glacial);
        let gr = Palette::for_theme(AppTheme::Graphite);
        let ob = Palette::for_theme(AppTheme::Obsidian);
        let cl = Palette::for_theme(AppTheme::Classic);

        assert_eq!(g.app_bg, 0x080A0E);
        assert!(g.glacial_logo);
        assert!(g.show_wire);
        assert!(g.control_radius > 500.);

        assert_eq!(gr.app_bg, 0x15181D);
        assert_eq!(gr.cyan, 0x76CFF8);
        assert!(!gr.glacial_logo);
        assert!(gr.show_wire);
        assert_eq!(gr.control_radius, 8.);

        assert_eq!(ob.app_bg, 0x0D1015);
        assert_eq!(ob.cyan, 0x38BDF8);
        assert_eq!(ob.mint, 0x34D399);
        assert!(!ob.glacial_logo);
        assert!(ob.show_wire);

        assert_eq!(cl.app_bg, 0x0D1015);
        assert_eq!(cl.mica_tint, 0.62);
        assert_eq!(cl.cyan, 0x38BDF8);
        assert_eq!(cl.mint, 0x34D399);
        assert!(!cl.glacial_logo);
        assert!(!cl.show_wire);
    }
}

//! Colour tokens for the desktop UI. The palette is Millivolt's brand palette; the neutral greys and
//! the GPU/CPU accents match the native overlay so the in-app preview looks like the real HUD.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{App, Background, Hsla, Pixels, Rgba, SharedString, px, rgb};
use millivolt_shared::{AppAccent, AppTheme};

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

pub fn set_active_theme(theme: AppTheme, accent: AppAccent) {
    ACTIVE_THEME.store(
        (accent as u8) * 2 + u8::from(theme == AppTheme::Light),
        Ordering::Relaxed,
    );
}

pub fn appearance_index() -> usize {
    usize::from(ACTIVE_THEME.load(Ordering::Relaxed))
}

pub fn active_theme() -> AppTheme {
    if appearance_index() % 2 == 1 {
        AppTheme::Light
    } else {
        AppTheme::Dark
    }
}

pub const fn accent_color(mode: AppTheme, accent: AppAccent) -> u32 {
    match (mode, accent) {
        (AppTheme::Dark, accent) => accent.on_dark(),
        (AppTheme::Light, AppAccent::Jade) => 0x177059,
        (AppTheme::Light, AppAccent::Glacier) => 0x27688d,
        (AppTheme::Light, AppAccent::Lavender) => 0x70519a,
    }
}
pub fn accent() -> u32 {
    accent_color(active_theme(), AppAccent::ALL[appearance_index() / 2])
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
    pub cpu_accent: u32,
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
    pub wire_alpha: f32,
}

const DARK: Palette = Palette {
    app_bg: 0x171717,
    mica_tint: 1.,
    card: 0x202020,
    card_alpha: 1.,
    inset: 0x101010,
    sidebar_bg: 0x101010,
    sidebar_alpha: 1.,
    menu_bg: 0x242424,
    notice_bg: 0x292929,
    tooltip_bg: 0x303030,
    text: 0xeeeeee,
    text_strong: 0xf5f5f5,
    text_soft: 0xcccccc,
    muted: 0xbbbbbb,
    faint: 0xa0a0a0,
    section: 0xeeeeee,
    cpu_accent: 0xc4b5fd,
    line_hex: 0x333333,
    line_alpha: 1.,
    line_strong_hex: 0x535353,
    line_strong_alpha: 1.,
    card_radius: 12.,
    control_radius: 6.,
    goal_radius: 12.,
    primary_hover: 0xdddddd,
    primary_text: 0x101010,
    secondary_hover_hex: 0x383838,
    secondary_hover_alpha: 1.,
    wire_alpha: 1.,
};
const LIGHT: Palette = Palette {
    app_bg: 0xfdfcf8,
    mica_tint: 1.,
    card: 0xffffff,
    card_alpha: 1.,
    inset: 0xf2f3ee,
    sidebar_bg: 0xf2f3ee,
    sidebar_alpha: 1.,
    menu_bg: 0xffffff,
    notice_bg: 0xffffff,
    tooltip_bg: 0xffffff,
    text: 0x233f40,
    text_strong: 0x193637,
    text_soft: 0x344e50,
    muted: 0x54666a,
    faint: 0x617374,
    section: 0x193637,
    cpu_accent: 0x695498,
    line_hex: 0xdae1de,
    line_alpha: 1.,
    line_strong_hex: 0xb4c3be,
    line_strong_alpha: 1.,
    card_radius: 12.,
    control_radius: 6.,
    goal_radius: 12.,
    primary_hover: 0x305752,
    primary_text: 0xffffff,
    secondary_hover_hex: 0xe5ebe5,
    secondary_hover_alpha: 1.,
    wire_alpha: 1.,
};
impl Palette {
    pub fn for_theme(theme: AppTheme) -> &'static Self {
        match theme {
            AppTheme::Light => &LIGHT,
            AppTheme::Dark => &DARK,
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
    accent()
}

pub fn cpu_accent() -> u32 {
    palette().cpu_accent
}

pub fn cyan() -> u32 {
    accent()
}

pub fn mint() -> u32 {
    accent()
}

// Theme-invariant semantic constants.
pub const MEM_ACCENT: u32 = 0x8FA3B8;
pub const AMBER: u32 = 0xF59E0B;
pub const AMBER_TEXT: u32 = 0xFDE68A;
pub const CORAL: u32 = 0xF87171;
pub const CORAL_SOFT: u32 = 0xFCA5A5;
pub const SLATE: u32 = 0x94A3B8;
/// Tracks of a switch, off and on. The thumb is white in both modes, so the tracks are dark enough
/// for it: **Dark** uses a deeper shade of the accent than its other controls.
pub const fn switch_tracks(mode: AppTheme, accent: AppAccent) -> (u32, u32) {
    match (mode, accent) {
        (AppTheme::Dark, AppAccent::Jade) => (0x3c3c3c, 0x2f8f73),
        (AppTheme::Dark, AppAccent::Glacier) => (0x3c3c3c, 0x3f86ad),
        (AppTheme::Dark, AppAccent::Lavender) => (0x3c3c3c, 0x8468b8),
        (AppTheme::Light, accent) => (0x838a87, accent_color(AppTheme::Light, accent)),
    }
}
pub fn active_switch_tracks() -> (u32, u32) {
    switch_tracks(active_theme(), AppAccent::ALL[appearance_index() / 2])
}
/// Windows 11 caption close-button hover red.
pub const CLOSE_RED: u32 = 0xC42B1C;

/// Opaque colour from a `0xRRGGBB` value.
pub fn c(hex: u32) -> Hsla {
    let ink = if active_theme() == AppTheme::Light {
        match hex {
            AMBER | AMBER_TEXT => 0x905000,
            CORAL | CORAL_SOFT => 0xb12f38,
            SLATE | MEM_ACCENT => 0x506075,
            _ => hex,
        }
    } else {
        hex
    };
    rgb(ink).into()
}

/// `0xRRGGBB` with an alpha in `0.0..=1.0`.
pub fn ca(hex: u32, alpha: f32) -> Hsla {
    let mut color: Rgba = rgb(hex);
    color.a = alpha;
    color.into()
}

/// White at the given alpha (hairlines, hover fills).
pub fn white(alpha: f32) -> Hsla {
    ca(text_strong(), alpha)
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

pub fn ice() -> Background {
    c(text_strong()).into()
}
pub fn secondary_btn_bg() -> Background {
    c(palette().notice_bg).into()
}
pub fn secondary_btn_border() -> Hsla {
    line_strong()
}
/// Secondary button hover fill.
pub fn secondary_btn_hover() -> Hsla {
    let p = palette();
    ca(p.secondary_hover_hex, p.secondary_hover_alpha)
}

/// Selected segment. It has no accent line, so **Light** sets it apart with white.
pub fn segmented_active_bg() -> Background {
    c(if active_theme() == AppTheme::Dark {
        0x383838
    } else {
        0xffffff
    })
    .into()
}
/// Wire surface gradient endpoints and alpha scale for the Tuning hero.
pub fn wire_stops() -> (u32, u32, f32) {
    let p = palette();
    (muted(), accent(), p.wire_alpha)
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

#[cfg(test)]
#[test]
fn the_white_switch_thumb_stands_out_on_every_track() {
    let luminance = |hex: u32| {
        let channel = |shift: u32| {
            let v = ((hex >> shift) & 0xff) as f32 / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    };
    for mode in AppTheme::ALL {
        for accent in AppAccent::ALL {
            let (off, on) = switch_tracks(mode, accent);
            for track in [off, on] {
                let contrast = 1.05 / (luminance(track) + 0.05);
                assert!(
                    contrast >= 3.,
                    "{mode:?} {accent:?} {track:06x}: {contrast}"
                );
            }
        }
    }
}

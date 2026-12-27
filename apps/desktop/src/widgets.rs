//! Reusable controls for the grouped-list design: page headers, section labels, inset grouped
//! cards with hairline separators, switches, segmented controls, buttons, chips, keycaps and
//! SVG icons. GPUI 0.3.0 ships no widget library, so these are hand-built.

use gpui::{
    AnimationExt, AnyElement, App, ClickEvent, Context, CursorStyle, Div, ElementId, FontWeight,
    Hsla, IntoElement, Pixels, Point, Render, SharedString, Stateful, Svg, Window, div, prelude::*,
    px, svg,
};

use crate::theme::{
    AMBER, AMBER_TEXT, CORAL, CORAL_SOFT, c, ca, cap_centered_line_height, card, cyan, faint,
    inset, line, line_strong, mint, muted, section, text, text_soft, text_strong, white,
};

/// A one-line label that looks centred in its control (buttons, pills, chips, keycaps, badges).
/// `height` is the control's content height (its height minus vertical borders and padding).
///
/// - Vertically, it fills the content box with a [`cap_centered_line_height`], so its capitals
///   and digits, not the font's line box, sit in the middle.
/// - Horizontally, it fills the content box and centres its text by alignment. GPUI rounds a
///   text box's measured width up to a whole pixel, so a label centred as a box sat up to 1 px
///   left of centre.
pub fn centered_label(label: impl IntoElement, font_size: f32, height: f32) -> Div {
    div()
        .flex_grow(1.)
        .h(px(height))
        .line_height(cap_centered_line_height(font_size, height))
        .text_center()
        .child(label)
}

/// Left-aligned single-line label whose capitals and digits are vertically centred inside a box
/// of `height` px (for titles beside badges, icons, pills or inputs).
pub fn centered_text(label: impl IntoElement, font_size: f32, height: f32) -> Div {
    div()
        .h(px(height))
        .line_height(cap_centered_line_height(font_size, height))
        .child(label)
}

/// Cursor for drag-to-reorder handles. Windows has no stock grab hand and GPUI 0.3.0 maps
/// `OpenHand`/`ClosedHand` to the arrow there (`gpui_platform_windows/src/util.rs`), so the
/// vertical-move cursor (`IDC_SIZENS`) is the closest native signal for "drag up/down to reorder".
pub const REORDER_CURSOR: CursorStyle = CursorStyle::ResizeUpDown;

/// Floating chip that follows the cursor during a drag-to-reorder interaction.
pub struct DragGhost {
    pub title: SharedString,
    pub offset: Point<Pixels>,
}

impl Render for DragGhost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep the reorder cursor for the whole drag, not just while over the handle. Guarded so
        // the refresh it triggers does not re-render forever.
        if cx.active_drag_cursor_style() != Some(REORDER_CURSOR) {
            cx.set_active_drag_cursor_style(REORDER_CURSOR, window);
        }
        div().pl(self.offset.x).pt(self.offset.y).child(
            div()
                .rounded(px(10.))
                .border_1()
                .border_color(ca(cyan(), 0.6))
                .bg(c(card()))
                .shadow_lg()
                .px(px(12.))
                .h(px(32.))
                .flex()
                .items_center()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(text()))
                .font_family(crate::theme::ui_font())
                .child(centered_text(self.title.clone(), 12.5, 30.)),
        )
    }
}

/// Monochrome stroke icons (24×24 unless noted), tinted with `text_color`.
pub mod icons {
    pub const QUICK_CONTROLS: &[u8] = include_bytes!("../icons/ui/quick-controls.svg");
    pub const TUNING_ONLY: &[u8] = include_bytes!("../icons/ui/tuning-only.svg");
    pub const BOLT: &[u8] = include_bytes!("../icons/ui/bolt.svg");
    pub const OVERLAY: &[u8] = include_bytes!("../icons/ui/overlay.svg");
    pub const SETTINGS: &[u8] = include_bytes!("../icons/ui/settings.svg");
    pub const BENCHMARK: &[u8] = include_bytes!("../icons/ui/benchmark.svg");
    pub const PULSE: &[u8] = include_bytes!("../icons/ui/pulse.svg");
    pub const WAND: &[u8] = include_bytes!("../icons/ui/wand.svg");
    pub const UPDATES: &[u8] = include_bytes!("../icons/ui/updates.svg");
    pub const RESET: &[u8] = include_bytes!("../icons/ui/reset.svg");
    pub const LEAF: &[u8] = include_bytes!("../icons/ui/leaf.svg");
    pub const STOCK: &[u8] = include_bytes!("../icons/ui/stock.svg");
    pub const SHIELD: &[u8] = include_bytes!("../icons/ui/shield.svg");
    pub const WARNING: &[u8] = include_bytes!("../icons/ui/warning.svg");
    pub const CLOCK: &[u8] = include_bytes!("../icons/ui/clock.svg");
    pub const GAMEPAD: &[u8] = include_bytes!("../icons/ui/gamepad.svg");
    pub const CHEVRON_RIGHT: &[u8] = include_bytes!("../icons/ui/chevron-right.svg");
    pub const CHEVRON_DOWN: &[u8] = include_bytes!("../icons/ui/chevron-down.svg");
    pub const PLUS: &[u8] = include_bytes!("../icons/ui/plus.svg");
    pub const TRASH: &[u8] = include_bytes!("../icons/ui/trash.svg");
    pub const PENCIL: &[u8] = include_bytes!("../icons/ui/pencil.svg");
    pub const EXPORT: &[u8] = include_bytes!("../icons/ui/export.svg");
    pub const X: &[u8] = include_bytes!("../icons/ui/x.svg");
    pub const CHECK: &[u8] = include_bytes!("../icons/ui/check.svg");
    pub const GRIP: &[u8] = include_bytes!("../icons/ui/grip.svg");
    pub const STAR: &[u8] = include_bytes!("../icons/ui/star.svg");
    pub const STAR_FILL: &[u8] = include_bytes!("../icons/ui/star-fill.svg");
    /// Caption buttons (10×10, 1 px strokes).
    pub const CAP_MIN: &[u8] = include_bytes!("../icons/ui/cap-min.svg");
    pub const CAP_MAX: &[u8] = include_bytes!("../icons/ui/cap-max.svg");
    pub const CAP_RESTORE: &[u8] = include_bytes!("../icons/ui/cap-restore.svg");
    pub const CAP_CLOSE: &[u8] = include_bytes!("../icons/ui/cap-close.svg");
}

/// Square SVG icon of `size` px; colour it with `.text_color(..)`.
/// An icon. GPUI SVGs don't inherit the parent's text colour, so callers always set one with
/// `.text_color(..)`, or use [`ico_hover`] when the icon should follow a hover.
pub fn ico(data: &'static [u8], size: f32) -> Svg {
    svg().data(data).flex_none().size(px(size))
}

/// Group name an icon's parent sets (`.group(ICO_HOST)`) so [`ico_hover`] can follow its hover.
pub const ICO_HOST: &str = "ico-host";

/// An icon in `color` that turns `hover` while the nearest `ICO_HOST` parent is hovered.
pub fn ico_hover(data: &'static [u8], size: f32, color: u32, hover: Hsla) -> Svg {
    ico(data, size)
        .text_color(c(color))
        .group_hover(ICO_HOST, move |s| s.text_color(hover))
}

/// Large page title.
pub fn page_header(title: &'static str) -> Div {
    div()
        .font_family("Georgia")
        .text_size(px(30.))
        .font_weight(FontWeight::NORMAL)
        .text_color(c(text_strong()))
        .child(title)
}

/// A row of underlined section tabs (Settings). Each tab is a keyboard tab stop; Enter or
/// Space selects it.
pub fn tab_strip<T: Copy + PartialEq + 'static>(
    id_prefix: &'static str,
    tabs: &[(T, &'static str)],
    selected: T,
    on_select: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> Div {
    let on_select = std::rc::Rc::new(on_select);
    let mut strip = div()
        .flex()
        .flex_wrap()
        .gap(px(4.))
        .mt(px(12.))
        .border_b_1()
        .border_color(line());
    for (idx, (value, label)) in tabs.iter().enumerate() {
        let value = *value;
        let on = value == selected;
        let on_select = std::rc::Rc::clone(&on_select);
        strip = strip.child(
            div()
                .id((id_prefix, idx))
                .tab_index(0)
                .px(px(12.))
                .py(px(9.))
                .mb(px(-1.))
                .border_b_2()
                .border_color(if on {
                    c(cyan())
                } else {
                    gpui::transparent_black()
                })
                .text_size(px(13.))
                .text_color(if on { c(text_strong()) } else { c(muted()) })
                .cursor_pointer()
                .hover(|s| s.text_color(c(text())))
                .focus_visible(focus_ring)
                .child(*label)
                .on_click(move |_, window, cx| on_select(&value, window, cx)),
        );
    }
    strip
}

/// The keyboard focus ring every tab stop shows: a 2 px ice-blue halo that never moves the
/// layout. It appears only after keyboard navigation, not on mouse clicks.
pub fn focus_ring(style: gpui::StyleRefinement) -> gpui::StyleRefinement {
    style.shadow(vec![gpui::BoxShadow {
        color: ca(cyan(), 0.85),
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(2.),
        inset: false,
    }])
}

/// Make an enabled control a keyboard tab stop (Enter or Space clicks it) with the focus ring.
pub fn tab_stop(el: Stateful<Div>) -> Stateful<Div> {
    el.tab_index(0).focus_visible(focus_ring)
}

/// Small heading above a group.
pub fn section_label(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_end()
        .justify_between()
        .gap(px(12.))
        .mt(px(22.))
        .mb(px(7.))
        .mx(px(1.))
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(section()))
        .child(title.into())
}

/// Section heading with a quiet hint on the right.
pub fn section_label_with(title: impl Into<SharedString>, aside: impl Into<SharedString>) -> Div {
    section_label(title).child(
        div()
            .text_size(px(11.5))
            .font_weight(FontWeight::NORMAL)
            .text_color(c(faint()))
            .child(aside.into()),
    )
}

/// Translucent card fill used by groups and cards.
pub fn card_bg() -> gpui::Hsla {
    ca(card(), crate::theme::card_alpha())
}

/// Inset grouped card. Add rows with [`grouped`] so they get hairline separators.
pub fn group() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(crate::theme::card_radius())
        .border_1()
        .border_color(line())
        .bg(card_bg())
}

/// A group whose rows are separated by inset hairlines.
pub fn grouped(rows: Vec<AnyElement>) -> Div {
    let mut g = group();
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            g = g.child(div().ml(px(14.)).h(px(1.)).bg(line()));
        }
        g = g.child(r);
    }
    g
}

/// Title, optional explanation and a trailing control.
pub fn row(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    control: impl IntoElement,
) -> Div {
    row_with_badge(title, None, subtitle, control)
}

pub fn row_with_badge(
    title: impl Into<SharedString>,
    tag: Option<(&'static str, u32)>,
    subtitle: Option<SharedString>,
    control: impl IntoElement,
) -> Div {
    let heading = match tag {
        Some((label, color)) => div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                centered_text(title.into(), 13., 22.)
                    .text_size(px(13.))
                    .text_color(c(text())),
            )
            .child(badge(label, color)),
        None => div()
            .text_size(px(13.))
            .text_color(c(text()))
            .child(title.into()),
    };
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_h(px(46.))
        .px(px(14.))
        .py(px(10.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(heading)
                .when_some(subtitle, |d, s| {
                    d.child(
                        div()
                            .mt(px(1.))
                            .text_size(px(11.5))
                            .text_color(c(muted()))
                            .child(s),
                    )
                }),
        )
        .child(control)
}

/// How long a switch's knob takes to slide across.
const SWITCH_SLIDE: std::time::Duration = std::time::Duration::from_millis(160);

/// When each switch last changed state, so only a real change slides: a page that opens shows
/// its switches where they are.
struct SwitchChange {
    on: bool,
    at: Option<std::time::Instant>,
    count: u32,
}

thread_local! {
    static SWITCHES: std::cell::RefCell<std::collections::HashMap<ElementId, SwitchChange>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// The switch track's colour, from off (`t = 0`) to on (`t = 1`).
fn switch_track(t: f32) -> Hsla {
    let off: gpui::Rgba = white(0.13).into();
    let on: gpui::Rgba = gpui::rgb(crate::theme::switch_on());
    gpui::Rgba {
        r: off.r + (on.r - off.r) * t,
        g: off.g + (on.g - off.g) * t,
        b: off.b + (on.b - off.b) * t,
        a: off.a + (on.a - off.a) * t,
    }
    .into()
}

/// The track and knob at `t` (0 off, 1 on).
fn switch_body(track: Div, t: f32) -> Div {
    track.bg(switch_track(t)).child(
        div()
            .size(px(16.))
            .rounded_full()
            .bg(c(if t >= 0.5 {
                crate::theme::palette().primary_text
            } else {
                text_strong()
            }))
            .shadow_sm()
            .ml(px(2. + 16. * t)),
    )
}

/// On/off switch (blue when on). The knob slides and the track fades when it changes.
pub fn switch(
    id: impl Into<ElementId>,
    on: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let (sliding, count) = SWITCHES.with(|m| {
        let mut m = m.borrow_mut();
        let now = std::time::Instant::now();
        let entry = m.entry(id.clone()).or_insert(SwitchChange {
            on,
            at: None,
            count: 0,
        });
        if entry.on != on {
            entry.on = on;
            entry.at = Some(now);
            entry.count = entry.count.wrapping_add(1);
        }
        let sliding = entry
            .at
            .is_some_and(|at| now.duration_since(at) < SWITCH_SLIDE);
        (sliding, entry.count)
    });
    let track = div()
        .flex_none()
        .size_full()
        .rounded_full()
        .flex()
        .items_center();
    let body = if sliding {
        let (from, to) = if on { (0., 1.) } else { (1., 0.) };
        track
            .with_animation(
                SharedString::from(format!("switch-slide-{count}")),
                gpui::Animation::new(SWITCH_SLIDE).with_easing(|t| 1. - (1. - t).powi(3)),
                move |track, t| switch_body(track, from + (to - from) * t),
            )
            .into_any_element()
    } else {
        switch_body(track, if on { 1. } else { 0. }).into_any_element()
    };
    let base = div()
        .id(id)
        .flex_none()
        .w(px(36.))
        .h(px(20.))
        .rounded_full()
        .child(body);
    if enabled {
        tab_stop(base).cursor_pointer().on_click(on_click)
    } else {
        base.opacity(0.4)
    }
}

/// Segmented control with one selected segment.
pub fn segmented<T: Copy + PartialEq + 'static>(
    id_prefix: &'static str,
    options: &[(T, SharedString)],
    selected: T,
    enabled: bool,
    on_select: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    segmented_inner(id_prefix, options, selected, enabled, false, 24., on_select)
}

/// Compact [`segmented`] as tall as the 26 px small buttons, for toolbars that mix the two.
pub fn segmented_sm<T: Copy + PartialEq + 'static>(
    id_prefix: &'static str,
    options: &[(T, SharedString)],
    selected: T,
    enabled: bool,
    on_select: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    segmented_inner(id_prefix, options, selected, enabled, false, 20., on_select)
}

/// [`segmented`] that fills the width it is given (a side panel's column), with the segments
/// sharing the extra space so none is left after the last one.
pub fn segmented_full_width<T: Copy + PartialEq + 'static>(
    id_prefix: &'static str,
    options: &[(T, SharedString)],
    selected: T,
    enabled: bool,
    on_select: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    segmented_inner(id_prefix, options, selected, enabled, true, 24., on_select)
}

fn segmented_inner<T: Copy + PartialEq + 'static>(
    id_prefix: &'static str,
    options: &[(T, SharedString)],
    selected: T,
    enabled: bool,
    full_width: bool,
    seg_h: f32,
    on_select: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let mut group = div()
        .flex()
        .flex_none()
        .gap(px(2.))
        .rounded(crate::theme::control_radius())
        .border_1()
        .border_color(line())
        .bg(c(inset()))
        .p(px(2.));
    if !enabled {
        group = group.opacity(0.45);
    }
    for (idx, (value, label)) in options.iter().enumerate() {
        let value = *value;
        let is_selected = value == selected;
        let on_select = on_select.clone();
        let mut seg = div()
            .id((id_prefix, idx))
            .h(px(seg_h))
            .px(px(10.))
            .flex()
            .items_center()
            .when(full_width, |d| d.flex_grow(1.))
            .rounded(crate::theme::control_inner_radius())
            .text_size(px(12.))
            .when(is_selected, |d| {
                d.bg(crate::theme::segmented_active_bg())
                    .border_b_2()
                    .border_color(c(crate::theme::accent()))
                    .text_color(c(text_strong()))
                    .shadow_sm()
            })
            .when(!is_selected, |d| d.text_color(c(muted())))
            .child(centered_label(label.clone(), 12., seg_h));
        if enabled {
            seg = tab_stop(seg)
                .cursor_pointer()
                .when(!is_selected, |d| d.hover(|s| s.text_color(c(text()))))
                .on_click(move |_, window, cx| on_select(value, window, cx));
        }
        group = group.child(seg);
    }
    group
}

/// Button colour treatment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    /// Solid cyan call to action.
    Primary,
    /// Neutral translucent fill.
    Secondary,
    /// Coral, for "back to stock" style escapes.
    Danger,
    /// Amber, for time-sensitive choices.
    Warning,
}

fn button_base(
    id: impl Into<ElementId>,
    label: impl IntoElement,
    kind: Btn,
    enabled: bool,
    height: f32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let pal = crate::theme::palette();
    let (bg, hover, text_col) = match kind {
        Btn::Primary => (
            crate::theme::ice(),
            c(pal.primary_hover),
            c(pal.primary_text),
        ),
        Btn::Secondary => (
            crate::theme::secondary_btn_bg(),
            crate::theme::secondary_btn_hover(),
            c(text()),
        ),
        Btn::Danger => (ca(CORAL, 0.14).into(), ca(CORAL, 0.24), c(CORAL_SOFT)),
        Btn::Warning => (ca(AMBER, 0.16).into(), ca(AMBER, 0.26), c(AMBER_TEXT)),
    };
    let text_size = if height >= 30. { 12.5 } else { 12. };
    let content_h = if kind == Btn::Secondary {
        height - 2.
    } else {
        height
    };
    let base = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(height))
        .px(px(if height >= 30. { 14. } else { 11. }))
        .rounded(crate::theme::control_radius())
        .bg(bg)
        .when(kind == Btn::Secondary, |d| {
            d.border_1()
                .border_color(crate::theme::secondary_btn_border())
        })
        .text_size(px(text_size))
        .font_weight(if kind == Btn::Primary {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(text_col)
        .child(centered_label(label, text_size, content_h));
    if enabled {
        tab_stop(base)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(on_click)
    } else {
        base.opacity(0.45)
    }
}

/// Compact 26 px button with a leading icon whose label stays optically centred beside the icon.
pub fn button_sm_with_icon(
    id: impl Into<ElementId>,
    icon: &'static [u8],
    label: impl Into<SharedString>,
    kind: Btn,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let pal = crate::theme::palette();
    let (bg, hover, text_col, icon_col) = match kind {
        Btn::Primary => (
            crate::theme::ice(),
            c(pal.primary_hover),
            c(pal.primary_text),
            c(pal.primary_text),
        ),
        Btn::Secondary => (
            crate::theme::secondary_btn_bg(),
            crate::theme::secondary_btn_hover(),
            c(text()),
            c(text_soft()),
        ),
        Btn::Danger => (
            ca(CORAL, 0.14).into(),
            ca(CORAL, 0.24),
            c(CORAL_SOFT),
            c(CORAL_SOFT),
        ),
        Btn::Warning => (
            ca(AMBER, 0.16).into(),
            ca(AMBER, 0.26),
            c(AMBER_TEXT),
            c(AMBER_TEXT),
        ),
    };
    let content_h = if kind == Btn::Secondary { 24. } else { 26. };
    let base = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(26.))
        .px(px(11.))
        .rounded(crate::theme::control_radius())
        .bg(bg)
        .when(kind == Btn::Secondary, |d| {
            d.border_1()
                .border_color(crate::theme::secondary_btn_border())
        })
        .text_size(px(12.))
        .font_weight(if kind == Btn::Primary {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(text_col)
        .child(ico(icon, 12.).text_color(icon_col))
        .child(centered_text(label.into(), 12., content_h));
    if enabled {
        tab_stop(base)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(on_click)
    } else {
        base.opacity(0.45)
    }
}

/// Regular 36 px button.
pub fn button(
    id: impl Into<ElementId>,
    label: impl IntoElement,
    kind: Btn,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button_base(id, label, kind, enabled, 36., on_click)
}

/// Compact 26 px button for use inside rows.
pub fn button_sm(
    id: impl Into<ElementId>,
    label: impl IntoElement,
    kind: Btn,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button_base(id, label, kind, enabled, 26., on_click)
}

/// Icon-only square button (row accessories such as "remove" or "reset").
pub fn icon_button(
    id: impl Into<ElementId>,
    data: &'static [u8],
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    icon_button_sized(id, data, enabled, 26., 13., on_click)
}

/// A larger icon-only button (28 px, 16 px icon) for actions that sit beside labelled buttons,
/// such as a profile card's export, edit and delete.
pub fn icon_button_md(
    id: impl Into<ElementId>,
    data: &'static [u8],
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    icon_button_sized(id, data, enabled, 28., 16., on_click)
}

fn icon_button_sized(
    id: impl Into<ElementId>,
    data: &'static [u8],
    enabled: bool,
    size: f32,
    icon_size: f32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .group(ICO_HOST)
        .text_color(c(muted()))
        .child(if enabled {
            ico_hover(data, icon_size, muted(), c(text()))
        } else {
            ico(data, icon_size).text_color(c(muted()))
        });
    if enabled {
        tab_stop(base)
            .cursor_pointer()
            .hover(|s| s.bg(white(0.07)).text_color(c(text())))
            .on_click(on_click)
    } else {
        base.opacity(0.3)
    }
}

/// Favorite toggle: an outline star, or a filled amber star once starred. With `label` it is a
/// regular 36 px button, without it a 26 px icon button for rows.
pub fn star_button(
    id: impl Into<ElementId>,
    label: Option<&'static str>,
    starred: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (icon_size, box_size) = if label.is_some() {
        (14., 26.)
    } else {
        (13., 26.)
    };
    star_button_sized(id, label, starred, enabled, icon_size, box_size, on_click)
}

/// [`star_button`] without a label at [`icon_button_md`]'s size.
pub fn star_button_md(
    id: impl Into<ElementId>,
    starred: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    star_button_sized(id, None, starred, enabled, 16., 28., on_click)
}

fn star_button_sized(
    id: impl Into<ElementId>,
    label: Option<&'static str>,
    starred: bool,
    enabled: bool,
    icon_size: f32,
    box_size: f32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let star = if starred {
        ico(icons::STAR_FILL, icon_size).text_color(c(AMBER))
    } else {
        ico_hover(icons::STAR, icon_size, muted(), c(text()))
    };
    let labeled = label.is_some();
    let base = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(if labeled {
            crate::theme::control_radius()
        } else {
            px(7.)
        })
        .group(ICO_HOST)
        .text_color(c(text()))
        .child(star);
    let base = match label {
        Some(text) => base
            .h(px(36.))
            .px(px(14.))
            .bg(crate::theme::secondary_btn_bg())
            .border_1()
            .border_color(crate::theme::secondary_btn_border())
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .child(centered_label(text, 12.5, 34.)),
        None => base.size(px(box_size)),
    };
    if enabled {
        let hover = if labeled {
            crate::theme::secondary_btn_hover()
        } else {
            white(0.07)
        };
        tab_stop(base)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(on_click)
    } else {
        base.opacity(0.45)
    }
}

/// "▸ Advanced" style disclosure toggle.
pub fn disclosure(
    id: impl Into<ElementId>,
    label: &'static str,
    open: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(18.))
        .mt(px(22.))
        .mb(px(8.))
        .mx(px(4.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(section()))
        .tab_index(0)
        .focus_visible(focus_ring)
        .cursor_pointer()
        .group(ICO_HOST)
        .hover(|s| s.text_color(c(text())))
        .child(ico_hover(
            if open {
                icons::CHEVRON_DOWN
            } else {
                icons::CHEVRON_RIGHT
            },
            12.,
            section(),
            c(text()),
        ))
        .child(centered_text(label, 12., 18.))
        .on_click(on_click)
}

/// Toggleable pill used for metric choices. Its width doesn't change when it's selected (the
/// check mark takes the room of the extra padding), so a row of chips never re-wraps.
pub fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    chip_tagged(id, label, None, on, on_click)
}

/// [`chip`] with a small trailing tag such as "Everyday".
pub fn chip_tagged(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tag: Option<&'static str>,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(5.))
        .h(px(26.))
        .px(px(10.))
        .rounded_full()
        .border_1()
        .text_size(px(12.))
        .tab_index(0)
        .focus_visible(focus_ring)
        .cursor_pointer()
        .when(on, |d| {
            d.bg(ca(cyan(), 0.12))
                .border_color(ca(cyan(), 0.45))
                .text_color(c(text_strong()))
                .child(ico(icons::CHECK, 11.).text_color(c(cyan())))
        })
        .when(!on, |d| {
            // Selected: 10 + check mark 11 + gap 5 + label + 10. Unselected: 18 + label + 18.
            d.px(px(18.))
                .border_color(line_strong())
                .text_color(c(section()))
                .hover(|s| s.border_color(white(0.2)))
        })
        .child(centered_label(label.into(), 12., 24.))
        .when_some(tag, |d, tag| {
            d.child(
                div()
                    .flex_none()
                    .h(px(16.))
                    .px(px(6.))
                    .ml(px(1.))
                    .rounded_full()
                    .bg(ca(mint(), 0.14))
                    .text_color(c(mint()))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .child(centered_label(tag, 10.5, 16.)),
            )
        })
        .on_click(on_click)
}

/// Small status pill (e.g. "Installed", "Connected").
pub fn badge(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .flex_none()
        .flex()
        .h(px(22.))
        .px(px(8.))
        .rounded(px(6.))
        .bg(ca(color, 0.13))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(color))
        .child(centered_label(text.into(), 11., 22.))
}

/// `Ctrl+Shift+O` drawn as keycaps.
pub fn keycaps(combo: &str) -> Div {
    let mut keys = div().flex().items_center().gap(px(4.));
    for (i, part) in combo.split('+').filter(|p| !p.is_empty()).enumerate() {
        if i > 0 {
            keys = keys.child(
                centered_text("+", 11., 24.)
                    .text_size(px(11.))
                    .text_color(c(faint())),
            );
        }
        keys = keys.child(
            div()
                .min_w(px(24.))
                .h(px(24.))
                .px(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .bg(white(0.06))
                .border_1()
                .border_b_2()
                .border_color(line())
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(text()))
                .child(centered_label(part.to_string(), 11.5, 21.)),
        );
    }
    keys
}

/// Alert/notice banner with a coloured border and tinted fill.
pub fn banner(accent: u32) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(crate::theme::card_radius())
        .border_1()
        .border_color(ca(accent, 0.35))
        .bg(ca(accent, 0.09))
        .px(px(14.))
        .py(px(12.))
        .text_size(px(12.))
        .text_color(c(text_soft()))
}

/// Banner body: bold title over a softer explanation.
pub fn banner_text(
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    title_color: u32,
) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(title_color))
                .child(title.into()),
        )
        .child(div().text_color(c(text_soft())).child(body.into()))
}

/// Dropdown-style trigger showing the current value and a chevron.
pub fn select_trigger(
    id: impl Into<ElementId>,
    value: impl Into<SharedString>,
    open: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .focus_visible(focus_ring)
        .flex()
        .items_center()
        .gap(px(8.))
        .max_w(px(280.))
        .h(px(28.))
        .px(px(10.))
        .rounded(px(7.))
        .border_1()
        .border_color(if open { ca(cyan(), 0.7) } else { line_strong() })
        .bg(c(inset()))
        .text_size(px(12.))
        .text_color(c(text_soft()))
        .cursor_pointer()
        .child(
            div()
                .truncate()
                .h(px(26.))
                .line_height(cap_centered_line_height(12., 26.))
                .child(value.into()),
        )
        .child(ico(icons::CHEVRON_DOWN, 12.).text_color(c(muted())))
}

/// A [`select_trigger`] with its [`menu_panel`] while `open`. The menu opens below the
/// trigger, right-aligned, and flips above it when the window has no room below, so a picker
/// near the bottom of a page never runs past the window.
pub fn dropdown(trigger: impl IntoElement, open: bool, menu: Div) -> Div {
    use gpui::{Anchor, AnchoredPositionMode, Bounds, anchored, deferred, point, size};
    const GAP: f32 = 4.;
    div().relative().child(trigger).when(open, |d| {
        d.child(
            // A zero-size box at the trigger's top-right corner gives `anchored` its origin.
            div().absolute().top_0().right_0().child(
                deferred(
                    anchored()
                        .position_mode(AnchoredPositionMode::Local)
                        .attach(
                            Bounds::new(point(px(0.), px(0.)), size(px(0.), px(28.))),
                            Anchor::BottomRight,
                        )
                        .anchor(Anchor::TopRight)
                        .offset(point(px(0.), px(GAP)))
                        .snap_to_window_with_margin(px(8.))
                        .child(menu),
                )
                .with_priority(1),
            ),
        )
    })
}

/// Floating menu panel for [`select_trigger`], shown through [`dropdown`].
pub fn menu_panel() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .border_1()
        .border_color(line_strong())
        .bg(crate::theme::menu_bg())
        .shadow_lg()
        .py(px(4.))
}

/// One entry of a [`menu_panel`].
pub fn menu_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .focus_visible(focus_ring)
        .flex()
        .items_center()
        .gap(px(8.))
        .mx(px(4.))
        .h(px(28.))
        .px(px(10.))
        .rounded(px(6.))
        .text_size(px(12.))
        .cursor_pointer()
        .text_color(if selected {
            c(text_strong())
        } else {
            c(text_soft())
        })
        .hover(|s| s.bg(white(0.07)))
        .child(
            centered_text(label.into(), 12., 28.)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .when(selected, |d| {
            d.child(ico(icons::CHECK, 12.).text_color(c(cyan())))
        })
}

/// Used where an error message should read as a warning line under a control.
pub fn error_line(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(c(CORAL))
        .child(text.into())
}

/// Why the hardware service can't be used, as a (short label, banner title, banner body) triple.
/// An installed service from a different build (protocol mismatch) is called out explicitly,
/// because "offline" would send the user looking for a stopped service.
pub fn service_unavailable_text(
    s: &millivolt_desktop_core::core::DesktopStateSnapshot,
) -> (&'static str, &'static str, String) {
    match s.service_protocol_mismatch {
        Some(server) => (
            "Hardware service out of date",
            "The Millivolt service is out of date",
            format!(
                "The installed service speaks protocol v{server}, this app needs v{}. \
                 Run the Millivolt installer again to update the service.",
                millivolt_shared::PROTOCOL_VERSION
            ),
        ),
        None => (
            "Hardware service not running",
            "The Millivolt service isn’t running",
            "It starts with Windows, and this page reconnects by itself as soon as it runs. If it \
             doesn’t, restart the PC or run the Millivolt installer again."
                .into(),
        ),
    }
}

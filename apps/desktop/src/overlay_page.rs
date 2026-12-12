//! Overlay page: when to show the HUD, a live preview on a mock game screen (click a spot to
//! place it), saved layouts, style, what to show (drag to reorder), size and background, and
//! the less common options behind "More options". The preview mirrors `millivolt-overlay.exe`.

use gpui::{
    AnyElement, Context, CursorStyle, Div, Focusable, FontWeight, IntoElement, MouseButton, Pixels,
    Point, Render, SharedString, Window, deferred, div, img, linear_color_stop, linear_gradient,
    prelude::*, px,
};
use millivolt_shared::{
    BarStyle, GameWindowState, GraphCadenceHz, GraphYAxisMode, MonitorSelection,
    MpoFallbackSuggestion, OverlayAnchor, OverlayBlockId, OverlayLayout, OverlayOrientation,
    OverlayVisibilityMode, PresentMode, PresentMonStatus, built_in_overlay_presets,
    default_section_order,
};

use crate::overlay_preview::{PREVIEW_GAP, PREVIEW_SIDE_WIDTH, mountains, preview_screen_size};
use crate::slider::{Range, with_value};
use crate::text_field::{Submit, TextField};
use crate::theme::{
    AMBER, AMBER_TEXT, CORAL, CPU_ACCENT, CYAN, FAINT, GPU_ACCENT, MEM_ACCENT, MINT, MUTED,
    SECTION, SLATE, TEXT, TEXT_SOFT, TEXT_STRONG, c, ca, line, line_strong, white,
};
use crate::view::{MainView, SliderKey};
use crate::widgets::{
    Btn, ICO_HOST, banner, banner_text, button_sm, card_bg, chip, disclosure, group, grouped,
    ico_hover, icons, menu_item, menu_panel, page_header, row, section_label, section_label_with,
    segmented, segmented_full_width, select_trigger, switch,
};

const BUILT_IN_PRESETS: [&str; 2] = ["classic-compact", "top-bar"];

fn block_meta(id: OverlayBlockId) -> (&'static str, u32) {
    match id {
        OverlayBlockId::FpsHeader => ("Frame rate", CYAN),
        OverlayBlockId::FrametimeGraph => ("Frame time graph", CYAN),
        OverlayBlockId::Gpu => ("Graphics card", GPU_ACCENT),
        OverlayBlockId::Cpu => ("Processor", CPU_ACCENT),
        OverlayBlockId::Memory => ("Memory", MEM_ACCENT),
        OverlayBlockId::UndervoltBadge => ("Undervolt status", MINT),
    }
}

/// Saved order with duplicates removed and any missing blocks appended.
pub fn effective_order(layout: &OverlayLayout) -> Vec<OverlayBlockId> {
    let mut out = Vec::new();
    for id in layout
        .section_order
        .iter()
        .chain(default_section_order().iter())
    {
        if !out.contains(id) {
            out.push(*id);
        }
    }
    out
}

pub fn is_block_enabled(layout: &OverlayLayout, id: OverlayBlockId) -> bool {
    let s = &layout.sections;
    match id {
        OverlayBlockId::FpsHeader => s.fps || s.one_pct_low || s.frametime_ms,
        OverlayBlockId::FrametimeGraph => s.frametime_graph.enabled,
        OverlayBlockId::Cpu => s.cpu.enabled,
        OverlayBlockId::Gpu => s.gpu.enabled,
        OverlayBlockId::Memory => s.ram || s.gpu.show_vram,
        OverlayBlockId::UndervoltBadge => layout.show_undervolt_indicator,
    }
}

pub fn set_block_enabled(layout: &mut OverlayLayout, id: OverlayBlockId, enabled: bool) {
    let s = &mut layout.sections;
    match id {
        OverlayBlockId::FpsHeader => {
            s.fps = enabled;
            s.frametime_ms = enabled;
            if !enabled {
                s.one_pct_low = false;
            }
        }
        OverlayBlockId::FrametimeGraph => s.frametime_graph.enabled = enabled,
        OverlayBlockId::Cpu => s.cpu.enabled = enabled,
        OverlayBlockId::Gpu => s.gpu.enabled = enabled,
        OverlayBlockId::Memory => {
            s.ram = enabled;
            s.gpu.show_vram = enabled;
        }
        OverlayBlockId::UndervoltBadge => layout.show_undervolt_indicator = enabled,
    }
}

/// Move `id` so it sits where `target` is now (drag and drop).
pub fn move_block(
    order: &[OverlayBlockId],
    id: OverlayBlockId,
    target: OverlayBlockId,
) -> Vec<OverlayBlockId> {
    let mut next: Vec<_> = order.to_vec();
    let (Some(from), Some(to)) = (
        next.iter().position(|b| *b == id),
        next.iter().position(|b| *b == target),
    ) else {
        return next;
    };
    let moved = next.remove(from);
    next.insert(to, moved);
    next
}

/// Value carried while a block card is being dragged.
#[derive(Clone, Copy)]
struct DraggedBlock(OverlayBlockId);

/// Floating chip that follows the cursor during a block drag.
struct DragGhost {
    title: &'static str,
    offset: Point<Pixels>,
}

/// Cursor for block reordering. Windows has no stock grab hand and GPUI 0.3.0 maps
/// `OpenHand`/`ClosedHand` to the arrow there (`gpui_platform_windows/src/util.rs`), so the
/// vertical-move cursor (`IDC_SIZENS`) is the closest native signal for "drag up/down to reorder".
const REORDER_CURSOR: CursorStyle = CursorStyle::ResizeUpDown;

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
                .border_color(ca(CYAN, 0.6))
                .bg(c(0x1A2029))
                .shadow_lg()
                .px(px(12.))
                .py(px(7.))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(TEXT))
                .font_family(crate::theme::ui_font())
                .child(self.title),
        )
    }
}

impl MainView {
    pub fn render_overlay_page(&mut self, viewport_width: f32, cx: &mut Context<Self>) -> Div {
        // A 16:9 stand-in screen with the main controls in a column beside it.
        let (screen_w, screen_h) = preview_screen_size(viewport_width);
        div()
            .flex()
            .flex_col()
            .child(page_header("Overlay"))
            .child(
                div()
                    .mt(px(16.))
                    .flex()
                    .items_start()
                    .gap(px(PREVIEW_GAP))
                    .child(self.render_screen(screen_w, screen_h, cx))
                    .child(self.render_preview_side(cx)),
            )
            .child(self.render_present_status(cx))
            .child(section_label("Style"))
            .child(self.render_style(cx))
            .child(section_label_with(
                "What to show",
                "Drag a group to change the order",
            ))
            .child(self.render_blocks(cx))
            .child(section_label("Look"))
            .child(self.render_look(cx))
            .child(disclosure(
                "overlay-more",
                "More options",
                self.overlay_advanced,
                cx.listener(|this, _, _, cx| {
                    this.overlay_advanced = !this.overlay_advanced;
                    this.display_menu_open = false;
                    cx.notify();
                }),
            ))
            .when(self.overlay_advanced, |d| {
                d.child(self.render_more_options(cx))
            })
    }

    // ------------------------------------------------------------------ preview screen

    /// The column beside the preview: when to show the overlay, what it is doing, and layouts.
    fn render_preview_side(&self, cx: &mut Context<Self>) -> Div {
        let mode = self.snapshot.overlay_visibility_mode;
        let entity = cx.entity();
        let modes: Vec<(OverlayVisibilityMode, SharedString)> = vec![
            (OverlayVisibilityMode::InGamesOnly, "In games".into()),
            (OverlayVisibilityMode::AlwaysOn, "Always".into()),
            (OverlayVisibilityMode::Off, "Off".into()),
        ];
        let label = |title: &'static str| {
            div()
                .mx(px(4.))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(SECTION))
                .child(title)
        };
        let (dot, text, showing, ignore_exe) = self.present_summary();
        div()
            .flex_none()
            .w(px(PREVIEW_SIDE_WIDTH))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(label("Show overlay"))
            .child(segmented_full_width(
                "overlay-mode",
                &modes,
                mode,
                true,
                move |m, _, cx| {
                    entity.update(cx, |this, cx| this.set_overlay_mode(m, cx));
                },
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .mx(px(4.))
                    .mb(px(8.))
                    .text_size(px(12.))
                    .text_color(c(MUTED))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_none()
                                    .mt(px(5.))
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(c(dot)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_ellipsis()
                                    .line_clamp(3)
                                    .child(text),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .pl(px(15.))
                            .child(div().text_color(c(FAINT)).child(showing))
                            .when_some(ignore_exe, |d, exe| {
                                d.child(
                                    div()
                                        .id("not-a-game")
                                        .text_color(c(CYAN))
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(c(0x7DD3FC)))
                                        .child("Not a game?")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let r = this.core.ignore_game_exe(&exe);
                                            this.local_result(r, cx);
                                        })),
                                )
                            }),
                    ),
            )
            .child(label("Layout"))
            .child(self.render_layouts(cx))
            .child(
                div()
                    .mx(px(4.))
                    .text_size(px(11.5))
                    .text_color(c(FAINT))
                    .child("Click a corner or edge of the screen to move the overlay there."),
            )
    }

    /// Status dot, what the game watcher sees, whether the overlay shows, and the game's exe
    /// for "Not a game?" (only while it was picked automatically).
    fn present_summary(&self) -> (u32, String, &'static str, Option<String>) {
        let s = &self.snapshot;
        let pm = &s.present_mode;
        let pm_down = matches!(s.presentmon_status, PresentMonStatus::Unavailable { .. });
        let dot = if pm_down {
            CORAL
        } else if pm.fallback_detected {
            AMBER
        } else if pm.mpo_active {
            MINT
        } else {
            SLATE
        };
        let text: String = match &pm.game_exe {
            _ if pm_down => {
                "FPS needs Intel’s PresentMon service, which isn’t running. See Settings › Sensors."
                    .into()
            }
            Some(exe) if pm.present_mode != PresentMode::Unknown => {
                format!("{exe} · {}", pm.present_mode)
            }
            Some(exe) => format!("{exe} · checking how Windows shows it…"),
            None => "No game running".into(),
        };
        let showing = if s.overlay_showing_now {
            "Showing now"
        } else {
            "Not showing"
        };
        let ignore_exe = pm
            .game_exe
            .clone()
            .filter(|_| s.settings.manual_pid.is_none());
        (dot, text, showing, ignore_exe)
    }

    fn render_screen(&self, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        let layout = &self.snapshot.active_layout;
        let off = self.snapshot.overlay_visibility_mode == OverlayVisibilityMode::Off;
        let flush = layout.orientation == OverlayOrientation::Horizontal
            && layout.bar_style == BarStyle::CompactFlush;
        let margin = if flush {
            px(0.)
        } else {
            px(6. + layout.margin_x.max(layout.margin_y) as f32 * 0.25)
        };

        let mut hud = div().absolute().opacity(if off { 0.18 } else { 1.0 });
        hud = match layout.anchor {
            OverlayAnchor::TopLeft => hud.top(margin).left(margin),
            OverlayAnchor::TopCenter => hud.top(margin).left_0().right_0().flex().justify_center(),
            OverlayAnchor::TopRight => hud.top(margin).right(margin),
            OverlayAnchor::BottomLeft => hud.bottom(margin).left(margin),
            OverlayAnchor::BottomCenter => hud
                .bottom(margin)
                .left_0()
                .right_0()
                .flex()
                .justify_center(),
            OverlayAnchor::BottomRight => hud.bottom(margin).right(margin),
        };
        let hud = hud.children(
            self.hud_preview
                .image()
                .map(|(image, w, h)| img(image).flex_none().w(px(w)).h(px(h))),
        );

        let zones = [
            [
                OverlayAnchor::TopLeft,
                OverlayAnchor::TopCenter,
                OverlayAnchor::TopRight,
            ],
            [
                OverlayAnchor::BottomLeft,
                OverlayAnchor::BottomCenter,
                OverlayAnchor::BottomRight,
            ],
        ];
        let mut zone_grid = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col();
        for (r, line_zones) in zones.into_iter().enumerate() {
            let mut zone_row = div().flex_1().flex();
            for (i, anchor) in line_zones.into_iter().enumerate() {
                zone_row = zone_row.child(
                    div().flex_1().p(px(7.)).child(
                        div()
                            .id(("zone", r * 3 + i))
                            .size_full()
                            .rounded(px(8.))
                            .border_1()
                            .border_dashed()
                            .border_color(white(0.0))
                            .cursor_pointer()
                            .hover(|s| s.border_color(white(0.35)).bg(ca(CYAN, 0.06)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.patch_layout(cx, |d| d.anchor = anchor);
                            })),
                    ),
                );
            }
            zone_grid = zone_grid.child(zone_row);
        }

        div()
            .flex_none()
            .relative()
            .w(px(width))
            .h(px(height))
            .rounded(px(12.))
            .border_1()
            .border_color(line_strong())
            .overflow_hidden()
            // Sky and ground of a stand-in game scene.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(gpui::relative(0.69))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(c(0x15203A), 0.0),
                        linear_color_stop(c(0x9E6748), 1.0),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(gpui::relative(0.31))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(c(0x1D1A1B), 0.0),
                        linear_color_stop(c(0x0E0F12), 1.0),
                    )),
            )
            .child(mountains().absolute().top_0().left_0().size_full())
            .child(hud)
            .when(off, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(5.))
                                .rounded(px(8.))
                                .bg(ca(0x0A0C10, 0.7))
                                .text_size(px(12.))
                                .text_color(c(TEXT_SOFT))
                                .child("Overlay is off"),
                        ),
                )
            })
            .child(zone_grid)
    }

    /// Notes and warnings about how Windows shows the game, under the preview.
    fn render_present_status(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let pm = &s.present_mode;
        let fallback = pm.fallback_detected;
        let note = match (pm.game_window, pm.game_exe.as_deref()) {
            (GameWindowState::Windowed, Some(exe))
                if !fallback && !pm.mpo_active && pm.present_mode != PresentMode::Unknown =>
            {
                Some(format!(
                    "{exe} is in a window, and Windows always composes windowed games, so this isn’t \
                     caused by the overlay. Borderless fullscreen gets Independent Flip."
                ))
            }
            (GameWindowState::Background, Some(exe))
                if !fallback && !pm.mpo_active && pm.present_mode != PresentMode::Unknown =>
            {
                Some(format!(
                    "{exe} isn’t in front right now, so Windows is composing it. This isn’t caused \
                     by the overlay."
                ))
            }
            _ => None,
        };
        let warning = pm.warning.clone().filter(|_| fallback);
        let suggestions = pm.suggestions.clone();

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .mt(px(10.))
            .when_some(note, |d, note| {
                d.child(
                    div()
                        .px(px(4.))
                        .text_size(px(11.5))
                        .text_color(c(FAINT))
                        .child(note),
                )
            })
            .when_some(warning, |d, warning| {
                d.child(
                    banner(AMBER)
                        .flex_col()
                        .items_start()
                        .child(banner_text(
                            "The overlay may be costing the game Independent Flip",
                            warning,
                            AMBER_TEXT,
                        ))
                        .child(div().flex().flex_wrap().gap(px(8.)).children(
                            suggestions.into_iter().enumerate().map(|(i, sug)| {
                                let label: SharedString = match sug {
                                    MpoFallbackSuggestion::SwitchToDockMode => {
                                        "Show it on my second screen".into()
                                    }
                                    MpoFallbackSuggestion::LowerGraphCadence { suggested_hz } => {
                                        format!(
                                            "Update the graph {} times a second",
                                            suggested_hz.as_hz()
                                        )
                                        .into()
                                    }
                                    MpoFallbackSuggestion::HideFrametimeGraph => {
                                        "Hide the frame time graph".into()
                                    }
                                };
                                button_sm(
                                    ("suggestion", i),
                                    label,
                                    Btn::Warning,
                                    true,
                                    cx.listener(move |this, _, _, cx| {
                                        this.patch_layout(cx, |d| match sug {
                                            MpoFallbackSuggestion::SwitchToDockMode => {
                                                d.monitor = MonitorSelection::Dock {
                                                    monitor_index: None,
                                                };
                                            }
                                            MpoFallbackSuggestion::LowerGraphCadence {
                                                suggested_hz,
                                            } => d.graph_hz = suggested_hz,
                                            MpoFallbackSuggestion::HideFrametimeGraph => {
                                                d.sections.frametime_graph.enabled = false;
                                            }
                                        });
                                    }),
                                )
                            }),
                        )),
                )
            })
            .when_some(s.overlay_error.clone(), |d, err| {
                d.child(
                    div()
                        .px(px(4.))
                        .text_size(px(12.))
                        .text_color(c(CORAL))
                        .child(err),
                )
            })
    }

    // ------------------------------------------------------------------ layouts & style

    fn render_layouts(&self, cx: &mut Context<Self>) -> Div {
        let active_id = self.snapshot.active_layout.preset_id.clone();
        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for (idx, l) in self.snapshot.layouts.iter().enumerate() {
            let id = l.preset_id.clone();
            let selected = id == active_id;
            chips = chips.child(
                chip(
                    ("layout", idx),
                    l.name.clone(),
                    selected,
                    cx.listener(move |this, _, _, cx| {
                        let r = this.core.select_overlay_preset(&id);
                        this.local_result(r, cx);
                    }),
                )
                .when(edited_built_in(l), |d| {
                    d.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(if selected { ca(CYAN, 0.75) } else { c(FAINT) })
                            .child("Edited"),
                    )
                }),
            );
        }
        let save_open = self.save_copy_field.is_some();
        chips = chips.child(
            div()
                .id("layout-save-copy")
                .flex()
                .items_center()
                .gap(px(5.))
                .h(px(26.))
                .px(px(10.))
                .rounded_full()
                .border_1()
                .border_dashed()
                .border_color(line_strong())
                .text_size(px(12.))
                .text_color(c(SECTION))
                .cursor_pointer()
                .group(ICO_HOST)
                .hover(|s| s.text_color(c(TEXT)).border_color(white(0.25)))
                .child(ico_hover(
                    if save_open { icons::X } else { icons::PLUS },
                    11.,
                    SECTION,
                    c(TEXT),
                ))
                .child(if save_open { "Cancel" } else { "Save as new" })
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.save_copy_field.take().is_none() {
                        let field = cx.new(|cx| {
                            TextField::new(cx, "", "Name, e.g. Ultrawide minimal").max_chars(44)
                        });
                        let sub = cx
                            .subscribe(&field, |this, _, _: &Submit, cx| this.save_layout_copy(cx));
                        field.update(cx, |f, cx| f.focus_handle(cx).focus(window, cx));
                        this.save_copy_field = Some((field, sub));
                    }
                    cx.notify();
                })),
        );
        let active = &self.snapshot.active_layout;
        if edited_built_in(active) {
            let id = active.preset_id.clone();
            chips = chips.child(
                div()
                    .id("layout-reset-chip")
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .h(px(26.))
                    .px(px(10.))
                    .rounded_full()
                    .border_1()
                    .border_dashed()
                    .border_color(line_strong())
                    .text_size(px(12.))
                    .text_color(c(SECTION))
                    .cursor_pointer()
                    .group(ICO_HOST)
                    .hover(|s| s.text_color(c(TEXT)).border_color(white(0.25)))
                    .child(ico_hover(icons::RESET, 11., SECTION, c(TEXT)))
                    .child(format!("Reset “{}”", active.name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let r = this.core.reset_overlay_preset(&id);
                        this.local_result(r, cx);
                    })),
            );
        }

        group().p(px(12.)).gap(px(10.)).child(chips).when_some(
            self.save_copy_field.as_ref().map(|(f, _)| f.clone()),
            |d, field| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().child(field))
                        .child(button_sm(
                            "save-layout",
                            "Save",
                            Btn::Primary,
                            true,
                            cx.listener(|this, _, _, cx| this.save_layout_copy(cx)),
                        )),
                )
            },
        )
    }

    /// Save the current layout under a new name (lowercase `a-z0-9-` slug).
    fn save_layout_copy(&mut self, cx: &mut Context<Self>) {
        let Some((field, _)) = self.save_copy_field.as_ref() else {
            return;
        };
        let name = field.read(cx).text().trim().to_string();
        let Some(slug) = layout_slug(&name) else {
            return;
        };
        let mut copy = self.snapshot.active_layout.clone();
        copy.preset_id = slug;
        copy.name = name;
        let r = self.core.update_overlay_layout(copy);
        self.save_copy_field = None;
        if r.is_ok() {
            self.show_notice("Layout saved", cx);
        }
        self.local_result(r, cx);
    }

    fn render_style(&self, cx: &mut Context<Self>) -> Div {
        let layout = &self.snapshot.active_layout;
        let style_card = |id: &'static str,
                          ori: OverlayOrientation,
                          title: &'static str,
                          cx: &mut Context<Self>| {
            let selected = layout.orientation == ori;
            let thumb = div()
                .relative()
                .h(px(58.))
                .rounded(px(7.))
                .overflow_hidden()
                .mb(px(8.))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(c(0x1D2A44), 0.0),
                    linear_color_stop(c(0x3A3F55), 1.0),
                ))
                .child(if ori == OverlayOrientation::Vertical {
                    div()
                        .absolute()
                        .top(px(6.))
                        .left(px(6.))
                        .w(px(30.))
                        .h(px(42.))
                        .rounded(px(4.))
                        .bg(ca(0x0A0C10, 0.8))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .pt(px(5.))
                        .px(px(5.))
                        .child(div().w(px(12.)).h(px(4.)).rounded(px(2.)).bg(c(0xCBD5E1)))
                        .child(div().w_full().h(px(3.)).rounded(px(2.)).bg(c(CYAN)))
                        .child(div().w(px(16.)).h(px(3.)).rounded(px(2.)).bg(c(GPU_ACCENT)))
                        .child(div().w(px(14.)).h(px(3.)).rounded(px(2.)).bg(c(CPU_ACCENT)))
                } else {
                    div()
                        .absolute()
                        .top(px(6.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .w(gpui::relative(0.72))
                                .h(px(9.))
                                .rounded_full()
                                .bg(ca(0x0A0C10, 0.8))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .px(px(6.))
                                .child(div().w(px(8.)).h(px(3.)).rounded(px(2.)).bg(c(0xCBD5E1)))
                                .child(div().w(px(14.)).h(px(3.)).rounded(px(2.)).bg(c(CYAN)))
                                .child(div().w(px(18.)).h(px(3.)).rounded(px(2.)).bg(c(GPU_ACCENT)))
                                .child(
                                    div().w(px(16.)).h(px(3.)).rounded(px(2.)).bg(c(CPU_ACCENT)),
                                ),
                        )
                });
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .p(px(10.))
                .rounded(px(12.))
                .border_1()
                .cursor_pointer()
                .when(selected, |d| {
                    d.border_color(ca(CYAN, 0.65)).bg(ca(CYAN, 0.06))
                })
                .when(!selected, |d| {
                    d.border_color(line())
                        .bg(card_bg())
                        .hover(|s| s.border_color(line_strong()))
                })
                .child(thumb)
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(TEXT_STRONG))
                        .child(title),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.patch_layout(cx, |d| {
                        d.orientation = ori;
                        let g = &mut d.sections.frametime_graph;
                        if ori == OverlayOrientation::Horizontal {
                            g.width_dip = g.width_dip.min(120);
                            g.height_dip = 18;
                        } else {
                            g.width_dip = g.width_dip.max(234);
                            g.height_dip = g.height_dip.max(34);
                        }
                    });
                }))
        };
        let entity = cx.entity();
        let shapes: Vec<(BarStyle, SharedString)> = vec![
            (BarStyle::FloatingPill, "Floating".into()),
            (BarStyle::CompactFlush, "Attached to edge".into()),
        ];
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(style_card(
                        "style-card",
                        OverlayOrientation::Vertical,
                        "Corner card",
                        cx,
                    ))
                    .child(style_card(
                        "style-bar",
                        OverlayOrientation::Horizontal,
                        "Top bar",
                        cx,
                    )),
            )
            .when(layout.orientation == OverlayOrientation::Horizontal, |d| {
                d.child(grouped(vec![
                    row(
                        "Shape",
                        None,
                        segmented(
                            "bar-shape",
                            &shapes,
                            layout.bar_style,
                            true,
                            move |b, _, cx| {
                                entity.update(cx, |this, cx| {
                                    this.patch_layout(cx, |d| d.bar_style = b)
                                });
                            },
                        ),
                    )
                    .into_any_element(),
                ]))
            })
    }

    // ------------------------------------------------------------------ what to show

    fn render_blocks(&self, cx: &mut Context<Self>) -> Div {
        let layout = &self.snapshot.active_layout;
        let mut list = div().flex().flex_col().gap(px(8.));
        for block in effective_order(layout) {
            list = list.child(self.render_block(layout, block, cx));
        }
        list
    }

    fn render_block(
        &self,
        layout: &OverlayLayout,
        block: OverlayBlockId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (title, accent) = block_meta(block);
        let enabled = is_block_enabled(layout, block);
        let metrics = if enabled {
            self.block_metrics(layout, block, cx)
        } else {
            Vec::new()
        };
        div()
            .id(SharedString::from(format!("block-{block:?}")))
            .rounded(px(12.))
            .border_1()
            .border_color(line())
            .bg(card_bg())
            .drag_over::<DraggedBlock>(|style, _, _, _| {
                style.border_color(ca(CYAN, 0.7)).bg(ca(CYAN, 0.06))
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedBlock, _, cx| {
                let moved = dragged.0;
                this.patch_layout(cx, |d| {
                    d.section_order = move_block(&effective_order(d), moved, block);
                });
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(6.))
                    .pr(px(12.))
                    .py(px(9.))
                    .child(
                        div()
                            .id(SharedString::from(format!("handle-{block:?}")))
                            .flex_none()
                            .p(px(3.))
                            .rounded(px(5.))
                            .text_color(c(FAINT))
                            .cursor(REORDER_CURSOR)
                            .group(ICO_HOST)
                            .hover(|s| s.bg(white(0.05)))
                            .child(ico_hover(icons::GRIP, 14., FAINT, c(TEXT_SOFT)))
                            .on_drag(DraggedBlock(block), move |_, offset, _, cx| {
                                cx.new(|_| DragGhost { title, offset })
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(3.))
                            .h(px(14.))
                            .rounded(px(2.))
                            .bg(c(accent)),
                    )
                    .child(
                        div().flex().flex_col().flex_1().min_w_0().child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if enabled { c(TEXT) } else { c(MUTED) })
                                .child(title),
                        ),
                    )
                    .child(switch(
                        SharedString::from(format!("toggle-{block:?}")),
                        enabled,
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.patch_layout(cx, |d| set_block_enabled(d, block, !enabled));
                        }),
                    )),
            )
            .when(!metrics.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .pl(px(39.))
                        .pr(px(12.))
                        .pb(px(11.))
                        .children(metrics),
                )
            })
    }

    fn block_metrics(
        &self,
        layout: &OverlayLayout,
        block: OverlayBlockId,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        type Get = fn(&OverlayLayout) -> bool;
        type Set = fn(&mut OverlayLayout, bool);
        let items: Vec<(&'static str, &'static str, Get, Set)> = match block {
            OverlayBlockId::FpsHeader => vec![
                (
                    "m-fps",
                    "FPS",
                    |l| l.sections.fps,
                    |l, v| l.sections.fps = v,
                ),
                (
                    "m-1pct",
                    "1% lows",
                    |l| l.sections.one_pct_low,
                    |l, v| l.sections.one_pct_low = v,
                ),
                (
                    "m-ftms",
                    "Frame time",
                    |l| l.sections.frametime_ms,
                    |l, v| l.sections.frametime_ms = v,
                ),
            ],
            OverlayBlockId::Gpu => vec![
                (
                    "m-gpu-name",
                    "Name",
                    |l| l.sections.gpu.show_name,
                    |l, v| l.sections.gpu.show_name = v,
                ),
                (
                    "m-gpu-temp",
                    "Temperature",
                    |l| l.sections.gpu.show_temp,
                    |l, v| l.sections.gpu.show_temp = v,
                ),
                (
                    "m-gpu-use",
                    "Usage",
                    |l| l.sections.gpu.show_usage,
                    |l, v| l.sections.gpu.show_usage = v,
                ),
                (
                    "m-gpu-clk",
                    "Clock",
                    |l| l.sections.gpu.show_clock,
                    |l, v| l.sections.gpu.show_clock = v,
                ),
                (
                    "m-gpu-pwr",
                    "Power",
                    |l| l.sections.gpu.show_power,
                    |l, v| l.sections.gpu.show_power = v,
                ),
                (
                    "m-gpu-fan",
                    "Fan speed",
                    |l| l.sections.gpu.show_fan_rpm,
                    |l, v| l.sections.gpu.show_fan_rpm = v,
                ),
            ],
            OverlayBlockId::Cpu => vec![
                (
                    "m-cpu-name",
                    "Name",
                    |l| l.sections.cpu.show_name,
                    |l, v| l.sections.cpu.show_name = v,
                ),
                (
                    "m-cpu-temp",
                    "Temperature",
                    |l| l.sections.cpu.show_temp,
                    |l, v| l.sections.cpu.show_temp = v,
                ),
                (
                    "m-cpu-use",
                    "Usage",
                    |l| l.sections.cpu.show_usage,
                    |l, v| l.sections.cpu.show_usage = v,
                ),
                (
                    "m-cpu-clk",
                    "Clock",
                    |l| l.sections.cpu.show_clock,
                    |l, v| l.sections.cpu.show_clock = v,
                ),
                (
                    "m-cpu-pwr",
                    "Power",
                    |l| l.sections.cpu.show_power,
                    |l, v| l.sections.cpu.show_power = v,
                ),
            ],
            OverlayBlockId::Memory => vec![
                (
                    "m-vram",
                    "Video memory",
                    |l| l.sections.gpu.show_vram,
                    |l, v| l.sections.gpu.show_vram = v,
                ),
                (
                    "m-ram",
                    "System memory",
                    |l| l.sections.ram,
                    |l, v| l.sections.ram = v,
                ),
            ],
            OverlayBlockId::FrametimeGraph | OverlayBlockId::UndervoltBadge => Vec::new(),
        };
        // Only the corner card has room for hardware names.
        let vertical = layout.orientation == OverlayOrientation::Vertical;
        items
            .into_iter()
            .filter(|(id, ..)| vertical || !id.ends_with("-name"))
            .map(|(id, label, get, set)| {
                let checked = get(layout);
                chip(
                    id,
                    label,
                    checked,
                    cx.listener(move |this, _, _, cx| this.patch_layout(cx, |d| set(d, !checked))),
                )
                .into_any_element()
            })
            .collect()
    }

    // ------------------------------------------------------------------ look & more options

    fn render_look(&self, cx: &mut Context<Self>) -> Div {
        let layout = &self.snapshot.active_layout;
        let size = self.slider(
            SliderKey::OverlaySize,
            layout.scale,
            Range::new(0.75, 1.75, 0.05),
            |this, v, cx| this.patch_layout(cx, |d| d.scale = v),
            None,
            cx,
        );
        let opacity = self.slider(
            SliderKey::OverlayOpacity,
            layout.opacity,
            Range::new(0.25, 1.0, 0.05),
            |this, v, cx| this.patch_layout(cx, |d| d.opacity = v),
            None,
            cx,
        );
        grouped(vec![
            row(
                "Size",
                None,
                with_value(size, format!("{:.0}%", layout.scale * 100.0)),
            )
            .into_any_element(),
            row(
                "Opacity",
                None,
                with_value(opacity, format!("{:.0}%", layout.opacity * 100.0)),
            )
            .into_any_element(),
        ])
    }

    fn render_more_options(&self, cx: &mut Context<Self>) -> Div {
        let layout = &self.snapshot.active_layout;
        let entity = cx.entity();
        let rates: Vec<(GraphCadenceHz, SharedString)> = vec![
            (GraphCadenceHz::Hz60, "60".into()),
            (GraphCadenceHz::Hz30, "30".into()),
            (GraphCadenceHz::Hz15, "15".into()),
            (GraphCadenceHz::Hz4, "4".into()),
        ];
        let y_axis = layout.sections.frametime_graph.y_axis;
        let fixed = matches!(y_axis, GraphYAxisMode::Fixed { .. });
        let scales: Vec<(bool, SharedString)> =
            vec![(false, "Auto".into()), (true, "Fixed".into())];
        let margin = self.slider(
            SliderKey::OverlayMargin,
            layout.margin_x as f32,
            Range::new(0.0, 120.0, 2.0),
            |this, v, cx| {
                this.patch_layout(cx, |d| {
                    d.margin_x = v.round() as i32;
                    d.margin_y = v.round() as i32;
                })
            },
            None,
            cx,
        );
        let active_id = layout.preset_id.clone();
        let is_built_in = BUILT_IN_PRESETS.contains(&active_id.as_str());
        let layout_name = layout.name.clone();

        let e_rate = entity.clone();
        let e_scale = entity.clone();
        let mut rows: Vec<AnyElement> = vec![
            row(
                "Graph updates",
                Some("Lower uses less GPU time".into()),
                segmented(
                    "graph-rate",
                    &rates,
                    layout.graph_hz,
                    true,
                    move |hz, _, cx| {
                        e_rate.update(cx, |this, cx| this.patch_layout(cx, |d| d.graph_hz = hz));
                    },
                ),
            )
            .into_any_element(),
            row(
                "Graph scale",
                None,
                segmented(
                    "graph-scale",
                    &scales,
                    fixed,
                    true,
                    move |want_fixed, _, cx| {
                        e_scale.update(cx, |this, cx| {
                            this.patch_layout(cx, |d| {
                                d.sections.frametime_graph.y_axis = if want_fixed {
                                    GraphYAxisMode::Fixed {
                                        min_ms: 0.0,
                                        max_ms: 33.3,
                                    }
                                } else {
                                    GraphYAxisMode::Auto {
                                        headroom_factor: 1.25,
                                        min_ceiling_ms: 10.0,
                                    }
                                };
                            })
                        });
                    },
                ),
            )
            .into_any_element(),
        ];
        if let GraphYAxisMode::Fixed { min_ms, max_ms } = y_axis {
            rows.push(
                row(
                    "Graph range",
                    None,
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(stepper("y-min", format!("{min_ms:.1}"), cx, |d, dir| {
                            if let GraphYAxisMode::Fixed { min_ms, max_ms } =
                                &mut d.sections.frametime_graph.y_axis
                            {
                                let next = (*min_ms + dir * 0.5).clamp(0.0, 200.0);
                                if next < *max_ms {
                                    *min_ms = next;
                                }
                            }
                        }))
                        .child(div().text_size(px(12.)).text_color(c(MUTED)).child("to"))
                        .child(stepper("y-max", format!("{max_ms:.1}"), cx, |d, dir| {
                            if let GraphYAxisMode::Fixed { min_ms, max_ms } =
                                &mut d.sections.frametime_graph.y_axis
                            {
                                let next = (*max_ms + dir).clamp(4.0, 500.0);
                                if next > *min_ms {
                                    *max_ms = next;
                                }
                            }
                        }))
                        .child(div().text_size(px(12.)).text_color(c(MUTED)).child("ms")),
                )
                .into_any_element(),
            );
        }
        rows.extend([
            row(
                "Hide from screen recordings",
                Some("Display capture in OBS or Discord won’t show it".into()),
                switch(
                    "capture",
                    layout.exclude_capture,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.patch_layout(cx, |d| d.exclude_capture = !d.exclude_capture);
                    }),
                ),
            )
            .into_any_element(),
            row(
                "OLED burn-in protection",
                None,
                switch(
                    "oled",
                    layout.oled_pixel_shift,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.patch_layout(cx, |d| d.oled_pixel_shift = !d.oled_pixel_shift);
                    }),
                ),
            )
            .into_any_element(),
            row("Display", None, self.render_display_picker(cx)).into_any_element(),
            row(
                "Distance from edge",
                None,
                with_value(margin, format!("{} px", layout.margin_x)),
            )
            .into_any_element(),
            row(
                if is_built_in {
                    format!("Reset “{layout_name}”")
                } else {
                    format!("Delete “{layout_name}”")
                },
                None,
                if is_built_in {
                    button_sm(
                        "layout-reset",
                        "Reset",
                        Btn::Secondary,
                        true,
                        cx.listener(move |this, _, _, cx| {
                            let r = this.core.reset_overlay_preset(&active_id);
                            this.local_result(r, cx);
                        }),
                    )
                } else {
                    button_sm(
                        "layout-delete",
                        "Delete",
                        Btn::Danger,
                        true,
                        cx.listener(move |this, _, _, cx| {
                            let r = this.core.delete_overlay_layout(&active_id);
                            this.local_result(r, cx);
                        }),
                    )
                },
            )
            .into_any_element(),
        ]);
        div().flex().flex_col().child(grouped(rows)).child(
            div()
                .mt(px(10.))
                .mx(px(4.))
                .text_size(px(11.5))
                .text_color(c(FAINT))
                .child(
                    "If G-Sync flickers, set millivolt-overlay.exe to Fixed Refresh in the \
                         NVIDIA Control Panel. Games in exclusive fullscreen can’t show any \
                         overlay that isn’t injected.",
                ),
        )
    }

    fn render_display_picker(&self, cx: &mut Context<Self>) -> Div {
        let layout = &self.snapshot.active_layout;
        let mut options: Vec<(String, MonitorSelection)> = vec![
            ("Main display".into(), MonitorSelection::Primary),
            (
                "Second screen (automatic)".into(),
                MonitorSelection::Dock {
                    monitor_index: None,
                },
            ),
        ];
        for m in &self.snapshot.monitors {
            options.push((
                format!(
                    "Display {} · {} × {}{}",
                    m.index + 1,
                    m.width,
                    m.height,
                    if m.is_primary { " (main)" } else { "" }
                ),
                MonitorSelection::Index { index: m.index },
            ));
        }
        for m in self.snapshot.monitors.iter().filter(|m| !m.is_primary) {
            options.push((
                format!("Beside the game on display {}", m.index + 1),
                MonitorSelection::Dock {
                    monitor_index: Some(m.index),
                },
            ));
        }
        let current = options
            .iter()
            .find(|(_, sel)| *sel == layout.monitor)
            .map_or_else(|| "Main display".to_string(), |(l, _)| l.clone());
        let open = self.display_menu_open;
        let mut menu = menu_panel()
            .absolute()
            .top(px(32.))
            .right_0()
            .w(px(280.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.display_menu_open = false;
                cx.notify();
            }));
        for (i, (label, sel)) in options.into_iter().enumerate() {
            menu = menu.child(
                menu_item(("monitor", i), label, sel == layout.monitor).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.display_menu_open = false;
                        this.patch_layout(cx, |d| d.monitor = sel);
                    }),
                ),
            );
        }
        div()
            .relative()
            .child(
                select_trigger("display-picker", current, open).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.display_menu_open = !open;
                        cx.notify();
                    }),
                ),
            )
            .when(open, |d| d.child(deferred(menu).with_priority(1)))
    }
}

fn stepper(
    id: &'static str,
    value: String,
    cx: &mut Context<MainView>,
    apply: fn(&mut OverlayLayout, f32),
) -> Div {
    let step_button = |suffix: &'static str,
                       glyph: &'static str,
                       dir: f32,
                       cx: &mut Context<MainView>| {
        div()
            .id(SharedString::from(format!("{id}-{suffix}")))
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(white(0.06))
            .text_color(c(TEXT_SOFT))
            .cursor_pointer()
            .hover(|s| s.bg(white(0.1)))
            .child(glyph)
            .on_click(cx.listener(move |this, _, _, cx| this.patch_layout(cx, |d| apply(d, dir))))
    };
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(step_button("dec", "−", -1.0, cx))
        .child(
            div()
                .w(px(38.))
                .flex()
                .justify_center()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(TEXT))
                .child(value),
        )
        .child(step_button("inc", "+", 1.0, cx))
}

/// Whether `layout` is a built-in layout that differs from how Millivolt ships it. Every
/// change on this page edits the selected layout, so this shows when that happened.
fn edited_built_in(layout: &OverlayLayout) -> bool {
    built_in_overlay_presets()
        .iter()
        .any(|b| b.preset_id == layout.preset_id && b != layout)
}

/// Layout id for a "Save as new" name: lowercase `a-z0-9-`, trimmed of dashes, at most 44
/// chars; never one of the built-in ids.
pub fn layout_slug(name: &str) -> Option<String> {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' {
            slug.push(ch);
            last_dash = ch == '-';
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(44).collect();
    let slug = slug.trim_end_matches('-').to_string();
    (!slug.is_empty() && !BUILT_IN_PRESETS.contains(&slug.as_str())).then_some(slug)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_block_matches_drop_target_position() {
        let order = default_section_order();
        // Drag CPU onto GPU: CPU takes GPU's slot, GPU shifts down.
        let next = move_block(&order, OverlayBlockId::Cpu, OverlayBlockId::Gpu);
        assert_eq!(
            next,
            vec![
                OverlayBlockId::FpsHeader,
                OverlayBlockId::FrametimeGraph,
                OverlayBlockId::Cpu,
                OverlayBlockId::Gpu,
                OverlayBlockId::Memory,
                OverlayBlockId::UndervoltBadge,
            ]
        );
        // Dropping on itself is a no-op.
        assert_eq!(
            move_block(&order, OverlayBlockId::Gpu, OverlayBlockId::Gpu),
            order
        );
    }

    #[test]
    fn only_changed_built_in_layouts_count_as_edited() {
        for preset in built_in_overlay_presets() {
            assert!(!edited_built_in(&preset), "{}", preset.preset_id);
            // A saved copy read back from disk is unchanged too.
            let json = preset.to_json_pretty().expect("valid preset");
            let read = OverlayLayout::from_json_str(&json).expect("round trip");
            assert!(!edited_built_in(&read), "{}", preset.preset_id);
            let mut moved = read;
            moved.orientation = match moved.orientation {
                OverlayOrientation::Vertical => OverlayOrientation::Horizontal,
                OverlayOrientation::Horizontal => OverlayOrientation::Vertical,
            };
            assert!(edited_built_in(&moved), "{}", preset.preset_id);
        }
        let mut copy = OverlayLayout::classic_compact();
        copy.preset_id = "my-hud".into();
        copy.orientation = OverlayOrientation::Horizontal;
        assert!(!edited_built_in(&copy));
    }

    #[test]
    fn save_copy_slug_rules() {
        assert_eq!(
            layout_slug("Ultrawide Minimal!").as_deref(),
            Some("ultrawide-minimal")
        );
        assert_eq!(layout_slug("  --My   HUD--  ").as_deref(), Some("my-hud"));
        assert_eq!(layout_slug("Top Bar"), None);
        assert_eq!(layout_slug("???"), None);
        assert_eq!(layout_slug(&"a".repeat(60)).map(|s| s.len()), Some(44));
    }

    #[test]
    fn effective_order_dedupes_and_appends_missing_blocks() {
        let mut layout = OverlayLayout::classic_compact();
        layout.section_order = vec![OverlayBlockId::Memory, OverlayBlockId::Memory];
        let order = effective_order(&layout);
        assert_eq!(order.len(), 6);
        assert_eq!(order[0], OverlayBlockId::Memory);
    }

    #[test]
    fn block_toggle_round_trips() {
        let mut layout = OverlayLayout::classic_compact();
        for block in default_section_order() {
            set_block_enabled(&mut layout, block, false);
            assert!(!is_block_enabled(&layout, block), "{block:?}");
            set_block_enabled(&mut layout, block, true);
            assert!(is_block_enabled(&layout, block), "{block:?}");
        }
    }

    #[test]
    fn built_in_layouts_default_to_oled_protection() {
        assert!(OverlayLayout::classic_compact().oled_pixel_shift);
        assert!(OverlayLayout::top_bar().oled_pixel_shift);
    }
}

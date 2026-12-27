//! Overlay page: when to show the HUD, a live preview on a mock game screen (click a spot to
//! place it), saved layouts, style, what to show (drag to reorder), size and background, and
//! the less common options behind "More options". The preview mirrors `millivolt-overlay.exe`.

use gpui::{
    AnyElement, Context, Div, Focusable, FontWeight, IntoElement, SharedString, div, img,
    prelude::*, px,
};
use millivolt_shared::{
    AppAccent, BarStyle, GameWindowState, GraphCadenceHz, GraphYAxisMode, MonitorSelection,
    MpoFallbackSuggestion, OverlayAnchor, OverlayBlockId, OverlayLayout, OverlayOrientation,
    OverlayVisibilityMode, PresentMode, PresentMonStatus, default_section_order,
    shipped_overlay_preset,
};

use crate::overlay_preview::{
    PREVIEW_GAP, preview_margins, preview_screen_size, preview_side_width,
};
use crate::slider::{Range, with_value};
use crate::text_field::{Submit, TextField};
use crate::theme::{
    AMBER, AMBER_TEXT, CORAL, MEM_ACCENT, SLATE, c, ca, cpu_accent, cyan, faint, gpu_accent,
    line_strong, mint, muted, section, text, text_soft, text_strong, white,
};
use crate::view::{MainView, SliderKey};
use crate::widgets::{
    Btn, DragGhost, ICO_HOST, REORDER_CURSOR, banner, banner_text, button_sm, centered_label,
    centered_text, chip, disclosure, dropdown, focus_ring, group, grouped, ico, ico_hover, icons,
    menu_item, menu_panel, page_header, row, section_label, section_label_with, segmented,
    segmented_full_width, segmented_with_pictures, select_trigger, switch,
};

const BUILT_IN_PRESETS: [&str; 3] = ["classic-compact", "top-bar", "minimal"];

fn block_meta(id: OverlayBlockId) -> (&'static str, u32) {
    match id {
        OverlayBlockId::FpsHeader => ("Frame rate", cyan()),
        OverlayBlockId::FrametimeGraph => ("Frame time graph", cyan()),
        OverlayBlockId::Gpu => ("Graphics card", gpu_accent()),
        OverlayBlockId::Cpu => ("Processor", cpu_accent()),
        OverlayBlockId::Memory => ("Memory", MEM_ACCENT),
        OverlayBlockId::UndervoltBadge => ("Undervolt status", mint()),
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

/// Only the corner card has room for the 1% low.
fn shows_one_pct_low(layout: &OverlayLayout) -> bool {
    layout.orientation == OverlayOrientation::Vertical
}

pub fn is_block_enabled(layout: &OverlayLayout, id: OverlayBlockId) -> bool {
    let s = &layout.sections;
    match id {
        OverlayBlockId::FpsHeader => {
            s.fps || s.frametime_ms || (s.one_pct_low && shows_one_pct_low(layout))
        }
        OverlayBlockId::FrametimeGraph => s.frametime_graph.enabled,
        OverlayBlockId::Cpu => s.cpu.enabled,
        OverlayBlockId::Gpu => s.gpu.enabled,
        OverlayBlockId::Memory => s.ram || s.gpu.show_vram,
        OverlayBlockId::UndervoltBadge => layout.show_undervolt_indicator,
    }
}

pub fn set_block_enabled(layout: &mut OverlayLayout, id: OverlayBlockId, enabled: bool) {
    let one_pct_low = shows_one_pct_low(layout);
    let s = &mut layout.sections;
    match id {
        OverlayBlockId::FpsHeader => {
            s.fps = enabled;
            s.frametime_ms = enabled;
            if one_pct_low {
                s.one_pct_low = enabled;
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

impl MainView {
    pub fn render_overlay_page(&mut self, viewport_width: f32, cx: &mut Context<Self>) -> Div {
        // A 16:9 stand-in screen with the essential controls beside it.
        let (screen_w, screen_h) = preview_screen_size(viewport_width);
        let tuning_only = self.snapshot.settings.tuning_only;
        let bench_running = self.snapshot.bench.running;
        let tuning_only_bar = if tuning_only {
            banner(cyan())
                .mt(px(16.))
                .child(crate::widgets::ico(icons::TUNING_ONLY, 22.).text_color(c(cyan())))
                .child(banner_text(
                    "Tuning only is on",
                    if bench_running {
                        "Finish the current test before turning off Tuning only."
                    } else if self.pawnio_driver_installed() {
                        "Game detection, frame monitoring, in-game capture and the overlay are \
                         paused. The PawnIO driver stays installed."
                    } else {
                        "Game detection, frame monitoring, in-game capture and the overlay are paused."
                    },
                    crate::theme::text_strong(),
                ))
                .child(button_sm(
                    "overlay-exit-tuning-only",
                    "Turn off Tuning only",
                    Btn::Primary,
                    !bench_running,
                    cx.listener(|this, _, _, cx| {
                        this.edit_settings(cx,move |core| core.set_tuning_only(false));
                    }),
                ))
        } else {
            group()
                .mt(px(16.))
                .flex_row()
                .items_center()
                .gap(px(12.))
                .px(px(14.))
                .py(px(12.))
                .text_size(px(12.))
                .text_color(c(text_soft()))
                .child(crate::widgets::ico(icons::TUNING_ONLY, 22.).text_color(c(cyan())))
                .child(banner_text(
                    "Tuning only",
                    if bench_running {
                        "Finish the current test to change this setting."
                    } else {
                        "Pause game detection, frame monitoring, in-game capture and the overlay."
                    },
                    crate::theme::text_strong(),
                ))
                .child(button_sm(
                    "overlay-enter-tuning-only",
                    "Turn on Tuning only",
                    Btn::Secondary,
                    !bench_running,
                    cx.listener(|this, _, _, cx| {
                        this.edit_settings(cx, move |core| core.set_tuning_only(true));
                    }),
                ))
        };
        div()
            .flex()
            .flex_col()
            .child(page_header("Overlay"))
            .child(tuning_only_bar)
            .child(
                div()
                    .mt(px(16.))
                    .flex()
                    .items_start()
                    .gap(px(PREVIEW_GAP))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .w(px(screen_w)).flex_none().debug_selector(|| "preview-screen".into()).child(self.render_screen(screen_w, screen_h, cx))
                            .child(
                                div()
                                    .px(px(2.))
                                    .text_size(px(11.5))
                                    .text_color(c(faint()))
                                    .child(
                                        "Click any corner or edge of the preview to move the overlay.",
                                    ),
                            ),
                    )
                    .child(self.render_preview_side(preview_side_width(viewport_width),cx)),
            )
            .child(self.render_present_status(cx))
            .child(section_label("Appearance"))
            .child(self.render_overlay_appearance(cx))
            .child(section_label_with(
                "Metrics",
                "Drag a row to reorder",
            ))
            .child(self.render_blocks(cx))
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
    fn render_preview_side(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let mode = self.snapshot.overlay_visibility_mode;
        let entity = cx.entity();
        let modes: Vec<(OverlayVisibilityMode, SharedString)> = vec![
            (OverlayVisibilityMode::InGamesOnly, "In games".into()),
            (OverlayVisibilityMode::AlwaysOn, "Always".into()),
            (OverlayVisibilityMode::Off, "Off".into()),
        ];
        let label = |title: &'static str| {
            div()
                .mx(px(1.))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(section()))
                .child(title)
        };
        let (dot, text, showing, ignore_exe) = self.present_summary();
        div()
            .flex_none()
            .debug_selector(|| "preview-controls".into())
            .w(px(width))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(label(if self.snapshot.settings.tuning_only {
                "Off in Tuning only"
            } else {
                "Show overlay"
            }))
            .child(segmented_full_width(
                "overlay-mode",
                &modes,
                mode,
                !self.snapshot.settings.tuning_only,
                move |m, _, cx| {
                    entity.update(cx, |this, cx| this.set_overlay_mode(m, cx));
                },
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .mx(px(1.))
                    .mb(px(8.))
                    .text_size(px(12.))
                    .text_color(c(muted()))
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
                            .child(div().text_color(c(faint())).child(showing))
                            .when_some(ignore_exe, |d, exe| {
                                d.child(
                                    div()
                                        .id("not-a-game")
                                        .text_color(c(cyan()))
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(c(crate::theme::text_strong())))
                                        .child("Not a game?")
                                        .tab_index(0)
                                        .focus_visible(crate::widgets::focus_ring)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let exe = exe.clone();
                                            this.edit_settings(cx, move |core| {
                                                core.ignore_game_exe(&exe)
                                            });
                                        })),
                                )
                            }),
                    ),
            )
            .child(self.render_preset_header(cx))
            .child(self.render_layouts(cx))
    }

    /// Status dot, what the game watcher sees, whether the overlay shows, and the game's exe
    /// for "Not a game?" (only while it was picked automatically).
    fn present_summary(&self) -> (u32, String, &'static str, Option<String>) {
        let s = &self.snapshot;
        let pm = &s.present_mode;
        let pm_down = matches!(s.presentmon_status, PresentMonStatus::Unavailable { .. });
        let dot = if s.settings.tuning_only {
            SLATE
        } else if pm_down {
            CORAL
        } else if pm.fallback_detected {
            AMBER
        } else if pm.mpo_active {
            mint()
        } else {
            SLATE
        };
        let text: String = match &pm.game_exe {
            _ if s.settings.tuning_only => "Game monitoring is paused in Tuning only.".into(),
            _ if pm_down => {
                "FPS needs Intel’s PresentMon service, which isn’t running. See Settings › Sensors."
                    .into()
            }
            Some(exe) if pm.present_mode != PresentMode::Unknown => {
                format!("{exe} · {}", pm.present_mode)
            }
            Some(exe) if pm.frames_unavailable => {
                format!("{exe} · FPS isn’t available on a virtual display")
            }
            Some(exe) if pm.virtual_display => format!("{exe} · on a virtual display"),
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
        let preview = self.hud_preview.image();
        let hud_size = preview
            .as_ref()
            .map(|(_, w, h)| (*w, *h))
            .unwrap_or((0.0, 0.0));
        let (mx, my) = preview_margins(
            layout,
            (width, height),
            hud_size,
            self.hud_preview.margin_scale(),
        );

        let mut hud = div().absolute().opacity(if off { 0.18 } else { 1.0 });
        hud = match layout.anchor {
            OverlayAnchor::TopLeft => hud.top(px(my)).left(px(mx)),
            OverlayAnchor::TopCenter => hud.top(px(my)).left_0().right_0().flex().justify_center(),
            OverlayAnchor::TopRight => hud.top(px(my)).right(px(mx)),
            OverlayAnchor::BottomLeft => hud.bottom(px(my)).left(px(mx)),
            OverlayAnchor::BottomCenter => hud
                .bottom(px(my))
                .left_0()
                .right_0()
                .flex()
                .justify_center(),
            OverlayAnchor::BottomRight => hud.bottom(px(my)).right(px(mx)),
        };
        let hud =
            hud.children(preview.map(|(image, w, h)| img(image).flex_none().w(px(w)).h(px(h))));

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
                            .hover(|s| s.border_color(white(0.35)).bg(ca(cyan(), 0.06)))
                            .tab_index(0)
                            .focus_visible(crate::widgets::focus_ring)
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
            .child(crate::alpine::valley())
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
                                .bg(ca(crate::theme::app_bg(), 0.7))
                                .text_size(px(12.))
                                .text_color(c(text_soft()))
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
                        .text_color(c(faint()))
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

    // ------------------------------------------------------------------ presets

    /// Fixed-height header above the preset list; Reset appears on the right without shifting
    /// the layout when the active shipped preset is edited.
    fn render_preset_header(&self, cx: &mut Context<Self>) -> Div {
        let active = &self.snapshot.active_layout;
        let show_reset = edited_built_in(active);
        let reset_id = active.preset_id.clone();
        div()
            .mx(px(1.))
            .h(px(22.))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(section()))
                    .child("Preset"),
            )
            .when(show_reset, |d| {
                d.child(
                    div()
                        .id("layout-reset-chip")
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .h(px(22.))
                        .px(px(8.))
                        .rounded_full()
                        .border_1()
                        .border_dashed()
                        .border_color(line_strong())
                        .text_size(px(11.5))
                        .text_color(c(section()))
                        .tab_index(0)
                        .focus_visible(focus_ring)
                        .cursor_pointer()
                        .group(ICO_HOST)
                        .hover(|s| s.text_color(c(text())).border_color(white(0.25)))
                        .child(ico_hover(icons::RESET, 10.5, section(), c(text())))
                        .child(centered_text("Reset", 11.5, 20.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let reset_id = reset_id.clone();
                            this.edit_settings(cx, move |core| {
                                core.reset_overlay_preset(&reset_id)
                            });
                        })),
                )
            })
    }

    fn render_layouts(&self, cx: &mut Context<Self>) -> Div {
        let active_id = self.snapshot.active_layout.preset_id.clone();
        let mut rows = div().flex().flex_col().gap(px(4.));
        for (idx, l) in self.snapshot.layouts.iter().enumerate() {
            let id = l.preset_id.clone();
            let selected = id == active_id;
            let edited = edited_built_in(l);
            rows = rows.child(
                div()
                    .id(("layout", idx))
                    .w_full()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .border_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .tab_index(0)
                    .focus_visible(focus_ring)
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.bg(ca(cyan(), 0.12))
                            .border_color(ca(cyan(), 0.45))
                            .text_color(c(text_strong()))
                    })
                    .when(!selected, |d| {
                        d.border_color(line_strong())
                            .text_color(c(section()))
                            .hover(|s| s.border_color(white(0.2)))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(11.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(selected, |d| {
                                        d.child(ico(icons::CHECK, 11.).text_color(c(cyan())))
                                    }),
                            )
                            .child(div().min_w_0().text_ellipsis().child(centered_label(
                                l.name.clone(),
                                12.,
                                26.,
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .flex_none()
                            .when(edited, |d| {
                                d.child(
                                    centered_text("Edited", 10.5, 26.)
                                        .flex_none()
                                        .text_size(px(10.5))
                                        .text_color(if selected {
                                            ca(cyan(), 0.75)
                                        } else {
                                            c(faint())
                                        }),
                                )
                            })
                            .when(self.snapshot.layouts.len() > 1, |d| {
                                let remove_id = l.preset_id.clone();
                                let confirm =
                                    edited || !BUILT_IN_PRESETS.contains(&l.preset_id.as_str());
                                d.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "remove-preset-{}",
                                            l.preset_id
                                        )))
                                        .size(px(20.))
                                        .rounded(px(5.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .group(ICO_HOST)
                                        .hover(|s| s.bg(white(0.09)))
                                        .child(ico_hover(icons::X, 10., faint(), c(text_strong())))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let id = remove_id.clone();
                                            if confirm {
                                                this.request_delete(
                                                    crate::view::DeleteItem::Layout(id),
                                                    cx,
                                                );
                                            } else {
                                                this.edit_settings(cx, move |core| {
                                                    core.delete_overlay_layout(&id).map(|_| ())
                                                });
                                            }
                                        })),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.edit_settings(cx, move |core| core.select_overlay_preset(&id));
                    })),
            );
        }
        // Offer any shipped preset not currently in the user's list so presets can be toggled in
        // and out without losing the ability to bring them back.
        for preset_id in BUILT_IN_PRESETS {
            let Some(shipped) = shipped_overlay_preset(preset_id) else {
                continue;
            };
            if self.snapshot.layouts.iter().any(|l| {
                l.preset_id.eq_ignore_ascii_case(&shipped.preset_id)
                    || l.name.eq_ignore_ascii_case(&shipped.name)
            }) {
                continue;
            }
            let label = format!("+ {}", shipped.name);
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("add-{preset_id}")))
                    .w_full()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .border_1()
                    .border_dashed()
                    .border_color(line_strong())
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(c(section()))
                    .tab_index(0)
                    .focus_visible(focus_ring)
                    .cursor_pointer()
                    .hover(|s| s.text_color(c(text())).border_color(white(0.25)))
                    .child(centered_text(label, 12., 26.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let preset = shipped.clone();
                        this.edit_settings(cx, move |core| core.update_overlay_layout(preset));
                    })),
            );
        }

        group().p(px(6.)).child(rows)
    }

    /// Save the current layout under a new name (lowercase `a-z0-9-` slug).
    fn save_layout_copy(&mut self, cx: &mut Context<Self>) {
        let Some((field, _)) = self.save_copy_field.as_ref() else {
            return;
        };
        let name = field.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.toast_error = Some("Enter a name for the layout.".into());
            cx.notify();
            return;
        }
        let base = layout_slug(&name).unwrap_or_else(|| "preset".into());
        let mut slug = base.clone();
        let mut suffix = 2;
        while self
            .snapshot
            .layouts
            .iter()
            .any(|layout| layout.preset_id == slug)
        {
            slug = format!("{base}-{suffix}");
            suffix += 1;
        }
        let mut copy = self.snapshot.active_layout.clone();
        copy.preset_id = slug;
        copy.name = name;
        self.save_copy_field = None;
        self.edit_settings(cx, move |core| core.update_overlay_layout(copy));
    }

    // ------------------------------------------------------------------ metrics

    fn render_blocks(&self, cx: &mut Context<Self>) -> Div {
        let layout = &self.snapshot.active_layout;
        let rows: Vec<AnyElement> = effective_order(layout)
            .into_iter()
            .map(|block| self.render_block(layout, block, cx).into_any_element())
            .collect();
        grouped(rows)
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
            .drag_over::<DraggedBlock>(|style, _, _, _| style.bg(ca(cyan(), 0.08)))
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
                    .gap(px(9.))
                    .pl(px(8.))
                    .pr(px(14.))
                    .py(px(10.))
                    .child(
                        div()
                            .id(SharedString::from(format!("handle-{block:?}")))
                            .flex_none()
                            .p(px(3.))
                            .rounded(px(5.))
                            .text_color(c(faint()))
                            .cursor(REORDER_CURSOR)
                            .group(ICO_HOST)
                            .hover(|s| s.bg(white(0.05)))
                            .child(ico_hover(icons::GRIP, 13., faint(), c(text_soft())))
                            .on_drag(DraggedBlock(block), move |_, offset, _, cx| {
                                cx.new(|_| DragGhost {
                                    title: title.into(),
                                    offset,
                                })
                            }),
                    )
                    .child(div().flex_none().size(px(6.)).rounded_full().bg(c(accent)))
                    .child(
                        div().flex().flex_col().flex_1().min_w_0().child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if enabled { c(text()) } else { c(muted()) })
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
                        .pl(px(40.))
                        .pr(px(14.))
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
        // Only the corner card shows hardware names and 1% lows.
        let vertical = layout.orientation == OverlayOrientation::Vertical;
        items
            .into_iter()
            .filter(|(id, ..)| vertical || (!id.ends_with("-name") && *id != "m-1pct"))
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

    // ------------------------------------------------------------------ appearance & more options

    fn render_overlay_appearance(&self, cx: &mut Context<Self>) -> Div {
        let layout = &self.snapshot.active_layout;
        let entity = cx.entity();
        let size = self.slider(
            SliderKey::OverlaySize,
            layout.scale,
            Range::new(0.75, 1.75, 0.05),
            |this, v, cx| this.patch_layout(cx, |d| d.scale = (v * 100.0).round() / 100.0),
            Some(Self::save_active_layout),
            cx,
        );
        let opacity = self.slider(
            SliderKey::OverlayOpacity,
            layout.opacity,
            Range::new(0.25, 1.0, 0.05),
            |this, v, cx| this.patch_layout(cx, |d| d.opacity = (v * 100.0).round() / 100.0),
            Some(Self::save_active_layout),
            cx,
        );
        let colors: Vec<(Option<AppAccent>, SharedString)> = std::iter::once((None, "Auto".into()))
            .chain(AppAccent::ALL.map(|accent| (Some(accent), accent.label().into())))
            .collect();
        let pictures: Vec<_> = colors
            .iter()
            .map(|(color, _)| color.map(|accent| crate::settings::accent_label(accent).1))
            .collect();
        let color_entity = entity.clone();
        let flush = layout.orientation == OverlayOrientation::Horizontal
            && layout.bar_style == BarStyle::CompactFlush;
        let edge_margin = match layout.anchor {
            OverlayAnchor::TopCenter | OverlayAnchor::BottomCenter => layout.margin_y,
            _ => layout.margin_x,
        };
        let mut rows = vec![
            row(
                "Size",
                None,
                with_value(size, format!("{:.0}%", layout.scale * 100.0)),
            )
            .into_any_element(),
            row(
                "Opacity",
                Some("Only the background fades".into()),
                with_value(opacity, format!("{:.0}%", layout.opacity * 100.0)),
            )
            .into_any_element(),
            row(
                "Voltage color",
                Some("Auto matches your accent".into()),
                segmented_with_pictures(
                    "voltage-color",
                    &colors,
                    &pictures,
                    layout.voltage_color,
                    true,
                    move |color, _, cx| {
                        color_entity.update(cx, |this, cx| {
                            this.patch_layout(cx, |d| d.voltage_color = color)
                        });
                    },
                ),
            )
            .into_any_element(),
        ];
        if layout.orientation == OverlayOrientation::Vertical {
            rows.push(
                row(
                    "Usage bars",
                    Some("Under the GPU and CPU rows".into()),
                    switch(
                        "usage-bars",
                        layout.sections.usage_bars,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.patch_layout(cx, |d| {
                                d.sections.usage_bars = !d.sections.usage_bars;
                            });
                        }),
                    ),
                )
                .into_any_element(),
            );
        }
        if layout.orientation == OverlayOrientation::Horizontal {
            let shapes: Vec<(BarStyle, SharedString)> = vec![
                (BarStyle::FloatingPill, "Floating".into()),
                (BarStyle::CompactFlush, "Attached to edge".into()),
            ];
            rows.push(
                row(
                    "Bar style",
                    None,
                    segmented(
                        "bar-shape",
                        &shapes,
                        layout.bar_style,
                        true,
                        move |b, _, cx| {
                            entity
                                .update(cx, |this, cx| this.patch_layout(cx, |d| d.bar_style = b));
                        },
                    ),
                )
                .into_any_element(),
            );
        }
        if !flush {
            let margin = self.slider(
                SliderKey::OverlayMargin,
                edge_margin as f32,
                Range::new(0.0, 120.0, 2.0),
                |this, v, cx| {
                    this.patch_layout(cx, |d| {
                        d.margin_x = v.round() as i32;
                        d.margin_y = v.round() as i32;
                    })
                },
                Some(Self::save_active_layout),
                cx,
            );
            rows.push(
                row(
                    "Distance from edge",
                    None,
                    with_value(margin, format!("{edge_margin} px")),
                )
                .into_any_element(),
            );
        }
        grouped(rows)
    }

    fn render_more_options(&self, cx: &mut Context<Self>) -> Div {
        let layout = &self.snapshot.active_layout;
        let entity = cx.entity();
        let orientations: Vec<(OverlayOrientation, SharedString)> = vec![
            (OverlayOrientation::Vertical, "Corner card".into()),
            (OverlayOrientation::Horizontal, "Top bar".into()),
        ];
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
        let active_id = layout.preset_id.clone();
        let is_built_in = BUILT_IN_PRESETS.contains(&active_id.as_str());
        let layout_name = layout.name.clone();

        let e_ori = entity.clone();
        let e_rate = entity.clone();
        let e_scale = entity;
        let mut rows: Vec<AnyElement> = vec![
            row(
                "Shape",
                Some("Switch this preset between a corner card and a horizontal bar".into()),
                segmented(
                    "overlay-orientation",
                    &orientations,
                    layout.orientation,
                    true,
                    move |ori, _, cx| {
                        e_ori.update(cx, |this, cx| {
                            this.patch_layout(cx, |d| d.set_shape(ori));
                        });
                    },
                ),
            )
            .into_any_element(),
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
                        .child(div().text_size(px(12.)).text_color(c(muted())).child("to"))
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
                        .child(div().text_size(px(12.)).text_color(c(muted())).child("ms")),
                )
                .into_any_element(),
            );
        }
        let save_row = if let Some((field, _)) = self.save_copy_field.as_ref() {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(10.))
                .child(div().flex_1().child(field.clone()))
                .child(button_sm(
                    "save-layout",
                    "Save",
                    Btn::Primary,
                    true,
                    cx.listener(|this, _, _, cx| this.save_layout_copy(cx)),
                ))
                .child(button_sm(
                    "cancel-save-layout",
                    "Cancel",
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.save_copy_field = None;
                        cx.notify();
                    }),
                ))
                .into_any_element()
        } else {
            row(
                "Save as new preset",
                None,
                button_sm(
                    "layout-save-copy",
                    "Save copy",
                    Btn::Secondary,
                    true,
                    cx.listener(|this, _, window, cx| {
                        let field = cx.new(|cx| {
                            TextField::new(cx, "", "Name, e.g. Ultrawide minimal").max_chars(44)
                        });
                        let sub = cx
                            .subscribe(&field, |this, _, _: &Submit, cx| this.save_layout_copy(cx));
                        field.update(cx, |f, cx| f.focus_handle(cx).focus(window, cx));
                        this.save_copy_field = Some((field, sub));
                        cx.notify();
                    }),
                ),
            )
            .into_any_element()
        };
        rows.extend([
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
            save_row,
            row(
                if is_built_in {
                    format!("Reset or remove “{layout_name}”")
                } else {
                    format!("Delete “{layout_name}”")
                },
                None,
                if is_built_in {
                    let reset_id = active_id.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(button_sm(
                            "layout-reset",
                            "Reset",
                            Btn::Secondary,
                            edited_built_in(layout),
                            cx.listener(move |this, _, _, cx| {
                                let reset_id = reset_id.clone();
                                this.edit_settings(cx, move |core| {
                                    core.reset_overlay_preset(&reset_id)
                                });
                            }),
                        ))
                        .child(button_sm(
                            "layout-delete",
                            "Remove",
                            Btn::Danger,
                            self.snapshot.layouts.len() > 1,
                            cx.listener(move |this, _, _, cx| {
                                this.request_delete(
                                    crate::view::DeleteItem::Layout(active_id.clone()),
                                    cx,
                                );
                            }),
                        ))
                        .into_any_element()
                } else {
                    button_sm(
                        "layout-delete",
                        "Delete",
                        Btn::Danger,
                        self.snapshot.layouts.len() > 1,
                        cx.listener(move |this, _, _, cx| {
                            this.request_delete(
                                crate::view::DeleteItem::Layout(active_id.clone()),
                                cx,
                            );
                        }),
                    )
                    .into_any_element()
                },
            )
            .into_any_element(),
        ]);
        div().flex().flex_col().child(grouped(rows)).child(
            div()
                .mt(px(10.))
                .mx(px(1.))
                .text_size(px(11.5))
                .text_color(c(faint()))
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
        let mut menu = menu_panel().w(px(280.));
        for (i, (label, sel)) in options.into_iter().enumerate() {
            menu = menu.child(
                menu_item(("monitor", i), label, sel == layout.monitor).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.display_menu_open = false;
                        this.patch_layout(cx, |d| d.monitor = sel);
                    },
                )),
            );
        }
        dropdown(
            select_trigger("display-picker", current, open).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.display_menu_open = !open;
                    cx.notify();
                },
            )),
            open,
            menu,
            {
                let view = cx.entity();
                move |_, cx| {
                    view.update(cx, |this, cx| {
                        this.display_menu_open = false;
                        cx.notify();
                    })
                }
            },
        )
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
            .text_size(px(13.))
            .text_color(c(text_soft()))
            .cursor_pointer()
            .hover(|s| s.bg(white(0.1)))
            .child(centered_label(glyph, 13., 24.))
            .tab_index(0)
            .focus_visible(crate::widgets::focus_ring)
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
                .h(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(text()))
                .child(centered_label(value, 12.5, 24.)),
        )
        .child(step_button("inc", "+", 1.0, cx))
}

/// Whether `layout` is a shipped preset (built-in or opt-in Minimal) that differs from how
/// Millivolt ships it. Every change on this page edits the selected layout, so this shows when
/// that happened.
fn edited_built_in(layout: &OverlayLayout) -> bool {
    shipped_overlay_preset(&layout.preset_id).is_some_and(|shipped| !same_preset(&shipped, layout))
}

fn same_preset(shipped: &OverlayLayout, current: &OverlayLayout) -> bool {
    if (shipped.scale - current.scale).abs() > 1e-4
        || (shipped.opacity - current.opacity).abs() > 1e-4
    {
        return false;
    }
    let mut normalized = current.clone();
    normalized.scale = shipped.scale;
    normalized.opacity = shipped.opacity;
    normalized.theme = shipped.theme;
    normalized == *shipped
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
    fn minimal_is_an_independent_frame_only_layout() {
        let original = OverlayLayout::classic_compact();
        let copy = OverlayLayout::minimal();
        copy.validate().unwrap();
        assert_ne!(copy.preset_id, original.preset_id);
        assert_eq!(
            effective_order(&copy)
                .into_iter()
                .filter(|id| is_block_enabled(&copy, *id))
                .collect::<Vec<_>>(),
            [OverlayBlockId::FpsHeader, OverlayBlockId::FrametimeGraph]
        );
    }

    #[test]
    fn only_changed_built_in_layouts_count_as_edited() {
        let mut presets = millivolt_shared::built_in_overlay_presets();
        presets.push(OverlayLayout::minimal());
        for preset in presets {
            assert!(!edited_built_in(&preset), "{}", preset.preset_id);
            // A saved copy read back from disk is unchanged too.
            let json = preset.to_json_pretty().expect("valid preset");
            let read = OverlayLayout::from_json_str(&json).expect("round trip");
            assert!(!edited_built_in(&read), "{}", preset.preset_id);
            let mut moved = read.clone();
            moved.orientation = match moved.orientation {
                OverlayOrientation::Vertical => OverlayOrientation::Horizontal,
                OverlayOrientation::Horizontal => OverlayOrientation::Vertical,
            };
            assert!(edited_built_in(&moved), "{}", preset.preset_id);
            let mut edged = read.clone();
            edged.margin_x = 8;
            edged.margin_y = 8;
            assert!(edited_built_in(&edged), "{}", preset.preset_id);
            edged.margin_x = 6;
            edged.margin_y = 6;
            assert!(!edited_built_in(&edged), "{}", preset.preset_id);

            let mut colored = read.clone();
            colored.voltage_color = Some(AppAccent::Jade);
            assert!(edited_built_in(&colored), "{}", preset.preset_id);

            let opacity_range = Range::new(0.25, 1.0, 0.05);
            let mut op = read;
            if (op.opacity - 0.80).abs() < 1e-4 {
                op.opacity = (opacity_range.value_at((0.85 - 0.25) / 0.75) * 100.0).round() / 100.0;
                assert!(edited_built_in(&op), "{}", preset.preset_id);
                op.opacity = (opacity_range.value_at((0.80 - 0.25) / 0.75) * 100.0).round() / 100.0;
                assert!(!edited_built_in(&op), "{}", preset.preset_id);
            }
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
        for start in [OverlayLayout::classic_compact(), OverlayLayout::top_bar()] {
            let mut layout = start.clone();
            for block in default_section_order() {
                set_block_enabled(&mut layout, block, false);
                assert!(!is_block_enabled(&layout, block), "{block:?}");
                set_block_enabled(&mut layout, block, true);
                assert!(is_block_enabled(&layout, block), "{block:?}");
                assert_eq!(layout, start, "{block:?} forgot a reading");
            }
        }
    }

    #[test]
    fn built_in_layouts_default_to_oled_protection() {
        assert!(OverlayLayout::classic_compact().oled_pixel_shift);
        assert!(OverlayLayout::top_bar().oled_pixel_shift);
    }
}

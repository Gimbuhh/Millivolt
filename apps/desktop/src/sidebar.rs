//! Navigation, sidebar switches, favorite profiles and the footer GPU trend.
use std::sync::{Arc, LazyLock};

use gpui::{
    Bounds, Context, Div, FontWeight, Image, ImageFormat, IntoElement, MouseMoveEvent, PathBuilder,
    Pixels, SharedString, WindowControlArea, canvas, div, img, linear_color_stop, linear_gradient,
    point, prelude::*, px,
};
use millivolt_desktop_core::core::{DesktopStateSnapshot, favorite_entries};
use millivolt_desktop_core::trend::{GpuTrend, TREND_WINDOW_MS};
use millivolt_shared::{ActiveTuningState, OverlayVisibilityMode, SafetyState, SessionKind};

use crate::theme::{
    AMBER, CORAL, c, ca, cyan, faint, gpu_accent, line, mint, muted, text, text_strong, white,
};
use crate::tuning::applied_profile;
use crate::view::{MainView, NavTab};
use crate::widgets::{Btn, button_sm, centered_label, ico, icons, switch};

/// Sidebar width in logical pixels (shared with the Overlay page's preview sizing).
pub const SIDEBAR_WIDTH: f32 = 98.;

const BADGE_TEXT_SIZE: f32 = 11.;

const GRAPH_HEIGHT: f32 = 78.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Favorites,
    Trend,
}

/// Which reading the GPU graph shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrendMetric {
    #[default]
    Temperature,
    Power,
}

impl TrendMetric {
    fn unit(self) -> &'static str {
        match self {
            Self::Temperature => "°C",
            Self::Power => "W",
        }
    }

    fn color(self) -> u32 {
        match self {
            Self::Temperature => gpu_accent(),
            Self::Power => cyan(),
        }
    }

    fn format(self, v: f32) -> String {
        format!("{v:.0}")
    }
}

/// One drawable point: position along the minute (0..=1) and the reading.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TrendPoint {
    x: f32,
    value: f32,
    age_s: u64,
}

/// Points for `metric`, positioned by time so a partial minute fills in from the right. A
/// missing reading becomes `None`, which breaks the line rather than drawing a fake value.
fn trend_points(trend: &GpuTrend, metric: TrendMetric) -> Vec<Option<TrendPoint>> {
    let Some(latest) = trend.samples().last().map(|s| s.t_ms) else {
        return Vec::new();
    };
    trend
        .samples()
        .map(|s| {
            let value = match metric {
                TrendMetric::Temperature => s.temp_c,
                TrendMetric::Power => s.power_w,
            }?;
            Some(TrendPoint {
                // Measured back from the newest sample, so it is right-aligned even when the
                // clock started less than a minute ago.
                x: 1.0 - (latest - s.t_ms).min(TREND_WINDOW_MS) as f32 / TREND_WINDOW_MS as f32,
                value,
                age_s: (latest - s.t_ms).div_ceil(1000),
            })
        })
        .collect()
}

/// What the sidebar's Undervolt switch shows and allows. On means the card is tuned (everyday
/// profile, a profile being tried, or one that didn't confirm); switching off always returns it
/// to stock. Switching on applies the everyday profile, so it needs one.
#[derive(Clone, Debug, PartialEq, Eq)]
struct UndervoltRow {
    on: bool,
    enabled: bool,
    warning: Option<u32>,
    sub: &'static str,
}

fn undervolt_row(s: &DesktopStateSnapshot) -> UndervoltRow {
    let Some(svc) = s.service_state.as_ref().filter(|_| s.service_connected) else {
        return UndervoltRow {
            on: false,
            enabled: false,
            warning: Some(CORAL),
            sub: "Offline",
        };
    };
    if matches!(svc.safety, SafetyState::SafeMode { .. }) {
        let sub = if matches!(svc.active_tuning, ActiveTuningState::ApplyMismatch { .. }) {
            "Safe Mode · Unconfirmed"
        } else {
            "Safe Mode"
        };
        return UndervoltRow {
            on: false,
            enabled: false,
            warning: Some(CORAL),
            sub,
        };
    }
    match (&svc.active_tuning, &svc.daily_profile) {
        (ActiveTuningState::DailyActive { .. }, _) => UndervoltRow {
            on: true,
            enabled: true,
            warning: None,
            sub: "Every day",
        },
        (ActiveTuningState::SessionActive { .. }, _) => UndervoltRow {
            on: true,
            enabled: true,
            warning: None,
            sub: "Until reboot",
        },
        (ActiveTuningState::ApplyMismatch { .. }, _) => UndervoltRow {
            on: true,
            enabled: true,
            warning: Some(AMBER),
            sub: "Unconfirmed",
        },
        (ActiveTuningState::Stock, Some(_)) => UndervoltRow {
            on: false,
            enabled: true,
            warning: None,
            sub: "Off",
        },
        (ActiveTuningState::Stock, None) => UndervoltRow {
            on: false,
            enabled: false,
            warning: None,
            sub: "Not set up",
        },
    }
}

impl MainView {
    pub fn render_sidebar(
        &mut self,
        sidebar_height: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let h = f32::from(sidebar_height);
        // Reserve room for both switches before sizing the eight navigation buttons.
        let item_h = if h >= 640. {
            ((h - 208.) / 8.).floor().min(68.)
        } else {
            ((h - 154.) / 8.).floor().clamp(36., 53.)
        };
        let spacious = item_h >= 54.;
        // One job runs at a time; its page gets an amber "running" dot.
        let job = &self.snapshot.bench;
        let stress_running = job.running && job.kind == SessionKind::StressTest;
        let bench_running =
            job.running && matches!(job.kind, SessionKind::Queue | SessionKind::QuickCapture);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .id("sidebar-scroll")
            .overflow_y_scroll()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .pb(px(if spacious { 12. } else { 2. }))
            .border_r_1()
            .border_color(line())
            .bg(crate::theme::sidebar_bg())
            .pt(px(if spacious { 14. } else { 2. }))
            .child(self.nav_item(NavTab::Tuning, "Tuning", icons::BOLT, 0, false, item_h, cx))
            .child(self.nav_item(
                NavTab::AutoTune,
                "Auto-tune",
                icons::WAND,
                0,
                job.running && job.kind == SessionKind::AutoTune,
                item_h,
                cx,
            ))
            .child(self.nav_item(
                NavTab::Benchmark,
                "Benchmark",
                icons::BENCHMARK,
                0,
                bench_running,
                item_h,
                cx,
            ))
            .child(self.nav_item(
                NavTab::StressTest,
                "Stress test",
                icons::PULSE,
                0,
                stress_running,
                item_h,
                cx,
            ))
            .child(self.nav_item(
                NavTab::Overlay,
                "Overlay",
                icons::OVERLAY,
                0,
                false,
                item_h,
                cx,
            ))
            .child(div().flex_1().min_h(px(4.)))
            .child(self.render_quick_controls(spacious, cx))
            .child(
                div()
                    .id("favorites-button")
                    .debug_selector(|| "favorites-button".into())
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(if spacious { 5. } else { 1. }))
                    .h(px(item_h))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(c(if self.panel == Some(Panel::Favorites) {
                        mint()
                    } else {
                        muted()
                    }))
                    .hover(|s| s.bg(white(0.06)))
                    .tab_index(0)
                    .focus_visible(crate::widgets::focus_ring)
                    .child(
                        ico(icons::STAR, if spacious { 20. } else { 17. }).text_color(c(
                            if self.panel == Some(Panel::Favorites) {
                                mint()
                            } else {
                                muted()
                            },
                        )),
                    )
                    .child(crate::widgets::centered_text("Favorites", 12., 16.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.panel =
                            (this.panel != Some(Panel::Favorites)).then_some(Panel::Favorites);
                        this.editing_favorites = false;
                        if this.panel.is_some() {
                            this.panel_focus.focus(window, cx);
                        }
                        cx.notify();
                    })),
            )
            .child(
                self.nav_item(
                    NavTab::Components,
                    "Updates",
                    icons::UPDATES,
                    self.snapshot
                        .components
                        .as_ref()
                        .map_or(0, |o| o.updates_waiting()),
                    false,
                    item_h,
                    cx,
                ),
            )
            .child(self.nav_item(
                NavTab::Settings,
                "Settings",
                icons::SETTINGS,
                0,
                false,
                item_h,
                cx,
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn nav_item(
        &self,
        tab: NavTab,
        label: &'static str,
        icon: &'static [u8],
        badge: usize,
        running: bool,
        item_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.tab == tab;
        let spacious = item_h >= 54.;
        let icon_sz = if spacious { 20. } else { 17. };
        div()
            .id(label)
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(if spacious { 5. } else { 1. }))
            .h(px(item_h))
            .text_size(px(12.))
            .tab_index(0)
            .focus_visible(crate::widgets::focus_ring)
            .cursor_pointer()
            .when(active, |d| {
                d.debug_selector(|| "selected-page".into())
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px((item_h - 34.) / 2.))
                            .w(px(3.))
                            .h(px(34.))
                            .rounded_full()
                            .bg(c(mint())),
                    )
                    .text_color(c(text_strong()))
            })
            .when(!active, |d| {
                d.text_color(c(crate::theme::text_soft()))
                    .hover(|s| s.bg(white(0.045)))
            })
            .child(ico(icon, icon_sz).text_color(if active { c(cyan()) } else { c(muted()) }))
            .child(crate::widgets::centered_text(label, 12., 16.))
            .when(running, |d| {
                // Amber = a benchmark or stress test is running (icon-state palette).
                d.child(
                    div()
                        .flex_none()
                        .absolute()
                        .top(px(4.))
                        .right(px(8.))
                        .size(px(14.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(ca(AMBER, 0.18))
                        .child(div().size(px(7.)).rounded_full().bg(c(AMBER))),
                )
            })
            .when(badge > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .absolute()
                        .top(px(4.))
                        .right(px(8.))
                        .min_w(px(18.))
                        .h(px(18.))
                        .px(px(5.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(ca(cyan(), 0.18))
                        .text_color(c(cyan()))
                        .text_size(px(BADGE_TEXT_SIZE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(centered_label(badge.to_string(), BADGE_TEXT_SIZE, 18.)),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.switch_tab(tab, cx)))
    }

    pub fn favorites_panel(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let full = self
            .snapshot
            .settings
            .favorite_profiles
            .iter()
            .all(Option::is_some);
        let editing = self.editing_favorites;
        div()
            .id("favorites-panel")
            .track_focus(&self.panel_focus)
            .debug_selector(|| "favorites-panel".into())
            .absolute()
            .left(px(SIDEBAR_WIDTH + 8.))
            .bottom(px(54.))
            .w(px(354.))
            .max_h(window.viewport_size().height - px(110.))
            .overflow_y_scroll()
            .occlude()
            .rounded(px(12.))
            .border_1()
            .border_color(crate::theme::line_strong())
            .shadow_lg()
            .bg(crate::theme::menu_bg())
            .p(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(px(10.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Favorites"),
                    )
                    .child(
                        button_sm(
                            "edit-favorites",
                            if editing {
                                "Done"
                            } else if full {
                                "Edit favorites"
                            } else {
                                "+ Add favorite"
                            },
                            Btn::Secondary,
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.editing_favorites = !this.editing_favorites;
                                cx.notify();
                            }),
                        )
                        .debug_selector(|| "edit-favorites".into()),
                    ),
            )
            .when(editing, |d| d.child(self.favorite_picker(full, cx)))
            .when(!editing, |d| {
                d.child(self.render_favorites(cx).unwrap_or_else(|| {
                    div()
                        .text_size(px(12.))
                        .text_color(c(muted()))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .py(px(16.))
                        .child(ico(icons::STAR, 22.).text_color(c(mint())))
                        .child("Star up to three profiles or presets here.")
                }))
            })
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                if event.position.x >= px(SIDEBAR_WIDTH) {
                    this.panel = None;
                    cx.notify();
                }
            }))
    }

    /// Keep editing separate from the one-click everyday apply actions.
    fn favorite_picker(&self, full: bool, cx: &mut Context<Self>) -> Div {
        use crate::tuning::{human_preset_name, preset_to_profile};
        let s = &self.snapshot;
        let family = self.active_family();
        let mut list = div()
            .id("favorite-picker")
            .debug_selector(|| "favorite-picker".into())
            .max_h(px(280.))
            .overflow_y_scroll();
        let label = |title: String| {
            div()
                .mt(px(8.))
                .mb(px(4.))
                .text_size(px(12.))
                .text_color(c(muted()))
                .child(title)
        };
        let mut choices = Vec::new();
        for profile in &s.settings.custom_profiles {
            choices.push((profile.id.clone(), profile.name.clone()));
        }
        let custom_count = choices.len();
        for preset in &s.vetted_presets {
            if (preset.family == family || crate::tuning::favorite_state(s, &preset.id).0)
                && let Some(profile) = preset_to_profile(preset)
            {
                choices.push((
                    profile.id,
                    format!("{} ({})", human_preset_name(preset), preset.family),
                ));
            }
        }
        for (i, (id, name)) in choices.into_iter().enumerate() {
            if i == custom_count {
                list = list.child(label("Presets".into()));
            } else if i == 0 {
                list = list.child(label("Custom profiles".into()));
            }
            let starred = s.settings.favorite_profiles.contains(&Some(id.clone()));
            let enabled = starred || !full;
            list = list.child(
                div()
                    .id(("favorite-choice", i))
                    .when(i == 0, |d| d.debug_selector(|| "first-choice".into()))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(32.))
                    .px(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .child(if starred {
                        ico(icons::STAR_FILL, 14.).text_color(c(AMBER))
                    } else {
                        ico(icons::STAR, 14.).text_color(c(muted()))
                    })
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(!enabled, |d| d.opacity(0.45))
                    .when(enabled, |d| {
                        d.tab_index(0)
                            .focus_visible(crate::widgets::focus_ring)
                            .cursor_pointer()
                            .hover(|st| st.bg(white(0.06)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = id.clone();
                                this.edit_settings(cx, move |core| core.toggle_favorite(&id));
                            }))
                    }),
            );
        }
        div()
            .child(label(
                if full {
                    "Favorites full. Unstar one to make room."
                } else {
                    "Star up to three profiles. Nothing is applied."
                }
                .into(),
            ))
            .child(list)
    }

    /// Overlay on/off (same toggle as the hotkey) and undervolt on/off.
    fn render_quick_controls(&self, spacious: bool, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let mode = s.overlay_visibility_mode;
        let overlay_on = mode != OverlayVisibilityMode::Off;
        let overlay_sub = if s.settings.tuning_only {
            "Tuning only"
        } else {
            match mode {
                OverlayVisibilityMode::InGamesOnly => "In games",
                OverlayVisibilityMode::AlwaysOn => "Always on",
                OverlayVisibilityMode::Off => "Off",
            }
        };

        let uv = undervolt_row(s);
        let (uv_sub, uv_warn): (SharedString, Option<u32>) = match self.busy {
            Some("reset") => ("Resetting…".into(), None),
            Some("undervolt" | "favorite") => ("Applying…".into(), None),
            _ => (uv.sub.into(), uv.warning),
        };
        let uv_on = uv.on;
        // Switching Undervolt off always stays enabled as the Stock escape hatch, while
        // switching on waits for any running benchmark/stress/Auto-tune job to finish.
        let uv_enabled = uv.enabled && self.busy.is_none() && (uv_on || !s.bench.running);

        let row = || {
            div()
                .flex()
                .flex_none()
                .flex_col()
                .items_center()
                .gap(px(if spacious { 5. } else { 2. }))
                .py(px(if spacious { 8. } else { 3. }))
        };
        let title = |label: &'static str| {
            crate::widgets::centered_text(label, 12., 16.)
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(text_strong()))
        };
        let status = |label: SharedString, warning: Option<u32>| {
            div()
                .text_center()
                .text_size(px(11.))
                .line_height(px(14.))
                .text_color(c(warning.unwrap_or_else(muted)))
                .child(label)
        };
        let overlay_label = title("Overlay");
        let overlay_label = if s.settings.tuning_only {
            overlay_label
                .id("quick-overlay-tuning-only")
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(crate::widgets::focus_ring)
                .on_click(cx.listener(|this, _, _, cx| this.switch_tab(NavTab::Overlay, cx)))
                .into_any_element()
        } else {
            overlay_label.into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .mx(px(9.))
            .mb(px(if spacious { 16. } else { 12. }))
            .rounded(px(12.))
            .bg(crate::widgets::card_bg())
            .border_1()
            .border_color(line())
            .child(
                row()
                    .debug_selector(|| "rail-overlay".into())
                    .child(overlay_label)
                    .child(switch(
                        "quick-overlay-switch",
                        overlay_on,
                        !s.settings.tuning_only,
                        cx.listener(|this, _, _, cx| {
                            this.edit_settings(cx, |core| Ok(core.toggle_overlay()));
                        }),
                    ))
                    .child(status(overlay_sub.into(), None)),
            )
            .child(div().mx(px(12.)).h(px(1.)).bg(line()))
            .child(
                row()
                    .debug_selector(|| "rail-undervolt".into())
                    .child(title("Undervolt"))
                    .child(switch(
                        "quick-undervolt-switch",
                        uv_on,
                        uv_enabled,
                        cx.listener(move |this, _, _, cx| {
                            if uv_on {
                                this.reset_to_stock(cx);
                            } else {
                                this.apply_everyday_profile(cx);
                            }
                        }),
                    ))
                    .child(status(uv_sub, uv_warn)),
            )
    }

    /// Starred profiles in Favorites; picking one makes it the everyday profile.
    fn render_favorites(&self, cx: &mut Context<Self>) -> Option<Div> {
        let s = &self.snapshot;
        let favorites = favorite_entries(&s.settings);
        if favorites.is_empty() {
            return None;
        }
        let svc = s.service_state.as_ref().filter(|_| s.service_connected);
        let can_apply = self.busy.is_none()
            && !s.bench.running
            && svc.is_some_and(|v| !matches!(v.safety, SafetyState::SafeMode { .. }));
        let (current, everyday) = applied_profile(s);
        let mut list = div().flex().flex_col().gap(px(6.));
        for fav in favorites {
            let active = svc.is_some() && current.as_ref() == Some(&fav.profile_id);
            let clickable = can_apply && !(active && everyday);
            let id = fav.profile_id;
            let Some(profile) = self.core.profile_for_apply(&id) else {
                continue;
            };
            let [(_, mut voltage), (_, mut clock), (_, memory)] =
                crate::tuning::spec_cells(&profile);
            if let millivolt_shared::CurveSpec::Preset { preset_id } = &profile.curve
                && let Some(p) = crate::tuning::preset_for_id(&s.vetted_presets, preset_id.as_str())
            {
                voltage = format!("{} mV", p.max_mv);
                clock = p.mhz_pct.map_or("Factory".into(), |v| format!("{v:+}%"));
            }
            list = list.child(
                div()
                    .id(("favorite", fav.slot))
                    .when(fav.slot == 0, |d| {
                        d.debug_selector(|| "favorite-card".into())
                    })
                    .flex_none()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if active { ca(mint(), 0.45) } else { line() })
                    .bg(if active {
                        ca(mint(), 0.08)
                    } else {
                        white(0.025)
                    })
                    .px(px(10.))
                    .py(px(9.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(fav.label),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(c(if active { mint() } else { muted() }))
                                    .child(match (active, everyday) {
                                        (true, true) => "In use",
                                        (true, false) => "Trying / Use every day",
                                        _ => "Use every day",
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(3.))
                            .text_size(px(11.5))
                            .text_color(c(muted()))
                            .child(format!("{voltage} / {clock} \u{b7} {memory} VRAM")),
                    )
                    .when(clickable, |d| {
                        d.tab_index(0)
                            .focus_visible(crate::widgets::focus_ring)
                            .cursor_pointer()
                            .hover(|st| st.bg(white(0.045)).text_color(c(text())))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apply_favorite(id.clone(), cx);
                            }))
                    })
                    .when(!can_apply, |d| d.opacity(0.5)),
            );
        }
        Some(list)
    }

    pub fn trend_panel(&self, window: &gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.snapshot;
        // Ends where the Power reading does, so it opens above the readings it belongs to.
        let right = (window.viewport_size().width - self.trend_edge.get()).max(px(12.));
        sidebar_box()
            .id("trend-panel")
            .debug_selector(|| "trend-panel".into())
            .track_focus(&self.panel_focus)
            .absolute()
            .bottom(px(54.))
            .right(right)
            .w(px(370.))
            .bg(crate::theme::menu_bg())
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    if event.position.y < window.viewport_size().height - px(44.) {
                        this.panel = None;
                        cx.notify();
                    }
                }),
            )
            .px(px(12.))
            .py(px(11.))
            .when(!s.service_connected, |d| {
                d.child(
                    div()
                        .mb(px(6.))
                        .text_size(px(11.5))
                        .text_color(c(CORAL))
                        .child(crate::widgets::service_unavailable_text(s).0),
                )
            })
            .child(self.render_trend(cx))
    }

    fn render_trend(&self, cx: &mut Context<Self>) -> Div {
        let metric = self.trend_metric;
        let gpu = self.snapshot.telemetry.as_ref().map(|t| &t.gpu);
        let current = match metric {
            TrendMetric::Temperature => gpu.and_then(|g| g.temp_c),
            TrendMetric::Power => gpu.and_then(|g| g.power_w),
        }
        .filter(|v| v.is_finite());
        let points = trend_points(&self.trend, metric);
        let values: Vec<f32> = points.iter().flatten().map(|p| p.value).collect();
        let range = values
            .iter()
            .copied()
            .fold(None, |acc: Option<(f32, f32)>, v| {
                Some(acc.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))))
            });
        let hover = self
            .trend_hover
            .and_then(|i| points.get(i).copied().flatten());

        let entity = cx.entity();
        let picker = crate::widgets::segmented(
            "footer-trend",
            &[
                (TrendMetric::Temperature, "Temperature".into()),
                (TrendMetric::Power, "Power".into()),
            ],
            metric,
            true,
            move |metric, _, cx| {
                entity.update(cx, |this, cx| {
                    this.trend_metric = metric;
                    this.trend_hover = None;
                    cx.notify();
                });
            },
        );
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .line_height(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(text_strong()))
                            .child(current.map_or_else(|| "n/a".into(), |v| metric.format(v))),
                    )
                    .when(current.is_some(), |d| {
                        d.child(
                            div()
                                .pb(px(2.))
                                .text_size(px(11.5))
                                .text_color(c(muted()))
                                .child(metric.unit()),
                        )
                    }),
            )
            .child(picker);

        let body = if values.len() >= 2 {
            let (lo, hi) = range.unwrap_or((0.0, 1.0));
            self.render_graph(points, (lo, hi), hover, metric, cx)
                .into_any_element()
        } else if !points.is_empty() && values.is_empty() {
            div()
                .mt(px(6.))
                .text_size(px(11.))
                .text_color(c(faint()))
                .child("Not reported by this card")
                .into_any_element()
        } else {
            div().into_any_element()
        };

        div()
            .child(header)
            .child(body)
            .when_some(range, |d, (lo, hi)| {
                d.child(
                    div()
                        .mt(px(3.))
                        .flex()
                        .justify_between()
                        .text_size(px(10.5))
                        .text_color(c(faint()))
                        .child("Last minute")
                        .child(format!(
                            "Min {} {}    Max {} {}",
                            metric.format(lo),
                            metric.unit(),
                            metric.format(hi),
                            metric.unit()
                        )),
                )
            })
    }

    fn render_graph(
        &self,
        points: Vec<Option<TrendPoint>>,
        (lo, hi): (f32, f32),
        hover: Option<TrendPoint>,
        metric: TrendMetric,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let color = metric.color();
        let pad = ((hi - lo) * 0.15).max(1.0);
        let (lo, hi) = (lo - pad, hi + pad);
        let bounds_cell = self.trend_bounds.clone();
        let xs: Vec<Option<f32>> = points.iter().map(|p| p.map(|p| p.x)).collect();
        let tip = hover.map(|p| {
            let age = if p.age_s == 0 {
                "now".to_string()
            } else {
                format!("{} s ago", p.age_s)
            };
            (
                p.x,
                format!("{} {} · {age}", metric.format(p.value), metric.unit()),
            )
        });

        div()
            .id("trend-graph")
            .relative()
            .mt(px(5.))
            .h(px(GRAPH_HEIGHT))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let b = this.trend_bounds.get();
                let width = f32::from(b.size.width);
                if width <= 0.0 {
                    return;
                }
                let fx = (f32::from(e.position.x - b.origin.x) / width).clamp(0.0, 1.0);
                let nearest = xs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, x)| x.map(|x| (i, (x - fx).abs())))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i);
                if nearest != this.trend_hover {
                    this.trend_hover = nearest;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.trend_hover.take().is_some() {
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    move |bounds, _, _| bounds_cell.set(bounds),
                    move |bounds, _, window, _| {
                        paint_trend(window, bounds, &points, (lo, hi), hover, color);
                    },
                )
                .size_full(),
            )
            .when_some(tip, |d, (x, label)| {
                // Keep the 92 px tooltip inside the 136 px card width near both edges.
                let x = x.clamp(0.34, 0.66);
                d.child(
                    div()
                        .absolute()
                        .top(px(-22.))
                        .left(gpui::relative(x))
                        .ml(px(-46.))
                        .w(px(92.))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(5.))
                                .border_1()
                                .border_color(white(0.11))
                                .bg(crate::theme::tooltip_bg())
                                .text_size(px(10.5))
                                .text_color(c(text()))
                                .child(label),
                        ),
                )
            })
    }
}

fn paint_trend(
    window: &mut gpui::Window,
    bounds: Bounds<Pixels>,
    points: &[Option<TrendPoint>],
    (lo, hi): (f32, f32),
    hover: Option<TrendPoint>,
    color: u32,
) {
    let w = bounds.size.width;
    let h = bounds.size.height;
    let pos = |p: TrendPoint| {
        let fy = ((p.value - lo) / (hi - lo)).clamp(0.0, 1.0);
        point(bounds.origin.x + w * p.x, bounds.origin.y + h * (1.0 - fy))
    };
    // Each unbroken run of readings is its own line (and fill), so a gap stays a gap.
    for run in points.split(Option::is_none) {
        let run: Vec<TrendPoint> = run.iter().flatten().copied().collect();
        if run.len() < 2 {
            continue;
        }
        let bottom = bounds.origin.y + h;
        let mut fill = PathBuilder::fill();
        fill.move_to(point(pos(run[0]).x, bottom));
        for p in &run {
            fill.line_to(pos(*p));
        }
        fill.line_to(point(pos(run[run.len() - 1]).x, bottom));
        fill.close();
        if let Ok(path) = fill.build() {
            window.paint_path(
                path,
                linear_gradient(
                    180.,
                    linear_color_stop(ca(color, 0.25), 0.0),
                    linear_color_stop(ca(color, 0.0), 1.0),
                ),
            );
        }
        let mut stroke = PathBuilder::stroke(px(1.5));
        stroke.move_to(pos(run[0]));
        for p in &run[1..] {
            stroke.line_to(pos(*p));
        }
        if let Ok(path) = stroke.build() {
            window.paint_path(path, c(color));
        }
    }
    if let Some(p) = hover {
        let at = pos(p);
        let mut guide = PathBuilder::stroke(px(1.));
        guide.move_to(point(at.x, bounds.origin.y));
        guide.line_to(point(at.x, bounds.origin.y + h));
        if let Ok(path) = guide.build() {
            window.paint_path(path, white(0.25));
        }
        let r = px(2.5);
        let mut dot = PathBuilder::fill();
        dot.move_to(point(at.x - r, at.y));
        dot.arc_to(point(r, r), px(0.), false, true, point(at.x + r, at.y));
        dot.arc_to(point(r, r), px(0.), false, true, point(at.x - r, at.y));
        dot.close();
        if let Ok(path) = dot.build() {
            window.paint_path(path, c(color));
        }
    }
}

/// Surface for the footer graph.
fn sidebar_box() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(px(10.))
        .border_1()
        .border_color(line())
        .bg(white(0.025))
        .overflow_hidden()
}

/// Displayed size of the `mV` mark next to the name (the glyph's own 186:99 aspect).
const LOGO_WIDTH: f32 = 30.;
const LOGO_HEIGHT: f32 = 16.;
/// Part of the 256×256 app-icon canvas the `mV` strokes occupy, with a little margin.
const LOGO_VIEW_BOX: &str = "38 80 186 99";

/// The `mV` mark from the app icon (same artwork as the window and taskbar icon) without the
/// rounded tile behind it. GPUI rasterises an SVG at its intrinsic size and the GPU scales the
/// result, so the source is re-declared at the displayed size to stay crisp.
fn logo_svg(color: u32) -> String {
    let source = include_str!("../icons/src/app-icon.svg");
    let mut svg = source.replacen(
        r#"viewBox="0 0 256 256" width="256" height="256""#,
        &format!(r#"viewBox="{LOGO_VIEW_BOX}" width="{LOGO_WIDTH}" height="{LOGO_HEIGHT}""#),
        1,
    );
    // Drop the background tile (the first `<rect …/>` after `</defs>`; the clip rect lives in
    // `<defs>`).
    if let Some(defs_end) = svg.find("</defs>")
        && let Some(start) = svg[defs_end..].find("<rect").map(|i| defs_end + i)
        && let Some(end) = svg[start..].find("/>").map(|i| start + i + 2)
    {
        svg.replace_range(start..end, "");
    }
    let ink = format!("#{color:06X}");
    svg.replace("#38BDF8", &ink)
        .replace("#2DD4BF", &ink)
        .replace("#34D399", &ink)
}

fn logo() -> Arc<Image> {
    static LOGOS: LazyLock<[Arc<Image>; 6]> = LazyLock::new(|| {
        std::array::from_fn(|i| {
            let color = crate::theme::accent_color(
                millivolt_shared::AppTheme::ALL[i % 2],
                millivolt_shared::AppAccent::ALL[i / 2],
            );
            Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                logo_svg(color).into_bytes(),
            ))
        })
    });
    LOGOS[crate::theme::appearance_index()].clone()
}

pub fn brand() -> Div {
    div()
        .h(px(46.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(9.))
        .px(px(6.))
        .window_control_area(WindowControlArea::Drag)
        .child(img(logo()).flex_none().w(px(LOGO_WIDTH)).h(px(LOGO_HEIGHT)))
        .child(
            crate::widgets::centered_text("Millivolt", 14., 46.)
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(text_strong())),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::mocks::MockTelemetry;

    fn trend_with(values: &[Option<f32>]) -> GpuTrend {
        let mut trend = GpuTrend::default();
        let mut snap = MockTelemetry::default().snapshot;
        for (i, v) in values.iter().enumerate() {
            snap.timestamp_ms = i as u64 * 1_000;
            snap.gpu.temp_c = *v;
            trend.push(&snap);
        }
        trend
    }

    #[test]
    fn points_fill_from_the_right_and_keep_gaps() {
        let pts = trend_points(
            &trend_with(&[Some(50.0), None, Some(52.0)]),
            TrendMetric::Temperature,
        );
        assert_eq!(pts.len(), 3);
        assert!(pts[1].is_none(), "missing reading must stay a gap");
        let last = pts[2].expect("latest reading");
        assert!((last.x - 1.0).abs() < f32::EPSILON);
        assert_eq!(last.age_s, 0);
        let first = pts[0].expect("first reading");
        // Two seconds of history sit at the right end of a one-minute axis.
        assert!(first.x > 0.96 && first.x < 0.97, "{}", first.x);
        assert_eq!(first.age_s, 2);
    }

    #[test]
    fn logo_is_the_app_icon_mark_without_its_tile() {
        for color in [0x86d9bc, 0x27688d, 0x70519a] {
            let svg = logo_svg(color);
            assert!(svg.contains(LOGO_VIEW_BOX), "viewBox was not replaced");
            assert!(
                !svg.contains(r#"rx="54""#),
                "background tile is still there"
            );
            assert!(svg.contains("mv-top-clip"), "clip path must survive");
            assert_eq!(svg.matches("<path").count(), 2);
            assert!(svg.contains(&format!("#{color:06X}")));
        }
    }

    #[test]
    fn undervolt_switch_follows_the_service_state() {
        use millivolt_desktop_core::core::{AppCore, AppCoreConfig};
        use millivolt_desktop_core::service_bridge::MockServiceBridge;
        use millivolt_desktop_core::storage::DesktopPaths;
        use millivolt_shared::{ApplyMode, ProfileId, SafeModeReason};

        let dir = std::env::temp_dir().join(format!("millivolt-sidebar-uv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let svc = Arc::new(MockServiceBridge::new());
        let core = AppCore::with_service(
            AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
            svc.clone(),
        );
        core.refresh_service_state(false);

        // Stock and nothing to switch on to.
        let row = undervolt_row(&core.snapshot());
        assert!(!row.on && !row.enabled);
        assert_eq!(row.sub, "Not set up");
        assert_eq!(row.warning, None);

        // Trying a profile: on, and off is always allowed.
        let pid = ProfileId::new("rtx50-gddr7-power-2-moderate").unwrap();
        let profile = core.resolve_profile(&pid).unwrap();
        core.apply_profile(profile.clone(), ApplyMode::Session)
            .unwrap();
        let row = undervolt_row(&core.snapshot());
        assert!(row.on && row.enabled);
        assert_eq!(row.sub, "Until reboot");

        // Everyday profile active, then switched off: it stays available to switch back on.
        core.apply_profile(profile, ApplyMode::Daily).unwrap();
        let row = undervolt_row(&core.snapshot());
        assert!(row.on && row.enabled);
        assert_eq!(row.sub, "Every day");
        core.reset_to_stock(millivolt_shared::GpuSelector::Index(0))
            .unwrap();
        let row = undervolt_row(&core.snapshot());
        assert!(!row.on && row.enabled);
        assert_eq!(row.sub, "Off");

        // Safe mode blocks switching on.
        svc.set_safe_mode(SafeModeReason::Manual, Some(pid));
        core.refresh_service_state(false);
        let row = undervolt_row(&core.snapshot());
        assert!(!row.on && !row.enabled);
        assert_eq!(row.sub, "Safe Mode");
        assert_eq!(row.warning, Some(CORAL));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_trend_has_no_points() {
        assert!(trend_points(&GpuTrend::default(), TrendMetric::Power).is_empty());
    }
}

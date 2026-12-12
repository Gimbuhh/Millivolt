//! Sidebar: navigation, quick controls (overlay and undervolt switches, plus the starred
//! favorite profiles) and the GPU card with a last-minute temperature/power graph. Switching the
//! undervolt off returns the card to stock from any state.

use std::sync::{Arc, LazyLock};

use gpui::{
    Bounds, Context, Div, Font, FontWeight, Image, ImageFormat, IntoElement, MouseMoveEvent,
    PathBuilder, Pixels, SharedString, WindowControlArea, canvas, div, font, img,
    linear_color_stop, linear_gradient, point, prelude::*, px,
};
use millivolt_desktop_core::core::{DesktopStateSnapshot, favorite_entries};
use millivolt_desktop_core::trend::{GpuTrend, TREND_WINDOW_MS};
use millivolt_shared::{ActiveTuningState, OverlayVisibilityMode, SafetyState, SessionKind};

use crate::theme::{
    AMBER, CORAL, CYAN, FAINT, GPU_ACCENT, MINT, MUTED, TEXT, TEXT_STRONG, c, ca, line, white,
};
use crate::titlebar::profile_short;
use crate::tuning::applied_profile;
use crate::view::{MainView, NavTab, short_gpu_name};
use crate::widgets::{ico, icons, soon_pill, switch};

const BADGE_TEXT_SIZE: Pixels = px(11.);

/// How far to lift digits so they look centred in a pill.
///
/// GPUI centres a line on the font's ascent + descent, but digits span only the baseline to the
/// cap height, so they sit `(ascent - descent - cap height) / 2` below the box's centre (about
/// 1 px for an 11 px count in Segoe UI). Read from the font's own metrics, so it holds for
/// either UI font and every display scale.
fn digit_centering_lift(cx: &Context<MainView>, size: Pixels, weight: FontWeight) -> Pixels {
    let ts = cx.text_system();
    let font_id = ts.resolve_font(&Font {
        weight,
        ..font(crate::theme::ui_font())
    });
    let ascent = ts.ascent(font_id, size);
    let descent = ts.descent(font_id, size).abs();
    let cap = ts.cap_height(font_id, size);
    ((ascent - descent - cap) / 2.).max(px(0.))
}

/// Below this window height the graph is left out so the sidebar doesn't feel crowded.
const TREND_MIN_WINDOW_HEIGHT: f32 = 700.;
const GRAPH_HEIGHT: f32 = 38.;

/// Which reading the sidebar graph shows.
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
            Self::Temperature => GPU_ACCENT,
            Self::Power => CYAN,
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

/// What the sidebar's undervolt switch shows and allows. On means the card is tuned (everyday
/// profile, a profile being tried, or one that didn't confirm); switching off always returns it
/// to stock. Switching on applies the everyday profile, so it needs one.
#[derive(Clone, Debug, PartialEq, Eq)]
struct UndervoltRow {
    on: bool,
    enabled: bool,
    dot: u32,
    sub: String,
}

fn undervolt_row(s: &DesktopStateSnapshot) -> UndervoltRow {
    let Some(svc) = s.service_state.as_ref().filter(|_| s.service_connected) else {
        return UndervoltRow {
            on: false,
            enabled: false,
            dot: FAINT,
            sub: "Service offline".into(),
        };
    };
    if matches!(svc.safety, SafetyState::SafeMode { .. }) {
        return UndervoltRow {
            on: false,
            enabled: false,
            dot: CORAL,
            sub: "Paused by safe mode".into(),
        };
    }
    match (&svc.active_tuning, &svc.daily_profile) {
        (ActiveTuningState::DailyActive { profile_id }, _) => UndervoltRow {
            on: true,
            enabled: true,
            dot: MINT,
            sub: profile_short(s, profile_id.as_str()),
        },
        (ActiveTuningState::SessionActive { profile_id }, _) => UndervoltRow {
            on: true,
            enabled: true,
            dot: MINT,
            sub: format!("Trying {}", profile_short(s, profile_id.as_str())),
        },
        (ActiveTuningState::ApplyMismatch { .. }, _) => UndervoltRow {
            on: true,
            enabled: true,
            dot: AMBER,
            sub: "Couldn’t confirm".into(),
        },
        (ActiveTuningState::Stock, Some(p)) => UndervoltRow {
            on: false,
            enabled: true,
            dot: FAINT,
            sub: format!("Off · {}", profile_short(s, p.id.as_str())),
        },
        (ActiveTuningState::Stock, None) => UndervoltRow {
            on: false,
            enabled: false,
            dot: FAINT,
            sub: "Not set up".into(),
        },
    }
}

impl MainView {
    pub fn render_sidebar(&mut self, window_height: Pixels, cx: &mut Context<Self>) -> Div {
        let show_trend = f32::from(window_height) >= TREND_MIN_WINDOW_HEIGHT;
        let compact = !show_trend;
        // One job runs at a time; its page gets an amber "running" dot.
        let job = &self.snapshot.bench;
        let stress_running = job.running && job.kind == SessionKind::StressTest;
        let bench_running = job.running && job.kind != SessionKind::StressTest;
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(184.))
            .h_full()
            .px(px(10.))
            .pb(px(12.))
            .border_r_1()
            .border_color(line())
            .bg(white(0.012))
            .child(brand())
            // Grouped by task (concept 2, chosen 2026-12-11). Short windows swap the group
            // headers for thin lines so the quick controls and GPU card still fit.
            .child(nav_header("Undervolt", true, compact))
            .child(self.nav_item(NavTab::Tuning, "Tuning", icons::BOLT, 0, false, cx))
            .child(soon_nav("Auto-tune", icons::WAND))
            .child(nav_header("Test", false, compact))
            .child(self.nav_item(
                NavTab::Benchmark,
                "Benchmark",
                icons::BENCHMARK,
                0,
                bench_running,
                cx,
            ))
            .child(self.nav_item(
                NavTab::StressTest,
                "Stress test",
                icons::PULSE,
                0,
                stress_running,
                cx,
            ))
            .child(nav_header("App", false, compact))
            .child(self.nav_item(NavTab::Overlay, "Overlay", icons::OVERLAY, 0, false, cx))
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
                    cx,
                ),
            )
            .child(self.nav_item(NavTab::Settings, "Settings", icons::SETTINGS, 0, false, cx))
            .child(div().flex_1().min_h(px(12.)))
            .child(self.render_quick_controls(cx))
            .child(self.render_gpu_card(show_trend, cx))
    }

    fn nav_item(
        &self,
        tab: NavTab,
        label: &'static str,
        icon: &'static [u8],
        badge: usize,
        running: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.tab == tab;
        div()
            .id(label)
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(32.))
            .px(px(10.))
            .mb(px(2.))
            .rounded(px(7.))
            .text_size(px(13.))
            .cursor_pointer()
            .when(active, |d| d.bg(ca(CYAN, 0.12)).text_color(c(0xEAF6FD)))
            .when(!active, |d| {
                d.text_color(c(0xB9C1CC)).hover(|s| s.bg(white(0.045)))
            })
            .child(ico(icon, 16.).text_color(if active { c(CYAN) } else { c(0xA3ACB8) }))
            .child(div().flex_1().child(label))
            .when(running, |d| {
                // Amber = a benchmark or stress test is running (icon-state palette).
                d.child(
                    div()
                        .flex_none()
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
                let lift = digit_centering_lift(cx, BADGE_TEXT_SIZE, FontWeight::SEMIBOLD);
                d.child(
                    div()
                        .flex_none()
                        .min_w(px(18.))
                        .h(px(18.))
                        .px(px(5.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(ca(CYAN, 0.18))
                        .text_color(c(CYAN))
                        .text_size(BADGE_TEXT_SIZE)
                        .line_height(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        // Centred by text alignment, not by flex: GPUI rounds a text box's measured
                        // width up to a whole pixel, which put a lone digit about 1 px left of centre.
                        .child(
                            div()
                                .w_full()
                                .text_center()
                                .relative()
                                .top(-lift)
                                .child(badge.to_string()),
                        ),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.switch_tab(tab, cx)))
    }

    /// Overlay on/off (same toggle as the hotkey) and undervolt on/off.
    fn render_quick_controls(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let mode = s.overlay_visibility_mode;
        let overlay_on = mode != OverlayVisibilityMode::Off;
        let overlay_sub = match mode {
            OverlayVisibilityMode::InGamesOnly => "On in games",
            OverlayVisibilityMode::AlwaysOn => "Always on",
            OverlayVisibilityMode::Off => "Off",
        };

        let uv = undervolt_row(s);
        let uv_sub: SharedString = match self.busy {
            Some("reset") => "Returning to stock…".into(),
            Some("undervolt" | "favorite") => "Applying…".into(),
            _ => uv.sub.into(),
        };
        let uv_enabled = uv.enabled && self.busy.is_none();
        let uv_on = uv.on;

        let row = || {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(11.))
                .py(px(9.))
        };
        let row_text = |dot: u32, title: &'static str, sub: SharedString| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(TEXT))
                        .child(div().flex_none().size(px(6.)).rounded_full().bg(c(dot)))
                        .child(title),
                )
                .child(
                    div()
                        .pl(px(13.))
                        .text_size(px(11.))
                        .text_color(c(MUTED))
                        // Two lines, so "Trying <custom profile name>" fits the narrow sidebar.
                        .text_ellipsis()
                        .line_clamp(2)
                        .child(sub),
                )
        };

        let favorites = self.render_favorites(cx);
        sidebar_box()
            .child(
                row()
                    .child(row_text(
                        if overlay_on { CYAN } else { FAINT },
                        "Overlay",
                        overlay_sub.into(),
                    ))
                    .child(switch(
                        "quick-overlay-switch",
                        overlay_on,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.core.toggle_overlay();
                            this.refresh(cx);
                        }),
                    )),
            )
            .child(
                row()
                    .border_t_1()
                    .border_color(line())
                    .child(row_text(uv.dot, "Undervolt", uv_sub))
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
                    )),
            )
            .children(favorites)
    }

    /// Starred profiles under the undervolt switch; picking one makes it the everyday profile.
    fn render_favorites(&self, cx: &mut Context<Self>) -> Option<Div> {
        let s = &self.snapshot;
        let favorites = favorite_entries(&s.settings);
        if favorites.is_empty() {
            return None;
        }
        let svc = s.service_state.as_ref().filter(|_| s.service_connected);
        let can_apply = self.busy.is_none()
            && svc.is_some_and(|v| !matches!(v.safety, SafetyState::SafeMode { .. }));
        let daily_active = match applied_profile(s) {
            (Some(id), true) => Some(id),
            _ => None,
        };

        let mut list = div().flex().flex_col().pb(px(6.)).mt(px(-3.));
        for fav in favorites {
            let active = daily_active.as_ref() == Some(&fav.profile_id);
            let clickable = can_apply && !active;
            let id = fav.profile_id.clone();
            list =
                list.child(
                    div()
                        .id(("favorite", fav.slot))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .h(px(24.))
                        .mx(px(5.))
                        .pl(px(17.))
                        .pr(px(8.))
                        .rounded(px(6.))
                        .text_size(px(11.5))
                        // The profile in use gets a check in place of its star, so every label
                        // has the same room.
                        .child(div().flex_none().w(px(11.)).flex().justify_center().child(
                            if active {
                                ico(icons::CHECK, 11.).text_color(c(MINT))
                            } else {
                                ico(icons::STAR_FILL, 9.).text_color(ca(AMBER, 0.85))
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(if active { c(TEXT_STRONG) } else { c(MUTED) })
                                .child(fav.label),
                        )
                        .when(active, |d| d.bg(white(0.04)))
                        .when(clickable, |d| {
                            d.cursor_pointer()
                                .hover(|st| st.bg(white(0.045)).text_color(c(TEXT)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.apply_favorite(id.clone(), cx);
                                }))
                        })
                        .when(!can_apply, |d| d.opacity(0.5)),
                );
        }
        Some(list)
    }

    fn render_gpu_card(&self, show_trend: bool, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let gpu_name = short_gpu_name(
            s.telemetry
                .as_ref()
                .map(|t| t.gpu.name.as_str())
                .or(s.tuner_status.as_ref().and_then(|t| t.gpu_name.as_deref())),
        );

        sidebar_box()
            .mt(px(8.))
            .px(px(12.))
            .pt(px(11.))
            .pb(px(12.))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT))
                    .truncate()
                    .child(gpu_name),
            )
            .when(!s.service_connected, |d| {
                d.child(
                    div()
                        .mt(px(1.))
                        .text_size(px(11.5))
                        .text_color(c(CORAL))
                        .child(crate::widgets::service_unavailable_text(s).0),
                )
            })
            .when(show_trend, |d| d.child(self.render_trend(cx)))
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

        let pick = |m: TrendMetric, label: &'static str, cx: &mut Context<Self>| {
            let on = metric == m;
            div()
                .id(label)
                .px(px(1.))
                .cursor_pointer()
                .text_color(if on { c(0xC9D0D9) } else { c(FAINT) })
                .when(on, |d| d.font_weight(FontWeight::SEMIBOLD))
                .when(!on, |d| d.hover(|s| s.text_color(c(0xC9D0D9))))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.trend_metric = m;
                    this.trend_hover = None;
                    cx.notify();
                }))
        };

        let header = div()
            .flex()
            .items_end()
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
                            .text_color(c(TEXT_STRONG))
                            .child(current.map_or_else(|| "n/a".into(), |v| metric.format(v))),
                    )
                    .when(current.is_some(), |d| {
                        d.child(
                            div()
                                .pb(px(2.))
                                .text_size(px(11.5))
                                .text_color(c(MUTED))
                                .child(metric.unit()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .pb(px(3.))
                    .text_size(px(11.))
                    .text_color(c(FAINT))
                    .child(pick(TrendMetric::Temperature, "Temp", cx))
                    .child("·")
                    .child(pick(TrendMetric::Power, "Power", cx)),
            );

        let body = if values.len() >= 2 {
            let (lo, hi) = range.unwrap_or((0.0, 1.0));
            self.render_graph(points, (lo, hi), hover, metric, cx)
                .into_any_element()
        } else if !points.is_empty() && values.is_empty() {
            div()
                .mt(px(6.))
                .text_size(px(11.))
                .text_color(c(FAINT))
                .child("Not reported by this card")
                .into_any_element()
        } else {
            div().into_any_element()
        };

        div().mt(px(10.)).child(header).child(body).when_some(
            range.filter(|_| values.len() >= 2),
            |d, (lo, hi)| {
                d.child(
                    div()
                        .mt(px(3.))
                        .flex()
                        .justify_between()
                        .text_size(px(10.5))
                        .text_color(c(FAINT))
                        .child("Last minute")
                        .child(format!(
                            "{}–{} {}",
                            metric.format(lo),
                            metric.format(hi),
                            metric.unit()
                        )),
                )
            },
        )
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
            .when_some(tip, |d, (x, text)| {
                // Keep the label inside the card near the edges.
                let x = x.clamp(0.22, 0.78);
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
                                .bg(c(0x1E242E))
                                .text_size(px(10.5))
                                .text_color(c(TEXT))
                                .child(text),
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

/// Bordered box used for the quick controls and the GPU card.
fn sidebar_box() -> Div {
    div()
        .flex()
        .flex_col()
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
fn logo_svg() -> String {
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
    svg
}

fn logo() -> Arc<Image> {
    static LOGO: LazyLock<Arc<Image>> =
        LazyLock::new(|| Arc::new(Image::from_bytes(ImageFormat::Svg, logo_svg().into_bytes())));
    LOGO.clone()
}

/// Logo and name; doubles as a drag handle, level with the title bar.
/// Small uppercase group label above sidebar items, or a thin line in a short window.
fn nav_header(label: &'static str, first: bool, compact: bool) -> Div {
    if compact {
        return if first {
            div()
        } else {
            div().h(px(1.)).mx(px(8.)).my(px(8.)).bg(line())
        };
    }
    div()
        .px(px(10.))
        .pt(px(if first { 0. } else { 10. }))
        .pb(px(5.))
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(FAINT))
        .child(label.to_uppercase())
}

/// A page that isn't built yet: greyed out, not clickable, with a "Soon" pill.
fn soon_nav(label: &'static str, icon: &'static [u8]) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(32.))
        .px(px(10.))
        .mb(px(2.))
        .text_size(px(13.))
        .text_color(c(0x6B7480))
        .child(ico(icon, 16.).text_color(c(0x5D6672)))
        .child(div().flex_1().child(label))
        .child(soon_pill())
}

fn brand() -> Div {
    div()
        .h(px(62.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(9.))
        .px(px(6.))
        .window_control_area(WindowControlArea::Drag)
        .child(img(logo()).flex_none().w(px(LOGO_WIDTH)).h(px(LOGO_HEIGHT)))
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(TEXT_STRONG))
                .child("Millivolt"),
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
        let svg = logo_svg();
        assert!(svg.contains(LOGO_VIEW_BOX), "viewBox was not replaced");
        assert!(
            !svg.contains(r#"rx="54""#),
            "background tile is still there"
        );
        assert!(svg.contains("mv-top-clip"), "clip path must survive");
        assert_eq!(svg.matches("<path").count(), 2);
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

        // Trying a profile: on, and off is always allowed.
        let pid = ProfileId::new("rtx50-gddr7-power-2-moderate").unwrap();
        let profile = core.resolve_profile(&pid).unwrap();
        core.apply_profile(profile.clone(), ApplyMode::Session)
            .unwrap();
        let row = undervolt_row(&core.snapshot());
        assert!(row.on && row.enabled);
        assert!(row.sub.starts_with("Trying "), "{}", row.sub);

        // Everyday profile active, then switched off: it stays available to switch back on.
        core.apply_profile(profile, ApplyMode::Daily).unwrap();
        let row = undervolt_row(&core.snapshot());
        assert!(row.on && row.enabled);
        core.reset_to_stock(millivolt_shared::GpuSelector::Index(0))
            .unwrap();
        let row = undervolt_row(&core.snapshot());
        assert!(!row.on && row.enabled);
        assert!(row.sub.starts_with("Off · "), "{}", row.sub);

        // Safe mode blocks switching on.
        svc.set_safe_mode(SafeModeReason::Manual, Some(pid));
        core.refresh_service_state(false);
        let row = undervolt_row(&core.snapshot());
        assert!(!row.on && !row.enabled);
        assert_eq!(row.dot, CORAL);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_trend_has_no_points() {
        assert!(trend_points(&GpuTrend::default(), TrendMetric::Power).is_empty());
    }
}

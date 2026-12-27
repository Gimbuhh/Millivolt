//! The active profile, quick switches and native caption controls share the draggable title bar.
//! The footer keeps the GPU name, live readings and reset available on every page.
use gpui::{
    Context, Div, FontWeight, SharedString, Window, WindowControlArea, div, prelude::*, px,
};
use millivolt_desktop_core::core::{DesktopStateSnapshot, TrayVisualState};
use millivolt_shared::{
    ActiveTuningState, GpuStats, OverlayVisibilityMode, SafetyState, SessionKind,
};

use crate::sidebar::{Panel, TrendMetric};
use crate::theme::{
    AMBER, CLOSE_RED, CORAL, SLATE, c, ca, line, mint, muted, text_soft, text_strong, white,
};
use crate::tuning::preset_for_id;
use crate::view::MainView;
use crate::widgets::{ICO_HOST, centered_label, centered_text, ico_hover, icons, switch};

impl MainView {
    pub fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let (status_label, status_dot) = match self.busy {
            Some("reset") => ("Resetting…".into(), AMBER),
            Some("apply") => ("Applying…".into(), AMBER),
            _ => status_pill(s),
        };
        let (uv_on, uv_ready) = crate::sidebar::undervolt_switch(s);
        // Switching off stays enabled during a test as the way back to Stock. Switching on waits
        // for the test to finish.
        let uv_enabled = uv_ready && self.busy.is_none() && (uv_on || !s.bench.running);
        let maximized = window.is_maximized();

        let caption =
            |id: &'static str, area: WindowControlArea, glyph: &'static [u8], close: bool| {
                div()
                    .id(id)
                    .w(px(46.))
                    .h(px(46.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .group(ICO_HOST)
                    .window_control_area(area)
                    .when(close, |d| d.hover(|s| s.bg(c(CLOSE_RED))))
                    .when(!close, |d| d.hover(|s| s.bg(white(0.07))))
                    .child(ico_hover(
                        glyph,
                        10.,
                        crate::theme::text_soft(),
                        c(crate::theme::text_strong()),
                    ))
            };

        div()
            .flex_none()
            .flex()
            .flex_col()
            .bg(crate::theme::sidebar_bg())
            .border_b_1()
            .border_color(line())
            .child(
                div()
                    .h(px(46.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .pl(px(13.))
                            .pr(px(4.))
                            .window_control_area(WindowControlArea::Drag)
                            .child(crate::sidebar::brand())
                            .child(div().flex_1())
                            .when(s.mock_mode, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .h(px(20.))
                                        .px(px(7.))
                                        .rounded(px(5.))
                                        .bg(ca(AMBER, 0.15))
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(AMBER))
                                        .child(centered_label("Demo data", 10.5, 20.)),
                                )
                            }),
                    )
                    // The profile and switches are outside the drag area, or Windows would move
                    // the window instead.
                    .child(self.profile_button(status_label, status_dot, cx))
                    .child(
                        div()
                            .debug_selector(|| "titlebar-overlay".into())
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .ml(px(6.))
                            .pl(px(14.))
                            .border_l_1()
                            .border_color(line())
                            .child(
                                centered_text("Overlay", 12., 22.)
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(text_strong())),
                            )
                            .child(
                                switch(
                                    "overlay-switch",
                                    s.overlay_visibility_mode != OverlayVisibilityMode::Off,
                                    !s.settings.tuning_only,
                                    cx.listener(|this, _, _, cx| {
                                        this.edit_settings(cx, |core| Ok(core.toggle_overlay()));
                                    }),
                                )
                                .debug_selector(|| "overlay-switch".into()),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "titlebar-undervolt".into())
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .ml(px(12.))
                            .pl(px(12.))
                            .mr(px(16.))
                            .border_l_1()
                            .border_color(line())
                            .child(
                                centered_text("Undervolt", 12., 22.)
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(text_strong())),
                            )
                            .child(switch(
                                "undervolt-switch",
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
                    .child(caption(
                        "cap-min",
                        WindowControlArea::Min,
                        icons::CAP_MIN,
                        false,
                    ))
                    .child(caption(
                        "cap-max",
                        WindowControlArea::Max,
                        if maximized {
                            icons::CAP_RESTORE
                        } else {
                            icons::CAP_MAX
                        },
                        false,
                    ))
                    .child(caption(
                        "cap-close",
                        WindowControlArea::Close,
                        icons::CAP_CLOSE,
                        true,
                    )),
            )
    }

    /// The active profile. Opens the favorites.
    fn profile_button(
        &self,
        label: SharedString,
        dot: u32,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let open = self.panel == Some(Panel::Favorites);
        let bounds = self.profile_bounds.clone();
        div()
            .id("profile-button")
            .debug_selector(|| "profile-button".into())
            .relative()
            .flex()
            .items_center()
            .gap(px(7.))
            .h(px(28.))
            .px(px(8.))
            .min_w_0()
            .max_w(px(380.))
            .rounded(px(6.))
            .cursor_pointer()
            .tab_index(0)
            .focus_visible(crate::widgets::focus_ring)
            .when(open, |d| d.bg(white(0.09)))
            .hover(|s| s.bg(white(0.06)))
            .child(
                gpui::canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .child(div().flex_none().size(px(6.)).rounded_full().bg(c(dot)))
            .child(
                centered_text(label, 12., 22.)
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(c(text_soft())),
            )
            .child(crate::widgets::ico(icons::CHEVRON_DOWN, 12.).text_color(c(muted())))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.panel = (!open).then_some(Panel::Favorites);
                this.editing_favorites = false;
                if open {
                    this.focus.focus(window, cx);
                } else {
                    this.panel_focus.focus(window, cx);
                }
                cx.notify();
            }))
    }

    pub fn render_footer(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snapshot;
        let gpu = crate::view::short_gpu_name(
            s.telemetry
                .as_ref()
                .map(|v| v.gpu.name.as_str())
                .or_else(|| s.tuner_status.as_ref()?.gpu_name.as_deref()),
        );
        div()
            .flex_none()
            .flex()
            .items_center()
            .h(px(44.))
            .px(px(16.))
            .gap(px(9.))
            .bg(crate::theme::sidebar_bg())
            .border_t_1()
            .border_color(line())
            .child(
                centered_text(gpu, 12., 26.)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(text_soft())),
            )
            .children(
                stats_strip(s)
                    .into_iter()
                    .enumerate()
                    .map(|(i, (label, value))| {
                        let metric = match label {
                            "GPU" => Some(TrendMetric::Temperature),
                            "Power" => Some(TrendMetric::Power),
                            _ => None,
                        };
                        div()
                            .id(("footer-reading", i))
                            .flex()
                            .flex_none()
                            .items_center()
                            .whitespace_nowrap()
                            .gap(px(5.))
                            .h(px(26.))
                            .px(px(10.))
                            .when(i > 0, |d| d.border_l_1().border_color(line()))
                            .text_size(px(12.))
                            .when_some(metric, |d, metric| {
                                let active =
                                    self.panel == Some(Panel::Trend) && self.trend_metric == metric;
                                d.debug_selector(move || {
                                    if metric == TrendMetric::Temperature {
                                        "footer-temp".into()
                                    } else {
                                        "footer-power".into()
                                    }
                                })
                                .when(metric == TrendMetric::Power, |d| {
                                    let edge = self.trend_edge.clone();
                                    d.relative().child(
                                        gpui::canvas(
                                            move |bounds, _, _| edge.set(bounds.right()),
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .size_full(),
                                    )
                                })
                                .cursor_pointer()
                                .tab_index(0)
                                .focus_visible(crate::widgets::focus_ring)
                                .hover(|s| s.bg(white(0.06)))
                                .child(
                                    crate::widgets::ico(icons::TREND, 14.)
                                        .text_color(c(if active { mint() } else { muted() })),
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.panel = (!active).then_some(Panel::Trend);
                                        this.trend_metric = metric;
                                        this.trend_hover = None;
                                        if active {
                                            this.focus.focus(window, cx);
                                        } else {
                                            this.panel_focus.focus(window, cx);
                                        }
                                        cx.notify();
                                    },
                                ))
                            })
                            .child(centered_text(label, 12., 26.).text_color(c(muted())))
                            .child(
                                centered_text(value, 12., 26.)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(text_strong())),
                            )
                    }),
            )
            .child(crate::widgets::button_sm(
                "footer-reset",
                "Reset to Stock",
                crate::widgets::Btn::Secondary,
                s.service_connected && self.busy.is_none(),
                cx.listener(|this, _, _, cx| this.reset_to_stock(cx)),
            ))
    }
}

/// Status pill text and dot colour.
fn status_pill(s: &DesktopStateSnapshot) -> (SharedString, u32) {
    if !s.service_connected {
        return (crate::widgets::service_unavailable_text(s).0.into(), CORAL);
    }
    status_pill_for_service(s.service_state.as_ref(), s.tray_state, s.bench.kind, |id| {
        profile_short(s, id)
    })
}

fn status_pill_for_service(
    svc: Option<&millivolt_shared::ServiceState>,
    tray_state: TrayVisualState,
    bench_kind: SessionKind,
    short: impl Fn(&str) -> String,
) -> (SharedString, u32) {
    if matches!(svc.map(|v| &v.safety), Some(SafetyState::SafeMode { .. })) {
        let unconfirmed = matches!(
            svc.map(|v| &v.active_tuning),
            Some(ActiveTuningState::ApplyMismatch { .. })
        );
        return (
            if unconfirmed {
                "Safe Mode · Unconfirmed".into()
            } else {
                "Safe Mode · Stock".into()
            },
            CORAL,
        );
    }
    if let Some(SafetyState::AutoApplyPending { seconds_left }) = svc.map(|v| &v.safety) {
        return (
            format!("Applying everyday profile in {seconds_left} s").into(),
            AMBER,
        );
    }
    if tray_state == TrayVisualState::Benchmark {
        let text = if bench_kind == SessionKind::StressTest {
            "Stress test running"
        } else if bench_kind == SessionKind::AutoTune {
            "Auto-tune running"
        } else {
            "Benchmark running"
        };
        return (text.into(), AMBER);
    }
    match svc.map(|v| &v.active_tuning) {
        Some(ActiveTuningState::SessionActive { profile_id }) => (
            format!("{} · Until reboot", short(profile_id.as_str())).into(),
            mint(),
        ),
        Some(ActiveTuningState::DailyActive { profile_id }) => (
            format!("{} · Every day", short(profile_id.as_str())).into(),
            mint(),
        ),
        Some(ActiveTuningState::ApplyMismatch { .. }) => ("Settings unconfirmed".into(), AMBER),
        Some(ActiveTuningState::Stock) if svc.is_some_and(|v| v.daily_profile.is_none()) => {
            ("Stock · No everyday profile".into(), SLATE)
        }
        _ => ("Stock".into(), SLATE),
    }
}

/// "Balanced" for a preset, the profile name for a custom profile.
pub fn profile_short(s: &DesktopStateSnapshot, id: &str) -> String {
    if let Some(p) = preset_for_id(&s.vetted_presets, id) {
        return crate::tuning::human_preset_name(p);
    }
    s.settings
        .custom_profiles
        .iter()
        .find(|p| p.id.as_str() == id)
        .map_or_else(|| id.to_string(), |p| p.name.clone())
}

/// Label/value pairs for the footer. Unavailable sensors read `n/a`. There is no
/// live core-voltage sensor on NVIDIA's public APIs, so the strip shows the undervolt *cap*.
pub fn stats_strip(s: &DesktopStateSnapshot) -> Vec<(&'static str, String)> {
    let gpu = s.telemetry.as_ref().map(|t| &t.gpu);
    let svc = s.service_state.as_ref().filter(|_| s.service_connected);
    let cap = uv_cap_text(svc, s.active_cap_mv);
    vec![
        ("GPU", opt(gpu.and_then(|g| g.temp_c), "°C")),
        (
            "Clock",
            opt(gpu.and_then(|g| g.clock_mhz).map(|v| v as f32), " MHz"),
        ),
        ("UV cap", cap),
        ("Power", opt(gpu.and_then(|g| g.power_w), " W")),
        ("Fans", fans(gpu)),
    ]
}

fn uv_cap_text(svc: Option<&millivolt_shared::ServiceState>, active_cap_mv: Option<u32>) -> String {
    let in_safe_mode = matches!(svc.map(|v| &v.safety), Some(SafetyState::SafeMode { .. }));
    match svc.map(|v| &v.active_tuning) {
        None => "n/a".to_string(),
        Some(ActiveTuningState::ApplyMismatch { .. }) => "Unconfirmed".to_string(),
        Some(_) if in_safe_mode => "Stock".to_string(),
        Some(_) => match active_cap_mv {
            Some(mv) => format!("{mv} mV"),
            None => "Stock".to_string(),
        },
    }
}

fn opt(v: Option<f32>, suffix: &str) -> String {
    match v {
        Some(v) if v.is_finite() => format!("{v:.0}{suffix}"),
        _ => "n/a".into(),
    }
}

fn fans(gpu: Option<&GpuStats>) -> String {
    match (gpu.and_then(|g| g.fan_pct), gpu.and_then(|g| g.fan_rpm)) {
        (Some(pct), Some(rpm)) => format!("{pct}% ({rpm} RPM)"),
        (Some(pct), None) => format!("{pct}%"),
        (None, Some(rpm)) => format!("{rpm} RPM"),
        (None, None) => "n/a".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(pct: Option<u32>, rpm: Option<u32>) -> GpuStats {
        GpuStats {
            fan_pct: pct,
            fan_rpm: rpm,
            ..Default::default()
        }
    }

    #[test]
    fn fan_text_handles_missing_sensors() {
        assert_eq!(fans(Some(&gpu(Some(42), Some(1280)))), "42% (1280 RPM)");
        assert_eq!(fans(Some(&gpu(Some(42), None))), "42%");
        assert_eq!(fans(Some(&gpu(None, Some(900)))), "900 RPM");
        assert_eq!(fans(Some(&gpu(None, None))), "n/a");
        assert_eq!(fans(None), "n/a");
    }

    #[test]
    fn unavailable_values_read_na() {
        assert_eq!(opt(None, "°C"), "n/a");
        assert_eq!(opt(Some(f32::NAN), " W"), "n/a");
        assert_eq!(opt(Some(58.4), "°C"), "58°C");
    }

    #[test]
    fn status_pill_and_footer_show_countdown_offline_and_unconfirmed_safe_mode() {
        let mut svc = millivolt_shared::ServiceState {
            storage: millivolt_shared::StorageHealth::Healthy,
            safety: SafetyState::AutoApplyPending { seconds_left: 12 },
            active_tuning: ActiveTuningState::Stock,
            session_profile: None,
            daily_profile: None,
            daily_paused: false,
            daily_paused_by_reset: false,
            auto_apply: millivolt_shared::AutoApplySettings {
                enabled: true,
                logon_delay_s: 20,
                on_resume: true,
            },
            unclean_stops_24h: 0,
            driver_resets_24h: 0,
            pending_reboot: false,
            component_activity: None,
            last_driver_reset_unix_s: None,
            previous_boot_clean: None,
            reference_curve_stored: false,
            daily_incidents: None,
            file_recovery: Vec::new(),
            tuning_revision: 1,
            tdr_monitoring_error: None,
        };
        assert_eq!(
            status_pill_for_service(
                Some(&svc),
                TrayVisualState::Benchmark,
                SessionKind::StressTest,
                |id| id.to_string(),
            )
            .0
            .as_ref(),
            "Applying everyday profile in 12 s"
        );

        // The reason the Undervolt switch beside it is disabled.
        svc.safety = SafetyState::Normal;
        assert_eq!(
            status_pill_for_service(
                Some(&svc),
                TrayVisualState::Stock,
                SessionKind::Queue,
                |id| id.to_string(),
            )
            .0
            .as_ref(),
            "Stock · No everyday profile"
        );

        svc.safety = SafetyState::SafeMode {
            reason: millivolt_shared::SafeModeReason::Manual,
            profile: None,
        };
        svc.active_tuning = ActiveTuningState::ApplyMismatch {
            profile_id: millivolt_shared::ProfileId::new("eff").unwrap(),
            detail: "reset failed".into(),
        };
        assert_eq!(
            status_pill_for_service(
                Some(&svc),
                TrayVisualState::SafeMode,
                SessionKind::StressTest,
                |id| id.to_string(),
            )
            .0
            .as_ref(),
            "Safe Mode · Unconfirmed"
        );
        assert_eq!(uv_cap_text(Some(&svc), Some(900)), "Unconfirmed");
        assert_eq!(uv_cap_text(None, Some(900)), "n/a");
    }
}

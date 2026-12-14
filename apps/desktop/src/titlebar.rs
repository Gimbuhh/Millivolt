//! The active profile and native caption controls share the draggable title bar.
//! The footer keeps the GPU name, live readings and reset available on every page.
use gpui::{
    Context, Div, FontWeight, SharedString, Window, WindowControlArea, div, prelude::*, px,
};
use millivolt_desktop_core::core::{DesktopStateSnapshot, TrayVisualState};
use millivolt_shared::{ActiveTuningState, GpuStats, SafetyState, SessionKind};

use crate::theme::{
    AMBER, CLOSE_RED, CORAL, SLATE, c, ca, line, mint, muted, text_soft, text_strong, white,
};
use crate::tuning::preset_for_id;
use crate::view::MainView;
use crate::widgets::{ICO_HOST, centered_label, centered_text, ico_hover, icons};

impl MainView {
    pub fn render_titlebar(&self, window: &Window) -> Div {
        let s = &self.snapshot;
        let (status_label, status_dot) = status_pill(s);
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
                            .pr(px(18.))
                            .window_control_area(WindowControlArea::Drag)
                            .child(crate::sidebar::brand())
                            .child(div().flex_1())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .max_w(px(380.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(px(6.))
                                            .rounded_full()
                                            .bg(c(status_dot)),
                                    )
                                    .child(
                                        centered_text(status_label, 12., 22.)
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(12.))
                                            .text_color(c(text_soft())),
                                    ),
                            )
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
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .whitespace_nowrap()
                            .gap(px(5.))
                            .h(px(26.))
                            .px(px(10.))
                            .when(i > 0, |d| d.border_l_1().border_color(line()))
                            .text_size(px(12.))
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
    let svc = s.service_state.as_ref();
    if matches!(svc.map(|v| &v.safety), Some(SafetyState::SafeMode { .. })) {
        return ("Safe Mode · Stock".into(), CORAL);
    }
    if s.tray_state == TrayVisualState::Benchmark {
        let text = if s.bench.kind == SessionKind::StressTest {
            "Stress test running"
        } else if s.bench.kind == SessionKind::AutoTune {
            "Auto-tune running"
        } else {
            "Benchmark running"
        };
        return (text.into(), AMBER);
    }
    match svc.map(|v| &v.active_tuning) {
        Some(ActiveTuningState::SessionActive { profile_id }) => (
            format!("{} · Until reboot", profile_short(s, profile_id.as_str())).into(),
            mint(),
        ),
        Some(ActiveTuningState::DailyActive { profile_id }) => (
            format!("{} · Every day", profile_short(s, profile_id.as_str())).into(),
            mint(),
        ),
        Some(ActiveTuningState::ApplyMismatch { .. }) => ("Settings unconfirmed".into(), AMBER),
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
    let in_safe_mode = matches!(
        s.service_state.as_ref().map(|v| &v.safety),
        Some(SafetyState::SafeMode { .. })
    );
    let cap = match (in_safe_mode, s.active_cap_mv) {
        (true, _) => "Stock".to_string(),
        (false, Some(mv)) => format!("{mv} mV"),
        (false, None) => "Stock".to_string(),
    };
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
}

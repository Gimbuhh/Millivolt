//! Integrated title bar: a status pill, the Windows caption buttons and, on its own row, the
//! live GPU stats strip. The empty space is a drag region; caption buttons are native hit-test
//! areas, so Snap Layouts and double-click-to-maximize behave like any Windows app.

use gpui::{Div, FontWeight, SharedString, Window, WindowControlArea, div, prelude::*, px};
use millivolt_desktop_core::core::{DesktopStateSnapshot, TrayVisualState};
use millivolt_shared::{ActiveTuningState, GpuStats, SafetyState, SessionKind};

use crate::theme::{AMBER, CLOSE_RED, CORAL, MINT, MUTED, SLATE, TEXT_SOFT, c, ca, line, white};
use crate::tuning::preset_for_id;
use crate::view::MainView;
use crate::widgets::{ICO_HOST, ico_hover, icons};

impl MainView {
    pub fn render_titlebar(&self, window: &Window) -> Div {
        let s = &self.snapshot;
        let (label, dot) = status_pill(s);
        let maximized = window.is_maximized();

        let caption =
            |id: &'static str, area: WindowControlArea, glyph: &'static [u8], close: bool| {
                div()
                    .id(id)
                    .w(px(46.))
                    .h(px(32.))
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
                        0xC9D0D9,
                        if close { c(0xF4F6F8) } else { c(0xE6EAF0) },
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
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .pl(px(24.))
                            .window_control_area(WindowControlArea::Drag)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .h(px(22.))
                                    .pl(px(9.))
                                    .pr(px(10.))
                                    .rounded_full()
                                    .bg(white(0.05))
                                    .text_size(px(11.5))
                                    .text_color(c(TEXT_SOFT))
                                    .child(div().size(px(7.)).rounded_full().bg(c(dot)))
                                    .child(label),
                            )
                            .when(s.mock_mode, |d| {
                                d.child(
                                    div()
                                        .px(px(7.))
                                        .py(px(2.))
                                        .rounded(px(5.))
                                        .bg(ca(AMBER, 0.15))
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(AMBER))
                                        .child("Demo data"),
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
            .child(
                div()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .pr(px(14.))
                    .pb(px(2.))
                    .window_control_area(WindowControlArea::Drag)
                    .children(
                        stats_strip(s)
                            .into_iter()
                            .enumerate()
                            .map(|(i, (label, value))| {
                                div()
                                    .flex()
                                    .items_end()
                                    .gap(px(5.))
                                    .px(px(10.))
                                    .when(i > 0, |d| d.border_l_1().border_color(white(0.11)))
                                    .text_size(px(12.))
                                    .child(div().text_color(c(MUTED)).child(label))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(0xEEF2F6))
                                            .child(value),
                                    )
                            }),
                    ),
            )
    }
}

/// Status pill text and dot colour.
fn status_pill(s: &DesktopStateSnapshot) -> (SharedString, u32) {
    if !s.service_connected {
        return (crate::widgets::service_unavailable_text(s).0.into(), CORAL);
    }
    let svc = s.service_state.as_ref();
    if matches!(svc.map(|v| &v.safety), Some(SafetyState::SafeMode { .. })) {
        return ("Safe mode · at stock".into(), CORAL);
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
            format!(
                "Undervolt on · {} (until reboot)",
                profile_short(s, profile_id.as_str())
            )
            .into(),
            MINT,
        ),
        Some(ActiveTuningState::DailyActive { profile_id }) => (
            format!("Undervolt on · {}", profile_short(s, profile_id.as_str())).into(),
            MINT,
        ),
        Some(ActiveTuningState::ApplyMismatch { .. }) => {
            ("Couldn’t confirm settings".into(), AMBER)
        }
        _ => ("Stock".into(), SLATE),
    }
}

/// "Balanced" for a preset, the profile name for a custom profile.
pub fn profile_short(s: &DesktopStateSnapshot, id: &str) -> String {
    if let Some(p) = preset_for_id(&s.vetted_presets, id) {
        return p.risk.strength_label().to_string();
    }
    s.settings
        .custom_profiles
        .iter()
        .find(|p| p.id.as_str() == id)
        .map_or_else(|| id.to_string(), |p| p.name.clone())
}

/// Label/value pairs for the title bar strip. Unavailable sensors read `n/a`. There is no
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

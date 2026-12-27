//! Live readings of a running benchmark, stress test or Auto-tune search: GPU temperature and
//! power with a graph of the test so far, and one more reading beside them.

use std::time::Duration;

use gpui::{Div, canvas, div, prelude::*, px};
use millivolt_desktop_core::trend::{GpuTrend, TREND_KEEP_MS, TREND_WINDOW_MS};

use crate::sidebar::{TrendMetric, TrendPoint, paint_trend, trend_points};
use crate::theme::{c, faint, inset, line, muted, text_strong};
use crate::view::MainView;

/// The time the graphs cover and its caption: the test so far, at least a minute so the first
/// seconds don't stretch across the card, and at most what is kept.
fn span(elapsed: Duration) -> (u64, &'static str) {
    let ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    if ms <= TREND_WINDOW_MS {
        (TREND_WINDOW_MS, "Last minute")
    } else if ms < TREND_KEEP_MS {
        (ms, "Since the start")
    } else {
        (TREND_KEEP_MS, "Last 10 minutes")
    }
}

/// Lowest and highest reading, and the axis drawn around them. The axis has a minimum height,
/// so a settled temperature looks flat instead of a one-degree wobble filling the graph.
fn axis(points: &[Option<TrendPoint>], metric: TrendMetric) -> Option<((f32, f32), (f32, f32))> {
    let (lo, hi) = points
        .iter()
        .flatten()
        .map(|p| (p.value, p.value))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))?;
    let least = match metric {
        TrendMetric::Temperature => 12.,
        TrendMetric::Power => 60.,
    };
    let pad = ((least - (hi - lo)) / 2.).max((hi - lo) * 0.12);
    Some(((lo, hi), (lo - pad, hi + pad)))
}

fn reading(name: &'static str, value: String) -> Div {
    div()
        .min_w_0()
        .child(div().text_size(px(12.)).text_color(c(muted())).child(name))
        .child(
            div()
                .text_size(px(19.))
                .text_color(c(text_strong()))
                .child(value),
        )
}

fn graph(trend: &GpuTrend, metric: TrendMetric, current: Option<f32>, elapsed: Duration) -> Div {
    let (name, selector) = match metric {
        TrendMetric::Temperature => ("GPU temperature", "live-temp"),
        TrendMetric::Power => ("GPU power", "live-power"),
    };
    let value = current.filter(|v| v.is_finite()).map_or_else(
        || "n/a".into(),
        |v| format!("{} {}", metric.format(v), metric.unit()),
    );
    let (window_ms, caption) = span(elapsed);
    let points = trend_points(trend, metric, window_ms);
    let range = axis(&points, metric);
    div()
        .debug_selector(move || selector.into())
        .flex_1()
        .min_w_0()
        .child(reading(name, value))
        .child(
            div()
                .mt(px(6.))
                .h(px(64.))
                .rounded(px(6.))
                .overflow_hidden()
                .bg(c(inset()))
                .when_some(range, |d, (_, bounds)| {
                    d.child(
                        canvas(
                            |_, _, _| (),
                            move |area, _, window, _| {
                                paint_trend(window, area, &points, bounds, None, metric.color());
                            },
                        )
                        .size_full(),
                    )
                }),
        )
        .child(
            div()
                .mt(px(4.))
                .flex()
                .justify_between()
                .gap(px(8.))
                .text_size(px(11.))
                .text_color(c(faint()))
                .child(caption)
                .children(range.map(|((lo, hi), _)| {
                    format!(
                        "Min {}  Max {} {}",
                        metric.format(lo),
                        metric.format(hi),
                        metric.unit()
                    )
                })),
        )
}

impl MainView {
    /// GPU temperature and power with their graphs, then `name` and `value`.
    pub(crate) fn live_readings(&self, name: &'static str, value: String) -> Div {
        let gpu = self.snapshot.telemetry.as_ref().map(|t| &t.gpu);
        let elapsed = self.core.bench_elapsed();
        div()
            .debug_selector(|| "live-readings".into())
            .flex()
            .gap(px(20.))
            .pt(px(12.))
            .border_t_1()
            .border_color(line())
            .child(graph(
                &self.trend,
                TrendMetric::Temperature,
                gpu.and_then(|g| g.temp_c),
                elapsed,
            ))
            .child(graph(
                &self.trend,
                TrendMetric::Power,
                gpu.and_then(|g| g.power_w),
                elapsed,
            ))
            .child(
                reading(name, value)
                    .debug_selector(|| "live-extra".into())
                    .flex_none()
                    .w(px(96.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphs_cover_the_test_so_far_within_what_is_kept() {
        assert_eq!(span(Duration::from_secs(5)), (60_000, "Last minute"));
        assert_eq!(span(Duration::from_secs(240)), (240_000, "Since the start"));
        assert_eq!(
            span(Duration::from_secs(3_600)),
            (600_000, "Last 10 minutes")
        );
    }

    #[test]
    fn a_settled_temperature_stays_in_the_middle_of_the_axis() {
        let at = |value| {
            Some(TrendPoint {
                x: 1.,
                value,
                age_s: 0,
            })
        };
        let (range, bounds) = axis(&[at(64.), None, at(65.)], TrendMetric::Temperature).unwrap();
        assert_eq!(range, (64., 65.));
        assert_eq!(bounds, (58.5, 70.5));
        let (_, (lo, hi)) = axis(&[at(40.), at(70.)], TrendMetric::Temperature).unwrap();
        assert!(lo < 40. && lo > 35. && hi > 70. && hi < 75.);
        assert!(axis(&[None], TrendMetric::Power).is_none());
    }
}

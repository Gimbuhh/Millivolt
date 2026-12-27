//! Tuning page hero: displays the active profile's real Stock vs. tuned voltage/clock curve when
//! a Stock reference curve is stored, or falls back to a decorative wire ribbon
//! (which encodes no sensor values).

use gpui::{
    Div, FontWeight, PathBuilder, canvas, div, linear_color_stop, linear_gradient, point,
    prelude::*, px,
};

use crate::theme::{SLATE, c, ca, cyan, faint, line, mint, muted, text_strong, white};
use crate::widgets::badge;

/// Measured comparison against Stock `(fps_pct, power_pct)` for the active profile.
#[derive(Clone, Debug, PartialEq)]
pub struct HeroDelta {
    pub source: String,
    pub fps_pct: f64,
    pub power_pct: f64,
}

/// Real curve data for the Tuning hero when a matching Stock reference curve is available.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeroCurve {
    /// Measured Stock reference points `(mv, mhz)`, sorted by voltage.
    pub stock: Vec<(u32, u32)>,
    /// Actual GPU readback curve points `(mv, mhz)` for an active undervolt, sorted by voltage.
    /// Empty at Stock or when only a single anchor was reported.
    pub active: Vec<(u32, u32)>,
    /// Active voltage and optional clock cap `(cap_mv, cap_mhz)` when an undervolt is active.
    pub cap: Option<(u32, Option<u32>)>,
    /// Accent color for the curve and cap marker.
    pub accent: u32,
}

fn wire(tuned: bool) -> gpui::Canvas<()> {
    let (start_hex, end_hex, alpha_scale) = if tuned {
        crate::theme::wire_stops()
    } else {
        (0x52657C, 0x8BA3BE, crate::theme::wire_stops().2 * 0.55)
    };
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let p = |x: f32, y: f32| {
                point(
                    bounds.origin.x + bounds.size.width * (x / 550.),
                    bounds.origin.y + bounds.size.height * (y / 160.),
                )
            };
            for i in 0..53 {
                let f = i as f32 / 52.;
                let mut curve = PathBuilder::stroke(px(0.9));
                curve.move_to(p(75., 54. + 66. * f));
                curve.cubic_bezier_to(
                    p(393. + 65. * f, 34. + 68. * f),
                    p(220., 30. + 80. * f),
                    p(260., 167. - 76. * f),
                );
                curve.cubic_bezier_to(
                    p(586., 93. - 70. * f),
                    p(450. + 38. * f, -12. + 132. * f),
                    p(510., 106. + 38. * f),
                );
                if let Ok(path) = curve.build() {
                    window.paint_path(
                        path,
                        linear_gradient(
                            90.,
                            linear_color_stop(ca(start_hex, 0.), 0.32),
                            linear_color_stop(ca(end_hex, (0.84 - 0.44 * f) * alpha_scale), 0.84),
                        ),
                    );
                }
            }
        },
    )
}

/// Voltage and clock axis bounds `(lo_mv, hi_mv, min_mhz, max_mhz)` covering all plotted points.
pub(crate) fn curve_bounds(data: &HeroCurve) -> (u32, u32, u32, u32) {
    let mut lo_mv = u32::MAX;
    let mut hi_mv = 0;
    let mut min_mhz = u32::MAX;
    let mut max_mhz = 0;
    for &(mv, mhz) in data.stock.iter().chain(data.active.iter()) {
        lo_mv = lo_mv.min(mv);
        hi_mv = hi_mv.max(mv);
        min_mhz = min_mhz.min(mhz);
        max_mhz = max_mhz.max(mhz);
    }
    if let Some((mv, mhz)) = data.cap {
        lo_mv = lo_mv.min(mv);
        hi_mv = hi_mv.max(mv);
        if let Some(m) = mhz {
            min_mhz = min_mhz.min(m);
            max_mhz = max_mhz.max(m);
        }
    }
    let min_mhz = min_mhz.saturating_sub(60);
    let max_mhz = max_mhz.saturating_add(90);
    (
        lo_mv,
        hi_mv.max(lo_mv + 1),
        min_mhz,
        max_mhz.max(min_mhz + 1),
    )
}

pub(crate) fn curve_canvas(data: HeroCurve) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if data.stock.len() < 2 {
                return;
            }
            let (lo_mv, hi_mv, min_mhz, max_mhz) = curve_bounds(&data);
            let pad_top = px(6.);
            let pad_bot = px(18.);
            let pad_x = px(4.);
            let w = (bounds.size.width - pad_x * 2.).max(px(1.));
            let h = (bounds.size.height - pad_top - pad_bot).max(px(1.));
            let left = bounds.origin.x + pad_x;
            let top = bounds.origin.y + pad_top;
            let bottom = top + h;
            let right = left + w;

            let pos = |mv: u32, mhz: u32| {
                let fx = (mv.saturating_sub(lo_mv) as f32 / (hi_mv - lo_mv) as f32).clamp(0., 1.);
                let fy =
                    (max_mhz.saturating_sub(mhz) as f32 / (max_mhz - min_mhz) as f32).clamp(0., 1.);
                point(left + w * fx, top + h * fy)
            };

            let paint_line = |pts: &[gpui::Point<gpui::Pixels>],
                              color: gpui::Hsla,
                              width: f32,
                              window: &mut gpui::Window| {
                if pts.len() < 2 {
                    return;
                }
                let mut stroke = PathBuilder::stroke(px(width));
                stroke.move_to(pts[0]);
                for &pt in &pts[1..] {
                    stroke.line_to(pt);
                }
                if let Ok(path) = stroke.build() {
                    window.paint_path(path, color);
                }
            };

            let paint_fill = |pts: &[gpui::Point<gpui::Pixels>],
                              accent: u32,
                              top_alpha: f32,
                              window: &mut gpui::Window| {
                if pts.len() < 2 {
                    return;
                }
                let mut fill = PathBuilder::fill();
                fill.move_to(point(pts[0].x, bottom));
                for &pt in pts {
                    fill.line_to(pt);
                }
                fill.line_to(point(pts[pts.len() - 1].x, bottom));
                fill.close();
                if let Ok(path) = fill.build() {
                    window.paint_path(
                        path,
                        linear_gradient(
                            180.,
                            linear_color_stop(ca(accent, top_alpha), 0.0),
                            linear_color_stop(ca(accent, 0.0), 1.0),
                        ),
                    );
                }
            };

            // Subtle horizontal gridlines.
            for frac in [0.2, 0.55, 0.9] {
                let y = top + h * frac;
                paint_line(&[point(left, y), point(right, y)], white(0.055), 1., window);
            }

            let stock_pts: Vec<_> = data.stock.iter().map(|&(mv, mhz)| pos(mv, mhz)).collect();

            if data.cap.is_none() {
                // Stock: clean muted curve with soft vertical gradient fill.
                paint_fill(&stock_pts, data.accent, 0.20, window);
                paint_line(&stock_pts, ca(data.accent, 0.78), 1.75, window);
                return;
            }

            // Undervolt active: draw faint Stock reference curve first.
            paint_line(&stock_pts, ca(SLATE, 0.55), 1.25, window);

            // If real multi-point GPU readback curve points are present, draw them directly.
            let has_active_curve = data.active.len() >= 2;
            if has_active_curve {
                let active_pts: Vec<_> =
                    data.active.iter().map(|&(mv, mhz)| pos(mv, mhz)).collect();
                paint_fill(&active_pts, data.accent, 0.22, window);
                paint_line(&active_pts, c(data.accent), 1.9, window);
            }

            if let Some((cap_mv, cap_mhz)) = data.cap {
                let fx =
                    (cap_mv.saturating_sub(lo_mv) as f32 / (hi_mv - lo_mv) as f32).clamp(0., 1.);
                let cap_x = left + w * fx;
                if let Some(mhz) = cap_mhz {
                    let cap_pt = pos(cap_mv, mhz);
                    // Vertical drop guide at cap voltage.
                    paint_line(
                        &[cap_pt, point(cap_x, bottom)],
                        ca(data.accent, 0.40),
                        1.,
                        window,
                    );
                    // Without a full readback curve, show only the known cap shelf to the right
                    // without inferring unmeasured lower voltage points.
                    if !has_active_curve {
                        paint_line(
                            &[cap_pt, point(right, cap_pt.y)],
                            ca(data.accent, 0.78),
                            1.8,
                            window,
                        );
                    }
                    for (radius, alpha) in [(5.5, 0.22), (3.1, 1.0)] {
                        let r = px(radius);
                        let mut dot = PathBuilder::fill();
                        dot.move_to(point(cap_pt.x - r, cap_pt.y));
                        dot.arc_to(
                            point(r, r),
                            px(0.),
                            false,
                            true,
                            point(cap_pt.x + r, cap_pt.y),
                        );
                        dot.arc_to(
                            point(r, r),
                            px(0.),
                            false,
                            true,
                            point(cap_pt.x - r, cap_pt.y),
                        );
                        dot.close();
                        if let Ok(path) = dot.build() {
                            window.paint_path(path, ca(data.accent, alpha));
                        }
                    }
                } else {
                    paint_line(
                        &[point(cap_x, top), point(cap_x, bottom)],
                        ca(data.accent, 0.55),
                        1.2,
                        window,
                    );
                }
            }
        },
    )
}

fn curve_widget(data: HeroCurve, compact: bool) -> Div {
    let accent = data.accent;
    let (text, color, is_stock) = match data.cap {
        Some((mv, Some(mhz))) => (format!("{mv} mV \u{b7} {mhz} MHz"), accent, false),
        Some((mv, None)) => (format!("{mv} mV cap"), accent, false),
        None => ("Stock V/F curve".to_string(), faint(), true),
    };
    let h = px(if compact { 60. } else { 72. });
    div()
        .relative()
        .flex_none()
        .w(px(if compact { 228. } else { 268. }))
        .h(h)
        .child(curve_canvas(data).size_full())
        .child(
            div()
                .absolute()
                .right(px(4.))
                .bottom(px(0.))
                .text_size(px(10.))
                .font_weight(if is_stock {
                    FontWeight::NORMAL
                } else {
                    FontWeight::SEMIBOLD
                })
                .text_color(c(color))
                .child(text),
        )
}

/// The FPS and power change with their colors. "vs Stock" follows both, so a change within the
/// noise reads "Same power", not "Same power as Stock vs Stock".
fn delta_parts(delta: &HeroDelta) -> [(String, u32); 2] {
    let same_power = millivolt_desktop_core::core::same_power_as_stock(delta.power_pct);
    [
        (
            format!("{:+.1}% FPS", delta.fps_pct),
            if delta.fps_pct >= -0.5 { cyan() } else { SLATE },
        ),
        if same_power {
            ("Same power".to_string(), SLATE)
        } else {
            (
                format!("{:+.1}% power", delta.power_pct),
                if delta.power_pct < 0. { mint() } else { SLATE },
            )
        },
    ]
}

/// The Tuning hero's measured change as badges, then where and when it was measured.
fn delta_badges(delta: &HeroDelta) -> Div {
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(6.))
        .children(delta_parts(delta).map(|(label, color)| badge(label, color)))
        .child(
            crate::widgets::centered_text(format!("vs Stock \u{b7} {}", delta.source), 11., 22.)
                .text_size(px(11.))
                .text_color(c(faint())),
        )
}

/// A profile card's measured change as plain text.
pub fn delta_line(delta: &HeroDelta) -> Div {
    div()
        .flex()
        .gap(px(8.))
        .children(delta_parts(delta).map(|(label, color)| {
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(c(color))
                .child(label)
        }))
        .child(div().text_color(c(faint())).child("vs Stock"))
}

pub fn hero(
    compact: bool,
    name: String,
    detail: String,
    tuned: bool,
    curve: Option<HeroCurve>,
    delta: Option<HeroDelta>,
) -> Div {
    let height = px(if compact { 68. } else { 88. });
    let size = match name.chars().count() {
        0..=18 if compact => 23.,
        0..=18 => 34.,
        19..=28 if compact => 20.,
        19..=28 => 24.,
        _ => 19.,
    };
    let has_curve = curve.is_some();
    let text_block = div()
        .relative()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .justify_center()
        .child(
            div()
                .font_family("Georgia")
                .text_size(px(size))
                .line_height(px(size * 1.12))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c(text_strong()))
                .child(name),
        )
        .when(!detail.is_empty(), |d| {
            d.child(
                div()
                    .mt(px(4.))
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .text_color(c(muted()))
                    .child(detail),
            )
        })
        .when_some(delta, |d, delta| d.child(delta_badges(&delta).mt(px(7.))));

    div()
        .mt(px(if compact { 8. } else { 12. }))
        .relative()
        .overflow_hidden()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .min_h(height)
        .pt(px(if compact { 6. } else { 10. }))
        .pb(px(if compact { 10. } else { 14. }))
        .border_b_1()
        .border_color(line())
        .when(!has_curve, |d| d.child(wire(tuned).absolute().inset_0()))
        .child(text_block)
        .when_some(curve, |d, data| d.child(curve_widget(data, compact)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_bounds_include_stock_active_and_cap_with_padding() {
        let data = HeroCurve {
            stock: vec![(800, 1920), (1040, 2895)],
            active: vec![(800, 2070), (895, 2820), (1040, 2820)],
            cap: Some((895, Some(2820))),
            accent: 0x34D399,
        };
        let (lo_mv, hi_mv, min_mhz, max_mhz) = curve_bounds(&data);
        assert_eq!((lo_mv, hi_mv), (800, 1040));
        assert_eq!(min_mhz, 1860);
        assert_eq!(max_mhz, 2985);
    }
}

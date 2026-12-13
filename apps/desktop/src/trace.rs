//! Trace Glacial's decorative wire surface. No sensor values are encoded here.
use crate::theme::{c, ca, line, muted, text_strong};
use gpui::{
    Div, FontWeight, PathBuilder, canvas, div, linear_color_stop, linear_gradient, point,
    prelude::*, px,
};

fn wire() -> gpui::Canvas<()> {
    let (start_hex, end_hex, alpha_scale) = crate::theme::wire_stops();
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

pub fn hero(compact: bool, name: String, detail: String) -> Div {
    let height = px(if compact { 86. } else { 132. });
    let size = match name.chars().count() {
        0..=14 if compact => 30.,
        0..=14 => 40.,
        15..=24 => 30.,
        _ => 23.,
    };
    div()
        .relative()
        .overflow_hidden()
        .flex()
        .flex_col()
        .justify_center()
        .min_h(height)
        .py(px(if compact { 0. } else { 16. }))
        .border_b_1()
        .border_color(line())
        .child(wire().absolute().top_0().left_0().w_full().h(height))
        .child(
            div()
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(crate::theme::faint()))
                .child("I N   U S E   N O W"),
        )
        .child(
            div()
                .max_w(gpui::relative(0.65))
                .text_size(px(size))
                .text_color(c(text_strong()))
                .child(name),
        )
        .child(
            div()
                .max_w(gpui::relative(0.68))
                .text_size(px(12.))
                .text_color(c(muted()))
                .child(detail),
        )
}

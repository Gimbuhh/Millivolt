//! Layout helpers and preview backdrop for the Alpine Neutral design.
use gpui::{Div, Image, ImageFormat, ObjectFit, div, img, prelude::*, px};
use std::sync::{Arc, LazyLock};

pub fn valley() -> impl IntoElement {
    static ART: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            include_str!("../icons/alpine/valley.svg")
                .as_bytes()
                .to_vec(),
        ))
    });
    img(ART.clone())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(px(12.))
        .object_fit(ObjectFit::Cover)
}

pub fn banner(index: usize, title: &'static str, subtitle: &'static str) -> Div {
    let mode = crate::theme::active_theme();
    let (accent, icon) = match index {
        0 => (
            crate::theme::accent_color(mode, millivolt_shared::AppAccent::Jade),
            crate::widgets::icons::PULSE,
        ),
        1 => (
            crate::theme::accent_color(mode, millivolt_shared::AppAccent::Glacier),
            crate::widgets::icons::GAMEPAD,
        ),
        2 => (
            crate::theme::accent_color(mode, millivolt_shared::AppAccent::Lavender),
            if title == "In your game" {
                crate::widgets::icons::GAMEPAD
            } else {
                crate::widgets::icons::BENCHMARK
            },
        ),
        _ => (crate::theme::accent(), crate::widgets::icons::BENCHMARK),
    };
    crate::widgets::group()
        .mt(px(16.))
        .flex_row()
        .items_center()
        .gap(px(14.))
        .min_h(px(100.))
        .px(px(18.))
        .py(px(14.))
        .child(
            div()
                .flex_none()
                .size(px(40.))
                .rounded(px(11.))
                .border_1()
                .border_color(crate::theme::ca(accent, 0.28))
                .bg(crate::theme::ca(accent, 0.14))
                .flex()
                .items_center()
                .justify_center()
                .child(crate::widgets::ico(icon, 20.).text_color(crate::theme::c(accent))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(px(19.))
                        .line_height(px(23.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(crate::theme::c(crate::theme::text_strong()))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .text_color(crate::theme::c(crate::theme::muted()))
                        .child(subtitle),
                ),
        )
}

/// Pair each section separately so the next row starts below the taller side.
pub fn paired(wide: bool, left: Div, right: Div) -> Div {
    if wide {
        div()
            .flex()
            .gap(px(24.))
            .child(left.flex_1().min_w_0())
            .child(right.flex_1().min_w_0())
    } else {
        div().flex().flex_col().child(left).child(right)
    }
}

/// Keep padding inside the column and let the card fill the taller side of the row.
pub fn section(label: Div, card: Div, selector: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .child(label)
        .child(card.flex_grow(1.).debug_selector(move || selector.into()))
}

pub fn heading(title: &'static str) -> Div {
    div()
        .text_size(px(20.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(crate::theme::c(crate::theme::text_strong()))
        .child(title)
}

pub fn summary(caption: String, values: [(&'static str, String); 3]) -> Div {
    let mut metrics = div().flex().gap(px(10.));
    for (name, value) in values {
        metrics = metrics.child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(crate::theme::c(crate::theme::muted()))
                        .child(name),
                )
                .child(div().text_size(px(19.)).child(value)),
        );
    }
    crate::widgets::group()
        .min_h(px(100.))
        .justify_center()
        .gap(px(10.))
        .px(px(18.))
        .child(div().truncate().text_size(px(13.)).child(caption))
        .child(metrics)
}

pub fn empty(message: &'static str) -> Div {
    crate::widgets::group()
        .min_h(px(100.))
        .justify_center()
        .px(px(18.))
        .text_size(px(13.))
        .text_color(crate::theme::c(crate::theme::muted()))
        .text_center()
        .child(message)
}

/// Match the two headings and the cards below them, even as the setup grows.
pub fn overview(
    left_title: &'static str,
    art: Div,
    result_title: &'static str,
    metrics: Div,
) -> Div {
    div()
        .flex()
        .flex_col()
        .mt(px(16.))
        .gap(px(8.))
        .child(paired(true, heading(left_title), heading(result_title)))
        .child(paired(
            true,
            div().flex().flex_col().child(
                art.mt(px(0.))
                    .flex_grow(1.)
                    .debug_selector(|| "setup-art".into()),
            ),
            div().flex().flex_col().child(
                metrics
                    .flex_grow(1.)
                    .debug_selector(|| "result-metrics".into()),
            ),
        ))
}
pub fn result_row(name: &'static str, value: String) -> Div {
    div()
        .flex()
        .justify_between()
        .items_center()
        .min_h(px(40.))
        .text_size(px(13.))
        .child(
            div()
                .text_color(crate::theme::c(crate::theme::muted()))
                .child(name),
        )
        .child(value)
}

/// Keep the final action and its context together on all three test pages.
pub fn action_bar() -> Div {
    crate::widgets::group()
        .mt(px(16.))
        .flex_row()
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .py(px(12.))
}

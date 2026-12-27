//! Landscapes from the Alpine Neutral design. Decode each asset once.
use gpui::{Div, Image, ImageFormat, ObjectFit, div, img, prelude::*, px, rgb};
use std::sync::{Arc, LazyLock};

pub fn landscape(index: usize) -> impl IntoElement {
    static ART: LazyLock<[Arc<Image>; 4]> = LazyLock::new(|| {
        [
            include_str!("../icons/alpine/efficiency.svg"),
            include_str!("../icons/alpine/balanced.svg"),
            include_str!("../icons/alpine/performance.svg"),
            include_str!("../icons/alpine/valley.svg"),
        ]
        .map(|svg| Arc::new(Image::from_bytes(ImageFormat::Svg, svg.as_bytes().to_vec())))
    });
    img(ART[index].clone())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(px(12.))
        .object_fit(ObjectFit::Cover)
}

pub fn banner(index: usize, title: &'static str, subtitle: &'static str) -> Div {
    div()
        .mt(px(16.))
        .relative()
        .rounded(px(12.))
        .overflow_hidden()
        .bg(rgb(0x162e33))
        .child(landscape(index))
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(5.))
                .px(px(24.))
                .min_h(px(100.))
                .py(px(12.))
                .text_color(rgb(0xffffff))
                .child(
                    div()
                        .text_size(px(26.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(div().text_size(px(13.)).child(subtitle)),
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
            art.mt(px(0.)).debug_selector(|| "setup-art".into()),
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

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
                .h(px(120.))
                .text_color(rgb(0xffffff))
                .child(div().font_family("Georgia").text_size(px(29.)).child(title))
                .child(div().text_size(px(13.)).child(subtitle)),
        )
}

pub fn columns(left: Div, right: Div) -> Div {
    div()
        .flex()
        .gap(px(24.))
        .child(div().w(gpui::relative(0.54)).child(left))
        .child(div().flex_1().min_w_0().child(right))
}

//! Horizontal slider: click or drag on the track. The track's bounds are captured during paint
//! so a pointer position can be turned into a value; only the slider the drag started on reacts.

use gpui::{
    Context, Div, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, canvas, div, prelude::*, px,
    relative,
};

use crate::theme::{c, cyan};
use crate::view::{MainView, SliderKey};

/// Value range, snapping step, and whether the slider accepts input.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub enabled: bool,
}

impl Range {
    pub const fn new(min: f32, max: f32, step: f32) -> Self {
        Self {
            min,
            max,
            step,
            enabled: true,
        }
    }

    /// Greys the slider out and ignores input when `enabled` is false.
    pub const fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    /// Fraction `0..=1` of `value` along the track.
    pub fn fraction(&self, value: f32) -> f32 {
        ((value - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
    }

    /// Snapped value for a fraction along the track.
    pub fn value_at(&self, t: f32) -> f32 {
        let raw = self.min + t.clamp(0.0, 1.0) * (self.max - self.min);
        (((raw - self.min) / self.step).round() * self.step + self.min).clamp(self.min, self.max)
    }
}

pub type OnChange = fn(&mut MainView, f32, &mut Context<MainView>);
pub type OnRelease = fn(&mut MainView, &mut Context<MainView>);

impl MainView {
    /// A 150 px slider track. `on_change` runs on press and while dragging; `on_release` (if
    /// any) once when the button is let go.
    pub fn slider(
        &self,
        key: SliderKey,
        value: f32,
        range: Range,
        on_change: OnChange,
        on_release: Option<OnRelease>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let capture = self.slider_bounds.get(&key).cloned().unwrap_or_default();
        let pct = range.fraction(value);
        let value_at = move |this: &MainView, x: Pixels| -> Option<f32> {
            let b = this.slider_bounds.get(&key)?.get();
            let width = f32::from(b.size.width);
            (width > 0.0).then(|| range.value_at(f32::from(x - b.origin.x) / width))
        };

        let mut track = div()
            .id(("slider", key as usize))
            .relative()
            .flex_none()
            .w(px(150.))
            .h(px(20.))
            .child(
                canvas(move |bounds, _, _| capture.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(8.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(crate::theme::white(0.13))
                    .child(div().h_full().rounded_full().bg(c(cyan())).w(relative(pct))),
            )
            .child(
                div()
                    .absolute()
                    .top(px(1.))
                    .left(relative(pct))
                    .ml(px(-9.))
                    .size(px(18.))
                    .rounded_full()
                    .bg(c(crate::theme::text_strong()))
                    .shadow_md(),
            );
        if !range.enabled {
            return track.opacity(0.4);
        }
        let release = move |this: &mut MainView, cx: &mut Context<MainView>| {
            if end_drag(&mut this.dragging_slider, key)
                && let Some(f) = on_release
            {
                f(this, cx);
            }
        };
        track = crate::widgets::tab_stop(track)
            .on_key_down(cx.listener(move |this, ev: &gpui::KeyDownEvent, _, cx| {
                let next = match ev.keystroke.key.as_str() {
                    "left" | "down" => value - range.step,
                    "right" | "up" => value + range.step,
                    "home" => range.min,
                    "end" => range.max,
                    _ => return,
                };
                this.dragging_slider = Some(key);
                on_change(this, range.value_at(range.fraction(next)), cx);
                release(this, cx);
                cx.stop_propagation();
            }))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.dragging_slider = Some(key);
                    if let Some(v) = value_at(this, ev.position.x) {
                        on_change(this, v, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button == Some(MouseButton::Left)
                    && this.dragging_slider == Some(key)
                    && let Some(v) = value_at(this, ev.position.x)
                {
                    on_change(this, v, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| release(this, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| release(this, cx)),
            );
        track
    }
}

/// Whether letting go of the mouse ends the drag of `key`. Every slider on the page hears it, so
/// another slider's drag must be left for that slider to end.
fn end_drag(dragging: &mut Option<SliderKey>, key: SliderKey) -> bool {
    let mine = *dragging == Some(key);
    if mine {
        *dragging = None;
    }
    mine
}

/// Slider plus a right-aligned value label, ready to drop into a row.
pub fn with_value(track: gpui::Stateful<Div>, value: String) -> Div {
    div().flex().items_center().gap(px(10.)).child(track).child(
        div()
            .w(px(46.))
            .flex()
            .justify_end()
            .text_size(px(12.5))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(c(crate::theme::text()))
            .child(value),
    )
}

#[cfg(test)]
mod tests {
    use super::{Range, SliderKey, end_drag};

    #[test]
    fn only_the_dragged_slider_ends_its_drag() {
        let mut dragging = Some(SliderKey::OverlaySize);
        assert!(!end_drag(&mut dragging, SliderKey::OverlayOpacity));
        assert!(end_drag(&mut dragging, SliderKey::OverlaySize));
        assert!(!end_drag(&mut dragging, SliderKey::OverlaySize));
    }

    #[test]
    fn values_snap_to_step_and_clamp() {
        let r = Range::new(0.0, 120.0, 5.0);
        assert_eq!(r.value_at(0.0), 0.0);
        assert_eq!(r.value_at(1.0), 120.0);
        assert_eq!(r.value_at(0.51), 60.0);
        assert_eq!(r.value_at(2.0), 120.0);
        assert_eq!(r.fraction(30.0), 0.25);
        let s = Range::new(0.75, 1.75, 0.05);
        assert!((s.value_at(0.5) - 1.25).abs() < 1e-4);
    }
}

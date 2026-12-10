//! Single-line text field. GPUI 0.3.0 ships no input widget, so this one handles key events
//! directly: typing, Backspace/Delete, arrows, Home/End, Ctrl+A/C/V and Enter to submit.
//!
//! It is meant for the short ASCII-ish values Millivolt asks for (profile names and IDs,
//! voltages, a PID, a layout name). It does not use the platform IME, so composed input
//! (CJK, dead-key accents) is not supported.

use gpui::{
    ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    Render, SharedString, Window, div, prelude::*, px,
};

use crate::theme::{CYAN, FAINT, INSET, TEXT, c, ca, white};

/// Emitted when the user presses Enter, so the owner can submit its form.
pub struct Submit;

/// Pure editing state (no GPUI), so the editing rules are unit-testable.
#[derive(Clone, Debug)]
pub struct EditBuffer {
    text: String,
    /// Byte offset of the caret, always on a char boundary.
    cursor: usize,
    /// Ctrl+A state: the next edit replaces the whole value.
    all_selected: bool,
    max_chars: usize,
    accept: fn(char) -> bool,
}

impl EditBuffer {
    pub fn new(initial: &str) -> Self {
        Self {
            text: initial.to_string(),
            cursor: initial.len(),
            all_selected: false,
            max_chars: 64,
            accept: |ch| !ch.is_control(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: &str) {
        self.text = text.to_string();
        self.cursor = self.text.len();
        self.all_selected = false;
    }

    pub fn select_all(&mut self) {
        self.all_selected = !self.text.is_empty();
    }

    fn take_selection(&mut self) -> bool {
        if self.all_selected {
            self.text.clear();
            self.cursor = 0;
            self.all_selected = false;
            true
        } else {
            false
        }
    }

    pub fn insert(&mut self, input: &str) {
        self.take_selection();
        for ch in input.chars().filter(|&ch| (self.accept)(ch)) {
            if self.text.chars().count() >= self.max_chars {
                break;
            }
            self.text.insert(self.cursor, ch);
            self.cursor += ch.len_utf8();
        }
    }

    pub fn backspace(&mut self) {
        if !self.take_selection() && self.cursor > 0 {
            let start = self.prev_boundary();
            self.text.replace_range(start..self.cursor, "");
            self.cursor = start;
        }
    }

    pub fn delete(&mut self) {
        if !self.take_selection() && self.cursor < self.text.len() {
            let end = self.next_boundary();
            self.text.replace_range(self.cursor..end, "");
        }
    }

    pub fn move_left(&mut self) {
        self.all_selected = false;
        self.cursor = self.prev_boundary();
    }

    pub fn move_right(&mut self) {
        self.all_selected = false;
        self.cursor = self.next_boundary();
    }

    pub fn move_home(&mut self) {
        self.all_selected = false;
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.all_selected = false;
        self.cursor = self.text.len();
    }

    fn prev_boundary(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self) -> usize {
        self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |ch| self.cursor + ch.len_utf8())
    }
}

pub struct TextField {
    focus: FocusHandle,
    buf: EditBuffer,
    placeholder: SharedString,
    monospace: bool,
}

impl EventEmitter<Submit> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextField {
    pub fn new(cx: &mut Context<Self>, initial: &str, placeholder: &'static str) -> Self {
        Self {
            focus: cx.focus_handle(),
            buf: EditBuffer::new(initial),
            placeholder: placeholder.into(),
            monospace: false,
        }
    }

    /// Only digits.
    pub fn digits(mut self, max_chars: usize) -> Self {
        self.buf.accept = |ch| ch.is_ascii_digit();
        self.buf.max_chars = max_chars;
        self
    }

    /// Digits plus a sign and decimal point (for offsets).
    pub fn signed_number(mut self) -> Self {
        self.buf.accept = |ch| ch.is_ascii_digit() || ch == '-' || ch == '+' || ch == '.';
        self.buf.max_chars = 8;
        self
    }

    pub fn max_chars(mut self, max_chars: usize) -> Self {
        self.buf.max_chars = max_chars;
        self
    }

    pub fn monospace(mut self) -> Self {
        self.monospace = true;
        self
    }

    pub fn text(&self) -> &str {
        self.buf.text()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buf.set_text(text);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control && !ks.modifiers.alt; // Ctrl+Alt is AltGr on Windows
        let handled = match ks.key.as_str() {
            "a" if ctrl => {
                self.buf.select_all();
                true
            }
            "c" if ctrl => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.buf.text().to_string()));
                true
            }
            "v" if ctrl => {
                if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.buf.insert(pasted.lines().next().unwrap_or_default());
                }
                true
            }
            "backspace" => {
                self.buf.backspace();
                true
            }
            "delete" => {
                self.buf.delete();
                true
            }
            "left" => {
                self.buf.move_left();
                true
            }
            "right" => {
                self.buf.move_right();
                true
            }
            "home" => {
                self.buf.move_home();
                true
            }
            "end" => {
                self.buf.move_end();
                true
            }
            "enter" => {
                cx.emit(Submit);
                true
            }
            _ if !ctrl && !ks.modifiers.platform => match ks.key_char.as_deref() {
                Some(typed) if !typed.is_empty() => {
                    self.buf.insert(typed);
                    true
                }
                _ => false,
            },
            _ => false,
        };
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let (before, after) = self.buf.text.split_at(self.buf.cursor);
        let show_placeholder = self.buf.text.is_empty() && !focused;

        let mut field = div()
            .id(("text-field", cx.entity_id()))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.buf.move_end();
                    cx.notify();
                }),
            )
            .flex()
            .items_center()
            .min_w(px(60.))
            .h(px(28.))
            .px(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(if focused { c(CYAN) } else { white(0.1) })
            .bg(c(INSET))
            .text_size(px(12.))
            .text_color(c(TEXT))
            .cursor_text()
            .overflow_hidden();
        if self.monospace {
            field = field.font_family("Consolas");
        }

        if show_placeholder {
            return field.child(div().text_color(c(FAINT)).child(self.placeholder.clone()));
        }
        if self.buf.all_selected {
            return field.child(
                div()
                    .rounded(px(2.))
                    .bg(ca(CYAN, 0.3))
                    .child(self.buf.text.clone()),
            );
        }
        field
            .child(div().flex_none().child(before.to_string()))
            .when(focused, |d| {
                d.child(div().flex_none().w(px(1.)).h(px(15.)).bg(c(TEXT)))
            })
            .child(div().flex_none().child(after.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::EditBuffer;

    #[test]
    fn typing_backspace_and_cursor_moves() {
        let mut b = EditBuffer::new("ab");
        b.insert("c");
        assert_eq!(b.text(), "abc");
        b.move_left();
        b.move_left();
        b.insert("x");
        assert_eq!(b.text(), "axbc");
        b.backspace();
        assert_eq!(b.text(), "abc");
        b.move_home();
        b.delete();
        assert_eq!(b.text(), "bc");
        b.move_end();
        b.backspace();
        assert_eq!(b.text(), "b");
    }

    #[test]
    fn select_all_is_replaced_by_the_next_edit() {
        let mut b = EditBuffer::new("925");
        b.select_all();
        b.insert("8");
        assert_eq!(b.text(), "8");
        b.select_all();
        b.backspace();
        assert_eq!(b.text(), "");
    }

    #[test]
    fn filter_and_length_limit_apply_to_typing_and_paste() {
        let mut b = EditBuffer::new("");
        b.accept = |ch| ch.is_ascii_digit();
        b.max_chars = 4;
        b.insert("12a3456");
        assert_eq!(b.text(), "1234");
    }

    #[test]
    fn multibyte_characters_keep_the_cursor_on_char_boundaries() {
        let mut b = EditBuffer::new("añb");
        b.move_left();
        b.move_left();
        b.backspace();
        assert_eq!(b.text(), "ñb");
        b.move_right();
        b.insert("x");
        assert_eq!(b.text(), "ñxb");
    }
}

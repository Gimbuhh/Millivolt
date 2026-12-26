//! Single-line text field. GPUI 0.3.0 ships no input widget, so this one handles key and
//! mouse events directly: typing, Backspace/Delete (Ctrl for whole words), arrows and
//! Home/End (Shift extends the selection, Ctrl jumps by word), Ctrl+A/C/X/V, mouse click to
//! place the caret, drag or Shift+click to select, double-click for a word, triple-click for
//! everything, Tab / Shift+Tab to move between fields (selecting the value), and Enter to submit.
//!
//! It is meant for the short ASCII-ish values Millivolt asks for (profile names and IDs,
//! voltages, a PID, a layout name). It does not use the platform IME, so composed input
//! (CJK, dead-key accents) is not supported.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    Bounds, ClipboardItem, Context, Corners, DispatchPhase, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Render,
    ShapedLine, SharedString, TextAlign, Window, canvas, div, fill, point, prelude::*, px, size,
};

use crate::theme::{c, ca, cyan, faint, inset, text, white};

/// Emitted when the user presses Enter, so the owner can submit its form.
pub struct Submit;

/// Pure editing state (no GPUI), so the editing rules are unit-testable.
#[derive(Clone, Debug)]
pub struct EditBuffer {
    text: String,
    /// Byte offset of the caret, always on a char boundary.
    cursor: usize,
    /// Byte offset of the other end of the selection; equal to `cursor` when nothing is selected.
    anchor: usize,
    max_chars: usize,
    accept: fn(char) -> bool,
}

fn signed_number_char(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, '-' | '\u{2212}' | '+' | '.' | ',')
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

impl EditBuffer {
    pub fn new(initial: &str) -> Self {
        Self {
            text: initial.to_string(),
            cursor: initial.len(),
            anchor: initial.len(),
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
        self.anchor = self.cursor;
    }

    /// The selected byte range (start ≤ end); empty when nothing is selected.
    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    pub fn has_selection(&self) -> bool {
        self.cursor != self.anchor
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    /// Select the word (or the run of spaces/punctuation) around a byte offset.
    pub fn select_word_at(&mut self, index: usize) {
        let index = self.clamp_to_boundary(index);
        let class_at = |i: usize| self.text[i..].chars().next().map(is_word_char);
        // Prefer the character after the click; at the end of the text use the one before it.
        let class =
            class_at(index).or_else(|| self.text[..index].chars().next_back().map(is_word_char));
        let Some(class) = class else {
            return;
        };
        let start = self.text[..index]
            .char_indices()
            .rev()
            .take_while(|&(_, ch)| is_word_char(ch) == class)
            .last()
            .map_or(index, |(i, _)| i);
        let end = self.text[index..]
            .char_indices()
            .take_while(|&(_, ch)| is_word_char(ch) == class)
            .last()
            .map_or(index, |(i, ch)| index + i + ch.len_utf8());
        self.anchor = start;
        self.cursor = end;
    }

    /// Put the caret at a byte offset (from a mouse click); `extend` keeps the anchor.
    pub fn set_cursor(&mut self, index: usize, extend: bool) {
        self.cursor = self.clamp_to_boundary(index);
        if !extend {
            self.anchor = self.cursor;
        }
    }

    fn clamp_to_boundary(&self, index: usize) -> usize {
        let mut i = index.min(self.text.len());
        while !self.text.is_char_boundary(i) {
            i -= 1;
        }
        i
    }

    /// Remove the selection, if any. Returns whether something was removed.
    fn delete_selection(&mut self) -> bool {
        if !self.has_selection() {
            return false;
        }
        let range = self.selection();
        self.text.replace_range(range.clone(), "");
        self.cursor = range.start;
        self.anchor = range.start;
        true
    }

    pub fn insert(&mut self, input: &str) {
        self.delete_selection();
        for ch in input.chars().filter(|&ch| (self.accept)(ch)) {
            if self.text.chars().count() >= self.max_chars {
                break;
            }
            self.text.insert(self.cursor, ch);
            self.cursor += ch.len_utf8();
        }
        self.anchor = self.cursor;
    }

    /// Cut: return the selected text and remove it.
    pub fn cut(&mut self) -> Option<String> {
        if !self.has_selection() {
            return None;
        }
        let taken = self.selected_text().to_string();
        self.delete_selection();
        Some(taken)
    }

    pub fn backspace(&mut self, word: bool) {
        if self.delete_selection() || self.cursor == 0 {
            return;
        }
        let start = if word {
            self.word_start_before(self.cursor)
        } else {
            self.prev_boundary(self.cursor)
        };
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
        self.anchor = start;
    }

    pub fn delete(&mut self, word: bool) {
        if self.delete_selection() || self.cursor == self.text.len() {
            return;
        }
        let end = if word {
            self.word_end_after(self.cursor)
        } else {
            self.next_boundary(self.cursor)
        };
        self.text.replace_range(self.cursor..end, "");
        self.anchor = self.cursor;
    }

    pub fn move_left(&mut self, extend: bool, word: bool) {
        if !extend && !word && self.has_selection() {
            self.set_cursor(self.selection().start, false);
            return;
        }
        let to = if word {
            self.word_start_before(self.cursor)
        } else {
            self.prev_boundary(self.cursor)
        };
        self.set_cursor(to, extend);
    }

    pub fn move_right(&mut self, extend: bool, word: bool) {
        if !extend && !word && self.has_selection() {
            self.set_cursor(self.selection().end, false);
            return;
        }
        let to = if word {
            self.word_end_after(self.cursor)
        } else {
            self.next_boundary(self.cursor)
        };
        self.set_cursor(to, extend);
    }

    pub fn move_home(&mut self, extend: bool) {
        self.set_cursor(0, extend);
    }

    pub fn move_end(&mut self, extend: bool) {
        self.set_cursor(self.text.len(), extend);
    }

    fn prev_boundary(&self, from: usize) -> usize {
        self.text[..from]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self, from: usize) -> usize {
        self.text[from..]
            .chars()
            .next()
            .map_or(from, |ch| from + ch.len_utf8())
    }

    /// Ctrl+Left: skip spaces/punctuation backwards, then the word before them.
    fn word_start_before(&self, from: usize) -> usize {
        let mut chars = self.text[..from].char_indices().rev().peekable();
        while chars.next_if(|&(_, ch)| !is_word_char(ch)).is_some() {}
        let mut start = chars.peek().map_or(0, |&(i, ch)| i + ch.len_utf8());
        for (i, ch) in chars {
            if !is_word_char(ch) {
                break;
            }
            start = i;
        }
        start
    }

    /// Ctrl+Right: skip the rest of the current word, then the spaces after it (Windows style:
    /// the caret lands at the start of the next word).
    fn word_end_after(&self, from: usize) -> usize {
        let rest = &self.text[from..];
        let mut chars = rest.char_indices().peekable();
        while chars.next_if(|&(_, ch)| is_word_char(ch)).is_some() {}
        while chars.next_if(|&(_, ch)| !is_word_char(ch)).is_some() {}
        from + chars.peek().map_or(rest.len(), |&(i, _)| i)
    }
}

/// Where the text was laid out in the last frame, so a mouse position maps to a caret offset.
struct TextLayout {
    origin_x: Pixels,
    line: ShapedLine,
}

pub struct TextField {
    focus: FocusHandle,
    buf: EditBuffer,
    placeholder: SharedString,
    monospace: bool,
    /// A unit shown faintly at the right end of the field ("mV", "MHz").
    suffix: Option<SharedString>,
    layout: Rc<RefCell<Option<TextLayout>>>,
    /// The left button went down in the field and is still held: moving the mouse selects.
    selecting: bool,
    /// Focus state at the last render, to notice focus arriving by Tab.
    was_focused: bool,
    /// The focus came from a click (which places the caret), not from Tab (which selects all).
    focused_by_mouse: bool,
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
            buf: EditBuffer::new(initial),
            placeholder: placeholder.into(),
            monospace: false,
            suffix: None,
            // A tab stop, so Tab / Shift+Tab move between the fields of a form.
            focus: cx.focus_handle().tab_stop(true),
            layout: Rc::new(RefCell::new(None)),
            selecting: false,
            was_focused: false,
            focused_by_mouse: false,
        }
    }

    /// Only digits.
    pub fn digits(mut self, max_chars: usize) -> Self {
        self.buf.accept = |ch| ch.is_ascii_digit();
        self.buf.max_chars = max_chars;
        self
    }

    /// Digits, sign and decimal point or comma for offsets.
    pub fn signed_number(mut self) -> Self {
        self.buf.accept = signed_number_char;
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

    pub fn suffix(mut self, unit: &'static str) -> Self {
        self.suffix = Some(unit.into());
        self
    }

    pub fn set_suffix(&mut self, unit: &'static str, cx: &mut Context<Self>) {
        self.suffix = Some(unit.into());
        cx.notify();
    }

    pub fn text(&self) -> &str {
        self.buf.text()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buf.set_text(text);
        cx.notify();
    }

    /// The caret offset closest to a window x coordinate, from the last frame's layout.
    fn index_at(&self, x: Pixels) -> usize {
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return self.buf.text.len();
        };
        let local = x - layout.origin_x;
        let text = &self.buf.text;
        text.char_indices()
            .map(|(i, _)| i)
            .chain([text.len()])
            .min_by(|&a, &b| {
                let da = (layout.line.x_for_index(a) - local).abs();
                let db = (layout.line.x_for_index(b) - local).abs();
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap_or(0)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focused_by_mouse = true;
        self.focus.focus(window, cx);
        let index = self.index_at(event.position.x);
        match event.click_count {
            2 => self.buf.select_word_at(index),
            n if n >= 3 => self.buf.select_all(),
            _ => self.buf.set_cursor(index, event.modifiers.shift),
        }
        self.selecting = event.click_count <= 1;
        cx.stop_propagation();
        cx.notify();
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        let index = self.index_at(event.position.x);
        if index != self.buf.cursor {
            self.buf.set_cursor(index, true);
            cx.notify();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control && !ks.modifiers.alt; // Ctrl+Alt is AltGr on Windows
        let shift = ks.modifiers.shift;
        let handled = match ks.key.as_str() {
            "a" if ctrl => {
                self.buf.select_all();
                true
            }
            "c" if ctrl => {
                // Nothing selected copies the whole value.
                let copied = if self.buf.has_selection() {
                    self.buf.selected_text()
                } else {
                    self.buf.text()
                };
                cx.write_to_clipboard(ClipboardItem::new_string(copied.to_string()));
                true
            }
            "x" if ctrl => {
                if let Some(cut) = self.buf.cut() {
                    cx.write_to_clipboard(ClipboardItem::new_string(cut));
                }
                true
            }
            "v" if ctrl => {
                if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.buf.insert(pasted.lines().next().unwrap_or_default());
                }
                true
            }
            "backspace" => {
                self.buf.backspace(ctrl);
                true
            }
            "delete" => {
                self.buf.delete(ctrl);
                true
            }
            "left" => {
                self.buf.move_left(shift, ctrl);
                true
            }
            "right" => {
                self.buf.move_right(shift, ctrl);
                true
            }
            "home" => {
                self.buf.move_home(shift);
                true
            }
            "end" => {
                self.buf.move_end(shift);
                true
            }
            "enter" => {
                cx.emit(Submit);
                true
            }
            "tab" if !ctrl => {
                if shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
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
        // Arriving by Tab selects the whole value, like a native form field.
        if focused && !self.was_focused && !self.focused_by_mouse {
            self.buf.select_all();
        }
        self.was_focused = focused;
        self.focused_by_mouse = false;
        let show_placeholder = self.buf.text.is_empty() && !focused;

        let mut field = div()
            .id(("text-field", cx.entity_id()))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .flex()
            .items_center()
            .min_w(px(60.))
            .h(px(28.))
            .px(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(if focused { c(cyan()) } else { white(0.1) })
            .bg(c(inset()))
            .text_size(px(12.))
            .text_color(c(text()))
            .cursor_text()
            .overflow_hidden();
        if self.monospace {
            field = field.font_family("Consolas");
        }
        let suffix = self.suffix.clone().map(|unit| {
            crate::widgets::centered_text(unit, 12., 26.)
                .flex_none()
                .pl(px(6.))
                .text_color(c(faint()))
        });

        // Paint the complete unsplit line, selection highlight and caret in one canvas so
        // moving the caret or selecting text never splits text shaping or shifts glyphs.
        let text_canvas = {
            let cell = self.layout.clone();
            let text_str = if show_placeholder {
                self.placeholder.clone()
            } else {
                SharedString::from(self.buf.text.clone())
            };
            let cursor = self.buf.cursor;
            let sel = self.buf.selection();
            let weak = cx.entity().downgrade();
            let selecting = self.selecting;
            canvas(
                move |bounds, window, _cx| {
                    let line = if text_str.is_empty() {
                        ShapedLine::default()
                    } else {
                        let mut style = window.text_style();
                        if show_placeholder {
                            style.color = c(faint());
                        }
                        let font_size = style.font_size.to_pixels(window.rem_size());
                        let run = style.to_run(text_str.len());
                        window
                            .text_system()
                            .shape_line(text_str.clone(), font_size, &[run], None)
                    };
                    let scroll_x = if !show_placeholder && focused {
                        let cx_pos = line.x_for_index(cursor);
                        let avail = (bounds.size.width - px(2.)).max(px(0.));
                        if cx_pos > avail {
                            cx_pos - avail
                        } else {
                            px(0.)
                        }
                    } else {
                        px(0.)
                    };
                    if show_placeholder {
                        cell.replace(None);
                    } else {
                        cell.replace(Some(TextLayout {
                            origin_x: bounds.left() - scroll_x,
                            line: line.clone(),
                        }));
                    }
                    (line, scroll_x)
                },
                move |bounds, (line, scroll_x), window, cx| {
                    let origin = point(bounds.left() - scroll_x, bounds.top());
                    if focused && !show_placeholder && !sel.is_empty() {
                        let x0 = (origin.x + line.x_for_index(sel.start)).max(bounds.left());
                        let x1 = (origin.x + line.x_for_index(sel.end)).min(bounds.right());
                        if x1 > x0 {
                            let sel_h = px(16.);
                            let sel_y = bounds.top() + (bounds.size.height - sel_h) / 2.;
                            let mut quad = fill(
                                Bounds::new(point(x0, sel_y), size(x1 - x0, sel_h)),
                                ca(cyan(), 0.3),
                            );
                            quad.corner_radii = Corners::all(px(2.));
                            window.paint_quad(quad);
                        }
                    }
                    let _ = line.paint(
                        origin,
                        crate::theme::cap_centered_line_height(12., f32::from(bounds.size.height)),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    if focused {
                        let caret_x = origin.x + line.x_for_index(cursor);
                        let caret_h = px(15.);
                        let caret_y = bounds.top() + (bounds.size.height - caret_h) / 2.;
                        window.paint_quad(fill(
                            Bounds::new(point(caret_x, caret_y), size(px(1.), caret_h)),
                            c(text()),
                        ));
                    }
                    if !selecting {
                        return;
                    }
                    let on_move = weak.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _window, cx| {
                        if phase == DispatchPhase::Bubble {
                            let _ = on_move.update(cx, |this, cx| this.drag_to(e, cx));
                        }
                    });
                    let on_up = weak;
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _window, cx| {
                        if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                            let _ = on_up.update(cx, |this, _| this.selecting = false);
                        }
                    });
                },
            )
            .size_full()
        };

        field
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(text_canvas),
            )
            .children(suffix)
    }
}

#[cfg(test)]
mod tests {
    use super::{EditBuffer, signed_number_char};

    #[test]
    fn typing_backspace_and_cursor_moves() {
        let mut b = EditBuffer::new("ab");
        b.insert("c");
        assert_eq!(b.text(), "abc");
        b.move_left(false, false);
        b.move_left(false, false);
        b.insert("x");
        assert_eq!(b.text(), "axbc");
        b.backspace(false);
        assert_eq!(b.text(), "abc");
        b.move_home(false);
        b.delete(false);
        assert_eq!(b.text(), "bc");
        b.move_end(false);
        b.backspace(false);
        assert_eq!(b.text(), "b");
    }

    #[test]
    fn select_all_is_replaced_by_the_next_edit() {
        let mut b = EditBuffer::new("925");
        b.select_all();
        b.insert("8");
        assert_eq!(b.text(), "8");
        b.select_all();
        b.backspace(false);
        assert_eq!(b.text(), "");
    }

    #[test]
    fn shift_arrows_select_and_typing_replaces_the_selection() {
        let mut b = EditBuffer::new("quiet-925mv");
        b.move_left(true, false);
        b.move_left(true, false);
        assert_eq!(b.selected_text(), "mv");
        b.insert("x");
        assert_eq!(b.text(), "quiet-925x");
        b.move_home(true);
        assert_eq!(b.selected_text(), "quiet-925x");
        // A plain arrow collapses the selection to that side instead of moving.
        b.move_right(false, false);
        assert!(!b.has_selection());
        assert_eq!(b.selection(), 10..10);
        b.move_home(false);
        b.move_end(true);
        b.move_left(false, false);
        assert_eq!(b.selection(), 0..0);
    }

    #[test]
    fn mouse_style_selection_cut_and_extend() {
        let mut b = EditBuffer::new("Quiet 925 mV");
        b.set_cursor(2, false);
        b.set_cursor(9, true); // drag
        assert_eq!(b.selected_text(), "iet 925");
        b.set_cursor(0, true); // drag back past the anchor
        assert_eq!(b.selected_text(), "Qu");
        assert_eq!(b.cut().as_deref(), Some("Qu"));
        assert_eq!(b.text(), "iet 925 mV");
        assert_eq!(b.cut(), None);
        // Shift+click extends from the caret.
        b.set_cursor(4, true);
        assert_eq!(b.selected_text(), "iet ");
    }

    #[test]
    fn double_click_selects_a_word_and_ctrl_moves_by_word() {
        let mut b = EditBuffer::new("Quiet 925 mV");
        b.select_word_at(7);
        assert_eq!(b.selected_text(), "925");
        b.select_word_at(5);
        assert_eq!(b.selected_text(), " ");
        b.select_word_at(12);
        assert_eq!(b.selected_text(), "mV");

        b.move_home(false);
        b.move_right(false, true);
        assert_eq!(b.selection(), 6..6);
        b.move_right(true, true);
        assert_eq!(b.selected_text(), "925 ");
        b.move_end(false);
        b.move_left(false, true);
        assert_eq!(b.selection(), 10..10);
        b.backspace(true);
        assert_eq!(b.text(), "Quiet mV");
        b.move_home(false);
        b.delete(true);
        assert_eq!(b.text(), "mV");
    }

    #[test]
    fn signed_offsets_keep_decimal_separators_during_typing_and_paste() {
        let mut b = EditBuffer::new("");
        b.accept = signed_number_char;
        b.insert("1");
        b.insert(",");
        b.insert("5");
        assert_eq!(b.text(), "1,5");
        b.select_all();
        b.insert("\u{2212}2,5");
        assert_eq!(b.text(), "\u{2212}2,5");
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
        b.move_left(false, false);
        b.move_left(false, false);
        b.backspace(false);
        assert_eq!(b.text(), "ñb");
        b.move_right(false, false);
        b.insert("x");
        assert_eq!(b.text(), "ñxb");
        b.set_cursor(1, false); // inside "ñ": clamps back to its start
        assert_eq!(b.selection(), 0..0);
        b.move_right(true, false);
        assert_eq!(b.selected_text(), "ñ");
    }
}

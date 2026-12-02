//! Single-line text field with full macOS text input (dead keys, accents
//! popup, IME), clipboard, click-to-place cursor and password masking.

use std::ops::Range;

use gpui::*;

use crate::theme::{theme, to_hsla};

pub enum InputEvent {
    Changed,
    Submit,
    Cancel,
    Up,
    Down,
}

impl EventEmitter<InputEvent> for TextInput {}

pub struct TextInput {
    focus: FocusHandle,
    text: String,
    /// Cursor as a char index into `text`.
    cursor: usize,
    all_selected: bool,
    marked: Option<String>,
    placeholder: SharedString,
    masked: bool,
    scroll_x: Pixels,
    /// Last painted layout, for mouse hit-testing.
    layout: Option<(ShapedLine, Point<Pixels>)>,
}

fn byte_at(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map_or(s.len(), |(b, _)| b)
}

fn utf16_to_char(s: &str, u16_idx: usize) -> usize {
    let mut acc = 0;
    for (i, c) in s.chars().enumerate() {
        if acc >= u16_idx {
            return i;
        }
        acc += c.len_utf16();
    }
    s.chars().count()
}

fn char_to_utf16(s: &str, char_idx: usize) -> usize {
    s.chars().take(char_idx).map(char::len_utf16).sum()
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            text: String::new(),
            cursor: 0,
            all_selected: false,
            marked: None,
            placeholder: placeholder.into(),
            masked: false,
            scroll_x: px(0.),
            layout: None,
        }
    }

    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.set_text(text);
        self
    }

    pub fn select_all(&mut self) {
        self.all_selected = !self.text.is_empty();
    }

    pub fn set_placeholder(&mut self, p: impl Into<SharedString>) {
        self.placeholder = p.into();
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into().replace(['\n', '\r'], " ");
        self.cursor = self.text.chars().count();
        self.all_selected = false;
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn delete_selection(&mut self) -> bool {
        if self.all_selected {
            self.text.clear();
            self.cursor = 0;
            self.all_selected = false;
            return true;
        }
        false
    }

    fn insert(&mut self, s: &str) {
        self.delete_selection();
        let s = s.replace(['\n', '\r'], " ");
        let b = byte_at(&self.text, self.cursor);
        self.text.insert_str(b, &s);
        self.cursor += s.chars().count();
    }

    fn remove_chars(&mut self, range: Range<usize>) {
        let (a, b) = (byte_at(&self.text, range.start), byte_at(&self.text, range.end));
        self.text.replace_range(a..b, "");
        self.cursor = range.start;
    }

    /// Start of the word before the cursor (Option+Backspace / Option+Left).
    fn word_left(&self) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor;
        while i > 0 && !chars[i - 1].is_alphanumeric() {
            i -= 1;
        }
        while i > 0 && chars[i - 1].is_alphanumeric() {
            i -= 1;
        }
        i
    }

    fn word_right(&self) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor;
        while i < chars.len() && !chars[i].is_alphanumeric() {
            i += 1;
        }
        while i < chars.len() && chars[i].is_alphanumeric() {
            i += 1;
        }
        i
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        let cmd = m.platform;
        match k.key.as_str() {
            "enter" if !cmd => cx.emit(InputEvent::Submit),
            "escape" => cx.emit(InputEvent::Cancel),
            "up" => cx.emit(InputEvent::Up),
            "down" => cx.emit(InputEvent::Down),
            "tab" if m.shift => window.focus_prev(),
            "tab" => window.focus_next(),
            "backspace" => {
                self.marked = None;
                let mut changed = self.delete_selection();
                if !changed && self.cursor > 0 {
                    let from = if cmd {
                        0
                    } else if m.alt {
                        self.word_left()
                    } else {
                        self.cursor - 1
                    };
                    self.remove_chars(from..self.cursor);
                    changed = true;
                }
                if changed {
                    self.changed(cx);
                }
            }
            "delete" => {
                self.marked = None;
                let mut changed = self.delete_selection();
                if !changed && self.cursor < self.len() {
                    let to = if m.alt { self.word_right() } else { self.cursor + 1 };
                    let c = self.cursor;
                    self.remove_chars(c..to);
                    changed = true;
                }
                if changed {
                    self.changed(cx);
                }
            }
            "left" => {
                self.marked = None;
                self.cursor = if self.all_selected || cmd {
                    0
                } else if m.alt {
                    self.word_left()
                } else {
                    self.cursor.saturating_sub(1)
                };
                self.all_selected = false;
            }
            "right" => {
                self.marked = None;
                self.cursor = if self.all_selected || cmd {
                    self.len()
                } else if m.alt {
                    self.word_right()
                } else {
                    (self.cursor + 1).min(self.len())
                };
                self.all_selected = false;
            }
            "home" => {
                self.marked = None;
                self.cursor = 0;
                self.all_selected = false;
            }
            "end" => {
                self.marked = None;
                self.cursor = self.len();
                self.all_selected = false;
            }
            "a" if cmd => self.all_selected = !self.text.is_empty(),
            "c" | "x" if cmd => {
                if self.all_selected && !self.masked {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.text.clone()));
                    if k.key == "x" {
                        self.delete_selection();
                        self.changed(cx);
                    }
                }
            }
            "v" if cmd => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let clean = t.trim_matches(['\r', '\n']);
                    if !clean.is_empty() {
                        self.marked = None;
                        self.insert(clean);
                        self.changed(cx);
                    }
                }
            }
            // Printable text arrives through the input handler; other
            // shortcuts (cmd-w, cmd-t...) belong to the workspace.
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.marked = None;
        if ev.click_count >= 2 {
            self.all_selected = !self.text.is_empty();
        } else {
            self.all_selected = false;
            if let Some((line, origin)) = &self.layout {
                let byte = line.closest_index_for_x(ev.position.x - origin.x);
                self.cursor = self.display_byte_to_char(byte);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn display_text(&self) -> String {
        if self.masked {
            "•".repeat(self.len())
        } else {
            self.text.clone()
        }
    }

    fn display_byte_to_char(&self, byte: usize) -> usize {
        let d = self.display_text();
        d.char_indices().take_while(|(b, _)| *b < byte).count()
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let a = utf16_to_char(&self.text, range.start);
        let b = utf16_to_char(&self.text, range.end).max(a);
        *adjusted = Some(char_to_utf16(&self.text, a)..char_to_utf16(&self.text, b));
        Some(self.text.chars().skip(a).take(b - a).collect())
    }

    fn selected_text_range(
        &mut self,
        _ignore: bool,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let range = if self.all_selected {
            0..char_to_utf16(&self.text, self.len())
        } else {
            let c = char_to_utf16(&self.text, self.cursor);
            c..c
        };
        Some(UTF16Selection { range, reversed: false })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        let m = self.marked.as_ref()?;
        let c = char_to_utf16(&self.text, self.cursor);
        Some(c..c + m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_marked = self.marked.take().is_some();
        // A non-empty range outside of composition means "replace these
        // characters" (e.g. the press-and-hold accent popup).
        if let Some(r) = range.filter(|r| !had_marked && r.start < r.end) {
            let a = utf16_to_char(&self.text, r.start).min(self.len());
            let b = utf16_to_char(&self.text, r.end).min(self.len());
            self.all_selected = false;
            self.remove_chars(a..b);
        }
        self.insert(text);
        self.changed(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _sel: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_selection();
        self.marked = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, origin) = self.layout.as_ref()?;
        let x = line.x_for_index(byte_at(&self.display_text(), self.cursor));
        Some(Bounds::new(
            point(origin.x + x, element_bounds.top()),
            size(px(2.), element_bounds.size.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _p: Point<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let focused = self.focus.is_focused(window);
        let entity = cx.entity();
        let focus = self.focus.clone();
        let display = self.display_text();
        let cursor_byte = byte_at(&display, self.cursor);
        let marked = self.marked.clone();
        let empty = self.text.is_empty() && marked.is_none();
        let placeholder = self.placeholder.clone();
        let all_selected = self.all_selected;
        let scroll_x = self.scroll_x;

        div()
            .id("text-input")
            .key_context("TextInput")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .h(px(32.))
            .w_full()
            .px(px(10.))
            .rounded(px(8.))
            .bg(crate::theme::surface_input(t))
            .border_1()
            .border_color(if focused {
                to_hsla(t.accent)
            } else {
                crate::theme::hairline_strong(t)
            })
            .text_size(px(13.))
            .cursor(CursorStyle::IBeam)
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                        let style = window.text_style();
                        let font_size = px(13.);
                        let line_h = px(18.);
                        let run = |len: usize, color: Hsla, underline: bool| TextRun {
                            len,
                            font: style.font(),
                            color,
                            background_color: None,
                            underline: underline.then(|| UnderlineStyle {
                                thickness: px(1.),
                                color: Some(color),
                                wavy: false,
                            }),
                            strikethrough: None,
                        };
                        let y = bounds.top() + (bounds.size.height - line_h) / 2.;
                        if empty {
                            let line = window.text_system().shape_line(
                                placeholder.clone(),
                                font_size,
                                &[run(placeholder.len(), to_hsla(theme().muted), false)],
                                None,
                            );
                            let _ = line.paint(point(bounds.left(), y), line_h, window, cx);
                            if focused {
                                window.paint_quad(fill(
                                    Bounds::new(point(bounds.left(), y), size(px(1.5), line_h)),
                                    to_hsla(theme().accent),
                                ));
                            }
                            entity.update(cx, |this, _| {
                                this.scroll_x = px(0.);
                                this.layout = Some((line, point(bounds.left(), y)));
                            });
                            return;
                        }
                        // Composition text is shown inline at the cursor, underlined.
                        let (before, after) = display.split_at(cursor_byte);
                        let m = marked.clone().unwrap_or_default();
                        let full = format!("{before}{m}{after}");
                        let fg = to_hsla(theme().foreground);
                        let mut runs = vec![run(before.len(), fg, false)];
                        if !m.is_empty() {
                            runs.push(run(m.len(), fg, true));
                        }
                        if !after.is_empty() {
                            runs.push(run(after.len(), fg, false));
                        }
                        runs.retain(|r| r.len > 0);
                        let line = window.text_system().shape_line(full.into(), font_size, &runs, None);
                        let caret = line.x_for_index(before.len() + m.len());

                        // Keep the caret visible by scrolling horizontally.
                        let width = bounds.size.width - px(2.);
                        let mut sx = if line.width <= width { px(0.) } else { scroll_x };
                        if caret - sx > width {
                            sx = caret - width;
                        }
                        if caret < sx {
                            sx = caret;
                        }
                        let origin = point(bounds.left() - sx, y);
                        if all_selected {
                            window.paint_quad(fill(
                                Bounds::new(origin, size(line.width, line_h)),
                                to_hsla(theme().selection),
                            ));
                        }
                        let _ = line.paint(origin, line_h, window, cx);
                        if focused && !all_selected {
                            window.paint_quad(fill(
                                Bounds::new(point(origin.x + caret, y), size(px(1.5), line_h)),
                                to_hsla(theme().accent),
                            ));
                        }
                        entity.update(cx, |this, _| {
                            this.scroll_x = sx;
                            this.layout = Some((line, origin));
                        });
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{byte_at, char_to_utf16, utf16_to_char};

    #[test]
    fn index_conversions() {
        let s = "añ😀b";
        assert_eq!(byte_at(s, 2), 3);
        assert_eq!(byte_at(s, 4), s.len());
        assert_eq!(char_to_utf16(s, 3), 4); // emoji is 2 utf16 units
        assert_eq!(utf16_to_char(s, 4), 3);
        assert_eq!(utf16_to_char(s, 99), 4);
    }
}

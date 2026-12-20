use super::*;
use gpui::Entity;
use gpui::{
    Bounds, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, KeyDownEvent,
    MouseButton, Pixels, Point, ShapedLine, TextRun, UTF16Selection, canvas, fill, point, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

// GPUI's input protocol uses UTF-16 offsets. Editing and shaping use byte indices.
fn byte_offset(text: &str, units: usize) -> usize {
    let mut offset = 0;
    for (i, c) in text.char_indices() {
        if offset + c.len_utf16() > units {
            return i;
        }
        offset += c.len_utf16();
    }
    text.len()
}

fn bytes(text: &str, range: Range<usize>) -> Range<usize> {
    byte_offset(text, range.start)..byte_offset(text, range.end.max(range.start))
}

pub(super) struct Search {
    pub(super) placeholder: &'static str,
    text: String,
    anchor: usize,
    cursor: usize,
    marked: Option<Range<usize>>,
    focus: FocusHandle,
    layout: Option<(ShapedLine, Pixels)>,
}

pub(super) fn search_field(input: &Entity<Search>, filled: bool) -> Div {
    let input = input.clone();
    row()
        .h(px(44.))
        .flex_shrink_0()
        .gap_3()
        .px_3()
        .rounded_lg()
        .bg(rgb(WHITE))
        .border_1()
        .border_color(rgb(TEAL))
        .child(icon("search", 18., TEAL))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(15.))
                .line_height(px(24.))
                .text_color(rgb(INK))
                .child(input.clone()),
        )
        .when(filled, |d| {
            d.child(
                row()
                    .id("clear-query")
                    .cursor_pointer()
                    .p_1()
                    .rounded_full()
                    .hover(|s| s.bg(rgb(BG)))
                    .child(icon("close", 16., MUTED))
                    .on_click(move |_, window, cx| {
                        input.update(cx, |field, cx| {
                            field.clear(window, cx);
                        })
                    }),
            )
        })
}

impl EventEmitter<String> for Search {}

impl Search {
    pub fn create(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            focus,
            placeholder: "skills.search",
            text: String::new(),
            anchor: 0,
            cursor: 0,
            marked: None,
            layout: None,
        }
    }

    pub(super) fn value(&self) -> &str {
        &self.text
    }

    pub(super) fn composing(&self) -> bool {
        self.marked.is_some()
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub(super) fn replace_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.replace(0..self.text.len(), text, false, None, window, cx);
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text("", window, cx);
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    fn utf16(&self, range: Range<usize>) -> Range<usize> {
        self.text[..range.start].encode_utf16().count()
            ..self.text[..range.end].encode_utf16().count()
    }

    fn replacement(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .map(|r| bytes(&self.text, r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection())
    }

    fn replace(
        &mut self,
        range: Range<usize>,
        text: &str,
        composing: bool,
        selection: Option<Range<usize>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // A folder component is at most 255 bytes. Bound clipboard input, too.
        let start = range.start;
        let limit = 1024 - (self.text.len() - range.len());
        let value = text[..text.floor_char_boundary(limit.min(text.len()))]
            .replace(['\n', '\r', '\t'], " ");
        self.text.replace_range(range, &value);
        self.marked = (composing && !value.is_empty()).then_some(start..start + value.len());
        let selection = selection
            .map(|s| bytes(&value, s))
            .unwrap_or(value.len()..value.len());
        self.anchor = start + selection.start;
        self.cursor = start + selection.end;
        self.layout = None;
        window.notify_text_input_changed(&self.focus);
        cx.emit(self.text.clone());
        cx.notify();
    }

    fn move_to(&mut self, position: usize, extend: bool, window: &Window, cx: &mut Context<Self>) {
        if !extend {
            self.anchor = position;
        }
        self.cursor = position;
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_some() {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        let primary = modifiers.platform || modifiers.control;
        let key = event.keystroke.key.as_str();
        let mut selected = self.selection();
        let left = || {
            self.text[..self.cursor]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        };
        let right = || {
            self.text[self.cursor..]
                .graphemes(true)
                .next()
                .map_or(self.text.len(), |s| self.cursor + s.len())
        };
        match key {
            "a" if primary => {
                self.anchor = 0;
                self.move_to(self.text.len(), true, window, cx);
            }
            "v" if primary => {
                if let Some(item) = cx.read_from_clipboard() {
                    self.paste(item, window, cx);
                }
            }
            "x" | "c" if primary && !selected.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    self.text[selected.clone()].to_owned(),
                ));
                if key == "x" {
                    self.replace(selected, "", false, None, window, cx);
                }
            }
            "backspace" | "delete" => {
                if selected.is_empty() {
                    if key == "backspace" {
                        selected.start = if primary { 0 } else { left() };
                    } else {
                        selected.end = right();
                    }
                }
                self.replace(selected, "", false, None, window, cx);
            }
            "left" | "right" | "home" | "end" => {
                let collapse = !modifiers.shift && !selected.is_empty();
                let target = match key {
                    "home" => 0,
                    "end" => self.text.len(),
                    "left" if primary => 0,
                    "right" if primary => self.text.len(),
                    "left" if collapse => selected.start,
                    "right" if collapse => selected.end,
                    "left" => left(),
                    _ => right(),
                };
                self.move_to(target, modifiers.shift, window, cx);
            }
            "escape" => self.clear(window, cx),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    fn index(&self, x: Pixels) -> usize {
        self.layout.as_ref().map_or(0, |(line, origin)| {
            line.closest_index_for_x(x - *origin).min(self.text.len())
        })
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
        let (text, color) = if self.text.is_empty() {
            (t!(self.placeholder), MUTED)
        } else {
            (self.text.as_str().into(), INK)
        };
        let run = TextRun {
            len: text.len(),
            font: window.text_style().font(),
            color: rgb(color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text.into_owned().into(), px(15.), &[run], None);
        let cursor = line.x_for_index(self.cursor);
        let x = bounds.left() - (cursor + px(2.) - bounds.size.width).max(px(0.));
        let draw = |range: Range<usize>, y: Pixels, h: Pixels, color, window: &mut Window| {
            let start = x + line.x_for_index(range.start);
            let width = (x + line.x_for_index(range.end) - start).max(px(1.5));
            window.paint_quad(fill(
                Bounds::new(point(start, y), size(width, h)),
                rgb(color),
            ));
        };
        if self.focus.is_focused(window) {
            draw(
                self.selection(),
                bounds.top() + px(2.),
                bounds.size.height - px(4.),
                if self.anchor == self.cursor {
                    TEAL
                } else {
                    0xb7efe1
                },
                window,
            );
        }
        if let Some(mark) = &self.marked {
            draw(mark.clone(), bounds.bottom() - px(2.), px(1.), TEAL, window);
        }
        let _ = line.paint(
            point(x, bounds.top()),
            bounds.size.height,
            gpui::TextAlign::Left,
            None,
            window,
            cx,
        );
        self.layout = Some((line, x));
    }
}

impl Render for Search {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = cx.entity();
        div()
            .w_full()
            .h(px(24.))
            .overflow_hidden()
            .track_focus(&self.focus)
            .cursor_text()
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|field, ev: &gpui::MouseDownEvent, window, cx| {
                    window.focus(&field.focus, cx);
                    if ev.click_count > 1 {
                        field.anchor = 0;
                        field.move_to(field.text.len(), true, window, cx);
                    } else {
                        field.move_to(field.index(ev.position.x), ev.modifiers.shift, window, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|field, ev: &gpui::MouseMoveEvent, window, cx| {
                if ev.dragging() {
                    field.move_to(field.index(ev.position.x), true, window, cx);
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        field.update(cx, |field, cx| field.paint(bounds, window, cx));
                    },
                )
                .size_full(),
            )
    }
}

impl EntityInputHandler for Search {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = bytes(&self.text, range);
        *actual = Some(self.utf16(range.clone()));
        Some(self.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.utf16(self.selection()),
            reversed: self.anchor > self.cursor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|r| self.utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.marked.take().is_some() {
            cx.emit(self.text.clone());
        }
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(self.replacement(range), text, false, None, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(self.replacement(range), text, true, selected, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, x) = self.layout.as_ref()?;
        let range = bytes(&self.text, range);
        Some(Bounds::from_corners(
            point(*x + line.x_for_index(range.start), bounds.top()),
            point(*x + line.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.text[..self.index(point.x)].encode_utf16().count())
    }
}

#[test]
fn ime_ranges_respect_surrogate_pairs_and_combining_characters() {
    let text = "a💡カ\u{3099}イド";
    assert_eq!(&text[bytes(text, 1..3)], "💡");
    assert_eq!(&text[bytes(text, 3..5)], "カ\u{3099}");
    assert_eq!(&text[bytes(text, 5..usize::MAX)], "イド");
    assert_eq!(byte_offset(text, 2), 1);
}

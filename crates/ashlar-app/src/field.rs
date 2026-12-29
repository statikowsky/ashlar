//! A field for one line of text, with the usual keys and the mouse.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, Point, Render, ShapedLine, SharedString, Styled, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, actions, canvas, div, fill, point, prelude::*, px,
    size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::browser::Paste;
use crate::theme::Theme;

actions!(
    field,
    [
        Left,
        Right,
        WordLeft,
        WordRight,
        Start,
        End,
        SelectLeft,
        SelectRight,
        SelectWordLeft,
        SelectWordRight,
        SelectStart,
        SelectEnd,
        SelectAll,
        Copy,
        Cut,
        DeleteBack,
        DeleteForward,
        DeleteWord,
        DeleteAll
    ]
);

const CURSOR: f32 = 1.5;

/// The text changed.
pub struct Changed;

/// The text and its selection. All places are in bytes.
#[derive(Default)]
struct Text {
    text: String,
    selected: Range<usize>,
    /// The cursor is at the start of the selection.
    reversed: bool,
    /// The part that an input method can still change.
    marked: Option<Range<usize>>,
}

impl Text {
    fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    fn go(&mut self, to: usize) {
        (self.selected, self.reversed) = (to..to, false);
    }

    /// Moves the cursor; the other end of the selection stays.
    fn select(&mut self, to: usize) {
        let other = if self.reversed {
            self.selected.end
        } else {
            self.selected.start
        };
        self.reversed = to < other;
        self.selected = to.min(other)..to.max(other);
    }

    fn left(&self) -> usize {
        let mut before = self.text[..self.cursor()].grapheme_indices(true);
        before.next_back().map_or(0, |(at, _)| at)
    }

    fn right(&self) -> usize {
        let cursor = self.cursor();
        let next = self.text[cursor..].graphemes(true).next();
        cursor + next.map_or(0, str::len)
    }

    fn word_left(&self) -> usize {
        let before = self.text[..self.cursor()].trim_end();
        before.rfind(char::is_whitespace).map_or(0, |at| {
            at + before[at..].chars().next().map_or(0, char::len_utf8)
        })
    }

    fn word_right(&self) -> usize {
        let cursor = self.cursor();
        let after = &self.text[cursor..];
        let start = after.len() - after.trim_start().len();
        let word = after[start..].find(char::is_whitespace);
        cursor + word.map_or(after.len(), |length| start + length)
    }

    /// Replaces `range`, or the marked text, or the selection.
    fn replace(&mut self, range: Option<Range<usize>>, text: &str) -> Range<usize> {
        let range = range
            .or(self.marked.take())
            .unwrap_or(self.selected.clone());
        let text = text.replace(['\n', '\r', '\t'], " ");
        self.text.replace_range(range.clone(), &text);
        self.marked = None;
        self.go(range.start + text.len());
        range.start..range.start + text.len()
    }

    /// The system counts in UTF-16. A place in a character becomes its start.
    fn bytes_of(&self, range: &Range<usize>) -> Range<usize> {
        let place = |goal: usize| {
            let mut units = 0;
            let mut chars = self.text.char_indices();
            let char = chars.find(|(_, char)| {
                units += char.len_utf16();
                units > goal
            });
            char.map_or(self.text.len(), |(at, _)| at)
        };
        let start = place(range.start);
        start..place(range.end).max(start)
    }

    fn units_of(&self, range: &Range<usize>) -> Range<usize> {
        let place = |at: usize| self.text[..at].encode_utf16().count();
        place(range.start)..place(range.end)
    }
}

pub struct Field {
    text: Text,
    /// What an empty field shows.
    hint: SharedString,
    focus: FocusHandle,
    /// The line of the last frame and its place, for the mouse.
    line: Option<(ShapedLine, Bounds<Pixels>)>,
    /// How far a long text moves to the left, so that the cursor shows.
    hidden: Pixels,
    /// The mouse selects text now.
    selects: bool,
}

impl EventEmitter<Changed> for Field {}

impl Field {
    pub fn new(hint: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            text: Text::default(),
            hint: hint.into(),
            focus: cx.focus_handle(),
            line: None,
            hidden: px(0.0),
            selects: false,
        }
    }

    /// What an empty field shows.
    pub fn set_hint(&mut self, hint: &'static str) {
        self.hint = hint.into();
    }

    pub fn text(&self) -> &str {
        &self.text.text
    }

    /// Changes the text without an event.
    pub fn put(&mut self, text: &str) {
        self.text = Text::default();
        self.text.replace(None, text);
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.put(text);
        self.changed(cx);
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.text.go(0);
        self.text.select(self.text.text.len());
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(Changed);
        cx.notify();
    }

    fn go(&mut self, to: usize, cx: &mut Context<Self>) {
        self.text.go(to);
        cx.notify();
    }

    fn select(&mut self, to: usize, cx: &mut Context<Self>) {
        self.text.select(to);
        cx.notify();
    }

    /// Deletes the selection, or the text from the cursor to `to`.
    fn delete(&mut self, to: usize, cx: &mut Context<Self>) {
        if self.text.selected.is_empty() {
            self.text.select(to);
        }
        if !self.text.selected.is_empty() {
            self.text.replace(None, "");
            self.changed(cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        if let Some(text) = text {
            self.text.replace(None, text.trim());
            self.changed(cx);
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let text = &self.text.text[self.text.selected.clone()];
        if text.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        true
    }

    /// The place in the text for a place in the window.
    fn at(&self, position: Point<Pixels>) -> usize {
        self.line.as_ref().map_or(0, |(line, bounds)| {
            line.closest_index_for_x(position.x - bounds.left())
        })
    }

    fn press(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = self.at(event.position);
        match event.click_count {
            1 if event.modifiers.shift => self.select(at, cx),
            1 => self.go(at, cx),
            2 => {
                let mut words = self.text.text.split_word_bound_indices();
                let word = words.find(|(start, word)| at <= start + word.len());
                if let Some((start, word)) = word.map(|(start, word)| (start, word.len())) {
                    self.text.go(start);
                    self.select(start + word, cx);
                }
            }
            _ => self.select_all(cx),
        }
        self.selects = event.click_count == 1;
    }

    fn drag(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.selects &= event.pressed_button == Some(MouseButton::Left);
        if self.selects {
            self.select(self.at(event.position), cx);
        }
    }

    /// The text of this frame, with a line below the marked part.
    fn shape(&self, theme: &Theme, window: &Window) -> ShapedLine {
        let style = window.text_style();
        let text = match self.text.text.is_empty() {
            true => self.hint.clone(),
            false => SharedString::from(self.text.text.clone()),
        };
        let color = match self.text.text.is_empty() {
            true => theme.text_muted,
            false => theme.text,
        };
        let run = |len: usize, marked: bool| TextRun {
            len,
            font: style.font(),
            color: color.into(),
            background_color: None,
            underline: marked.then(|| UnderlineStyle {
                color: Some(color.into()),
                thickness: px(1.0),
                wavy: false,
            }),
            strikethrough: None,
        };
        let marked = self.text.marked.clone().unwrap_or(0..0);
        let runs = [
            run(marked.start, false),
            run(marked.len(), true),
            run(text.len() - marked.end, false),
        ];
        let runs: Vec<_> = runs.into_iter().filter(|run| run.len > 0).collect();
        let font_size = style.font_size.to_pixels(window.rem_size());
        window
            .text_system()
            .shape_line(text, font_size, &runs, None)
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let theme = Theme::of(window);
        let line = self.shape(&theme, window);
        let (text, width) = (&self.text, bounds.size.width - px(CURSOR));
        let cursor = line.x_for_index(text.cursor().min(line.len()));
        let empty = text.text.is_empty();
        let cursor = if empty { px(0.0) } else { cursor };
        let length = if empty { px(0.0) } else { line.width() };
        self.hidden = self
            .hidden
            .min(cursor)
            .max(cursor - width)
            .min((length - width).max(px(0.0)));
        let place = Bounds::new(bounds.origin - point(self.hidden, px(0.0)), bounds.size);
        let has_focus = self.focus.is_focused(window);
        if !text.selected.is_empty() {
            let (start, end) = (text.selected.start, text.selected.end);
            let (start, end) = (line.x_for_index(start), line.x_for_index(end));
            let part = Bounds::new(
                place.origin + point(start, px(0.0)),
                size(end - start, bounds.size.height),
            );
            let color = if has_focus { theme.scroll } else { theme.line };
            window.paint_quad(fill(part, color));
        }
        let height = window.line_height();
        if let Err(error) = line.paint(place.origin, height, TextAlign::Left, None, window, cx) {
            eprintln!("ashlar: the text does not show: {error}");
        }
        if has_focus && text.selected.is_empty() {
            let part = Bounds::new(
                place.origin + point(cursor, px(0.0)),
                size(px(CURSOR), bounds.size.height),
            );
            window.paint_quad(fill(part, theme.text));
        }
        self.line = (!empty).then_some((line, place));
    }
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.text.bytes_of(&range);
        *actual = Some(self.text.units_of(&range));
        Some(self.text.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.text.units_of(&self.text.selected),
            reversed: self.text.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.text.marked.as_ref()?;
        Some(self.text.units_of(marked))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.text.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.text.bytes_of(&range));
        self.text.replace(range, text);
        self.changed(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.text.bytes_of(&range));
        let new = self.text.replace(range, text);
        if let Some(selected) = selected {
            let start = self.text.units_of(&new).start;
            let selected = start + selected.start..start + selected.end;
            self.text.selected = self.text.bytes_of(&selected);
        }
        self.text.marked = (!new.is_empty()).then_some(new);
        self.changed(cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.text.bytes_of(&range);
        let Some((line, place)) = &self.line else {
            return Some(element);
        };
        let x = |at: usize| place.left() + line.x_for_index(at.min(line.len()));
        Some(Bounds::from_corners(
            point(x(range.start), element.top()),
            point(x(range.end), element.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.at(position);
        Some(self.text.units_of(&(at..at)).start)
    }
}

impl Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = cx.entity();
        let focus = self.focus.clone();
        let line = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, field.clone()), cx);
                field.update(cx, |field, cx| field.paint(bounds, window, cx));
            },
        );
        div()
            .w_full()
            .overflow_hidden()
            .key_context("Field")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|this, _: &Left, _, cx| {
                let to = match this.text.selected.is_empty() {
                    true => this.text.left(),
                    false => this.text.selected.start,
                };
                this.go(to, cx);
            }))
            .on_action(cx.listener(|this, _: &Right, _, cx| {
                let to = match this.text.selected.is_empty() {
                    true => this.text.right(),
                    false => this.text.selected.end,
                };
                this.go(to, cx);
            }))
            .on_action(cx.listener(|this, _: &WordLeft, _, cx| this.go(this.text.word_left(), cx)))
            .on_action(
                cx.listener(|this, _: &WordRight, _, cx| this.go(this.text.word_right(), cx)),
            )
            .on_action(cx.listener(|this, _: &Start, _, cx| this.go(0, cx)))
            .on_action(cx.listener(|this, _: &End, _, cx| this.go(this.text().len(), cx)))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| this.select(this.text.left(), cx)))
            .on_action(
                cx.listener(|this, _: &SelectRight, _, cx| this.select(this.text.right(), cx)),
            )
            .on_action(cx.listener(|this, _: &SelectWordLeft, _, cx| {
                this.select(this.text.word_left(), cx);
            }))
            .on_action(cx.listener(|this, _: &SelectWordRight, _, cx| {
                this.select(this.text.word_right(), cx);
            }))
            .on_action(cx.listener(|this, _: &SelectStart, _, cx| this.select(0, cx)))
            .on_action(cx.listener(|this, _: &SelectEnd, _, cx| this.select(this.text().len(), cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                this.copy(cx);
            }))
            .on_action(cx.listener(|this, _: &Cut, _, cx| {
                if this.copy(cx) {
                    this.delete(0, cx);
                }
            }))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|this, _: &DeleteBack, _, cx| this.delete(this.text.left(), cx)))
            .on_action(
                cx.listener(|this, _: &DeleteForward, _, cx| this.delete(this.text.right(), cx)),
            )
            .on_action(
                cx.listener(|this, _: &DeleteWord, _, cx| this.delete(this.text.word_left(), cx)),
            )
            .on_action(cx.listener(|this, _: &DeleteAll, _, cx| this.delete(0, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .on_mouse_move(cx.listener(Self::drag))
            .child(line.w_full().h(window.line_height()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Text {
        let mut new = Text::default();
        new.replace(None, text);
        new
    }

    #[test]
    fn the_cursor_goes_by_letters_and_words() {
        let mut text = text("dry e\u{301}cole  wall");
        assert_eq!(text.cursor(), text.text.len());
        text.go(text.word_left());
        assert_eq!(&text.text[text.cursor()..], "wall");
        text.go(text.word_left());
        // The letter and its accent are one step.
        text.go(text.right());
        assert_eq!(&text.text[text.cursor()..], "cole  wall");
        text.go(text.left());
        assert_eq!(text.cursor(), 4);
        text.go(text.word_right());
        text.go(text.word_right());
        assert_eq!(text.cursor(), text.text.len());
        assert_eq!(text.right(), text.text.len());
        text.go(0);
        assert_eq!((text.left(), text.word_left()), (0, 0));
    }

    #[test]
    fn a_selection_can_go_over_its_start() {
        let mut text = text("abcdef");
        text.go(3);
        text.select(5);
        assert_eq!((text.selected.clone(), text.cursor()), (3..5, 5));
        text.select(1);
        assert_eq!((text.selected.clone(), text.cursor()), (1..3, 1));
        text.replace(None, "x\ny");
        assert_eq!((&*text.text, text.cursor()), ("ax ydef", 4));
    }

    #[test]
    fn the_system_counts_in_utf16() {
        let text = text("a🪨č");
        assert_eq!(text.units_of(&(5..7)), 3..4);
        assert_eq!(text.bytes_of(&(3..4)), 5..7);
        // Inside of the stone, and after the end.
        assert_eq!(text.bytes_of(&(2..99)), 1..7);
        assert_eq!(text.bytes_of(&Range { start: 4, end: 1 }), 7..7);
    }

    #[test]
    fn an_input_method_replaces_its_own_text() {
        let mut text = text("a ");
        let new = text.replace(None, "ni");
        text.marked = Some(new);
        text.replace(None, "你");
        assert_eq!((&*text.text, text.marked.clone()), ("a 你", None));
    }
}

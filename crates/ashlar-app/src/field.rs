//! A field for one line of text or for more, with the usual keys and the
//! mouse.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, Point, Render, ScrollEvent, SharedString, Styled, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, canvas, div, fill, point,
    prelude::*, px, size,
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
        DeleteAll,
        Undo,
        Redo,
        // Only in a field with more lines.
        NewLine,
        Up,
        Down,
        Top,
        Bottom,
        SelectUp,
        SelectDown,
        SelectTop,
        SelectBottom
    ]
);

const CURSOR: f32 = 1.5;
/// The number of steps that a field can take back.
const STEPS: usize = 200;

/// The text changed.
pub struct Changed;

/// The text and its selection. All places are in bytes.
#[derive(Clone, Default)]
struct Text {
    text: String,
    /// The text can have more than one line.
    lines: bool,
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
        let text = match self.lines {
            true => text.replace("\r\n", "\n").replace('\r', "\n"),
            false => text.replace(['\n', '\r', '\t'], " "),
        };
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

/// One row on the screen. A long line of the text has more of them.
struct Row {
    /// The part of the text, without the end of the line.
    part: Range<usize>,
    /// Its line in [`Shown::lines`].
    line: usize,
    /// The text goes on in the next row without a new line.
    wraps: bool,
}

/// The text of the last frame.
struct Shown {
    lines: Vec<(usize, WrappedLine)>,
    rows: Vec<Row>,
    /// The start of the text in the window. A part of it can be hidden.
    origin: Point<Pixels>,
    /// The height of a row.
    height: Pixels,
}

impl Shown {
    fn new(lines: impl IntoIterator<Item = WrappedLine>, height: Pixels) -> Self {
        let (mut start, mut rows) = (0, Vec::new());
        let lines: Vec<_> = lines.into_iter().map(|line| (0, line)).collect();
        let mut shown = Self {
            lines,
            rows: Vec::new(),
            origin: Point::default(),
            height,
        };
        for (index, (first, line)) in shown.lines.iter_mut().enumerate() {
            *first = start;
            let breaks = line.wrap_boundaries().iter().map(|at| {
                let glyph = &line.runs()[at.run_ix].glyphs[at.glyph_ix];
                start + glyph.index
            });
            let end = start + line.len();
            let mut from = start;
            for to in breaks.chain([end]) {
                rows.push(Row {
                    part: from..to,
                    line: index,
                    wraps: to < end,
                });
                from = to;
            }
            start = end + 1;
        }
        shown.rows = rows;
        shown
    }

    /// The row with this place of the text.
    fn row(&self, at: usize) -> usize {
        let after = self.rows.partition_point(|row| row.part.start <= at);
        after.saturating_sub(1)
    }

    fn x(&self, row: &Row, at: usize) -> Pixels {
        let (start, line) = &self.lines[row.line];
        let layout = &line.unwrapped_layout;
        let at = at.clamp(row.part.start, row.part.end);
        layout.x_for_index(at - start) - layout.x_for_index(row.part.start - start)
    }

    /// Where a place of the text is, from the start of the text.
    fn place(&self, at: usize) -> Point<Pixels> {
        let row = self.row(at);
        let x = self.rows.get(row).map_or(px(0.0), |it| self.x(it, at));
        point(x, self.height * row as f32)
    }

    /// The place in the text for a place on the screen, from the start of the
    /// text.
    fn at(&self, place: Point<Pixels>) -> usize {
        let last = self.rows.len().saturating_sub(1);
        let row = (place.y / self.height).max(0.0) as usize;
        let Some(row) = self.rows.get(row.min(last)) else {
            return 0;
        };
        let (start, line) = &self.lines[row.line];
        let layout = &line.unwrapped_layout;
        let x = place.x.max(px(0.0)) + layout.x_for_index(row.part.start - start);
        let at = start + layout.closest_index_for_x(x);
        at.clamp(row.part.start, self.end(row))
    }

    /// The last place that still shows in this row, and not in the next one.
    fn end(&self, row: &Row) -> usize {
        let (start, line) = &self.lines[row.line];
        let text = &line.text[row.part.start - start..row.part.end - start];
        let last = text.graphemes(true).next_back().filter(|_| row.wraps);
        row.part.end - last.map_or(0, str::len)
    }

    fn size(&self) -> gpui::Size<Pixels> {
        let widths = self.rows.iter().map(|row| self.x(row, row.part.end));
        let width = widths.fold(px(0.0), |a, b| a.max(b));
        size(width, self.height * self.rows.len() as f32)
    }
}

pub struct Field {
    text: Text,
    /// What an empty field shows.
    hint: SharedString,
    focus: FocusHandle,
    /// For the mouse, and for the keys that go up and down.
    shown: Option<Shown>,
    /// How far a long text moves to the left and to the top, so that the
    /// cursor shows.
    hidden: Point<Pixels>,
    /// The cursor of the last frame: only a new place moves the text.
    seen: usize,
    /// The cursor stays in this column while it goes up or down.
    column: Option<Pixels>,
    /// The mouse selects text now.
    selects: bool,
    /// The texts before the last changes, and the ones that the user took
    /// back.
    past: Vec<Text>,
    future: Vec<Text>,
    /// The next letter belongs to the same step.
    types: bool,
}

impl EventEmitter<Changed> for Field {}

impl Field {
    pub fn new(hint: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            text: Text::default(),
            hint: hint.into(),
            focus: cx.focus_handle(),
            shown: None,
            hidden: Point::default(),
            seen: 0,
            column: None,
            selects: false,
            past: Vec::new(),
            future: Vec::new(),
            types: false,
        }
    }

    /// A field with more lines. It fills its parent.
    pub fn with_lines(hint: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let mut field = Self::new(hint, cx);
        field.text.lines = true;
        field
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
        self.text = Text {
            lines: self.text.lines,
            ..Text::default()
        };
        self.text.replace(None, text);
        self.past.clear();
        self.future.clear();
        if self.text.lines {
            // A long text shows from its start.
            self.text.go(0);
        }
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
        (self.column, self.types) = (None, false);
        cx.notify();
    }

    fn select(&mut self, to: usize, cx: &mut Context<Self>) {
        self.text.select(to);
        (self.column, self.types) = (None, false);
        cx.notify();
    }

    /// Remembers the text before a change. The letters of one word are one
    /// step.
    fn remember(&mut self, text: &str) {
        let types = text.chars().count() == 1 && !text.contains(char::is_whitespace);
        if !(self.types && types) {
            self.past.push(self.text.clone());
            if self.past.len() > STEPS {
                self.past.remove(0);
            }
        }
        self.future.clear();
        (self.types, self.column) = (types, None);
    }

    /// Goes one step back, or forward again.
    fn travel(&mut self, back: bool, cx: &mut Context<Self>) {
        let (from, to) = match back {
            true => (&mut self.past, &mut self.future),
            false => (&mut self.future, &mut self.past),
        };
        if let Some(text) = from.pop() {
            to.push(std::mem::replace(&mut self.text, text));
            (self.types, self.column) = (false, None);
            self.changed(cx);
        }
    }

    /// The start or the end of the row with the cursor.
    fn edge(&self, end: bool) -> usize {
        let shown = self.shown.as_ref().filter(|_| self.text.lines);
        let row = shown.and_then(|shown| {
            let row = shown.rows.get(shown.row(self.text.cursor()))?;
            Some(if end { shown.end(row) } else { row.part.start })
        });
        row.unwrap_or(if end { self.text().len() } else { 0 })
    }

    /// The place in the row above (-1) or below (1).
    fn beside(&mut self, step: f32) -> usize {
        let Some(shown) = &self.shown else {
            return self.text.cursor();
        };
        let now = shown.place(self.text.cursor());
        let x = *self.column.get_or_insert(now.x);
        let y = now.y + shown.height * (step + 0.5);
        if y < px(0.0) {
            0
        } else if y > shown.height * shown.rows.len() as f32 {
            self.text().len()
        } else {
            shown.at(point(x, y))
        }
    }

    /// Goes up or down. The column stays for the next step.
    fn go_beside(&mut self, step: f32, select: bool, cx: &mut Context<Self>) {
        let to = self.beside(step);
        let column = self.column;
        match select {
            true => self.select(to, cx),
            false => self.go(to, cx),
        }
        self.column = column;
    }

    /// Deletes the selection, or the text from the cursor to `to`.
    fn delete(&mut self, to: usize, cx: &mut Context<Self>) {
        if self.text.selected.is_empty() {
            self.text.select(to);
        }
        if !self.text.selected.is_empty() {
            self.remember("");
            self.text.replace(None, "");
            self.changed(cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        if let Some(text) = text {
            self.insert(if self.text.lines { &text } else { text.trim() }, cx);
        }
    }

    fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.remember(text);
        self.text.replace(None, text);
        self.changed(cx);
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
        let shown = self.shown.as_ref();
        shown.map_or(0, |shown| shown.at(position - shown.origin))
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

    /// The mouse wheel moves a text that is longer than its field.
    fn wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.text.lines {
            self.hidden.y -= event.delta.pixel_delta(window.line_height()).y;
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The text of this frame, with a line below the marked part.
    fn shape(&self, width: Pixels, theme: &Theme, window: &Window) -> Shown {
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
        let width = self.text.lines.then_some(width);
        let lines = window
            .text_system()
            .shape_text(text, font_size, &runs, width, None);
        let lines = lines.unwrap_or_else(|error| {
            eprintln!("ashlar: the text does not show: {error}");
            Default::default()
        });
        Shown::new(lines, window.line_height())
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let theme = Theme::of(window);
        let space = bounds.size - size(px(CURSOR), px(0.0));
        let mut shown = self.shape(space.width, &theme, window);
        let (text, empty) = (&self.text, self.text.text.is_empty());
        let (cursor, length) = match empty {
            true => Default::default(),
            false => (shown.place(text.cursor()), shown.size()),
        };
        let row = shown.height;
        if self.seen != text.cursor() || !text.lines {
            let (hidden, below) = (&mut self.hidden, cursor.y + row - space.height);
            hidden.x = hidden.x.min(cursor.x).max(cursor.x - space.width);
            hidden.y = hidden.y.min(cursor.y).max(below);
            self.seen = text.cursor();
        }
        let most = |length: Pixels, space: Pixels| (length - space).max(px(0.0));
        self.hidden.x = self.hidden.x.min(most(length.width, space.width));
        self.hidden.y = self.hidden.y.min(most(length.height, space.height));
        self.hidden = self.hidden.max(&Point::default());
        shown.origin = bounds.origin - self.hidden;
        let has_focus = self.focus.is_focused(window);
        let selected = &text.selected;
        let height = match text.lines {
            true => row,
            false => bounds.size.height,
        };
        if !selected.is_empty() {
            let color = if has_focus { theme.scroll } else { theme.line };
            let rows = shown.rows.iter().enumerate();
            for (index, it) in rows {
                // An empty line shows that it is selected too.
                let is_over = selected.start <= it.part.end && selected.end > it.part.start;
                if !is_over {
                    continue;
                }
                let (start, end) = (shown.x(it, selected.start), shown.x(it, selected.end));
                let ends = !it.wraps && selected.end > it.part.end;
                let end = if ends { end + px(4.0) } else { end };
                let top = point(start, row * index as f32);
                let part = Bounds::new(shown.origin + top, size(end - start, height));
                window.paint_quad(fill(part, color));
            }
        }
        let mut top = shown.origin;
        for (_, line) in &shown.lines {
            let line_height = line.size(row).height;
            let below = top.y + line_height;
            // A long text has many lines that do not show.
            if below >= bounds.top()
                && top.y <= bounds.bottom()
                && let Err(error) = line.paint(top, row, TextAlign::Left, None, window, cx)
            {
                eprintln!("ashlar: the text does not show: {error}");
            }
            top.y = below;
        }
        if has_focus && selected.is_empty() {
            let part = Bounds::new(shown.origin + cursor, size(px(CURSOR), height));
            window.paint_quad(fill(part, theme.text));
        }
        self.shown = (!empty).then_some(shown);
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
        self.remember(text);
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
        if self.text.marked.is_none() {
            self.remember(text);
        }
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
        let Some(shown) = &self.shown else {
            return Some(element);
        };
        let (start, end) = (shown.place(range.start), shown.place(range.end));
        // The system needs one row: the one with the start.
        let width = if start.y == end.y {
            end.x - start.x
        } else {
            px(0.0)
        };
        Some(Bounds::new(shown.origin + start, size(width, shown.height)))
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
        let lines = self.text.lines;
        div()
            .w_full()
            .overflow_hidden()
            .key_context(if lines { "Field Lines" } else { "Field" })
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
            .on_action(cx.listener(|this, _: &Start, _, cx| this.go(this.edge(false), cx)))
            .on_action(cx.listener(|this, _: &End, _, cx| this.go(this.edge(true), cx)))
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
            .on_action(
                cx.listener(|this, _: &SelectStart, _, cx| this.select(this.edge(false), cx)),
            )
            .on_action(cx.listener(|this, _: &SelectEnd, _, cx| this.select(this.edge(true), cx)))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.travel(true, cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.travel(false, cx)))
            .when(lines, |field| {
                field
                    .h_full()
                    .on_action(cx.listener(|this, _: &NewLine, _, cx| this.insert("\n", cx)))
                    .on_action(cx.listener(|this, _: &Up, _, cx| this.go_beside(-1.0, false, cx)))
                    .on_action(cx.listener(|this, _: &Down, _, cx| this.go_beside(1.0, false, cx)))
                    .on_action(
                        cx.listener(|this, _: &SelectUp, _, cx| this.go_beside(-1.0, true, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &SelectDown, _, cx| this.go_beside(1.0, true, cx)),
                    )
                    .on_action(cx.listener(|this, _: &Top, _, cx| this.go(0, cx)))
                    .on_action(cx.listener(|this, _: &Bottom, _, cx| {
                        this.go(this.text().len(), cx);
                    }))
                    .on_action(cx.listener(|this, _: &SelectTop, _, cx| this.select(0, cx)))
                    .on_action(cx.listener(|this, _: &SelectBottom, _, cx| {
                        this.select(this.text().len(), cx);
                    }))
                    .on_scroll(cx.listener(Self::wheel))
            })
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
            .child(match lines {
                true => line.size_full(),
                false => line.w_full().h(window.line_height()),
            })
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

    #[test]
    fn a_long_text_keeps_its_lines() {
        let mut text = Text {
            lines: true,
            ..Text::default()
        };
        text.replace(None, "a\r\nb\tc\n");
        assert_eq!(text.text, "a\nb\tc\n");
    }
}

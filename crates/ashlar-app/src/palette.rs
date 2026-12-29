//! The command palette: type a part of a command or of a channel name, then
//! press Enter.

use std::ops::Range;
use std::sync::Arc;

use ashlar_core::{Item, links};
use gpui::{
    Action, App, Bounds, Context, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, IntoElement, MouseButton, ParentElement, Pixels, Point, Render,
    ScrollStrategy, SharedString, Styled, UTF16Selection, UniformListScrollHandle, Window, actions,
    canvas, div, prelude::*, px, uniform_list,
};

use crate::scrollbar::Scrollbar;
use crate::theme::Theme;

actions!(palette, [Up, Down, Run, DeleteBack, DeleteWord, DeleteAll]);

const WIDTH: f32 = 560.0;
const ROW: f32 = 32.0;
const MAX_ROWS: usize = 12;

pub enum Choice {
    Command(Box<dyn Action>),
    Channel(Arc<str>),
}

impl Clone for Choice {
    fn clone(&self) -> Self {
        match self {
            Self::Command(action) => Self::Command(action.boxed_clone()),
            Self::Channel(slug) => Self::Channel(slug.clone()),
        }
    }
}

/// The user made a choice, or closed the palette without one.
pub struct Closed(pub Option<Choice>);

struct Entry {
    label: SharedString,
    /// The label in lower case.
    text: String,
    /// The shortcut, or what the entry is.
    detail: SharedString,
    choice: Choice,
}

impl Entry {
    fn new(
        label: impl Into<SharedString>,
        detail: impl Into<SharedString>,
        choice: Choice,
    ) -> Self {
        let label = label.into();
        Self {
            text: label.to_lowercase(),
            label,
            detail: detail.into(),
            choice,
        }
    }
}

pub struct Palette {
    /// The commands, then the channels.
    entries: Vec<Entry>,
    /// The query is a link to this channel.
    link: Option<Entry>,
    /// The positions of the entries that match the query, the best one first.
    found: Vec<usize>,
    query: String,
    /// The part of the query that an input method can still change, in UTF-16.
    marked: Option<Range<usize>>,
    selected: usize,
    scroll: UniformListScrollHandle,
    scrollbar: Scrollbar,
    focus: FocusHandle,
}

impl EventEmitter<Closed> for Palette {}

/// How well `text` matches; a smaller number is better. Each word of the
/// query must be in the text, in any order.
fn rank(text: &str, query: &str) -> Option<u8> {
    let starts = |word: &str| {
        text.match_indices(word)
            .any(|(at, _)| !text[..at].ends_with(char::is_alphanumeric))
    };
    if text.starts_with(query) {
        Some(0)
    } else if query.split_whitespace().all(starts) {
        Some(1)
    } else if query.split_whitespace().all(|word| text.contains(word)) {
        Some(2)
    } else {
        None
    }
}

/// The first shortcut of a command, as the system writes it.
fn shortcut(action: &dyn Action, cx: &App) -> String {
    let os = cx.platform_info().os;
    let keys = cx.key_bindings();
    let keys = keys.borrow();
    let binding = keys.bindings_for_action(action).next();
    let strokes = binding.iter().flat_map(|binding| binding.keystrokes());
    strokes.map(|key| key.display(os).to_string()).collect()
}

impl Palette {
    pub fn new(
        commands: Vec<(&'static str, Box<dyn Action>)>,
        channels: &[Item],
        cx: &mut Context<Self>,
    ) -> Self {
        let commands = commands.into_iter().map(|(name, action)| {
            let keys = shortcut(&*action, cx);
            Entry::new(name, keys, Choice::Command(action))
        });
        let channels = channels.iter().filter_map(|item| {
            let slug = item.slug.clone()?;
            let title = item.title.clone().unwrap_or_else(|| slug.clone());
            Some(Entry::new(title, "Channel", Choice::Channel(slug)))
        });
        let mut palette = Self {
            entries: commands.chain(channels).collect(),
            link: None,
            found: Vec::new(),
            query: String::new(),
            marked: None,
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            scrollbar: Scrollbar::default(),
            focus: cx.focus_handle(),
        };
        palette.find();
        palette
    }

    #[cfg(all(test, feature = "shots"))]
    pub fn query(&self) -> &str {
        &self.query
    }

    fn find(&mut self) {
        let query = self.query.trim().to_lowercase();
        let ranks = self.entries.iter().enumerate();
        let mut found: Vec<_> = ranks
            .filter_map(|(index, entry)| Some((rank(&entry.text, &query)?, index)))
            .collect();
        found.sort_unstable();
        self.found = found.into_iter().map(|(_, index)| index).collect();
        // Any word can be a slug, so only a full link counts here.
        let slug = links::channel_slug(self.query.trim()).filter(|_| query.contains("are.na/"));
        self.link = slug
            .map(|slug| Entry::new(format!("Open {slug}"), "Link", Choice::Channel(slug.into())));
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn len(&self) -> usize {
        usize::from(self.link.is_some()) + self.found.len()
    }

    /// The entry in the row `row`.
    fn entry(&self, row: usize) -> Option<&Entry> {
        match (&self.link, row) {
            (Some(link), 0) => Some(link),
            (link, row) => {
                let index = self.found.get(row - usize::from(link.is_some()))?;
                self.entries.get(*index)
            }
        }
    }

    fn run(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(entry) = self.entry(row) {
            let choice = entry.choice.clone();
            cx.emit(Closed(Some(choice)));
        }
    }

    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        let count = self.len().max(1) as isize;
        self.selected = (self.selected as isize + step).rem_euclid(count) as usize;
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Replaces `range`, or the marked text, or adds `text` at the end.
    fn replace(&mut self, range: Option<Range<usize>>, text: &str, cx: &mut Context<Self>) {
        let mut units: Vec<u16> = self.query.encode_utf16().collect();
        let end = units.len();
        let range = range.or(self.marked.take()).unwrap_or(end..end);
        let start = range.start.min(end);
        let range = start..range.end.clamp(start, end);
        let text = text.replace(['\n', '\r', '\t'], " ");
        units.splice(range, text.encode_utf16());
        self.set_query(String::from_utf16_lossy(&units), cx);
    }

    /// Adds text at the end, for example from the clipboard.
    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.replace(None, text, cx);
    }

    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.query = query;
        self.marked = None;
        self.find();
        cx.notify();
    }

    fn delete(&mut self, keep: impl Fn(&str) -> usize, cx: &mut Context<Self>) {
        let end = keep(&self.query);
        self.set_query(self.query[..end].to_owned(), cx);
    }

    fn row(&self, row: usize, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let entry = self.entry(row)?;
        let selected = row == self.selected;
        let line = div()
            .id(row)
            .w_full()
            .h(px(ROW))
            .px_4()
            .flex()
            .items_center()
            .gap_4()
            .cursor_pointer()
            .when(selected, |line| line.bg(theme.selected))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.selected != row {
                    this.selected = row;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.run(row, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(entry.label.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child(entry.detail.clone()),
            );
        Some(line.into_any_element())
    }

    fn input(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (focus, palette) = (self.focus.clone(), cx.entity());
        // This gives the text of the keyboard to `EntityInputHandler`.
        let keyboard = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, palette), cx);
            },
        );
        let cursor = div().flex_none().w(px(1.5)).h(px(18.0)).bg(theme.text);
        let hint = div()
            .text_color(theme.text_muted)
            .child("Type a command, a channel, or paste a link");
        let empty = self.query.is_empty();
        div()
            .relative()
            .h(px(46.0))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .overflow_hidden()
            .border_b_1()
            .border_color(theme.line)
            .text_size(px(15.0))
            .when(!empty, |line| line.child(self.query.clone()))
            .child(cursor)
            .when(empty, |line| line.child(hint))
            .child(keyboard.absolute().size_full())
    }
}

impl EntityInputHandler for Palette {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let units: Vec<u16> = self.query.encode_utf16().collect();
        units.get(range).map(String::from_utf16_lossy)
    }

    /// The cursor is always at the end.
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.query.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone()
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let end = self.query.encode_utf16().count();
        let place = range.clone().or(self.marked.clone());
        let start = place.map_or(end, |place| place.start.min(end));
        self.replace(range, text, cx);
        let length = text.encode_utf16().count();
        self.marked = (length > 0).then_some(start..start + length);
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Focusable for Palette {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let count = self.len();
        let list = uniform_list(
            "found",
            count,
            cx.processor(move |this, rows: Range<usize>, _, cx| {
                rows.filter_map(|row| this.row(row, &theme, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll);
        let scrollbar = self.scrollbar.show(
            self.scroll.0.borrow().base_handle.clone(),
            None,
            cx.entity_id(),
            &theme,
        );
        let results = div()
            .relative()
            .h(px(count.min(MAX_ROWS) as f32 * ROW))
            .child(list.size_full())
            .child(scrollbar);
        let nothing = div()
            .px_4()
            .py_2()
            .text_color(theme.text_muted)
            .child("Nothing found");
        let panel = div()
            .id("palette")
            .occlude()
            .w(px(WIDTH))
            .max_w_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.line_hover)
            .shadow_lg()
            .text_size(px(13.0))
            .text_color(theme.text)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.input(&theme, cx))
            .child(if count > 0 { results } else { nothing });
        let last_word = |text: &str| {
            let text = text.trim_end();
            text.rfind(char::is_whitespace).map_or(0, |at| at + 1)
        };
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .key_context("Palette")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Run, _, cx| this.run(this.selected, cx)))
            .on_action(cx.listener(|this, _: &DeleteBack, _, cx| {
                let last = |text: &str| text.char_indices().next_back().map_or(0, |(at, _)| at);
                this.delete(last, cx);
            }))
            .on_action(cx.listener(move |this, _: &DeleteWord, _, cx| this.delete(last_word, cx)))
            .on_action(cx.listener(|this, _: &DeleteAll, _, cx| this.delete(|_| 0, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(Closed(None))),
            )
            .flex()
            .justify_center()
            .items_start()
            .pt(px(96.0))
            .px_4()
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_of_a_word_is_a_better_match() {
        assert_eq!(rank("sign out", "sign"), Some(0));
        assert_eq!(rank("sign out", "out"), Some(1));
        assert_eq!(rank("sign out", "out sign"), Some(1));
        assert_eq!(rank("sign out", "ign"), Some(2));
        assert_eq!(rank("sign out", "sign in"), None);
        assert_eq!(rank("– čaša (2)", "čaš"), Some(1));
        assert_eq!(rank("anything", ""), Some(0));
    }
}

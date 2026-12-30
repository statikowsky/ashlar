//! The command palette: type a part of a command or of a channel name, then
//! press Enter.

use std::ops::Range;
use std::sync::Arc;

use ashlar_core::{Item, links};
use gpui::{
    Action, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, MouseButton,
    ParentElement, Render, ScrollStrategy, SharedString, Styled, UniformListScrollHandle, Window,
    actions, div, prelude::*, px, uniform_list,
};

use crate::field::{Changed, Field};
use crate::scrollbar::Scrollbar;
use crate::theme::Theme;

actions!(palette, [Up, Down, Run]);

const WIDTH: f32 = 560.0;
pub const ROW: f32 = 32.0;
pub const MAX_ROWS: usize = 12;

pub enum Choice {
    Command(Box<dyn Action>),
    Channel(Arc<str>),
    AllChannels,
}

impl Clone for Choice {
    fn clone(&self) -> Self {
        match self {
            Self::Command(action) => Self::Command(action.boxed_clone()),
            Self::Channel(slug) => Self::Channel(slug.clone()),
            Self::AllChannels => Self::AllChannels,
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
    /// The user can paste a link to a channel.
    links: bool,
    /// The query is a link to this channel.
    link: Option<Entry>,
    /// The positions of the entries that match the query, the best one first.
    found: Vec<usize>,
    field: Entity<Field>,
    selected: usize,
    scroll: UniformListScrollHandle,
    scrollbar: Scrollbar,
}

impl EventEmitter<Closed> for Palette {}

/// How well `text` matches; a smaller number is better. Each word of the
/// query must be in the text, in any order.
pub fn rank(text: &str, query: &str) -> Option<u8> {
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

/// The space around a panel. It covers the full window.
pub fn veil() -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        .flex()
        .justify_center()
        .items_start()
        .pt(px(96.0))
        .px_4()
}

/// A panel over the window.
pub fn board(id: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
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

fn channel(item: &Item) -> Option<Entry> {
    let slug = item.slug.clone()?;
    let title = item.title.clone().unwrap_or_else(|| slug.clone());
    Some(Entry::new(title, "Channel", Choice::Channel(slug)))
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
        let entries = commands.chain(channels.iter().filter_map(channel));
        let entries = entries.collect();
        let mut palette = Self::with("Type a command, a channel, or paste a link", entries, cx);
        palette.links = true;
        palette
    }

    /// Only the channels, for a filter.
    pub fn of_channels(channels: &[Item], cx: &mut Context<Self>) -> Self {
        let all = Entry::new("All channels", "", Choice::AllChannels);
        let entries = [all].into_iter();
        let entries = entries.chain(channels.iter().filter_map(channel));
        Self::with("Search only in this channel", entries.collect(), cx)
    }

    fn with(hint: &'static str, entries: Vec<Entry>, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| Field::new(hint, cx));
        cx.subscribe(&field, |this, _, _: &Changed, cx| {
            this.find(cx);
            cx.notify();
        })
        .detach();
        let mut palette = Self {
            entries,
            links: false,
            link: None,
            found: Vec::new(),
            field,
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            scrollbar: Scrollbar::default(),
        };
        palette.find(cx);
        palette
    }

    #[cfg(all(test, feature = "shots"))]
    pub fn field(&self) -> Entity<Field> {
        self.field.clone()
    }

    fn find(&mut self, cx: &App) {
        let text = self.field.read(cx).text().trim();
        let query = text.to_lowercase();
        let ranks = self.entries.iter().enumerate();
        let mut found: Vec<_> = ranks
            .filter_map(|(index, entry)| Some((rank(&entry.text, &query)?, index)))
            .collect();
        found.sort_unstable();
        self.found = found.into_iter().map(|(_, index)| index).collect();
        // Any word can be a slug, so only a full link counts here.
        let is_link = self.links && query.contains("are.na/");
        let slug = links::address(text).filter(|_| is_link);
        self.link = slug.map(|slug| {
            let name = slug.trim_start_matches("@user/");
            Entry::new(format!("Open {name}"), "Link", Choice::Channel(slug.into()))
        });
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
}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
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
        let panel = board("palette", &theme)
            .child(
                div()
                    .h(px(46.0))
                    .flex_none()
                    .px_4()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.line)
                    .text_size(px(15.0))
                    .child(self.field.clone()),
            )
            .child(if count > 0 { results } else { nothing });
        veil()
            .key_context("Palette")
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Run, _, cx| this.run(this.selected, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(Closed(None))),
            )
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

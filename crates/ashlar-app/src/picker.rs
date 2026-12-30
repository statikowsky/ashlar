//! The panel that selects a channel for a block: type a part of its name and
//! press Enter, or type a new name.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use ashlar_core::{Item, Visibility};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    ImageSource, IntoElement, MouseButton, ObjectFit, ParentElement, Render, RenderImage,
    ScrollStrategy, SharedString, Styled, UniformListScrollHandle, Window, actions, div, img,
    prelude::*, px, transparent_black, uniform_list,
};

use crate::field::{Changed, Field};
use crate::palette::{Down, MAX_ROWS, ROW, Run, Up, board, rank, veil};
use crate::scrollbar::Scrollbar;
use crate::theme::Theme;

actions!(picker, [Stay, Remove, NextVisibility, PreviousVisibility]);

/// Who can see a new channel. The first one is the start: a mistake in a
/// private channel shows to nobody.
const VISIBILITIES: [(Visibility, &str); 3] = [
    (Visibility::Private, "Private"),
    (Visibility::Closed, "Closed"),
    (Visibility::Public, "Public"),
];

pub const ENTER: &str = if cfg!(target_os = "macos") {
    "↵"
} else {
    "Enter"
};
const ALT_ENTER: &str = if cfg!(target_os = "macos") {
    "⌥↵"
} else {
    "Alt+Enter"
};
const SHIFT_ENTER: &str = if cfg!(target_os = "macos") {
    "⇧↵"
} else {
    "Shift+Enter"
};

/// The next one of [`VISIBILITIES`], or the previous one.
pub fn next_visibility(now: Visibility, step: isize) -> Visibility {
    let place = VISIBILITIES.iter().position(|(it, _)| *it == now);
    let next = (place.unwrap_or(0) as isize + step).rem_euclid(VISIBILITIES.len() as isize);
    VISIBILITIES[next as usize].0
}

type Choose = Rc<dyn Fn(Visibility, &mut App)>;

/// The buttons for who can see a channel.
pub fn visibilities(now: Visibility, theme: &Theme, choose: Choose) -> gpui::Div {
    let buttons = VISIBILITIES.map(|(visibility, name)| {
        let (on, choose) = (visibility == now, choose.clone());
        div()
            .id(name)
            .debug_selector(|| format!("see-{name}"))
            .flex()
            .items_center()
            .gap(px(6.0))
            .px_2()
            .border_1()
            .border_color(if on {
                theme.line_hover.into()
            } else {
                transparent_black()
            })
            .text_color(if on { theme.text } else { theme.text_muted })
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                choose(visibility, cx);
            })
            .child(
                div()
                    .flex_none()
                    .size(px(7.0))
                    .bg(theme.channel(visibility)),
            )
            .child(name)
    });
    div().flex_none().flex().gap_1().children(buttons)
}

/// A key, and what it does.
pub fn key(name: impl Into<SharedString>, text: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .gap(px(5.0))
        .child(div().text_color(theme.text).child(name.into()))
        .child(text)
}

#[derive(Clone)]
pub enum Choice {
    Channel(Item),
    New {
        title: String,
        visibility: Visibility,
    },
}

pub enum Picked {
    /// With `true`, the panel stays for the next channel.
    Choice(Choice, bool),
    /// The block goes out of this channel.
    Remove(Item),
    Nothing,
}

/// The channels of the user, as the browser knows them now.
#[derive(Default)]
pub struct Channels {
    pub all: Vec<Item>,
    /// The last ones that the user connected a block to.
    pub recent: Vec<u64>,
    /// The ones that have the block.
    pub there: HashSet<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Label(&'static str),
    /// The position in [`Channels::all`].
    Channel(usize),
    New,
}

pub struct Picker {
    title: SharedString,
    /// The small image of the block. The browser gives it in each frame.
    pub image: Option<Arc<RenderImage>>,
    channels: Channels,
    rows: Vec<Row>,
    selected: usize,
    visibility: Visibility,
    field: Entity<Field>,
    scroll: UniformListScrollHandle,
    scrollbar: Scrollbar,
}

impl EventEmitter<Picked> for Picker {}

/// The rows for the text in the field.
fn rows(channels: &Channels, text: &str) -> Vec<Row> {
    let query = text.trim().to_lowercase();
    let all = channels.all.iter().enumerate();
    if query.is_empty() {
        let place = |id: &u64| channels.all.iter().position(|channel| channel.id == *id);
        let recent: Vec<usize> = channels.recent.iter().filter_map(place).collect();
        let rest = all.map(|(index, _)| index);
        let rest = rest.filter(|index| !recent.contains(index));
        let rest = rest.map(Row::Channel).collect::<Vec<_>>();
        if recent.is_empty() {
            return rest;
        }
        let mut rows = vec![Row::Label("Last used")];
        rows.extend(recent.iter().copied().map(Row::Channel));
        if !rest.is_empty() {
            rows.push(Row::Label("All channels"));
            rows.extend(rest);
        }
        return rows;
    }
    let title = |channel: &Item| channel.title.as_deref().unwrap_or_default().to_lowercase();
    let same = |channel: &Item| title(channel) == query;
    let exists = channels.all.iter().any(same);
    let mut found: Vec<_> = all
        .filter_map(|(index, channel)| Some((rank(&title(channel), &query)?, index)))
        .collect();
    found.sort_unstable();
    let found = found.into_iter().map(|(_, index)| Row::Channel(index));
    found.chain((!exists).then_some(Row::New)).collect()
}

impl Picker {
    pub fn new(title: SharedString, channels: Channels, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| Field::new("Connect to a channel", cx));
        cx.subscribe(&field, |this, _, _: &Changed, cx| {
            this.find(cx);
            this.select_first(cx);
            cx.notify();
        })
        .detach();
        let mut picker = Self {
            title,
            image: None,
            channels,
            rows: Vec::new(),
            selected: 0,
            visibility: Visibility::Private,
            field,
            scroll: UniformListScrollHandle::new(),
            scrollbar: Scrollbar::default(),
        };
        picker.find(cx);
        picker.select_first(cx);
        picker
    }

    /// The data changed; the selected channel stays the same one.
    pub fn set_channels(&mut self, channels: Channels, cx: &mut Context<Self>) {
        let id = |this: &Self| match this.rows.get(this.selected) {
            Some(Row::Channel(index)) => Some(this.channels.all.get(*index)?.id),
            _ => None,
        };
        let (old, before) = (id(self), self.rows.get(self.selected).copied());
        self.channels = channels;
        self.find(cx);
        let place = self.rows.iter().position(|row| match (row, old) {
            (Row::Channel(index), Some(old)) => self.channels.all[*index].id == old,
            (row, _) => Some(*row) == before,
        });
        match place {
            Some(place) => self.selected = place,
            None => self.select_first(cx),
        }
        cx.notify();
    }

    /// Prepares the panel for the next channel.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.field.update(cx, |field, _| field.put(""));
        self.find(cx);
        self.select_first(cx);
        cx.notify();
    }

    #[cfg(all(test, feature = "shots"))]
    pub fn labels(&self) -> Vec<String> {
        let label = |row: &Row| match row {
            Row::Label(label) => format!("[{label}]"),
            Row::Channel(index) => {
                let channel = &self.channels.all[*index];
                let mark = match self.channels.there.contains(&channel.id) {
                    true => " ✓",
                    false => "",
                };
                format!("{}{mark}", channel.title.as_deref().unwrap_or_default())
            }
            Row::New => format!("+ {:?}", self.visibility),
        };
        self.rows.iter().map(label).collect()
    }

    fn find(&mut self, cx: &App) {
        self.rows = rows(&self.channels, self.field.read(cx).text());
    }

    /// Selects the best match. Without a text, that is the first channel that
    /// does not have the block.
    fn select_first(&mut self, cx: &App) {
        let typed = !self.field.read(cx).text().trim().is_empty();
        let has_block = |index: usize| {
            let channel = &self.channels.all[index];
            self.channels.there.contains(&channel.id)
        };
        let mut rows = self.rows.iter();
        let next = rows.position(|row| match row {
            Row::Label(_) => false,
            Row::Channel(index) => typed || !has_block(*index),
            Row::New => true,
        });
        let first = || {
            let is_label = |row: &Row| matches!(row, Row::Label(_));
            self.rows.iter().position(|row| !is_label(row))
        };
        self.selected = next.or_else(first).unwrap_or(0);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        let count = self.rows.len() as isize;
        for _ in 0..count {
            self.selected = (self.selected as isize + step).rem_euclid(count) as usize;
            if !matches!(self.rows[self.selected], Row::Label(_)) {
                break;
            }
        }
        // The title of the first group comes back with its first row.
        let show = if self.selected == 1 { 0 } else { self.selected };
        self.scroll.scroll_to_item(show, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn run(&mut self, row: usize, stay: bool, cx: &mut Context<Self>) {
        let choice = match self.rows.get(row) {
            Some(Row::Channel(index)) => Choice::Channel(self.channels.all[*index].clone()),
            Some(Row::New) => Choice::New {
                title: self.field.read(cx).text().trim().to_owned(),
                visibility: self.visibility,
            },
            _ => return,
        };
        cx.emit(Picked::Choice(choice, stay));
    }

    /// The selected channel, if it has the block.
    fn connected(&self) -> Option<&Item> {
        let Some(Row::Channel(index)) = self.rows.get(self.selected) else {
            return None;
        };
        let channel = self.channels.all.get(*index)?;
        self.channels.there.contains(&channel.id).then_some(channel)
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        if let Some(channel) = self.connected().cloned() {
            cx.emit(Picked::Remove(channel));
        }
    }

    fn makes_channel(&self) -> bool {
        self.rows.get(self.selected) == Some(&Row::New)
    }

    fn step_visibility(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.makes_channel() {
            self.visibility = next_visibility(self.visibility, step);
            cx.notify();
        }
    }

    fn visibilities(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let this = cx.weak_entity();
        let choose = move |visibility, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                this.visibility = visibility;
                cx.notify();
            });
        };
        visibilities(self.visibility, theme, Rc::new(choose))
    }

    fn row(&self, index: usize, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = *self.rows.get(index)?;
        let line = div().id(index).w_full().h(px(ROW)).px_4().flex().gap_3();
        if let Row::Label(label) = row {
            let label = div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(label);
            return Some(line.items_end().pb(px(5.0)).child(label).into_any_element());
        }
        let selected = index == self.selected;
        let line = line
            .items_center()
            .cursor_pointer()
            .when(selected, |line| line.bg(theme.selected))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.selected != index {
                    this.selected = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.run(index, event.modifiers().shift, cx);
            }));
        let name = |name: SharedString| div().flex_1().min_w_0().truncate().child(name);
        let line = match row {
            Row::Channel(place) => {
                let channel = self.channels.all.get(place)?;
                let there = self.channels.there.contains(&channel.id);
                let detail = match there {
                    true => "✓ Connected".into(),
                    false => channel.count.to_string(),
                };
                let title = channel.title.clone().unwrap_or_default();
                let remove = (there && selected).then(|| {
                    div()
                        .id("remove")
                        .debug_selector(|| "picker-remove".into())
                        .flex_none()
                        .underline()
                        .text_decoration_color(theme.line_hover)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.remove(cx);
                        }))
                        .child("Remove")
                });
                line.child(
                    div()
                        .flex_none()
                        .size(px(7.0))
                        .bg(theme.channel(channel.visibility)),
                )
                .child(name(title.into()))
                .children(remove)
                .child(div().flex_none().text_color(theme.text_muted).child(detail))
            }
            _ => {
                let title = self.field.read(cx).text().trim().to_owned();
                line.child(name(format!("New channel “{title}”").into()))
                    .child(self.visibilities(theme, cx))
            }
        };
        Some(line.into_any_element())
    }

    /// The block at the top of the panel.
    fn head(&self, theme: &Theme) -> impl IntoElement + use<> {
        let image = self.image.clone().map(|image| {
            img(ImageSource::Render(image))
                .flex_none()
                .size(px(34.0))
                .object_fit(ObjectFit::Contain)
        });
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .pt_3()
            .text_color(theme.text_muted)
            .children(image)
            .child(div().min_w_0().truncate().child(self.title.clone()))
    }

    /// The keys that work now.
    fn foot(&self, theme: &Theme) -> impl IntoElement + use<> {
        let key = |name, text| key(name, text, theme);
        let keys = if self.makes_channel() {
            vec![
                key(ENTER, "Create and connect"),
                key("Tab", "Who can see it"),
            ]
        } else if self.connected().is_some() {
            vec![key(ALT_ENTER, "Remove from this channel")]
        } else {
            vec![
                key(ENTER, "Connect"),
                key(SHIFT_ENTER, "Connect, and stay here"),
            ]
        };
        div()
            .flex()
            .gap_5()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme.line)
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .children(keys)
            .child(key("Esc", "Close"))
    }
}

impl Focusable for Picker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let count = self.rows.len();
        let list = uniform_list(
            "channels",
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
        let list = div()
            .relative()
            .h(px(count.min(MAX_ROWS) as f32 * ROW))
            .child(list.size_full())
            .child(scrollbar);
        let nothing = div()
            .px_4()
            .py_2()
            .text_color(theme.text_muted)
            .child("You have no channels. Type a name to make one.");
        let panel = board("picker", &theme)
            .debug_selector(|| "picker".into())
            .child(self.head(&theme))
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
            .child(if count > 0 { list } else { nothing })
            .child(self.foot(&theme));
        veil()
            .key_context("Palette Picker")
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Run, _, cx| this.run(this.selected, false, cx)))
            .on_action(cx.listener(|this, _: &Stay, _, cx| this.run(this.selected, true, cx)))
            .on_action(cx.listener(|this, _: &Remove, _, cx| this.remove(cx)))
            .on_action(cx.listener(|this, _: &NextVisibility, _, cx| this.step_visibility(1, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousVisibility, _, cx| this.step_visibility(-1, cx)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(Picked::Nothing)),
            )
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ashlar_core::Kind;

    fn channels(titles: &[&str], recent: &[u64]) -> Channels {
        let channel = |(id, title): (u64, &&str)| Item {
            id,
            kind: Kind::Channel,
            title: Some((*title).into()),
            text: None,
            thumb: None,
            slug: Some(format!("c{id}").into()),
            owner: None,
            count: 1,
            visibility: Visibility::Private,
            updated: None,
            author: None,
        };
        Channels {
            all: (0..).zip(titles).map(channel).collect(),
            recent: recent.into(),
            there: HashSet::new(),
        }
    }

    #[test]
    fn the_last_used_channels_are_first() {
        let list = channels(&["Stone", "Walls", "Posters"], &[2, 9, 0]);
        let wanted = [
            Row::Label("Last used"),
            Row::Channel(2),
            Row::Channel(0),
            Row::Label("All channels"),
            Row::Channel(1),
        ];
        assert_eq!(rows(&list, " "), wanted);
        // A list without groups needs no titles.
        let list = channels(&["Stone", "Walls"], &[]);
        assert_eq!(rows(&list, ""), [Row::Channel(0), Row::Channel(1)]);
        let list = channels(&["Stone"], &[0]);
        assert_eq!(rows(&list, "").len(), 2);
    }

    #[test]
    fn a_new_name_makes_a_channel() {
        let list = channels(&["Old Stone", "Stone", "Čaša"], &[0]);
        let wanted = [Row::Channel(1), Row::Channel(0)];
        assert_eq!(rows(&list, " stone "), wanted);
        assert_eq!(
            rows(&list, "sto"),
            [Row::Channel(1), Row::Channel(0), Row::New]
        );
        assert_eq!(rows(&list, "čaša"), [Row::Channel(2)]);
        assert_eq!(rows(&list, "seats"), [Row::New]);
    }
}

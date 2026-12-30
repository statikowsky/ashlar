//! The user's channels. A view of its own: gpui draws it again only when it
//! changes, so a scroll in the grid does not pay for it.

use std::ops::Range;
use std::sync::Arc;

use ashlar_core::news::{FEED, NOTICES};
use ashlar_core::page::{EXPLORE, Page};
use ashlar_core::{Account, ChannelOrder, Item, PER_PAGE, follow};
use gpui::{
    Context, EventEmitter, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point,
    Render, ScrollStrategy, SharedString, Styled, UniformListScrollHandle, Window, div, prelude::*,
    px, relative, uniform_list,
};

use crate::browser::{HEADER, OpenSettings};
use crate::scrollbar::Scrollbar;
use crate::settings::Mark;
use crate::theme::Theme;
use crate::tools::{self, icon};

pub const WIDTH: f32 = 248.0;
const ROW: f32 = 28.0;

pub struct OpenChannel(pub Arc<str>);

/// A right click on a channel.
pub struct ChannelMenu(pub Item, pub Point<Pixels>);

/// The user wants the feed, the notifications or "Explore".
pub struct OpenPage(pub &'static str);

/// The user looks at this page of the channels that they follow.
pub struct WantFollowed(pub u32);

/// The user opened or closed the group of the channels that they follow.
pub struct ShowFollowed(pub bool);

/// The height of the line with the account name.
const FOOTER: f32 = 42.0;

/// The channels that the user follows, below their own ones. Each page comes
/// only when its place is on the screen.
struct Followed {
    open: bool,
    /// Nothing before the first page.
    channels: Option<Vec<Option<Item>>>,
    /// The pages that the engine got a request for.
    asked: Vec<u32>,
    failed: bool,
}

impl Followed {
    /// The number of rows below the title.
    fn rows(&self) -> usize {
        match &self.channels {
            _ if !self.open => 0,
            // A line of text.
            None => 1,
            Some(channels) => channels.len().max(1),
        }
    }

    fn text(&self) -> &'static str {
        match self.channels {
            Some(_) => "You follow no channels",
            None if self.failed => "Not available now",
            None => "…",
        }
    }

    fn put(&mut self, page: u32, items: Vec<Item>, total: usize) {
        let channels = self.channels.get_or_insert_default();
        channels.resize(total, None);
        let start = (page as usize - 1) * PER_PAGE;
        for (place, item) in channels.iter_mut().skip(start).zip(items) {
            *place = Some(item);
        }
        self.failed = false;
    }
}

pub struct Sidebar {
    account: Account,
    /// The last changed one is first.
    channels: Option<Vec<Item>>,
    order: ChannelOrder,
    /// The positions of the channels, in the order on the screen.
    places: Vec<usize>,
    followed: Followed,
    /// The number of notifications that the user did not read.
    unread: u32,
    selected: Option<Arc<str>>,
    /// The state of the offline copy.
    sync: Mark,
    scroll: UniformListScrollHandle,
    scrollbar: Scrollbar,
}

impl EventEmitter<OpenChannel> for Sidebar {}
impl EventEmitter<ChannelMenu> for Sidebar {}
impl EventEmitter<OpenPage> for Sidebar {}
impl EventEmitter<WantFollowed> for Sidebar {}
impl EventEmitter<ShowFollowed> for Sidebar {}

impl Sidebar {
    pub fn new(account: Account, order: ChannelOrder, shows_followed: bool) -> Self {
        Self {
            account,
            channels: None,
            order,
            places: Vec::new(),
            followed: Followed {
                open: shows_followed,
                channels: None,
                asked: Vec::new(),
                failed: false,
            },
            unread: 0,
            selected: None,
            sync: Mark::default(),
            scroll: UniformListScrollHandle::new(),
            scrollbar: Scrollbar::default(),
        }
    }

    pub fn set_channels(&mut self, channels: Vec<Item>, cx: &mut Context<Self>) {
        // The check at each start usually finds the same list.
        if self.channels.as_ref() != Some(&channels) {
            self.channels = Some(channels);
            self.arrange(cx);
        }
    }

    pub fn set_order(&mut self, order: ChannelOrder, cx: &mut Context<Self>) {
        if self.order != order {
            self.order = order;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.arrange(cx);
        }
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        self.places = self.order.places(self.channels());
        cx.notify();
    }

    /// Changes the number of blocks in a channel.
    pub fn add(&mut self, channel: u64, by: i32, cx: &mut Context<Self>) {
        let mut channels = self.channels.iter_mut().flatten();
        if let Some(item) = channels.find(|item| item.id == channel) {
            item.count = item.count.saturating_add_signed(by);
            self.arrange(cx);
        }
    }

    /// Adds a new channel: it is the last changed one.
    pub fn put(&mut self, channel: Item, cx: &mut Context<Self>) {
        let channels = self.channels.get_or_insert_default();
        if channels.iter().all(|item| item.id != channel.id) {
            channels.insert(0, channel);
            self.arrange(cx);
        }
    }

    /// Shows the new state of a channel.
    pub fn revise(&mut self, new: &Item, cx: &mut Context<Self>) {
        let mut channels = self.channels.iter_mut().flatten();
        if let Some(item) = channels.find(|item| item.id == new.id) {
            // The number has the changes that the server does not know.
            let count = item.count;
            *item = new.clone();
            item.count = count;
            self.arrange(cx);
        }
    }

    pub fn remove(&mut self, channel: u64, cx: &mut Context<Self>) {
        if let Some(channels) = &mut self.channels {
            channels.retain(|item| item.id != channel);
            self.arrange(cx);
        }
    }

    pub fn channels(&self) -> &[Item] {
        self.channels.as_deref().unwrap_or_default()
    }

    pub fn unread(&self) -> u32 {
        self.unread
    }

    pub fn set_unread(&mut self, unread: u32, cx: &mut Context<Self>) {
        if self.unread != unread {
            self.unread = unread;
            cx.notify();
        }
    }

    /// A line above the channels, which opens a page of Are.na.
    fn page(
        &self,
        address: &'static str,
        shape: &'static str,
        name: &'static str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.selected.as_deref().is_some_and(|open| match address {
            // The search in all of Are.na is a part of it.
            EXPLORE => matches!(Page::of(open), Some(Page::Search(..))),
            _ => open == address,
        });
        let count = (address == NOTICES && self.unread > 0).then_some(self.unread);
        let bright = selected || count.is_some();
        let color = if bright { theme.text } else { theme.text_muted };
        let row = div()
            .id(address)
            .debug_selector(|| address.into())
            .size_full()
            .px_2()
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_pointer()
            .text_color(color)
            .when(selected, |row| row.bg(theme.selected))
            .hover(|style| style.text_color(theme.text))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenPage(address))))
            // The icon is in the place of the colors of the channels.
            .child(div().ml(px(-3.0)).child(icon(shape, 13.0, color)))
            .child(div().flex_1().child(name))
            .children(count.map(|count| {
                let number = div().text_size(px(11.0)).debug_selector(|| "unread".into());
                number.child(count.to_string())
            }));
        div().w_full().h(px(ROW)).px_2().child(row)
    }

    /// The channels that the user follows, as far as they are here.
    pub fn followed(&self) -> impl Iterator<Item = &Item> {
        self.followed.channels.iter().flatten().flatten()
    }

    pub fn put_followed(
        &mut self,
        page: u32,
        channels: Vec<Item>,
        total: usize,
        cx: &mut Context<Self>,
    ) {
        self.followed.put(page, channels, total);
        cx.notify();
    }

    pub fn followed_failed(&mut self, cx: &mut Context<Self>) {
        self.followed.failed = true;
        cx.notify();
    }

    /// Asks for the visible pages again.
    pub fn refresh_followed(&mut self, cx: &mut Context<Self>) {
        self.followed.asked.clear();
        cx.notify();
    }

    fn toggle_followed(&mut self, cx: &mut Context<Self>) {
        self.followed.open = !self.followed.open;
        cx.emit(ShowFollowed(self.followed.open));
        cx.notify();
    }

    pub fn account(&self) -> &Account {
        &self.account
    }

    pub fn set_sync(&mut self, sync: Mark, cx: &mut Context<Self>) {
        if self.sync != sync {
            self.sync = sync;
            cx.notify();
        }
    }

    pub fn select(&mut self, slug: Option<Arc<str>>, cx: &mut Context<Self>) {
        if self.selected != slug {
            self.selected = slug;
            cx.notify();
        }
    }

    /// The progress of the offline copy.
    fn line(&self, part: u8, theme: &Theme) -> impl IntoElement + use<> {
        let moves = self.sync.slug.is_some();
        let color = if moves { theme.text } else { theme.text_muted };
        div()
            .flex_none()
            .h(px(2.0))
            .mt_2()
            .mx_4()
            .bg(theme.line)
            .debug_selector(|| "progress".into())
            .child(
                div()
                    .h_full()
                    .w(relative(f32::from(part) / 100.0))
                    .bg(color),
            )
    }

    /// A row of the list: a channel of the user, the title of the second
    /// group, or a channel of that group.
    fn row(&mut self, row: usize, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let content = if let Some(place) = self.places.get(row) {
            let item = self.channels().get(*place).cloned();
            item.and_then(|item| self.channel(row, &item, true, theme, cx))
        } else if row == self.places.len() {
            Some(self.title(theme, cx).into_any_element())
        } else {
            let index = row - self.places.len() - 1;
            self.want(follow::page_at(index), cx);
            let channels = self.followed.channels.as_ref();
            match channels.and_then(|channels| channels.get(index)) {
                Some(item) => {
                    let item = item.clone();
                    item.and_then(|item| self.channel(index, &item, false, theme, cx))
                }
                None => {
                    let text = div().px_2().text_color(theme.text_muted);
                    Some(text.child(self.followed.text()).into_any_element())
                }
            }
        };
        // The list gives a row the width of its contents, if the row has none.
        let place = div().w_full().h(px(ROW)).px_2().children(content);
        place.into_any_element()
    }

    fn want(&mut self, page: u32, cx: &mut Context<Self>) {
        if !self.followed.asked.contains(&page) {
            self.followed.asked.push(page);
            cx.emit(WantFollowed(page));
        }
    }

    /// The title of the channels that the user follows.
    fn title(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shape = match self.followed.open {
            true => tools::OPENED,
            false => tools::CLOSED,
        };
        let count = self.followed.channels.as_ref().map(Vec::len);
        div()
            .id("followed")
            .debug_selector(|| "followed".into())
            .size_full()
            .px_2()
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .hover(|style| style.text_color(theme.text))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_followed(cx)))
            // The icon is in the place of the colors of the channels.
            .child(
                div()
                    .ml(px(-3.0))
                    .child(icon(shape, 12.0, theme.text_muted)),
            )
            .child(div().flex_1().child("Following"))
            .children(count.map(|count| div().child(count.to_string())))
    }

    fn channel(
        &self,
        index: usize,
        item: &Item,
        own: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let slug = item.slug.clone()?;
        let group = if own { "channel" } else { "followed" };
        let selected = self.selected.as_ref() == Some(&slug);
        let copies = self.sync.slug.as_ref() == Some(&slug);
        let title = SharedString::from(item.title.clone().unwrap_or_default());
        let channel = item.clone();
        let row = div()
            .id((group, index))
            .size_full()
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .text_color(if selected || copies {
                theme.text
            } else {
                theme.text_muted
            })
            .when(selected, |row| row.bg(theme.selected))
            .hover(|style| style.text_color(theme.text))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenChannel(slug.clone()))))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                    cx.emit(ChannelMenu(channel.clone(), event.position));
                }),
            )
            .debug_selector(|| format!("{group}-{index}"))
            .child(
                div()
                    .flex_none()
                    .size(px(7.0))
                    .bg(theme.channel(item.visibility)),
            )
            .child(div().flex_1().min_w_0().truncate().child(title))
            .when(copies, |row| {
                row.child(
                    div()
                        .flex_none()
                        .debug_selector(|| format!("copies-{index}"))
                        .child("↓"),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .when(own, |count| {
                        count.debug_selector(|| format!("count-{index}"))
                    })
                    .child(item.count.to_string()),
            );
        Some(row.into_any_element())
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let count = match self.channels {
            Some(_) => self.places.len() + 1 + self.followed.rows(),
            None => 0,
        };
        let empty = self.channels.as_ref().is_some_and(Vec::is_empty);
        let list = uniform_list(
            "channels",
            count,
            cx.processor(move |this, rows: Range<usize>, _, cx| {
                rows.map(|row| this.row(row, &theme, cx))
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
        div()
            .size_full()
            .flex()
            .flex_col()
            // The buttons of the browser are above the list.
            .pt(px(HEADER))
            .bg(theme.sidebar)
            .text_size(px(13.0))
            .child(self.page(FEED, tools::FEED, "Feed", &theme, cx))
            .child(self.page(EXPLORE, tools::EXPLORE, "Explore", &theme, cx))
            .child(self.page(NOTICES, tools::BELL, "Notifications", &theme, cx))
            .child(div().flex_none().h_2())
            .when(empty, |this| {
                this.child(
                    div()
                        .px_4()
                        .text_color(theme.text_muted)
                        .child("You have no channels"),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list.size_full())
                    .child(scrollbar),
            )
            .children(self.sync.part.map(|part| self.line(part, &theme)))
            .child(
                div()
                    .id("account")
                    .flex_none()
                    .h(px(FOOTER))
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_color(theme.text_muted)
                    .hover(|style| style.text_color(theme.text))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(self.account.name.clone())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.0))
                            .child(self.sync.status.clone()),
                    ),
            )
    }
}

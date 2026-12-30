//! The other channels of the open block, in its information. The first ones
//! come by themselves, and the others only while the user looks at the list.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use ashlar_core::api::Error;
use ashlar_core::{Also, ConnectionOrder, Item, block};
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, canvas, div, point,
    prelude::*, px,
};

use super::{GLIDE, Go, HEADER, PADDING, Viewer};
use crate::browser::moves;
use crate::look::{ease, mix};
use crate::theme::Theme;
use crate::tools::{self, Spot, icon, tip, tool};

/// The closed list has this many channels, and the rest is a number.
const SHORT: usize = 20;
const ROW: f32 = 26.0;
const TITLE: f32 = 34.0;
const END: f32 = 20.0;
/// The rows above and below the visible ones.
const SPARE: usize = 2;
/// The app keeps the lists of so many blocks.
const MAX_LISTS: usize = 200;

/// A page of the server.
type Request = (ConnectionOrder, u32);

/// The list of the open block, as the user sees it.
#[derive(Default)]
pub(super) struct Shelf {
    /// All channels are in the list, and not only the first ones.
    open: bool,
    /// The request that is on its way.
    asked: Option<Request>,
    /// Why the next channels are not here.
    error: Option<SharedString>,
    /// Where the rows start in the information. The parts above them can get
    /// another height.
    top: Rc<Cell<f32>>,
    /// The list moves to its start.
    slide: Option<(f32, f32, Instant)>,
    button: Spot,
}

impl Viewer {
    /// Another block is open: its list is closed.
    pub(super) fn change_list(&mut self) {
        self.shelf = Shelf::default();
        let here = self.scene.slug.clone();
        if let Some(list) = self.id.and_then(|id| self.also.get_mut(&id)) {
            list.set_here(here);
            list.stop();
        }
    }

    fn others(&self) -> Option<&Also> {
        self.also.get(&self.id()?)
    }

    /// The order of the open list, and the ones that the user can select.
    pub fn channel_orders(&self) -> Option<(ConnectionOrder, Vec<ConnectionOrder>)> {
        let list = self.others().filter(|_| self.shelf.open)?;
        Some((list.order(), list.orders().collect()))
    }

    pub fn order_channels(&mut self, order: ConnectionOrder, cx: &mut Context<Self>) {
        let Some(list) = self.id().and_then(|id| self.also.get_mut(&id)) else {
            return;
        };
        let old = list.shown();
        list.select(order);
        self.shelf.error = None;
        if list.shown() != old {
            self.go_to_list(false);
        }
        cx.notify();
    }

    /// Takes a page of the channels that have a block.
    pub(super) fn take_channels(
        &mut self,
        block: u64,
        request: Request,
        channels: Vec<Item>,
        total: usize,
    ) {
        let is_here = self.id == Some(block);
        if is_here && self.shelf.asked == Some(request) {
            self.shelf.asked = None;
        }
        let mut is_sorted = false;
        if let Some(list) = self.also.get_mut(&block) {
            let old = list.shown();
            if !list.add(request.0, request.1, channels, total) {
                return;
            }
            is_sorted = list.shown() != old;
        } else if request == (ConnectionOrder::Newest, 1) {
            if self.also.len() >= MAX_LISTS {
                let open = self.id;
                self.also.retain(|id, _| Some(*id) == open);
            }
            let mut list = Also::new(channels, total);
            list.set_here(self.scene.slug.clone().filter(|_| is_here));
            self.also.insert(block, list);
        }
        // The answer can be from before a change of the user.
        if let Some(list) = self.also.get_mut(&block) {
            let changed = self.changed.iter().filter(|(id, ..)| *id == block);
            changed.for_each(|(_, channel, there)| list.correct(channel, *there));
        }
        if is_here && is_sorted {
            self.go_to_list(false);
        }
    }

    pub(super) fn miss_channels(&mut self, block: u64, request: Request, error: &Error) {
        // Without the first page, there is no list. The next visit to the
        // block asks again.
        if self.id == Some(block) && self.shelf.asked == Some(request) {
            self.shelf.asked = None;
            self.shelf.error = Some(error.to_string().into());
        }
    }

    /// Asks for the channels that the user will see next. This is in each
    /// frame. A closed list needs a request only when its first channels are
    /// not here.
    pub(super) fn ask_channels(&mut self) {
        let shelf = &self.shelf;
        let Some(id) = self.id().filter(|_| shelf.error.is_none()) else {
            return;
        };
        let Some(list) = self.also.get(&id) else {
            return;
        };
        let end = match shelf.open {
            true => self.rows(list.len()).end,
            false => 0,
        };
        let next = list.next(end);
        if let Some((order, page)) = next.filter(|_| next != shelf.asked) {
            self.shelf.asked = next;
            self.engine.find_channels(id, order, page);
        }
    }

    /// Moves the list to its start. True while it is not there.
    pub(super) fn slide_list(&mut self, now: Instant) -> bool {
        if let Some((from, to, start)) = self.shelf.slide {
            let time = (now - start).as_secs_f32() / GLIDE.as_secs_f32();
            let place = mix(from, to, ease(time.min(1.0)));
            self.details.set_offset(point(px(0.0), px(-place)));
            self.shelf.slide = self.shelf.slide.filter(|_| time < 1.0);
        }
        self.shelf.slide.is_some()
    }

    /// The user moves the list.
    pub(super) fn stop_list(&mut self) {
        self.shelf.slide = None;
    }

    /// The number of rows, and the height of all of them.
    fn space(&self, list: &Also) -> (usize, f32) {
        let count = match self.shelf.open {
            true => list.len(),
            false => list.len().min(SHORT),
        };
        let more = usize::from(count < list.len());
        (count, (count + more) as f32 * ROW + END)
    }

    /// The largest place that the information can scroll to.
    fn last_place(&self) -> f32 {
        let height = self.others().map_or(0.0, |list| self.space(list).1);
        let screen = self.details.bounds().size.height.as_f32();
        (self.shelf.top.get() + height - screen).max(0.0)
    }

    /// The handle can have a place after the end until the next frame.
    fn scrolled(&self) -> f32 {
        let place = -self.details.offset().y.as_f32();
        place.clamp(0.0, self.last_place())
    }

    /// The first channel comes directly below the title.
    fn go_to_list(&mut self, smooth: bool) {
        let start = self.shelf.top.get() - self.title_height();
        let (from, to) = (self.scrolled(), start.min(self.last_place()));
        self.shelf.slide = smooth.then(|| (from, to, Instant::now()));
        if !smooth {
            self.details.set_offset(point(px(0.0), px(-to)));
        }
    }

    fn open_list(&mut self, cx: &mut Context<Self>) {
        self.shelf.open = true;
        self.go_to_list(moves(cx));
        cx.notify();
    }

    fn close_list(&mut self, cx: &mut Context<Self>) {
        (self.shelf.open, self.shelf.slide) = (false, None);
        if let Some(list) = self.id().and_then(|id| self.also.get_mut(&id)) {
            list.stop();
        }
        self.details.set_offset(Default::default());
        cx.notify();
    }

    /// The visible rows of `count`.
    fn rows(&self, count: usize) -> Range<usize> {
        let top = self.scrolled() - self.shelf.top.get();
        let row = |place: f32| (place / ROW).max(0.0) as usize;
        let end = row(top + self.size.1 - HEADER) + 1 + SPARE;
        row(top).saturating_sub(SPARE).min(count)..end.min(count)
    }

    // The parts of the screen.

    /// The title and the rows.
    pub(super) fn list(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<[AnyElement; 2]> {
        let list = self.others().filter(|list| !list.is_empty())?;
        let title = self.list_title(list, theme, cx);
        Some([title, self.list_rows(list, theme, cx)])
    }

    /// The title stays at the top while the user goes through a long list.
    pub(super) fn fixed_title(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let list = self.others().filter(|_| self.shelf.open)?;
        let start = self.shelf.top.get() - self.title_height();
        (self.scrolled() > start).then(|| {
            div()
                .id("fixed-title")
                .block_mouse_except_scroll()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bg(theme.sidebar)
                .child(self.list_title(list, theme, cx))
        })
    }

    fn title_height(&self) -> f32 {
        let note = self.shelf.open && self.shelf.error.is_some();
        TITLE + if note { ROW } else { 0.0 }
    }

    fn list_title(&self, list: &Also, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (muted, text) = (theme.text_muted, theme.text);
        let line = div()
            .h(px(TITLE))
            .pl(px(PADDING))
            // The icon is in line with the numbers of the blocks.
            .pr(px(PADDING - 6.0))
            .flex()
            .items_center()
            .justify_between()
            .text_color(muted);
        if !self.shelf.open {
            return line.child("Also in").into_any_element();
        }
        let count = list.len();
        let name = match list.progress() {
            Some(here) if self.shelf.error.is_none() => format!("Getting {here} of {count}…"),
            _ => format!("Also in {count} channels"),
        };
        let close = div()
            .id("also-close")
            .debug_selector(|| "also-close".into())
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .hover(move |style| style.text_color(text))
            .on_click(cx.listener(|this, _, _, cx| this.close_list(cx)))
            .child(div().ml(px(-3.0)).child(icon(tools::OPENED, 12.0, muted)))
            .child(name);
        let order = tool("also-order", tools::ORDER, false, theme)
            .tooltip(tip("Order of the channels"))
            .child(self.shelf.button.mark())
            .on_click(cx.listener(|this, _, _, cx| {
                cx.emit(Go::Order(this.shelf.button.get()));
            }));
        let note = self.shelf.error.clone().map(|error| {
            div()
                .id("also-again")
                .debug_selector(|| "also-again".into())
                .h(px(ROW))
                .px(px(PADDING))
                .flex()
                .gap_2()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.shelf.error = None;
                    cx.notify();
                }))
                .child(div().min_w_0().truncate().text_color(muted).child(error))
                .child(div().flex_none().underline().child("Try again"))
        });
        div()
            .child(line.child(close).child(order))
            .children(note)
            .into_any_element()
    }

    fn list_rows(&self, list: &Also, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (count, height) = self.space(list);
        let more = list.len() - count;
        let visible = self.rows(count);
        let start = visible.start as f32 * ROW;
        let rows = visible.map(|row| match list.get(row) {
            Some(channel) => self.channel_row(row, channel, list.shown(), theme, cx),
            None => empty_row(row, theme),
        });
        let rows: Vec<_> = rows.collect();
        let more = (more > 0).then(|| {
            div()
                .id("also-more")
                .debug_selector(|| "also-more".into())
                .absolute()
                .top(px(count as f32 * ROW))
                .left(px(PADDING))
                .h(px(ROW))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_color(theme.text_muted)
                .underline()
                .text_decoration_color(theme.line_hover)
                .hover(|style| style.text_color(theme.text))
                .on_click(cx.listener(|this, _, _, cx| this.open_list(cx)))
                .child(format!("and {more} more"))
        });
        div()
            .relative()
            .h(px(height))
            .child(self.mark_top())
            .child(
                div()
                    .absolute()
                    .top(px(start))
                    .left(px(PADDING))
                    .right(px(PADDING))
                    .children(rows),
            )
            .children(more)
            .into_any_element()
    }

    /// Keeps the place of the rows. The next frame is correct after a change
    /// above them.
    fn mark_top(&self) -> impl IntoElement + use<> {
        let (top, details) = (self.shelf.top.clone(), self.details.clone());
        let mark = canvas(
            move |bounds, window, _| {
                let place = bounds.top() - details.bounds().top() - details.offset().y;
                let place = place.as_f32();
                if (top.replace(place) - place).abs() > 0.5 {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, (), _, _| (),
        );
        mark.absolute().top_0().size_0()
    }

    fn channel_row(
        &self,
        row: usize,
        channel: &Item,
        order: ConnectionOrder,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slug = channel.slug.clone();
        // The number says why the channel is at this place.
        let value = self.shelf.open.then(|| match order {
            ConnectionOrder::Changed => {
                let day = channel.updated.as_deref().and_then(block::day);
                day.unwrap_or_default()
            }
            _ => channel.count.to_string(),
        });
        let muted = theme.text_muted;
        let title = channel.title.clone().unwrap_or_default();
        div()
            .id(("also", row))
            .debug_selector(move || format!("also-{row}"))
            .h(px(ROW))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .hover(move |style| style.text_color(muted))
            .on_click(cx.listener(move |_, _, _, cx| {
                if let Some(slug) = slug.clone() {
                    cx.emit(Go::Channel(slug));
                }
            }))
            .child(
                div()
                    .size(px(7.0))
                    .flex_none()
                    .bg(theme.channel(channel.visibility)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(title)),
            )
            .children(value.map(|value| {
                div()
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(value)
            }))
            .into_any_element()
    }
}

/// A channel that is on its way.
fn empty_row(row: usize, theme: &Theme) -> AnyElement {
    let width = 60.0 + (row * 37 % 90) as f32;
    div()
        .h(px(ROW))
        .flex()
        .items_center()
        .gap_2()
        .child(div().size(px(7.0)).flex_none().bg(theme.selected))
        .child(div().h(px(9.0)).w(px(width)).bg(theme.selected))
        .into_any_element()
}

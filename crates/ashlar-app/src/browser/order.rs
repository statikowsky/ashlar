//! The user gives the blocks of a channel another order: with the menu, or by
//! moving a block in the grid.

use std::sync::Arc;
use std::time::Instant;

use ashlar_core::{BlockOrder, Item, Key, Where};
use gpui::prelude::*;
use gpui::{
    App, Context, DragMoveEvent, Entity, IntoElement, Pixels, Point, Render, RenderImage, Window,
    div, px,
};

use super::{Browser, MARGIN, MoveToBottom, MoveToTop, SignInPanel};
use crate::cell::{self, Sides};
use crate::theme::Theme;
use crate::zoom::GAP;

/// The side of the block at the mouse.
const SIDE: f32 = 120.0;
/// The space between the mouse and this block.
const BESIDE: f32 = 12.0;
/// A block near the top or the bottom of the grid scrolls it.
const EDGE: f32 = 72.0;
/// The highest speed of this scroll, in points per second.
const SPEED: f32 = 1800.0;

/// The block that the user moves with the mouse.
pub(super) struct Carried {
    pub(super) key: Key,
    /// Where it goes: the item after the gap, the row and the column.
    gap: Option<(usize, usize, usize)>,
    /// The last step of the scroll.
    time: Instant,
}

/// The same block at the mouse.
pub(super) struct Card {
    item: Arc<Item>,
    image: Option<Arc<RenderImage>>,
    /// The place of the mouse in the cell of the grid.
    at: Point<Pixels>,
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let sides = Sides {
            cell: SIDE,
            text: SIDE,
        };
        // GPUI puts the cell below the mouse, but this one is smaller.
        div()
            .pl(self.at.x + px(BESIDE))
            .pt(self.at.y + px(BESIDE))
            .opacity(0.85)
            .child(cell::square(&self.item, self.image.clone(), sides, &theme).bg(theme.background))
    }
}

impl Card {
    pub(super) fn new(
        item: Arc<Item>,
        image: Option<Arc<RenderImage>>,
        at: Point<Pixels>,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|_| Self { item, image, at })
    }
}

impl Browser {
    /// The grid shows a channel of the user in its own order.
    pub(super) fn can_order(&self, cx: &App) -> bool {
        self.search.is_none()
            && !self.settings_open
            && self.sign_in == SignInPanel::Closed
            && self.block_order() == BlockOrder::Channel
            && self.own_channel(cx).is_some()
    }

    pub(super) fn move_to_top(
        &mut self,
        _: &MoveToTop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to_end(Where::Top, window, cx);
    }

    pub(super) fn move_to_bottom(
        &mut self,
        _: &MoveToBottom,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to_end(Where::Bottom, window, cx);
    }

    /// Moves the item of the menu, or the one that the keys mean.
    fn move_to_end(&mut self, to: Where, window: &mut Window, cx: &mut Context<Self>) {
        let of_menu = self.take_menu_item();
        cx.notify();
        if !self.can_order(cx) {
            return self.tell(
                "You can move blocks only in your own channels, in the order of the channel",
                cx,
            );
        }
        if self.acts_on_many(of_menu.as_ref(), cx) {
            return self.move_selected(&to, cx);
        }
        let mouse = Some(window.mouse_position());
        let item = of_menu.or_else(|| self.item_to_remove(mouse, cx).map(|(item, _)| item));
        match item {
            Some(item) => self.place(&item, to, cx),
            None => self.tell("Put the mouse on a block first", cx),
        }
    }

    /// Puts an item to another place, if that is another one.
    fn place(&mut self, item: &Arc<Item>, to: Where, cx: &mut Context<Self>) {
        let (key, count) = (item.key(), self.channel.len());
        let (Some(slug), Some(index)) = (self.slug.clone(), self.channel.find(key)) else {
            return;
        };
        let from = self.channel.gap(index, key);
        let stays = match &to {
            Where::Top => index == 0,
            Where::Bottom => index + 1 == count,
            Where::Below { above, all } => {
                if above.is_empty() && !all {
                    return self.tell("The blocks at this place are not here now", cx);
                }
                from == to
            }
        };
        if let Some(channel) = self.own(&slug, cx).cloned().filter(|_| !stays) {
            self.shift(item.clone(), channel, (from, to), cx);
        }
    }

    /// The mouse moves with a block.
    pub(super) fn carry(
        &mut self,
        event: &DragMoveEvent<Arc<Item>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.drag(cx).key();
        self.menu = None;
        self.carry_out(event.event.position, window);
        let orders = self.can_order(cx);
        let gap = self.gap_at(event.event.position).filter(|_| orders);
        let time = self.carried.take().map(|carried| carried.time);
        self.carried = Some(Carried {
            key,
            gap,
            time: time.unwrap_or_else(Instant::now),
        });
        cx.notify();
    }

    /// The gap between two blocks that is next to this point of the window.
    fn gap_at(&self, at: Point<Pixels>) -> Option<(usize, usize, usize)> {
        let x = at.x.as_f32() - self.sidebar_width() - MARGIN;
        let y = at.y.as_f32() - self.above();
        let count = self.channel.len();
        if x < -MARGIN || y < 0.0 || count == 0 {
            return None;
        }
        let rows = self.grid.rows(count);
        let row = ((y + self.scroll_top()) / self.row_height()) as usize;
        let row = row.min(rows - 1);
        let column = ((x + GAP / 2.0) / (self.grid.cell + GAP)).round() as usize;
        let column = column.min(self.grid.columns);
        let index = row * self.grid.columns + column;
        let column = column - index.saturating_sub(count);
        Some((index.min(count), row, column))
    }

    /// The user lets a block go.
    pub(super) fn put_down(&mut self, item: &Arc<Item>, cx: &mut Context<Self>) {
        cx.notify();
        let carried = self.carried.take();
        let gap = carried.and_then(|carried| carried.gap);
        if let Some((index, ..)) = gap.filter(|_| self.can_order(cx)) {
            let to = self.channel.gap(index, item.key());
            self.place(item, to, cx);
        }
    }

    /// Scrolls while the block is near the top or the bottom of the grid.
    pub(super) fn scroll_with_block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let orders = self.can_order(cx);
        let Some(carried) = &mut self.carried else {
            return;
        };
        // The user let it go at another place, or pressed Esc.
        if !cx.has_active_drag() {
            self.carried = None;
            return;
        }
        let time = std::mem::replace(&mut carried.time, Instant::now());
        // The first step after a rest must not be a jump.
        let time = time.elapsed().as_secs_f32().min(0.05);
        let mouse = window.mouse_position();
        let y = mouse.y.as_f32() - self.above();
        let below = y - (self.space.height - EDGE);
        let part = if y < EDGE { y - EDGE } else { below.max(0.0) };
        let part = (part / EDGE).clamp(-1.0, 1.0);
        let old = self.scroll_top();
        let top = (old + part * SPEED * time).clamp(0.0, self.max_scroll_top());
        if orders && part != 0.0 && self.gap_at(mouse).is_some() {
            if top != old {
                self.set_scroll_top(top);
                let gap = self.gap_at(mouse);
                self.carried.as_mut().expect("it is there").gap = gap;
            }
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
    }

    /// The line at the place where the block goes.
    pub(super) fn gap_line(&self, theme: &Theme) -> Option<impl IntoElement + use<>> {
        let (_, row, column) = self.carried.as_ref()?.gap?;
        let left = MARGIN + column as f32 * (self.grid.cell + GAP) - GAP / 2.0 - 1.0;
        let top = row as f32 * self.row_height() - self.scroll_top();
        Some(
            div()
                .debug_selector(|| "gap".into())
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(2.0))
                .h(px(self.grid.cell))
                .bg(theme.text),
        )
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use crate::browser::menu::Act;
    use ashlar_core::{Event, Kind, Refusal};
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point};

    const UNDO: &str = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };

    /// A channel of the user with these blocks.
    fn own_grid(
        count: usize,
        cx: &mut TestAppContext,
    ) -> (Entity<Browser>, &mut VisualTestContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("c3", cx);
        let kinds = vec![Kind::Text; count];
        fill_kinds(&browser, &kinds, count, 1, cx);
        (browser, cx)
    }

    /// The numbers of the first blocks, without the 100.
    fn ids(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Vec<u64> {
        browser.read_with(cx, |b, _| {
            let items = (0..b.channel.len().min(6)).filter_map(|index| b.channel.item(index));
            items.map(|item| item.id - 100).collect()
        })
    }

    fn drag(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
        let (left, none) = (MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(from, None, none);
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(from + point(px(9.0), px(0.0)), left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_move(to, left, none);
    }

    fn drop_at(to: Point<Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    }

    fn answer(
        browser: &Entity<Browser>,
        number: u64,
        back: bool,
        result: Result<(), Refusal>,
        cx: &mut VisualTestContext,
    ) {
        let event = Event::Shifted {
            number,
            back,
            result,
        };
        give(browser, event, cx);
    }

    fn note(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> (String, Option<Act>) {
        browser.read_with(cx, |b, _| {
            let note = b.note.as_ref().expect("a note");
            (note.text(), note.act)
        })
    }

    #[gpui::test]
    fn a_block_moves_with_the_mouse(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(6, cx);
        let count =
            |cx: &mut VisualTestContext| browser.read_with(cx, |b, cx| b.my_channels(cx)[3].count);
        let old = count(cx);
        let bounds = |name, cx: &mut VisualTestContext| cx.debug_bounds(name).expect(name);
        let from = bounds("block-0", cx).center();
        // The right part of the third block: the gap after it.
        let third = bounds("block-2", cx);
        let to = point(third.right() - px(20.0), third.center().y);
        drag(from, to, cx);
        let gap = bounds("gap", cx);
        assert!(gap.left() > third.right() && gap.left() < third.right() + px(GAP));
        assert_eq!(ids(&browser, cx), [0, 1, 2, 3, 4, 5]);
        drop_at(to, cx);
        assert!(cx.debug_bounds("gap").is_none());
        assert_eq!(ids(&browser, cx), [1, 2, 0, 3, 4, 5]);
        // The click does not open the block.
        assert!(!browser.read_with(cx, |b, cx| b.block_is_open(cx)));
        assert_eq!(note(&browser, cx), ("Moved".into(), Some(Act::Undo)));
        answer(&browser, 1, false, Ok(()), cx);
        assert_eq!(ids(&browser, cx), [1, 2, 0, 3, 4, 5]);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(ids(&browser, cx), [0, 1, 2, 3, 4, 5]);
        answer(&browser, 1, true, Ok(()), cx);
        assert_eq!(ids(&browser, cx), [0, 1, 2, 3, 4, 5]);
        assert_eq!(count(cx), old);

        // Next to its own place, or out of the grid: nothing changes.
        let own = bounds("block-1", cx);
        let out = point(px(100.0), px(300.0));
        for to in [own.origin + point(px(3.0), px(60.0)), out] {
            drag(bounds("block-1", cx).center(), to, cx);
            drop_at(to, cx);
            assert_eq!(ids(&browser, cx), [0, 1, 2, 3, 4, 5]);
        }
        // Esc stops it.
        drag(from, to, cx);
        cx.simulate_keystrokes("escape");
        drop_at(to, cx);
        assert_eq!(ids(&browser, cx), [0, 1, 2, 3, 4, 5]);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c3"));
        // The end of the last row.
        let last = bounds("block-5", cx);
        let to = point(last.right() + px(200.0), last.center().y);
        drag(from, to, cx);
        drop_at(to, cx);
        assert_eq!(ids(&browser, cx), [1, 2, 3, 4, 5, 0]);
        // Are.na refuses it: the block goes back.
        answer(&browser, 2, false, Err(Refusal::NoConnection), cx);
        assert_eq!(ids(&browser, cx), [0, 1, 2, 3, 4, 5]);
        let wanted = "Not moved in Channel 3: no connection to Are.na".to_owned();
        assert_eq!(note(&browser, cx), (wanted, Some(Act::TryAgain)));
        press("act", cx);
        assert_eq!(ids(&browser, cx), [1, 2, 3, 4, 5, 0]);
    }

    #[gpui::test]
    fn the_menu_moves_a_block_to_the_ends(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(6, cx);
        let menu = |name, cx: &mut VisualTestContext| {
            let at = cx.debug_bounds(name).expect(name).center();
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
            cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
            let there = |line, cx: &mut VisualTestContext| cx.debug_bounds(line).is_some();
            (there("move-top", cx), there("move-bottom", cx))
        };
        assert_eq!(menu("block-0", cx), (false, true));
        cx.simulate_keystrokes("escape");
        assert_eq!(menu("block-3", cx), (true, true));
        press("move-top", cx);
        assert_eq!(ids(&browser, cx), [3, 0, 1, 2, 4, 5]);
        menu("block-0", cx);
        press("move-bottom", cx);
        assert_eq!(ids(&browser, cx), [0, 1, 2, 4, 5, 3]);
        // Each step goes back by itself.
        cx.simulate_keystrokes(UNDO);
        assert_eq!(ids(&browser, cx), [3, 0, 1, 2, 4, 5]);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(ids(&browser, cx), [0, 1, 2, 3, 4, 5]);
        // With another order, the place has no meaning.
        press("tool-blocks", cx);
        press("blocks-newest", cx);
        fill_kinds(&browser, &[Kind::Text; 6], 6, 1, cx);
        assert_eq!(menu("block-3", cx), (false, false));
        cx.simulate_keystrokes("escape");
        let at = |name, cx: &mut VisualTestContext| cx.debug_bounds(name).unwrap().center();
        let (from, to) = (at("block-0", cx), at("block-3", cx));
        drag(from, to, cx);
        assert!(cx.debug_bounds("gap").is_none());
        drop_at(to, cx);
        assert_eq!(ids(&browser, cx), [0, 1, 2, 3, 4, 5]);
    }

    #[gpui::test]
    fn a_block_at_the_edge_scrolls_the_grid(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(50, cx);
        let top = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.scroll_top());
        let from = cx.debug_bounds("block-0").unwrap().center();
        let to = point(px(700.0), px(836.0));
        drag(from, to, cx);
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            browser.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        }
        assert!(top(cx) > 40.0, "{}", top(cx));
        drop_at(to, cx);
        let rest = top(cx);
        browser.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(top(cx), rest);
        assert_ne!(ids(&browser, cx)[0], 0);
    }
}

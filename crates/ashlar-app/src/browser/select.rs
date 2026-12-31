//! The user selects many blocks, and then connects, removes or moves all of
//! them in one step.
//!
//! Each block is its own request, and the server permits only some of them in
//! a minute. Thus the changes wait here, and not in the engine: the screen
//! shows them at once, and "Stop" or an undo takes the ones back that did not
//! go to the server.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use ashlar_core::{Item, Key, Refusal, Where};
use gpui::prelude::*;
use gpui::{App, Context, MouseButton, MouseDownEvent, SharedString, Window, actions, div, px};

use super::connect::Made;
use super::{
    Browser, Connect, HEADER, MARGIN, MoveToBottom, MoveToTop, Quit, RemoveBlock, SignInPanel,
    button, control,
};
use crate::look::Rect;
use crate::picker::Choice;
use crate::settings::{plural, short};
use crate::theme::Theme;
use crate::tools::{self, icon, key_for, tip};

actions!(select, [SelectBlock, SelectAll]);

/// The number of changes that are on their way at the same time.
const AT_ONCE: usize = 2;
/// The time between two looks at the limit of the server.
const LOOK: Duration = Duration::from_secs(1);
const WARNING: Duration = Duration::from_secs(8);
/// The side of the box at a block.
const BOX: f32 = 20.0;

#[derive(Default)]
pub(super) struct Selection {
    pub(super) keys: HashSet<Key>,
    /// The start of a range.
    last: Option<Key>,
}

/// A change in the queue: its number, and if the item is there after it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Job {
    number: u64,
    there: bool,
    /// The place in the order of the changes.
    turn: u64,
}

/// The changes of many blocks that the server does not have now.
#[derive(Default)]
pub(super) struct Batch {
    queue: VecDeque<Job>,
    /// These wait for their answer.
    flight: Vec<Job>,
    turns: u64,
    /// The blocks for a new channel, which comes with the answer to the change
    /// with this number.
    later: HashMap<u64, Vec<Arc<Item>>>,
    /// The blocks that were in the channel before.
    were_there: usize,
    /// The limit of the server is reached, for this number of seconds.
    waits: Option<u64>,
    looks: u64,
    /// The user knows that these changes are lost at the end of the app.
    warned: bool,
    /// The user knows that a new version waits for these changes.
    restarts: bool,
}

impl Batch {
    /// The number of changes that the server does not have.
    fn left(&self) -> usize {
        self.queue.len() + self.flight.len() + self.later.values().map(Vec::len).sum::<usize>()
    }

    /// The answer to a change is here. Nothing if it is not one of these.
    pub(super) fn land(&mut self, number: u64) -> Option<Job> {
        let place = self.flight.iter().position(|job| job.number == number)?;
        Some(self.flight.remove(place))
    }

    /// The change goes to the server again, at its old place in the order: the
    /// blocks must not change places in the channel.
    pub(super) fn put_back(&mut self, job: Job) {
        let place = self.queue.partition_point(|other| other.turn < job.turn);
        self.queue.insert(place, job);
    }

    pub(super) fn was_there(&mut self) {
        self.were_there += 1;
    }

    pub(super) fn forget_later(&mut self) {
        self.later.clear();
    }
}

impl Browser {
    // The selection.

    pub(super) fn is_selecting(&self) -> bool {
        !self.selection.keys.is_empty()
    }

    pub(super) fn is_selected(&self, key: Key) -> bool {
        self.selection.keys.contains(&key)
    }

    pub(super) fn select_nothing(&mut self, cx: &mut Context<Self>) {
        self.selection = Selection::default();
        cx.notify();
    }

    /// Selects a block, or takes it out of the selection. With `range`, also
    /// the ones between it and the last one.
    pub(super) fn select(&mut self, index: usize, range: bool, cx: &mut Context<Self>) {
        let Some(item) = self.list().item(index).cloned() else {
            return;
        };
        if self.can_connect(&item).is_none() {
            return;
        }
        let key = item.key();
        cx.notify();
        let last = self.selection.last.filter(|_| range);
        if let Some(start) = last.and_then(|last| self.list().find(last)) {
            for index in start.min(index)..=start.max(index) {
                let item = self.list().item(index);
                let item = item.and_then(|item| self.can_connect(item));
                self.selection.keys.extend(item.map(|item| item.key()));
            }
        } else if !self.selection.keys.remove(&key) {
            self.selection.keys.insert(key);
        }
        self.selection.last = Some(key);
    }

    /// Selects the block of the menu or the one below the mouse.
    pub(super) fn select_block(
        &mut self,
        _: &SelectBlock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.block_is_open(cx) || self.settings_open {
            return;
        }
        let index = match self.take_menu_item() {
            Some(item) => self.list().find(item.key()),
            None => self.target(Some(window.mouse_position()), cx),
        };
        cx.notify();
        match index {
            Some(index) => self.select(index, false, cx),
            None => self.tell("Put the mouse on a block first", cx),
        }
    }

    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if self.block_is_open(cx) || self.settings_open || self.sidebar.is_none() {
            return;
        }
        let list = self.list();
        let items = (0..list.len()).map(|index| list.item(index));
        let is_here = items.clone().all(|item| item.is_some());
        let keys = items.flatten().filter_map(|item| self.can_connect(item));
        self.selection.keys = keys.map(|item| item.key()).collect();
        self.selection.last = None;
        if !is_here && self.is_selecting() {
            let text = "Only the blocks that are on this computer are selected. Scroll for more.";
            self.tell(text, cx);
        }
        cx.notify();
    }

    /// The selected blocks in the order of the grid, with their places.
    fn selected(&self) -> Vec<(usize, Arc<Item>)> {
        let list = self.list();
        let items = (0..list.len()).filter_map(|index| Some((index, list.item(index)?.clone())));
        items
            .filter(|(_, item)| self.is_selected(item.key()))
            .collect()
    }

    /// The command is for the selection, and not only for one block.
    pub(super) fn acts_on_many(&self, of_menu: Option<&Arc<Item>>, cx: &App) -> bool {
        let is_part = of_menu.is_none_or(|item| self.is_selected(item.key()));
        self.is_selecting() && is_part && !self.block_is_open(cx)
    }

    // The changes.

    pub(super) fn connect_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items: Vec<_> = self.selected().into_iter().map(|(_, item)| item).collect();
        match &items[..] {
            [] => self.select_nothing(cx),
            [item] => self.open_picker(item.clone(), window, cx),
            _ => self.pick_for_many(items, window, cx),
        }
    }

    /// Connects all these blocks to all these channels. The first block is at
    /// the top of the channel after that.
    pub(super) fn connect_many(
        &mut self,
        items: &[Arc<Item>],
        choices: &[Choice],
        group: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let group = group.unwrap_or(self.links.next_number_of_group());
        let (mut numbers, mut names) = (Vec::new(), Vec::new());
        for choice in choices {
            match choice {
                Choice::Channel(channel) => {
                    let new = items.iter().rev();
                    let new = new.filter(|item| !self.links.is_in(item.key(), channel.id));
                    let new: Vec<_> = new.cloned().collect();
                    let title = channel.title.clone().unwrap_or_default();
                    if new.is_empty() {
                        self.tell(format!("Already in {title}"), cx);
                        continue;
                    }
                    names.push(title);
                    numbers.extend(new.into_iter().map(|item| {
                        let made = Made::new(0, item, channel);
                        self.links.add_to_batch(made, group)
                    }));
                }
                Choice::New { title, visibility } => {
                    let Some((last, others)) = items.split_last() else {
                        continue;
                    };
                    let made = Made::in_new_channel(last.clone(), title, *visibility);
                    let number = self.links.add_to_batch(made, group);
                    names.push(title.as_str().into());
                    numbers.push(number);
                    if !others.is_empty() {
                        self.batch.later.insert(number, others.to_vec());
                    }
                }
            }
        }
        if numbers.is_empty() {
            return;
        }
        let blocks = plural(items.len(), "block");
        let text = match &names[..] {
            [name] => format!("Connected {blocks} to {name}"),
            _ => format!("Connected {blocks} to {} channels", names.len()),
        };
        self.start(&numbers, true, cx);
        self.offer_undo(text, cx);
    }

    /// The new channel is on Are.na, so the other blocks can go there.
    pub(super) fn fill_new_channel(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(items) = self.batch.later.remove(&number) else {
            return;
        };
        let Some(made) = self.links.find(number) else {
            return;
        };
        // The user can take it back before the channel comes.
        if let Some(channel) = made.channel.clone().filter(|_| made.there) {
            let group = made.group;
            let made = items.into_iter().rev();
            let made = made.map(|item| Made::new(0, item, &channel));
            let numbers: Vec<_> = made
                .map(|made| self.links.add_to_batch(made, group))
                .collect();
            self.start(&numbers, true, cx);
        }
    }

    pub(super) fn remove_selected(&mut self, cx: &mut Context<Self>) {
        let items = self.selected();
        let count = items.len();
        let homes = items.into_iter().map(|(index, item)| {
            let home = self.home_of(index, cx)?;
            let place = self.place_at_home(&home, item.key());
            Some((item, home, place))
        });
        let homes: Option<Vec<_>> = homes.collect();
        let Some(homes) = homes else {
            return self.tell("You can remove blocks only from your own channels", cx);
        };
        let group = self.links.next_number_of_group();
        let names: HashSet<_> = homes
            .iter()
            .map(|(_, home, _)| home.title.clone())
            .collect();
        let numbers: Vec<_> = homes
            .into_iter()
            .map(|(item, home, place)| {
                let made = Made::removal(item, &home, place);
                self.links.add_to_batch(made, group)
            })
            .collect();
        self.select_nothing(cx);
        self.start(&numbers, false, cx);
        let blocks = plural(count, "block");
        let mut names = names.into_iter().flatten();
        let text = match (names.next(), names.next()) {
            (Some(name), None) => format!("Removed {blocks} from {name}"),
            _ => format!("Removed {blocks} from their channels"),
        };
        self.offer_undo(text, cx);
    }

    /// Moves the selected blocks to the top or to the bottom. They keep their
    /// order.
    pub(super) fn move_selected(&mut self, to: &Where, cx: &mut Context<Self>) {
        let mut items = self.selected();
        let slug = self.slug.clone();
        let channel = slug.and_then(|slug| self.own(&slug, cx).cloned());
        let Some(channel) = channel.filter(|_| !items.is_empty()) else {
            return;
        };
        let is_top = *to == Where::Top;
        let count = self.channel.len();
        let stays = match is_top {
            true => items.iter().map(|(index, _)| *index).eq(0..items.len()),
            false => (items.iter().map(|(index, _)| *index)).eq(count - items.len()..count),
        };
        if stays {
            return self.select_nothing(cx);
        }
        if is_top {
            items.reverse();
        }
        // Each one starts from the place that it has after the ones before it.
        let mut gone = HashSet::new();
        let group = self.links.next_number_of_group();
        let mut numbers = Vec::new();
        for (index, item) in &items {
            let from = self.channel.gap_without(*index, |key| {
                key == item.key() || !is_top && gone.contains(&key)
            });
            gone.insert(item.key());
            let made = Made::movement(item.clone(), &channel, (from, to.clone()));
            numbers.push(self.links.add_to_batch(made, group));
        }
        self.select_nothing(cx);
        self.start(&numbers, true, cx);
        let end = if is_top { "top" } else { "bottom" };
        self.offer_undo(
            format!("Moved {} to the {end}", plural(items.len(), "block")),
            cx,
        );
    }

    /// Takes a step with many changes back. The last one goes first, so that
    /// each block finds its old place.
    pub(super) fn undo_many(&mut self, group: u64, cx: &mut Context<Self>) {
        let (numbers, was) = self.links.to_undo(group);
        let count = numbers.len();
        let text = match (was, self.links.is_movement(&numbers)) {
            (true, _) => format!("Put back {}", plural(count, "block")),
            (_, true) => format!("Moved back {}", plural(count, "block")),
            _ => self.undone(&numbers),
        };
        self.start(&numbers, was, cx);
        self.tell(text, cx);
    }

    /// Sends the failed changes of many blocks again.
    pub(super) fn send_again(&mut self, mut numbers: Vec<u64>, cx: &mut Context<Self>) {
        numbers.sort_unstable();
        for (there, back) in [(true, false), (true, true), (false, false), (false, true)] {
            let mut same = numbers.clone();
            same.retain(|number| {
                let made = self.links.find(*number);
                made.is_some_and(|made| made.on_server != there && made.goes_back(there) == back)
            });
            // An undo starts with the last change.
            if back {
                same.reverse();
            }
            self.start(&same, there, cx);
        }
    }

    /// Shows the changes, and puts them into the queue.
    fn start(&mut self, numbers: &[u64], there: bool, cx: &mut Context<Self>) {
        self.links.no_failure(numbers);
        self.show_links(numbers, there, cx);
        for &number in numbers {
            self.batch.turns += 1;
            let turn = self.batch.turns;
            let job = Job {
                number,
                there,
                turn,
            };
            self.batch.queue.push_back(job);
        }
        self.pump(cx);
    }

    /// Sends the next changes of the queue.
    pub(super) fn pump(&mut self, cx: &mut Context<Self>) {
        while self.batch.flight.len() < AT_ONCE
            && let Some(&job) = self.batch.queue.front()
        {
            let mut flight = self.batch.flight.iter();
            let is_sent = flight.any(|sent| sent.number == job.number);
            let made = self.links.find(job.number);
            let is_done = made.is_none_or(|made| {
                // The user wants the opposite now, or the server has it.
                made.there != job.there || made.on_server == job.there && !made.unsure && !is_sent
            });
            if !is_done {
                if let Some(wait) = self.engine.wait_to_write() {
                    return self.wait_for_limit(wait, cx);
                }
                self.batch.flight.push(job);
                self.dispatch(job.number, job.there);
            }
            self.batch.queue.pop_front();
        }
        self.batch.waits = None;
        if self.batch.left() == 0 {
            self.batch.warned = false;
            self.batch.restarts = false;
            let count = std::mem::take(&mut self.batch.were_there);
            if count > 0 {
                let verb = if count == 1 { "was" } else { "were" };
                self.tell(
                    format!("{} {verb} there before", plural(count, "block")),
                    cx,
                );
            }
        }
        cx.notify();
    }

    /// The server permits no change now. The line at the bottom says how long.
    pub(super) fn wait_for_limit(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.batch.waits = Some(wait.as_secs().max(1));
        self.batch.looks += 1;
        let look = self.batch.looks;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOOK).await;
            let _ = this.update(cx, |this, cx| {
                // Another look, "Stop" or a sign-out came before this one.
                if this.batch.looks == look && this.batch.waits.is_some() {
                    this.pump(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        if self.can_quit(cx) {
            cx.propagate();
        }
    }

    /// The changes in the queue are only here, so the app asks before it
    /// loses them.
    pub fn can_quit(&mut self, cx: &mut Context<Self>) -> bool {
        let left = self.batch.left();
        if left == 0 || self.batch.warned {
            return true;
        }
        self.batch.warned = true;
        let key = key_for(&Quit, cx).unwrap_or_default();
        let changes = plural(left, "change");
        self.tell_with(
            format!("{changes} did not go to Are.na. Press {key} again to quit without them."),
            None,
            Some(WARNING),
            cx,
        );
        false
    }

    /// A new version waits for the changes in the queue.
    pub fn can_restart(&mut self, cx: &mut Context<Self>) -> bool {
        let left = self.batch.left();
        if left > 0 && !self.batch.restarts {
            self.batch.restarts = true;
            let text = "The new version starts when Are.na has all changes.";
            self.tell_with(text, None, Some(WARNING), cx);
        }
        left == 0
    }

    /// Takes back what did not go to the server.
    pub(super) fn stop_batch(&mut self, cx: &mut Context<Self>) {
        let numbers = self.empty_queue(cx);
        let later = std::mem::take(&mut self.batch.later);
        let count = numbers.len() + later.values().map(Vec::len).sum::<usize>();
        self.links.no_failure(&numbers);
        self.tell(
            format!("{} did not go to Are.na", plural(count, "change")),
            cx,
        );
    }

    /// Without a connection or a permission, the other changes do not work too.
    pub(super) fn fail_batch(&mut self, refusal: &Refusal, cx: &mut Context<Self>) {
        if matches!(refusal, Refusal::NoConnection | Refusal::NoAccess) {
            let numbers = self.empty_queue(cx);
            self.links.add_failures(&numbers);
        }
    }

    /// Gives the changes that were in the queue, and shows the state from
    /// before them.
    fn empty_queue(&mut self, cx: &mut Context<Self>) -> Vec<u64> {
        let jobs = std::mem::take(&mut self.batch.queue);
        self.batch.waits = None;
        let mut numbers = Vec::new();
        for there in [true, false] {
            let jobs = jobs.iter().filter(|job| job.there == there);
            let jobs = jobs.map(|job| job.number);
            let is_open = |number: &u64| {
                let made = self.links.find(*number);
                made.is_some_and(|made| made.there == there)
            };
            let mut open: Vec<u64> = jobs.filter(is_open).collect();
            numbers.extend(&open);
            open.reverse();
            self.show_links(&open, !there, cx);
        }
        numbers
    }

    // The parts of the screen.

    /// The box at the corner of a block, and the line around a selected one.
    pub(super) fn select_box(
        &self,
        index: usize,
        item: &Arc<Item>,
        image: Option<Rect>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let is_over = self.over == Some(index);
        if !is_over && !self.is_selecting() || self.can_connect(item).is_none() {
            return None;
        }
        let on = self.is_selected(item.key());
        let side = self.grid.cell;
        let image = image.unwrap_or(Rect {
            left: 0.0,
            top: 0.0,
            width: side,
            height: side,
        });
        let mark = on.then(|| icon(tools::CHECK, 14.0, theme.background));
        let mark_box = div()
            .id("select")
            .debug_selector(|| format!("select-{index}"))
            .size(px(BOX))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(if on { theme.text } else { theme.text_muted })
            .bg(if on { theme.text } else { theme.background })
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                this.select(index, event.modifiers().shift, cx);
            }))
            .children(mark);
        let frame = on.then(|| {
            div()
                .absolute()
                .left(px(image.left))
                .top(px(image.top))
                .w(px(image.width))
                .h(px(image.height))
                .border_2()
                .border_color(theme.text)
        });
        let corner = div()
            .absolute()
            .left(px(image.left + 6.0))
            .top(px(image.top + 6.0))
            // Without a selection, only the block below the mouse has it.
            .when(!self.is_selecting(), |corner| {
                corner
                    .invisible()
                    .group_hover("block", |style| style.visible())
            })
            // A click on the box is not a click on the block.
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            })
            .child(mark_box);
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .children(frame)
                .child(corner),
        )
    }

    /// The header while blocks are selected.
    pub(super) fn select_header(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let text = theme.text;
        let count = self.selection.keys.len();
        let with_key = |id: &'static str, name: &'static str, action: &dyn gpui::Action| {
            let key = key_for(action, cx);
            let key = key.map(|key| div().text_color(theme.text_muted).child(key));
            let button = button(id, name, theme).debug_selector(|| id.into());
            button.flex().gap_2().children(key)
        };
        let close = div()
            .id("select-nothing")
            .debug_selector(|| "select-nothing".into())
            .px_2()
            .cursor_pointer()
            .text_color(theme.text_muted)
            .hover(move |style| style.text_color(text))
            .tooltip(tip("Select nothing (Esc)"))
            .on_click(cx.listener(|this, _, _, cx| this.select_nothing(cx)))
            .child("×");
        let is_own = self.search.is_some() || self.own_channel(cx).is_some();
        let remove = is_own.then(|| {
            with_key("select-remove", "Remove", &RemoveBlock)
                .on_click(cx.listener(|this, _, _, cx| this.remove_selected(cx)))
        });
        let ends = self.can_order(cx).then(|| {
            let top = button("select-top", "To the top", theme)
                .debug_selector(|| "select-top".into())
                .on_click(|_, window, cx| window.dispatch_action(Box::new(MoveToTop), cx));
            let bottom = button("select-bottom", "To the bottom", theme)
                .debug_selector(|| "select-bottom".into())
                .on_click(|_, window, cx| window.dispatch_action(Box::new(MoveToBottom), cx));
            [control(top), control(bottom)]
        });
        div()
            .h(px(HEADER))
            .flex_none()
            .pl(px(self.header_left()))
            .pr(px(MARGIN))
            .flex()
            .items_center()
            .gap_2()
            .overflow_hidden()
            .text_size(px(13.0))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_title))
            .children(self.header_tools(theme))
            .child(control(close))
            .child(
                div()
                    .debug_selector(|| "selected".into())
                    .flex_none()
                    .child(format!("{count} selected")),
            )
            .child(div().flex_1())
            .children(ends.into_iter().flatten())
            .children(remove.map(control))
            .child(control(
                with_key("select-connect", "Connect…", &Connect).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.connect_selected(window, cx);
                    },
                )),
            ))
    }

    /// How many changes the server does not have, above the note.
    pub(super) fn batch_line(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let left = self.batch.left();
        if left == 0 {
            return None;
        }
        let changes = plural(left, "change");
        let text: SharedString = match self.batch.waits {
            Some(wait) => {
                format!(
                    "{changes} to go. Are.na permits the next one in {}",
                    short(wait)
                )
            }
            None => format!("{changes} to go…"),
        }
        .into();
        let stop = div()
            .id("stop-batch")
            .debug_selector(|| "stop-batch".into())
            .cursor_pointer()
            .underline()
            .text_decoration_color(theme.line_hover)
            .on_click(cx.listener(|this, _, _, cx| this.stop_batch(cx)))
            .child("Stop");
        Some(
            div()
                .debug_selector(|| "batch".into())
                .occlude()
                .px_3()
                .py_1()
                .flex()
                .gap_4()
                .bg(theme.sidebar)
                .border_1()
                .border_color(theme.line)
                .text_size(px(13.0))
                .text_color(theme.text_muted)
                .child(text)
                .child(stop),
        )
    }

    pub(super) fn can_select(&self) -> bool {
        self.sidebar.is_some()
            && self.sign_in == SignInPanel::Closed
            && !self.settings_open
            && self.grid.cell >= 3.0 * BOX
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use crate::browser::OpenSearch;
    use crate::field;
    use ashlar_core::{Event, Kind, Linking, Visibility};
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

    /// The user's channel 2 with seven texts, 100 to 106.
    fn grid(cx: &mut TestAppContext) -> (Entity<Browser>, &mut VisualTestContext) {
        let (browser, cx) = window(cx);
        cx.simulate_resize(gpui::size(px(1200.0), px(900.0)));
        sign_in(&browser, cx);
        press("channel-2", cx);
        fill_kinds(&browser, &[Kind::Text; 7], 7, 1, cx);
        (browser, cx)
    }

    fn click_with_shift(name: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(name).expect(name).center();
        cx.simulate_click(at, Modifiers::shift());
    }

    fn ids(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Vec<u64> {
        browser.read_with(cx, |b, _| {
            let items = (0..b.channel.len()).filter_map(|index| b.channel.item(index));
            items.map(|item| item.id).collect()
        })
    }

    fn selected(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Vec<u64> {
        browser.read_with(cx, |b, _| {
            let items = b.selected().into_iter();
            items.map(|(_, item)| item.id).collect()
        })
    }

    fn count(browser: &Entity<Browser>, id: u64, cx: &mut VisualTestContext) -> u32 {
        browser.read_with(cx, |b, cx| {
            let channels = b.sidebar.as_ref().unwrap().read(cx).channels();
            channels.iter().find(|it| it.id == id).unwrap().count
        })
    }

    /// The blocks of the changes on their way, and the number of the others.
    fn way(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> (Vec<u64>, usize) {
        browser.update(cx, |b, _| {
            let flight = b.batch.flight.clone().into_iter();
            let mut id = |number: u64| b.links.find(number).unwrap().item.id;
            (
                flight.map(|job| id(job.number)).collect(),
                b.batch.queue.len(),
            )
        })
    }

    /// The server answers the oldest change on its way.
    fn link(browser: &Entity<Browser>, result: Linking, cx: &mut VisualTestContext) {
        let number = browser.read_with(cx, |b, _| b.batch.flight[0].number);
        let channel = None;
        let event = Event::Linked {
            number,
            channel,
            result,
        };
        give(browser, event, cx);
    }

    fn note(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> String {
        browser.read_with(cx, |b, _| {
            b.note
                .as_ref()
                .map_or(String::new(), |note| note.text().to_string())
        })
    }

    fn connect(browser: &Entity<Browser>, choice: Choice, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes("k");
        browser.update_in(cx, |b, window, cx| {
            assert!(b.links.picker.is_some());
            b.choose(&[choice], window, cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_click_selects_after_the_first_one(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        assert!(cx.debug_bounds("select-1").is_none());
        click_with_shift("block-1", cx);
        assert_eq!(selected(&browser, cx), [101]);
        press("block-3", cx);
        assert_eq!(selected(&browser, cx), [101, 103]);
        assert_eq!(shown(&browser, cx), None);
        click_with_shift("block-5", cx);
        assert_eq!(selected(&browser, cx), [101, 103, 104, 105]);
        press("select-4", cx);
        assert_eq!(selected(&browser, cx), [101, 103, 105]);
        cx.simulate_keystrokes("escape");
        assert!(selected(&browser, cx).is_empty());
        assert_eq!(slug(&browser, cx).as_deref(), Some("c2"));
        // The key means the block below the mouse.
        let at = cx.debug_bounds("block-2").unwrap().center();
        cx.simulate_mouse_move(at, None, Modifiers::default());
        assert!(cx.debug_bounds("select-2").is_some());
        cx.simulate_keystrokes("x");
        assert_eq!(selected(&browser, cx), [102]);
        cx.simulate_keystrokes("x");
        cx.simulate_keystrokes(&format!("{MAIN_KEY}-a"));
        assert_eq!(selected(&browser, cx).len(), 7);
        press("channel-3", cx);
        assert!(!browser.read_with(cx, |b, _| b.is_selecting()));
        cx.simulate_keystrokes("escape");
        // Without a selection, a click opens the block.
        fill_kinds(&browser, &[Kind::Text; 7], 7, 1, cx);
        press("block-0", cx);
        assert_eq!(shown(&browser, cx), Some(100));
    }

    #[gpui::test]
    fn many_blocks_go_to_a_channel_two_at_a_time(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        let before = count(&browser, 5, cx);
        click_with_shift("block-1", cx);
        click_with_shift("block-5", cx);
        connect(&browser, Choice::Channel(channel(5)), cx);
        assert!(!browser.read_with(cx, |b, _| b.is_selecting()));
        // All of them show at once. The first block goes last, to the top.
        assert_eq!(count(&browser, 5, cx), before + 5);
        assert_eq!(way(&browser, cx), (vec![105, 104], 3));
        assert_eq!(note(&browser, cx), "Connected 5 blocks to Channel 5");
        link(&browser, Linking::Done, cx);
        assert_eq!(way(&browser, cx), (vec![104, 103], 2));
        link(&browser, Linking::WasThere, cx);
        assert_eq!(count(&browser, 5, cx), before + 4);
        // The undo stops the ones that wait, and takes the other ones back.
        cx.simulate_keystrokes(&format!("{MAIN_KEY}-z"));
        assert_eq!(count(&browser, 5, cx), before);
        let jobs = browser.read_with(cx, |b, _| b.batch.flight.clone());
        assert_eq!(way(&browser, cx).0, [103, 102]);
        for Job { number, .. } in jobs {
            let (channel, result) = (None, Linking::Done);
            give(
                &browser,
                Event::Linked {
                    number,
                    channel,
                    result,
                },
                cx,
            );
        }
        // Not the one that did not go.
        let mut gone = Vec::new();
        while let Some(id) = way(&browser, cx).0.first().copied() {
            gone.push(id);
            let number = browser.read_with(cx, |b, _| b.batch.flight[0].number);
            give(
                &browser,
                Event::Unlinked {
                    number,
                    result: Ok(()),
                },
                cx,
            );
        }
        gone.sort_unstable();
        assert_eq!(gone, [102, 103, 105]);
        assert_eq!(count(&browser, 5, cx), before);
        assert!(cx.debug_bounds("batch").is_none());
    }

    #[gpui::test]
    fn a_limit_only_stops_the_queue(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        click_with_shift("block-0", cx);
        click_with_shift("block-3", cx);
        connect(&browser, Choice::Channel(channel(5)), cx);
        let limit = Linking::Failed(Refusal::Limit(Duration::from_secs(30)));
        link(&browser, limit.clone(), cx);
        link(&browser, limit, cx);
        assert_eq!(way(&browser, cx), (vec![], 4));
        assert_eq!(browser.read_with(cx, |b, _| b.batch.waits), Some(30));
        assert!(cx.debug_bounds("batch").is_some());
        cx.executor().advance_clock(LOOK);
        cx.run_until_parked();
        // The order of the blocks is the same one.
        assert_eq!(way(&browser, cx), (vec![103, 102], 2));
        // They are only here, so the app does not quit at once.
        cx.dispatch_action(Quit);
        assert!(note(&browser, cx).starts_with("4 changes did not go"));
        assert!(browser.update(cx, |b, cx| b.can_quit(cx)));
        // "Stop" takes the others back.
        press("stop-batch", cx);
        assert_eq!(way(&browser, cx).1, 0);
        assert_eq!(note(&browser, cx), "2 changes did not go to Are.na");
        link(&browser, Linking::Done, cx);
        link(&browser, Linking::Done, cx);
        assert_eq!(way(&browser, cx), (vec![], 0));
        assert!(cx.debug_bounds("batch").is_none());
    }

    #[gpui::test]
    fn a_new_version_waits_for_the_queue(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        assert!(browser.update(cx, |b, cx| b.can_restart(cx)));
        click_with_shift("block-0", cx);
        click_with_shift("block-3", cx);
        connect(&browser, Choice::Channel(channel(5)), cx);
        // Also the second time: this is not the question before the end.
        assert!(!browser.update(cx, |b, cx| b.can_restart(cx)));
        assert!(!browser.update(cx, |b, cx| b.can_restart(cx)));
        assert!(note(&browser, cx).starts_with("The new version starts when"));
        for _ in 0..4 {
            link(&browser, Linking::Done, cx);
        }
        assert_eq!(way(&browser, cx), (vec![], 0));
        assert!(browser.update(cx, |b, cx| b.can_restart(cx)));
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn a_key_closes_the_window(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        click_with_shift("block-0", cx);
        click_with_shift("block-3", cx);
        connect(&browser, Choice::Channel(channel(5)), cx);
        // The first time, the app only says what is not on Are.na.
        cx.simulate_keystrokes("cmd-w");
        assert!(note(&browser, cx).starts_with("4 changes did not go"));
        assert_eq!(cx.windows().len(), 1);
        cx.simulate_keystrokes("cmd-w");
        assert_eq!(cx.windows().len(), 0);
    }

    #[gpui::test]
    fn the_menu_edit_works_in_the_grid_and_in_a_field(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        cx.dispatch_action(field::SelectAll);
        assert_eq!(selected(&browser, cx).len(), 7);
        connect(&browser, Choice::Channel(channel(5)), cx);
        let before = count(&browser, 5, cx);
        cx.dispatch_action(field::Undo);
        assert_eq!(count(&browser, 5, cx), before - 7);
        // Now the text gets them, and not the blocks.
        cx.dispatch_action(OpenSearch);
        cx.simulate_input("red gate");
        cx.dispatch_action(field::SelectAll);
        cx.dispatch_action(field::Cut);
        assert!(selected(&browser, cx).is_empty());
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(text.as_deref(), Some("red gate"));
        cx.dispatch_action(field::Undo);
        let text = browser.read_with(cx, |b, cx| b.field.read(cx).text().to_string());
        assert_eq!(text, "red gate");
    }

    #[gpui::test]
    fn without_a_connection_all_can_go_again(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        let before = count(&browser, 5, cx);
        click_with_shift("block-0", cx);
        click_with_shift("block-4", cx);
        connect(&browser, Choice::Channel(channel(5)), cx);
        let lost = Linking::Failed(Refusal::NoConnection);
        link(&browser, lost.clone(), cx);
        link(&browser, lost, cx);
        assert_eq!(way(&browser, cx), (vec![], 0));
        assert_eq!(count(&browser, 5, cx), before);
        assert!(note(&browser, cx).starts_with("5 changes are not on Are.na"));
        press("act", cx);
        // The order is the same one.
        assert_eq!(way(&browser, cx), (vec![104, 103], 3));
        assert_eq!(count(&browser, 5, cx), before + 5);
        // After a sign-out, nothing goes.
        give(&browser, Event::SignedOut, cx);
        assert_eq!(browser.read_with(cx, |b, _| b.batch.left()), 0);
    }

    #[gpui::test]
    fn a_new_channel_gets_all_blocks(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        click_with_shift("block-0", cx);
        click_with_shift("block-2", cx);
        let choice = Choice::New {
            title: "Rooms".into(),
            visibility: Visibility::Closed,
        };
        connect(&browser, choice, cx);
        // One block makes the channel, and the other ones wait for it.
        assert_eq!(way(&browser, cx), (vec![102], 0));
        assert_eq!(browser.read_with(cx, |b, _| b.batch.left()), 3);
        let number = browser.read_with(cx, |b, _| b.batch.flight[0].number);
        let event = Event::Linked {
            number,
            channel: Some(channel(90)),
            result: Linking::Done,
        };
        give(&browser, event, cx);
        assert_eq!(way(&browser, cx), (vec![101, 100], 0));
        assert_eq!(count(&browser, 90, cx), 3);
        link(&browser, Linking::Done, cx);
        link(&browser, Linking::Done, cx);
        assert_eq!(browser.read_with(cx, |b, _| b.batch.left()), 0);
        cx.simulate_keystrokes(&format!("{MAIN_KEY}-z"));
        assert_eq!(count(&browser, 90, cx), 0);
    }

    #[gpui::test]
    fn a_stop_also_counts_the_blocks_for_a_new_channel(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        click_with_shift("block-0", cx);
        click_with_shift("block-2", cx);
        let choice = Choice::New {
            title: "Rooms".into(),
            visibility: Visibility::Closed,
        };
        connect(&browser, choice, cx);
        press("stop-batch", cx);
        assert_eq!(note(&browser, cx), "2 changes did not go to Are.na");
        let number = browser.read_with(cx, |b, _| b.batch.flight[0].number);
        let event = Event::Linked {
            number,
            channel: Some(channel(90)),
            result: Linking::Done,
        };
        give(&browser, event, cx);
        // Only the block that made the channel is there.
        assert_eq!(browser.read_with(cx, |b, _| b.batch.left()), 0);
        assert_eq!(count(&browser, 90, cx), 1);
    }

    #[gpui::test]
    fn removed_blocks_go_back_to_their_places(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        let all = ids(&browser, cx);
        for answers in [false, true] {
            for block in ["block-1", "block-2", "block-4"] {
                match block {
                    "block-1" => click_with_shift(block, cx),
                    _ => press(block, cx),
                }
            }
            press("select-remove", cx);
            assert_eq!(ids(&browser, cx), [100, 103, 105, 106]);
            for _ in 0..if answers { 3 } else { 0 } {
                let number = browser.read_with(cx, |b, _| b.batch.flight[0].number);
                give(
                    &browser,
                    Event::Unlinked {
                        number,
                        result: Ok(()),
                    },
                    cx,
                );
            }
            assert_eq!(ids(&browser, cx), [100, 103, 105, 106]);
            cx.simulate_keystrokes(&format!("{MAIN_KEY}-z"));
            assert_eq!(ids(&browser, cx), all);
            assert_eq!(note(&browser, cx), "Put back 3 blocks");
            while !way(&browser, cx).0.is_empty() {
                let number = browser.read_with(cx, |b, _| b.batch.flight[0].number);
                let made = browser.update(cx, |b, _| b.links.find(number).unwrap().there);
                match answers || made {
                    true => link(&browser, Linking::Done, cx),
                    false => give(
                        &browser,
                        Event::Unlinked {
                            number,
                            result: Ok(()),
                        },
                        cx,
                    ),
                }
            }
            assert_eq!(ids(&browser, cx), all);
        }
    }

    #[gpui::test]
    fn moved_blocks_keep_their_order(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        let all = ids(&browser, cx);
        for (button, order) in [
            ("select-top", [102, 103, 105, 100, 101, 104, 106]),
            ("select-bottom", [100, 101, 104, 106, 102, 103, 105]),
        ] {
            click_with_shift("block-2", cx);
            press("block-3", cx);
            press("block-5", cx);
            press(button, cx);
            assert_eq!(ids(&browser, cx), order);
            for back in [false, true] {
                while !way(&browser, cx).0.is_empty() {
                    let number = browser.read_with(cx, |b, _| b.batch.flight[0].number);
                    let result = Ok(());
                    give(
                        &browser,
                        Event::Shifted {
                            number,
                            back,
                            result,
                        },
                        cx,
                    );
                }
                if !back {
                    assert_eq!(ids(&browser, cx), order);
                    cx.simulate_keystrokes(&format!("{MAIN_KEY}-z"));
                }
                assert_eq!(ids(&browser, cx), all);
            }
            assert_eq!(note(&browser, cx), "Moved back 3 blocks");
        }
    }
}

//! The user connects a block to channels, removes it, and takes that back.
//! The screen shows a change at once, and the engine sends it. When the server
//! refuses it, the change goes away again and a note says why.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ashlar_core::connect::RECENT;
use ashlar_core::{
    BlockOrder, Edit, Item, Key, Link, Linking, Piece, Refusal, Removal, Shift, Target, ThumbKey,
    Visibility, Where,
};
use gpui::prelude::*;
use gpui::{Context, Entity, Focusable, Pixels, Point, SharedString, Window};

use super::menu::{Act, Menu};
use super::{Browser, Connect, MARGIN, RemoveBlock, SignIn, SignInPanel, Undo, reason};
use crate::picker::{Channels, Choice, Picked, Picker};
use crate::zoom::GAP;

/// A note with "Undo" stays longer than other ones.
const UNDO_TIME: Duration = Duration::from_secs(6);

/// The list of the server can be without a new channel for this time.
pub(super) const LATE: Duration = Duration::from_secs(60);

/// A connection that the user made or removed since the start of the app.
pub(super) struct Made {
    /// The engine knows it by this number.
    number: u64,
    /// The changes with the same group are one step for the user.
    pub(super) group: u64,
    /// It is one of many, so it waits in the queue: see `select.rs`.
    is_many: bool,
    /// The server makes the item from this.
    piece: Option<Piece>,
    /// The server must make the item first, for the change with this number.
    /// Then the engine connects it.
    after: Option<u64>,
    /// The item only goes from one place to another one in its channel.
    moves: Option<(Where, Where)>,
    /// The changes have the order in which they went to the engine. A second
    /// try is a later one.
    turn: u64,
    pub(super) item: Arc<Item>,
    /// The item was in the channel before, so this is a removal.
    was: bool,
    /// Where it was, in the order of the channel.
    place: Option<Where>,
    /// Nothing while the server makes the channel.
    pub(super) channel: Option<Item>,
    /// Ashlar made the channel for this connection.
    is_new: bool,
    /// The time when the new channel came.
    born: Option<Instant>,
    title: Arc<str>,
    visibility: Visibility,
    /// The block is in the channel, as the user sees it.
    pub(super) there: bool,
    /// The same, as the server last said.
    pub(super) on_server: bool,
    /// An answer was an error, so `on_server` can be wrong.
    pub(super) unsure: bool,
}

impl Made {
    /// A removal of an item from this channel.
    pub(super) fn removal(item: Arc<Item>, channel: &Item, place: Option<Where>) -> Self {
        Self {
            was: true,
            place,
            there: true,
            on_server: true,
            ..Self::new(0, item, channel)
        }
    }

    /// This state is the one from before the change.
    pub(super) fn goes_back(&self, there: bool) -> bool {
        self.was == there
    }

    /// The item goes from the first place to the second one.
    pub(super) fn movement(item: Arc<Item>, channel: &Item, places: (Where, Where)) -> Self {
        Self {
            moves: Some(places),
            ..Self::new(0, item, channel)
        }
    }

    /// The server makes the channel for this connection.
    pub(super) fn in_new_channel(item: Arc<Item>, title: &str, visibility: Visibility) -> Self {
        Self {
            channel: None,
            is_new: true,
            title: title.into(),
            visibility,
            ..Self::new(0, item.clone(), &item)
        }
    }

    /// A connection that is not there yet.
    pub(super) fn new(number: u64, item: Arc<Item>, channel: &Item) -> Self {
        Self {
            number,
            group: number,
            is_many: false,
            piece: None,
            after: None,
            moves: None,
            turn: 0,
            item,
            was: false,
            place: None,
            is_new: false,
            born: None,
            title: channel.title.clone().unwrap_or_default(),
            visibility: channel.visibility,
            channel: Some(channel.clone()),
            there: false,
            on_server: false,
            unsure: false,
        }
    }

    fn target(&self) -> Target {
        match &self.channel {
            Some(channel) => Target::Channel(channel.id),
            None => Target::New {
                title: self.title.to_string(),
                visibility: self.visibility,
            },
        }
    }
}

#[derive(Default)]
pub struct Links {
    made: Vec<Made>,
    next: u64,
    turns: u64,
    /// The numbers of the changes that did not work.
    failed: Vec<u64>,
    /// The panel, and its block.
    pub(super) picker: Option<(Entity<Picker>, Arc<Item>)>,
    /// The new blocks that wait for the channels of the panel.
    pub(super) pieces: Vec<Piece>,
    /// The selected blocks that wait for them.
    pub(super) many: Vec<Arc<Item>>,
    /// The channels of the user with this block, as the server said.
    found: Option<(u64, Vec<u64>)>,
    /// The last used channels at the start of the app.
    old: Vec<u64>,
    /// The last used channels now.
    recent: Vec<u64>,
    /// New connections do not show in the feed.
    pub(super) silent: bool,
}

impl Links {
    /// The number of changes from the start of the app.
    #[cfg(all(test, feature = "shots"))]
    pub(super) fn count(&self) -> usize {
        self.made.len()
    }

    pub(super) fn new(recent: Vec<u64>, silent: bool) -> Self {
        Self {
            old: recent.clone(),
            recent,
            silent,
            ..Self::default()
        }
    }

    /// Forgets the user, and keeps the count: a late answer to an old change
    /// must not find a new one.
    pub(super) fn clear(&mut self) {
        *self = Self {
            next: self.next,
            ..Self::default()
        };
    }

    #[cfg(all(test, feature = "shots"))]
    pub(super) fn last_piece(&self) -> Option<Piece> {
        self.made.iter().rev().find_map(|made| made.piece.clone())
    }

    #[cfg(all(test, feature = "shots"))]
    pub(super) fn next_number(&self) -> u64 {
        self.next
    }

    /// The number of a new change.
    pub(super) fn next_change(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// The notes have the new name of a channel.
    pub(super) fn rename(&mut self, new: &Item) {
        for made in &mut self.made {
            if let Some(channel) = made.channel.as_mut().filter(|it| it.id == new.id) {
                let count = channel.count;
                *channel = new.clone();
                channel.count = count;
                made.title = new.title.clone().unwrap_or_default();
            }
        }
    }

    /// An undo puts back the new state of a block.
    pub(super) fn revise(&mut self, new: &Arc<Item>) {
        for made in &mut self.made {
            if made.item.key() == new.key() {
                made.item = new.clone();
            }
        }
    }

    /// The channel does not exist now, so its changes are not important.
    pub(super) fn forget_channel(&mut self, id: u64) {
        let is_other = |made: &Made| made.channel.as_ref().is_none_or(|channel| channel.id != id);
        self.forget(|made| !is_other(made));
        self.made.retain(is_other);
        self.old.retain(|channel| *channel != id);
        self.recent.retain(|channel| *channel != id);
    }

    /// The next step of the user has this number.
    pub(super) fn next_number_of_group(&self) -> u64 {
        self.next + 1
    }

    /// Adds a change of many blocks, and gives its number.
    pub(super) fn add_to_batch(&mut self, made: Made, group: u64) -> u64 {
        let (key, channel) = (made.item.key(), made.channel.as_ref().map(|it| it.id));
        let moves = made.moves.is_some();
        self.forget(|old| {
            let is_same = old.item.key() == key && old.moves.is_some() == moves;
            is_same && channel.is_some() && old.channel.as_ref().map(|it| it.id) == channel
        });
        let number = self.next_change();
        self.made.push(Made {
            number,
            group,
            is_many: true,
            ..made
        });
        number
    }

    /// The user's last change says that the item is in this channel.
    pub(super) fn is_in(&self, item: Key, channel: u64) -> bool {
        let made = self.connections().filter(|made| made.item.key() == item);
        let made = made.filter(|made| made.channel.as_ref().is_some_and(|it| it.id == channel));
        made.max_by_key(|made| made.turn)
            .is_some_and(|made| made.there)
    }

    /// The open changes of a step, the last one first, and if they are
    /// removals.
    pub(super) fn to_undo(&self, group: u64) -> (Vec<u64>, bool) {
        let made = self.made.iter();
        let made = made.filter(|made| made.group == group && made.there != made.was);
        let mut made: Vec<_> = made
            .map(|made| (made.turn, made.number, made.was))
            .collect();
        made.sort_unstable_by(|a, b| b.cmp(a));
        let was = made.first().is_some_and(|(_, _, was)| *was);
        (made.into_iter().map(|(_, number, _)| number).collect(), was)
    }

    pub(super) fn is_movement(&self, numbers: &[u64]) -> bool {
        let mut made = self.made.iter();
        made.any(|made| numbers.contains(&made.number) && made.moves.is_some())
    }

    pub(super) fn add_failures(&mut self, numbers: &[u64]) {
        self.failed.extend(numbers);
    }

    pub(super) fn no_failure(&mut self, numbers: &[u64]) {
        self.failed.retain(|failed| !numbers.contains(failed));
    }

    pub(super) fn find(&mut self, number: u64) -> Option<&mut Made> {
        self.made.iter_mut().find(|made| made.number == number)
    }

    /// The other channels of a new block that the server does not have.
    fn that_wait_for(&self, number: u64) -> Vec<u64> {
        let made = self.made.iter();
        let made = made.filter(|made| made.after == Some(number));
        made.map(|made| made.number).collect()
    }

    /// The last change of a block took it out of a channel.
    pub(super) fn is_removed(&self, block: u64) -> bool {
        let last = self.of_item(Key::block(block)).pop();
        last.is_some_and(|made| made.was && !made.there)
    }

    /// The connections and removals of an item, in the order of the user.
    fn of_item(&self, key: Key) -> Vec<&Made> {
        let made = self.connections().filter(|made| made.item.key() == key);
        let mut made: Vec<_> = made.collect();
        made.sort_unstable_by_key(|made| made.turn);
        made
    }

    /// The user does this change again, or the opposite of it, so a failure
    /// from before is not important now.
    fn forget(&mut self, is_same: impl Fn(&Made) -> bool) {
        let made = self.made.iter().filter(|made| is_same(made));
        let numbers: Vec<u64> = made.map(|made| made.number).collect();
        self.failed.retain(|failed| !numbers.contains(failed));
    }

    /// The changes without the ones that only move an item.
    fn connections(&self) -> impl DoubleEndedIterator<Item = &Made> {
        self.made.iter().filter(|made| made.moves.is_none())
    }

    /// Adds the changes that the server does not know to its list.
    pub(super) fn correct(&self, channels: &mut Vec<Item>) {
        for made in &self.made {
            let is_late = made.born.is_some_and(|born| born.elapsed() < LATE);
            if let Some(channel) = made.channel.as_ref().filter(|_| is_late)
                && channels.iter().all(|old| old.id != channel.id)
            {
                let mut channel = channel.clone();
                let is_here =
                    |made: &&Made| made.channel.as_ref().map(|it| it.id) == Some(channel.id);
                let all = self.connections().filter(is_here);
                let blocks = all.map(|made| i32::from(made.on_server) - i32::from(made.was));
                channel.count = blocks.sum::<i32>().max(0) as u32;
                channels.insert(0, channel);
            }
        }
        for made in self.connections() {
            let id = made.channel.as_ref().map(|channel| channel.id);
            let channel = channels.iter_mut().find(|channel| Some(channel.id) == id);
            if let Some(channel) = channel {
                let by = i32::from(made.there) - i32::from(made.on_server);
                channel.count = channel.count.saturating_add_signed(by);
            }
        }
    }
}

impl Browser {
    /// Opens the panel for the block of the menu, for the open block, for the
    /// selected result, or for the block below the mouse.
    pub(super) fn connect(&mut self, _: &Connect, window: &mut Window, cx: &mut Context<Self>) {
        let of_menu = self.take_menu_item();
        cx.notify();
        if self.settings_open || self.sign_in != SignInPanel::Closed {
            return;
        }
        if self.sidebar.is_none() {
            return self.tell("Sign in first, to connect blocks", cx);
        }
        if self.acts_on_many(of_menu.as_ref(), cx) {
            return self.connect_selected(window, cx);
        }
        let mouse = window.mouse_position();
        let item = of_menu.or_else(|| self.item_to_connect(Some(mouse), cx));
        match item {
            Some(item) => self.open_picker(item, window, cx),
            None => self.tell("Put the mouse on a block first", cx),
        }
    }

    /// Closes the menu, and gives its item.
    pub(super) fn take_menu_item(&mut self) -> Option<Arc<Item>> {
        match self.menu.take() {
            Some(Menu::Block { item, .. }) => Some(item),
            _ => None,
        }
    }

    /// The place of the item for a key. Without `mouse`, only a block that the
    /// user opened or selected.
    pub(super) fn target(&self, mouse: Option<Point<Pixels>>, cx: &gpui::App) -> Option<usize> {
        if self.block_is_open(cx) {
            return Some(self.at);
        }
        let search = self.search.as_ref();
        let selected = search.and_then(|search| search.cursor.filter(|_| search.with_keys));
        selected.or_else(|| self.item_below(mouse?))
    }

    pub(super) fn item_to_connect(
        &self,
        mouse: Option<Point<Pixels>>,
        cx: &gpui::App,
    ) -> Option<Arc<Item>> {
        self.can_connect(self.list().item(self.target(mouse, cx)?)?)
    }

    /// The item, and the user's channel that has it.
    pub(super) fn item_to_remove(
        &self,
        mouse: Option<Point<Pixels>>,
        cx: &gpui::App,
    ) -> Option<(Arc<Item>, Item)> {
        let index = self.target(mouse, cx)?;
        let item = self.list().item(index)?.clone();
        Some((item, self.home_of(index, cx)?))
    }

    /// The channel that has the item at this place, if it is one of the user.
    pub(super) fn home_of(&self, index: usize, cx: &gpui::App) -> Option<Item> {
        let item = self.list().item(index).filter(|item| item.id != 0)?;
        self.own(&self.job(index, item).slug, cx).cloned()
    }

    /// Removes the item of the menu, or the one that the keys mean.
    pub(super) fn remove_block(
        &mut self,
        _: &RemoveBlock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let of_menu = match self.menu.take() {
            Some(Menu::Block { item, home, .. }) => home.map(|home| (item, home)),
            _ => None,
        };
        cx.notify();
        if self.settings_open || self.sign_in != SignInPanel::Closed {
            return;
        }
        let item = of_menu.as_ref().map(|(item, _)| item);
        if self.acts_on_many(item, cx) {
            return self.remove_selected(cx);
        }
        let mouse = Some(window.mouse_position());
        match of_menu.or_else(|| self.item_to_remove(mouse, cx)) {
            Some((item, home)) => self.take_out(item, home, cx),
            None if self.target(mouse, cx).is_none() => {
                self.tell("Put the mouse on a block first", cx);
            }
            None => self.tell("You can remove blocks only from your own channels", cx),
        }
    }

    fn take_out(&mut self, item: Arc<Item>, channel: Item, cx: &mut Context<Self>) {
        let key = item.key();
        if let Some(number) = key.draft_number() {
            let made = self.links.find(number);
            if made.is_some_and(|made| made.there) {
                self.unlink(number, cx);
            }
            return;
        }
        let place = self.place_at_home(&channel, key);
        let id = channel.id;
        self.links.forget(|made| {
            made.item.key() == key && made.channel.as_ref().is_some_and(|it| it.id == id)
        });
        self.links.next += 1;
        let number = self.links.next;
        self.links.made.push(Made {
            was: true,
            place,
            there: true,
            on_server: true,
            ..Made::new(number, item, &channel)
        });
        self.unlink(number, cx);
    }

    /// Where the item is, if the grid shows the order of its channel.
    pub(super) fn place_at_home(&self, channel: &Item, key: Key) -> Option<Where> {
        let is_here = channel.slug == self.slug && self.block_order() == BlockOrder::Channel;
        is_here.then(|| self.channel.place_of(key)).flatten()
    }

    /// Shows the changes that the server does not have in the open channel.
    pub(super) fn show_edits(&mut self, cx: &mut Context<Self>) {
        let made = self.links.made.iter();
        let made = made.filter(|made| self.is_here(made) && made.there != made.on_server);
        let mut made: Vec<_> = made.collect();
        made.sort_unstable_by_key(|made| made.turn);
        let edits = made.iter().filter_map(|made| self.edit(made, made.there));
        let edits = edits.collect();
        self.channel.set_edits(edits);
        if self.search.is_none() && self.block_is_open(cx) {
            match self.channel.len() {
                0 => self.leave_block(cx),
                count => self.at = self.at.min(count - 1),
            }
            self.find_block(cx);
        }
    }

    fn is_here(&self, made: &Made) -> bool {
        let channel = made.channel.as_ref();
        channel.is_some_and(|channel| channel.slug.is_some() && channel.slug == self.slug)
    }

    /// What a change does in the grid. There is nothing if its place is not
    /// known: then the grid shows it after the answer of the server.
    fn edit(&self, made: &Made, there: bool) -> Option<Edit> {
        if let Some((from, to)) = &made.moves {
            // The other orders have nothing to do with the place.
            let to = if there { to } else { from };
            let is_here = self.block_order() == BlockOrder::Channel;
            return is_here.then(|| Edit::Move(made.item.key(), to.clone()));
        }
        if !there {
            return Some(Edit::Remove(made.item.key()));
        }
        let place = match self.block_order() {
            BlockOrder::Channel if made.was => made.place.clone()?,
            BlockOrder::Channel | BlockOrder::Newest => Where::Top,
            BlockOrder::Oldest => Where::Bottom,
        };
        Some(Edit::Put(made.item.clone(), place))
    }

    pub(super) fn can_connect(&self, item: &Arc<Item>) -> Option<Arc<Item>> {
        // A block without a number is one that Ashlar cannot read.
        let is_block = item.is_block() && item.id != 0;
        (is_block && self.sidebar.is_some()).then(|| item.clone())
    }

    /// The place in the list of the block below this point of the window.
    fn item_below(&self, at: Point<Pixels>) -> Option<usize> {
        let x = at.x.as_f32() - self.sidebar_width() - MARGIN;
        let y = at.y.as_f32() - self.above();
        if y < 0.0 {
            return None;
        }
        let (grid, items, top) = (self.grid, self.space.items, self.scroll_top());
        self.visible.clone().find(|&index| {
            let left = grid.column_of(index, items) as f32 * (grid.cell + GAP);
            let top = grid.top_of(index, items) - top;
            (left..left + grid.cell).contains(&x)
                && (top..top + grid.cell + grid.caption).contains(&y)
        })
    }

    /// Opens the panel for the selected blocks.
    pub(super) fn pick_for_many(
        &mut self,
        items: Vec<Arc<Item>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(first) = items.first() else { return };
        // No change has the number 0, so nothing finds this item.
        let item = Arc::new(Item {
            id: 0,
            ..Item::clone(first)
        });
        let channels = Channels {
            all: self.my_channels(cx),
            recent: self.links.recent.clone(),
            there: HashSet::new(),
        };
        let title = format!("{} blocks", items.len()).into();
        let picker = cx.new(|cx| Picker::new(title, channels, cx));
        self.show_picker(picker, item, window, cx);
        self.links.many = items;
    }

    pub(super) fn open_picker(
        &mut self,
        item: Arc<Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.is_some() || self.links.picker.is_some() {
            self.close_palette(window, cx);
        }
        self.engine.find_my_channels(item.id);
        self.links.found = None;
        let title = item.title.clone().or_else(|| item.text.clone());
        let title = title.map_or("This block".into(), SharedString::from);
        let channels = self.channels_for(&item, cx);
        let picker = cx.new(|cx| Picker::new(title, channels, cx));
        self.show_picker(picker, item, window, cx);
    }

    /// Opens the panel for new blocks, with one channel selected.
    pub(super) fn pick_channels(
        &mut self,
        pieces: Vec<Piece>,
        first: Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(piece) = pieces.first() else {
            return;
        };
        // No change has this number, so nothing finds this item.
        let item = Arc::new(piece.draft(0));
        let title = match pieces.len() {
            1 => {
                let title = item.title.clone().or_else(|| item.text.clone());
                title.map_or("New block".into(), SharedString::from)
            }
            count => format!("{count} files").into(),
        };
        let channels = self.channels_for(&item, cx);
        let picker = cx.new(|cx| Picker::for_new(title, channels, first, cx));
        self.show_picker(picker, item, window, cx);
        self.links.pieces = pieces;
    }

    fn show_picker(
        &mut self,
        picker: Entity<Picker>,
        item: Arc<Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(
            &picker,
            window,
            |this, _, picked: &Picked, window, cx| match picked {
                Picked::Choices(choices) => this.choose(choices, window, cx),
                Picked::Remove(channel) => {
                    if let Some((_, item)) = &this.links.picker {
                        this.take_out(item.clone(), channel.clone(), cx);
                    }
                }
                Picked::Nothing => this.leave_palette(window, cx),
            },
        )
        .detach();
        self.before_palette = window.focused(cx);
        window.focus(&picker.focus_handle(cx), cx);
        self.links.picker = Some((picker, item));
        cx.notify();
    }

    fn channels_for(&self, item: &Item, cx: &gpui::App) -> Channels {
        let all = self.my_channels(cx);
        let found = self.links.found.as_ref();
        let found = found.filter(|(block, _)| *block == item.id);
        let found = found.map(|(_, channels)| channels.clone());
        let mut there: HashSet<u64> = found.unwrap_or_default().into_iter().collect();
        // The block came from this channel.
        let list = self.list();
        let index = (0..list.len()).find(|index| {
            let here = list.item(*index);
            here.is_some_and(|here| here.id == item.id && here.kind == item.kind)
        });
        if let Some(index) = index {
            let slug = self.job(index, item).slug;
            let channel = all
                .iter()
                .find(|channel| channel.slug.as_ref() == Some(&slug));
            there.extend(channel.map(|channel| channel.id));
        }
        for made in self.links.of_item(item.key()) {
            let Some(channel) = &made.channel else {
                continue;
            };
            match made.there {
                true => there.insert(channel.id),
                false => there.remove(&channel.id),
            };
        }
        Channels {
            all,
            recent: self.links.recent.clone(),
            there,
        }
    }

    /// Gives the panel the new state of the channels.
    pub(super) fn refresh_picker(&mut self, cx: &mut Context<Self>) {
        if let Some((picker, item)) = &self.links.picker {
            let channels = self.channels_for(item, cx);
            let picker = picker.clone();
            picker.update(cx, |picker, cx| picker.set_channels(channels, cx));
        }
    }

    /// The panel shows the small image of its block.
    pub(super) fn prepare_picker(&mut self, cx: &mut Context<Self>) {
        if let Some((picker, item)) = &self.links.picker {
            let thumb = item.thumb.as_ref();
            let image = thumb.and_then(|thumb| self.thumbs.draw(ThumbKey::new(&thumb.url)));
            picker.update(cx, |picker, _| picker.image = image);
        }
    }

    /// The user selected the channels in the panel.
    pub(super) fn choose(
        &mut self,
        choices: &[Choice],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, item)) = self.links.picker.clone() else {
            return;
        };
        let many = std::mem::take(&mut self.links.many);
        if !many.is_empty() {
            self.close_palette(window, cx);
            self.select_nothing(cx);
            return self.connect_many(&many, choices, None, cx);
        }
        let pieces = std::mem::take(&mut self.links.pieces);
        if !pieces.is_empty() {
            let channels = choices.iter().filter_map(|choice| match choice {
                Choice::Channel(channel) => Some(channel.clone()),
                Choice::New { .. } => None,
            });
            let channels: Vec<Item> = channels.collect();
            self.close_palette(window, cx);
            return self.add(pieces, &channels, cx);
        }
        let group = self.links.next + 1;
        let (mut count, mut problem) = (0, None);
        // One block of a selection goes the same way.
        self.select_nothing(cx);
        for choice in choices {
            match self.connect_to(&item, choice.clone(), group, cx) {
                Ok(()) => count += 1,
                Err(text) => problem = Some(text),
            }
        }
        match (count, problem) {
            (0, Some(problem)) => return self.tell(problem, cx),
            (0 | 1, _) => {}
            _ => self.offer_undo(format!("Connected to {count} channels"), cx),
        }
        self.close_palette(window, cx);
    }

    /// Connects the item to one channel. The error says why this is not
    /// necessary.
    fn connect_to(
        &mut self,
        item: &Arc<Item>,
        choice: Choice,
        group: u64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (channel, title, visibility) = match choice {
            Choice::Channel(channel) => {
                let title = channel.title.clone().unwrap_or_default();
                if self.channels_for(item, cx).there.contains(&channel.id) {
                    return Err(format!("Already in {title}"));
                }
                let visibility = channel.visibility;
                (Some(channel), title, visibility)
            }
            Choice::New { title, visibility } => {
                let waits = |made: &Made| made.channel.is_none() && made.there;
                let mut made = self.links.made.iter();
                if made.any(|made| waits(made) && *made.title == *title) {
                    return Err(format!("Are.na makes {title} now"));
                }
                (None, title.into(), visibility)
            }
        };
        // The same change can be on the server after a lost answer.
        let is_same = |made: &Made| {
            let same_channel = match (&made.channel, &channel) {
                (Some(old), Some(new)) => old.id == new.id,
                _ => made.is_new && *made.title == *title,
            };
            made.item.key() == item.key() && !made.there && same_channel
        };
        let mut old = self.links.made.iter().filter(|made| is_same(made));
        let unsure = old.any(|made| made.unsure);
        self.links.forget(is_same);

        self.links.next += 1;
        let number = self.links.next;
        self.links.made.push(Made {
            number,
            group,
            is_many: false,
            piece: None,
            after: None,
            moves: None,
            turn: 0,
            item: item.clone(),
            was: false,
            place: None,
            is_new: channel.is_none(),
            born: None,
            channel,
            title,
            visibility,
            there: false,
            on_server: false,
            unsure: false,
        });
        // The answer of the server says where the block is. Without it, the
        // engine must ask first.
        let known = self.links.found.as_ref();
        let known = known.is_some_and(|(block, _)| *block == item.id);
        self.link(number, !known || unsure, cx);
        Ok(())
    }

    /// Shows the connection, and sends it to the server.
    fn link(&mut self, number: u64, check: bool, cx: &mut Context<Self>) {
        if self.send_shift(number, false) {
            self.show_link(number, true, cx);
            return self.offer_undo("Moved".into(), cx);
        }
        let silent = self.links.silent;
        let Some(made) = self.links.find(number) else {
            return;
        };
        let to = made.target();
        let what = match made.channel {
            Some(_) if made.piece.is_some() => "Added to",
            Some(_) if made.was => "Put back into",
            Some(_) => "Connected to",
            None => "Created and connected to",
        };
        let text = format!("{what} {}", made.title);
        let was = made.was;
        if let (Some(piece), Some(channel)) = (made.piece.clone(), made.channel.clone()) {
            if let Some(addition) = self.addition(number, piece, &channel, check) {
                self.engine.add(addition);
            }
            self.show_link(number, true, cx);
            for other in self.links.that_wait_for(number) {
                self.show_link(other, true, cx);
            }
            return self.offer_undo(text, cx);
        }
        let link = Link {
            number,
            item: made.item.key(),
            to,
            check,
            // The feed must not tell about an undo.
            silent: silent || was,
        };
        self.engine.connect(link);
        self.show_link(number, true, cx);
        if was {
            self.tell(text, cx);
        } else {
            self.offer_undo(text, cx);
        }
    }

    /// Sends a change of many to the server. The screen shows it already.
    pub(super) fn dispatch(&mut self, number: u64, there: bool) {
        if self.send_shift(number, !there) {
            return;
        }
        let silent = self.links.silent;
        let Some(made) = self.links.find(number) else {
            return;
        };
        let item = made.item.key();
        let removal = made.channel.as_ref().filter(|_| made.was && !there);
        let removal = removal.and_then(|channel| {
            Some(Removal {
                number,
                item,
                channel: channel.id,
                slug: channel.slug.clone()?,
            })
        });
        match (removal, there) {
            (Some(removal), _) => self.engine.remove(removal),
            (None, false) => self.engine.disconnect(number),
            (None, true) => self.engine.connect(Link {
                number,
                item,
                to: made.target(),
                // The block can be in the channel, and the app does not know.
                check: !made.was || made.unsure,
                silent: silent || made.was,
            }),
        }
    }

    /// Moves an item in its channel, from one place to another one.
    pub(super) fn shift(
        &mut self,
        item: Arc<Item>,
        channel: Item,
        places: (Where, Where),
        cx: &mut Context<Self>,
    ) {
        let (key, id) = (item.key(), channel.id);
        self.links.forget(|made| {
            let is_here = made.channel.as_ref().is_some_and(|it| it.id == id);
            made.moves.is_some() && made.item.key() == key && is_here
        });
        let number = self.links.next_change();
        self.links.made.push(Made {
            moves: Some(places),
            ..Made::new(number, item, &channel)
        });
        self.link(number, false, cx);
    }

    /// Sends a move, or its undo. Gives false for another change.
    fn send_shift(&mut self, number: u64, back: bool) -> bool {
        let Some(made) = self.links.find(number) else {
            return false;
        };
        let (Some((from, to)), Some(channel)) = (&made.moves, &made.channel) else {
            return false;
        };
        self.engine.shift(Shift {
            number,
            item: made.item.key(),
            channel: channel.id,
            slug: channel.slug.clone().unwrap_or_default(),
            to: if back { from.clone() } else { to.clone() },
            back,
        });
        true
    }

    /// The answer to a move.
    pub(super) fn take_shift(
        &mut self,
        number: u64,
        back: bool,
        result: Result<(), Refusal>,
        cx: &mut Context<Self>,
    ) {
        if self.waits_for_limit(number, result.as_ref().err(), cx) {
            return;
        }
        match result {
            Ok(()) => {
                self.settle(number, !back, cx);
                self.offer_failed(cx);
            }
            Err(refusal) => {
                if refusal == Refusal::NoConnection {
                    // It possibly moved, so the pages say where it is.
                    self.channel.mark_stale();
                    self.open = self.engine.renew();
                }
                match back {
                    true => self.take_unlink(number, Err(refusal), cx),
                    false => self.take_refusal(number, refusal, cx),
                }
            }
        }
    }

    pub(super) fn offer_undo(&mut self, text: String, cx: &mut Context<Self>) {
        self.tell_with(text, Some(Act::Undo), Some(UNDO_TIME), cx);
    }

    /// Sends new blocks for these channels to the server, as one step. The
    /// server makes each block in the first channel.
    pub(super) fn make(&mut self, pieces: Vec<Piece>, channels: &[Item], cx: &mut Context<Self>) {
        let Some((first, others)) = channels.split_first() else {
            return;
        };
        let group = self.links.next + 1;
        for piece in pieces {
            let number = self.links.next_change();
            let item = Arc::new(piece.draft(number));
            self.links.made.push(Made {
                group,
                piece: Some(piece),
                ..Made::new(number, item.clone(), first)
            });
            for channel in others {
                let other = self.links.next_change();
                self.links.made.push(Made {
                    group,
                    after: Some(number),
                    ..Made::new(other, item.clone(), channel)
                });
            }
            self.link(number, false, cx);
        }
    }

    /// The other channels of a new block, for the engine.
    pub(super) fn links_after(&self, number: u64) -> Vec<Link> {
        let made = self.links.made.iter();
        let made = made.filter(|made| made.after == Some(number));
        made.map(|made| Link {
            number: made.number,
            item: made.item.key(),
            to: made.target(),
            // The block is new, so no other channel has it.
            check: false,
            silent: self.links.silent,
        })
        .collect()
    }

    /// The server made the block. The user can take it back before this.
    pub(super) fn take_new_block(&mut self, number: u64, item: Item, cx: &mut Context<Self>) {
        let item = Arc::new(item);
        // The engine sends the connections to the other channels now.
        for other in self.links.that_wait_for(number) {
            if let Some(made) = self.links.find(other) {
                (made.item, made.after) = (item.clone(), None);
            }
        }
        if let Some(made) = self.links.find(number) {
            made.item = item;
            self.settle(number, true, cx);
            self.offer_failed(cx);
        }
    }

    /// The answer to a change of many is here. True if the change goes to the
    /// server again after the limit.
    fn waits_for_limit(
        &mut self,
        number: u64,
        refusal: Option<&Refusal>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(job) = self.batch.land(number) else {
            return false;
        };
        if let Some(Refusal::Limit(wait)) = refusal {
            self.batch.put_back(job);
            self.wait_for_limit(*wait, cx);
            return true;
        }
        if let Some(refusal) = refusal {
            self.fail_batch(refusal, cx);
        }
        // The next changes go after the work for this answer.
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = this.update(cx, |this, cx| this.pump(cx));
        });
        false
    }

    /// The server did not take a change.
    pub(super) fn take_refusal(&mut self, number: u64, refusal: Refusal, cx: &mut Context<Self>) {
        if let Some(made) = self.links.find(number) {
            made.unsure = true;
            // The user can take it back before this answer.
            if made.there {
                self.show_link(number, false, cx);
                for other in self.links.that_wait_for(number) {
                    self.show_link(other, false, cx);
                }
                self.fail(number, refusal, cx);
            }
        }
    }

    /// Changes what the user sees of a connection.
    fn show_link(&mut self, number: u64, there: bool, cx: &mut Context<Self>) {
        self.show_links(&[number], there, cx);
    }

    /// The same for many, but the grid gets all of them at once.
    pub(super) fn show_links(&mut self, numbers: &[u64], there: bool, cx: &mut Context<Self>) {
        let mut is_new = false;
        for number in numbers {
            is_new |= self.mark_link(*number, there, cx);
        }
        if is_new {
            self.find_recent();
            self.show_edits(cx);
            self.refresh_picker(cx);
            cx.notify();
        }
    }

    fn mark_link(&mut self, number: u64, there: bool, cx: &mut Context<Self>) -> bool {
        self.links.turns += 1;
        let turn = self.links.turns;
        let Some(made) = self.links.find(number).filter(|made| made.there != there) else {
            return false;
        };
        (made.there, made.turn) = (there, turn);
        let key = made.item.key();
        let channel = made.channel.clone().filter(|_| made.moves.is_none());
        if let Some(channel) = channel {
            let by = if there { 1 } else { -1 };
            if let Some(sidebar) = &self.sidebar {
                sidebar.update(cx, |sidebar, cx| sidebar.add(channel.id, by, cx));
            }
            if !key.is_channel {
                self.viewer.update(cx, |viewer, cx| {
                    viewer.put_channel(key.id, &channel, there, cx);
                });
            }
        }
        true
    }

    /// The channels of the connections that are there, the last one first.
    fn find_recent(&mut self) {
        let made = self.links.connections().rev();
        let made = made.filter(|made| made.there && !made.was && made.piece.is_none());
        let made = made.filter_map(|made| Some(made.channel.as_ref()?.id));
        let mut recent: Vec<u64> = Vec::new();
        for channel in made.chain(self.links.old.iter().copied()) {
            if recent.len() < RECENT && !recent.contains(&channel) {
                recent.push(channel);
            }
        }
        if self.links.recent != recent {
            self.engine.save_recent_channels(recent.clone());
            self.links.recent = recent;
        }
    }

    /// Takes back the last change.
    pub(super) fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        let made = self.links.made.iter();
        let made = made.filter(|made| made.there != made.was);
        let last = made.clone().max_by_key(|made| made.turn);
        if let Some(last) = last.filter(|last| last.is_many) {
            return self.undo_many(last.group, cx);
        }
        let group = last.map(|last| last.group);
        let group = made.filter(|made| Some(made.group) == group);
        let group: Vec<u64> = group.map(|made| made.number).collect();
        match last.map(|made| (made.number, made.was)) {
            Some((number, false)) if group.len() < 2 => self.unlink(number, cx),
            Some((_, false)) => {
                let text = self.undone(&group);
                for number in group {
                    // The other channels of a new block go with the first one.
                    if self.links.find(number).is_some_and(|made| made.there) {
                        self.unlink(number, cx);
                    }
                }
                self.tell(text, cx);
            }
            Some((number, true)) => {
                self.links.failed.retain(|failed| *failed != number);
                self.link(number, false, cx);
            }
            None => self.tell("There is no change to undo", cx),
        }
    }

    /// What the undo of a step with many changes does, in words.
    pub(super) fn undone(&self, group: &[u64]) -> String {
        let made = self.links.made.iter();
        let made = made.filter(|made| group.contains(&made.number));
        let items: HashSet<Key> = made.clone().map(|made| made.item.key()).collect();
        let place = |made: &Made| (made.channel.as_ref().map(|it| it.id), made.title.clone());
        let channels: HashSet<_> = made.clone().map(place).collect();
        let mut text = match (items.len(), channels.len()) {
            (1, channels) => format!("Removed from {channels} channels"),
            (items, 1) => format!("Removed {items} blocks"),
            (items, channels) => format!("Removed {items} blocks from {channels} channels"),
        };
        if made.clone().any(|made| made.is_new) {
            text += ". The new channels stay.";
        } else if items.len() == 1
            && made
                .clone()
                .any(|made| made.piece.is_some() && made.on_server)
        {
            text += ". The block stays on Are.na, without a channel.";
        }
        text
    }

    fn unlink(&mut self, number: u64, cx: &mut Context<Self>) {
        self.links.failed.retain(|failed| *failed != number);
        if self.send_shift(number, true) {
            self.show_link(number, false, cx);
            return self.tell("Moved back", cx);
        }
        let Some(made) = self.links.find(number) else {
            return;
        };
        let mut text = format!("Removed from {}", made.title);
        if made.is_new {
            text += ". The new channel stays.";
        } else if made.piece.is_some() && made.on_server {
            text += ". The block stays on Are.na, without a channel.";
        }
        let was = made.was;
        // The engine does not know the connection of a new block.
        let is_removal = was || made.piece.is_some();
        let removal = made.channel.as_ref().filter(|_| is_removal);
        let removal = removal.and_then(|channel| {
            Some(Removal {
                number,
                item: made.item.key(),
                channel: channel.id,
                slug: channel.slug.clone()?,
            })
        });
        match removal {
            Some(removal) => self.engine.remove(removal),
            None => self.engine.disconnect(number),
        }
        self.show_link(number, false, cx);
        // The server can have the block before the UI knows it.
        for other in self.links.that_wait_for(number) {
            self.engine.disconnect(other);
            self.show_link(other, false, cx);
        }
        self.ask_search(false, cx);
        if was {
            self.offer_undo(text, cx);
        } else {
            self.tell(text, cx);
        }
    }

    /// The answer to a connection.
    pub(super) fn take_link(
        &mut self,
        number: u64,
        channel: Option<Item>,
        result: Linking,
        cx: &mut Context<Self>,
    ) {
        let refusal = match &result {
            Linking::Failed(refusal) => Some(refusal),
            _ => None,
        };
        if self.waits_for_limit(number, refusal, cx) {
            return;
        }
        let Some(made) = self.links.find(number) else {
            return;
        };
        if let Some(mut channel) = channel {
            // The new channel is in no list until now.
            channel.count = 0;
            made.channel = Some(channel.clone());
            made.born = Some(Instant::now());
            let there = std::mem::take(&mut made.there);
            if let Some(sidebar) = &self.sidebar {
                sidebar.update(cx, |sidebar, cx| sidebar.put(channel, cx));
            }
            if there {
                self.show_link(number, true, cx);
            }
            self.fill_new_channel(number, cx);
        }
        let Some(made) = self.links.find(number) else {
            return;
        };
        match result {
            Linking::WasThere if made.was => self.settle(number, true, cx),
            Linking::Done => {
                self.settle(number, true, cx);
                self.offer_failed(cx);
            }
            Linking::WasThere => {
                let (block, title) = (made.item.id, made.title.clone());
                let is_many = made.is_many;
                let channel = made.channel.clone();
                self.show_link(number, false, cx);
                self.links.made.retain(|made| made.number != number);
                if let Some(channel) = channel {
                    let found = self.links.found.as_mut();
                    if let Some((_, found)) = found.filter(|(id, _)| *id == block) {
                        found.push(channel.id);
                    }
                    self.viewer.update(cx, |viewer, cx| {
                        viewer.put_channel(block, &channel, true, cx);
                    });
                }
                self.refresh_picker(cx);
                match is_many {
                    true => self.batch.was_there(),
                    false => self.tell(format!("Already in {title}"), cx),
                }
            }
            Linking::Failed(refusal) => self.take_refusal(number, refusal, cx),
        }
    }

    /// The answer to an undo.
    pub(super) fn take_unlink(
        &mut self,
        number: u64,
        result: Result<(), Refusal>,
        cx: &mut Context<Self>,
    ) {
        if self.waits_for_limit(number, result.as_ref().err(), cx) {
            return;
        }
        let Some(made) = self.links.find(number) else {
            return;
        };
        match result {
            Ok(()) => {
                self.settle(number, false, cx);
                self.offer_failed(cx);
            }
            Err(refusal) => {
                if made.on_server && !made.there {
                    self.show_link(number, true, cx);
                    self.ask_search(false, cx);
                    self.fail(number, refusal, cx);
                }
            }
        }
    }

    /// The server has the change now. The open channel has another list of
    /// blocks there, and the answers from before the change are old.
    fn settle(&mut self, number: u64, there: bool, cx: &mut Context<Self>) {
        let Some(made) = self.links.find(number) else {
            return;
        };
        made.on_server = there;
        let made = self.links.made.iter().find(|made| made.number == number);
        if let Some(made) = made.filter(|made| self.is_here(made)) {
            match self.edit(made, there) {
                Some(edit) => self.channel.commit(&edit),
                None => self.channel.mark_stale(),
            }
            self.open = self.engine.renew();
        }
        self.show_edits(cx);
        self.ask_search(false, cx);
        cx.notify();
    }

    pub(super) fn take_my_channels(
        &mut self,
        block: u64,
        channels: Vec<u64>,
        cx: &mut Context<Self>,
    ) {
        let picker = self.links.picker.as_ref();
        if picker.is_some_and(|(_, item)| item.id == block) {
            self.links.found = Some((block, channels));
            self.refresh_picker(cx);
        }
    }

    fn fail(&mut self, number: u64, refusal: Refusal, cx: &mut Context<Self>) {
        self.links.failed.push(number);
        let act = match refusal {
            Refusal::NoAccess => Act::NewToken,
            _ => Act::TryAgain,
        };
        let text = format!("{}: {}", self.failure(), reason(refusal));
        self.tell_with(text, Some(act), None, cx);
    }

    /// What did not work, in words.
    fn failure(&self) -> String {
        let failed = &self.links.failed;
        let made = self.links.made.iter();
        let mut made = made.filter(|made| failed.contains(&made.number));
        match (failed.len(), made.next()) {
            (1, Some(made)) if made.moves.is_some() => format!("Not moved in {}", made.title),
            (1, Some(made)) if made.on_server => format!("Not removed from {}", made.title),
            (1, Some(made)) if made.was => format!("Not put back into {}", made.title),
            (1, Some(made)) if made.piece.is_some() => format!("Not added to {}", made.title),
            (1, Some(made)) => format!("Not connected to {}", made.title),
            (count, _) => format!("{count} changes are not on Are.na"),
        }
    }

    /// Sends the changes that did not work again.
    pub(super) fn try_again(&mut self, cx: &mut Context<Self>) {
        self.note = None;
        let (many, failed) = std::mem::take(&mut self.links.failed)
            .into_iter()
            .partition::<Vec<_>, _>(|number| {
                self.links.find(*number).is_some_and(|made| made.is_many)
            });
        self.send_again(many, cx);
        for number in failed {
            match self.links.find(number).map(|made| made.on_server) {
                Some(true) => self.unlink(number, cx),
                Some(false) => self.link(number, true, cx),
                None => {}
            }
        }
        cx.notify();
    }

    /// The user closed the note, so the changes are not necessary.
    pub(super) fn forget_failed(&mut self) {
        self.links.failed.clear();
        self.batch.forget_later();
    }

    /// The token can possibly only read.
    pub(super) fn ask_for_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note = None;
        self.park_form();
        if self.has_panel() {
            self.close_palette(window, cx);
        }
        self.open_sign_in(&SignIn, window, cx);
        self.needs_write = true;
    }

    /// Shows again that changes are not on the server: there is a new token,
    /// or another change worked.
    pub(super) fn offer_failed(&mut self, cx: &mut Context<Self>) {
        if !self.links.failed.is_empty() {
            let text = self.failure();
            self.tell_with(text, Some(Act::TryAgain), None, cx);
        }
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use ashlar_core::Kind;

    use super::super::tests::*;
    use super::*;
    use crate::browser::OpenSearch;
    use ashlar_core::{Account, ConnectionOrder, Event};
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    const UNDO: &str = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };

    fn hover(name: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(name).expect(name).center();
        cx.simulate_mouse_move(at, None, Modifiers::default());
    }

    fn press(name: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(name).expect(name).center();
        cx.simulate_click(at, Modifiers::default());
    }

    fn note(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> (String, Option<Act>) {
        browser.read_with(cx, |b, _| {
            let note = b.note.as_ref();
            note.map_or_else(Default::default, |note| (note.text(), note.act))
        })
    }

    /// The rows of the panel, or nothing when it is closed.
    fn rows(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Vec<String> {
        browser.read_with(cx, |b, cx| {
            let picker = b.links.picker.as_ref();
            picker.map_or_else(Vec::new, |(picker, _)| picker.read(cx).labels(cx))
        })
    }

    /// The number of blocks of a channel in the sidebar.
    fn count(browser: &Entity<Browser>, id: u64, cx: &mut VisualTestContext) -> Option<u32> {
        browser.read_with(cx, |b, cx| {
            let channels = b.sidebar.as_ref()?.read(cx).channels();
            Some(channels.iter().find(|channel| channel.id == id)?.count)
        })
    }

    fn last(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> u64 {
        browser.read_with(cx, |b, _| b.links.next)
    }

    fn answer(
        browser: &Entity<Browser>,
        number: u64,
        channel: Option<Item>,
        result: Linking,
        cx: &mut VisualTestContext,
    ) {
        let event = Event::Linked {
            number,
            channel,
            result,
        };
        give(browser, event, cx);
    }

    /// A channel with an image and a text, and the mouse on the text.
    fn grid(cx: &mut TestAppContext) -> (Entity<Browser>, &mut VisualTestContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("https://www.are.na/ana/some-channel", cx);
        fill_kinds(
            &browser,
            &[Kind::Image, Kind::Text, Kind::Channel],
            3,
            1,
            cx,
        );
        hover("block-1", cx);
        (browser, cx)
    }

    #[gpui::test]
    fn a_key_connects_the_block_below_the_mouse(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        cx.simulate_keystrokes("k");
        assert_eq!(rows(&browser, cx).len(), 40);
        let block = browser.read_with(cx, |b, _| b.links.picker.as_ref().unwrap().1.id);
        assert_eq!(block, 101);
        // The key is a letter in the field.
        cx.simulate_input("k");
        assert_eq!(rows(&browser, cx), ["+ Private"]);
        cx.simulate_keystrokes("backspace");
        cx.simulate_input("channel 7");
        cx.simulate_keystrokes("enter");
        assert!(rows(&browser, cx).is_empty());
        let wanted = ("Connected to Channel 7".to_owned(), Some(Act::Undo));
        assert_eq!(note(&browser, cx), wanted);
        assert_eq!(count(&browser, 7, cx), Some(2));
        answer(&browser, 1, None, Linking::Done, cx);
        assert_eq!(count(&browser, 7, cx), Some(2));

        // The last used channel is the first one now, and it has the block.
        cx.simulate_keystrokes("k");
        let list = rows(&browser, cx);
        let first = ["[Last used]", "Channel 7 ✓", "[All channels]", "Channel 0"];
        assert_eq!(list[..4], first);
        cx.simulate_input("channel 7");
        cx.simulate_keystrokes("enter");
        assert_eq!(note(&browser, cx).0, "Already in Channel 7");
        assert_eq!(count(&browser, 7, cx), Some(2));
        cx.simulate_keystrokes("escape");

        cx.simulate_keystrokes(UNDO);
        assert_eq!(note(&browser, cx).0, "Removed from Channel 7");
        assert_eq!(count(&browser, 7, cx), Some(1));
        let result = Ok(());
        give(&browser, Event::Unlinked { number: 1, result }, cx);
        assert_eq!(count(&browser, 7, cx), Some(1));
        cx.simulate_keystrokes("k");
        assert_eq!(rows(&browser, cx)[0], "Channel 0");
        cx.simulate_keystrokes("escape");
        cx.simulate_keystrokes(UNDO);
        assert_eq!(note(&browser, cx).1, None);
        assert_eq!(count(&browser, 7, cx), Some(1));
    }

    #[gpui::test]
    fn the_panel_selects_many_channels(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        cx.simulate_keystrokes("k");
        let event = Event::MyChannelsWith {
            block: 101,
            channels: vec![3],
        };
        give(&browser, event, cx);
        cx.simulate_input("channel 3");
        // A channel with the block cannot have a mark, and the text stays.
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(rows(&browser, cx)[0], "Channel 3 ✓");
        for _ in 0..9 {
            cx.simulate_keystrokes("backspace");
        }
        // With the keys: the field is empty for the next name.
        cx.simulate_input("channel 7");
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(rows(&browser, cx)[7], "Channel 7 ■");
        // With the mouse: the first box, and then a click on a row.
        press("mark-1", cx);
        assert_eq!(
            rows(&browser, cx)[..3],
            ["Channel 0", "Channel 1 ■", "Channel 2"]
        );
        hover("mark-2", cx);
        press("mark-2", cx);
        assert_eq!(rows(&browser, cx)[2], "Channel 2 ■");
        cx.simulate_keystrokes("shift-enter");
        // The mouse was on this row, and the key takes its mark away.
        assert_eq!(rows(&browser, cx)[2], "Channel 2");
        // Nothing goes to Are.na before the user says so.
        assert_eq!(last(&browser, cx), 0);
        // Enter also takes the channel that the user looked for.
        cx.simulate_input("channel 9");
        cx.simulate_keystrokes("enter");
        assert!(rows(&browser, cx).is_empty());
        let counts = |cx: &mut VisualTestContext| [0, 1, 2, 7, 9].map(|id| count(&browser, id, cx));
        assert_eq!(counts(cx), [1, 2, 1, 2, 2].map(Some));
        let wanted = ("Connected to 3 channels".to_owned(), Some(Act::Undo));
        assert_eq!(note(&browser, cx), wanted);
        for number in 1..=3 {
            answer(&browser, number, None, Linking::Done, cx);
        }
        // One undo takes back all of them.
        cx.simulate_keystrokes(UNDO);
        assert_eq!(counts(cx), [1; 5].map(Some));
        assert_eq!(note(&browser, cx).0, "Removed from 3 channels");
        cx.simulate_keystrokes(UNDO);
        assert_eq!(note(&browser, cx).1, None);
    }

    #[gpui::test]
    fn a_mark_does_not_connect_by_itself(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        cx.simulate_keystrokes("k");
        press("mark-4", cx);
        // The mouse is on another row, but the user did not select it.
        cx.simulate_keystrokes("down down");
        press("picker-go", cx);
        assert_eq!(note(&browser, cx).0, "Connected to Channel 4");
        assert_eq!(last(&browser, cx), 1);
        hover("block-1", cx);
        cx.simulate_keystrokes("k");
        press("mark-6", cx);
        // A click outside closes only the panel.
        cx.simulate_click(
            gpui::point(gpui::px(100.0), gpui::px(60.0)),
            Modifiers::default(),
        );
        assert!(rows(&browser, cx).is_empty());
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
        assert_eq!(last(&browser, cx), 1);
        // A new channel and one that exists.
        hover("block-1", cx);
        cx.simulate_keystrokes("k");
        cx.simulate_input("Seats");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("seats");
        assert_eq!(rows(&browser, cx), ["+ Private ■"]);
        for _ in 0..5 {
            cx.simulate_keystrokes("backspace");
        }
        cx.simulate_input("channel 8");
        cx.simulate_keystrokes("enter");
        assert_eq!(note(&browser, cx).0, "Connected to 2 channels");
        assert_eq!(last(&browser, cx), 3);
        cx.simulate_keystrokes(UNDO);
        let text = "Removed from 2 channels. The new channels stay.";
        assert_eq!(note(&browser, cx).0, text);
    }

    #[gpui::test]
    fn a_new_name_makes_a_channel(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        cx.simulate_keystrokes("k");
        cx.simulate_input("Seats");
        cx.simulate_keystrokes("tab");
        assert_eq!(rows(&browser, cx), ["+ Closed"]);
        cx.simulate_keystrokes("shift-tab shift-tab");
        assert_eq!(rows(&browser, cx), ["+ Public"]);
        press("see-Private", cx);
        assert_eq!(rows(&browser, cx), ["+ Private"]);
        cx.simulate_keystrokes("enter");
        assert_eq!(note(&browser, cx).0, "Created and connected to Seats");
        cx.simulate_keystrokes("k");
        // The same name again must not make a second channel.
        cx.simulate_input("Seats");
        cx.simulate_keystrokes("enter");
        assert_eq!(note(&browser, cx).0, "Are.na makes Seats now");
        assert_eq!(last(&browser, cx), 1);

        let new = |browser: &Entity<Browser>, cx: &mut VisualTestContext| {
            let mut channel = browser.read_with(cx, |b, cx| b.my_channels(cx)[0].clone());
            (channel.id, channel.count) = (900, 0);
            (channel.title, channel.slug) = (Some("Seats".into()), Some("seats".into()));
            channel
        };
        let list = browser.read_with(cx, |b, cx| b.my_channels(cx));
        let channel = new(&browser, cx);
        answer(&browser, 1, Some(channel), Linking::Done, cx);
        assert_eq!(count(&browser, 900, cx), Some(1));
        // The list of the server can be late.
        give(&browser, Event::Channels(list), cx);
        assert_eq!(count(&browser, 900, cx), Some(1));
        assert_eq!(rows(&browser, cx), ["Seats ✓"]);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(count(&browser, 900, cx), Some(0));
        let text = "Removed from Seats. The new channel stays.";
        assert_eq!(note(&browser, cx).0, text);
    }

    #[gpui::test]
    fn a_change_that_does_not_work_goes_back(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        cx.simulate_keystrokes("k");
        cx.simulate_keystrokes("enter k down enter k");
        assert_eq!(count(&browser, 0, cx), Some(2));
        // A list from before the answer has the old numbers.
        let list = browser.read_with(cx, |b, cx| b.my_channels(cx));
        let old = |mut channel: Item| {
            channel.count = 1;
            channel
        };
        let list = list.into_iter().map(old).collect();
        give(&browser, Event::Channels(list), cx);
        assert_eq!(count(&browser, 0, cx), Some(2));

        let fails = || Linking::Failed(Refusal::NoConnection);
        answer(&browser, 1, None, fails(), cx);
        assert_eq!(count(&browser, 0, cx), Some(1));
        let text = "Not connected to Channel 0: no connection to Are.na";
        assert_eq!(note(&browser, cx), (text.into(), Some(Act::TryAgain)));
        answer(&browser, 2, None, fails(), cx);
        let text = "2 changes are not on Are.na: no connection to Are.na";
        assert_eq!(note(&browser, cx).0, text);
        assert!(browser.read_with(cx, |b, _| b.links.recent.is_empty()));
        // The note stays, and does not close the panel.
        cx.executor().advance_clock(UNDO_TIME * 3);
        cx.run_until_parked();
        press("act", cx);
        assert!(!rows(&browser, cx).is_empty());
        assert_eq!(note(&browser, cx).1, Some(Act::Undo));
        assert_eq!(count(&browser, 0, cx), Some(2));
        answer(&browser, 1, None, Linking::Done, cx);

        // The user takes back what then does not work: there is nothing to say.
        cx.simulate_keystrokes(UNDO);
        answer(&browser, 2, None, fails(), cx);
        assert!(note(&browser, cx).0.starts_with("Removed from"));

        // An undo that does not work.
        cx.simulate_keystrokes(UNDO);
        assert_eq!(count(&browser, 0, cx), Some(1));
        let result = Err(Refusal::Other("a reason".into()));
        give(&browser, Event::Unlinked { number: 1, result }, cx);
        assert_eq!(count(&browser, 0, cx), Some(2));
        assert_eq!(note(&browser, cx).0, "Not removed from Channel 0: a reason");
        // Esc closes the panel, and then the note.
        cx.simulate_keystrokes("escape");
        assert!(note(&browser, cx).1.is_some());
        cx.simulate_keystrokes("escape");
        assert_eq!(note(&browser, cx).1, None);
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
    }

    #[gpui::test]
    fn a_failed_change_stays_until_the_user_closes_it(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        let fails = || Linking::Failed(Refusal::NoConnection);
        cx.simulate_keystrokes("k enter");
        answer(&browser, 1, None, fails(), cx);
        // Another change works, and the first one is still not there.
        cx.simulate_keystrokes("k");
        cx.simulate_input("channel 7");
        cx.simulate_keystrokes("enter k");
        answer(&browser, 2, None, Linking::Done, cx);
        let text = "Not connected to Channel 0";
        assert_eq!(note(&browser, cx), (text.into(), Some(Act::TryAgain)));
        // The user selects it again, so the old change is not necessary.
        cx.simulate_input("channel 0");
        cx.simulate_keystrokes("enter");
        let failed =
            |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.links.failed.len());
        assert_eq!(failed(cx), 0);
        // Two new channels are not the same change.
        cx.simulate_keystrokes("k");
        cx.simulate_input("Seats");
        cx.simulate_keystrokes("enter k");
        answer(&browser, 4, None, fails(), cx);
        cx.simulate_input("Tables");
        cx.simulate_keystrokes("enter");
        assert_eq!(failed(cx), 1);
        cx.simulate_keystrokes("k");
        cx.simulate_input("Seats");
        cx.simulate_keystrokes("enter");
        assert_eq!(failed(cx), 0);
        answer(&browser, 3, None, fails(), cx);
        assert_eq!(failed(cx), 1);
        cx.simulate_keystrokes("escape");
        assert_eq!((failed(cx), note(&browser, cx).1), (0, None));
        assert_eq!(count(&browser, 0, cx), Some(1));
        assert_eq!(count(&browser, 7, cx), Some(2));
    }

    #[gpui::test]
    fn the_server_can_have_the_connection_before(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        cx.simulate_keystrokes("k enter");
        assert_eq!(count(&browser, 0, cx), Some(2));
        answer(&browser, 1, None, Linking::WasThere, cx);
        assert_eq!(count(&browser, 0, cx), Some(1));
        assert_eq!(note(&browser, cx), ("Already in Channel 0".into(), None));
        // It is not from now, so there is nothing to undo.
        cx.simulate_keystrokes(UNDO);
        assert_eq!(count(&browser, 0, cx), Some(1));
    }

    #[gpui::test]
    fn a_token_that_can_only_read(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        cx.simulate_keystrokes("k enter");
        let refused = Linking::Failed(Refusal::NoAccess);
        answer(&browser, 1, None, refused, cx);
        assert_eq!(note(&browser, cx).1, Some(Act::NewToken));
        press("act", cx);
        assert!(browser.read_with(cx, |b, _| b.needs_write));
        // Without a new token, all is as before.
        cx.simulate_keystrokes("k");
        assert!(rows(&browser, cx).is_empty());
        paste("abcdefghij0123456789", cx);
        let signed_in = |id| Event::SignedIn {
            account: Account {
                id,
                name: "Ana".into(),
            },
            new_token: Some("t".into()),
        };
        give(&browser, signed_in(1), cx);
        let text = "Not connected to Channel 0";
        assert_eq!(note(&browser, cx), (text.into(), Some(Act::TryAgain)));
        // The changes of another account are not there.
        give(&browser, signed_in(2), cx);
        assert!(browser.read_with(cx, |b, _| b.links.made.is_empty()));
        assert_eq!(last(&browser, cx), 1);
    }

    #[gpui::test]
    fn an_open_block_shows_its_new_channel(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        open_first(&browser, cx);
        press("block-connect", cx);
        cx.simulate_input("channel 5");
        cx.simulate_keystrokes("enter");
        assert!(shown(&browser, cx).is_some());
        // The answer to the list is from before the change.
        let event = Event::AlsoIn {
            block: 100,
            order: ConnectionOrder::Newest,
            page: 1,
            channels: Vec::new(),
            total: 0,
        };
        give(&browser, event, cx);
        assert!(cx.debug_bounds("also-0").is_some());
        cx.simulate_keystrokes(UNDO);
        assert!(cx.debug_bounds("also-0").is_none());
        // The arrow keys go to the blocks again.
        cx.simulate_keystrokes("right k");
        let block = browser.read_with(cx, |b, _| b.links.picker.as_ref().unwrap().1.id);
        assert_eq!(block, 101);
    }

    #[gpui::test]
    fn the_menu_connects_a_text(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        let right_click = |name: &'static str, cx: &mut VisualTestContext| {
            let at = cx.debug_bounds(name).expect(name).center();
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
            cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        };
        // A channel in the grid has only its link.
        right_click("block-2", cx);
        assert!(cx.debug_bounds("copy-link").is_some());
        assert!(cx.debug_bounds("connect").is_none());
        cx.simulate_keystrokes("escape");
        right_click("block-1", cx);
        assert!(cx.debug_bounds("copy-image").is_none());
        press("connect", cx);
        assert!(!rows(&browser, cx).is_empty());
        cx.dispatch_action(OpenSearch);
        assert!(rows(&browser, cx).is_empty());
        // The key is a letter in the search.
        cx.simulate_input("k");
        assert!(rows(&browser, cx).is_empty());
        // A sign-out closes all.
        cx.simulate_keystrokes("escape");
        hover("block-1", cx);
        cx.simulate_keystrokes("k enter k");
        give(&browser, Event::SignedOut, cx);
        assert!(rows(&browser, cx).is_empty());
        assert_eq!(note(&browser, cx).1, None);
    }

    const REMOVE: &str = if cfg!(target_os = "macos") {
        "cmd-backspace"
    } else {
        "delete"
    };

    /// A channel of the user with three images, a channel and a text.
    fn own_grid(cx: &mut TestAppContext) -> (Entity<Browser>, &mut VisualTestContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("c3", cx);
        let kinds = [
            Kind::Image,
            Kind::Image,
            Kind::Image,
            Kind::Channel,
            Kind::Text,
        ];
        fill_kinds(&browser, &kinds, 5, 1, cx);
        (browser, cx)
    }

    /// The numbers of the blocks in the grid.
    fn ids(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Vec<u64> {
        browser.read_with(cx, |b, _| {
            let items = (0..b.channel.len()).filter_map(|index| b.channel.item(index));
            items.map(|item| item.id).collect()
        })
    }

    fn removed(
        browser: &Entity<Browser>,
        number: u64,
        result: Result<(), Refusal>,
        cx: &mut VisualTestContext,
    ) {
        give(browser, Event::Unlinked { number, result }, cx);
    }

    #[gpui::test]
    fn a_key_removes_the_block_below_the_mouse(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        hover("block-1", cx);
        cx.simulate_keystrokes(REMOVE);
        assert_eq!(ids(&browser, cx), [100, 102, 103, 104]);
        assert_eq!(count(&browser, 3, cx), Some(0));
        let wanted = ("Removed from Channel 3".to_owned(), Some(Act::Undo));
        assert_eq!(note(&browser, cx), wanted);
        let open = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.open);
        let before = open(cx);
        removed(&browser, 1, Ok(()), cx);
        // The answers from before the change do not count, and the grid asks
        // for its page again.
        assert_ne!(open(cx), before);
        assert_eq!(ids(&browser, cx), [100, 102, 103, 104]);
        browser.read_with(cx, |b, _| assert_eq!(b.channel.wanted_pages(0..4), [1, 0]));

        cx.simulate_keystrokes(UNDO);
        assert_eq!(ids(&browser, cx), [100, 101, 102, 103, 104]);
        assert_eq!(count(&browser, 3, cx), Some(1));
        let back = ("Put back into Channel 3".to_owned(), None);
        assert_eq!(note(&browser, cx), back);
        // It is not one of the channels that the user connects to.
        assert!(browser.read_with(cx, |b, _| b.links.recent.is_empty()));
        answer(&browser, 1, None, Linking::Done, cx);
        assert_eq!(ids(&browser, cx), [100, 101, 102, 103, 104]);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(note(&browser, cx).0, "There is no change to undo");
    }

    #[gpui::test]
    fn two_removals_go_back_in_their_order(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        hover("block-1", cx);
        // The next block comes below the mouse.
        cx.simulate_keystrokes(REMOVE);
        cx.simulate_keystrokes(REMOVE);
        // This is a channel.
        cx.simulate_keystrokes(REMOVE);
        assert_eq!(ids(&browser, cx), [100, 104]);
        removed(&browser, 1, Ok(()), cx);
        let refused = Err(Refusal::Other("a reason".into()));
        removed(&browser, 2, refused, cx);
        assert_eq!(ids(&browser, cx), [100, 102, 104]);
        let text = "Not removed from Channel 3: a reason";
        assert_eq!(note(&browser, cx), (text.into(), Some(Act::TryAgain)));
        press("act", cx);
        assert_eq!(ids(&browser, cx), [100, 104]);
        removed(&browser, 3, Ok(()), cx);
        removed(&browser, 2, Ok(()), cx);
        for _ in 0..3 {
            cx.simulate_keystrokes(UNDO);
        }
        assert_eq!(ids(&browser, cx), [100, 101, 102, 103, 104]);
        // The server does not take one of them back.
        let fails = Linking::Failed(Refusal::NoConnection);
        answer(&browser, 3, None, fails, cx);
        assert_eq!(ids(&browser, cx), [100, 101, 102, 104]);
        let text = "Not put back into Channel 3: no connection to Are.na";
        assert_eq!(note(&browser, cx).0, text);
    }

    #[gpui::test]
    fn the_menu_removes_from_an_own_channel(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        let right_click = |name: &'static str, cx: &mut VisualTestContext| {
            let at = cx.debug_bounds(name).expect(name).center();
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
            cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        };
        right_click("block-3", cx);
        assert!(cx.debug_bounds("connect").is_none());
        press("remove", cx);
        assert_eq!(ids(&browser, cx), [100, 101, 102, 104]);
        // The channels of other people stay as they are.
        paste("https://www.are.na/ana/some-channel", cx);
        fill_kinds(&browser, &[Kind::Image], 1, 1, cx);
        right_click("block-0", cx);
        assert!(cx.debug_bounds("connect").is_some());
        assert!(cx.debug_bounds("remove").is_none());
        cx.simulate_keystrokes("escape");
        hover("block-0", cx);
        cx.simulate_keystrokes(REMOVE);
        let text = "You can remove blocks only from your own channels";
        assert_eq!(note(&browser, cx).0, text);
        assert_eq!(ids(&browser, cx), [100]);
        // The change is still there when the channel opens again.
        cx.simulate_keystrokes("escape");
        let kinds = [Kind::Image, Kind::Image, Kind::Image, Kind::Channel];
        fill_kinds(&browser, &kinds, 4, 1, cx);
        assert_eq!(ids(&browser, cx), [100, 101, 102]);
    }

    #[gpui::test]
    fn an_open_block_goes_out_and_the_next_one_shows(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        open_first(&browser, cx);
        let open = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            let viewer = browser.read_with(cx, |b, _| b.viewer.clone());
            viewer.read_with(cx, |viewer, _| viewer.id())
        };
        assert_eq!(open(cx), Some(100));
        cx.simulate_keystrokes(REMOVE);
        assert_eq!(open(cx), Some(101));
        cx.simulate_keystrokes("right");
        cx.simulate_keystrokes(REMOVE);
        // The next one is a channel, so the text after it shows.
        assert_eq!(open(cx), Some(104));
        cx.simulate_keystrokes(REMOVE);
        assert_eq!(open(cx), Some(101));
        cx.simulate_keystrokes(REMOVE);
        // Only the channel is there.
        assert!(!browser.read_with(cx, |b, cx| b.block_is_open(cx)));
        assert_eq!(ids(&browser, cx), [103]);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(ids(&browser, cx), [101, 103]);
    }

    #[gpui::test]
    fn the_panel_removes_a_block_from_a_channel(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        hover("block-0", cx);
        cx.simulate_keystrokes("k");
        let channels = vec![5, 3];
        let block = 100;
        give(&browser, Event::MyChannelsWith { block, channels }, cx);
        cx.simulate_input("channel 5");
        assert_eq!(rows(&browser, cx)[0], "Channel 5 ✓");
        // Enter must not remove it: the user can think that it is not there.
        cx.simulate_keystrokes("enter");
        assert_eq!(note(&browser, cx).0, "Already in Channel 5");
        cx.simulate_keystrokes("alt-enter");
        assert_eq!(note(&browser, cx).0, "Removed from Channel 5");
        assert_eq!(rows(&browser, cx)[0], "Channel 5");
        assert_eq!(ids(&browser, cx).len(), 5);
        // A channel without the block has nothing to remove.
        cx.simulate_keystrokes("alt-enter");
        assert_eq!(last(&browser, cx), 1);
        for _ in 0..9 {
            cx.simulate_keystrokes("backspace");
        }
        cx.simulate_input("channel 3");
        press("picker-remove", cx);
        assert_eq!(ids(&browser, cx), [101, 102, 103, 104]);
        assert_eq!(rows(&browser, cx)[0], "Channel 3");
        // The user connects it again: it comes to the top.
        cx.simulate_keystrokes("enter k");
        assert_eq!(ids(&browser, cx), [100, 101, 102, 103, 104]);
        removed(&browser, 1, Ok(()), cx);
        removed(&browser, 2, Ok(()), cx);
        answer(&browser, 3, None, Linking::Done, cx);
        assert_eq!(ids(&browser, cx), [100, 101, 102, 103, 104]);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(ids(&browser, cx), [101, 102, 103, 104]);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(ids(&browser, cx), [100, 101, 102, 103, 104]);
        assert!(rows(&browser, cx).contains(&"Channel 3 ✓".into()));
        cx.simulate_keystrokes(UNDO);
        assert_eq!(note(&browser, cx).0, "Put back into Channel 5");
    }

    #[gpui::test]
    fn a_guest_cannot_connect(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        give(&browser, Event::Guest, cx);
        paste("https://www.are.na/ana/some-channel", cx);
        fill_kinds(&browser, &[Kind::Text], 1, 1, cx);
        hover("block-0", cx);
        cx.simulate_keystrokes("k");
        assert!(rows(&browser, cx).is_empty());
        assert_eq!(note(&browser, cx).0, "Sign in first, to connect blocks");
    }
}

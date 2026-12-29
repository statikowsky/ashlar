//! The user connects a block to channels, and takes it back. The screen
//! shows a change at once, and the engine sends it. When the server refuses
//! it, the change goes away again and a note says why.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ashlar_core::connect::RECENT;
use ashlar_core::{Item, Kind, Link, Linking, Refusal, Target, ThumbKey, Visibility};
use gpui::prelude::*;
use gpui::{Context, Entity, Focusable, Pixels, Point, SharedString, Window};

use super::menu::{Act, Menu};
use super::{Browser, Connect, MARGIN, SignIn, SignInPanel, Undo};
use crate::picker::{Channels, Choice, Picked, Picker};
use crate::zoom::GAP;

/// A note with "Undo" stays longer than other ones.
const UNDO_TIME: Duration = Duration::from_secs(6);

/// The list of the server can be without a new channel for this time.
const LATE: Duration = Duration::from_secs(60);

/// A connection that the user made since the start of the app.
struct Made {
    /// The engine knows it by this number.
    number: u64,
    block: u64,
    /// Nothing while the server makes the channel.
    channel: Option<Item>,
    /// Ashlar made the channel for this connection.
    is_new: bool,
    /// The time when the new channel came.
    born: Option<Instant>,
    title: Arc<str>,
    visibility: Visibility,
    /// The block is in the channel, as the user sees it.
    there: bool,
    /// The same, as the server last said.
    on_server: bool,
    /// An answer was an error, so `on_server` can be wrong.
    unsure: bool,
}

#[derive(Default)]
pub struct Links {
    made: Vec<Made>,
    next: u64,
    /// The numbers of the changes that did not work.
    failed: Vec<u64>,
    /// The panel, and its block.
    pub(super) picker: Option<(Entity<Picker>, Arc<Item>)>,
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

    fn find(&mut self, number: u64) -> Option<&mut Made> {
        self.made.iter_mut().find(|made| made.number == number)
    }

    /// Adds the changes that the server does not know to its list.
    pub(super) fn correct(&self, channels: &mut Vec<Item>) {
        for made in &self.made {
            let is_late = made.born.is_some_and(|born| born.elapsed() < LATE);
            if let Some(channel) = made.channel.as_ref().filter(|_| is_late)
                && channels.iter().all(|old| old.id != channel.id)
            {
                let mut channel = channel.clone();
                let all = self.made.iter().filter(|made| made.on_server);
                let ids = all.filter_map(|made| Some(made.channel.as_ref()?.id));
                channel.count = ids.filter(|id| *id == channel.id).count() as u32;
                channels.insert(0, channel);
            }
        }
        for made in &self.made {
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
        let of_menu = match self.menu.take() {
            Some(Menu::Block { item, .. }) => Some(item),
            _ => None,
        };
        cx.notify();
        if self.settings_open || self.sign_in != SignInPanel::Closed {
            return;
        }
        if self.sidebar.is_none() {
            return self.tell("Sign in first, to connect blocks", cx);
        }
        let mouse = window.mouse_position();
        let item = of_menu.or_else(|| self.item_to_connect(Some(mouse), cx));
        match item {
            Some(item) => self.open_picker(item, window, cx),
            None => self.tell("Put the mouse on a block first", cx),
        }
    }

    /// Without `mouse`, only a block that the user opened or selected.
    pub(super) fn item_to_connect(
        &self,
        mouse: Option<Point<Pixels>>,
        cx: &gpui::App,
    ) -> Option<Arc<Item>> {
        let index = if self.block_is_open(cx) {
            Some(self.at)
        } else {
            let search = self.search.as_ref();
            let selected = search.and_then(|search| search.cursor.filter(|_| search.with_keys));
            selected.or_else(|| self.item_below(mouse?))
        };
        self.can_connect(self.list().item(index?)?)
    }

    pub(super) fn can_connect(&self, item: &Arc<Item>) -> Option<Arc<Item>> {
        // A block without a number is one that Ashlar cannot read.
        let is_block = item.kind != Kind::Channel && item.id != 0;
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

    fn open_picker(&mut self, item: Arc<Item>, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() || self.links.picker.is_some() {
            self.close_palette(window, cx);
        }
        self.engine.find_my_channels(item.id);
        self.links.found = None;
        let title = item.title.clone().or_else(|| item.text.clone());
        let title = title.map_or("This block".into(), SharedString::from);
        let channels = self.channels_for(&item, cx);
        let picker = cx.new(|cx| Picker::new(title, channels, cx));
        cx.subscribe_in(
            &picker,
            window,
            |this, _, picked: &Picked, window, cx| match picked {
                Picked::Choice(choice, stay) => {
                    this.choose(choice.clone(), *stay, window, cx);
                }
                Picked::Nothing => this.close_palette(window, cx),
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
        for made in self.links.made.iter().filter(|made| made.block == item.id) {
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

    fn choose(&mut self, choice: Choice, stay: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((picker, item)) = self.links.picker.clone() else {
            return;
        };
        let (channel, title, visibility) = match choice {
            Choice::Channel(channel) => {
                let title = channel.title.clone().unwrap_or_default();
                if self.channels_for(&item, cx).there.contains(&channel.id) {
                    return self.tell(format!("Already in {title}"), cx);
                }
                let visibility = channel.visibility;
                (Some(channel), title, visibility)
            }
            Choice::New { title, visibility } => {
                let waits = |made: &Made| made.channel.is_none() && made.there;
                let mut made = self.links.made.iter();
                if made.any(|made| waits(made) && *made.title == *title) {
                    return self.tell(format!("Are.na makes {title} now"), cx);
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
            made.block == item.id && !made.there && same_channel
        };
        let mut old = self.links.made.iter().filter(|made| is_same(made));
        let unsure = old.any(|made| made.unsure);
        let old = self.links.made.iter().filter(|made| is_same(made));
        let old: Vec<u64> = old.map(|made| made.number).collect();
        self.links.failed.retain(|failed| !old.contains(failed));

        self.links.next += 1;
        let number = self.links.next;
        self.links.made.push(Made {
            number,
            block: item.id,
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
        if stay {
            picker.update(cx, |picker, cx| picker.clear(cx));
        } else {
            self.close_palette(window, cx);
        }
    }

    /// Shows the connection, and sends it to the server.
    fn link(&mut self, number: u64, check: bool, cx: &mut Context<Self>) {
        let silent = self.links.silent;
        let Some(made) = self.links.find(number) else {
            return;
        };
        let to = match &made.channel {
            Some(channel) => Target::Channel(channel.id),
            None => Target::New {
                title: made.title.to_string(),
                visibility: made.visibility,
            },
        };
        let what = match made.channel {
            Some(_) => "Connected to",
            None => "Created and connected to",
        };
        let text = format!("{what} {}", made.title);
        let link = Link {
            number,
            block: made.block,
            to,
            check,
            silent,
        };
        self.engine.connect(link);
        self.show_link(number, true, cx);
        self.tell_with(text, Some(Act::Undo), Some(UNDO_TIME), cx);
    }

    /// Changes what the user sees of a connection.
    fn show_link(&mut self, number: u64, there: bool, cx: &mut Context<Self>) {
        let Some(made) = self.links.find(number).filter(|made| made.there != there) else {
            return;
        };
        made.there = there;
        let (block, channel) = (made.block, made.channel.clone());
        if let Some(channel) = channel {
            let by = if there { 1 } else { -1 };
            if let Some(sidebar) = &self.sidebar {
                sidebar.update(cx, |sidebar, cx| sidebar.add(channel.id, by, cx));
            }
            self.viewer.update(cx, |viewer, cx| {
                viewer.put_channel(block, &channel, there, cx);
            });
            self.find_recent();
        }
        self.refresh_picker(cx);
        cx.notify();
    }

    /// The channels of the connections that are there, the last one first.
    fn find_recent(&mut self) {
        let made = self.links.made.iter().rev().filter(|made| made.there);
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

    /// Takes back the last connection.
    pub(super) fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.links.made.iter().rev().find(|made| made.there);
        match last.map(|made| made.number) {
            Some(number) => self.unlink(number, cx),
            None => self.tell("There is no new connection to undo", cx),
        }
    }

    fn unlink(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(made) = self.links.find(number) else {
            return;
        };
        let text = match made.is_new {
            true => format!("Removed from {}. The new channel stays.", made.title),
            false => format!("Removed from {}", made.title),
        };
        self.links.failed.retain(|failed| *failed != number);
        self.engine.disconnect(number);
        self.show_link(number, false, cx);
        self.tell(text, cx);
    }

    /// The answer to a connection.
    pub(super) fn take_link(
        &mut self,
        number: u64,
        channel: Option<Item>,
        result: Linking,
        cx: &mut Context<Self>,
    ) {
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
        }
        let Some(made) = self.links.find(number) else {
            return;
        };
        match result {
            Linking::Done => {
                made.on_server = true;
                self.look_again(number);
                self.offer_failed(cx);
            }
            Linking::WasThere => {
                let (block, title) = (made.block, made.title.clone());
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
                self.tell(format!("Already in {title}"), cx);
            }
            Linking::Failed(refusal) => {
                made.unsure = true;
                // The user can take it back before this answer.
                if made.there {
                    self.show_link(number, false, cx);
                    self.fail(number, refusal, cx);
                }
            }
        }
    }

    /// The answer to an undo.
    pub(super) fn take_unlink(
        &mut self,
        number: u64,
        result: Result<(), Refusal>,
        cx: &mut Context<Self>,
    ) {
        let Some(made) = self.links.find(number) else {
            return;
        };
        match result {
            Ok(()) => {
                made.on_server = false;
                self.look_again(number);
            }
            Err(refusal) => {
                if made.on_server && !made.there {
                    self.show_link(number, true, cx);
                    self.fail(number, refusal, cx);
                }
            }
        }
    }

    /// The open channel has another list of blocks on the server.
    fn look_again(&mut self, number: u64) {
        let made = self.links.made.iter().find(|made| made.number == number);
        let channel = made.and_then(|made| made.channel.as_ref());
        if channel.is_some_and(|channel| channel.slug.is_some() && channel.slug == self.slug) {
            self.channel.mark_stale();
        }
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
        let (reason, act) = match refusal {
            Refusal::NoAccess => ("Are.na refused it".into(), Act::NewToken),
            Refusal::NoConnection => ("no connection to Are.na".into(), Act::TryAgain),
            Refusal::Other(reason) => (reason, Act::TryAgain),
        };
        let text = format!("{}: {reason}", self.failure());
        self.tell_with(text, Some(act), None, cx);
    }

    /// What did not work, in words.
    fn failure(&self) -> String {
        let failed = &self.links.failed;
        let made = self.links.made.iter();
        let mut made = made.filter(|made| failed.contains(&made.number));
        match (failed.len(), made.next()) {
            (1, Some(made)) if made.on_server => format!("Not removed from {}", made.title),
            (1, Some(made)) => format!("Not connected to {}", made.title),
            (count, _) => format!("{count} changes are not on Are.na"),
        }
    }

    /// Sends the changes that did not work again.
    pub(super) fn try_again(&mut self, cx: &mut Context<Self>) {
        self.note = None;
        for number in std::mem::take(&mut self.links.failed) {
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
    }

    /// The token can possibly only read.
    pub(super) fn ask_for_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note = None;
        if self.palette.is_some() || self.links.picker.is_some() {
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
    use super::super::tests::*;
    use super::*;
    use crate::browser::OpenSearch;
    use ashlar_core::{Account, Event};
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
            picker.map_or_else(Vec::new, |(picker, _)| picker.read(cx).labels())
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
    fn the_panel_can_stay_for_more_channels(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        cx.simulate_keystrokes("k");
        let event = Event::MyChannelsWith {
            block: 101,
            channels: vec![3],
        };
        give(&browser, event, cx);
        cx.simulate_input("channel 3");
        assert_eq!(rows(&browser, cx)[0], "Channel 3 ✓");
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(note(&browser, cx).0, "Already in Channel 3");
        for _ in 0..9 {
            cx.simulate_keystrokes("backspace");
        }
        cx.simulate_keystrokes("shift-enter");
        // The field is empty again, and the panel shows the change.
        assert_eq!(
            rows(&browser, cx)[..4],
            ["[Last used]", "Channel 0 ✓", "[All channels]", "Channel 1"]
        );
        // Enter does not select a channel that has the block.
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(rows(&browser, cx)[1..3], ["Channel 1 ✓", "Channel 0 ✓"]);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(rows(&browser, cx)[1], "Channel 0 ✓");
        // A click outside closes only the panel.
        cx.simulate_click(
            gpui::point(gpui::px(100.0), gpui::px(60.0)),
            Modifiers::default(),
        );
        assert!(rows(&browser, cx).is_empty());
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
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
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(note(&browser, cx).0, "Created and connected to Seats");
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
        cx.simulate_keystrokes("shift-enter down down shift-enter");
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
        cx.simulate_keystrokes("k shift-enter");
        answer(&browser, 1, None, fails(), cx);
        // Another change works, and the first one is still not there.
        cx.simulate_input("channel 7");
        cx.simulate_keystrokes("shift-enter");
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
        cx.simulate_keystrokes("shift-enter");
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
        right_click("block-2", cx);
        assert!(cx.debug_bounds("connect").is_none());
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

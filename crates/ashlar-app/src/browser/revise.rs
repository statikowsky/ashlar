//! The user makes, changes and deletes channels, and changes blocks. The
//! panel stays until the server has the change.

use std::sync::Arc;
use std::time::Instant;

use ashlar_core::{Deletion, Item, Key, Kind, NewChannel, Piece, Refusal, Revision, Texts};
use gpui::prelude::*;
use gpui::{App, Context, Entity, Focusable, Window};

use super::connect::LATE;
use super::menu::{Act, Menu};
use super::{Browser, DeleteChannel, EditBlock, EditChannel, NewText, SignInPanel, Visit};
use crate::form::{Answer, Form, What};

/// What the panel is for.
#[derive(Clone)]
enum Task {
    NewChannel,
    Channel(Item),
    Delete(Item),
    Block(Arc<Item>),
    /// A text for this channel.
    Text(Item),
}

impl Task {
    /// The item with the texts in the panel.
    fn key(&self) -> Option<Key> {
        match self {
            Task::Channel(channel) => Some(channel.key()),
            Task::Block(block) => Some(block.key()),
            Task::NewChannel | Task::Delete(_) | Task::Text(_) => None,
        }
    }
}

pub(super) struct Panel {
    form: Entity<Form>,
    task: Task,
    /// The change that the server works on.
    number: Option<u64>,
    /// A first try had no answer, so the change is possibly there.
    unsure: bool,
}

#[derive(Default)]
pub struct Revisions {
    pub(super) panel: Option<Panel>,
    /// The panel waits for a token that can write.
    parked: Option<Panel>,
    /// The panel with a new text, while the user selects the channels for it.
    behind: Option<Panel>,
    /// The changes without an answer.
    sent: Vec<(u64, Task)>,
    /// The new and the changed channels. The list of the server can be
    /// without them for some seconds.
    late: Vec<(Item, bool, Instant)>,
    /// The deleted channels.
    deleted: Vec<u64>,
}

impl Revisions {
    /// Corrects the list of the server.
    pub(super) fn correct(&self, channels: &mut Vec<Item>) {
        channels.retain(|channel| !self.deleted.contains(&channel.id));
        for (item, is_new, time) in &self.late {
            if time.elapsed() > LATE {
                continue;
            }
            match channels.iter_mut().find(|channel| channel.id == item.id) {
                Some(channel) => {
                    channel.title.clone_from(&item.title);
                    channel.visibility = item.visibility;
                }
                None if *is_new => channels.insert(0, item.clone()),
                None => {}
            }
        }
    }

    pub(super) fn form(&self) -> Option<Entity<Form>> {
        self.panel.as_ref().map(|panel| panel.form.clone())
    }

    fn put(&mut self, item: Item, is_new: bool) {
        let old = self.late.iter().find(|(old, ..)| old.id == item.id);
        let is_new = is_new || old.is_some_and(|(_, is_new, _)| *is_new);
        self.late.retain(|(old, ..)| old.id != item.id);
        self.late.push((item, is_new, Instant::now()));
    }
}

impl Browser {
    pub(super) fn new_channel(
        &mut self,
        _: &super::NewChannel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.is_none() {
            return self.tell("Sign in first, to make a channel", cx);
        }
        let form = cx.new(|cx| {
            Form::new("New channel".into(), "Create", cx)
                .with(What::Title, 1, Some(""), cx)
                .with(What::Description, 3, Some(""), cx)
                .with_visibility(None)
        });
        self.open_form(form, Task::NewChannel, window, cx);
    }

    /// The channel of the menu, or the open one.
    fn channel_to_change(&mut self, cx: &mut Context<Self>) -> Option<Item> {
        cx.notify();
        let slug = match self.menu.take() {
            Some(Menu::Channel { channel, .. }) => channel.slug?,
            _ => self.slug.clone()?,
        };
        let channel = self.own(&slug, cx).cloned();
        if channel.is_none() {
            self.tell("Open one of your channels first", cx);
        }
        channel
    }

    pub(super) fn edit_channel(
        &mut self,
        _: &EditChannel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channel_to_change(cx) else {
            return;
        };
        let title = channel.title.clone().unwrap_or_default();
        let form = cx.new(|cx| {
            Form::new(format!("Edit {title}"), "Save", cx)
                .with(What::Title, 1, Some(&title), cx)
                .with(What::Description, 5, None, cx)
                .with_visibility(Some(channel.visibility))
        });
        self.engine.find_texts(channel.key());
        self.open_form(form, Task::Channel(channel), window, cx);
    }

    pub(super) fn delete_channel(
        &mut self,
        _: &DeleteChannel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channel_to_change(cx) else {
            return;
        };
        let title = channel.title.clone().unwrap_or_default();
        let blocks = match channel.count {
            0 => "It is empty".into(),
            1 => "Its block stays on Are.na, but not in this channel".into(),
            count => format!("Its {count} blocks stay on Are.na, but not in this channel"),
        };
        let warning = format!("This deletes {title} from Are.na. You cannot undo it. {blocks}.");
        let form = cx.new(|cx| {
            Form::new(format!("Delete {title}"), "Delete", cx).with_name(title, warning, cx)
        });
        self.open_form(form, Task::Delete(channel), window, cx);
    }

    /// The block, if the user can change it. Without its author, the server
    /// says it later.
    pub(super) fn can_edit(&self, item: &Arc<Item>, cx: &App) -> bool {
        let account = self.sidebar.as_ref().map(|it| it.read(cx).account().id);
        let is_own = account.is_some() && item.author.is_none_or(|it| account == Some(it));
        is_own && self.can_connect(item).is_some()
    }

    pub(super) fn edit_block(
        &mut self,
        _: &EditBlock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let of_menu = match self.menu.take() {
            Some(Menu::Block { item, .. }) => Some(item),
            _ => None,
        };
        cx.notify();
        if self.settings_open || self.sign_in != SignInPanel::Closed {
            return;
        }
        let mouse = window.mouse_position();
        let item = of_menu.or_else(|| self.item_to_connect(Some(mouse), cx));
        let Some(item) = item else {
            return self.tell("Put the mouse on a block first", cx);
        };
        if !self.can_edit(&item, cx) {
            return self.tell("Only the person who added a block can change it", cx);
        }
        let title = item.title.as_deref().unwrap_or_default();
        let name = match (title, item.kind) {
            ("", Kind::Text) => "Edit the text".into(),
            ("", _) => "Edit the block".into(),
            _ => format!("Edit {title}"),
        };
        let form = cx.new(|cx| {
            let form = Form::new(name, "Save", cx).with(What::Title, 1, Some(title), cx);
            // The item has only the start of its text.
            match item.kind {
                Kind::Text => {
                    form.with(What::Text, 12, None, cx)
                        .with(What::Description, 3, None, cx)
                }
                _ => form.with(What::Description, 6, None, cx),
            }
        });
        self.engine.find_texts(item.key());
        self.open_form(form, Task::Block(item), window, cx);
    }

    /// The user writes a new block.
    pub(super) fn new_text(&mut self, _: &NewText, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel_to_fill(cx) else {
            return self.tell("Open one of your channels first", cx);
        };
        let title = channel.title.clone().unwrap_or_default();
        let form = cx.new(|cx| {
            let form = Form::new(format!("New text in {title}"), "Add", cx);
            form.with(What::Text, 12, Some(""), cx).with_more()
        });
        self.open_form(form, Task::Text(channel), window, cx);
    }

    fn open_form(
        &mut self,
        form: Entity<Form>,
        task: Task,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        if self.sign_in != SignInPanel::Closed {
            return;
        }
        if self.has_panel() {
            self.close_palette(window, cx);
        }
        cx.subscribe_in(&form, window, |this, _, answer, window, cx| match answer {
            Answer::Save => this.send_form(window, cx),
            Answer::More => this.pick_for_text(window, cx),
            Answer::Cancel => this.close_palette(window, cx),
        })
        .detach();
        self.show_panel(
            Panel {
                form,
                task,
                number: None,
                unsure: false,
            },
            window,
            cx,
        );
    }

    /// The user selects the channels for the new text. Without a selection, the
    /// text comes back.
    fn pick_for_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.revisions.panel.take() else {
            return;
        };
        let Task::Text(channel) = &panel.task else {
            self.revisions.panel = Some(panel);
            return;
        };
        let channel = channel.clone();
        let text = panel.form.read(cx).fields(cx).text.unwrap_or_default();
        self.close_palette(window, cx);
        let pieces = vec![Piece::Text(text.trim().into())];
        self.pick_channels(pieces, channel, window, cx);
        self.revisions.behind = Some(panel);
    }

    /// The user leaves the panel that is open now.
    pub(super) fn leave_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let behind = self.revisions.behind.take();
        self.close_palette(window, cx);
        if let Some(panel) = behind {
            self.show_panel(panel, window, cx);
        }
    }

    pub(super) fn forget_text(&mut self) {
        self.revisions.behind = None;
    }

    fn show_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        self.before_palette = window.focused(cx);
        window.focus(&panel.form.focus_handle(cx), cx);
        self.revisions.panel = Some(panel);
        cx.notify();
    }

    /// The panel can close now: there is no long text in it that is lost.
    pub(super) fn can_leave_form(&self, cx: &mut Context<Self>) -> bool {
        let panel = self.revisions.panel.as_ref();
        panel.is_none_or(|panel| panel.form.update(cx, |form, cx| form.can_leave(cx)))
    }

    fn send_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let number = self.links.next_change();
        let Some(panel) = &mut self.revisions.panel else {
            return;
        };
        let form = panel.form.read(cx);
        let (fields, visibility) = (form.fields(cx), form.visibility());
        match &panel.task {
            Task::NewChannel => self.engine.create(NewChannel {
                number,
                title: fields.title.unwrap_or_default(),
                description: fields.description.unwrap_or_default(),
                visibility,
                check: panel.unsure,
            }),
            Task::Text(channel) => {
                // The grid shows it at once, and keeps it after an error.
                let channel = channel.clone();
                let text = fields.text.unwrap_or_default();
                self.close_palette(window, cx);
                return self.add(vec![Piece::Text(text.trim().into())], &[channel], cx);
            }
            Task::Channel(_) | Task::Block(_) if fields.is_empty() => {
                return self.close_palette(window, cx);
            }
            Task::Channel(channel) => self.engine.revise(Revision {
                number,
                item: channel.key(),
                fields,
            }),
            Task::Block(block) => self.engine.revise(Revision {
                number,
                item: block.key(),
                fields,
            }),
            Task::Delete(channel) => {
                let Some(slug) = channel.slug.clone() else {
                    return;
                };
                self.engine.delete(Deletion {
                    number,
                    channel: channel.id,
                    slug,
                });
            }
        }
        panel.number = Some(number);
        panel.form.update(cx, |form, cx| form.wait(cx));
        let task = panel.task.clone();
        self.revisions.sent.push((number, task));
    }

    /// The texts of the server are here.
    pub(super) fn take_texts(
        &mut self,
        item: Key,
        texts: Result<Texts, Refusal>,
        cx: &mut Context<Self>,
    ) {
        let panel = self.revisions.panel.as_ref();
        if let Some(panel) = panel.filter(|panel| panel.task.key() == Some(item)) {
            panel.form.update(cx, |form, cx| match texts {
                Ok(texts) => form.fill(texts, cx),
                Err(refusal) => form.lose(&reason(refusal), cx),
            });
        }
    }

    /// The server has the change. Gives its task, and closes its panel.
    fn finish(
        &mut self,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Task, bool)> {
        let place = self.revisions.sent.iter().position(|it| it.0 == number)?;
        let (_, task) = self.revisions.sent.swap_remove(place);
        let panel = self.revisions.panel.as_ref();
        let is_open = panel.is_some_and(|panel| panel.number == Some(number));
        if is_open {
            self.close_palette(window, cx);
        }
        Some((task, is_open))
    }

    /// The server did not take the change. The panel keeps the texts.
    fn refuse(&mut self, number: u64, refusal: Refusal, cx: &mut Context<Self>) {
        let place = self.revisions.sent.iter().position(|it| it.0 == number);
        let Some((_, task)) = place.map(|place| self.revisions.sent.swap_remove(place)) else {
            return;
        };
        let what = match task {
            Task::NewChannel => "The channel is not made",
            Task::Channel(_) | Task::Block(_) | Task::Text(_) => "Not saved",
            Task::Delete(_) => "Not deleted",
        };
        let needs_token = refusal == Refusal::NoAccess;
        let is_unsure = refusal == Refusal::NoConnection;
        let text = format!("{what}: {}", reason(refusal));
        let panel = self.revisions.panel.as_mut();
        match panel.filter(|panel| panel.number == Some(number)) {
            Some(panel) => {
                panel.number = None;
                panel.unsure |= is_unsure;
                panel.form.update(cx, |form, cx| form.fail(text, cx));
                if needs_token {
                    let text = "The token can possibly only read";
                    self.tell_with(text, Some(Act::NewToken), None, cx);
                }
            }
            None => self.tell(text, cx),
        }
    }

    pub(super) fn take_revised(
        &mut self,
        number: u64,
        result: Result<Item, Refusal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = match result {
            Ok(item) => item,
            Err(refusal) => return self.refuse(number, refusal, cx),
        };
        if self.finish(number, window, cx).is_none() {
            return;
        }
        let new = Arc::new(item);
        if new.key().is_channel {
            self.revisions.put((*new).clone(), false);
            self.links.rename(&new);
            if let Some(sidebar) = &self.sidebar {
                sidebar.update(cx, |sidebar, cx| sidebar.revise(&new, cx));
            }
        }
        self.links.revise(&new);
        self.viewer
            .update(cx, |viewer, cx| viewer.revise(new.id, cx));
        self.channel.revise(&new);
        if let Some(info) = self.channel.info.as_ref().filter(|_| self.search.is_none()) {
            window.set_window_title(&info.title);
        }
        // The answers from before the change have the old texts.
        self.channel.mark_stale();
        self.open = self.engine.renew();
        self.ask_search(false, cx);
        self.tell("Saved", cx);
    }

    pub(super) fn take_created(
        &mut self,
        number: u64,
        result: Result<Item, Refusal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = match result {
            Ok(item) => item,
            Err(refusal) => return self.refuse(number, refusal, cx),
        };
        let Some((_, is_open)) = self.finish(number, window, cx) else {
            return;
        };
        self.revisions.put(item.clone(), true);
        if let Some(sidebar) = &self.sidebar {
            sidebar.update(cx, |sidebar, cx| sidebar.put(item.clone(), cx));
        }
        let title = item.title.clone().unwrap_or_default();
        self.tell(format!("Created {title}"), cx);
        // The user wants to fill it now, if they still wait for it.
        if let Some(slug) = item.slug.filter(|_| is_open) {
            self.open(slug, cx);
        }
    }

    pub(super) fn take_deleted(
        &mut self,
        number: u64,
        result: Result<(), Refusal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(refusal) = result {
            return self.refuse(number, refusal, cx);
        }
        let Some((Task::Delete(channel), _)) = self.finish(number, window, cx) else {
            return;
        };
        self.revisions.deleted.push(channel.id);
        self.links.forget_channel(channel.id);
        if let Some(sidebar) = &self.sidebar {
            sidebar.update(cx, |sidebar, cx| sidebar.remove(channel.id, cx));
        }
        if let Some(slug) = &channel.slug {
            self.block_orders.remove(slug);
            self.history.retain(|visit| {
                let search = visit.search.as_ref();
                let filter = search.and_then(|search| search.query.channel.as_ref());
                visit.slug.as_ref() != Some(slug) && filter != Some(slug)
            });
            if self.slug.as_ref() == Some(slug) {
                window.set_window_title("Ashlar");
                let visit = self.history.pop().unwrap_or(Visit {
                    slug: None,
                    search: None,
                    scroll: 0.0,
                });
                self.show(visit, cx);
            } else {
                let is_filter =
                    |search: &super::search::Search| search.query.channel.as_ref() == Some(slug);
                if self.search.as_ref().is_some_and(is_filter) {
                    self.filter(|query| query.channel = None, cx);
                }
                self.ask_search(false, cx);
            }
        }
        let title = channel.title.unwrap_or_default();
        self.tell(format!("Deleted {title}"), cx);
    }

    /// Keeps the texts while the user gets another token.
    pub(super) fn park_form(&mut self) {
        self.revisions.parked = self.revisions.panel.take();
    }

    /// The user is signed in again.
    pub(super) fn show_parked_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.revisions.parked.take() {
            self.show_panel(panel, window, cx);
        }
    }
}

pub fn reason(refusal: Refusal) -> String {
    match refusal {
        Refusal::NoAccess => "Are.na refused it".into(),
        Refusal::NoConnection => "no connection to Are.na".into(),
        Refusal::Limit(wait) => {
            let minutes = wait.as_secs().div_ceil(60).max(1) as usize;
            format!(
                "Are.na allows no more changes for {}",
                crate::settings::plural(minutes, "minute")
            )
        }
        Refusal::Other(reason) => reason,
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use ashlar_core::{Event, Fields, Visibility};
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    const SAVE: &str = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    const SAVE_MORE: &str = if cfg!(target_os = "macos") {
        "cmd-shift-enter"
    } else {
        "ctrl-shift-enter"
    };
    const UNDO: &str = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };

    fn is_open(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> bool {
        browser.read_with(cx, |b, _| b.revisions.panel.is_some())
    }

    /// The change that the server works on now.
    fn sent(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Option<u64> {
        browser.read_with(cx, |b, _| b.revisions.panel.as_ref()?.number)
    }

    fn fields(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> (Fields, Visibility) {
        browser.read_with(cx, |b, cx| {
            let form = &b.revisions.panel.as_ref().unwrap().form;
            let form = form.read(cx);
            (form.fields(cx), form.visibility())
        })
    }

    fn my_channels(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Vec<Item> {
        browser.read_with(cx, |b, cx| b.my_channels(cx))
    }

    fn titles(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Vec<String> {
        let channels = my_channels(browser, cx).into_iter();
        let titles = channels.map(|channel| channel.title.unwrap().to_string());
        titles.take(3).collect()
    }

    /// The menu of a channel in the sidebar.
    fn choose(row: &'static str, line: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(row).expect(row).center();
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        press(line, cx);
    }

    fn made(id: u64, title: &str, visibility: Visibility) -> Item {
        Item {
            title: Some(title.into()),
            slug: Some(format!("c{id}").into()),
            visibility,
            ..item(id, Kind::Channel)
        }
    }

    fn texts(description: &str) -> Texts {
        Texts {
            title: "Channel 1".into(),
            description: description.into(),
            text: None,
            is_own: true,
        }
    }

    #[gpui::test]
    fn a_new_channel_opens(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        let old = my_channels(&browser, cx);
        press("tool-new", cx);
        // It needs a name.
        cx.simulate_keystrokes("enter");
        assert_eq!(sent(&browser, cx), None);
        cx.simulate_input("Rooms");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("one");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("two");
        assert_eq!(fields(&browser, cx).1, Visibility::Private);
        cx.simulate_keystrokes("tab right tab");
        cx.simulate_input("!");
        let (new, visibility) = fields(&browser, cx);
        assert_eq!(new.title.as_deref(), Some("Rooms!"));
        assert_eq!(new.description.as_deref(), Some("one\ntwo"));
        assert_eq!(visibility, Visibility::Closed);
        cx.simulate_keystrokes(SAVE);
        let number = sent(&browser, cx).unwrap();
        // A second press sends nothing.
        cx.simulate_keystrokes(SAVE);
        assert_eq!(sent(&browser, cx), Some(number));
        let result = Err(Refusal::NoConnection);
        give(&browser, Event::Created { number, result }, cx);
        assert!(is_open(&browser, cx) && sent(&browser, cx).is_none());
        press("save", cx);
        assert!(browser.read_with(cx, |b, _| b.revisions.panel.as_ref().unwrap().unsure));
        let number = sent(&browser, cx).unwrap();
        let result = Ok(made(90, "Rooms!", Visibility::Closed));
        give(&browser, Event::Created { number, result }, cx);
        assert!(!is_open(&browser, cx));
        assert_eq!(slug(&browser, cx).as_deref(), Some("c90"));
        assert_eq!(titles(&browser, cx)[0], "Rooms!");
        // The list of the server is late.
        give(&browser, Event::Channels(old), cx);
        assert_eq!(titles(&browser, cx)[0], "Rooms!");
    }

    #[gpui::test]
    fn a_channel_gets_another_name(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("c1", cx);
        let old = my_channels(&browser, cx);
        choose("channel-1", "edit-channel", cx);
        // The description is not here, so the user cannot change it.
        cx.simulate_keystrokes("end");
        cx.simulate_input("x");
        let key = old[1].key();
        let answer = |texts| Event::Texts {
            item: key,
            texts: Ok(texts),
        };
        give(&browser, answer(texts("long\ntext")), cx);
        let new = fields(&browser, cx).0;
        assert_eq!(new.title.as_deref(), Some("Channel 1x"));
        assert_eq!((new.description, new.visibility), (None, None));
        cx.simulate_keystrokes("tab");
        cx.simulate_input("A ");
        let new = fields(&browser, cx).0;
        assert_eq!(new.description.as_deref(), Some("A long\ntext"));
        // Esc asks before the text is lost.
        cx.simulate_keystrokes("escape");
        assert!(is_open(&browser, cx));
        cx.simulate_keystrokes(SAVE);
        let number = sent(&browser, cx).unwrap();
        let result = Ok(made(1, "Channel 1x", Visibility::Public));
        give(&browser, Event::Revised { number, result }, cx);
        assert!(!is_open(&browser, cx));
        assert_eq!(titles(&browser, cx)[1], "Channel 1x");
        // The number of blocks is not a part of the answer.
        assert_eq!(my_channels(&browser, cx)[1].count, 1);
        give(&browser, Event::Channels(old), cx);
        assert_eq!(titles(&browser, cx)[1], "Channel 1x");

        // Without a change, nothing goes to the server.
        choose("channel-1", "edit-channel", cx);
        cx.simulate_keystrokes("enter");
        assert!(!is_open(&browser, cx));
        choose("channel-1", "edit-channel", cx);
        give(&browser, answer(texts("a")), cx);
        cx.simulate_keystrokes("tab");
        cx.simulate_input("b");
        cx.simulate_keystrokes("escape escape");
        assert!(!is_open(&browser, cx));
        // The channel of another person.
        choose("channel-1", "edit-channel", cx);
        let foreign = Texts {
            is_own: false,
            ..texts("a")
        };
        give(&browser, answer(foreign), cx);
        cx.simulate_input("b");
        cx.simulate_keystrokes(SAVE);
        assert_eq!(sent(&browser, cx), None);
    }

    #[gpui::test]
    fn a_channel_goes_away_only_with_its_name(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        let old = my_channels(&browser, cx);
        paste("c2", cx);
        paste("https://www.are.na/ana/c1", cx);
        choose("channel-1", "delete-channel", cx);
        cx.simulate_keystrokes("enter");
        cx.simulate_input("channel 1");
        cx.simulate_keystrokes("enter");
        press("save", cx);
        assert_eq!(sent(&browser, cx), None);
        cx.simulate_keystrokes("home shift-end");
        cx.simulate_input("Channel 1");
        cx.simulate_keystrokes("enter");
        let number = sent(&browser, cx).unwrap();
        let result = Err(Refusal::NoAccess);
        give(&browser, Event::Deleted { number, result }, cx);
        assert!(is_open(&browser, cx));
        assert_eq!(titles(&browser, cx)[1], "Channel 1");
        cx.simulate_keystrokes("enter");
        let number = sent(&browser, cx).unwrap();
        // The user can close the panel before the answer.
        cx.simulate_keystrokes("escape");
        assert!(!is_open(&browser, cx));
        let result = Ok(());
        give(&browser, Event::Deleted { number, result }, cx);
        assert_eq!(titles(&browser, cx)[1], "Channel 2");
        // The one before it opens.
        assert_eq!(slug(&browser, cx).as_deref(), Some("c2"));
        give(&browser, Event::Channels(old), cx);
        assert_eq!(titles(&browser, cx)[1], "Channel 2");
    }

    #[gpui::test]
    fn a_block_gets_other_texts(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("c1", cx);
        fill_kinds(&browser, &[Kind::Text, Kind::Image], 2, 1, cx);
        let at = cx.debug_bounds("block-0").unwrap().center();
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.simulate_keystrokes("e");
        let key = Key::block(100);
        let texts = Texts {
            title: String::new(),
            description: "why".into(),
            text: Some("one\n\n*two*".into()),
            is_own: true,
        };
        let texts = Ok(texts);
        give(&browser, Event::Texts { item: key, texts }, cx);
        // Title, text, description.
        cx.simulate_keystrokes("tab");
        cx.simulate_input("New ");
        let new = fields(&browser, cx).0;
        assert_eq!(new.text.as_deref(), Some("New one\n\n*two*"));
        assert_eq!((new.title, new.description), (None, None));
        cx.simulate_keystrokes(SAVE);
        let number = sent(&browser, cx).unwrap();
        let new = Item {
            text: Some("New one two".into()),
            author: Some(1),
            ..item(100, Kind::Text)
        };
        let result = Ok(new);
        give(&browser, Event::Revised { number, result }, cx);
        assert!(!is_open(&browser, cx));
        let text = |cx: &mut VisualTestContext| {
            browser.read_with(cx, |b, _| b.channel.item(0).unwrap().text.clone())
        };
        assert_eq!(text(cx).as_deref(), Some("New one two"));

        // A text must have something in it, and the texts can be late.
        choose("block-0", "edit-block", cx);
        let texts = Err(Refusal::NoConnection);
        give(&browser, Event::Texts { item: key, texts }, cx);
        cx.simulate_input("Name");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("!");
        let new = fields(&browser, cx).0;
        assert_eq!(new.title.as_deref(), Some("Channel 100Name!"));
        assert_eq!(new.text, None);
        cx.simulate_keystrokes("escape");
        assert!(!is_open(&browser, cx));

        // Another person added this one.
        let foreign = Item {
            author: Some(2),
            ..item(100, Kind::Text)
        };
        browser.update(cx, |b, cx| {
            b.channel.revise(&Arc::new(foreign));
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.simulate_keystrokes("e");
        assert!(!is_open(&browser, cx));
    }

    #[gpui::test]
    fn the_user_writes_a_new_text(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.dispatch_action(NewText);
        assert!(!is_open(&browser, cx));
        paste("c1", cx);
        fill_kinds(&browser, &[Kind::Image], 1, 1, cx);
        cx.dispatch_action(NewText);
        cx.simulate_keystrokes("space enter");
        cx.simulate_keystrokes(SAVE);
        assert!(is_open(&browser, cx));
        cx.simulate_input("A line");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("and more");
        cx.simulate_keystrokes(SAVE);
        assert!(!is_open(&browser, cx));
        let piece = browser.read_with(cx, |b, _| b.links.last_piece());
        assert_eq!(piece, Some(Piece::Text("A line\nand more".into())));
        // The block shows at once, and the undo takes it out.
        let count = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.channel.len());
        assert_eq!(count(cx), 2);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(count(cx), 1);
    }

    #[gpui::test]
    fn a_new_text_goes_into_many_channels(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("c1", cx);
        fill_kinds(&browser, &[Kind::Image], 1, 1, cx);
        let picks = |cx: &mut VisualTestContext| {
            let is_open = |b: &Browser| b.links.picker.is_some();
            browser.read_with(cx, |b, _| is_open(b))
        };
        cx.dispatch_action(NewText);
        // There is no text yet.
        cx.simulate_keystrokes(SAVE_MORE);
        assert!(is_open(&browser, cx) && !picks(cx));
        cx.simulate_input("A line");
        cx.simulate_keystrokes(SAVE_MORE);
        assert!(!is_open(&browser, cx) && picks(cx));
        // The text comes back when the user does not select the channels.
        cx.simulate_keystrokes("escape");
        assert!(is_open(&browser, cx) && !picks(cx));
        cx.simulate_input(" more");
        press("form-more", cx);
        cx.simulate_input("channel 4");
        cx.simulate_keystrokes("shift-enter enter");
        assert!(!is_open(&browser, cx) && !picks(cx));
        let (piece, note) = browser.read_with(cx, |b, _| {
            let note = b.note.as_ref().map(|note| note.text());
            (b.links.last_piece(), note.unwrap_or_default())
        });
        assert_eq!(piece, Some(Piece::Text("A line more".into())));
        assert_eq!(note, "Added to 2 channels");
        // It does not come back after another panel.
        press("tool-new", cx);
        cx.simulate_keystrokes("escape");
        assert!(!is_open(&browser, cx));
        // A sign-out deletes it.
        cx.dispatch_action(NewText);
        cx.simulate_input("Secret");
        cx.simulate_keystrokes(SAVE_MORE);
        give(&browser, Event::SignedOut, cx);
        assert!(!is_open(&browser, cx) && !picks(cx));
        assert!(browser.read_with(cx, |b, _| b.revisions.behind.is_none()));
    }

    #[gpui::test]
    fn a_new_token_does_not_lose_the_texts(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        press("tool-new", cx);
        cx.simulate_input("Rooms");
        cx.simulate_keystrokes("enter");
        let number = sent(&browser, cx).unwrap();
        let result = Err(Refusal::NoAccess);
        give(&browser, Event::Created { number, result }, cx);
        press("act", cx);
        assert!(!is_open(&browser, cx));
        sign_in(&browser, cx);
        assert_eq!(fields(&browser, cx).0.title.as_deref(), Some("Rooms"));
        give(&browser, Event::SignedOut, cx);
        assert!(!is_open(&browser, cx));
    }

    #[gpui::test]
    fn a_long_text_has_its_own_keys(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        press("tool-new", cx);
        cx.simulate_keystrokes("tab");
        let text = |cx: &mut VisualTestContext| {
            let text = fields(&browser, cx).0.description;
            text.unwrap_or_default()
        };
        cx.simulate_input("abcd");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("e");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("fghi");
        // The column stays over a short line.
        cx.simulate_keystrokes("left up up");
        cx.simulate_input("X");
        assert_eq!(text(cx), "abcXd\ne\nfghi");
        cx.simulate_keystrokes("down down end");
        cx.simulate_input("Y");
        cx.simulate_keystrokes("home");
        cx.simulate_input("Z");
        assert_eq!(text(cx), "abcXd\ne\nZfghiY");
        cx.simulate_keystrokes("up up up");
        cx.simulate_input("0");
        cx.simulate_keystrokes("shift-down backspace");
        assert_eq!(text(cx), "0\nZfghiY");
        // The key takes back the text, and not a connection.
        cx.simulate_keystrokes(UNDO);
        assert_eq!(text(cx), "0abcXd\ne\nZfghiY");
        cx.simulate_keystrokes(UNDO);
        assert_eq!(text(cx), "abcXd\ne\nZfghiY");
        // A word that is too long for a line goes on in the next one.
        let all = if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        };
        cx.simulate_keystrokes(all);
        cx.simulate_input(&"word ".repeat(60));
        cx.simulate_keystrokes("up up home");
        cx.simulate_input("|");
        let place = text(cx).find('|').unwrap();
        assert!(place > 0 && place.is_multiple_of(5), "{place}");
    }
}

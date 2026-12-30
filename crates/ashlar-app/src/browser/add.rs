//! The user adds blocks to the open channel: from the clipboard, or files
//! that they drop on the grid.

use std::sync::Arc;

use ashlar_core::add::MOST_FILES;
use ashlar_core::{Addition, Item, Piece, Refusal, links};
use gpui::{
    App, ClipboardEntry, ClipboardItem, Context, DragMoveEvent, ExternalPaths, Focusable, Global,
    InputEvent as _, Window, prelude::*,
};

use super::{Browser, Paste, SignInPanel};
use crate::adder::{Adder, Answer};

/// The window is only for a test, so it must not take the focus of the user.
pub struct Quiet;

impl Global for Quiet {}

impl Browser {
    /// A link to a channel or to a person opens it. All other things go into the open
    /// channel, if it is one of the user.
    pub(super) fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let clipboard = cx.read_from_clipboard();
        self.take_clipboard(clipboard, window, cx);
    }

    pub fn take_clipboard(
        &mut self,
        clipboard: Option<ClipboardItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = clipboard.as_ref().and_then(ClipboardItem::text);
        let text = text.as_deref().unwrap_or_default().trim();
        match (&self.sign_in, links::address(text)) {
            (SignInPanel::Checking, _) => {}
            (SignInPanel::Open(_), _) if links::is_token(text) => {
                self.sign_in = SignInPanel::Checking;
                self.engine.sign_in(text.to_owned());
            }
            (SignInPanel::Open(_), _) => {
                self.sign_in = SignInPanel::Open(Some("The clipboard has no token".into()));
            }
            (SignInPanel::Closed, Some(slug)) if text.contains('/') => self.open(slug.into(), cx),
            (SignInPanel::Closed, slug) => {
                let channel = self.channel_to_fill(cx);
                match (channel, slug, clipboard) {
                    _ if self.has_panel() => {}
                    (Some(channel), _, Some(clipboard)) => {
                        self.ask_to_add(channel, clipboard, window, cx);
                    }
                    (_, Some(slug), _) => self.open(slug.into(), cx),
                    _ if self.slug.is_some() => {
                        self.tell("You can add blocks only to your own channels", cx);
                    }
                    _ => {
                        self.message = Some("The clipboard has no Are.na channel link".into());
                    }
                }
            }
        }
        cx.notify();
    }

    /// The open channel, if the user can add blocks to it now.
    pub(super) fn channel_to_fill(&self, cx: &App) -> Option<Item> {
        let is_open = self.search.is_none() && !self.settings_open;
        let slug = self.slug.as_ref().filter(|_| is_open)?;
        self.own(slug, cx).cloned()
    }

    /// Shows what is in the clipboard, and asks.
    fn ask_to_add(
        &mut self,
        channel: Item,
        clipboard: ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mut pieces, mut image) = (Vec::new(), None);
        for entry in clipboard.into_entries() {
            match entry {
                // The other entries have the name and the icon of the file.
                ClipboardEntry::ExternalPaths(paths) => {
                    pieces = files(&paths);
                    break;
                }
                ClipboardEntry::Image(picture) if pieces.is_empty() => {
                    let kind = picture.format.mime_type();
                    pieces = vec![Piece::Image(picture.bytes.as_slice().into(), kind)];
                    image = Some(Arc::new(picture));
                }
                ClipboardEntry::String(text) if pieces.is_empty() => {
                    let text = text.text().trim();
                    if !text.is_empty() {
                        pieces = vec![Piece::Text(text.into())];
                    }
                }
                _ => {}
            }
        }
        if pieces.is_empty() {
            return self.tell("The clipboard is empty", cx);
        }
        if pieces.len() > MOST_FILES {
            return self.tell(too_many(), cx);
        }
        let title = channel.title.clone().unwrap_or_default();
        let adder = cx.new(|cx| Adder::new(&title, pieces, image, cx));
        cx.subscribe_in(&adder, window, move |this, adder, answer, window, cx| {
            this.close_palette(window, cx);
            let pieces = adder.update(cx, |adder, _| std::mem::take(&mut adder.pieces));
            match answer {
                Answer::Add => this.add(pieces, std::slice::from_ref(&channel), cx),
                Answer::More => this.pick_channels(pieces, channel.clone(), window, cx),
                Answer::Cancel => {}
            }
        })
        .detach();
        self.before_palette = window.focused(cx);
        window.focus(&adder.focus_handle(cx), cx);
        self.adder = Some(adder);
    }

    /// The user holds files over the window.
    pub(super) fn hold_files(
        &mut self,
        event: &DragMoveEvent<ExternalPaths>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.holds_files {
            self.holds_files = true;
            cx.notify();
        }
        // After a key, GPUI finds nothing below the mouse until it moves, and
        // files are no such movement: the drop would do nothing.
        if window.last_input_was_keyboard() {
            let event = event.event.clone();
            window.defer(cx, move |window, cx| {
                window.dispatch_event(event.to_platform_input(), cx);
            });
        }
    }

    /// Dropped files go into the channel without a question: the place says
    /// what the user wants.
    pub fn drop_files(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let pieces = files(paths);
        match self.channel_to_fill(cx) {
            Some(_) if pieces.len() > MOST_FILES => self.tell(too_many(), cx),
            Some(channel) => self.add(pieces, &[channel], cx),
            None => self.tell("You can add blocks only to your own channels", cx),
        }
    }

    /// The user dropped the files on "More channels…".
    pub(super) fn drop_for_many(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pieces = files(paths);
        match self.channel_to_fill(cx) {
            Some(_) if pieces.len() > MOST_FILES => self.tell(too_many(), cx),
            Some(_) if self.has_panel() => {}
            Some(channel) => {
                self.pick_channels(pieces, channel, window, cx);
                // The files come from another app, which still has the keys.
                if !cx.has_global::<Quiet>() {
                    cx.activate(true);
                    window.activate_window();
                }
            }
            None => {}
        }
    }

    pub(super) fn add(&mut self, pieces: Vec<Piece>, channels: &[Item], cx: &mut Context<Self>) {
        let count = pieces.len();
        self.make(pieces, channels, cx);
        let to = match channels {
            [channel] => channel.title.as_deref().unwrap_or_default().to_owned(),
            _ => format!("{} channels", channels.len()),
        };
        if count > 1 {
            self.offer_undo(format!("Added {count} files to {to}"), cx);
        } else if count == 1 && channels.len() > 1 {
            self.offer_undo(format!("Added to {to}"), cx);
        }
        let is_here = channels.iter().any(|channel| channel.slug == self.slug);
        if count > 0 && is_here && !self.block_is_open(cx) {
            // The new blocks are there.
            let is_last = self.block_order() == ashlar_core::BlockOrder::Oldest;
            self.scroll_to(if is_last { f32::MAX } else { 0.0 }, cx);
        }
    }

    /// The answer to an addition.
    pub(super) fn take_added(
        &mut self,
        number: u64,
        result: Result<Item, Refusal>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(item) => self.take_new_block(number, item, cx),
            Err(refusal) => self.take_refusal(number, refusal, cx),
        }
    }

    /// What goes to the engine for a new block.
    pub(super) fn addition(
        &self,
        number: u64,
        piece: Piece,
        channel: &Item,
        check: bool,
    ) -> Option<Addition> {
        Some(Addition {
            number,
            piece,
            channel: channel.id,
            slug: channel.slug.clone()?,
            check,
            silent: self.links.silent,
            then: self.links_after(number),
        })
    }
}

fn files(paths: &ExternalPaths) -> Vec<Piece> {
    let paths = paths.paths().iter();
    paths
        .map(|path| Piece::File(path.as_path().into()))
        .collect()
}

fn too_many() -> String {
    format!("Ashlar adds at most {MOST_FILES} files at one time")
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use crate::browser::menu::Act;
    use ashlar_core::{Event, Kind};
    use gpui::{
        Entity, FileDropEvent, Image, ImageFormat, TestAppContext, VisualTestContext, point, px,
    };

    const UNDO: &str = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };

    /// A channel of the user with two blocks.
    fn own_grid(cx: &mut TestAppContext) -> (Entity<Browser>, &mut VisualTestContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("c3", cx);
        fill_kinds(&browser, &[Kind::Image, Kind::Text], 2, 1, cx);
        (browser, cx)
    }

    /// The titles or the texts of the blocks in the grid.
    fn names(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Vec<String> {
        browser.read_with(cx, |b, _| {
            let items = (0..b.channel.len()).filter_map(|index| b.channel.item(index));
            let name = |item: &Arc<Item>| match (&item.title, &item.text) {
                (Some(name), _) | (None, Some(name)) => name.to_string(),
                _ => item.id.to_string(),
            };
            items.map(name).collect()
        })
    }

    fn note(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> (String, Option<Act>) {
        browser.read_with(cx, |b, _| {
            let note = b.note.as_ref().expect("a note");
            (note.text(), note.act)
        })
    }

    fn asks(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> bool {
        browser.read_with(cx, |b, _| b.adder.is_some())
    }

    fn answer(
        browser: &Entity<Browser>,
        number: u64,
        result: Result<u64, Refusal>,
        cx: &mut VisualTestContext,
    ) {
        let result = result.map(|id| Item {
            title: Some(format!("New {id}").into()),
            ..item(id, Kind::Pending)
        });
        give(browser, Event::Added { number, result }, cx);
    }

    fn drop_on_grid(paths: &[&str], cx: &mut VisualTestContext) {
        let position = point(px(700.0), px(400.0));
        let paths = ExternalPaths(paths.iter().map(Into::into).collect());
        let entered = FileDropEvent::Entered { position, paths };
        send(entered, cx);
        send(FileDropEvent::Submit { position }, cx);
    }

    fn send(event: FileDropEvent, cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.dispatch_event(event.to_platform_input(), cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_target_shows_while_files_are_over_the_grid(cx: &mut TestAppContext) {
        let (_, cx) = own_grid(cx);
        let shows = |cx: &mut VisualTestContext| cx.debug_bounds("drop-target").is_some();
        let position = point(px(700.0), px(400.0));
        let enter = || FileDropEvent::Entered {
            position,
            paths: ExternalPaths(["/a/1.png".into()].into_iter().collect()),
        };
        for end in [FileDropEvent::Exited, FileDropEvent::Submit { position }] {
            assert!(!shows(cx));
            send(enter(), cx);
            assert!(shows(cx));
            send(end, cx);
        }
        assert!(!shows(cx));
        // A channel of another person.
        paste("https://www.are.na/ana/some-channel", cx);
        send(enter(), cx);
        assert!(!shows(cx));
    }

    #[gpui::test]
    fn dropped_files_go_into_many_channels(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        let old = names(&browser, cx);
        let drop = |cx: &mut VisualTestContext| {
            let paths = ["/a/1.png".into(), "/a/2.png".into()];
            let paths = ExternalPaths(paths.into_iter().collect());
            let position = point(px(700.0), px(400.0));
            send(FileDropEvent::Entered { position, paths }, cx);
            let position = cx.debug_bounds("drop-more").unwrap().center();
            send(FileDropEvent::Pending { position }, cx);
            send(FileDropEvent::Submit { position }, cx);
        };
        let picks =
            |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.links.picker.is_some());
        // Nothing goes to Are.na before the user selects the channels.
        drop(cx);
        assert!(picks(cx));
        assert_eq!(names(&browser, cx), old);
        cx.simulate_keystrokes("escape");
        assert!(!picks(cx));
        assert_eq!(names(&browser, cx), old);
        drop(cx);
        cx.simulate_input("channel 4");
        cx.simulate_keystrokes("shift-enter enter");
        assert!(!picks(cx));
        assert_eq!(names(&browser, cx).len(), old.len() + 2);
        let wanted = ("Added 2 files to 2 channels".to_owned(), Some(Act::Undo));
        assert_eq!(note(&browser, cx), wanted);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(names(&browser, cx), old);
    }

    #[gpui::test]
    fn a_pasted_text_goes_into_the_open_channel(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        let old = names(&browser, cx);
        paste("  some words\n\nand more ", cx);
        // Nothing goes to Are.na before the user says so.
        assert!(asks(&browser, cx));
        assert_eq!(names(&browser, cx), old);
        cx.simulate_keystrokes("escape");
        assert!(!asks(&browser, cx));
        assert_eq!(names(&browser, cx), old);
        paste("some words", cx);
        cx.simulate_keystrokes("enter");
        assert!(!asks(&browser, cx));
        assert_eq!(names(&browser, cx)[0], "some words");
        let wanted = ("Added to Channel 3".to_owned(), Some(Act::Undo));
        assert_eq!(note(&browser, cx), wanted);
        // The keys of the grid work again, and a draft does not open.
        press("block-0", cx);
        assert!(!browser.read_with(cx, |b, cx| b.block_is_open(cx)));
        answer(&browser, 1, Ok(900), cx);
        assert_eq!(names(&browser, cx)[0], "New 900");
        assert_eq!(names(&browser, cx).len(), 3);
        cx.simulate_keystrokes(UNDO);
        assert_eq!(names(&browser, cx), old);
        assert!(note(&browser, cx).0.contains("stays on Are.na"));
        let result = Ok(());
        give(&browser, Event::Unlinked { number: 1, result }, cx);
        assert_eq!(names(&browser, cx), old);
    }

    #[gpui::test]
    fn a_new_block_goes_into_many_channels(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        let old = names(&browser, cx);
        let counts = |cx: &mut VisualTestContext| {
            browser.read_with(cx, |b, cx| {
                let all = b.my_channels(cx);
                [3, 4, 5].map(|id| all.iter().find(|it| it.id == id).unwrap().count)
            })
        };
        let start = counts(cx);
        let more = |by: u32| start.map(|count| count + by);
        let add = |text: &str, cx: &mut VisualTestContext| {
            paste(text, cx);
            cx.simulate_keystrokes("shift-enter");
            assert!(!asks(&browser, cx));
            // The open channel is selected at the start.
            for name in ["channel 4", "channel 5"] {
                cx.simulate_input(name);
                cx.simulate_keystrokes("shift-enter");
            }
            cx.simulate_keystrokes("enter");
        };
        let unlinked = |number, cx: &mut VisualTestContext| {
            let result = Ok(());
            give(&browser, Event::Unlinked { number, result }, cx);
        };
        let linked = |number, cx: &mut VisualTestContext| {
            let (channel, result) = (None, ashlar_core::Linking::Done);
            let event = Event::Linked {
                number,
                channel,
                result,
            };
            give(&browser, event, cx);
        };
        add("some words", cx);
        let wanted = ("Added to 3 channels".to_owned(), Some(Act::Undo));
        assert_eq!(note(&browser, cx), wanted);
        assert_eq!(names(&browser, cx)[0], "some words");
        assert_eq!(counts(cx), more(1));
        answer(&browser, 1, Ok(900), cx);
        linked(2, cx);
        linked(3, cx);
        assert_eq!(counts(cx), more(1));
        cx.simulate_keystrokes(UNDO);
        let text = "Removed from 3 channels. The block stays on Are.na, without a channel.";
        assert_eq!(note(&browser, cx).0, text);
        (1..=3).for_each(|number| unlinked(number, cx));
        assert_eq!((names(&browser, cx), counts(cx)), (old.clone(), start));

        // The user takes it back before the server has it.
        add("other words", cx);
        cx.simulate_keystrokes(UNDO);
        assert_eq!((names(&browser, cx), counts(cx)), (old.clone(), start));
        answer(&browser, 4, Ok(901), cx);
        (5..=6).for_each(|number| linked(number, cx));
        assert_eq!((names(&browser, cx), counts(cx)), (old.clone(), start));
        (4..=6).for_each(|number| unlinked(number, cx));
        assert_eq!((names(&browser, cx), counts(cx)), (old.clone(), start));

        // The server refuses it, and a second try sends all of it again.
        add("last words", cx);
        answer(&browser, 7, Err(Refusal::NoConnection), cx);
        assert_eq!((names(&browser, cx), counts(cx)), (old, start));
        let text = "Not added to Channel 3: no connection to Are.na";
        assert_eq!(note(&browser, cx), (text.into(), Some(Act::TryAgain)));
        assert_eq!(browser.read_with(cx, |b, _| b.links_after(7).len()), 2);
        press("act", cx);
        assert_eq!(counts(cx), more(1));
        answer(&browser, 7, Ok(902), cx);
        assert_eq!(browser.read_with(cx, |b, _| b.links_after(7).len()), 0);
        // One of the other channels does not take it.
        linked(8, cx);
        let refusal = Refusal::Other("a reason".into());
        let event = Event::Linked {
            number: 9,
            channel: None,
            result: ashlar_core::Linking::Failed(refusal),
        };
        give(&browser, event, cx);
        assert_eq!(note(&browser, cx).0, "Not connected to Channel 5: a reason");
        assert_eq!(counts(cx), [start[0] + 1, start[1] + 1, start[2]]);
    }

    #[gpui::test]
    fn files_go_only_into_the_selected_channels(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        let old = names(&browser, cx);
        let paths = ExternalPaths(["/a/One.png", "/a/Two.pdf"].map(Into::into).into());
        let files = || ClipboardItem {
            entries: vec![ClipboardEntry::ExternalPaths(paths.clone())],
        };
        cx.write_to_clipboard(files());
        cx.dispatch_action(Paste);
        press("add-more", cx);
        // Esc adds nothing.
        cx.simulate_keystrokes("escape");
        assert_eq!(browser.read_with(cx, |b, _| b.links.next_number()), 0);
        cx.dispatch_action(Paste);
        press("add-more", cx);
        // Not the open channel, and a name that does not exist.
        cx.simulate_input("channel 3");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("nothing");
        cx.simulate_keystrokes("shift-enter");
        for _ in 0..7 {
            cx.simulate_keystrokes("backspace");
        }
        for name in ["channel 6", "channel 8"] {
            cx.simulate_input(name);
            cx.simulate_keystrokes("shift-enter");
        }
        press("picker-go", cx);
        assert_eq!(names(&browser, cx), old);
        assert_eq!(note(&browser, cx).0, "Added 2 files to 2 channels");
        cx.simulate_keystrokes(UNDO);
        assert_eq!(note(&browser, cx).0, "Removed 2 blocks from 2 channels");
    }

    #[gpui::test]
    fn a_channel_link_opens_and_other_links_do_not(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        paste("https://example.com/a", cx);
        press("add", cx);
        assert_eq!(names(&browser, cx)[0], "https://example.com/a");
        // One word is a text here, and not the name of a channel.
        paste("hello", cx);
        assert!(asks(&browser, cx));
        cx.simulate_keystrokes("escape");
        paste("https://www.are.na/ana/some-channel", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
        // This one is not from the user.
        paste("https://example.com/a", cx);
        assert!(!asks(&browser, cx));
        let text = "You can add blocks only to your own channels";
        assert_eq!(note(&browser, cx).0, text);
        paste("other", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("other"));
    }

    #[gpui::test]
    fn an_image_and_files_from_the_clipboard(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
        cx.write_to_clipboard(ClipboardItem::new_image(&image));
        cx.dispatch_action(Paste);
        cx.simulate_keystrokes("enter");
        let piece = Piece::Image(vec![1, 2, 3].into(), "image/png");
        assert_eq!(
            browser.read_with(cx, |b, _| b.links.last_piece()),
            Some(piece)
        );
        // Its place is empty until the server has it.
        assert_eq!(names(&browser, cx).len(), 3);
        let paths = ExternalPaths(["/a/One.png", "/a/Two.pdf"].map(Into::into).into());
        let files = ClipboardItem {
            entries: vec![
                ClipboardEntry::ExternalPaths(paths),
                ClipboardItem::new_string("One.png".into())
                    .entries
                    .remove(0),
            ],
        };
        cx.write_to_clipboard(files);
        cx.dispatch_action(Paste);
        cx.simulate_keystrokes("enter");
        assert_eq!(names(&browser, cx)[..2], ["Two.pdf", "One.png"]);
        let wanted = ("Added 2 files to Channel 3".to_owned(), Some(Act::Undo));
        assert_eq!(note(&browser, cx), wanted);
    }

    #[gpui::test]
    fn dropped_files_are_one_step(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        let old = names(&browser, cx);
        drop_on_grid(&["/a/1.png", "/a/2.png", "/a/3.png"], cx);
        assert_eq!(names(&browser, cx)[..3], ["3.png", "2.png", "1.png"]);
        answer(&browser, 1, Ok(900), cx);
        answer(&browser, 2, Err(Refusal::Other("a reason".into())), cx);
        assert_eq!(names(&browser, cx)[..2], ["3.png", "New 900"]);
        let wanted = "Not added to Channel 3: a reason";
        assert_eq!(note(&browser, cx), (wanted.into(), Some(Act::TryAgain)));
        press("act", cx);
        assert_eq!(names(&browser, cx)[..3], ["2.png", "3.png", "New 900"]);
        // One undo takes back all of them, also the ones without an answer.
        cx.simulate_keystrokes(UNDO);
        assert_eq!(names(&browser, cx), old);
        assert_eq!(note(&browser, cx).0, "Removed 3 blocks");
        answer(&browser, 2, Ok(901), cx);
        assert_eq!(names(&browser, cx), old);
        for number in 1..=3 {
            let result = Ok(());
            give(&browser, Event::Unlinked { number, result }, cx);
        }
        assert_eq!(names(&browser, cx), old);

        // Too many, and a channel of another person.
        let many = vec!["/a/1.png"; MOST_FILES + 1];
        drop_on_grid(&many, cx);
        assert_eq!(names(&browser, cx), old);
        let text = "Ashlar adds at most 50 files at one time";
        assert_eq!(note(&browser, cx).0, text);
        paste("https://www.are.na/ana/some-channel", cx);
        fill_kinds(&browser, &[Kind::Image], 1, 1, cx);
        drop_on_grid(&["/a/1.png"], cx);
        assert_eq!(names(&browser, cx).len(), 1);
        let text = "You can add blocks only to your own channels";
        assert_eq!(note(&browser, cx).0, text);
    }

    #[gpui::test]
    fn a_draft_goes_away_with_the_key_for_a_removal(cx: &mut TestAppContext) {
        let (browser, cx) = own_grid(cx);
        let old = names(&browser, cx);
        paste("some words", cx);
        cx.simulate_keystrokes("enter");
        let at = cx.debug_bounds("block-0").unwrap().center();
        cx.simulate_mouse_move(at, None, gpui::Modifiers::default());
        let remove = if cfg!(target_os = "macos") {
            "cmd-backspace"
        } else {
            "delete"
        };
        cx.simulate_keystrokes(remove);
        assert_eq!(names(&browser, cx), old);
        assert_eq!(browser.read_with(cx, |b, _| b.links.next_number()), 1);
        // A block that is complete now shows after the page came again.
        browser.read_with(cx, |b, _| assert!(b.channel.wanted_pages(0..2).len() < 2));
        give(&browser, Event::Refreshed("c3".into()), cx);
        browser.read_with(cx, |b, _| assert_eq!(b.channel.wanted_pages(0..2), [1, 0]));
    }
}

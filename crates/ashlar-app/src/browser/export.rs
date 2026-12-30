//! Blocks for other apps: the user saves a file, copies a link, or drags a
//! file out of the window.

use std::path::PathBuf;
use std::sync::Arc;

use ashlar_core::{BlockJob, Item, Kind, Original, links};
use gpui::{
    ClipboardItem, Context, ExternalDragPayload, FileDragPaths, Pixels, Point, SharedString,
    Window, actions,
};

use super::menu::{Act, Menu};
use super::{Browser, Quiet};

actions!(export, [SaveFile, CopyLink, CopyChannelLink]);

/// A drag this near to the edge of the window goes to another app.
const EDGE: f32 = 40.0;

#[derive(Default)]
pub(super) struct Exports {
    /// The block whose file has no place yet.
    asks: Option<u64>,
    /// The panel of the system is open, and has the keys.
    pub(super) panel: bool,
    /// Where the user saved the last file.
    folder: Option<PathBuf>,
    saved: Option<PathBuf>,
    out: Option<Out>,
}

/// The file of the block that the user drags.
struct Out {
    job: BlockJob,
    file: Lent,
    /// The block is near the edge, or it was there: a download is correct.
    wanted: bool,
    /// The file was late, so the user must drag it again.
    late: bool,
}

enum Lent {
    /// The engine looks on this computer.
    Looks,
    NotHere,
    Loads,
    Ready(PathBuf),
}

/// The name of the button that shows a saved file.
pub(super) const SHOW: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show the file"
};

/// The block has a file, and not only a picture that the server made.
pub(super) fn has_file(item: &Item) -> bool {
    matches!(item.kind, Kind::Image | Kind::Attachment) && item.is_block() && item.id != 0
}

/// The address of an item on the website, and what it is.
pub(super) fn link(item: &Item) -> Option<(String, &'static str)> {
    match (item.kind, &item.slug) {
        (Kind::Channel, Some(slug)) => Some((links::channel_url(slug), "channel")),
        _ if item.is_block() && item.id != 0 => Some((links::block_url(item.id), "block")),
        _ => None,
    }
}

/// The folder for downloads of the user.
fn downloads() -> PathBuf {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = PathBuf::from(std::env::var_os(home).unwrap_or_default());
    let folder = home.join("Downloads");
    if folder.is_dir() { folder } else { home }
}

impl Browser {
    /// The file of the block at this place in the list.
    pub(super) fn file_at(&self, index: usize) -> Option<BlockJob> {
        let item = self.list().item(index).filter(|item| has_file(item))?;
        Some(self.job(index, item))
    }

    /// Saves the file of the menu, or of the block that the keys mean.
    pub(super) fn save_file(&mut self, _: &SaveFile, window: &mut Window, cx: &mut Context<Self>) {
        let of_menu = match self.menu.take() {
            Some(Menu::Block { file, .. }) => file,
            _ => None,
        };
        cx.notify();
        if of_menu.is_none() && self.is_selecting() {
            return self.tell("Ashlar saves one file at a time, with a right click", cx);
        }
        let index = self.target(Some(window.mouse_position()), cx);
        match of_menu.or_else(|| self.file_at(index?)) {
            Some(job) => {
                self.exports.asks = Some(job.id);
                self.engine.find_original(job);
            }
            None => self.tell("Put the mouse on an image or on a file first", cx),
        }
    }

    /// The file has a name now, so the panel of the system can open.
    pub(super) fn take_original(
        &mut self,
        block: u64,
        file: Result<Original, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.exports.asks.take_if(|asks| *asks == block).is_none() {
            return;
        }
        let file = match file {
            Ok(file) => file,
            Err(error) => return self.tell(error, cx),
        };
        // The panel would take the focus of the user.
        if self.exports.panel || cx.has_global::<Quiet>() {
            return;
        }
        let folder = self.exports.folder.clone().unwrap_or_else(downloads);
        let place = cx.prompt_for_new_path(&folder, Some(&file.file_name()));
        self.exports.panel = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let place = place.await;
            let _ = this.update(cx, |this, cx| {
                this.exports.panel = false;
                cx.notify();
                match place {
                    Ok(Ok(Some(path))) => {
                        this.exports.folder = path.parent().map(Into::into);
                        this.engine.save_file(file, path);
                        this.tell_with("Saves the file…", None, None, cx);
                    }
                    Ok(Err(error)) => this.tell(format!("The file is not saved: {error}"), cx),
                    // The user does not want it.
                    Ok(Ok(None)) | Err(_) => {}
                }
            });
        })
        .detach();
    }

    pub(super) fn take_saved(&mut self, file: Result<PathBuf, String>, cx: &mut Context<Self>) {
        match file {
            Ok(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let text = format!("{name} is saved");
                self.exports.saved = Some(path);
                self.tell_with(text, Some(Act::ShowFile), Some(super::menu::LONG_NOTE), cx);
            }
            Err(error) => self.tell(error, cx),
        }
    }

    pub(super) fn show_saved(&mut self, cx: &mut Context<Self>) {
        self.note = None;
        cx.notify();
        if let Some(path) = &self.exports.saved {
            cx.reveal_path(path);
        }
    }

    /// The link of the menu, of the block that the keys mean, or of the open
    /// channel.
    pub(super) fn copy_link(&mut self, _: &CopyLink, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let found = match self.menu.take() {
            Some(Menu::Block { item, .. }) => link(&item),
            Some(Menu::Channel { channel, .. }) => link(&channel),
            _ if self.settings_open => None,
            _ => {
                let index = self.target(Some(window.mouse_position()), cx);
                let item = index.and_then(|index| self.list().item(index));
                item.and_then(|item| link(item))
                    .or_else(|| self.channel_link())
            }
        };
        self.put_link(found, cx);
    }

    pub(super) fn copy_channel_link(
        &mut self,
        _: &CopyChannelLink,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.put_link(self.channel_link(), cx);
    }

    /// The link of the open channel.
    pub(super) fn channel_link(&self) -> Option<(String, &'static str)> {
        let slug = self.slug.as_ref().filter(|_| !self.shows_page())?;
        Some((links::channel_url(slug), "channel"))
    }

    fn put_link(&mut self, found: Option<(String, &'static str)>, cx: &mut Context<Self>) {
        match found {
            Some((link, what)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(link));
                self.tell(format!("Link to the {what} copied"), cx);
            }
            None => self.tell("Put the mouse on a block, or open a channel first", cx),
        }
    }

    /// The user can drag the file of this block to another app. Only macOS
    /// permits it.
    pub(super) fn can_lend(&self, item: &Item) -> bool {
        cfg!(target_os = "macos") && has_file(item) && !self.is_selecting()
    }

    /// A drag starts. In a channel that the user can order, it is probably
    /// only a move, and that needs no download.
    pub(super) fn start_out(&mut self, index: usize, item: &Arc<Item>, cx: &mut Context<Self>) {
        self.exports.out = None;
        if self.can_lend(item) {
            let (job, wanted) = (self.job(index, item), !self.can_order(cx));
            self.engine.lend_file(job.clone(), wanted);
            self.exports.out = Some(Out {
                job,
                file: if wanted { Lent::Loads } else { Lent::Looks },
                wanted,
                late: false,
            });
        }
    }

    /// The block moves with the mouse.
    pub(super) fn carry_out(&mut self, at: Point<Pixels>, window: &Window) {
        let (size, x, y) = (window.viewport_size(), at.x.as_f32(), at.y.as_f32());
        let (right, bottom) = (size.width.as_f32() - x, size.height.as_f32() - y);
        if x.min(y).min(right).min(bottom) < EDGE {
            self.want_out();
        }
    }

    fn want_out(&mut self) {
        let Some(out) = &mut self.exports.out else {
            return;
        };
        out.wanted = true;
        if matches!(out.file, Lent::NotHere) {
            out.file = Lent::Loads;
            self.engine.lend_file(out.job.clone(), true);
        }
    }

    pub(super) fn take_lent(
        &mut self,
        block: u64,
        file: Result<Option<PathBuf>, String>,
        cx: &mut Context<Self>,
    ) {
        let out = self.exports.out.as_mut().filter(|out| out.job.id == block);
        let Some(out) = out else {
            return;
        };
        match file {
            Ok(Some(path)) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let text = format!("{name} is here now. Drag it again.");
                out.file = Lent::Ready(path);
                if std::mem::take(&mut out.late) {
                    self.tell_with(text, None, Some(super::menu::LONG_NOTE), cx);
                }
            }
            Ok(None) => {
                out.file = Lent::NotHere;
                if out.wanted {
                    self.want_out();
                }
            }
            Err(error) => {
                let late = out.late;
                self.exports.out = None;
                if late {
                    self.tell(error, cx);
                }
            }
        }
    }

    /// The mouse leaves the window with a block. The system wants the file at
    /// this moment, and asks only one time in a drag.
    pub(super) fn hand_out(
        &mut self,
        item: &Item,
        cx: &mut Context<Self>,
    ) -> Option<ExternalDragPayload> {
        let out = self.exports.out.as_mut();
        let out = out.filter(|out| out.job.id == item.id)?;
        if let Lent::Ready(path) = &out.file {
            let files = FileDragPaths::new([(path.clone(), false)]);
            return Some(ExternalDragPayload::Files(files));
        }
        out.late = true;
        self.want_out();
        let text = SharedString::from("The file comes from Are.na. Drag it again in a moment.");
        self.tell_with(text, None, None, cx);
        None
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use crate::browser::RemoveBlock;
    use ashlar_core::Event;
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};

    fn note(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Option<String> {
        browser.read_with(cx, |b, _| Some(b.note.as_ref()?.text()))
    }

    fn click(name: &'static str, button: MouseButton, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(name).expect(name).center();
        cx.simulate_mouse_down(at, button, Modifiers::default());
        cx.simulate_mouse_up(at, button, Modifiers::default());
    }

    fn original(block: u64) -> Original {
        Original {
            block,
            url: "https://example.com/a".into(),
            name: "A gate".into(),
            extension: "jpg".into(),
            bytes: 0,
        }
    }

    /// A channel of the user with an image, a text and a file, 100 to 102.
    fn grid(cx: &mut TestAppContext) -> (Entity<Browser>, &mut VisualTestContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        press("channel-2", cx);
        let kinds = [Kind::Image, Kind::Text, Kind::Attachment];
        fill_kinds(&browser, &kinds, 3, 1, cx);
        (browser, cx)
    }

    fn copied(cx: &mut VisualTestContext) -> Option<String> {
        cx.read_from_clipboard()?.text()
    }

    #[gpui::test]
    fn a_file_goes_where_the_user_wants(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        // A text has no file.
        click("block-1", MouseButton::Right, cx);
        assert!(cx.debug_bounds("save-file").is_none());
        cx.simulate_keystrokes("escape");
        click("block-0", MouseButton::Right, cx);
        click("save-file", MouseButton::Left, cx);
        // An answer for another block opens nothing.
        let file = |id| Event::Original {
            block: id,
            file: Ok(original(id)),
        };
        give(&browser, file(102), cx);
        assert!(!cx.did_prompt_for_new_path());
        give(&browser, file(100), cx);
        assert!(cx.did_prompt_for_new_path());
        // The panel of the system has the keys now, and not the menu.
        cx.dispatch_action(RemoveBlock);
        assert_eq!(browser.read_with(cx, |b, _| b.links.count()), 0);
        cx.simulate_new_path_selection(|folder| Some(folder.join("Mine.jpg")));
        cx.run_until_parked();
        assert_eq!(note(&browser, cx).as_deref(), Some("Saves the file…"));
        give(&browser, Event::Saved(Ok("/a/Mine.jpg".into())), cx);
        assert_eq!(note(&browser, cx).as_deref(), Some("Mine.jpg is saved"));
        assert!(cx.debug_bounds("act").is_some());
        give(&browser, Event::Saved(Err("No place".into())), cx);
        assert_eq!(note(&browser, cx).as_deref(), Some("No place"));

        // The user closes the panel.
        browser.update(cx, |b, _| b.note = None);
        click("block-2", MouseButton::Right, cx);
        click("save-file", MouseButton::Left, cx);
        give(&browser, file(102), cx);
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert_eq!(note(&browser, cx), None);
        assert!(!browser.read_with(cx, |b, _| b.exports.panel));
    }

    #[gpui::test]
    fn the_links_of_blocks_and_channels(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        let key = format!("{MAIN_KEY}-shift-c");
        click("block-1", MouseButton::Right, cx);
        click("copy-link", MouseButton::Left, cx);
        assert_eq!(copied(cx).as_deref(), Some("https://www.are.na/block/101"));
        assert_eq!(
            note(&browser, cx).as_deref(),
            Some("Link to the block copied")
        );
        // The mouse is on no block, so it is the open channel.
        cx.simulate_mouse_move(point(px(1270.0), px(830.0)), None, Modifiers::default());
        cx.simulate_keystrokes(&key);
        assert_eq!(copied(cx).as_deref(), Some("https://www.are.na/channel/c2"));
        let at = cx.debug_bounds("block-2").unwrap().center();
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.simulate_keystrokes(&key);
        assert_eq!(copied(cx).as_deref(), Some("https://www.are.na/block/102"));
        click("channel-4", MouseButton::Right, cx);
        click("copy-link", MouseButton::Left, cx);
        assert_eq!(copied(cx).as_deref(), Some("https://www.are.na/channel/c4"));
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn a_file_leaves_the_window(cx: &mut TestAppContext) {
        let (browser, cx) = grid(cx);
        let drag = |cx: &mut VisualTestContext| {
            let from = cx.debug_bounds("block-0").unwrap().center();
            cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
            let near = from + point(px(20.0), px(20.0));
            for to in [near, near, point(px(600.0), px(400.0))] {
                cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
            }
        };
        let leave = |cx: &mut VisualTestContext| {
            let to = point(px(1400.0), px(400.0));
            cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        };
        let state = |cx: &mut VisualTestContext| {
            browser.read_with(cx, |b, _| {
                let out = b.exports.out.as_ref().unwrap();
                match &out.file {
                    Lent::Looks => "looks",
                    Lent::NotHere => "not here",
                    Lent::Loads => "loads",
                    Lent::Ready(_) => "ready",
                }
            })
        };
        let lent = |path: Option<&str>| Event::Lent {
            block: 100,
            file: Ok(path.map(Into::into)),
        };
        // In the user's own channel, a move needs no download.
        drag(cx);
        assert_eq!(state(cx), "looks");
        give(&browser, lent(None), cx);
        assert_eq!(state(cx), "not here");
        leave(cx);
        assert_eq!(state(cx), "loads");
        assert!(note(&browser, cx).unwrap().starts_with("The file comes"));
        give(&browser, lent(Some("/a/A gate.jpg")), cx);
        let text = "A gate.jpg is here now. Drag it again.";
        assert_eq!(note(&browser, cx).as_deref(), Some(text));
        // Nothing moved in the channel.
        assert_eq!(browser.read_with(cx, |b, _| b.links.count()), 0);

        browser.update(cx, |b, _| b.note = None);
        drag(cx);
        give(&browser, lent(Some("/a/A gate.jpg")), cx);
        let files = browser.update(cx, |b, cx| {
            let item = b.list().item(0).unwrap().clone();
            b.hand_out(&item, cx)
        });
        let file = ("/a/A gate.jpg".into(), false);
        let files_of_drag = ExternalDragPayload::Files(FileDragPaths::new([file]));
        assert_eq!(files, Some(files_of_drag));
        leave(cx);
        assert_eq!(note(&browser, cx), None);
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn in_the_channel_of_another_person(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Image, Kind::Text], 2, 1, cx);
        let from = cx.debug_bounds("block-0").unwrap().center();
        let to = cx.debug_bounds("block-1").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        for at in [from + point(px(20.0), px(0.0)), to, to] {
            cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
        }
        // A drag is only for another app here: the file comes at once, and no
        // line shows a new place.
        assert!(browser.read_with(cx, |b, _| b.exports.out.as_ref().unwrap().wanted));
        assert!(cx.debug_bounds("gap").is_none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        assert_eq!(browser.read_with(cx, |b, _| b.links.count()), 0);
        assert!(shown(&browser, cx).is_none());
    }
}

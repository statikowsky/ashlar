//! The menu of a block, the menus for the order, the copy of an image for
//! other apps, and the notes at the bottom of the window.

use std::sync::Arc;
use std::time::Duration;

use ashlar_core::page::Scope;
use ashlar_core::{BlockJob, BlockOrder, ChannelOrder, ConnectionOrder, Item, Kind};
use gpui::prelude::*;
use gpui::{
    Action, Anchor, AnyElement, Bounds, ClipboardEntry, ClipboardItem, Context, Image, ImageFormat,
    MouseButton, Pixels, Point, SharedString, Task, Window, anchored, div, point, px,
};

use super::explore::{LookIn, SortResults};
use super::export::{self, SHOW};
use super::{
    Browser, Connect, CopyImage, CopyLink, DeleteChannel, EditBlock, EditChannel, MoveToBottom,
    MoveToTop, OrderBlocks, OrderChannels, OrderOthers, RemoveBlock, SaveFile, SelectBlock,
    SignInPanel, Undo,
};
use crate::theme::Theme;
use crate::tools::key_for;

/// A note about something that is done goes away after this time.
const NOTE_TIME: Duration = Duration::from_secs(2);
/// For a note with something to read or to click.
pub(super) const LONG_NOTE: Duration = Duration::from_secs(6);

pub enum Menu {
    /// After a right click on a block.
    Block {
        /// The list can change while the menu is open, so these are not
        /// places.
        item: Arc<Item>,
        /// If the block has an image.
        image: Option<BlockJob>,
        /// If the block has a file to save.
        file: Option<BlockJob>,
        /// The user's channel that has it.
        home: Option<Item>,
        at: Point<Pixels>,
    },
    /// After a right click on a channel in the sidebar.
    Channel { channel: Item, at: Point<Pixels> },
    /// The order of the user's channels, below this button.
    Channels(Bounds<Pixels>),
    /// The order of the blocks.
    Blocks(Bounds<Pixels>),
    /// The order of the other channels of the open block.
    Others(Bounds<Pixels>),
    /// The order of the results from Are.na.
    Sorts(Bounds<Pixels>),
    /// Where the search in Are.na looks.
    Scopes(Bounds<Pixels>),
}

/// The name of an order as a command.
pub fn order_channels(order: ChannelOrder) -> &'static str {
    match order {
        ChannelOrder::Changed => "Last Changed Channels First",
        ChannelOrder::Name => "Channels by Name",
        ChannelOrder::Size => "Channels with the Most Blocks First",
    }
}

pub fn order_blocks(order: BlockOrder) -> &'static str {
    match order {
        BlockOrder::Channel => "Blocks in the Order of the Channel",
        BlockOrder::Newest => "Newest Blocks First",
        BlockOrder::Oldest => "Oldest Blocks First",
    }
}

fn block_order(order: BlockOrder) -> &'static str {
    match order {
        BlockOrder::Channel => "Order of the channel",
        BlockOrder::Newest => "Newest first",
        BlockOrder::Oldest => "Oldest first",
    }
}

fn other_order(order: ConnectionOrder) -> &'static str {
    match order {
        ConnectionOrder::Newest => "Newest first",
        ConnectionOrder::Oldest => "Oldest first",
        ConnectionOrder::Name => channel_order(ChannelOrder::Name),
        ConnectionOrder::Size => channel_order(ChannelOrder::Size),
        ConnectionOrder::Changed => channel_order(ChannelOrder::Changed),
    }
}

fn channel_order(order: ChannelOrder) -> &'static str {
    match order {
        ChannelOrder::Changed => "Last changed first",
        ChannelOrder::Name => "By name",
        ChannelOrder::Size => "Most blocks first",
    }
}

/// What the button of a note does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Undo,
    TryAgain,
    NewToken,
    /// The file that the user saved.
    ShowFile,
}

/// A short text over all other parts.
pub struct Note {
    text: SharedString,
    pub(super) act: Option<Act>,
    /// Removes the note.
    _end: Option<Task<()>>,
}

#[cfg(all(test, feature = "shots"))]
impl Note {
    pub(super) fn text(&self) -> String {
        self.text.to_string()
    }
}

impl Browser {
    pub(super) fn open_menu(&mut self, index: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let image = self.image_of(index);
        let file = self.file_at(index);
        let home = self.home_of(index, cx);
        let item = self.list().item(index);
        let item =
            item.filter(|item| export::link(item).is_some() || image.is_some() || home.is_some());
        let item = item.cloned();
        self.menu = item.map(|item| Menu::Block {
            item,
            image,
            file,
            home,
            at,
        });
        cx.notify();
    }

    /// The block at this place, if it has an image.
    fn image_of(&self, index: usize) -> Option<BlockJob> {
        let item = self.list().item(index)?;
        item.thumb.is_some().then(|| self.job(index, item))
    }

    /// The image of the menu, of the open block, or of the selected result.
    pub(super) fn image_to_copy(&self, cx: &gpui::App) -> Option<BlockJob> {
        if let Some(menu) = &self.menu {
            return match menu {
                Menu::Block { image, .. } => image.clone(),
                _ => None,
            };
        }
        if self.settings_open || self.sign_in != SignInPanel::Closed {
            return None;
        }
        let index = match self.block_is_open(cx) {
            true => self.at,
            false => self.search.as_ref()?.cursor?,
        };
        self.image_of(index)
    }

    /// The original image can be on the network, so the copy comes later.
    pub(super) fn copy_image(&mut self, _: &CopyImage, _: &mut Window, cx: &mut Context<Self>) {
        let block = self.image_to_copy(cx);
        self.menu = None;
        if let Some(block) = block {
            self.engine.copy_image(block);
            self.tell_with("Copies the image…", None, None, cx);
        }
        cx.notify();
    }

    pub(super) fn take_copy(&mut self, image: Result<Vec<u8>, String>, cx: &mut Context<Self>) {
        let bytes = match image {
            Ok(bytes) => bytes,
            Err(error) => return self.tell(error, cx),
        };
        let image = Image {
            format: ImageFormat::Png,
            bytes,
            id: 0,
        };
        let entries = vec![ClipboardEntry::Image(image)];
        cx.write_to_clipboard(ClipboardItem { entries });
        self.tell("Image copied", cx);
    }

    pub(super) fn tell(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.tell_with(text, None, Some(NOTE_TIME), cx);
    }

    /// Without `time`, the note stays until the next one, or until Esc.
    pub(super) fn tell_with(
        &mut self,
        text: impl Into<SharedString>,
        act: Option<Act>,
        time: Option<Duration>,
        cx: &mut Context<Self>,
    ) {
        let end = time.map(|time| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(time).await;
                let _ = this.update(cx, |this, cx| {
                    this.note = None;
                    cx.notify();
                });
            })
        });
        self.note = Some(Note {
            text: text.into(),
            act,
            _end: end,
        });
        cx.notify();
    }

    /// The menu lies over the full window: the next click only closes it.
    pub(super) fn menu(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let menu = self.menu.as_ref()?;
        let (over, muted) = (theme.selected, theme.text_muted);
        let line = |id: &'static str, name: SharedString| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .px_3()
                .py_1()
                .flex()
                .gap_2()
                .cursor_pointer()
                .hover(move |style| style.bg(over))
                .child(div().flex_1().min_w_0().truncate().child(name))
        };
        let key = |action: &dyn Action| {
            let key = key_for(action, cx);
            key.map(|key| div().pl_4().text_color(muted).child(key))
        };
        // The order that is on has a mark.
        let order = |id, name: &'static str, on: bool, action: Box<dyn Action>| {
            let mark = div().w(px(12.0)).children(on.then_some("✓"));
            line(id, name.into())
                .flex_row_reverse()
                .child(mark)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.menu = None;
                    window.dispatch_action(action.boxed_clone(), cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        let link = || {
            line("copy-link", "Copy link".into())
                .children(key(&CopyLink))
                .on_click(cx.listener(|this, _, window, cx| this.copy_link(&CopyLink, window, cx)))
                .into_any_element()
        };
        let (place, lines): (_, Vec<AnyElement>) = match menu {
            Menu::Block {
                item,
                image,
                file,
                home,
                at,
            } => {
                let connect = self.can_connect(item).map(|_| {
                    line("connect", "Connect…".into())
                        .children(key(&Connect))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.connect(&Connect, window, cx)),
                        )
                        .into_any_element()
                });
                let copy = image.as_ref().map(|_| {
                    line("copy-image", "Copy image".into())
                        .children(key(&CopyImage))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.copy_image(&CopyImage, window, cx);
                        }))
                        .into_any_element()
                });
                let save = file.as_ref().map(|_| {
                    let name = match item.kind {
                        Kind::Image => "Save image…",
                        _ => "Save file…",
                    };
                    line("save-file", name.into())
                        .children(key(&SaveFile))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save_file(&SaveFile, window, cx);
                        }))
                        .into_any_element()
                });
                let remove = home.as_ref().map(|home| {
                    let title = home.title.as_deref().unwrap_or_default();
                    line("remove", format!("Remove from {title}").into())
                        .children(key(&RemoveBlock))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.remove_block(&RemoveBlock, window, cx);
                        }))
                        .into_any_element()
                });
                // The menu shows only what changes the order.
                let place = self
                    .channel
                    .find(item.key())
                    .filter(|_| home.is_some() && !item.key().is_draft() && self.can_order(cx));
                let top = place.filter(|place| *place > 0).map(|_| {
                    line("move-top", "Move to the top".into())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.move_to_top(&MoveToTop, window, cx);
                        }))
                        .into_any_element()
                });
                let last = self.channel.len().saturating_sub(1);
                let bottom = place.filter(|place| *place < last).map(|_| {
                    line("move-bottom", "Move to the bottom".into())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.move_to_bottom(&MoveToBottom, window, cx);
                        }))
                        .into_any_element()
                });
                let edit = self.can_edit(item, cx).then(|| {
                    line("edit-block", "Edit…".into())
                        .children(key(&EditBlock))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.edit_block(&EditBlock, window, cx);
                        }))
                        .into_any_element()
                });
                let select = self.can_connect(item).map(|item| {
                    let name = match self.is_selected(item.key()) {
                        true => "Do not select",
                        false => "Select",
                    };
                    line("select-block", name.into())
                        .children(key(&SelectBlock))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.select_block(&SelectBlock, window, cx);
                        }))
                        .into_any_element()
                });
                let link = export::link(item).is_some().then(link);
                let lines = select
                    .into_iter()
                    .chain(connect)
                    .chain(edit)
                    .chain(copy)
                    .chain(save)
                    .chain(link)
                    .chain(top);
                let lines = lines.chain(bottom).chain(remove);
                (anchored().position(*at), lines.collect())
            }
            Menu::Channel { channel, at } => {
                let slug = channel.slug.as_ref();
                let is_own = slug.is_some_and(|slug| self.own(slug, cx).is_some());
                let edit = line("edit-channel", "Edit…".into()).on_click(
                    cx.listener(|this, _, window, cx| this.edit_channel(&EditChannel, window, cx)),
                );
                let delete = line("delete-channel", "Delete…".into()).on_click(cx.listener(
                    |this, _, window, cx| this.delete_channel(&DeleteChannel, window, cx),
                ));
                let [edit, delete] =
                    [edit, delete].map(|line| is_own.then(|| line.into_any_element()));
                let lines = edit.into_iter().chain([link()]).chain(delete);
                (anchored().position(*at), lines.collect())
            }
            Menu::Channels(button) => {
                let lines = ChannelOrder::ALL.map(|it| {
                    let id = match it {
                        ChannelOrder::Changed => "channels-changed",
                        ChannelOrder::Name => "channels-name",
                        ChannelOrder::Size => "channels-size",
                    };
                    let on = it == self.channel_order;
                    order(id, channel_order(it), on, Box::new(OrderChannels(it)))
                });
                (below(*button), lines.into())
            }
            Menu::Blocks(button) => {
                let lines = BlockOrder::ALL.map(|it| {
                    let id = match it {
                        BlockOrder::Channel => "blocks-channel",
                        BlockOrder::Newest => "blocks-newest",
                        BlockOrder::Oldest => "blocks-oldest",
                    };
                    let on = it == self.block_order();
                    order(id, block_order(it), on, Box::new(OrderBlocks(it)))
                });
                (below(*button), lines.into())
            }
            Menu::Others(button) => {
                let (now, choices) = self.viewer.read(cx).channel_orders()?;
                let lines = choices.into_iter().map(|it| {
                    let name = other_order(it);
                    order(name, name, it == now, Box::new(OrderOthers(it)))
                });
                (below(*button), lines.collect())
            }
            Menu::Sorts(button) => {
                let (now, choices) = self.sorts()?;
                let lines = choices.iter().map(|&it| {
                    let on = it.name() == now.name();
                    order(it.name(), it.name(), on, Box::new(SortResults(it)))
                });
                (below(*button), lines.collect())
            }
            Menu::Scopes(button) => {
                let (look, _) = self.explores()?;
                let lines = Scope::ALL.map(|it| {
                    let on = it == look.scope;
                    order(it.name(), it.name(), on, Box::new(LookIn(it)))
                });
                (below(*button), lines.into())
            }
        };
        let list = div()
            .py_1()
            .min_w(px(180.0))
            .max_w(px(360.0))
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.line_hover)
            .text_size(px(13.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(lines);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.menu = None;
            cx.notify();
        };
        Some(
            div()
                .id("menu")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| close(this, cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| close(this, cx)),
                )
                .child(place.snap_to_window_with_margin(px(8.0)).child(list)),
        )
    }

    pub(super) fn order_channels(
        &mut self,
        order: &OrderChannels,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.channel_order = order.0;
        self.engine.save_channel_order(order.0);
        if let Some(sidebar) = &self.sidebar {
            sidebar.update(cx, |sidebar, cx| sidebar.set_order(order.0, cx));
        }
        cx.notify();
    }

    pub(super) fn order_blocks(
        &mut self,
        order: &OrderBlocks,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slug) = self.slug.clone().filter(|_| self.has_block_order(cx)) else {
            return self.tell("Open a channel first, to order its blocks", cx);
        };
        if self.block_order() == order.0 {
            return;
        }
        self.engine.save_block_order(slug.clone(), order.0);
        self.block_orders.insert(slug, order.0);
        self.channel = self.channel.emptied();
        self.message = None;
        self.open_slug();
        self.show_edits(cx);
        self.start_list(0.0);
        cx.notify();
    }

    pub(super) fn order_others(
        &mut self,
        order: &OrderOthers,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.viewer
            .update(cx, |viewer, cx| viewer.order_channels(order.0, cx));
    }

    fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Act::Undo => self.undo(&Undo, window, cx),
            Act::TryAgain => self.try_again(cx),
            Act::NewToken => self.ask_for_token(window, cx),
            Act::ShowFile => self.show_saved(cx),
        }
    }

    pub(super) fn note(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let batch = self.batch_line(theme, cx);
        if self.note.is_none() && batch.is_none() {
            return None;
        }
        let note = self
            .note
            .as_ref()
            .map(|note| self.note_line(note, theme, cx));
        Some(
            div()
                .absolute()
                .bottom(px(24.0))
                .left_0()
                .w_full()
                .px_4()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .children(batch)
                .children(note),
        )
    }

    fn note_line(
        &self,
        note: &Note,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let button = note.act.map(|act| {
            let name = match act {
                Act::Undo => format!("Undo {}", key_for(&Undo, cx).unwrap_or_default()),
                Act::TryAgain => "Try again".into(),
                Act::NewToken => "New token…".into(),
                Act::ShowFile => SHOW.into(),
            };
            div()
                .id("act")
                .debug_selector(|| "act".into())
                .flex_none()
                .cursor_pointer()
                .underline()
                .text_decoration_color(theme.line_hover)
                .on_click(cx.listener(move |this, _, window, cx| this.act(act, window, cx)))
                .child(name)
        });
        div()
            .debug_selector(|| "note".into())
            .occlude()
            .max_w_full()
            .px_3()
            .py_1()
            .flex()
            .gap_4()
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.line_hover)
            .text_size(px(13.0))
            // A click here must not close the panel below.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().min_w_0().truncate().child(note.text.clone()))
            .children(button)
    }
}

/// The place of a menu below its button.
fn below(button: Bounds<Pixels>) -> gpui::Anchored {
    anchored()
        .attach(button, Anchor::BottomLeft)
        .offset(point(px(0.0), px(4.0)))
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use ashlar_core::Event;
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

    fn right_click(name: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(name).expect(name).center();
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    }

    fn note(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Option<String> {
        browser.read_with(cx, |b, _| Some(b.note.as_ref()?.text.to_string()))
    }

    #[gpui::test]
    fn the_menu_copies_an_image(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Image, Kind::Text], 2, 1, cx);
        let has_menu = |cx: &mut VisualTestContext| cx.debug_bounds("copy-image").is_some();

        // A text has no image. The first click outside only closes the menu.
        right_click("block-1", cx);
        assert!(!has_menu(cx));
        cx.simulate_keystrokes("escape");
        right_click("block-0", cx);
        assert!(has_menu(cx));
        let text = cx.debug_bounds("block-1").unwrap().center();
        cx.simulate_click(text, Modifiers::default());
        assert!(!has_menu(cx) && shown(&browser, cx).is_none());
        right_click("block-0", cx);
        cx.simulate_keystrokes("escape");
        assert!(!has_menu(cx));
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));

        right_click("block-0", cx);
        let copy = cx.debug_bounds("copy-image").unwrap().center();
        cx.simulate_click(copy, Modifiers::default());
        assert!(!has_menu(cx) && shown(&browser, cx).is_none());
        assert_eq!(note(&browser, cx).as_deref(), Some("Copies the image…"));
        give(&browser, Event::Copied(Ok(vec![1, 2, 3])), cx);
        let item = cx.read_from_clipboard().unwrap();
        let [ClipboardEntry::Image(image)] = &item.entries[..] else {
            panic!("no image");
        };
        assert_eq!(
            (image.format, &image.bytes[..]),
            (ImageFormat::Png, &[1, 2, 3][..])
        );
        assert!(cx.debug_bounds("note").is_some());
        cx.executor().advance_clock(NOTE_TIME);
        cx.run_until_parked();
        assert_eq!(note(&browser, cx), None);
    }

    #[gpui::test]
    fn an_open_block_copies_its_image(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        let copy = if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-c"
        };
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Image, Kind::Text], 2, 1, cx);
        // In the grid, the key does not know which image.
        cx.simulate_keystrokes(copy);
        assert_eq!(note(&browser, cx), None);
        open_first(&browser, cx);
        right_click("picture", cx);
        assert!(cx.debug_bounds("copy-image").is_some());
        cx.simulate_keystrokes("escape");
        assert!(shown(&browser, cx).is_some());
        cx.simulate_keystrokes(copy);
        assert!(note(&browser, cx).is_some());
        give(&browser, Event::Copied(Err("No image".into())), cx);
        assert_eq!(note(&browser, cx).as_deref(), Some("No image"));
    }
}

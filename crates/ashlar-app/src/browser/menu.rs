//! The menu of a block, the copy of its image for other apps, and the notes
//! at the bottom of the window.

use std::sync::Arc;
use std::time::Duration;

use ashlar_core::{BlockJob, Item};
use gpui::prelude::*;
use gpui::{
    ClipboardEntry, ClipboardItem, Context, Image, ImageFormat, MouseButton, Pixels, Point,
    SharedString, Task, Window, anchored, div, px,
};

use super::{Browser, Connect, CopyImage, SignInPanel, Undo};
use crate::theme::Theme;

/// A note about something that is done goes away after this time.
const NOTE_TIME: Duration = Duration::from_secs(2);
const COPY_KEY: &str = if cfg!(target_os = "macos") {
    "⌘C"
} else {
    "Ctrl+C"
};
const UNDO_KEY: &str = if cfg!(target_os = "macos") {
    "⌘Z"
} else {
    "Ctrl+Z"
};

/// The menu after a right click on a block.
pub struct Menu {
    /// The list can change while the menu is open, so these are not places.
    pub(super) item: Arc<Item>,
    /// If the block has an image.
    image: Option<BlockJob>,
    at: Point<Pixels>,
}

/// What the button of a note does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Undo,
    TryAgain,
    NewToken,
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
        let item = self.list().item(index);
        let item = item.filter(|item| image.is_some() || self.can_connect(item).is_some());
        let item = item.cloned();
        self.menu = item.map(|item| Menu { item, image, at });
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
            return menu.image.clone();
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
        let line = |id: &'static str, name: &'static str, key: &'static str| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .px_3()
                .py_1()
                .flex()
                .justify_between()
                .gap_6()
                .cursor_pointer()
                .hover(move |style| style.bg(over))
                .child(name)
                .child(div().text_color(muted).child(key))
        };
        let connect = self.can_connect(&menu.item).map(|_| {
            line("connect", "Connect…", "K")
                .on_click(cx.listener(|this, _, window, cx| this.connect(&Connect, window, cx)))
        });
        let copy = menu.image.as_ref().map(|_| {
            line("copy-image", "Copy image", COPY_KEY).on_click(
                cx.listener(|this, _, window, cx| this.copy_image(&CopyImage, window, cx)),
            )
        });
        let list = div()
            .py_1()
            .min_w(px(180.0))
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.line_hover)
            .text_size(px(13.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(connect)
            .children(copy);
        let place = anchored().position(menu.at);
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

    fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Act::Undo => self.undo(&Undo, window, cx),
            Act::TryAgain => self.try_again(cx),
            Act::NewToken => self.ask_for_token(window, cx),
        }
    }

    pub(super) fn note(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let note = self.note.as_ref()?;
        let button = note.act.map(|act| {
            let name = match act {
                Act::Undo => format!("Undo {UNDO_KEY}"),
                Act::TryAgain => "Try again".into(),
                Act::NewToken => "New token…".into(),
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
        let text = div()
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
            .children(button);
        Some(
            div()
                .absolute()
                .bottom(px(24.0))
                .left_0()
                .w_full()
                .px_4()
                .flex()
                .justify_center()
                .child(text),
        )
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use ashlar_core::{Event, Kind};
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

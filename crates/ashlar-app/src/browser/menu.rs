//! The menu of an image, and the copy of the image for other apps.

use std::time::Duration;

use ashlar_core::BlockJob;
use gpui::prelude::*;
use gpui::{
    ClipboardEntry, ClipboardItem, Context, Image, ImageFormat, MouseButton, Pixels, Point,
    SharedString, Task, Window, anchored, div, px,
};

use super::{Browser, CopyImage, SignInPanel};
use crate::theme::Theme;

/// A note about something that is done goes away after this time.
const NOTE_TIME: Duration = Duration::from_secs(2);
const COPY_KEY: &str = if cfg!(target_os = "macos") {
    "⌘C"
} else {
    "Ctrl+C"
};

/// The menu after a right click on an image.
pub struct Menu {
    /// The list can change while the menu is open, so this is not a place.
    block: BlockJob,
    at: Point<Pixels>,
}

/// A short text over all other parts.
pub struct Note {
    text: SharedString,
    /// Removes the note.
    _end: Option<Task<()>>,
}

impl Browser {
    pub(super) fn open_menu(&mut self, index: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = self.image_of(index).map(|block| Menu { block, at });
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
            return Some(menu.block.clone());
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
            self.tell("Copies the image…", false, cx);
        }
        cx.notify();
    }

    pub(super) fn take_copy(&mut self, image: Result<Vec<u8>, String>, cx: &mut Context<Self>) {
        let bytes = match image {
            Ok(bytes) => bytes,
            Err(error) => return self.tell(error, true, cx),
        };
        let image = Image {
            format: ImageFormat::Png,
            bytes,
            id: 0,
        };
        let entries = vec![ClipboardEntry::Image(image)];
        cx.write_to_clipboard(ClipboardItem { entries });
        self.tell("Image copied", true, cx);
    }

    fn tell(&mut self, text: impl Into<SharedString>, ends: bool, cx: &mut Context<Self>) {
        let end = ends.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NOTE_TIME).await;
                let _ = this.update(cx, |this, cx| {
                    this.note = None;
                    cx.notify();
                });
            })
        });
        self.note = Some(Note {
            text: text.into(),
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
        let over = theme.selected;
        let copy = div()
            .id("copy-image")
            .debug_selector(|| "copy-image".into())
            .px_3()
            .py_1()
            .flex()
            .gap_6()
            .cursor_pointer()
            .hover(move |style| style.bg(over))
            .on_click(cx.listener(|this, _, window, cx| this.copy_image(&CopyImage, window, cx)))
            .child("Copy image")
            .child(div().text_color(theme.text_muted).child(COPY_KEY));
        let list = div()
            .py_1()
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.line_hover)
            .text_size(px(13.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(copy);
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

    pub(super) fn note(&self, theme: &Theme) -> Option<impl IntoElement + use<>> {
        let note = self.note.as_ref()?;
        let text = div()
            .debug_selector(|| "note".into())
            .px_3()
            .py_1()
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.line_hover)
            .text_size(px(13.0))
            .child(note.text.clone());
        Some(
            div()
                .absolute()
                .bottom(px(24.0))
                .left_0()
                .w_full()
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

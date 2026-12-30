//! The panel before a pasted block goes to Are.na. A wrong clipboard must not
//! become a block at once: Ashlar cannot delete it there.

use std::sync::Arc;

use ashlar_core::Piece;
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, Image, ImageSource, IntoElement,
    MouseButton, ObjectFit, ParentElement, Render, SharedString, Styled, Window, div, img,
    prelude::*, px,
};

use crate::browser::button;
use crate::palette::{Run, board, veil};
use crate::picker::{ENTER, SHIFT_ENTER, Select, key};
use crate::theme::Theme;

/// The panel shows this number of characters and of file names.
const LONGEST: usize = 2000;
const MOST_NAMES: usize = 8;

pub enum Answer {
    Add,
    /// The user wants to select the channels.
    More,
    Cancel,
}

pub struct Adder {
    focus: FocusHandle,
    title: SharedString,
    pub pieces: Vec<Piece>,
    image: Option<Arc<Image>>,
}

impl EventEmitter<Answer> for Adder {}

impl Focusable for Adder {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Adder {
    /// `image` is the picture of the piece, if it has one.
    pub fn new(
        channel: &str,
        pieces: Vec<Piece>,
        image: Option<Arc<Image>>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            title: format!("Add to {channel}").into(),
            pieces,
            image,
        }
    }

    fn preview(&self, theme: &Theme) -> impl IntoElement + use<> {
        let text = |text: String| div().child(SharedString::from(text));
        let mut lines = Vec::new();
        for piece in self.pieces.iter().take(MOST_NAMES) {
            match piece {
                Piece::Text(all) => {
                    let mut part: String = all.trim().chars().take(LONGEST).collect();
                    if part.len() < all.trim().len() {
                        part.push('…');
                    }
                    lines.push(text(part));
                }
                Piece::File(path) => {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    lines.push(text(name.to_string_lossy().into_owned()).truncate());
                }
                Piece::Image(..) => {}
            }
        }
        if let Some(more) = self.pieces.len().checked_sub(MOST_NAMES + 1) {
            let more = text(format!("and {} more", more + 1));
            lines.push(more.text_color(theme.text_muted));
        }
        let image = self.image.clone().map(|image| {
            img(ImageSource::Image(image))
                .max_w_full()
                .h(px(240.0))
                .object_fit(ObjectFit::Contain)
        });
        div()
            .id("adder-text")
            .max_h(px(280.0))
            .overflow_y_scroll()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_1()
            .line_height(px(19.0))
            .children(image)
            .children(lines)
    }
}

impl Render for Adder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let foot = div()
            .flex()
            .items_center()
            .gap_5()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme.line)
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .child(key(ENTER, "Add", &theme))
            .child(key(SHIFT_ENTER, "More channels", &theme))
            .child(key("Esc", "Cancel", &theme))
            .child(div().flex_1())
            .child(
                button("add-more", "More channels…", &theme)
                    .debug_selector(|| "add-more".into())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Answer::More))),
            )
            .child(
                button("add", "Add", &theme)
                    .debug_selector(|| "add".into())
                    .text_color(theme.text)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Answer::Add))),
            );
        let panel = board("adder", &theme)
            .debug_selector(|| "adder".into())
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(theme.line)
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(self.title.clone()),
            )
            .child(self.preview(&theme))
            .child(foot);
        veil()
            .key_context("Palette Adder")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &Run, _, cx| cx.emit(Answer::Add)))
            .on_action(cx.listener(|_, _: &Select, _, cx| cx.emit(Answer::More)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(Answer::Cancel)),
            )
            .child(panel)
    }
}

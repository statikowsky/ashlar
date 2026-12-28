//! One cell of the grid: a square with the block, and a caption below it.

use std::sync::Arc;

use ashlar_core::{Item, Kind};
use gpui::{
    AnyElement, Div, ImageSource, ParentElement, RenderImage, SharedString, Styled, div, img,
    prelude::*, px, relative, rgb,
};

use crate::theme::Theme;

pub const CAPTION: f32 = 32.0;

/// The square of a block. `image` is there when it is ready to draw.
pub fn square(item: &Item, image: Option<Arc<RenderImage>>, side: f32, theme: &Theme) -> Div {
    let square = div().size(px(side)).relative().overflow_hidden();
    match (&item.thumb, item.kind) {
        (_, Kind::Channel) => square
            .border_1()
            .border_color(theme.channel(item.visibility))
            .text_color(theme.channel(item.visibility))
            .child(channel(item)),
        (Some(thumb), _) => {
            let (width, height) = if thumb.aspect >= 1.0 {
                (side, side / thumb.aspect)
            } else {
                (side * thumb.aspect, side)
            };
            let place = div()
                .absolute()
                .left(px((side - width) / 2.0))
                .top(px((side - height) / 2.0))
                .w(px(width))
                .h(px(height));
            square.child(match image {
                Some(image) => place.child(img(ImageSource::Render(image)).size_full()),
                None => place.bg(thumb.tint.map_or(theme.empty, rgb)),
            })
        }
        (None, _) => square
            .border_1()
            .border_color(theme.line)
            .child(text(item, theme)),
    }
}

fn channel(item: &Item) -> AnyElement {
    let title = SharedString::from(item.title.clone().unwrap_or_default());
    let owner = item.owner.as_deref().unwrap_or_default();
    let items = if item.count == 1 { "item" } else { "items" };
    div()
        .size_full()
        .p_3()
        .flex()
        .flex_col()
        .justify_center()
        .items_center()
        .text_center()
        .gap_2()
        .child(
            div()
                .w_full()
                .text_size(px(17.0))
                .line_height(relative(1.25))
                .line_clamp(4)
                .child(title),
        )
        .child(
            div()
                .w_full()
                .text_size(px(12.0))
                .truncate()
                .child(format!("{owner} · {} {items}", item.count)),
        )
        .into_any_element()
}

fn text(item: &Item, theme: &Theme) -> AnyElement {
    let body = div().size_full().p_3().text_color(theme.text);
    match &item.text {
        Some(text) => body
            .text_size(px(12.5))
            .line_height(relative(1.45))
            .child(SharedString::from(text.clone())),
        None => body
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .child(kind_name(item.kind)),
    }
    .into_any_element()
}

pub fn caption(item: &Item, theme: &Theme) -> Div {
    let title = match item.kind {
        Kind::Channel => None,
        _ => item.title.clone(),
    };
    div()
        .h(px(CAPTION))
        .pt(px(7.0))
        .w_full()
        .truncate()
        .text_center()
        .text_size(px(12.0))
        .text_color(theme.text_muted)
        .children(title.map(SharedString::from))
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Image => "Image",
        Kind::Text => "Empty text",
        Kind::Link => "Link",
        Kind::Attachment => "File",
        Kind::Embed => "Embed",
        Kind::Channel => "Channel",
        Kind::Other => "Not available",
    }
}

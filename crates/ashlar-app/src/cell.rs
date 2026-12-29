//! One cell of the grid: a square with the block, and a caption below it.

use std::sync::Arc;

use ashlar_core::{Item, Kind};
use gpui::{
    Div, ImageSource, ParentElement, RenderImage, SharedString, Styled, div, img, px, relative, rgb,
};

use crate::look::Rect;
use crate::theme::Theme;

pub const CAPTION: f32 = 32.0;

/// The sides of a cell, in points.
#[derive(Clone, Copy)]
pub struct Sides {
    pub cell: f32,
    /// The text breaks its lines as in a cell of this size. In a zoom the
    /// size of the cell changes in each frame, but the lines must not.
    pub text: f32,
}

/// The place of an image in its square.
pub fn image_place(side: f32, aspect: f32) -> Rect {
    let (width, height) = if aspect >= 1.0 {
        (side, side / aspect)
    } else {
        (side * aspect, side)
    };
    Rect {
        left: (side - width) / 2.0,
        top: (side - height) / 2.0,
        width,
        height,
    }
}

/// The square of a block. `image` is there when it is ready to draw.
pub fn square(item: &Item, image: Option<Arc<RenderImage>>, sides: Sides, theme: &Theme) -> Div {
    let side = sides.cell;
    // Without the border.
    let text_side = px(sides.text - 2.0);
    let square = div().size(px(side)).relative().overflow_hidden();
    match (&item.thumb, item.kind) {
        (_, Kind::Channel) => square
            .border_1()
            .border_color(theme.channel(item.visibility))
            .text_color(theme.channel(item.visibility))
            .child(
                channel(item)
                    .absolute()
                    .left(px((side - sides.text) / 2.0))
                    .top(px((side - sides.text) / 2.0))
                    .size(text_side),
            ),
        (Some(thumb), _) => {
            let place = image_place(side, thumb.aspect);
            let place = div()
                .absolute()
                .left(px(place.left))
                .top(px(place.top))
                .w(px(place.width))
                .h(px(place.height));
            square.child(match image {
                Some(image) => place.child(img(ImageSource::Render(image)).size_full()),
                None => place.bg(thumb.tint.map_or(theme.empty, rgb)),
            })
        }
        (None, _) => square
            .border_1()
            .border_color(theme.line)
            .child(text(item, theme).flex_none().size(text_side)),
    }
}

fn channel(item: &Item) -> Div {
    let title = SharedString::from(item.title.clone().unwrap_or_default());
    let owner = item.owner.as_deref().unwrap_or_default();
    let items = if item.count == 1 { "item" } else { "items" };
    div()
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
}

fn text(item: &Item, theme: &Theme) -> Div {
    let body = div().p_3().text_color(theme.text);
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
}

/// A line of text below the square.
pub fn below(sides: Sides) -> Div {
    div()
        .ml(px((sides.cell - sides.text) / 2.0))
        .w(px(sides.text))
}

pub fn caption(item: &Item, height: f32, sides: Sides, theme: &Theme) -> Div {
    let title = match item.kind {
        Kind::Channel => None,
        _ => item.title.clone(),
    };
    let line = |title: Arc<str>| {
        let line = below(sides).truncate().text_center();
        line.child(SharedString::from(title))
    };
    div()
        .h(px(height))
        .pt(px(7.0))
        .w_full()
        .overflow_hidden()
        .text_size(px(12.0))
        .text_color(theme.text_muted)
        .children(title.map(line))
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
        Kind::Pending => "In process…",
    }
}

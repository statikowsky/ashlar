//! Draws text with a format. A link opens in the browser.

use ashlar_core::rich::{Part, PartKind, Style};
use gpui::{
    AnyElement, App, Div, FontStyle, FontWeight, HighlightStyle, InteractiveText, IntoElement,
    ParentElement, SharedString, StrikethroughStyle, Styled, StyledText, UnderlineStyle, div, px,
    relative,
};

use crate::theme::Theme;

const MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "Consolas"
};

/// The parts one below the other. `size` is the size of the normal text.
pub fn show(id: &'static str, parts: &[Part], size: f32, theme: &Theme) -> Div {
    let mut before: Option<&Part> = None;
    let mut column = div()
        .w_full()
        .flex()
        .flex_col()
        .text_size(px(size))
        .line_height(relative(1.55));
    for (index, part) in parts.iter().enumerate() {
        let space = match before.replace(part) {
            None => 0.0,
            // The items of one list are together.
            Some(before) if before.lists > 0 && part.marker.is_some() => 0.3,
            Some(_) if matches!(part.kind, PartKind::Heading(_)) => 1.5,
            Some(_) => 0.9,
        };
        column = column.child(
            div()
                .mt(px(size * space))
                .child(one(id, index, part, size, theme)),
        );
    }
    column
}

fn one(id: &'static str, index: usize, part: &Part, size: f32, theme: &Theme) -> AnyElement {
    let text = || text(id, index, part, theme);
    let content = match part.kind {
        PartKind::Text => div().child(text()),
        PartKind::Heading(level) => {
            let scale = [1.6, 1.35, 1.15][usize::from(level.clamp(1, 3)) - 1];
            div()
                .text_size(px(size * scale))
                .line_height(relative(1.25))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text())
        }
        PartKind::Code => div()
            .p_3()
            .bg(theme.empty)
            .font_family(MONO)
            .text_size(px(size * 0.85))
            .child(text()),
        PartKind::Rule => div().h(px(1.0)).bg(theme.line),
    };
    let content = match &part.marker {
        Some(marker) => div()
            .flex()
            .child(
                div()
                    .w(px(size * 1.6))
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child(SharedString::from(marker.clone())),
            )
            .child(content.flex_1().min_w_0()),
        None => content,
    };
    let outer = part.lists - usize::from(part.marker.is_some() && part.lists > 0);
    let mut content = div().pl(px(size * 1.6 * outer as f32)).child(content);
    for _ in 0..part.quotes {
        content = div()
            .border_l_2()
            .border_color(theme.line_hover)
            .pl(px(size * 0.9))
            .text_color(theme.text_muted)
            .child(content);
    }
    content.into_any_element()
}

fn text(id: &'static str, index: usize, part: &Part, theme: &Theme) -> InteractiveText {
    let styles = part.spans.iter();
    let styles = styles.map(|span| (span.range.clone(), highlight(&span.style, theme)));
    let code = part.spans.iter().filter(|span| span.style.code);
    let code = code.map(|span| (span.range.clone(), MONO.into()));
    let styled = StyledText::new(SharedString::from(part.text.clone()))
        .with_highlights(styles)
        .with_font_family_overrides(code);
    let links = part.spans.iter();
    let (ranges, links): (Vec<_>, Vec<_>) = links
        .filter_map(|span| Some((span.range.clone(), span.style.link.clone()?)))
        .unzip();
    InteractiveText::new((id, index), styled).on_click(ranges, move |link, _, cx: &mut App| {
        cx.open_url(&links[link])
    })
}

fn highlight(style: &Style, theme: &Theme) -> HighlightStyle {
    HighlightStyle {
        font_weight: style.bold.then_some(FontWeight::SEMIBOLD),
        font_style: style.italic.then_some(FontStyle::Italic),
        background_color: style.code.then(|| theme.empty.into()),
        underline: style.link.is_some().then(|| UnderlineStyle {
            thickness: px(1.0),
            color: Some(theme.line_hover.into()),
            wavy: false,
        }),
        strikethrough: style.strike.then(|| StrikethroughStyle {
            thickness: px(1.0),
            color: None,
        }),
        ..Default::default()
    }
}

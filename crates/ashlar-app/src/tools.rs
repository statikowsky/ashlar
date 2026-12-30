//! The small buttons with an icon, and the notes that tell what a button
//! does and which key does the same.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Action, AnyView, App, Bounds, Context, Div, IntoElement, ParentElement, Pixels, Render, Rgba,
    SharedString, Stateful, Styled, Svg, Window, canvas, div, prelude::*, px, svg,
};

use crate::theme::Theme;

/// The side of a button with an icon.
pub const TOOL: f32 = 28.0;

/// An icon has 16 points at each side, and lines without round ends, as the
/// other parts of Ashlar.
macro_rules! icon {
    ($shapes:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.25">"#,
            $shapes,
            "</svg>"
        )
    };
}

pub const SIDEBAR: &str = icon!(
    r#"<path d="M1.5 3h13v10h-13zM6.5 3v10"/><path stroke-width="1" d="M3 5.5h2M3 7.5h2M3 9.5h2"/>"#
);
pub const LENS: &str = icon!(r#"<circle cx="7" cy="7" r="4.5"/><path d="M10.2 10.2l4 4"/>"#);
pub const FILTER: &str = icon!(r#"<path d="M1.5 4h13M4 8h8M6.5 12h3"/>"#);
pub const CLOSE: &str = icon!(r#"<path d="M4 4l8 8M12 4l-8 8"/>"#);
pub const PICTURE: &str =
    icon!(r#"<rect x="2" y="3" width="12" height="10"/><path d="M2 11l4-4 3 3 2-2 3 3"/>"#);
pub const FEED: &str = icon!(
    r#"<rect x="2" y="2.5" width="4.5" height="4.5"/><rect x="2" y="9" width="4.5" height="4.5"/><path d="M9 4.75h5M9 11.25h5"/>"#
);
pub const BELL: &str =
    icon!(r#"<path d="M2.5 11.5h11M4 11.5v-4.5a4 4 0 0 1 8 0v4.5M6.5 13.75h3"/>"#);
pub const CHECK: &str = icon!(r#"<path d="M3 8.5l3.5 3.5 6.5-7.5"/>"#);
pub const EXPLORE: &str =
    icon!(r#"<circle cx="8" cy="8" r="6"/><path d="M10.8 5.2L9.2 9.2 5.2 10.8 6.8 6.8z"/>"#);
pub const SHUFFLE: &str =
    icon!(r#"<path d="M1.5 4.5h3l6 7h3.5M1.5 11.5h3l6-7h3.5M12 2.5l2 2-2 2M12 9.5l2 2-2 2"/>"#);
/// A group that is open, and one that is closed.
pub const OPENED: &str = icon!(r#"<path d="M4 6l4 4 4-4"/>"#);
pub const CLOSED: &str = icon!(r#"<path d="M6 4l4 4-4 4"/>"#);
pub const ADD: &str = icon!(r#"<path d="M8 2.5v11M2.5 8h11"/>"#);
pub const ORDER: &str = icon!(r#"<path d="M5 13.5v-11M2 5.5l3-3 3 3M11 2.5v11M8 10.5l3 3 3-3"/>"#);
/// The commands. Only a Mac has the key ⌘.
pub const COMMANDS: &str = if cfg!(target_os = "macos") {
    icon!(
        r#"<path d="M6 6V4.25A1.75 1.75 0 1 0 4.25 6h7.5A1.75 1.75 0 1 0 10 4.25v7.5A1.75 1.75 0 1 0 11.75 10h-7.5A1.75 1.75 0 1 0 6 11.75z"/>"#
    )
} else {
    icon!(r#"<path d="M2.5 4l4 4-4 4M8 12.5h5.5"/>"#)
};

/// The icon must be one of this module.
pub fn icon(icon: &str, side: f32, color: Rgba) -> Svg {
    svg()
        .data(icon.as_bytes())
        .flex_none()
        .size(px(side))
        .text_color(color)
}

/// A button with an icon. `on` is for a button that shows a state.
pub fn tool(id: &'static str, shape: &str, on: bool, theme: &Theme) -> Stateful<Div> {
    let (text, over) = (theme.text, theme.selected);
    let color = if on { text } else { theme.text_muted };
    div()
        .id(id)
        .debug_selector(|| id.into())
        .group(id)
        .relative()
        .flex_none()
        .size(px(TOOL))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |style| style.bg(over))
        .child(icon(shape, 16.0, color).group_hover(id, move |style| style.text_color(text)))
}

/// Where a button is in the window, for the menu below it.
#[derive(Clone, Default)]
pub struct Spot(Rc<Cell<Bounds<Pixels>>>);

impl Spot {
    pub fn get(&self) -> Bounds<Pixels> {
        self.0.get()
    }

    /// Put this into the button.
    pub fn mark(&self) -> impl IntoElement + use<> {
        let spot = self.0.clone();
        canvas(move |bounds, _, _| spot.set(bounds), |_, (), _, _| ())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
    }
}

struct Tip {
    text: SharedString,
    key: Option<String>,
}

impl Render for Tip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let key = self.key.clone().map(|key| {
            div()
                .px_1()
                .border_1()
                .border_color(theme.line_hover)
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(key)
        });
        let note = div()
            .px_2()
            .py_1()
            .flex()
            .items_center()
            .gap_2()
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.line_hover)
            .text_size(px(12.0))
            .text_color(theme.text)
            .child(self.text.clone())
            .children(key);
        // The note starts at the mouse, and must not cover the button.
        div().pt(px(TOOL / 2.0)).child(note)
    }
}

/// A note for a button, which shows when the mouse stays on it.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| {
        let text = text.clone();
        cx.new(|_| Tip { text, key: None }).into()
    }
}

/// The same, with the key for `action`.
pub fn tip_for(
    text: impl Into<SharedString>,
    action: impl Action,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| {
        let (text, key) = (text.clone(), key_for(&action, cx));
        cx.new(|_| Tip { text, key }).into()
    }
}

/// The key for `action`, as the system writes it. Of more than one, this is
/// the last one in the list of shortcuts, as in the menus of the system.
pub fn key_for(action: &dyn Action, cx: &App) -> Option<String> {
    let keys = cx.key_bindings();
    let keys = keys.borrow();
    let binding = keys.bindings_for_action(action).next_back()?;
    let [stroke] = binding.keystrokes() else {
        return None;
    };
    let with = stroke.modifiers();
    let names = [
        (with.control, "⌃", "Ctrl+"),
        (with.alt, "⌥", "Alt+"),
        (with.shift, "⇧", "Shift+"),
        (with.platform, "⌘", "Win+"),
    ];
    let mut name = String::new();
    for (_, mac, other) in names.into_iter().filter(|(on, ..)| *on) {
        name.push_str(if cfg!(target_os = "macos") {
            mac
        } else {
            other
        });
    }
    name.push_str(&match stroke.key() {
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "escape" => "Esc".into(),
        "space" => "Space".into(),
        "backspace" if cfg!(target_os = "macos") => "⌫".into(),
        "backspace" => "Backspace".into(),
        "delete" => "Del".into(),
        "enter" => crate::picker::ENTER.into(),
        key => key.to_uppercase(),
    });
    Some(name)
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::*;
    use crate::browser::{
        Back, NextBlock, OpenPalette, RemoveBlock, ShowDataFolder, ToggleSidebar,
    };
    use gpui::TestAppContext;

    #[gpui::test]
    fn the_notes_have_the_names_of_the_keys(cx: &mut TestAppContext) {
        cx.update(crate::commands);
        let key = |action: &dyn Action| cx.update(|cx| key_for(action, cx));
        let (sidebar, commands, remove) = if cfg!(target_os = "macos") {
            ("⌘B", "⇧⌘P", "⌘⌫")
        } else {
            ("Ctrl+B", "Ctrl+Shift+P", "Del")
        };
        assert_eq!(key(&RemoveBlock).as_deref(), Some(remove));
        assert_eq!(key(&ToggleSidebar).as_deref(), Some(sidebar));
        assert_eq!(key(&OpenPalette).as_deref(), Some(commands));
        assert_eq!(key(&Back).as_deref(), Some("Esc"));
        assert_eq!(key(&NextBlock).as_deref(), Some("→"));
        assert_eq!(key(&ShowDataFolder), None);
    }
}

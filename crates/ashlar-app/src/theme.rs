//! The colors. Neutral, so that the blocks are the only color on the screen.

use gpui::{Rgba, Window, WindowAppearance, rgb};

#[derive(Clone, Copy)]
pub struct Theme {
    pub background: Rgba,
    /// The border of a cell without an image.
    pub line: Rgba,
    pub line_hover: Rgba,
    /// A cell that waits for its data.
    pub empty: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    /// Channels, as on Are.na.
    pub channel: Rgba,
}

impl Theme {
    pub fn of(window: &Window) -> Self {
        match window.appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self {
                background: rgb(0x121212),
                line: rgb(0x2E2E2E),
                line_hover: rgb(0x5C5C5C),
                empty: rgb(0x1B1B1B),
                text: rgb(0xE6E6E6),
                text_muted: rgb(0x8C8C8C),
                channel: rgb(0x4DBE46),
            },
            _ => Self {
                background: rgb(0xFFFFFF),
                line: rgb(0xDEDEDE),
                line_hover: rgb(0x9A9A9A),
                empty: rgb(0xF4F4F4),
                text: rgb(0x222222),
                text_muted: rgb(0x767676),
                channel: rgb(0x178310),
            },
        }
    }
}

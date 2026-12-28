//! The colors. Neutral, so that the blocks are the only color on the screen.

use ashlar_core::Visibility;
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
    pub scroll: Rgba,
    pub scroll_hover: Rgba,
    pub sidebar: Rgba,
    pub selected: Rgba,
    /// The colors of channels, as on Are.na.
    public: Rgba,
    closed: Rgba,
    private: Rgba,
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
                scroll: rgb(0x474747),
                scroll_hover: rgb(0x7A7A7A),
                sidebar: rgb(0x191919),
                selected: rgb(0x2A2A2A),
                public: rgb(0x4DBE46),
                closed: rgb(0xB4B4B4),
                private: rgb(0xE5685F),
            },
            _ => Self {
                background: rgb(0xFFFFFF),
                line: rgb(0xDEDEDE),
                line_hover: rgb(0x9A9A9A),
                empty: rgb(0xF4F4F4),
                text: rgb(0x222222),
                text_muted: rgb(0x767676),
                scroll: rgb(0xC2C2C2),
                scroll_hover: rgb(0x8A8A8A),
                sidebar: rgb(0xF7F7F7),
                selected: rgb(0xE8E8E8),
                public: rgb(0x178310),
                closed: rgb(0x4B4B4B),
                private: rgb(0xB93D3D),
            },
        }
    }

    pub fn channel(&self, visibility: Visibility) -> Rgba {
        match visibility {
            Visibility::Public => self.public,
            Visibility::Closed => self.closed,
            Visibility::Private => self.private,
        }
    }
}

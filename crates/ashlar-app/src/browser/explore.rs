//! The search in all of Are.na. Its results are a page in the grid, as a
//! channel is: see `Page::Search` in the core. It sends a request only when
//! the user presses Enter, and not while the user types.

use ashlar_core::page::{self, Page, Wanted};

use super::*;
use crate::tools::icon;

actions!(explore, [SearchArena, Explore]);

pub(super) const HINT: &str = "Search in all of Are.na";
/// The height of the line with the types.
pub(super) const TYPES: f32 = 44.0;
/// The server gives no more results than these.
const MOST: usize = 10_000;

impl Browser {
    /// What the page of the results looks for.
    pub(super) fn explores(&self) -> Option<(Wanted, &str)> {
        let slug = self.slug.as_deref().filter(|_| self.search.is_none())?;
        match Page::of(slug)? {
            Page::Search(wanted, text) => Some((wanted, text)),
            _ => None,
        }
    }

    pub fn search_arena(&mut self, _: &SearchArena, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_panel() {
            self.close_palette(window, cx);
        }
        if self.sidebar.is_none() {
            return self.tell("Sign in first, to search in all of Are.na", cx);
        }
        // The words of the search in the user's channels, without its filters.
        let words = self.search.as_ref().map(|_| {
            let text = self.field.read(cx).text();
            let words = text.split_whitespace().filter(|word| !word.contains(':'));
            words.collect::<Vec<_>>().join(" ")
        });
        if self.explores().is_none() {
            let address = page::search(Wanted::All, &words.unwrap_or_default());
            self.open(address, cx);
        }
        self.sign_in = SignInPanel::Closed;
        self.settings_open = false;
        self.leave_block(cx);
        self.finder.update(cx, |field, cx| field.select_all(cx));
        let focus = self.finder.focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn explore(&mut self, _: &Explore, window: &mut Window, cx: &mut Context<Self>) {
        let Some((wanted, old)) = self.explores() else {
            return;
        };
        let is_first = old.is_empty();
        let address = page::search(wanted, self.finder.read(cx).text());
        if page::search(wanted, "") == address {
            return;
        }
        // Now the keys are for the results.
        window.focus(&self.focus, cx);
        match is_first {
            true => self.replace(address, cx),
            false => self.open(address, cx),
        }
    }

    /// The same words, but other types.
    fn look_for(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        let address = page::search(wanted, self.finder.read(cx).text());
        self.replace(address, cx);
    }

    /// Another page in the place of this one: "Back" does not come here again.
    fn replace(&mut self, address: Arc<str>, cx: &mut Context<Self>) {
        let visit = Visit {
            slug: Some(address),
            search: None,
            scroll: 0.0,
        };
        self.show(visit, cx);
    }

    /// The field has the words of the page.
    pub(super) fn show_words(&mut self, cx: &mut Context<Self>) {
        if let Some((_, text)) = self.explores() {
            let text = text.to_owned();
            self.finder.update(cx, |field, _| field.put(&text));
        }
    }

    /// Why there are no results.
    pub(super) fn nothing_found(&self) -> Option<&'static str> {
        let (_, text) = self.explores()?;
        Some(match (text.is_empty(), self.channel.is_fresh(1)) {
            (true, _) => "Type some words, then press Enter",
            (false, true) => "Nothing on Are.na has these words",
            (false, false) => "",
        })
    }

    pub(super) fn explore_header(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let focus = self.finder.focus_handle(cx);
        let line = match focus.is_focused(window) {
            true => theme.line_hover,
            false => theme.line,
        };
        let field = div()
            .id("finder")
            .debug_selector(|| "finder".into())
            .key_context("Explore")
            .on_action(cx.listener(Self::explore))
            .w_full()
            .h(px(30.0))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .border_1()
            .border_color(line)
            .bg(theme.sidebar)
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&focus, cx);
                // Without this, the grid takes the keys.
                window.prevent_default();
            })
            .child(icon(tools::LENS, 14.0, theme.text_muted))
            .child(div().flex_1().min_w_0().child(self.finder.clone()));
        let text = theme.text;
        let back = (!self.history.is_empty()).then(|| {
            div()
                .id("back")
                .debug_selector(|| "back".into())
                .px_2()
                .cursor_pointer()
                .text_color(theme.text_muted)
                .hover(move |style| style.text_color(text))
                .tooltip(tip_for("Back", Back))
                .on_click(cx.listener(|this, _, window, cx| this.back(&Back, window, cx)))
                .child("←")
        });
        let (total, is_known) = (self.channel.len(), self.channel.is_fresh(1));
        // Without results, the message is in the middle.
        let message = self.message.clone().filter(|_| total > 0);
        let right = message.or_else(|| {
            let total = match total {
                MOST.. => format!("More than {MOST} results"),
                _ => plural(total, "result"),
            };
            (total != "0 results" && is_known).then(|| total.into())
        });
        div()
            .h(px(HEADER))
            .flex_none()
            .pl(px(self.header_left()))
            .pr(px(MARGIN))
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(13.0))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_title))
            .children(self.header_tools(theme))
            .children(back.map(control))
            .child(control(field).flex_1().min_w_0())
            .children(right.map(|text| {
                div()
                    .debug_selector(|| "total".into())
                    .flex_none()
                    .px_2()
                    .text_color(theme.text_muted)
                    .child(text)
            }))
            .children(self.zoom_control(theme, cx).map(control))
    }

    /// The types below the header.
    pub(super) fn explore_types(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (wanted, _) = self.explores()?;
        let types = Wanted::ALL.map(|kind| {
            let on = kind == wanted;
            search::choice(kind.name(), on, theme)
                .px(px(10.0))
                .on_click(cx.listener(move |this, _, _, cx| this.look_for(kind, cx)))
                .child(kind.name())
        });
        let line = div()
            .h(px(TYPES))
            .flex_none()
            .px(px(MARGIN))
            .flex()
            .items_center()
            .overflow_hidden()
            .text_size(px(13.0))
            .children(types);
        Some(line)
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    fn words(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> String {
        browser.read_with(cx, |b, cx| b.finder.read(cx).text().to_owned())
    }

    #[gpui::test]
    fn the_search_in_are_na_waits_for_enter(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        press("channel-2", cx);
        cx.dispatch_action(SearchArena);
        assert_eq!(slug(&browser, cx).as_deref(), Some("@search/All/"));
        // These letters are keys of the grid.
        cx.simulate_input("kek e");
        assert_eq!(slug(&browser, cx).as_deref(), Some("@search/All/"));
        cx.simulate_keystrokes("enter");
        assert_eq!(slug(&browser, cx).as_deref(), Some("@search/All/kek e"));
        fill_kinds(
            &browser,
            &[Kind::Text, Kind::Channel, Kind::Person],
            60,
            1,
            cx,
        );
        assert!(cx.debug_bounds("block-2").is_some());
        press("filter-Images", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("@search/Images/kek e"));
        // The next words are a new page, and "Back" goes to the last one.
        press("finder", cx);
        cx.simulate_input("s");
        cx.simulate_keystrokes("enter");
        assert_eq!(slug(&browser, cx).as_deref(), Some("@search/Images/kek es"));
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("@search/Images/kek e"));
        assert_eq!(words(&browser, cx), "kek e");
        fill_kinds(&browser, &[Kind::Text], 1, 1, cx);
        press("block-0", cx);
        assert_eq!(shown(&browser, cx), Some(100));
        cx.simulate_keystrokes("escape");
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("c2"));
    }

    #[gpui::test]
    fn the_words_go_from_one_search_to_the_other(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.dispatch_action(OpenSearch);
        cx.simulate_input("type:image red gate");
        press("search-arena", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("@search/All/red gate"));
        assert_eq!(words(&browser, cx), "red gate");
        cx.simulate_keystrokes("escape");
        assert!(browser.read_with(cx, |b, _| b.search.is_some()));
    }

    #[gpui::test]
    fn a_guest_cannot_search_in_are_na(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.dispatch_action(SearchArena);
        assert_eq!(slug(&browser, cx), None);
    }
}

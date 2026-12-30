//! "Explore", which is all of Are.na, and the search in it. Both are the same
//! page in the grid, as a channel is: see `Page::Search` in the core. With no
//! words, it is "Explore". The words go to the server only when the user presses
//! Enter, and not while the user types.

use ashlar_core::links::EXPLORE_URL;
use ashlar_core::page::{self, EXPLORE, Look, Page, Scope, Sort, Wanted};

use super::*;
use crate::tools::icon;

actions!(explore, [SearchArena, Explore, OpenExplore, Shuffle]);

/// Changes the order of the results.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = explore, no_json)]
pub struct SortResults(pub Sort);

/// Changes where the search looks.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = explore, no_json)]
pub struct LookIn(pub Scope);

pub(super) const HINT: &str = "Search in all of Are.na";
/// The height of the line with the types.
pub(super) const TYPES: f32 = 44.0;
/// The server gives no more results than these.
const MOST: usize = 10_000;

impl Browser {
    /// What the page of the results looks for.
    pub(super) fn explores(&self) -> Option<(Look, &str)> {
        let slug = self.slug.as_deref().filter(|_| self.search.is_none())?;
        match Page::of(slug)? {
            Page::Search(look, text) => Some((look, text)),
            _ => None,
        }
    }

    pub(super) fn has_random_results(&self) -> bool {
        self.explores()
            .is_some_and(|(look, _)| look.sort.is_random())
    }

    /// The order of the results, and the ones that the user can select.
    pub(super) fn sorts(&self) -> Option<(Sort, &'static [Sort])> {
        let (look, text) = self.explores()?;
        let has_words = !text.is_empty();
        Some((look.sort(has_words), Sort::choices(has_words)))
    }

    /// Without the Premium plan, the types do nothing.
    pub(super) fn shows_types(&self) -> bool {
        self.explores().is_some() && !self.no_plan
    }

    pub fn open_explore(&mut self, _: &OpenExplore, _: &mut Window, cx: &mut Context<Self>) {
        self.start_explore(cx);
    }

    /// Shows the newest things. "Back" goes to the page that was here, if it
    /// is another one.
    pub(super) fn start_explore(&mut self, cx: &mut Context<Self>) {
        if self.sidebar.is_none() {
            return self.tell("Sign in first, to explore Are.na", cx);
        }
        self.engine.renew_results(EXPLORE);
        if self.explores().is_some() && self.slug.as_deref() == Some(EXPLORE) {
            return self.replace(EXPLORE.into(), cx);
        }
        self.open(EXPLORE.into(), cx);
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
            let address = page::search(Look::default(), &words.unwrap_or_default());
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
        let text = self.finder.read(cx).text().to_owned();
        // Now the keys are for the results.
        window.focus(&self.focus, cx);
        self.look_for_words(&text, cx);
    }

    /// Other words, or none: then it is "Explore" again.
    fn look_for_words(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some((mut look, old)) = self.explores() else {
            return;
        };
        // The best result is first, and "Explore" has the newest things first.
        if old.is_empty() != text.trim().is_empty() {
            look.sort = Sort::default();
        }
        self.open(page::search(look, text), cx);
    }

    /// The same words, but other results.
    fn look_at(&mut self, change: impl FnOnce(&mut Look), cx: &mut Context<Self>) {
        let Some((mut look, text)) = self.explores() else {
            return self.tell("Open Explore first", cx);
        };
        change(&mut look);
        self.replace(page::search(look, text), cx);
    }

    pub(super) fn sort_results(
        &mut self,
        sort: &SortResults,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sort = match sort.0 {
            Sort::Random(_) => Sort::shuffled(),
            sort => sort,
        };
        self.look_at(|look| look.sort = sort, cx);
    }

    pub(super) fn look_in(&mut self, scope: &LookIn, _: &mut Window, cx: &mut Context<Self>) {
        self.look_at(|look| look.scope = scope.0, cx);
    }

    pub(super) fn shuffle(&mut self, _: &Shuffle, _: &mut Window, cx: &mut Context<Self>) {
        self.look_at(|look| look.sort = Sort::shuffled(), cx);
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
        let (look, text) = self.explores()?;
        Some(match (self.channel.is_fresh(1), text.is_empty()) {
            (false, _) => "",
            (true, true) => "There is nothing here",
            (true, false) if look.scope == Scope::Everything => "Nothing on Are.na has these words",
            (true, false) => "Nothing here has these words",
        })
    }

    /// The page when the account has no Premium plan.
    pub(super) fn offer_plan(&self, theme: &Theme) -> impl IntoElement + use<> {
        let title = match self.explores() {
            Some((_, text)) if !text.is_empty() => "This search needs Are.na Premium",
            _ => "Explore needs Are.na Premium",
        };
        let text = "Are.na lets apps search and explore only with a Premium account. Your \
                    channels, your feed and the search in your channels work without it.";
        let website = button("explore-website", "Open Explore on Are.na", theme)
            .on_click(|_, _, cx| cx.open_url(EXPLORE_URL));
        let again = button("explore-again", "Try again", theme)
            .debug_selector(|| "explore-again".into())
            .on_click(|_, window, cx| window.dispatch_action(Box::new(Refresh), cx));
        div()
            .debug_selector(|| "no-plan".into())
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .text_size(px(13.0))
            .child(div().text_size(px(17.0)).child(title))
            .child(
                div()
                    .max_w(px(380.0))
                    .text_center()
                    .text_color(theme.text_muted)
                    .child(text),
            )
            .child(div().pt_3().flex().gap_2().child(website).child(again))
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
        let has_words = self.explores().is_some_and(|(_, text)| !text.is_empty());
        let clear = has_words.then(|| {
            div()
                .id("clear-words")
                .debug_selector(|| "clear-words".into())
                .group("clear-words")
                .cursor_pointer()
                .tooltip(tip("Back to Explore"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| this.look_for_words("", cx)))
                .child(bright_icon("clear-words", tools::CLOSE, 12.0, theme))
        });
        let field = field.children(clear);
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
            (total != "0 results" && is_known && has_words).then(|| total.into())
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

    /// The line below the header: the types, the place and the order.
    pub(super) fn explore_types(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (look, _) = self.explores().filter(|_| self.shows_types())?;
        let (sort, _) = self.sorts()?;
        let choices = Wanted::ALL.map(|kind| {
            let on = kind == look.wanted;
            search::choice(kind.name(), on, theme)
                .px(px(10.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.look_at(|look| look.wanted = kind, cx);
                }))
                .child(kind.name())
        });
        let text = theme.text;
        let control = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .group(id)
                .relative()
                .flex_none()
                .h(px(26.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .text_color(theme.text_muted)
                .hover(move |style| style.text_color(text))
        };
        let shuffle = sort.is_random().then(|| {
            control("shuffle")
                .tooltip(tip_for("Another random order", Refresh))
                .on_click(cx.listener(|this, _, window, cx| this.shuffle(&Shuffle, window, cx)))
                .child(bright_icon("shuffle", tools::SHUFFLE, 14.0, theme))
                .child("Shuffle")
        });
        let scope = control("scope")
            .child(look.scope.name())
            .child(bright_icon("scope", tools::OPENED, 13.0, theme))
            .child(self.scope_spot.mark())
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = Some(Menu::Scopes(this.scope_spot.get()));
                cx.notify();
            }));
        let order = control("sort")
            .child(bright_icon("sort", tools::ORDER, 14.0, theme))
            .child(sort.name())
            .child(self.sort_spot.mark())
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = Some(Menu::Sorts(this.sort_spot.get()));
                cx.notify();
            }));
        // In a small window, the end of the types does not show.
        let types = div().flex_1().min_w_0().overflow_hidden().flex();
        let right = div().flex_none().flex().items_center().gap_4();
        let line = div()
            .h(px(TYPES))
            .flex_none()
            .px(px(MARGIN))
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(13.0))
            .child(types.children(choices))
            .child(right.children(shuffle).child(scope).child(order));
        Some(line)
    }
}

/// An icon that gets the color of its button below the mouse.
fn bright_icon(button: &'static str, shape: &str, side: f32, theme: &Theme) -> impl IntoElement {
    let text = theme.text;
    icon(shape, side, theme.text_muted).group_hover(button, move |style| style.text_color(text))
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
        assert_eq!(slug(&browser, cx).as_deref(), Some(EXPLORE));
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("c2"));
    }

    fn look(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Look {
        browser.read_with(cx, |b, _| b.explores().unwrap().0)
    }

    #[gpui::test]
    fn explore_shows_all_of_are_na(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        press("channel-2", cx);
        press(EXPLORE, cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some(EXPLORE));
        fill_kinds(&browser, &[Kind::Image, Kind::Channel], 60, 1, cx);
        assert!(cx.debug_bounds("block-1").is_some());
        // The number of all things says nothing.
        assert!(cx.debug_bounds("total").is_none());
        assert!(cx.debug_bounds("shuffle").is_none());
        press("sort", cx);
        assert!(cx.debug_bounds("Best match").is_none());
        press("Most connected", cx);
        assert_eq!(look(&browser, cx).sort, Sort::Connected);
        press("sort", cx);
        press("Random", cx);
        let first = look(&browser, cx).sort;
        assert!(first.is_random());
        press("shuffle", cx);
        let second = look(&browser, cx).sort;
        assert!(second.is_random() && second != first);
        // The key for the newest data gives another order.
        cx.dispatch_action(Refresh);
        assert!(look(&browser, cx).sort.is_random());
        assert_ne!(look(&browser, cx).sort, second);
        press("scope", cx);
        press("My own", cx);
        press("filter-Images", cx);
        let now = look(&browser, cx);
        assert_eq!((now.wanted, now.scope), (Wanted::Images, Scope::Own));
        assert!(now.sort.is_random());
        // The line in the sidebar starts again.
        press(EXPLORE, cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some(EXPLORE));
        fill_kinds(&browser, &[Kind::Text], 1, 1, cx);
        press(EXPLORE, cx);
        assert!(browser.read_with(cx, |b, _| b.channel.is_empty()));
    }

    #[gpui::test]
    fn words_in_explore_are_a_search(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.dispatch_action(OpenExplore);
        press("sort", cx);
        press("Random", cx);
        press("filter-Channels", cx);
        let random = slug(&browser, cx);
        press("finder", cx);
        cx.simulate_input("red");
        cx.simulate_keystrokes("enter");
        // The best result is first.
        assert_eq!(slug(&browser, cx).as_deref(), Some("@search/Channels/red"));
        fill_kinds(&browser, &[Kind::Channel], 1, 1, cx);
        assert!(cx.debug_bounds("total").is_some());
        press("sort", cx);
        assert!(cx.debug_bounds("Best match").is_some());
        press("Newest first", cx);
        let newest = Some("@search/Channels,newest/red");
        assert_eq!(slug(&browser, cx).as_deref(), newest);
        // Other words keep the order.
        press("finder", cx);
        cx.simulate_input("s");
        cx.simulate_keystrokes("enter");
        let words = Some("@search/Channels,newest/reds");
        assert_eq!(slug(&browser, cx).as_deref(), words);
        press("clear-words", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("@search/Channels/"));
        assert!(cx.debug_bounds("clear-words").is_none());
        for address in [words, newest, random.as_deref()] {
            cx.simulate_keystrokes("escape");
            assert_eq!(slug(&browser, cx).as_deref(), address);
        }
    }

    #[gpui::test]
    fn explore_needs_the_plan(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.dispatch_action(OpenExplore);
        let open = browser.read_with(cx, |b, _| b.open);
        let error = Error::NoPlan;
        let failed = Event::PageFailed {
            open,
            page: 1,
            error,
        };
        give(&browser, failed, cx);
        assert!(cx.debug_bounds("no-plan").is_some());
        assert!(cx.debug_bounds("filter-All").is_none());
        press("explore-again", cx);
        assert!(cx.debug_bounds("no-plan").is_none());
        assert!(cx.debug_bounds("filter-All").is_some());
        // Another page has nothing of this.
        press("channel-2", cx);
        fill_kinds(&browser, &[Kind::Text], 1, 1, cx);
        assert!(cx.debug_bounds("no-plan").is_none());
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
        cx.dispatch_action(OpenExplore);
        assert_eq!(slug(&browser, cx), None);
    }
}

//! The feed and the notifications in the grid: each cell shows a block, a
//! channel or a person, and the line below it says what somebody did with it.

use ashlar_core::News;
use ashlar_core::news::{FEED, NOTICES};

use super::*;
use crate::settings::short;

actions!(news, [OpenFeed, OpenNotices, ReadNotices]);

impl Browser {
    pub(super) fn shows_news(&self) -> bool {
        let slug = self.slug.as_deref().filter(|_| self.search.is_none());
        matches!(slug, Some(FEED | NOTICES))
    }

    pub fn open_feed(&mut self, _: &OpenFeed, _: &mut Window, cx: &mut Context<Self>) {
        self.open_news(FEED, cx);
    }

    pub fn open_notices(&mut self, _: &OpenNotices, _: &mut Window, cx: &mut Context<Self>) {
        self.open_news(NOTICES, cx);
    }

    /// Shows the newest entries. "Back" goes to the ones that were here.
    pub(super) fn open_news(&mut self, address: &str, cx: &mut Context<Self>) {
        if self.sidebar.is_none() {
            return self.tell("Sign in first, to see your news", cx);
        }
        self.engine.renew_news(address);
        if self.shows_news() && self.slug.as_deref() == Some(address) {
            let visit = Visit {
                slug: self.slug.clone(),
                search: None,
                scroll: 0.0,
            };
            return self.show(visit, cx);
        }
        self.open(address.into(), cx);
    }

    /// The number of notifications that the user did not read.
    pub(super) fn unread(&self, cx: &gpui::App) -> u32 {
        let sidebar = self.sidebar.as_ref();
        sidebar.map_or(0, |sidebar| sidebar.read(cx).unread())
    }

    pub(super) fn read_notices(&mut self, _: &ReadNotices, _: &mut Window, cx: &mut Context<Self>) {
        if self.unread(cx) > 0 {
            self.engine.read_news(None);
            if self.slug.as_deref() == Some(NOTICES) {
                self.channel.read_news(None);
            }
            cx.notify();
        }
    }

    /// The user looked at this notification.
    pub(super) fn read_news(&mut self, index: usize, cx: &mut Context<Self>) {
        let item = self.list().item(index);
        let news = item.and_then(|item| item.news.clone());
        if let Some(news) = news.filter(|news| news.unread) {
            self.engine.read_news(Some(news.id));
            self.channel.read_news(Some(news.id));
            cx.notify();
        }
    }

    /// The button at the right of the header.
    pub(super) fn read_button(
        &self,
        theme: &Theme,
        cx: &gpui::App,
    ) -> Option<impl IntoElement + use<>> {
        let show = self.slug.as_deref() == Some(NOTICES) && self.unread(cx) > 0;
        show.then(|| {
            button("read-all", "Mark all as read", theme)
                .debug_selector(|| "read-all".into())
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ReadNotices), cx))
        })
    }

    /// The line below an item: who did it, what, and when.
    pub(super) fn news_line(
        &self,
        index: usize,
        news: &News,
        sides: Sides,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let text = theme.text;
        let part = |id: &'static str, name: &Arc<str>| {
            div()
                .id(id)
                .debug_selector(|| format!("{id}-{index}"))
                .min_w_0()
                .truncate()
                .child(SharedString::from(name.clone()))
        };
        let opens = |part: gpui::Stateful<gpui::Div>, address: Arc<str>, cx: &mut Context<Self>| {
            part.hover(move |style| style.text_color(text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.read_news(index, cx);
                    this.open(address.clone(), cx);
                }))
        };
        let who = part("news-who", &news.who);
        let who = match news.home.clone() {
            Some(home) => opens(who, home, cx),
            None => who,
        };
        let did = (!news.did.is_empty()).then(|| {
            let did = div().flex_none();
            did.child(SharedString::from(news.did.clone()))
        });
        let arrow = (news.did.is_empty() && news.to.is_some()).then(|| div().child("→"));
        let to = news.to.as_ref().map(|(name, address)| {
            let to = part("news-to", name);
            opens(to, address.clone(), cx)
        });
        let time = (news.at > 0).then(|| {
            let time = short(unix_time().saturating_sub(news.at));
            div().flex_none().child(format!("· {time}"))
        });
        let line = div()
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(5.0))
            // A click on a name is not a click on the block.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(news.unread, |line| {
                let mark = div().debug_selector(|| format!("unread-{index}"));
                line.text_color(text)
                    .child(mark.flex_none().size(px(6.0)).bg(text))
            })
            .child(who)
            .children(did)
            .children(arrow)
            .children(to)
            .children(time);
        cell::below(sides).flex().justify_center().child(line)
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use gpui::TestAppContext;

    fn news(id: u64, unread: bool) -> Option<Arc<News>> {
        Some(Arc::new(News {
            id,
            who: "Eva".into(),
            home: Some("@user/8".into()),
            did: "".into(),
            to: Some(("Signs".into(), "signs".into())),
            words: None,
            at: 60,
            unread,
        }))
    }

    fn give_news(browser: &Entity<Browser>, unread: bool, cx: &mut gpui::VisualTestContext) {
        let open = browser.read_with(cx, |browser, _| browser.open);
        let person = Item {
            title: Some("Ivo".into()),
            slug: Some("@user/9".into()),
            news: news(501, unread),
            ..item(9, Kind::Person)
        };
        let text = Item {
            news: news(502, unread),
            ..item(100, Kind::Text)
        };
        let page = Event::Page {
            open,
            page: 1,
            items: vec![text.clone(), person, text],
            total: 3,
            fresh: true,
        };
        give(browser, page, cx);
    }

    fn left(browser: &Entity<Browser>, cx: &mut gpui::VisualTestContext) -> usize {
        browser.read_with(cx, |browser, _| {
            let items = (0..3).filter_map(|index| browser.channel.item(index));
            let news = items.filter_map(|item| item.news.as_ref());
            news.filter(|news| news.unread).count()
        })
    }

    #[gpui::test]
    fn the_feed_is_in_the_grid(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        press(FEED, cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some(FEED));
        give_news(&browser, false, cx);
        assert!(cx.debug_bounds("news-who-0").is_some());
        // It has no number of items, no order and no filter.
        for name in [
            "total",
            "tool-blocks",
            "tool-filter",
            "read-all",
            "unread-0",
        ] {
            assert!(cx.debug_bounds(name).is_none(), "{name}");
        }
        // A block opens here, and the next one is not the person.
        press("block-0", cx);
        assert_eq!(shown(&browser, cx), Some(100));
        browser.update(cx, |browser, cx| browser.step_block(1, cx));
        assert_eq!(browser.read_with(cx, |browser, _| browser.at), 2);
        cx.simulate_keystrokes("escape");
        press("block-1", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("@user/9"));
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some(FEED));
        give_news(&browser, false, cx);
        press("news-to-0", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("signs"));
        assert_eq!(shown(&browser, cx), None);
    }

    #[gpui::test]
    fn a_click_reads_a_notification(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        assert!(cx.debug_bounds("unread").is_none());
        give(&browser, Event::Unread(3), cx);
        assert!(cx.debug_bounds("unread").is_some());
        press(NOTICES, cx);
        give_news(&browser, true, cx);
        assert_eq!(left(&browser, cx), 3);
        assert!(cx.debug_bounds("unread-1").is_some());
        // The two entries of the text have the same number here.
        press("block-0", cx);
        assert_eq!(left(&browser, cx), 1);
        cx.simulate_keystrokes("escape");
        press("read-all", cx);
        assert_eq!(left(&browser, cx), 0);
        // The button goes away with the answer of the server.
        give(&browser, Event::Unread(0), cx);
        assert!(cx.debug_bounds("read-all").is_none());
        assert!(cx.debug_bounds("unread").is_none());
    }

    #[gpui::test]
    fn a_guest_has_no_news(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        browser.update_in(cx, |browser, window, cx| {
            browser.open_feed(&OpenFeed, window, cx);
        });
        assert_eq!(slug(&browser, cx), None);
    }
}

//! The comments on the open block, in its information. They come only when
//! the user opens them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ashlar_core::api::Error;
use ashlar_core::{Comment, Engine, PER_PAGE, Refusal, Remark};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable as _, IntoElement,
    MouseButton, ParentElement, Render, SharedString, Styled, Window, actions, div, prelude::*, px,
};

use super::{ToggleComments, button, reason, unix_time};
use crate::field::{Changed, Field};
use crate::rich;
use crate::settings::short;
use crate::theme::Theme;
use crate::tools::{self, icon, key_for, tip_for};

actions!(talk, [SendComment]);

const LINE: f32 = 19.0;
/// The height of the field, in lines.
const ROWS: f32 = 4.0;

/// The user wants the page of the person who wrote a comment.
pub struct OpenPerson(pub Arc<str>);

enum State {
    /// The user did not open the comments of this block.
    Closed,
    Loads,
    Ready,
    Failed(SharedString),
}

/// What the user wrote for a block and did not send, or what is on its way.
#[derive(Default)]
struct Draft {
    text: String,
    /// The number of the request, until its answer.
    sent: Option<u64>,
    /// The comments from before a try without an answer.
    known: Option<HashSet<u64>>,
    note: Option<SharedString>,
}

pub struct Talk {
    engine: Arc<Engine>,
    /// Has the keys while the field does not.
    home: FocusHandle,
    block: Option<u64>,
    state: State,
    /// The oldest one first.
    comments: Vec<Comment>,
    /// The number of pages that are here, and if the next one is on its way.
    pages: u32,
    loads_more: bool,
    /// The number of comments, for the blocks that the user looked at. It is
    /// newer than the one in the local page.
    totals: HashMap<u64, usize>,
    /// The user has an account.
    can_write: bool,
    field: Entity<Field>,
    drafts: HashMap<u64, Draft>,
    number: u64,
    /// The app asks one time before it deletes this comment.
    asks: Option<u64>,
    /// These comments go away now.
    erased: HashSet<u64>,
    /// Why a comment is still there.
    note: Option<SharedString>,
}

impl EventEmitter<OpenPerson> for Talk {}

impl Talk {
    pub fn new(engine: Arc<Engine>, home: FocusHandle, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| Field::with_lines("Write a comment", cx));
        cx.subscribe(&field, |this, _, _: &Changed, cx| {
            this.keep_text(cx);
            cx.notify();
        })
        .detach();
        Self {
            engine,
            home,
            block: None,
            state: State::Closed,
            comments: Vec::new(),
            pages: 0,
            loads_more: false,
            totals: HashMap::new(),
            can_write: false,
            field,
            drafts: HashMap::new(),
            number: 0,
            asks: None,
            erased: HashSet::new(),
            note: None,
        }
    }

    /// Another block is open, and its comments are closed.
    pub fn set_block(&mut self, block: Option<u64>, cx: &mut Context<Self>) {
        self.block = block;
        self.state = State::Closed;
        self.forget_list();
        let draft = block.and_then(|block| self.drafts.get(&block));
        let text = draft.map_or("", |draft| &draft.text);
        self.field.update(cx, |field, _| field.put(text));
        cx.notify();
    }

    pub fn set_can_write(&mut self, can_write: bool) {
        self.can_write = can_write;
    }

    /// Forgets all data, for a sign-out.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.drafts.clear();
        self.totals.clear();
        self.set_block(None, cx);
    }

    fn forget_list(&mut self) {
        self.comments.clear();
        self.erased.clear();
        (self.pages, self.loads_more) = (0, false);
        (self.asks, self.note) = (None, None);
    }

    pub fn is_open(&self) -> bool {
        !matches!(self.state, State::Closed)
    }

    pub fn is_writing(&self, window: &Window, cx: &App) -> bool {
        self.field.focus_handle(cx).is_focused(window)
    }

    /// The field gives the keys back.
    pub fn leave(&self, window: &mut Window, cx: &mut App) {
        if self.is_writing(window, cx) {
            window.focus(&self.home, cx);
        }
    }

    /// Opens the comments and gets the newest ones.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        if let Some(block) = self.block {
            if !matches!(self.state, State::Ready) {
                self.state = State::Loads;
            }
            self.engine.find_comments(block, 1);
            cx.notify();
        }
    }

    pub fn toggle(&mut self, writes: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open() {
            self.leave(window, cx);
            self.state = State::Closed;
            self.forget_list();
            return cx.notify();
        }
        self.open(cx);
        if writes && self.can_write {
            let focus = self.field.focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    fn open_more(&mut self, cx: &mut Context<Self>) {
        if let Some(block) = self.block.filter(|_| !self.loads_more) {
            self.loads_more = true;
            self.engine.find_comments(block, self.pages + 1);
            cx.notify();
        }
    }

    pub fn put(
        &mut self,
        block: u64,
        page: u32,
        comments: Vec<Comment>,
        total: usize,
        cx: &mut Context<Self>,
    ) {
        self.totals.insert(block, total);
        cx.notify();
        if self.block != Some(block) || !self.is_open() {
            return;
        }
        if page == 1 {
            self.comments = comments;
            self.pages = 1;
        } else if page == self.pages + 1 {
            // A new comment can move an old one to the next page.
            let there: HashSet<u64> = self.comments.iter().map(|comment| comment.id).collect();
            let mut list = comments;
            list.retain(|comment| !there.contains(&comment.id));
            list.append(&mut self.comments);
            self.comments = list;
            self.pages = page;
        }
        self.loads_more = false;
        self.state = State::Ready;
    }

    pub fn failed(&mut self, block: u64, error: &Error, cx: &mut Context<Self>) {
        if self.block != Some(block) || !self.is_open() {
            return;
        }
        self.loads_more = false;
        match self.state {
            // The list from before is still correct.
            State::Ready => self.note = Some(error.to_string().into()),
            _ => self.state = State::Failed(error.to_string().into()),
        }
        cx.notify();
    }

    fn keep_text(&mut self, cx: &mut Context<Self>) {
        if let Some(block) = self.block {
            let text = self.field.read(cx).text().to_owned();
            let draft = self.drafts.entry(block).or_default();
            draft.text = text;
            draft.note = None;
        }
    }

    fn draft(&self) -> Option<&Draft> {
        self.drafts.get(&self.block?)
    }

    fn can_send(&self) -> bool {
        let draft = self.draft();
        // Without the list, nobody knows if a lost comment is there.
        let is_ready = self.can_write && matches!(self.state, State::Ready);
        is_ready && draft.is_some_and(|it| it.sent.is_none() && !it.text.trim().is_empty())
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Some(block) = self.block.filter(|_| self.can_send()) else {
            return;
        };
        self.number += 1;
        let number = self.number;
        let there = self.comments.iter().map(|comment| comment.id).collect();
        let draft = self.drafts.entry(block).or_default();
        let known = draft.known.clone();
        // An answer can be lost each time, so the first list stays.
        draft.known.get_or_insert(there);
        (draft.sent, draft.note) = (Some(number), None);
        self.engine.comment(Remark {
            number,
            block,
            text: draft.text.trim().to_owned(),
            known,
        });
        cx.notify();
    }

    /// The server has the comment, or refused it. Gives the reason if the
    /// user cannot see it here.
    pub fn commented(
        &mut self,
        number: u64,
        block: u64,
        result: Result<Comment, Refusal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        cx.notify();
        let is_here = self.block == Some(block) && self.is_open();
        let draft = self.drafts.get_mut(&block)?;
        if draft.sent != Some(number) {
            return None;
        }
        draft.sent = None;
        match result {
            Ok(comment) => {
                self.drafts.remove(&block);
                if self.block == Some(block) {
                    self.field.update(cx, |field, _| field.put(""));
                    self.leave(window, cx);
                }
                if is_here && !self.comments.iter().any(|it| it.id == comment.id) {
                    self.comments.push(comment);
                    if let Some(total) = self.totals.get_mut(&block) {
                        *total += 1;
                    }
                }
                None
            }
            Err(refusal) => {
                // After another refusal, the comment is surely not there.
                if refusal != Refusal::NoConnection {
                    draft.known = None;
                }
                let text = format!("Your comment is not on Are.na: {}", reason(refusal));
                draft.note = Some(text.clone().into());
                (!is_here).then_some(text)
            }
        }
    }

    fn erase(&mut self, comment: u64, cx: &mut Context<Self>) {
        let Some(block) = self.block else { return };
        if self.asks != Some(comment) {
            self.asks = Some(comment);
        } else if self.erased.insert(comment) {
            (self.asks, self.note) = (None, None);
            self.engine.erase(block, comment);
        }
        cx.notify();
    }

    /// Gives the reason if the user cannot see it here.
    pub fn erased(
        &mut self,
        block: u64,
        comment: u64,
        result: Result<(), Refusal>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        cx.notify();
        let is_here = self.block == Some(block) && self.is_open();
        self.erased.remove(&comment);
        match result {
            Ok(()) => {
                if let Some(total) = self.totals.get_mut(&block) {
                    *total = total.saturating_sub(1);
                }
                self.comments.retain(|it| it.id != comment);
                None
            }
            Err(refusal) => {
                let text = format!("Your comment is still on Are.na: {}", reason(refusal));
                if is_here {
                    self.note = Some(text.into());
                    return None;
                }
                Some(text)
            }
        }
    }

    // The parts of the screen.

    /// The line that opens the comments.
    pub fn title(
        &self,
        known: Option<u32>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (muted, text) = (theme.text_muted, theme.text);
        let total = self.block.and_then(|block| self.totals.get(&block));
        let total = total.copied().or(known.map(|known| known as usize));
        let shape = if self.is_open() {
            tools::OPENED
        } else {
            tools::CLOSED
        };
        div()
            .id("comments")
            .debug_selector(|| "comments".into())
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .text_color(muted)
            .hover(move |style| style.text_color(text))
            .tooltip(tip_for("Comments", ToggleComments))
            .on_click(cx.listener(|this, _, window, cx| this.toggle(false, window, cx)))
            .child(div().ml(px(-3.0)).child(icon(shape, 12.0, muted)))
            .child("Comments")
            .children(total.filter(|total| *total > 0).map(|total| {
                let number = div().debug_selector(|| "comments-total".into());
                number.child(total.to_string())
            }))
    }

    fn comment(
        &self,
        index: usize,
        comment: &Comment,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (muted, text, id) = (theme.text_muted, theme.text, comment.id);
        let who = div()
            .id("who")
            .debug_selector(|| format!("comment-who-{index}"))
            .min_w_0()
            .truncate()
            .child(SharedString::from(comment.who.clone()));
        let who = match comment.home.clone() {
            Some(home) => who
                .cursor_pointer()
                .hover(move |style| style.text_color(text))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenPerson(home.clone())))),
            None => who,
        };
        let time = (comment.at > 0).then(|| {
            let time = short(unix_time().saturating_sub(comment.at));
            div().flex_none().child(format!("· {time}"))
        });
        let asks = self.asks == Some(id);
        let erase = comment.is_own.then(|| {
            div()
                .id("erase")
                .debug_selector(|| format!("comment-erase-{index}"))
                .flex_none()
                .cursor_pointer()
                .when(asks, |button| button.text_color(text))
                .hover(move |style| style.text_color(text))
                .on_click(cx.listener(move |this, _, _, cx| this.erase(id, cx)))
                .child(if asks { "Delete for ever?" } else { "Delete" })
        });
        div()
            .id(("comment", id))
            .debug_selector(|| format!("comment-{index}"))
            .flex()
            .flex_col()
            .gap_1()
            .when(self.erased.contains(&id), |this| this.opacity(0.4))
            .child(
                div()
                    .flex()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(who)
                    .children(time)
                    .child(div().flex_1())
                    .children(erase),
            )
            .child(rich::show("comment-text", &comment.text, 13.0, theme))
    }

    fn writer(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let focus = self.field.focus_handle(cx);
        let line = match focus.is_focused(window) {
            true => theme.line_hover,
            false => theme.line,
        };
        let can_send = self.can_send();
        let draft = self.draft();
        let note = match draft.is_some_and(|draft| draft.sent.is_some()) {
            true => Some("Are.na gets it now…".into()),
            false => draft.and_then(|draft| draft.note.clone()),
        };
        let field = div()
            .id("comment-field")
            .debug_selector(|| "comment-field".into())
            .px_2()
            .py(px(5.0))
            .border_1()
            .border_color(line)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&focus, cx);
            })
            .child(
                div()
                    .h(px(LINE * ROWS))
                    .w_full()
                    .line_height(px(LINE))
                    .child(self.field.clone()),
            );
        let key = key_for(&SendComment, cx).unwrap_or_default();
        let send = button("comment-send", "Send", theme)
            .debug_selector(|| "comment-send".into())
            .flex()
            .gap_2()
            .child(div().text_color(theme.text_muted).child(key))
            .when(!can_send, |button| button.opacity(0.5).cursor_default())
            .on_click(cx.listener(|this, _, _, cx| this.send(cx)));
        div()
            .key_context("Comment")
            .on_action(cx.listener(|this, _: &SendComment, _, cx| this.send(cx)))
            .flex()
            .flex_col()
            .gap_2()
            .child(field)
            .child(div().flex().justify_end().child(send))
            .children(note.map(|note: SharedString| {
                let line = div().debug_selector(|| "comment-note".into());
                line.text_color(theme.text_muted).child(note)
            }))
    }
}

impl Render for Talk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let muted = |text: SharedString| -> AnyElement {
            div().text_color(theme.text_muted).child(text).into_any()
        };
        let mut parts: Vec<AnyElement> = Vec::new();
        match &self.state {
            State::Closed => return div(),
            State::Loads => parts.push(muted("Loading…".into())),
            State::Failed(error) => {
                parts.push(muted(error.clone()));
                let again = button("comments-again", "Try again", &theme)
                    .debug_selector(|| "comments-again".into())
                    .on_click(cx.listener(|this, _, _, cx| this.open(cx)));
                parts.push(div().flex().child(again).into_any());
            }
            State::Ready => {
                let total = self.block.and_then(|block| self.totals.get(&block));
                let total = total.copied().unwrap_or(0);
                if self.pages as usize * PER_PAGE < total {
                    let more = button("comments-more", "Older comments", &theme)
                        .debug_selector(|| "comments-more".into())
                        .when(self.loads_more, |button| button.opacity(0.5))
                        .on_click(cx.listener(|this, _, _, cx| this.open_more(cx)));
                    parts.push(div().flex().child(more).into_any());
                }
                if self.comments.is_empty() {
                    parts.push(muted("There are no comments".into()));
                }
                let comments = self.comments.iter().enumerate();
                parts.extend(comments.map(|(index, comment)| {
                    self.comment(index, comment, &theme, cx).into_any_element()
                }));
            }
        }
        parts.extend(self.note.clone().map(muted));
        if self.can_write && !matches!(self.state, State::Failed(_)) {
            parts.push(self.writer(&theme, window, cx).into_any_element());
        }
        div().flex().flex_col().gap_4().children(parts)
    }
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::Browser;
    use super::super::tests::*;
    use super::*;
    use ashlar_core::{Event, Item, Kind, News};
    use gpui::{TestAppContext, VisualTestContext};

    fn comment(id: u64, is_own: bool) -> Comment {
        Comment {
            id,
            who: "Eva".into(),
            home: Some("@user/8".into()),
            text: Vec::new(),
            at: 60,
            is_own,
        }
    }

    fn put(
        browser: &Entity<Browser>,
        page: u32,
        ids: &[u64],
        total: usize,
        cx: &mut VisualTestContext,
    ) {
        let comments = ids.iter().map(|id| comment(*id, *id == 3)).collect();
        let (block, comments) = (100, comments);
        give(
            browser,
            Event::Comments {
                block,
                page,
                comments,
                total,
            },
            cx,
        );
    }

    fn talk(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Entity<Talk> {
        browser.read_with(cx, |browser, cx| browser.viewer.read(cx).talk().clone())
    }

    fn ids(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Vec<u64> {
        let talk = talk(browser, cx);
        talk.read_with(cx, |talk, _| talk.comments.iter().map(|it| it.id).collect())
    }

    fn text(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> String {
        let talk = talk(browser, cx);
        talk.read_with(cx, |talk, cx| talk.field.read(cx).text().to_owned())
    }

    fn answer(
        browser: &Entity<Browser>,
        result: Result<Comment, Refusal>,
        cx: &mut VisualTestContext,
    ) {
        let number = talk(browser, cx).read_with(cx, |talk, _| talk.number);
        give(
            browser,
            Event::Commented {
                number,
                block: 100,
                result,
            },
            cx,
        );
    }

    /// A window with the first block open, and its number is 100.
    fn block(cx: &mut TestAppContext) -> (Entity<Browser>, &mut VisualTestContext) {
        let (browser, cx) = window(cx);
        cx.simulate_resize(gpui::size(px(1200.0), px(900.0)));
        sign_in(&browser, cx);
        press("channel-2", cx);
        fill_kinds(&browser, &[Kind::Text, Kind::Text], 2, 1, cx);
        press("block-0", cx);
        cx.run_until_parked();
        (browser, cx)
    }

    #[gpui::test]
    fn the_comments_come_when_the_user_opens_them(cx: &mut TestAppContext) {
        let (browser, cx) = block(cx);
        assert!(cx.debug_bounds("comment-field").is_none());
        press("comments", cx);
        put(&browser, 1, &[2, 3], 60, cx);
        press("comments-more", cx);
        // The second page has a comment that is here already.
        put(&browser, 2, &[1, 2], 60, cx);
        assert_eq!(ids(&browser, cx), [1, 2, 3]);
        assert!(cx.debug_bounds("comments-more").is_none());
        // Only the user's own comment has the button, and it asks first.
        assert!(cx.debug_bounds("comment-erase-1").is_none());
        press("comment-erase-2", cx);
        let asks = talk(&browser, cx).read_with(cx, |talk, _| (talk.asks, talk.erased.len()));
        assert_eq!(asks, (Some(3), 0));
        press("comment-erase-2", cx);
        let result = Err(Refusal::NoAccess);
        give(
            &browser,
            Event::Erased {
                block: 100,
                comment: 3,
                result,
            },
            cx,
        );
        assert_eq!(ids(&browser, cx), [1, 2, 3]);
        press("comment-erase-2", cx);
        press("comment-erase-2", cx);
        give(
            &browser,
            Event::Erased {
                block: 100,
                comment: 3,
                result: Ok(()),
            },
            cx,
        );
        assert_eq!(ids(&browser, cx), [1, 2]);
        // The next block has its own ones, and they are closed.
        cx.simulate_keystrokes("right");
        assert!(ids(&browser, cx).is_empty());
        assert!(cx.debug_bounds("comment-field").is_none());
        cx.simulate_keystrokes("left c");
        put(&browser, 1, &[2], 1, cx);
        press("comment-who-0", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("@user/8"));
    }

    #[gpui::test]
    fn a_text_stays_until_the_server_has_it(cx: &mut TestAppContext) {
        let (browser, cx) = block(cx);
        cx.simulate_keystrokes("c");
        // The keys of the block are letters now.
        cx.simulate_input("ick");
        // Nothing goes before the list is here.
        let send = format!("{MAIN_KEY}-enter");
        cx.simulate_keystrokes(&send);
        assert_eq!(talk(&browser, cx).read_with(cx, |talk, _| talk.number), 0);
        put(&browser, 1, &[2], 1, cx);
        cx.simulate_keystrokes(&send);
        cx.simulate_keystrokes(&send);
        assert_eq!(talk(&browser, cx).read_with(cx, |talk, _| talk.number), 1);
        answer(&browser, Err(Refusal::NoConnection), cx);
        assert_eq!(text(&browser, cx), "ick");
        assert!(cx.debug_bounds("comment-note").is_some());
        // The next try knows what was there before the first one.
        let known = |cx: &mut VisualTestContext| {
            let talk = talk(&browser, cx);
            talk.read_with(cx, |talk, _| talk.drafts[&100].known.clone())
        };
        assert_eq!(known(cx), Some([2].into()));
        // Esc leaves the field, and then the block. The text stays.
        cx.simulate_keystrokes("escape");
        assert_eq!(shown(&browser, cx), Some(100));
        cx.simulate_keystrokes("right");
        assert_eq!(text(&browser, cx), "");
        cx.simulate_keystrokes("left c");
        assert_eq!(text(&browser, cx), "ick");
        put(&browser, 1, &[2, 4], 2, cx);
        cx.simulate_keystrokes(&send);
        assert_eq!(known(cx), Some([2].into()));
        answer(&browser, Ok(comment(4, true)), cx);
        assert_eq!(
            (text(&browser, cx).as_str(), ids(&browser, cx)),
            ("", vec![2, 4])
        );
        // The keys belong to the block again.
        cx.simulate_keystrokes("right");
        assert_eq!(shown(&browser, cx), Some(101));
        // A sign-out deletes the texts too.
        cx.simulate_keystrokes("left c");
        cx.simulate_input("private");
        give(&browser, Event::SignedOut, cx);
        assert!(talk(&browser, cx).read_with(cx, |talk, _| talk.drafts.is_empty()));
    }

    #[gpui::test]
    fn a_guest_can_only_read(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.simulate_resize(gpui::size(px(1200.0), px(900.0)));
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Text], 1, 1, cx);
        press("block-0", cx);
        press("comments", cx);
        put(&browser, 1, &[2], 1, cx);
        assert!(cx.debug_bounds("comment-0").is_some());
        assert!(cx.debug_bounds("comment-field").is_none());
    }

    #[gpui::test]
    fn the_news_of_a_comment_opens_the_comments(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.simulate_resize(gpui::size(px(1200.0), px(900.0)));
        sign_in(&browser, cx);
        press("@notifications", cx);
        let news = News {
            id: 1,
            who: "Eva".into(),
            home: None,
            did: "says".into(),
            to: None,
            words: Some("Where is this?".into()),
            at: 0,
            unread: false,
        };
        let item = Item {
            news: Some(Arc::new(news)),
            ..item(100, Kind::Text)
        };
        let open = browser.read_with(cx, |browser, _| browser.open);
        let page = Event::Page {
            open,
            page: 1,
            items: vec![item],
            total: 1,
            fresh: true,
        };
        give(&browser, page, cx);
        press("block-0", cx);
        put(&browser, 1, &[2], 1, cx);
        assert_eq!(ids(&browser, cx), [2]);
    }
}

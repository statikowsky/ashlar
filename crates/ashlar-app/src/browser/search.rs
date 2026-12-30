//! The search in all channels of the user: its field, its filters and its
//! results. The results are in the grid, in place of the channel below.

use ashlar_core::{Color, Model, Place, Progress, Query, Results, Shape, Step, Type};
use gpui::{AnyElement, App, FontWeight, rgb};

use super::*;
use crate::settings::megabytes;
use crate::tools::{icon, tip};

actions!(search, [Left, Right, Up, Down, Open]);

pub(super) const HINT: &str = "A word, a site, or type:image in:stone color:red";
const DESCRIBE_HINT: &str = "A word, or what an image shows: a red gate";
const LIKE_HINT: &str = "Add a word";
const NO_WORDS: &str = "No block has these words.";
/// While Ashlar still looks at images, the results come again after this time.
const NEW_RESULTS: Duration = Duration::from_secs(2);
/// In a smaller cell, there is no space for "More like this".
const LIKE_CELL: f32 = 130.0;
const FILTERS: f32 = 44.0;
const COUNT: f32 = 26.0;
/// The space of the filters, and of the line with the number of blocks.
pub(super) const BARS: f32 = FILTERS + COUNT;
/// Below a block are its title and its channel.
pub(super) const CAPTION: f32 = 50.0;

/// The height of the title of a group, and of the other parts in the grid.
const TITLE: f32 = 36.0;
const MORE: f32 = 48.0;
const OFFER: f32 = 92.0;

/// What is above a group of the results, or below all of them. The title of
/// the first group is in the line with the number of blocks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Head {
    /// The title of the images that show what the words describe.
    Shows,
    /// The title of the images that are less certain.
    Unsure,
    /// The button that shows them.
    More,
    /// Ashlar can look for what the images show, but the option is off.
    Offer,
}

impl Head {
    fn height(self) -> f32 {
        match self {
            Self::Shows | Self::Unsure => TITLE,
            Self::More => MORE,
            Self::Offer => OFFER,
        }
    }
}

const TYPES: [(&str, Option<Type>); 7] = [
    ("All", None),
    ("Images", Some(Type::Image)),
    ("GIFs", Some(Type::Gif)),
    ("Videos", Some(Type::Video)),
    ("Files", Some(Type::File)),
    ("Links", Some(Type::Link)),
    ("Texts", Some(Type::Text)),
];
/// With the sides of their buttons.
const SHAPES: [(&str, Shape, f32, f32); 3] = [
    ("Wide", Shape::Wide, 16.0, 11.0),
    ("Tall", Shape::Tall, 11.0, 16.0),
    ("Square", Shape::Square, 13.0, 13.0),
];
const COLORS: [(Color, u32); 7] = [
    (Color::Red, 0xC8483B),
    (Color::Orange, 0xE08C3A),
    (Color::Yellow, 0xE3C04C),
    (Color::Green, 0x6A9A62),
    (Color::Blue, 0x5E88B5),
    (Color::Brown, 0x8A6A4E),
    (Color::Grey, 0xA9ABB0),
];

/// A search. Its text is in [`Browser::field`] too.
#[derive(Default)]
pub(super) struct Search {
    pub(super) query: Query,
    /// The last search that the engine got.
    pub(super) number: u64,
    pub(super) results: Results,
    /// The first results are here.
    pub(super) answered: bool,
    /// The query changed, so its results start at the top.
    changed: bool,
    /// The block for the keys.
    pub(super) cursor: Option<usize>,
    /// The user moved the cursor with the keys, so it shows.
    pub(super) with_keys: bool,
    /// The scroll position of the channel below.
    behind: f32,
    /// The search before "More like this", and its scroll position.
    before: Option<(Box<Search>, f32)>,
    asked: Option<Instant>,
}

impl Search {
    fn place(&self, index: usize) -> Option<&Place> {
        self.results.places.get(index)
    }

    pub(super) fn job(&self, index: usize, id: u64) -> BlockJob {
        let place = self.place(index);
        BlockJob {
            slug: place.map(|place| place.slug.clone()).unwrap_or_default(),
            order: BlockOrder::Channel,
            page: place.map_or(1, |place| place.page),
            id,
        }
    }

    fn order(&self) -> &'static str {
        if self.results.places.is_empty() {
            ""
        } else if self.query.like.is_some() {
            "Most similar first"
        } else if self.query.has_words() {
            "Best match first"
        } else if self.query.has_color() {
            "Most of this color first"
        } else {
            "Newest first"
        }
    }
}

/// A button that is on or off.
pub(super) fn choice(id: &'static str, on: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let (text, line) = (theme.text, theme.line);
    div()
        .id(id)
        .debug_selector(|| format!("filter-{id}"))
        .flex_none()
        .h(px(26.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(if on {
            theme.background
        } else {
            theme.text_muted
        })
        .when(on, |button| button.bg(theme.text))
        .when(!on, |button| {
            button.hover(move |style| style.text_color(text).bg(line))
        })
}

impl Browser {
    /// The blocks in the grid: the channel, or the results of the search.
    pub(super) fn list(&self) -> &ChannelState {
        let search = self.search.as_ref();
        search.map_or(&self.channel, |search| &search.results.list)
    }

    /// The search is on the screen, or a block that the user opened from it.
    pub(super) fn searches(&self) -> bool {
        self.search.is_some() && !self.settings_open && self.sign_in == SignInPanel::Closed
    }

    /// Opens the search, or goes back to its field.
    pub fn open_search(&mut self, _: &OpenSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() || self.links.picker.is_some() {
            self.close_palette(window, cx);
        }
        if self.guest {
            self.message = Some("Sign in first, to search in your channels".into());
            return cx.notify();
        }
        self.sign_in = SignInPanel::Closed;
        self.settings_open = false;
        self.selection = Selection::default();
        self.leave_block(cx);
        if self.search.is_none() {
            self.search = Some(Search {
                behind: self.scroll_top(),
                ..Search::default()
            });
            self.message = None;
            self.start_list(0.0);
            self.select_in_sidebar(cx);
            self.show_query(&Query::default(), cx);
            self.ask_search(true, cx);
        }
        self.field.update(cx, |field, cx| field.select_all(cx));
        window.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    /// The open channel, if it is one of the user: the search has no others.
    pub(super) fn own_channel(&self, cx: &App) -> Option<Arc<str>> {
        self.own(self.slug.as_ref()?, cx)?.slug.clone()
    }

    /// The channel with this slug, if it is one of the user.
    pub(super) fn own<'a>(&self, slug: &Arc<str>, cx: &'a App) -> Option<&'a Item> {
        let channels = self.sidebar.as_ref()?.read(cx).channels();
        channels
            .iter()
            .find(|channel| channel.slug.as_ref() == Some(slug))
    }

    /// Opens the search with only the blocks of the open channel.
    pub(super) fn filter_channel(
        &mut self,
        _: &FilterChannel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slug) = self.own_channel(cx) else {
            return self.tell("Open one of your channels first, to filter it", cx);
        };
        self.open_search(&OpenSearch, window, cx);
        self.filter(|query| query.channel = Some(slug), cx);
    }

    /// Opens the search with this text, for pictures of the app.
    pub fn search_for(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(&OpenSearch, window, cx);
        self.field.update(cx, |field, cx| field.set_text(text, cx));
    }

    /// Puts the text of a query into the field.
    pub(super) fn show_query(&mut self, query: &Query, cx: &mut Context<Self>) {
        let hint = match query.like {
            Some(_) => LIKE_HINT,
            None => self.hint(),
        };
        self.field.update(cx, |field, cx| {
            field.put(&query.text);
            field.set_hint(hint);
            cx.notify();
        });
    }

    fn hint(&self) -> &'static str {
        match self.sights.scenes {
            Some(_) => DESCRIBE_HINT,
            None => HINT,
        }
    }

    /// Goes to the search before "More like this", or closes the search.
    pub(super) fn search_back(&mut self, cx: &mut Context<Self>) {
        let before = self.search.as_mut().and_then(|search| search.before.take());
        let Some((before, scroll)) = before else {
            return self.close_search(cx);
        };
        self.show_query(&before.query, cx);
        self.search = Some(*before);
        self.start_list(scroll);
        self.select_in_sidebar(cx);
        self.ask_search(false, cx);
    }

    pub(super) fn close_search(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = self.search.take() {
            self.start_list(search.behind);
            self.select_in_sidebar(cx);
            cx.notify();
        }
    }

    /// Sends the search to the engine. `changed` is true for a new query, and
    /// false when only the data can be new.
    pub(super) fn ask_search(&mut self, changed: bool, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        self.field
            .read(cx)
            .text()
            .clone_into(&mut search.query.text);
        search.query.unsure &= !changed;
        if changed {
            self.selection = Selection::default();
        }
        search.changed |= changed;
        search.asked = Some(Instant::now());
        search.number = self.engine.search(search.query.clone());
        cx.notify();
    }

    pub(super) fn take_results(&mut self, number: u64, results: Results, cx: &mut Context<Self>) {
        let search = self.search.as_mut();
        let Some(search) = search.filter(|search| search.number == number) else {
            return;
        };
        let count = results.places.len();
        (search.results, search.answered) = (results, true);
        if std::mem::take(&mut search.changed) {
            search.cursor = None;
            self.start_list(0.0);
        } else {
            search.cursor = search.cursor.filter(|cursor| *cursor < count);
        }
        self.find_block(cx);
        let open = self.viewer.read(cx).id();
        // After a removal, the block view goes on with the next result.
        if open.is_some_and(|open| self.links.is_removed(open)) && count > 0 {
            self.at = self.at.min(count - 1);
            return cx.notify();
        }
        let here = self.list().item(self.at).map(|item| item.id);
        if open.is_some() && open != here {
            self.leave_block(cx);
        }
    }

    pub(super) fn filter(&mut self, change: impl FnOnce(&mut Query), cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            change(&mut search.query);
            self.select_in_sidebar(cx);
            self.ask_search(true, cx);
        }
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_query(&Query::default(), cx);
        self.filter(|query| *query = Query::default(), cx);
        window.focus(&self.field.focus_handle(cx), cx);
    }

    pub(super) fn set_sights(&mut self, sights: Sights, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.sights, sights);
        self.deleted &= sights.scenes.is_none();
        let Some(search) = &self.search else {
            return;
        };
        let waited = search.asked.is_none_or(|at| at.elapsed() >= NEW_RESULTS);
        let done = |progress: Option<Progress>| progress.is_none_or(|p| p.done == p.total);
        let is_new = |old, new| old != new && (waited || done(new));
        let asks = match search.query.like {
            Some(_) if sights.alike.is_none() => {
                // The user turned it off.
                self.filter(|query| query.like = None, cx);
                true
            }
            Some(_) => is_new(old.alike, sights.alike),
            None => {
                let ready = old.model.step != sights.model.step;
                let scenes = ready || is_new(old.scenes, sights.scenes);
                search.query.has_words() && (scenes || is_new(old.words, sights.words))
            }
        };
        let search = self.search.as_ref();
        if search.is_some_and(|search| search.query.like.is_none()) {
            let hint = self.hint();
            self.field.update(cx, |field, _| field.set_hint(hint));
        }
        if asks {
            self.ask_search(false, cx);
        }
    }

    // What the images show.

    /// The model must be in the memory while the user searches, and only then.
    pub(super) fn warm_search(&mut self) {
        let ready = self.sights.scenes.is_some() && self.sights.model.step == Step::Ready;
        let warm = ready && self.search.is_some();
        if warm != self.warm {
            self.warm = warm;
            match warm {
                true => self.engine.warm_search(),
                false => self.engine.cool_search(),
            }
        }
    }

    /// True when the words can describe an image, but the option is off. The
    /// offer does not come back after a "no": the option is in the settings.
    fn offers(&self) -> bool {
        let query = self.search.as_ref().map(|search| &search.query);
        self.engine.has_describer()
            && self.sights.scenes.is_none()
            && !self.declined
            && query.is_some_and(|query| query.description().is_some())
    }

    /// The parts between the blocks, with the number of the block below.
    fn heads(&self) -> Vec<(Head, usize)> {
        let Some(search) = &self.search else {
            return Vec::new();
        };
        let total = search.results.places.len();
        let heads = match search.results.groups {
            Some(groups) => {
                let shows = (groups.shows > 0).then_some((Head::Shows, groups.words));
                let start = groups.words + groups.shows;
                let unsure = (groups.unsure > 0).then_some((Head::Unsure, start));
                let more = (groups.hidden > 0).then_some((Head::More, total));
                [shows, unsure, more]
            }
            None => [self.offers().then_some((Head::Offer, total)), None, None],
        };
        let heads = heads.into_iter().flatten();
        heads.filter(|_| total > 0).collect()
    }

    pub(super) fn bands(&self) -> Bands {
        let mut bands = Bands::NONE;
        for (head, start) in self.heads() {
            bands.push(start, head.height());
        }
        bands
    }

    /// The parts between the blocks, when the grid is at `top`.
    pub(super) fn titles(
        &self,
        top: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let tops = self.grid.band_tops(self.list().len());
        let heads = self.heads().into_iter().zip(tops);
        let heads = heads.map(|((head, _), at)| {
            let content = match head {
                Head::Shows | Head::Unsure => {
                    let title = self.title(Some(head), theme);
                    title.into_any_element()
                }
                Head::More => button("show-unsure", "Show less certain results", theme)
                    .debug_selector(|| "show-unsure".into())
                    .on_click(cx.listener(|this, _, _, cx| this.show_unsure(cx)))
                    .into_any_element(),
                Head::Offer => self.offer(theme, cx).into_any_element(),
            };
            div()
                .absolute()
                .top(px(at - top))
                .left(px(MARGIN))
                .right(px(MARGIN))
                .h(px(head.height()))
                .flex()
                .items_center()
                .text_size(px(13.0))
                .child(content)
                .into_any_element()
        });
        heads.collect()
    }

    /// The name of a group and its number of blocks. The first group has the
    /// blocks with the words.
    fn title(&self, head: Option<Head>, theme: &Theme) -> gpui::Div {
        let search = self.search.as_ref();
        let groups = search.and_then(|search| search.results.groups);
        let groups = groups.unwrap_or_default();
        let (name, count) = match head {
            Some(Head::Shows) => {
                let text = search.and_then(|search| search.query.description());
                let text = text.unwrap_or_default();
                (format!("Looks like “{text}”"), groups.shows)
            }
            Some(_) => ("Less certain".into(), groups.unsure),
            None => ("With these words".into(), groups.words),
        };
        let line = div().min_w_0().flex().gap(px(10.0));
        if count == 0 {
            return line.child(NO_WORDS);
        }
        let name = div()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text)
            .child(SharedString::from(name));
        let number = div().flex_none().text_color(theme.text_muted);
        let number = number.child(plural(count, "block"));
        line.child(name).child(number)
    }

    /// The title of the group that is at the top now.
    fn title_now(&self, theme: &Theme) -> gpui::Div {
        let top = self.scroll_top();
        let tops = self.grid.band_tops(self.list().len());
        let passed = self.heads().into_iter().zip(tops);
        let passed = passed.take_while(|((head, _), at)| *head != Head::More && *at < top);
        self.title(passed.last().map(|((head, _), _)| head), theme)
    }

    fn show_unsure(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            search.query.unsure = true;
            self.ask_search(false, cx);
        }
    }

    /// The results in groups. Only the visible rows are in the window.
    pub(super) fn groups(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.missing = 0;
        let (grid, total) = (self.grid, self.list().len());
        let (mut item, end) = (self.visible.start, self.visible.end);
        let mut rows = Vec::new();
        while item < end {
            let cells = grid.row_with(item, total);
            item = cells.end;
            let top = grid.top_of(cells.start, total);
            let row = self.row(cells, theme, window, cx);
            rows.push(row.absolute().top(px(top)).left_0().w_full());
        }
        if self.thumbs.is_waiting() {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let content = div()
            .relative()
            .w_full()
            .h(px(grid.height(total)))
            .children(rows)
            .children(self.titles(0.0, theme, cx));
        div()
            .id("groups")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll.0.borrow().base_handle)
            .child(content)
    }

    /// Says that Ashlar can look for what the images show.
    fn offer(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (text, back) = (theme.text, theme.background);
        let turn_on = div()
            .id("describe")
            .debug_selector(|| "describe".into())
            .flex_none()
            .px_3()
            .py_1()
            .bg(text)
            .text_color(back)
            .cursor_pointer()
            .hover(|style| style.opacity(0.85))
            .on_click(cx.listener(|this, _, window, cx| this.ask_for_model(window, cx)))
            .child("Turn on…");
        let not_now = button("decline", "Not now", theme)
            .debug_selector(|| "decline".into())
            .tooltip(tip("You can turn it on later in the settings"))
            .on_click(cx.listener(|this, _, _, cx| this.decline_scenes(cx)));
        let words = div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_size(px(14.0))
                    .child("Search for what your images show?"),
            )
            .child(div().truncate().text_color(theme.text_muted).child(
                "Describe an image, and Ashlar finds it, also when the block has no words.",
            ));
        div()
            .debug_selector(|| "offer".into())
            .w_full()
            .px_4()
            .py_3()
            .flex()
            .items_center()
            .gap_4()
            .border_1()
            .border_color(theme.line)
            .child(words)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap_2()
                    .child(not_now)
                    .child(turn_on),
            )
    }

    /// Closes the offer. It does not come back.
    pub(super) fn decline_scenes(&mut self, cx: &mut Context<Self>) {
        self.declined = true;
        self.engine.decline_scenes();
        cx.notify();
    }

    /// Nothing downloads before the answer to this question.
    fn ask_for_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = megabytes(self.engine.model_bytes());
        let which = if self.sync == SyncState::Off {
            "Now these are the images that you saw in Ashlar. For the images of all your \
             channels, turn on the offline copy in the settings."
        } else {
            "Your offline copy is on, so it saves the images of all your channels for this."
        };
        let detail = format!(
            "Ashlar downloads a small AI model once ({size} MB). Then the model must look at each \
             image. This can take some minutes, but you can search during that time.\n\n\
             It works only for offline images. {which}\n\n\
             Your images do not leave this computer. If you turn this off in the settings, Ashlar \
             deletes the model and what it found."
        );
        let yes = format!("Download {size} MB");
        let answer = window.prompt(
            PromptLevel::Info,
            "Find images by description?",
            Some(&detail),
            &[yes.as_str(), "Not Now"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let yes = answer.await == Ok(0);
            let _ = this.update(cx, |this, cx| {
                if !yes {
                    this.decline_scenes(cx);
                } else {
                    this.engine.set_sight(Sight::Scenes, true);
                    let sights = Sights {
                        scenes: Some(Progress::default()),
                        model: Model {
                            step: Step::Loads,
                            total: this.engine.model_bytes(),
                            ..Model::default()
                        },
                        ..this.sights
                    };
                    this.set_sights(sights, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // Images that look alike.

    /// True when the option for similar images is on.
    pub fn finds_similar(&self) -> bool {
        self.sights.alike.is_some()
    }

    pub(super) fn can_like(&self) -> bool {
        self.engine.has_eyes() && self.sidebar.is_some()
    }

    /// The open block, or the result that the keys selected.
    pub(super) fn item_to_like(&self, cx: &App) -> Option<Arc<Item>> {
        let cursor = || self.search.as_ref()?.cursor;
        let index = match self.block_is_open(cx) {
            true => Some(self.at),
            false => cursor(),
        };
        let item = self.item(index?)?;
        (self.can_like() && item.thumb.is_some()).then_some(item)
    }

    pub(super) fn more_like_this(
        &mut self,
        _: &MoreLikeThis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = self.item_to_like(cx) {
            self.like(item, window, cx);
        }
    }

    /// Finds the images that look like this one. The first time, it asks if
    /// Ashlar can look at the images.
    fn like(&mut self, item: Arc<Item>, window: &mut Window, cx: &mut Context<Self>) {
        if self.sights.alike.is_some() {
            return self.show_like(item, window, cx);
        }
        let answer = window.prompt(
            PromptLevel::Info,
            "Find similar images?",
            Some(
                "Ashlar must look at each of your images once. It does this on your Mac, and \
                 nothing goes to the network. The first pass takes some time and power.\n\n\
                 You can turn this off in the settings. Then Ashlar deletes what it found.",
            ),
            &["Turn On", "Not Now"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.engine.set_sight(Sight::Alike, true);
                    this.sights.alike = Some(Progress::default());
                    this.show_like(item, window, cx);
                });
            }
        })
        .detach();
    }

    fn show_like(&mut self, item: Arc<Item>, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_block(cx);
        let scroll = self.scroll_top();
        let old = self.search.take();
        let behind = old.as_ref().map_or(scroll, |old| old.behind);
        self.search = Some(Search {
            query: Query {
                like: Some(item),
                ..Query::default()
            },
            behind,
            before: old.map(|old| (Box::new(old), scroll)),
            ..Search::default()
        });
        self.message = None;
        self.start_list(0.0);
        self.select_in_sidebar(cx);
        let query = self.search.as_ref().map(|search| search.query.clone());
        self.show_query(&query.unwrap_or_default(), cx);
        self.ask_search(true, cx);
        self.open_search(&OpenSearch, window, cx);
    }

    /// The small image in the field.
    pub(super) fn like_job(&self) -> Option<ThumbJob> {
        let like = self.search.as_ref()?.query.like.as_ref()?;
        let url = like.thumb.as_ref()?.url.clone();
        let (key, px) = (ThumbKey::new(&url), self.px);
        self.thumbs.needs(key).then_some(ThumbJob { key, url, px })
    }

    /// True when a block with the mouse on it shows "More like this".
    pub(super) fn has_like(&self, item: &Item) -> bool {
        self.can_like()
            && !self.is_selecting()
            && (self.search.is_some() || self.finds_similar())
            && self.grid.cell >= LIKE_CELL
            && item.is_block()
            && item.thumb.is_some()
    }

    pub(super) fn set_over(&mut self, index: usize, over: bool, cx: &mut Context<Self>) {
        let next = over.then_some(index);
        if over || self.over == Some(index) {
            self.over = next;
            cx.notify();
        }
    }

    /// Shows when the mouse is over an image. Only the block below the mouse
    /// has this button: one in each block makes the scroll slower.
    pub(super) fn like_button(
        &self,
        index: usize,
        item: &Arc<Item>,
        image: Option<Rect>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let image = image.filter(|_| self.over == Some(index) && self.has_like(item))?;
        let item = item.clone();
        let line = theme.line_hover;
        let button = div()
            .id("like")
            .debug_selector(|| format!("like-{index}"))
            .px_2()
            .py_1()
            .bg(rgb(0x000000))
            .text_color(rgb(0xFFFFFF))
            .text_size(px(12.0))
            .border_1()
            .border_color(rgb(0x000000))
            .hover(move |style| style.border_color(line))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.like(item.clone(), window, cx);
            }))
            .child("More like this");
        let place = div()
            .absolute()
            .left_0()
            .w(px(self.grid.cell))
            .top(px(image.top))
            .h(px(image.height - 8.0))
            .flex()
            .justify_center()
            .items_end()
            .invisible()
            // A scroll moves the block away from the mouse.
            .group_hover("block", |style| style.visible())
            .child(control(button));
        Some(place)
    }

    /// The keys go from the field to the first block, and between the blocks.
    pub(super) fn move_cursor(
        &mut self,
        columns: isize,
        rows: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let in_field = self.field.focus_handle(cx).is_focused(window);
        let (first, grid) = (self.visible.start, self.grid);
        let Some(search) = &mut self.search else {
            return;
        };
        let count = search.results.places.len();
        if count == 0 {
            return;
        }
        let next = match search.cursor {
            Some(cursor) if !in_field && rows == 0 => cursor.checked_add_signed(columns),
            Some(cursor) if !in_field => grid.below(cursor, rows, count),
            Some(cursor) if search.with_keys => Some(cursor),
            // The grid has the keys after a click or a scroll.
            _ => Some(first),
        };
        let Some(next) = next else {
            // Up from the first row.
            if rows < 0 {
                window.focus(&self.field.focus_handle(cx), cx);
            }
            return;
        };
        if next >= count {
            return;
        }
        (search.cursor, search.with_keys) = (Some(next), true);
        window.focus(&self.focus, cx);
        self.reveal(next);
        cx.notify();
    }

    pub(super) fn open_result(&mut self, cx: &mut Context<Self>) {
        let cursor = self.search.as_ref().and_then(|search| search.cursor);
        if let Some(cursor) = cursor {
            self.open_block(cursor, cx);
        }
    }

    /// The keys go on from this block.
    pub(super) fn set_cursor(&mut self, index: usize) {
        if let Some(search) = &mut self.search {
            search.with_keys &= search.cursor.is_some();
            search.cursor = Some(index);
        }
    }

    pub(super) fn click_result(&mut self) {
        if let Some(search) = &mut self.search {
            search.with_keys = false;
        }
    }

    // The parts on the screen.

    /// The title bar of the search.
    pub(super) fn search_header(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let like = self.like_mark(theme, cx);
        let search = self.search.as_ref();
        let text = theme.text;
        let has_any = search.is_some_and(|search| search.query != Query::default());
        let clear = has_any.then(|| {
            div()
                .id("clear-search")
                .debug_selector(|| "clear-search".into())
                .flex_none()
                .cursor_pointer()
                .text_color(theme.text_muted)
                .hover(move |style| style.text_color(text))
                .on_click(cx.listener(|this, _, window, cx| this.clear_search(window, cx)))
                .child("Clear all")
        });
        let has_focus = theme.line_hover;
        let field = div()
            .w_full()
            .h(px(30.0))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .border_1()
            .border_color(has_focus)
            .bg(theme.sidebar)
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.field.focus_handle(cx), cx);
                    // Without this, the grid takes the keys.
                    window.prevent_default();
                }),
            )
            .child(icon(tools::LENS, 14.0, theme.text_muted))
            .children(like)
            .child(div().flex_1().min_w_0().child(self.field.clone()))
            .children(clear);
        let arena = div()
            .id("search-arena")
            .debug_selector(|| "search-arena".into())
            .cursor_pointer()
            .text_color(theme.text_muted)
            .hover(move |style| style.text_color(text))
            .tooltip(tip_for(
                "Search for these words in all of Are.na",
                SearchArena,
            ))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(SearchArena), cx))
            .child("All of Are.na");
        let close = div()
            .id("close-search")
            .debug_selector(|| "close-search".into())
            .flex()
            .gap_1()
            .cursor_pointer()
            .text_color(theme.text_muted)
            .hover(move |style| style.text_color(text))
            .on_click(cx.listener(|this, _, _, cx| this.close_search(cx)))
            .child("Close")
            .child(div().opacity(0.7).child("Esc"));
        div()
            .h(px(HEADER))
            .flex_none()
            .pl(px(self.header_left()))
            .pr(px(MARGIN))
            .flex()
            .items_center()
            .gap_4()
            .text_size(px(13.0))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_title))
            .children(self.header_tools(theme))
            .child(control(field).flex_1().min_w_0())
            .child(control(arena))
            .child(control(close))
    }

    /// The image that the results look like.
    fn like_mark(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let like = self.search.as_ref()?.query.like.clone()?;
        let key = like.thumb.as_ref().map(|thumb| ThumbKey::new(&thumb.url));
        let image = key.and_then(|key| self.thumbs.draw(key));
        let name = like.title.as_ref().filter(|title| !title.is_empty());
        let name = name.map_or("Similar images".into(), |name| format!("Similar to {name}"));
        let text = theme.text;
        let remove = div()
            .id("remove-like")
            .debug_selector(|| "remove-like".into())
            .px_1()
            .cursor_pointer()
            .text_color(theme.text_muted)
            .hover(move |style| style.text_color(text))
            .on_click(cx.listener(|this, _, _, cx| {
                this.filter(|query| query.like = None, cx);
                let hint = this.hint();
                this.field.update(cx, |field, _| field.set_hint(hint));
            }))
            .child("×");
        let mark = div()
            .debug_selector(|| "like".into())
            .flex_none()
            .h(px(22.0))
            .mr_2()
            .pl(px(3.0))
            .flex()
            .items_center()
            .gap_2()
            .bg(theme.line)
            .children(image.map(|image| {
                let image = gpui::img(gpui::ImageSource::Render(image));
                image
                    .w(px(24.0))
                    .h(px(16.0))
                    .object_fit(gpui::ObjectFit::Cover)
            }))
            .child(
                div()
                    .max_w(px(180.0))
                    .truncate()
                    .child(SharedString::from(name)),
            )
            .child(remove);
        Some(mark)
    }

    /// The filters, and the number of blocks.
    pub(super) fn search_bars(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let search = self.search.as_ref()?;
        let query = &search.query;
        let filter = |id: &'static str, on: bool| choice(id, on, theme);
        let types = TYPES.map(|(name, kind)| {
            let on = query.kind == kind;
            filter(name, on)
                .px(px(10.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter(|query| query.kind = kind.filter(|_| !on), cx);
                }))
                .child(name)
        });
        let shapes = SHAPES.map(|(name, shape, width, height)| {
            let on = query.shape == Some(shape);
            let line = if on {
                theme.background
            } else {
                theme.text_muted
            };
            filter(name, on)
                .w(px(30.0))
                .tooltip(tip(format!("Only {} images", name.to_lowercase())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter(|query| query.shape = (!on).then_some(shape), cx);
                }))
                .child(
                    div()
                        .w(px(width))
                        .h(px(height))
                        .border_1()
                        .border_color(line),
                )
        });
        let colors = COLORS.map(|(color, look)| {
            let on = query.color == Some(color);
            let (text, line) = (theme.text, theme.line_hover);
            div()
                .id(color.name())
                .debug_selector(|| format!("filter-{}", color.name()))
                .flex_none()
                .size(px(26.0))
                .p(px(3.0))
                .rounded_full()
                .border_2()
                .border_color(if on { text } else { theme.background })
                .when(!on, |button| button.hover(move |s| s.border_color(line)))
                .cursor_pointer()
                .tooltip(tip(format!("Images with much {}", color.name())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter(|query| query.color = (!on).then_some(color), cx);
                }))
                .child(div().size_full().rounded_full().bg(rgb(look)))
        });
        let only = self.channel_of(query, cx);
        let name = only.map(|channel| channel.title.clone().unwrap_or_default());
        let name = name.map_or("All channels".into(), SharedString::from);
        let line = theme.line_hover;
        let channel = div()
            .id("search-channel")
            .debug_selector(|| "search-channel".into())
            .flex_none()
            .h(px(26.0))
            .max_w(px(220.0))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .border_1()
            .border_color(theme.line)
            .hover(move |style| style.border_color(line))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.pick_channel(window, cx)))
            .children(only.map(|channel| dot(channel.visibility, theme)))
            .child(div().min_w_0().truncate().child(name))
            .child(div().text_color(theme.text_muted).child("▾"));
        let filters = div()
            .id("filters")
            .h(px(FILTERS))
            .flex_none()
            .w_full()
            // In line with the text of the first button.
            .pl(px(MARGIN - 10.0))
            .pr(px(MARGIN - 6.0))
            .overflow_x_scroll()
            .flex()
            .items_center()
            .gap_4()
            .child(div().flex_none().flex().children(types))
            .child(channel)
            .child(div().flex_none().flex().children(shapes))
            .child(div().flex_1())
            .child(div().flex_none().flex().gap(px(2.0)).children(colors));
        let right = self.message.clone().unwrap_or(search.order().into());
        let has_groups = search.results.groups.is_some() && !self.list().is_empty();
        let left = match count(search) {
            Some(_) if has_groups => Some(self.title_now(theme)),
            None if search.answered && self.offers() => Some(div().child(NO_WORDS)),
            text => text.map(|text| div().child(text)),
        };
        let count = div()
            .h(px(COUNT))
            .flex_none()
            .px(px(MARGIN))
            .flex()
            .gap_4()
            .text_color(theme.text_muted)
            .children(left.map(|left| left.max_w(relative(0.6)).flex_none()))
            .children(self.not_all(search, theme))
            .child(div().flex_1())
            .child(div().flex_none().child(right));
        let bars = div()
            .flex_none()
            .text_size(px(13.0))
            // The keys stay where they are.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(filters)
            .child(count);
        Some(bars)
    }

    fn channel_of<'a>(&self, query: &Query, cx: &'a App) -> Option<&'a Item> {
        let sidebar = self.sidebar.as_ref()?;
        let slug = query.channel.as_ref()?;
        let mut channels = sidebar.read(cx).channels().iter();
        channels.find(|channel| channel.slug.as_ref() == Some(slug))
    }

    /// The search does not know all images or all blocks.
    fn not_all(&self, search: &Search, theme: &Theme) -> Option<impl IntoElement + use<>> {
        let query = &search.query;
        let words = query.has_words();
        let is_new = |looks: &Progress| looks.done < looks.total;
        let looks = match query.like {
            Some(_) => self.sights.alike.filter(is_new),
            None if !words => None,
            None => {
                let scenes = self.sights.scenes.filter(is_new);
                scenes.or(self.sights.words.filter(is_new))
            }
        };
        let model = self.sights.model;
        let looks = match (looks, model.step) {
            (_, Step::Loads) if words && query.like.is_none() => {
                let (done, total) = (megabytes(model.done), megabytes(model.total));
                Some(format!("Ashlar downloads the model: {done} of {total} MB."))
            }
            (_, Step::NoConnection | Step::NoSpace(_) | Step::Broken) if words => {
                Some("The model for descriptions did not arrive.".into())
            }
            (Some(Progress { done, total }), _) if self.sights.paused => Some(format!(
                "The work has a pause. Ashlar looked at {done} of {total} images."
            )),
            (Some(Progress { done, total }), _) => Some(format!(
                "Ashlar looked at {done} of {total} images. More results can come."
            )),
            (None, _) => None,
        };
        let text = match &self.sync {
            _ if looks.is_some() => looks.as_deref().unwrap_or_default(),
            SyncState::Off => "Only in what you opened before. The offline copy has all.",
            SyncState::Copies {
                part: Part::Blocks, ..
            } => "The offline copy is not complete, so there can be more.",
            _ => return None,
        };
        let color = theme.text;
        let note = div()
            .id("not-all")
            .debug_selector(|| "not-all".into())
            .min_w_0()
            .truncate()
            .cursor_pointer()
            .hover(move |style| style.text_color(color))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx))
            .child(SharedString::from(text.to_owned()));
        Some(note)
    }

    /// In place of the grid, when no block matches.
    pub(super) fn no_results(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let search = self.search.as_ref().filter(|search| search.answered)?;
        if self.offers() {
            let offer = div().absolute().top_0().left_0().w_full().px(px(MARGIN));
            let offer = offer.h(px(OFFER)).flex().items_center();
            let offer = offer.text_size(px(13.0)).child(self.offer(theme, cx));
            return Some(offer.into_any_element());
        }
        let all = search.query.is_empty();
        let text = if all {
            "The blocks of your channels are not on this computer"
        } else if search.query.like.is_some() {
            "No other image looks like this"
        } else if search.results.groups.is_some() {
            "No block has these words, and no image looks like this"
        } else {
            "No block has all of this"
        };
        let next = if all {
            button("search-copy", "Settings of the offline copy", theme)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx))
        } else {
            button("search-again", "Clear all", theme)
                .on_click(cx.listener(|this, _, window, cx| this.clear_search(window, cx)))
        };
        let panel = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_4()
            .child(div().text_size(px(17.0)).child(text))
            .child(next.text_size(px(13.0)));
        Some(panel.into_any_element())
    }

    /// The channel of a result, below its title.
    pub(super) fn result_channel(
        &self,
        index: usize,
        sides: Sides,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let place = self.search.as_ref()?.place(index)?;
        let (slug, text) = (place.slug.clone(), theme.text);
        let more = (place.others > 0).then(|| {
            let more = div().flex_none().child(format!("+{}", place.others));
            more.debug_selector(|| format!("more-{index}"))
        });
        let line = div()
            .id("result-channel")
            .debug_selector(|| format!("result-channel-{index}"))
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .hover(move |style| style.text_color(text))
            .on_click(cx.listener(move |this, _, _, cx| this.open(slug.clone(), cx)))
            .child(dot(place.visibility, theme))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(place.channel.clone())),
            )
            .children(more);
        // A click on the channel is not a click on the block.
        let line = div()
            .max_w_full()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(line);
        Some(cell::below(sides).flex().justify_center().child(line))
    }

    /// What is over the image of a result: its type, and the cursor.
    pub(super) fn over_result(
        &self,
        index: usize,
        image: Option<Rect>,
        theme: &Theme,
        window: &Window,
    ) -> Vec<AnyElement> {
        let Some(search) = &self.search else {
            return Vec::new();
        };
        let kind = search.place(index).map(|place| place.kind);
        let name = match kind {
            Some(Type::Gif) => Some("GIF"),
            Some(Type::Video) => Some("Video"),
            Some(Type::Sound) => Some("Sound"),
            Some(Type::File) => Some("File"),
            _ => None,
        };
        let badge = name.zip(image).map(|(name, image)| {
            let badge = div()
                .absolute()
                .left(px(image.left + 6.0))
                .top(px(image.top + 6.0))
                .px(px(6.0))
                .bg(rgb(0x000000))
                .text_color(rgb(0xFFFFFF))
                .text_size(px(11.0))
                .line_height(px(18.0))
                .child(name);
            badge.into_any_element()
        });
        let shows = search.with_keys && search.cursor == Some(index);
        let ring = (shows && self.focus.is_focused(window)).then(|| {
            // The inner line shows on an image with the color of the outer one.
            let inner = div().size_full().border_1().border_color(theme.background);
            let ring = div()
                .absolute()
                .top_0()
                .left_0()
                .size(px(self.grid.cell))
                .border_2()
                .border_color(theme.text)
                .child(inner);
            ring.debug_selector(|| format!("cursor-{index}"))
                .into_any_element()
        });
        badge.into_iter().chain(ring).collect()
    }
}

fn count(search: &Search) -> Option<String> {
    let (blocks, channels) = (search.results.places.len(), search.results.channels);
    let (blocks_text, channels) = (plural(blocks, "block"), plural(channels, "channel"));
    (blocks > 0).then(|| format!("{blocks_text} in {channels}"))
}

fn dot(visibility: ashlar_core::Visibility, theme: &Theme) -> gpui::Div {
    let color = theme.channel(visibility);
    div().flex_none().size(px(7.0)).bg(color)
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use ashlar_core::Groups;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    const SEARCH: &str = if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    };

    /// The results with these blocks, for the last search.
    fn answer(browser: &Entity<Browser>, ids: Range<u64>, cx: &mut VisualTestContext) {
        answer_with(browser, ids, None, cx);
    }

    fn answer_with(
        browser: &Entity<Browser>,
        ids: Range<u64>,
        groups: Option<Groups>,
        cx: &mut VisualTestContext,
    ) {
        let number = browser.read_with(cx, |b, _| b.search.as_ref().unwrap().number);
        let place = |id: u64| Place {
            kind: Type::Gif,
            slug: format!("c{}", id % 3).into(),
            page: 2,
            channel: format!("Channel {}", id % 3).into(),
            visibility: ashlar_core::Visibility::Closed,
            others: 0,
        };
        let block = |id| Arc::new(item(id, Kind::Image));
        let results = Results {
            list: ChannelState::of(ids.clone().map(block).collect()),
            places: ids.map(place).collect(),
            channels: 3,
            groups,
        };
        give(browser, Event::Results { number, results }, cx);
    }

    fn query(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Option<Query> {
        browser.read_with(cx, |b, _| Some(b.search.as_ref()?.query.clone()))
    }

    fn cursor(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Option<usize> {
        browser.read_with(cx, |b, _| b.search.as_ref()?.cursor)
    }

    fn press(name: &'static str, cx: &mut VisualTestContext) {
        let bounds = cx.debug_bounds(name).expect(name);
        cx.simulate_click(bounds.center(), Modifiers::default());
    }

    #[gpui::test]
    fn a_selection_takes_the_keys_from_the_field(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill(&browser, 5, cx);
        cx.simulate_keystrokes(SEARCH);
        cx.simulate_input("wall");
        answer(&browser, 100..110, cx);
        let at = cx.debug_bounds("block-1").unwrap().center();
        cx.simulate_mouse_move(at, None, Modifiers::default());
        // The boxes, because a click on a block takes the keys too.
        press("select-1", cx);
        press("select-2", cx);
        let count =
            |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.selection.keys.len());
        assert_eq!(count(cx), 2);
        // The field does not show now, so the keys are for the blocks.
        cx.simulate_keystrokes("k");
        assert_eq!(query(&browser, cx).unwrap().text, "wall");
        assert!(browser.read_with(cx, |b, _| b.links.picker.is_some()));
        cx.simulate_keystrokes("escape");
        assert_eq!(count(cx), 2);
        // Another search is about other blocks.
        cx.simulate_keystrokes(SEARCH);
        assert_eq!(count(cx), 0);
        cx.simulate_input("s");
        assert_eq!(query(&browser, cx).unwrap().text, "s");
    }

    #[gpui::test]
    fn the_keys_go_from_the_field_to_a_block_and_back(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill(&browser, 500, cx);
        cx.simulate_keystrokes("space");
        let top = browser.read_with(cx, |b, _| b.scroll_top());
        assert!(top > 0.0);

        cx.simulate_keystrokes(SEARCH);
        cx.simulate_input("dry wall");
        assert_eq!(query(&browser, cx).unwrap().text, "dry wall");
        answer(&browser, 0..40, cx);
        assert_eq!(browser.read_with(cx, |b, _| b.scroll_top()), 0.0);
        let columns = browser.read_with(cx, |b, _| b.grid.columns);
        cx.simulate_keystrokes("down");
        assert_eq!(cursor(&browser, cx), Some(0));
        assert!(cx.debug_bounds("cursor-0").is_some());
        cx.simulate_keystrokes("right down left");
        assert_eq!(cursor(&browser, cx), Some(columns));

        // The block opens, and the grid follows it.
        cx.simulate_keystrokes("enter right");
        assert_eq!(shown(&browser, cx), Some(columns as u64 + 1));
        cx.simulate_keystrokes("escape");
        assert_eq!(shown(&browser, cx), None);
        assert_eq!(cursor(&browser, cx), Some(columns + 1));

        // Up from the first row, the field has the keys again.
        cx.simulate_keystrokes("up up");
        cx.simulate_input("s");
        assert_eq!(query(&browser, cx).unwrap().text, "dry walls");
        cx.simulate_keystrokes("escape");
        assert_eq!(query(&browser, cx), None);
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
        let now = browser.read_with(cx, |b, _| b.scroll_top());
        assert!((now - top).abs() < 1.0, "{now} {top}");
        // The keys are not lost with the field.
        cx.simulate_keystrokes("home");
        assert_eq!(browser.read_with(cx, |b, _| b.scroll_top()), 0.0);
    }

    #[gpui::test]
    fn the_cursor_stays_in_the_results(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.simulate_keystrokes(SEARCH);
        cx.simulate_keystrokes("down enter");
        assert_eq!((cursor(&browser, cx), shown(&browser, cx)), (None, None));
        let columns = browser.read_with(cx, |b, _| b.grid.columns);
        // The last row has one block.
        answer(&browser, 0..columns as u64 + 1, cx);
        cx.simulate_keystrokes("down right down");
        assert_eq!(cursor(&browser, cx), Some(columns));
        cx.simulate_keystrokes("down right");
        assert_eq!(cursor(&browser, cx), Some(columns));
        // The same query with other data keeps a place that is still there.
        browser.update(cx, |b, cx| b.ask_search(false, cx));
        answer(&browser, 0..40, cx);
        assert_eq!(cursor(&browser, cx), Some(columns));
        browser.update(cx, |b, cx| b.ask_search(false, cx));
        answer(&browser, 0..1, cx);
        assert_eq!(cursor(&browser, cx), None);
    }

    #[gpui::test]
    fn each_group_of_the_results_has_a_title(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.simulate_keystrokes(SEARCH);
        cx.simulate_input("red gate");
        let groups = Groups {
            words: 1,
            shows: 2,
            unsure: 0,
            hidden: 9,
        };
        answer_with(&browser, 0..3, Some(groups), cx);
        let place = |index: usize, cx: &mut VisualTestContext| {
            let name = ["result-channel-0", "result-channel-1", "result-channel-2"][index];
            let bounds = cx.debug_bounds(name).unwrap();
            (bounds.center().x.as_f32(), bounds.center().y.as_f32())
        };
        let [first, second, third] = [0, 1, 2].map(|index| place(index, cx));
        let row = browser.read_with(cx, |b, _| b.row_height());
        assert!((second.1 - first.1 - row - TITLE).abs() < 1.0, "{second:?}");
        assert!((second.0 - first.0).abs() < 1.0 && third.0 > second.0);
        assert_eq!(third.1, second.1);

        // The keys go from one group to the next one.
        cx.simulate_keystrokes("down down right");
        assert_eq!(cursor(&browser, cx), Some(2));
        cx.simulate_keystrokes("up");
        assert_eq!(cursor(&browser, cx), Some(0));

        // A zoom starts from the same places.
        browser.update(cx, |b, cx| b.zoom_step(-1, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("moving").is_some());
        let top = browser.read_with(cx, |b, _| b.scroll_top());
        assert_eq!((place(0, cx).1, top), (first.1, 0.0));
        wait_for_zoom(&browser, cx);

        press("show-unsure", cx);
        assert!(query(&browser, cx).unwrap().unsure);
        let all = Groups {
            unsure: 9,
            hidden: 0,
            ..groups
        };
        answer_with(&browser, 0..12, Some(all), cx);
        assert!(cx.debug_bounds("show-unsure").is_none());
        // Another text starts again with the certain ones.
        cx.simulate_keystrokes(SEARCH);
        cx.simulate_input("x");
        assert!(!query(&browser, cx).unwrap().unsure);
    }

    struct NoModel;

    impl ashlar_core::Describer for NoModel {
        fn version(&self) -> u32 {
            1
        }
        fn files(&self) -> &'static [ashlar_core::ModelFile] {
            &[ashlar_core::ModelFile {
                path: "a",
                bytes: 197_000_000,
                sha256: "",
            }]
        }
        fn image(&self, _: &std::path::Path, _: &[u8]) -> Result<Vec<f32>, String> {
            Err("no model".into())
        }
        fn text(&self, _: &std::path::Path, _: &[i32; 64]) -> Result<Vec<f32>, String> {
            Err("no model".into())
        }
    }

    #[gpui::test]
    fn a_search_with_words_offers_the_descriptions(cx: &mut TestAppContext) {
        let (browser, cx) = window_of(|config| config.describer = Some(Box::new(NoModel)), cx);
        sign_in(&browser, cx);
        let is_on =
            |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.sights.scenes.is_some());
        cx.simulate_keystrokes(SEARCH);
        answer(&browser, 0..3, cx);
        assert!(cx.debug_bounds("offer").is_none());
        // Without a result, and below some results.
        cx.simulate_input("red gate");
        answer(&browser, 0..0, cx);
        assert!(cx.debug_bounds("offer").is_some());
        answer(&browser, 0..3, cx);
        let offer = cx.debug_bounds("offer").unwrap();
        assert!(offer.top() > cx.debug_bounds("result-channel-0").unwrap().bottom());

        // A "no" closes the offer, and only the settings have the option then.
        let again = |cx: &mut VisualTestContext| {
            assert!(cx.debug_bounds("offer").is_none() && !is_on(cx));
            browser.update(cx, |b, cx| {
                b.declined = false;
                cx.notify();
            });
            cx.run_until_parked();
        };
        press("decline", cx);
        cx.run_until_parked();
        again(cx);
        press("describe", cx);
        cx.simulate_prompt_answer("Not Now");
        cx.run_until_parked();
        again(cx);
        press("describe", cx);
        cx.simulate_prompt_answer("Download 197 MB");
        cx.run_until_parked();
        assert!(is_on(cx));
        assert!(cx.debug_bounds("offer").is_none());
        assert!(cx.debug_bounds("not-all").is_some());

        // The settings show the state of the model.
        cx.dispatch_action(OpenSettings);
        cx.run_until_parked();
        assert!(cx.debug_bounds("stop-scenes").is_some());
        let model = |step| Model {
            step,
            done: 86_000_000,
            total: 197_000_000,
        };
        let give_state = |step, done, cx: &mut VisualTestContext| {
            let sights = Sights {
                scenes: Some(Progress { done, total: 9 }),
                model: model(step),
                ..Sights::default()
            };
            give(&browser, Event::Sights(sights), cx);
        };
        for step in [Step::NoConnection, Step::NoSpace(5), Step::Broken] {
            give_state(step, 0, cx);
            assert!(cx.debug_bounds("fetch-model").is_some(), "{step:?}");
        }
        give_state(Step::Ready, 3, cx);
        assert!(cx.debug_bounds("pause-scenes").is_some());
        give_state(Step::Ready, 9, cx);
        assert!(cx.debug_bounds("pause-scenes").is_none());
        assert!(cx.debug_bounds("scenes").is_some());
    }

    #[gpui::test]
    fn late_results_do_not_show(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.simulate_keystrokes(SEARCH);
        answer(&browser, 0..9, cx);
        cx.simulate_input("a");
        let number = browser.read_with(cx, |b, _| b.search.as_ref().unwrap().number);
        let results = Results::default();
        let late = Event::Results {
            number: number - 1,
            results,
        };
        give(&browser, late, cx);
        assert_eq!(browser.read_with(cx, |b, _| b.list().len()), 9);
        cx.simulate_keystrokes("escape");
        let results = Results::default();
        give(&browser, Event::Results { number, results }, cx);
        assert_eq!(query(&browser, cx), None);
    }

    #[gpui::test]
    fn a_result_goes_out_of_its_channel(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        let (remove, undo) = if cfg!(target_os = "macos") {
            ("cmd-backspace", "cmd-z")
        } else {
            ("delete", "ctrl-z")
        };
        sign_in(&browser, cx);
        cx.simulate_keystrokes(SEARCH);
        answer(&browser, 100..104, cx);
        cx.simulate_keystrokes("down right");
        let last = |cx: &mut VisualTestContext| {
            browser.read_with(cx, |b, _| {
                let note = b.note.as_ref().map(|note| note.text());
                (note.unwrap_or_default(), b.search.as_ref().unwrap().number)
            })
        };
        let (_, before) = last(cx);
        cx.simulate_keystrokes(remove);
        let (text, number) = last(cx);
        assert_eq!(text, "Removed from Channel 2");
        // The engine gives new results, without the block.
        assert!(number > before);
        let result = Ok(());
        give(&browser, Event::Unlinked { number: 1, result }, cx);
        assert!(last(cx).1 > number);
        cx.simulate_keystrokes(undo);
        assert_eq!(last(cx).0, "Put back into Channel 2");
        // An open block goes on with the next result.
        cx.simulate_keystrokes("enter");
        assert_eq!(shown(&browser, cx), Some(101));
        cx.simulate_keystrokes(remove);
        answer(&browser, 102..104, cx);
        assert_eq!(shown(&browser, cx), Some(103));
        cx.simulate_keystrokes(remove);
        answer(&browser, 102..103, cx);
        assert_eq!(shown(&browser, cx), Some(102));
        cx.simulate_keystrokes(remove);
        answer(&browser, 0..0, cx);
        assert!(!browser.read_with(cx, |b, cx| b.block_is_open(cx)));
    }

    #[gpui::test]
    fn the_open_channel_has_a_filter(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        let filter = if cfg!(target_os = "macos") {
            "cmd-shift-f"
        } else {
            "ctrl-shift-f"
        };
        sign_in(&browser, cx);
        let channel = |cx: &mut VisualTestContext| {
            browser.read_with(cx, |b, _| Some(b.search.as_ref()?.query.channel.clone()))
        };
        // The search does not have the channels of other people.
        paste("some-channel", cx);
        fill(&browser, 50, cx);
        assert!(cx.debug_bounds("tool-filter").is_none());
        cx.simulate_keystrokes(filter);
        assert_eq!(channel(cx), None);

        paste("c3", cx);
        fill(&browser, 50, cx);
        press("tool-filter", cx);
        assert_eq!(channel(cx), Some(Some("c3".into())));
        assert!(browser.read_with(cx, |b, _| b.block_order() == BlockOrder::Channel));
        // The field has the keys.
        cx.simulate_input("red");
        let text = browser.read_with(cx, |b, _| b.search.as_ref().unwrap().query.text.clone());
        assert_eq!(text, "red");
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("c3"));
        // In a search of all channels, the key selects this channel.
        cx.simulate_keystrokes(SEARCH);
        assert_eq!(channel(cx), Some(None));
        cx.simulate_keystrokes(filter);
        assert_eq!(channel(cx), Some(Some("c3".into())));
    }

    #[gpui::test]
    fn the_filters_keep_the_keys_in_the_field(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.simulate_keystrokes(SEARCH);
        cx.simulate_input("wa");
        for name in ["filter-GIFs", "filter-Tall", "filter-blue"] {
            press(name, cx);
        }
        cx.simulate_input("ll");
        let all = Query {
            text: "wall".into(),
            kind: Some(Type::Gif),
            channel: None,
            shape: Some(Shape::Tall),
            color: Some(Color::Blue),
            ..Query::default()
        };
        assert_eq!(query(&browser, cx).unwrap(), all);
        // The same buttons turn the filters off.
        press("filter-Tall", cx);
        press("filter-blue", cx);
        press("filter-All", cx);
        let text = Query {
            text: "wall".into(),
            ..Query::default()
        };
        assert_eq!(query(&browser, cx).unwrap(), text);
        press("filter-Files", cx);
        press("clear-search", cx);
        assert_eq!(query(&browser, cx).unwrap(), Query::default());
        assert!(cx.debug_bounds("clear-search").is_none());
        cx.simulate_input("b");
        assert_eq!(query(&browser, cx).unwrap().text, "b");
    }

    #[gpui::test]
    fn the_palette_selects_the_channel_of_the_filter(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.simulate_keystrokes(SEARCH);
        press("search-channel", cx);
        cx.simulate_input("channel 12");
        cx.simulate_keystrokes("enter");
        let channel = query(&browser, cx).unwrap().channel;
        assert_eq!(channel.as_deref(), Some("c12"));
        // The channel did not open, and the field has the keys.
        assert_eq!(slug(&browser, cx), None);
        cx.simulate_input("a");
        assert_eq!(query(&browser, cx).unwrap().text, "a");
        press("search-channel", cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(query(&browser, cx).unwrap().channel, None);
    }

    #[gpui::test]
    fn the_channel_of_a_result_opens_and_back_returns(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        cx.simulate_keystrokes(SEARCH);
        cx.simulate_input("wall");
        answer(&browser, 0..40, cx);
        press("result-channel-1", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c1"));
        assert_eq!((query(&browser, cx), shown(&browser, cx)), (None, None));

        // Another search does not change the text of the first one.
        cx.simulate_keystrokes(SEARCH);
        cx.simulate_input("other");
        cx.simulate_keystrokes("escape escape");
        assert_eq!(query(&browser, cx).unwrap().text, "wall");
        assert_eq!(browser.read_with(cx, |b, _| b.list().len()), 40);
        cx.simulate_keystrokes(SEARCH);
        cx.simulate_input("stone");
        assert_eq!(query(&browser, cx).unwrap().text, "stone");
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
        assert_eq!(query(&browser, cx), None);
    }

    #[gpui::test]
    fn a_result_knows_its_page_and_its_channel(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.simulate_keystrokes(SEARCH);
        answer(&browser, 0..9, cx);
        let job = browser.read_with(cx, |b, _| b.job(4, b.list().item(4).unwrap()));
        assert_eq!((&*job.slug, job.page, job.id), ("c1", 2, 4));
        // The open block is not in the new results.
        cx.simulate_keystrokes("down enter");
        assert_eq!(shown(&browser, cx), Some(0));
        browser.update(cx, |b, cx| b.ask_search(false, cx));
        answer(&browser, 5..9, cx);
        assert_eq!(shown(&browser, cx), None);
        assert!(query(&browser, cx).is_some());
    }

    #[gpui::test]
    fn the_search_needs_an_account(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        give(&browser, Event::Guest, cx);
        cx.simulate_keystrokes(SEARCH);
        assert_eq!(query(&browser, cx), None);
        assert!(browser.read_with(cx, |b, _| b.message.is_some()));
        sign_in(&browser, cx);
        cx.simulate_keystrokes(SEARCH);
        cx.simulate_input("private");
        answer(&browser, 0..9, cx);
        give(&browser, Event::SignedOut, cx);
        assert_eq!(query(&browser, cx), None);
        assert_eq!(browser.read_with(cx, |b, _| b.list().len()), 0);
    }

    /// The UI does not know what the system sees.
    struct Blind;

    impl ashlar_core::Eyes for Blind {
        fn version(&self) -> u32 {
            1
        }
        fn print(&self, _: &[u8]) -> Result<Vec<f32>, String> {
            Err(String::new())
        }
        fn words(&self, _: &[u8]) -> Result<String, String> {
            Err(String::new())
        }
    }

    const LIKE: &str = if cfg!(target_os = "macos") {
        "cmd-l"
    } else {
        "ctrl-l"
    };

    fn like(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Option<u64> {
        query(browser, cx)?.like.map(|item| item.id)
    }

    fn sights(alike: Option<(usize, usize)>) -> Event {
        let alike = alike.map(|(done, total)| Progress { done, total });
        Event::Sights(Sights {
            alike,
            ..Sights::default()
        })
    }

    #[gpui::test]
    fn the_first_search_for_similar_images_asks(cx: &mut TestAppContext) {
        let (browser, cx) = window_with(Some(Box::new(Blind)), cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Text, Kind::Image], 2, 1, cx);
        // A text has no image.
        browser.update(cx, |b, cx| b.open_block(0, cx));
        cx.simulate_keystrokes(LIKE);
        assert!(!cx.has_pending_prompt());
        cx.simulate_keystrokes("right");
        assert_eq!(shown(&browser, cx), Some(101));
        cx.simulate_keystrokes(LIKE);
        cx.simulate_prompt_answer("Not Now");
        cx.run_until_parked();
        assert_eq!(like(&browser, cx), None);
        cx.simulate_keystrokes(LIKE);
        cx.simulate_prompt_answer("Turn On");
        cx.run_until_parked();
        assert_eq!((like(&browser, cx), shown(&browser, cx)), (Some(101), None));
        assert!(cx.debug_bounds("like").is_some());

        // The filters and the words go together with the image.
        give(&browser, sights(Some((1, 9))), cx);
        cx.simulate_input("red");
        press("filter-Tall", cx);
        let query = query(&browser, cx).unwrap();
        assert_eq!((&*query.text, query.shape), ("red", Some(Shape::Tall)));
        assert_eq!(like(&browser, cx), Some(101));
        press("remove-like", cx);
        assert_eq!(like(&browser, cx), None);
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
    }

    #[gpui::test]
    fn escape_goes_back_in_a_chain_of_similar_images(cx: &mut TestAppContext) {
        let (browser, cx) = window_with(Some(Box::new(Blind)), cx);
        sign_in(&browser, cx);
        give(&browser, sights(Some((9, 9))), cx);
        cx.simulate_keystrokes(SEARCH);
        cx.simulate_input("wall");
        answer(&browser, 0..9, cx);
        // The button shows with the mouse on the image. The block stays closed.
        let bounds = cx.debug_bounds("result-channel-1").unwrap();
        let image = bounds.center() - point(px(0.0), px(120.0));
        assert!(cx.debug_bounds("like-1").is_none());
        cx.simulate_mouse_move(image, None, Modifiers::default());
        assert!(cx.debug_bounds("like-2").is_none());
        press("like-1", cx);
        assert_eq!((like(&browser, cx), shown(&browser, cx)), (Some(1), None));
        assert_eq!(query(&browser, cx).unwrap().text, "");
        answer(&browser, 4..9, cx);
        cx.simulate_keystrokes("down right");
        cx.simulate_keystrokes(LIKE);
        assert_eq!(like(&browser, cx), Some(5));

        cx.simulate_keystrokes("escape");
        assert_eq!(like(&browser, cx), Some(1));
        assert_eq!(browser.read_with(cx, |b, _| b.list().len()), 5);
        cx.simulate_keystrokes("escape");
        let text = browser.read_with(cx, |b, cx| b.field.read(cx).text().to_owned());
        assert_eq!((like(&browser, cx), &*text), (None, "wall"));
        cx.simulate_keystrokes("escape");
        assert_eq!(query(&browser, cx), None);

        // The button closes all of them.
        cx.simulate_keystrokes(SEARCH);
        answer(&browser, 0..9, cx);
        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes(LIKE);
        press("close-search", cx);
        assert_eq!(query(&browser, cx), None);
    }

    #[gpui::test]
    fn without_the_option_no_image_is_similar(cx: &mut TestAppContext) {
        let (browser, cx) = window_with(Some(Box::new(Blind)), cx);
        sign_in(&browser, cx);
        give(&browser, sights(Some((9, 9))), cx);
        cx.simulate_keystrokes(SEARCH);
        answer(&browser, 0..9, cx);
        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes(LIKE);
        assert_eq!(like(&browser, cx), Some(0));
        give(&browser, sights(None), cx);
        assert_eq!(like(&browser, cx), None);
        assert!(query(&browser, cx).is_some());
        // The settings have the switches.
        cx.dispatch_action(OpenSettings);
        assert!(cx.debug_bounds("alike").is_some() && cx.debug_bounds("words").is_some());
    }

    #[gpui::test]
    fn a_system_without_eyes_has_no_search_in_images(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.simulate_keystrokes(SEARCH);
        answer(&browser, 0..9, cx);
        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes(LIKE);
        assert!(!cx.has_pending_prompt() && cx.debug_bounds("like-0").is_none());
        assert_eq!(like(&browser, cx), None);
        cx.dispatch_action(OpenSettings);
        assert!(cx.debug_bounds("alike").is_none());
    }
}

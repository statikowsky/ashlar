//! The search in all channels of the user: its field, its filters and its
//! results. The results are in the grid, in place of the channel below.

use ashlar_core::{Color, Place, Query, Results, Shape, Type};
use gpui::{AnyElement, AnyView, App, PathBuilder, Rgba, rgb};

use super::*;

actions!(search, [Left, Right, Up, Down, Open]);

const FILTERS: f32 = 44.0;
const COUNT: f32 = 26.0;
/// The space of the filters, and of the line with the number of blocks.
pub(super) const BARS: f32 = FILTERS + COUNT;
/// Below a block are its title and its channel.
pub(super) const CAPTION: f32 = 50.0;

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
    with_keys: bool,
    /// The scroll position of the channel below.
    behind: f32,
}

impl Search {
    fn place(&self, index: usize) -> Option<&Place> {
        self.results.places.get(index)
    }

    pub(super) fn job(&self, index: usize, id: u64) -> BlockJob {
        let place = self.place(index);
        BlockJob {
            slug: place.map(|place| place.slug.clone()).unwrap_or_default(),
            page: place.map_or(1, |place| place.page),
            id,
        }
    }

    fn order(&self) -> &'static str {
        if self.results.places.is_empty() {
            ""
        } else if self.query.has_words() {
            "Best match first"
        } else if self.query.has_color() {
            "Most of this color first"
        } else {
            "Newest first"
        }
    }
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
        if self.palette.is_some() {
            self.close_palette(window, cx);
        }
        if self.guest {
            self.message = Some("Sign in first, to search in your channels".into());
            return cx.notify();
        }
        self.sign_in = SignInPanel::Closed;
        self.settings_open = false;
        self.leave_block(cx);
        if self.search.is_none() {
            self.search = Some(Search {
                behind: self.scroll_top(),
                ..Search::default()
            });
            self.message = None;
            self.start_list(0.0);
            self.select_in_sidebar(cx);
            self.field.update(cx, |field, _| field.put(""));
            self.ask_search(true, cx);
        }
        self.field.update(cx, |field, cx| field.select_all(cx));
        window.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    /// Opens the search with this text, for pictures of the app.
    pub fn search_for(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(&OpenSearch, window, cx);
        self.field.update(cx, |field, cx| field.set_text(text, cx));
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
        search.changed |= changed;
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
        self.field.update(cx, |field, _| field.put(""));
        self.filter(|query| *query = Query::default(), cx);
        window.focus(&self.field.focus_handle(cx), cx);
    }

    /// The keys go from the field to the first block, and between the blocks.
    pub(super) fn move_cursor(
        &mut self,
        columns: isize,
        rows: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let step = columns + rows * self.grid.columns as isize;
        let in_field = self.field.focus_handle(cx).is_focused(window);
        let first = self.visible.start;
        let Some(search) = &mut self.search else {
            return;
        };
        let count = search.results.places.len();
        if count == 0 {
            return;
        }
        let next = match search.cursor {
            Some(cursor) if !in_field => cursor.checked_add_signed(step),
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
        // From the last full row, the key goes to the last block.
        let last_row = self.grid.row_of(count - 1);
        let next = if next < count {
            next
        } else if rows > 0
            && search
                .cursor
                .is_some_and(|c| self.grid.row_of(c) < last_row)
        {
            count - 1
        } else {
            return;
        };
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
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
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
            .child(lens(theme.text_muted))
            .child(div().flex_1().min_w_0().child(self.field.clone()))
            .children(clear);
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
            .child(control(field).flex_1().min_w_0())
            .child(control(close))
    }

    /// The filters, and the number of blocks.
    pub(super) fn search_bars(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let search = self.search.as_ref()?;
        let query = &search.query;
        let filter = |id: &'static str, on: bool| {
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
        };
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
        let count = div()
            .h(px(COUNT))
            .flex_none()
            .px(px(MARGIN))
            .flex()
            .gap_4()
            .text_color(theme.text_muted)
            .children(count(search).map(|text| div().flex_none().child(text)))
            .children(self.not_all(theme))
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

    /// Without the offline copy, the search does not know all blocks.
    fn not_all(&self, theme: &Theme) -> Option<impl IntoElement + use<>> {
        let text = match &self.sync {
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
            .child(text);
        Some(note)
    }

    /// In place of the grid, when no block matches.
    pub(super) fn no_results(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let search = self.search.as_ref().filter(|search| search.answered)?;
        let all = search.query.is_empty();
        let text = if all {
            "The blocks of your channels are not on this computer"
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
    let ending = |count: usize| if count == 1 { "" } else { "s" };
    (blocks > 0).then(|| {
        format!(
            "{blocks} block{} in {channels} channel{}",
            ending(blocks),
            ending(channels)
        )
    })
}

fn dot(visibility: ashlar_core::Visibility, theme: &Theme) -> gpui::Div {
    let color = theme.channel(visibility);
    div().flex_none().size(px(7.0)).bg(color)
}

fn lens(color: Rgba) -> impl IntoElement {
    let lens = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
            let mut path = PathBuilder::stroke(px(1.5));
            let radius = point(px(4.0), px(4.0));
            path.move_to(at(2.0, 6.0));
            path.arc_to(radius, px(0.0), false, true, at(10.0, 6.0));
            path.arc_to(radius, px(0.0), false, true, at(2.0, 6.0));
            path.move_to(at(9.0, 9.0));
            path.line_to(at(12.5, 12.5));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    );
    lens.flex_none().size(px(14.0))
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        div()
            .px_2()
            .py_1()
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.line_hover)
            .text_size(px(12.0))
            .text_color(theme.text)
            .child(self.0.clone())
    }
}

fn tip(text: String) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = SharedString::from(text);
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::super::tests::*;
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    const SEARCH: &str = if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    };

    /// The results with these blocks, for the last search.
    fn answer(browser: &Entity<Browser>, ids: Range<u64>, cx: &mut VisualTestContext) {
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
}

//! The main view: the open channel as a grid of blocks.
//!
//! Each frame does the same small work at any channel size: it draws the
//! visible rows, and it tells the engine which pages and images it wants.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use ashlar_core::api::Error;
use ashlar_core::channel::INFO_PAGE;
use ashlar_core::grid::{Grid, load_order};
use ashlar_core::{ChannelState, Engine, Event, Kind, ThumbJob, ThumbKey, links};
use async_channel::Receiver;
use gpui::{
    Context, FocusHandle, Focusable, IntoElement, MouseButton, ParentElement, Render, SharedString,
    Styled, UniformListScrollHandle, Window, actions, div, point, prelude::*, px, uniform_list,
};

use crate::cell::{self, CAPTION};
use crate::theme::Theme;
use crate::thumbs::Thumbs;

actions!(
    ashlar,
    [
        Paste, Back, Refresh, ZoomIn, ZoomOut, PageUp, PageDown, Top, Bottom
    ]
);

const GAP: f32 = 20.0;
const MARGIN: f32 = 24.0;
const HEADER: f32 = 48.0;
/// The space for the window buttons of macOS, which are inside the header.
const WINDOW_BUTTONS: f32 = if cfg!(target_os = "macos") {
    80.0
} else {
    MARGIN
};
/// The smallest cell of each zoom step, in points.
const ZOOM: [f32; 5] = [110.0, 160.0, 210.0, 300.0, 440.0];
const DEFAULT_ZOOM: usize = 2;

/// More events than this wait for the next frame.
const EVENTS_PER_FRAME: usize = 256;

pub struct Browser {
    engine: Rc<Engine>,
    events: Receiver<Event>,
    /// The number of the current opening; see [`Engine::open`].
    open: u64,
    slug: Option<Arc<str>>,
    channel: ChannelState,
    /// The channels before this one, with their scroll positions.
    history: Vec<(Arc<str>, f32)>,
    thumbs: Thumbs,
    scroll: UniformListScrollHandle,
    /// A scroll position to set when the content is there.
    restore: Option<f32>,
    grid: Grid,
    zoom: usize,
    visible: Range<usize>,
    /// The last request to the engine; the same one is not sent twice.
    asked: Option<(Range<usize>, u32)>,
    down: bool,
    message: Option<SharedString>,
    focus: FocusHandle,
    /// Cells without their image in the last frame, for the measurements.
    pub missing: usize,
}

impl Browser {
    pub fn new(
        engine: Rc<Engine>,
        events: Receiver<Event>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let wake = events.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = wake.recv().await {
                let applied = this.update_in(cx, |this, window, cx| {
                    this.apply(event, window);
                    cx.notify();
                });
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            engine,
            events,
            open: 0,
            slug: None,
            channel: ChannelState::default(),
            history: Vec::new(),
            thumbs: Thumbs::default(),
            scroll: UniformListScrollHandle::new(),
            restore: None,
            grid: Grid::fit(1.0, 1.0, GAP),
            zoom: DEFAULT_ZOOM,
            visible: 0..0,
            asked: None,
            down: true,
            message: None,
            focus: cx.focus_handle(),
            missing: 0,
        }
    }

    /// Opens a channel, and keeps the current one in the history.
    pub fn open(&mut self, slug: Arc<str>, cx: &mut Context<Self>) {
        if let Some(old) = self.slug.clone() {
            if old == slug {
                return;
            }
            self.history.push((old, self.scroll_top()));
        }
        self.show(slug, 0.0, cx);
    }

    fn show(&mut self, slug: Arc<str>, scroll: f32, cx: &mut Context<Self>) {
        self.open = self.engine.open(slug.clone());
        self.slug = Some(slug);
        self.channel = ChannelState::default();
        self.message = None;
        self.visible = 0..0;
        self.asked = None;
        self.set_scroll_top(0.0);
        self.restore = (scroll > 0.0).then_some(scroll);
        cx.notify();
    }

    /// Shows a channel that is not on the server, for the measurements.
    pub fn show_local(&mut self, channel: ChannelState, cx: &mut Context<Self>) {
        self.channel = channel;
        cx.notify();
    }

    /// Takes the results of the engine. Each frame does this itself: gpui
    /// can delay the task in [`Browser::new`] for seconds while the window
    /// draws without a pause, for example in a scroll. The task is only for a
    /// window that draws nothing.
    fn take_events(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for _ in 0..EVENTS_PER_FRAME {
            let Ok(event) = self.events.try_recv() else {
                return;
            };
            self.apply(event, window);
        }
        cx.on_next_frame(window, |_, _, cx| cx.notify());
    }

    fn apply(&mut self, event: Event, window: &mut Window) {
        self.asked = None;
        let current = self.open;
        match event {
            Event::Info { open, info, fresh } if open == current => {
                window.set_window_title(&info.title);
                self.channel.put_info(info, fresh);
            }
            Event::Page {
                open,
                page,
                items,
                total,
                fresh,
            } if open == current => {
                self.message = None;
                self.channel.put_page(page, items, total, fresh);
            }
            Event::PageFresh { open, page } if open == current => {
                self.message = None;
                self.channel.mark_fresh(page);
            }
            Event::PageFailed { open, page, error } if open == current => {
                // The budget comes back; the page is wanted again then.
                if error != Error::RateLimited {
                    self.channel.mark_failed(page);
                }
                if page != INFO_PAGE || !self.channel.is_loaded() {
                    self.message = Some(error.to_string().into());
                }
            }
            Event::Waiting(time) => {
                let text = format!("Are.na request limit: wait {} s", time.as_secs());
                self.message = Some(text.into());
            }
            Event::Thumb { key, px, pixels } => self.thumbs.put(key, px, pixels, window),
            Event::ThumbFailed { key } => self.thumbs.fail(key),
            _ => {}
        }
    }

    /// True when the screen shows all it can show.
    pub fn is_filled(&self) -> bool {
        self.channel.is_loaded() && self.missing == 0 && !self.visible.is_empty()
    }

    fn row_height(&self) -> f32 {
        self.grid.cell + CAPTION + GAP
    }

    pub fn scroll_top(&self) -> f32 {
        -self.scroll.0.borrow().base_handle.offset().y.as_f32()
    }

    pub fn set_scroll_top(&self, top: f32) {
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.0), px(-top)));
    }

    pub fn max_scroll_top(&self) -> f32 {
        self.scroll
            .0
            .borrow()
            .base_handle
            .max_offset()
            .y
            .as_f32()
            .abs()
    }

    /// Calculates the grid for this frame. The first visible item stays at
    /// the top when the number of columns changes.
    fn layout(&mut self, window: &Window) {
        let size = window.viewport_size();
        let width = size.width.as_f32() - 2.0 * MARGIN;
        let height = size.height.as_f32() - HEADER;
        let old_height = self.row_height();
        let old_row = self.scroll_top() / old_height;
        let first = old_row as usize * self.grid.columns;
        let grid = Grid::fit(width, ZOOM[self.zoom], GAP);
        if grid != self.grid {
            self.grid = grid;
            self.set_scroll_top((grid.row_of(first) as f32 + old_row.fract()) * self.row_height());
        }
        if let Some(top) = self.restore.take_if(|_| !self.channel.is_empty()) {
            self.set_scroll_top(top);
        }
        let row = self.row_height();
        let top = self.scroll_top().max(0.0);
        let rows = (top / row) as usize..((top + height) / row).ceil() as usize;
        let visible = self.grid.items(rows, self.channel.len());
        if visible.start != self.visible.start {
            self.down = visible.start > self.visible.start;
        }
        self.visible = visible;
    }

    /// Tells the engine what the screen needs.
    fn ask(&mut self, scale: f32) {
        let px = self.grid.thumb_px(scale);
        let ask = Some((self.visible.clone(), px));
        if self.asked == ask {
            return;
        }
        self.asked = ask;
        if let Some(slug) = &self.slug {
            let pages = self.channel.wanted_pages(self.visible.clone());
            self.engine.want_pages(self.open, slug, &pages);
        }
        let jobs = load_order(self.visible.clone(), self.channel.len(), self.down)
            .filter_map(|index| {
                let thumb = self.channel.item(index)?.thumb.as_ref()?;
                let key = ThumbKey::new(&thumb.url);
                self.thumbs.needs(key, px).then(|| ThumbJob {
                    key,
                    url: thumb.url.clone(),
                    px,
                })
            })
            .collect();
        self.engine.want_thumbs(jobs);
    }

    fn click(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(item) = self.channel.item(index).cloned() else {
            return;
        };
        match (&item.slug, item.kind) {
            (Some(slug), Kind::Channel) => self.open(slug.clone(), cx),
            _ => cx.open_url(&links::block_url(item.id)),
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let text = cx
            .read_from_clipboard()
            .and_then(|clipboard| clipboard.text());
        match text.as_deref().and_then(links::channel_slug) {
            Some(slug) => self.open(slug.into(), cx),
            None => {
                self.message = Some("The clipboard has no Are.na channel link".into());
                cx.notify();
            }
        }
    }

    fn back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((slug, scroll)) = self.history.pop() {
            self.show(slug, scroll, cx);
        }
    }

    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.channel.mark_stale();
        self.thumbs.retry();
        self.message = None;
        self.asked = None;
        cx.notify();
    }

    fn zoom(&mut self, step: isize, cx: &mut Context<Self>) {
        self.zoom = self.zoom.saturating_add_signed(step).min(ZOOM.len() - 1);
        cx.notify();
    }

    fn scroll_by(&mut self, screens: f32, window: &Window, cx: &mut Context<Self>) {
        let screen = window.viewport_size().height.as_f32() - HEADER - self.row_height() / 2.0;
        self.scroll_to(self.scroll_top() + screens * screen, cx);
    }

    fn scroll_to(&mut self, top: f32, cx: &mut Context<Self>) {
        self.set_scroll_top(top.clamp(0.0, self.max_scroll_top()));
        cx.notify();
    }

    fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let info = self.channel.info.as_ref();
        let title = info.map(|info| SharedString::from(info.title.clone()));
        let owner = info.map(|info| SharedString::from(info.owner.clone()));
        let back = (!self.history.is_empty()).then(|| {
            div()
                .id("back")
                .px_2()
                .cursor_pointer()
                .text_color(theme.text_muted)
                .hover(|style| style.text_color(theme.text))
                .on_click(cx.listener(|this, _, window, cx| this.back(&Back, window, cx)))
                .child("←")
        });
        let right = self.message.clone().or_else(|| {
            let total = self.channel.len();
            info.map(|_| format!("{total} {}", if total == 1 { "item" } else { "items" }).into())
        });
        div()
            .h(px(HEADER))
            .flex_none()
            .pl(px(WINDOW_BUTTONS))
            .pr(px(MARGIN))
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(13.0))
            .children(back)
            .children(
                owner.map(|owner| div().flex_none().text_color(theme.text_muted).child(owner)),
            )
            .children(title.map(|title| div().min_w_0().truncate().child(title)))
            .child(div().flex_1())
            .children(right.map(|text| div().flex_none().text_color(theme.text_muted).child(text)))
    }

    fn row(
        &mut self,
        row: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let side = self.grid.cell;
        let items = self.grid.items(row..row + 1, self.channel.len());
        div()
            .h(px(self.row_height()))
            .px(px(MARGIN))
            .flex()
            .gap(px(GAP))
            .children(items.map(|index| {
                let cell = div().id(index).w(px(side)).flex_none();
                let Some(item) = self.channel.item(index).cloned() else {
                    self.missing += 1;
                    return cell.child(div().size(px(side)).bg(theme.empty));
                };
                let key = item.thumb.as_ref().map(|thumb| ThumbKey::new(&thumb.url));
                let image = key.and_then(|key| self.thumbs.draw(key));
                self.missing += usize::from(key.is_some() && image.is_none());
                let line = theme.line_hover;
                cell.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.click(index, cx)))
                    .child(
                        cell::square(&item, image, side, theme)
                            .hover(|style| style.border_color(line)),
                    )
                    .child(cell::caption(&item, theme))
            }))
    }

    fn body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.channel.is_empty() {
            let key = if cfg!(target_os = "macos") {
                "⌘V"
            } else {
                "Ctrl+V"
            };
            let text = match (&self.message, &self.slug) {
                (Some(message), _) => message.clone(),
                (None, None) => format!("Copy an Are.na channel link, then press {key}").into(),
                (None, Some(_)) if self.channel.is_loaded() => "This channel is empty".into(),
                (None, Some(_)) => "".into(),
            };
            let center = div().flex_1().flex().items_center().justify_center();
            return center
                .text_color(theme.text_muted)
                .child(text)
                .into_any_element();
        }
        let rows = self.grid.rows(self.channel.len());
        let theme = *theme;
        uniform_list(
            "grid",
            rows,
            cx.processor(move |this, rows: Range<usize>, window, cx| {
                this.missing = 0;
                let rows = rows.map(|row| this.row(row, &theme, cx)).collect();
                if this.thumbs.is_waiting() {
                    cx.on_next_frame(window, |_, _, cx| cx.notify());
                }
                rows
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .into_any_element()
    }
}

impl Focusable for Browser {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        self.take_events(window, cx);
        self.thumbs.begin_frame();
        self.layout(window);
        self.ask(window.scale_factor());
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .key_context("Browser")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(1, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(-1, cx)))
            .on_action(
                cx.listener(|this, _: &PageDown, window, cx| this.scroll_by(1.0, window, cx)),
            )
            .on_action(cx.listener(|this, _: &PageUp, window, cx| this.scroll_by(-1.0, window, cx)))
            .on_action(cx.listener(|this, _: &Top, _, cx| this.scroll_to(0.0, cx)))
            .on_action(cx.listener(|this, _: &Bottom, _, cx| this.scroll_to(f32::MAX, cx)))
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.back(&Back, window, cx)),
            )
            .child(self.header(&theme, cx))
            .child(self.body(&theme, cx))
    }
}

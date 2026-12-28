//! The main view: the open channel as a grid of blocks.
//!
//! Each frame does the same small work at any channel size: it draws the
//! visible rows, and it tells the engine which pages and images it wants.

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ashlar_core::api::Error;
use ashlar_core::channel::INFO_PAGE;
use ashlar_core::grid::{Grid, load_order};
use ashlar_core::{
    Account, ChannelState, Engine, Event, Item, Kind, Originals, SyncState, ThumbJob, ThumbKey,
    links,
};
use async_channel::Receiver;
use gpui::{
    Action, Context, Entity, FocusHandle, Focusable, IntoElement, KeyContext, MouseButton,
    ParentElement, PromptLevel, Render, SharedString, StyleRefinement, Styled,
    UniformListScrollHandle, Window, actions, div, point, prelude::*, px, uniform_list,
};

use crate::cell::{self, CAPTION};
use crate::palette::{self, Choice, Palette};
use crate::scrollbar::Scrollbar;
use crate::secrets;
use crate::settings::{Mark, Settings};
use crate::sidebar::{self, OpenChannel, Sidebar};
use crate::theme::Theme;
use crate::thumbs::Thumbs;

actions!(
    ashlar,
    [
        Paste,
        Back,
        Refresh,
        ZoomIn,
        ZoomOut,
        PageUp,
        PageDown,
        Top,
        Bottom,
        SignIn,
        SignOut,
        ToggleSidebar,
        ToggleSync,
        ToggleOriginals,
        OpenSettings,
        OpenPalette,
        ShowDataFolder,
        Quit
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
/// A drag of the scrollbar passes many pages. Ashlar asks the server only
/// when the mouse stops for this time, because the server limits requests.
const DRAG_PAUSE: Duration = Duration::from_millis(120);

/// More events than this wait for the next frame.
const EVENTS_PER_FRAME: usize = 256;

/// The panel for the token, in place of the grid.
#[derive(PartialEq)]
enum SignInPanel {
    Closed,
    Open(Option<SharedString>),
    /// The server checks the token.
    Checking,
}

pub struct Browser {
    engine: Arc<Engine>,
    events: Receiver<Event>,
    /// The number of the current opening; see [`Engine::open`].
    open: u64,
    slug: Option<Arc<str>>,
    channel: ChannelState,
    /// The channels before this one, with their scroll positions.
    history: Vec<(Arc<str>, f32)>,
    thumbs: Thumbs,
    scroll: UniformListScrollHandle,
    scrollbar: Scrollbar,
    /// The visible items in a drag of the scrollbar, and since when.
    drag: (Range<usize>, Instant),
    /// A scroll position to set when the content is there.
    restore: Option<f32>,
    grid: Grid,
    zoom: usize,
    visible: Range<usize>,
    /// The last request to the engine; the same one is not sent twice.
    asked: Option<(Range<usize>, u32, bool)>,
    down: bool,
    message: Option<SharedString>,
    /// There is no token, so the header offers the sign-in.
    guest: bool,
    sign_in: SignInPanel,
    /// The channels of the user who is signed in.
    sidebar: Option<Entity<Sidebar>>,
    sidebar_open: bool,
    settings_open: bool,
    palette: Option<Entity<Palette>>,
    sync: SyncState,
    /// What the sidebar and the header show of `sync`.
    mark: Mark,
    /// The size of the local data, in bytes.
    storage: Option<u64>,
    /// The original images and files, for the settings page.
    originals: Option<Originals>,
    focus: FocusHandle,
    /// Cells without their image in the last frame, for the measurements.
    pub missing: usize,
}

impl Browser {
    pub fn new(
        engine: Arc<Engine>,
        events: Receiver<Event>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let wake = events.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = wake.recv().await {
                let applied = this.update_in(cx, |this, window, cx| {
                    this.apply(event, window, cx);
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
            scrollbar: Scrollbar::default(),
            drag: (0..0, Instant::now()),
            restore: None,
            grid: Grid::fit(1.0, 1.0, GAP),
            zoom: DEFAULT_ZOOM,
            visible: 0..0,
            asked: None,
            down: true,
            message: None,
            guest: false,
            sign_in: SignInPanel::Closed,
            sidebar: None,
            sidebar_open: true,
            settings_open: false,
            palette: None,
            sync: SyncState::Off,
            mark: Mark::default(),
            storage: None,
            originals: None,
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
        self.sign_in = SignInPanel::Closed;
        self.settings_open = false;
        self.select_in_sidebar(cx);
        self.channel = ChannelState::default();
        self.message = None;
        self.visible = 0..0;
        self.asked = None;
        self.set_scroll_top(0.0);
        self.restore = (scroll > 0.0).then_some(scroll);
        cx.notify();
    }

    /// Shows data that is not on the server, for the measurements.
    pub fn show_local(
        &mut self,
        channel: ChannelState,
        account: Account,
        channels: Vec<Item>,
        cx: &mut Context<Self>,
    ) {
        self.channel = channel;
        self.signed_in(account, cx);
        self.set_channels(channels, cx);
        cx.notify();
    }

    fn signed_in(&mut self, account: Account, cx: &mut Context<Self>) {
        self.guest = false;
        if self.sidebar.is_none() {
            let sidebar = cx.new(|_| Sidebar::new(account, self.slug.clone()));
            cx.subscribe(&sidebar, |this, _, OpenChannel(slug), cx| {
                this.open(slug.clone(), cx);
            })
            .detach();
            self.sidebar = Some(sidebar);
            self.set_sync(self.sync.clone(), cx);
        }
    }

    fn set_sync(&mut self, sync: SyncState, cx: &mut Context<Self>) {
        if let Some(sidebar) = &self.sidebar {
            let mark = self.mark.next(&sync);
            self.mark = mark.clone();
            sidebar.update(cx, |sidebar, cx| sidebar.set_sync(mark, cx));
        }
        if self.settings_open && matches!(sync, SyncState::Done(_)) {
            self.engine.measure_storage();
            self.engine.measure_originals();
        }
        // The palette and the settings show if the originals are on.
        if self.originals.is_none() && sync == SyncState::On {
            self.engine.measure_originals();
        }
        self.sync = sync;
    }

    fn set_channels(&mut self, channels: Vec<Item>, cx: &mut Context<Self>) {
        if let Some(sidebar) = &self.sidebar {
            sidebar.update(cx, |sidebar, cx| sidebar.set_channels(channels, cx));
        }
    }

    fn select_in_sidebar(&self, cx: &mut Context<Self>) {
        if let Some(sidebar) = &self.sidebar {
            sidebar.update(cx, |sidebar, cx| sidebar.select(self.slug.clone(), cx));
        }
    }

    /// The width of the sidebar, or 0 when it does not show.
    fn sidebar_width(&self) -> f32 {
        if self.sidebar.is_some() && self.sidebar_open {
            sidebar::WIDTH
        } else {
            0.0
        }
    }

    /// Keeps the new token in the password store of the system.
    fn save_token(&self, token: String, cx: &mut Context<Self>) {
        let saved = secrets::write(token, cx);
        cx.spawn(async move |this, cx| {
            if let Err(error) = saved.await {
                let _ = this.update(cx, |this, cx| {
                    this.message =
                        Some(format!("You are signed in, but only until you quit: {error}").into());
                    cx.notify();
                });
            }
        })
        .detach();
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
            self.apply(event, window, cx);
        }
        cx.on_next_frame(window, |_, _, cx| cx.notify());
    }

    fn apply(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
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
            Event::SignedIn { account, new_token } => {
                if let Some(token) = new_token {
                    // Another account can have another sidebar.
                    self.sidebar = None;
                    self.save_token(token, cx);
                    // A private channel can be available now.
                    self.channel.mark_stale();
                    self.message = None;
                }
                self.sign_in = SignInPanel::Closed;
                self.signed_in(account, cx);
            }
            Event::Guest => self.guest = true,
            Event::SignInFailed(error) if self.sign_in == SignInPanel::Checking => {
                self.sign_in = SignInPanel::Open(Some(error.to_string().into()));
            }
            Event::SignInFailed(Error::BadToken) => {
                self.guest = true;
                self.message = Some("Are.na does not accept the saved token".into());
            }
            Event::SignInFailed(error) | Event::ChannelsFailed(error) => {
                self.message = Some(error.to_string().into());
            }
            Event::Channels(channels) => self.set_channels(channels, cx),
            Event::Sync(sync) => self.set_sync(sync, cx),
            Event::Storage(bytes) => self.storage = Some(bytes),
            Event::Originals(originals) => self.originals = Some(originals),
            Event::SignedOut => {
                self.storage = Some(0);
                self.originals = None;
                self.sidebar = None;
                self.guest = true;
                self.slug = None;
                self.channel = ChannelState::default();
                self.history.clear();
                self.thumbs.clear(window);
                self.message = None;
                window.set_window_title("Ashlar");
            }
            Event::Thumb { key, px, pixels } => self.thumbs.put(key, px, pixels, window),
            Event::ThumbFailed { key } => self.thumbs.fail(key),
            _ => {}
        }
    }

    /// True when the screen shows all it can show.
    pub fn is_filled(&self) -> bool {
        self.sign_in != SignInPanel::Closed
            || self.settings_open && self.storage.is_some() && self.sync != SyncState::On
            || self.channel.is_loaded() && self.missing == 0 && !self.visible.is_empty()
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
        let width = size.width.as_f32() - self.sidebar_width() - 2.0 * MARGIN;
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

    /// False while a drag of the scrollbar moves.
    fn rests(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.scrollbar.is_dragging() {
            return true;
        }
        if self.drag.0 == self.visible {
            return self.drag.1.elapsed() >= DRAG_PAUSE;
        }
        self.drag = (self.visible.clone(), Instant::now());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DRAG_PAUSE).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        false
    }

    /// Tells the engine what the screen needs.
    fn ask(&mut self, scale: f32, cx: &mut Context<Self>) {
        let px = self.grid.thumb_px(scale);
        let rests = self.rests(cx);
        let ask = Some((self.visible.clone(), px, rests));
        if self.asked == ask {
            return;
        }
        self.asked = ask;
        if let Some(slug) = &self.slug {
            let pages = match rests {
                true => self.channel.wanted_pages(self.visible.clone()),
                false => Vec::new(),
            };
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
        let text = text.as_deref().unwrap_or_default().trim();
        if let Some(palette) = &self.palette {
            return palette.update(cx, |palette, cx| palette.insert(text, cx));
        }
        match (&self.sign_in, links::channel_slug(text)) {
            (SignInPanel::Checking, _) => {}
            (SignInPanel::Open(_), _) if links::is_token(text) => {
                self.sign_in = SignInPanel::Checking;
                self.engine.sign_in(text.to_owned());
            }
            (SignInPanel::Open(_), _) => {
                self.sign_in = SignInPanel::Open(Some("The clipboard has no token".into()));
            }
            (SignInPanel::Closed, Some(slug)) => self.open(slug.into(), cx),
            (SignInPanel::Closed, None) => {
                self.message = Some("The clipboard has no Are.na channel link".into());
            }
        }
        cx.notify();
    }

    pub fn open_sign_in(&mut self, _: &SignIn, _: &mut Window, cx: &mut Context<Self>) {
        if self.sign_in == SignInPanel::Closed {
            self.sign_in = SignInPanel::Open(None);
            cx.notify();
        }
    }

    /// The offline copy can be large, so its deletion needs a second yes.
    fn sign_out(&mut self, _: &SignOut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.engine.sync_is_on() {
            return self.delete_account(cx);
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "Sign out and delete the offline copy?",
            Some(
                "This deletes all local data, also the original images and files. \
                 Your channels on Are.na do not change.",
            ),
            &["Sign Out", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| this.delete_account(cx));
            }
        })
        .detach();
    }

    fn delete_account(&mut self, cx: &mut Context<Self>) {
        let deleted = secrets::delete(cx);
        cx.spawn(async move |this, cx| {
            if let Err(error) = deleted.await {
                let _ = this.update(cx, |this, cx| {
                    this.message = Some(error.into());
                    cx.notify();
                });
            }
        })
        .detach();
        self.engine.sign_out();
    }

    pub fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    fn toggle_sync(&mut self, _: &ToggleSync, _: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.is_none() {
            self.message = Some("Sign in first, to copy your channels".into());
            return cx.notify();
        }
        self.engine.set_sync(!self.engine.sync_is_on());
    }

    fn toggle_originals(&mut self, _: &ToggleOriginals, _: &mut Window, cx: &mut Context<Self>) {
        if !self.engine.sync_is_on() {
            self.message = Some("Turn on the offline copy first".into());
            return cx.notify();
        }
        let on = self.originals.is_some_and(|originals| originals.on);
        self.engine.set_originals(!on);
    }

    pub fn open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = true;
        self.engine.measure_storage();
        self.engine.measure_originals();
        cx.notify();
    }

    /// The commands that make sense now, for the palette.
    fn commands(&self) -> Vec<(&'static str, Box<dyn Action>)> {
        let signed_in = self.sidebar.is_some();
        let mut commands: Vec<(&'static str, Box<dyn Action>)> = vec![
            ("Open the Copied Link", Box::new(Paste)),
            ("Refresh", Box::new(Refresh)),
            ("Larger Blocks", Box::new(ZoomIn)),
            ("Smaller Blocks", Box::new(ZoomOut)),
            ("Go to the Top", Box::new(Top)),
            ("Go to the End", Box::new(Bottom)),
            ("Settings", Box::new(OpenSettings)),
            ("Show the Data Folder", Box::new(ShowDataFolder)),
        ];
        if !self.history.is_empty() {
            commands.insert(0, ("Back", Box::new(Back)));
        }
        if signed_in {
            let (sidebar, sync) = (self.sidebar_open, self.sync != SyncState::Off);
            commands.push((
                if sidebar {
                    "Hide the Sidebar"
                } else {
                    "Show the Sidebar"
                },
                Box::new(ToggleSidebar),
            ));
            commands.push((
                if sync {
                    "Turn Off the Offline Copy"
                } else {
                    "Turn On the Offline Copy"
                },
                Box::new(ToggleSync),
            ));
            if sync {
                let on = self.originals.is_some_and(|originals| originals.on);
                commands.push((
                    if on {
                        "Do Not Copy Original Images and Files"
                    } else {
                        "Also Copy Original Images and Files"
                    },
                    Box::new(ToggleOriginals),
                ));
            }
            commands.push(("Sign Out", Box::new(SignOut)));
        }
        if self.guest {
            commands.push(("Sign In", Box::new(SignIn)));
        }
        commands.push(("Quit Ashlar", Box::new(Quit)));
        commands
    }

    pub fn open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            return self.close_palette(window, cx);
        }
        let channels = self.sidebar.as_ref();
        let channels = channels.map_or_else(Vec::new, |s| s.read(cx).channels().to_vec());
        let commands = self.commands();
        let palette = cx.new(|cx| Palette::new(commands, &channels, cx));
        cx.subscribe_in(
            &palette,
            window,
            |this, _, closed: &palette::Closed, window, cx| {
                this.close_palette(window, cx);
                match closed.0.clone() {
                    Some(Choice::Command(action)) => window.dispatch_action(action, cx),
                    Some(Choice::Channel(slug)) => this.open(slug, cx),
                    None => {}
                }
            },
        )
        .detach();
        window.focus(&palette.focus_handle(cx), cx);
        self.palette = Some(palette);
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            return self.close_palette(window, cx);
        }
        if self.sign_in != SignInPanel::Closed {
            self.sign_in = SignInPanel::Closed;
            return cx.notify();
        }
        if self.settings_open {
            self.settings_open = false;
            return cx.notify();
        }
        if let Some((slug, scroll)) = self.history.pop() {
            self.show(slug, scroll, cx);
        }
    }

    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.channel.mark_stale();
        self.thumbs.retry();
        self.engine.refresh_channels();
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
            .pl(px(if self.sidebar_width() > 0.0 {
                MARGIN
            } else {
                WINDOW_BUTTONS
            }))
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
            .children(self.hidden_progress(theme))
            .children(right.map(|text| div().flex_none().text_color(theme.text_muted).child(text)))
            .children(self.sign_in_button(theme, cx))
    }

    /// The progress of the offline copy, when the sidebar cannot show it.
    fn hidden_progress(&self, theme: &Theme) -> Option<impl IntoElement + use<>> {
        let part = self.mark.part.filter(|_| self.sidebar_width() == 0.0)?;
        let moves = self.mark.slug.is_some();
        let color = if moves { theme.text } else { theme.text_muted };
        let text = if moves {
            format!("↓ {part} %").into()
        } else {
            self.mark.status.clone()
        };
        let progress = div()
            .id("progress")
            .debug_selector(|| "header-progress".into())
            .flex_none()
            .px_2()
            .cursor_pointer()
            .text_color(color)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx))
            .child(text);
        Some(progress)
    }

    fn sign_in_button(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let show = self.guest && self.sign_in == SignInPanel::Closed;
        show.then(|| {
            button("sign-in", "Sign in", theme)
                .on_click(cx.listener(|this, _, window, cx| this.open_sign_in(&SignIn, window, cx)))
        })
    }

    fn sign_in_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let step = |text: &'static str| div().text_color(theme.text_muted).child(text);
        let note: SharedString = match &self.sign_in {
            SignInPanel::Checking => "Ashlar checks the token…".into(),
            SignInPanel::Open(Some(error)) => error.clone(),
            _ => "The token stays on this computer, in the password store of the system.".into(),
        };
        let panel = div()
            .w(px(380.0))
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .text_size(px(13.0))
            .child(div().text_size(px(20.0)).child("Sign in to Are.na"))
            .child(step(
                "1. Create a personal access token on are.na. The permission “read” is sufficient.",
            ))
            .child(
                button("create-token", "Open are.na", theme)
                    .on_click(|_, _, cx| cx.open_url(links::TOKENS_URL)),
            )
            .child(step("2. Copy the token, then paste it here."))
            .child(
                button("paste-token", "Paste the token", theme)
                    .on_click(cx.listener(|this, _, window, cx| this.paste(&Paste, window, cx))),
            )
            .child(div().pt_2().text_color(theme.text_muted).child(note));
        let center = div().flex_1().flex().items_center().justify_center();
        center.child(panel).into_any_element()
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
        if self.sign_in != SignInPanel::Closed {
            return self.sign_in_panel(theme, cx);
        }
        if self.settings_open {
            let sidebar = self.sidebar.as_ref();
            let page = Settings {
                account: sidebar.map(|sidebar| sidebar.read(cx).account().name.clone().into()),
                sync: &self.sync,
                originals: self.originals,
                storage: self.storage,
                folder: self.engine.data(),
            };
            return page.show(theme);
        }
        if self.channel.is_empty() {
            let key = if cfg!(target_os = "macos") {
                "⌘V"
            } else {
                "Ctrl+V"
            };
            let text = match (&self.message, &self.slug) {
                (Some(message), _) => message.clone(),
                (None, None) if self.sidebar.is_some() => "Select a channel".into(),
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
        let scrollbar = self.scrollbar.show(&self.scroll, cx.entity_id(), &theme);
        let list = uniform_list(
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
        .track_scroll(&self.scroll);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(list.size_full())
            .child(scrollbar)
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
        self.ask(window.scale_factor(), cx);
        let sidebar = (self.sidebar_width() > 0.0)
            .then(|| self.sidebar.clone())
            .flatten();
        let sidebar = sidebar.map(|sidebar| {
            sidebar.cached(
                StyleRefinement::default()
                    .w(px(sidebar::WIDTH))
                    .h_full()
                    .flex_none(),
            )
        });
        // The scroll keys must not take the space key from the palette.
        let covered =
            self.palette.is_some() || self.settings_open || self.sign_in != SignInPanel::Closed;
        let mut keys = KeyContext::default();
        keys.add(if covered { "Page" } else { "Grid" });
        div()
            .size_full()
            .relative()
            .flex()
            .bg(theme.background)
            .text_color(theme.text)
            .key_context(keys)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::open_sign_in))
            .on_action(cx.listener(Self::sign_out))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_sync))
            .on_action(cx.listener(Self::toggle_originals))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(|this, _: &ShowDataFolder, _, cx| {
                cx.reveal_path(this.engine.data());
            }))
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
            .children(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.header(&theme, cx))
                    .child(self.body(&theme, cx)),
            )
            .children(self.palette.clone())
    }
}

pub fn button(id: &'static str, label: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let line = theme.line_hover;
    div()
        .id(id)
        .flex_none()
        .px_3()
        .py_1()
        .border_1()
        .border_color(theme.line)
        .cursor_pointer()
        .hover(move |style| style.border_color(line))
        .child(label)
}

/// The mouse and the keyboard, in the test window of gpui.
/// `cargo test --features shots --target-dir target/shots`
#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::*;
    use ashlar_core::{ChannelInfo, Config, Visibility};
    use gpui::{ClipboardItem, Modifiers, TestAppContext, VisualTestContext, size};

    const PALETTE: &str = if cfg!(target_os = "macos") {
        "cmd-shift-p"
    } else {
        "ctrl-shift-p"
    };

    fn channel(index: u64) -> Item {
        Item {
            id: index,
            kind: Kind::Channel,
            title: Some(format!("Channel {index}").into()),
            text: None,
            thumb: None,
            slug: Some(format!("c{index}").into()),
            owner: None,
            count: 1,
            visibility: Visibility::Private,
            updated: None,
        }
    }

    fn window(cx: &mut TestAppContext) -> (Entity<Browser>, &mut VisualTestContext) {
        let dir = tempfile::tempdir().unwrap();
        // No server: the tests give the events themselves.
        let config = Config {
            api: "http://127.0.0.1:1".into(),
            ..Config::new(dir.path().into())
        };
        let engine = Arc::new(Engine::start(config, |_| {}).unwrap());
        cx.update(crate::commands);
        let (browser, cx) = cx.add_window_view(|window, cx| {
            let browser = Browser::new(engine, async_channel::unbounded().1, window, cx);
            window.focus(&browser.focus, cx);
            browser
        });
        cx.simulate_resize(size(px(1280.0), px(840.0)));
        (browser, cx)
    }

    fn give(browser: &Entity<Browser>, event: Event, cx: &mut VisualTestContext) {
        browser.update_in(cx, |browser, window, cx| {
            browser.apply(event, window, cx);
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn sign_in(browser: &Entity<Browser>, cx: &mut VisualTestContext) {
        let account = Account {
            id: 1,
            name: "Ana".into(),
        };
        give(
            browser,
            Event::SignedIn {
                account,
                new_token: Some("t".into()),
            },
            cx,
        );
        give(browser, Event::Channels((0..40).map(channel).collect()), cx);
    }

    fn fill(browser: &Entity<Browser>, total: usize, cx: &mut VisualTestContext) {
        let open = browser.read_with(cx, |browser, _| browser.open);
        let items = (100..100 + total as u64).map(channel).collect();
        let info = ChannelInfo {
            id: 1,
            slug: "x".into(),
            title: "X".into(),
            owner: "O".into(),
            total,
        };
        give(
            browser,
            Event::Info {
                open,
                info,
                fresh: true,
            },
            cx,
        );
        give(
            browser,
            Event::Page {
                open,
                page: 1,
                items,
                total,
                fresh: true,
            },
            cx,
        );
    }

    fn slug(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Option<String> {
        browser.read_with(cx, |browser, _| browser.slug.as_deref().map(str::to_owned))
    }

    fn click(x: f32, y: f32, cx: &mut VisualTestContext) {
        cx.simulate_click(point(px(x), px(y)), Modifiers::default());
    }

    fn paste(text: &str, cx: &mut VisualTestContext) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        cx.dispatch_action(Paste);
    }

    #[gpui::test]
    fn a_pasted_link_opens_a_channel(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        paste("https://example.com", cx);
        assert_eq!(slug(&browser, cx), None);
        assert!(browser.read_with(cx, |browser, _| browser.message.is_some()));
        paste("https://www.are.na/ana/some-channel", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
    }

    #[gpui::test]
    fn the_sidebar_opens_channels_and_back_returns(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        // The third row of the list.
        click(100.0, 48.0 + 2.5 * 28.0, cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c2"));
        click(100.0, 48.0 + 4.5 * 28.0, cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c4"));
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("c2"));
    }

    #[gpui::test]
    fn a_long_title_does_not_push_the_count_out(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        let mut channels: Vec<Item> = (0..2).map(channel).collect();
        channels[1].title = Some("A very long title ".repeat(9).into());
        give(&browser, Event::Channels(channels), cx);
        let right = |name, cx: &mut VisualTestContext| {
            cx.debug_bounds(name).map(|bounds| bounds.right().as_f32())
        };
        assert_eq!(right("count-0", cx), Some(sidebar::WIDTH - 16.0));
        assert_eq!(right("count-1", cx), Some(sidebar::WIDTH - 16.0));
    }

    #[gpui::test]
    fn a_click_on_a_channel_in_the_grid_opens_it(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill(&browser, 50, cx);
        click(sidebar::WIDTH + MARGIN + 50.0, HEADER + 50.0, cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c100"));
    }

    #[gpui::test]
    fn the_keys_scroll_zoom_and_hide_the_sidebar(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill(&browser, 50, cx);
        let columns = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.grid.columns);
        let top = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.scroll_top());
        assert_eq!(columns(cx), 4);
        cx.simulate_keystrokes("space");
        assert!(top(cx) > 100.0);
        cx.simulate_keystrokes("end");
        let end = browser.read_with(cx, |browser, _| browser.max_scroll_top());
        assert_eq!(top(cx), end);
        cx.simulate_keystrokes("home");
        assert_eq!(top(cx), 0.0);
        cx.dispatch_action(ToggleSidebar);
        assert_eq!(columns(cx), 5);
        cx.dispatch_action(ZoomIn);
        assert_eq!(columns(cx), 3);
    }

    #[gpui::test]
    fn the_scrollbar_jumps_and_drags(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill(&browser, 50, cx);
        let part = |cx: &mut VisualTestContext| {
            browser.read_with(cx, |browser, _| {
                browser.scroll_top() / browser.max_scroll_top()
            })
        };
        let at = |y: f32| point(px(1280.0 - 7.0), px(y));
        // The track is from the header to the end of the window.
        let middle = HEADER + (840.0 - HEADER) / 2.0;
        cx.simulate_mouse_down(at(middle), MouseButton::Left, Modifiers::default());
        assert!((part(cx) - 0.5).abs() < 0.01, "{}", part(cx));
        assert!(!browser.update(cx, |browser, cx| browser.rests(cx)));
        // The mouse can leave the strip in a drag.
        let outside = point(px(600.0), px(839.0));
        cx.simulate_mouse_move(outside, MouseButton::Left, Modifiers::default());
        assert_eq!(part(cx), 1.0);
        cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::default());
        assert!(browser.update(cx, |browser, cx| browser.rests(cx)));
        cx.simulate_mouse_move(at(HEADER), None, Modifiers::default());
        assert_eq!(part(cx), 1.0);
        // No channel opened below the mouse.
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
    }

    #[gpui::test]
    fn the_sign_in_panel_accepts_only_a_token(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        give(&browser, Event::Guest, cx);
        cx.dispatch_action(SignIn);
        paste("https://www.are.na/ana/some-channel", cx);
        // A link does not open a channel here, and does not go to the server.
        assert_eq!(slug(&browser, cx), None);
        assert!(browser.read_with(cx, |b, _| matches!(b.sign_in, SignInPanel::Open(Some(_)))));
        paste("abcdefghij0123456789", cx);
        assert!(browser.read_with(cx, |b, _| b.sign_in == SignInPanel::Checking));
        give(&browser, Event::SignInFailed(Error::BadToken), cx);
        assert!(browser.read_with(cx, |b, _| matches!(b.sign_in, SignInPanel::Open(Some(_)))));
        cx.simulate_keystrokes("escape");
        assert!(browser.read_with(cx, |b, _| b.sign_in == SignInPanel::Closed));
    }

    #[gpui::test]
    fn a_sign_out_removes_the_channels_from_the_screen(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill(&browser, 50, cx);
        cx.dispatch_action(SignOut);
        give(&browser, Event::SignedOut, cx);
        assert_eq!(slug(&browser, cx), None);
        browser.read_with(cx, |browser, _| {
            assert!(browser.sidebar.is_none() && browser.channel.is_empty() && browser.guest);
            assert!(browser.history.is_empty());
        });
    }

    fn query(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Option<String> {
        browser.read_with(cx, |browser, cx| {
            let palette = browser.palette.as_ref()?;
            Some(palette.read(cx).query().to_owned())
        })
    }

    #[gpui::test]
    fn the_palette_runs_commands_and_opens_channels(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.simulate_keystrokes(PALETTE);
        // The space key must write a space, and not scroll the grid.
        cx.simulate_input("smaller bl");
        assert_eq!(query(&browser, cx).as_deref(), Some("smaller bl"));
        let columns = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.grid.columns);
        let before = columns(cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(query(&browser, cx), None);
        assert!(columns(cx) > before);

        cx.simulate_keystrokes(PALETTE);
        cx.simulate_input("channel 1x");
        cx.simulate_keystrokes("backspace down enter");
        // "Channel 1" is the first result, and "Channel 10" is the second.
        assert_eq!(slug(&browser, cx).as_deref(), Some("c10"));

        cx.simulate_keystrokes(PALETTE);
        paste("https://www.are.na/ana/some-channel", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c10"));
        cx.simulate_keystrokes("enter");
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
        // The keyboard goes to the grid again.
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("c10"));
    }

    #[gpui::test]
    fn the_palette_closes_without_a_choice(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        for close in ["escape", PALETTE] {
            cx.simulate_keystrokes(PALETTE);
            assert!(query(&browser, cx).is_some());
            cx.simulate_keystrokes(close);
            assert_eq!(query(&browser, cx), None);
        }
        cx.simulate_keystrokes(PALETTE);
        // A click outside of the panel, on the first channel of the sidebar.
        click(100.0, 60.0, cx);
        assert_eq!(query(&browser, cx), None);
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
    }

    #[gpui::test]
    fn an_input_method_can_change_its_text(cx: &mut TestAppContext) {
        use gpui::EntityInputHandler as _;
        let (browser, cx) = window(cx);
        cx.dispatch_action(OpenPalette);
        cx.simulate_input("a");
        let palette = browser.read_with(cx, |browser, _| browser.palette.clone().unwrap());
        palette.update_in(cx, |palette, window, cx| {
            palette.replace_and_mark_text_in_range(None, "ˇ", None, window, cx);
            assert_eq!(palette.marked_text_range(window, cx), Some(1..2));
            palette.replace_text_in_range(None, "č", window, cx);
            assert_eq!(palette.marked_text_range(window, cx), None);
        });
        assert_eq!(query(&browser, cx).as_deref(), Some("ač"));
    }

    fn wait_for_sync(browser: &Entity<Browser>, on: bool, cx: &mut VisualTestContext) {
        for _ in 0..200 {
            if browser.read_with(cx, |browser, _| browser.engine.sync_is_on()) == on {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the offline copy is not {on}");
    }

    #[gpui::test]
    fn the_progress_shows_in_the_sidebar_or_in_the_header(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        let copies = |done, slug: &str| {
            let slug = slug.into();
            let total = 100;
            let part = ashlar_core::Part::Blocks;
            Event::Sync(SyncState::Copies {
                part,
                done,
                total,
                slug,
            })
        };
        assert!(cx.debug_bounds("progress").is_none());
        give(&browser, copies(34, "c3"), cx);
        assert!(cx.debug_bounds("copies-3").is_some() && cx.debug_bounds("copies-2").is_none());
        assert_eq!(
            cx.debug_bounds("progress").unwrap().size.width.as_f32(),
            sidebar::WIDTH - 32.0
        );
        assert!(cx.debug_bounds("header-progress").is_none());
        // The number stays at the edge, beside the arrow.
        let count = cx.debug_bounds("count-3").unwrap();
        assert_eq!(count.right().as_f32(), sidebar::WIDTH - 16.0);

        cx.dispatch_action(ToggleSidebar);
        assert!(cx.debug_bounds("progress").is_none());
        let progress = cx.debug_bounds("header-progress").unwrap();
        cx.simulate_click(progress.center(), Modifiers::default());
        assert!(browser.read_with(cx, |browser, _| browser.settings_open));

        let done = SyncState::Done(ashlar_core::Missing::default());
        give(&browser, Event::Sync(done), cx);
        assert!(cx.debug_bounds("header-progress").is_none());
    }

    #[gpui::test]
    fn the_settings_turn_the_offline_copy_on(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.dispatch_action(OpenSettings);
        assert!(cx.debug_bounds("sync").is_none());
        // Without an account there is nothing to copy.
        cx.dispatch_action(ToggleSync);
        assert!(!browser.read_with(cx, |browser, _| browser.engine.sync_is_on()));
        sign_in(&browser, cx);
        let switch = cx.debug_bounds("sync").unwrap();
        cx.simulate_click(switch.center(), Modifiers::default());
        wait_for_sync(&browser, true, cx);
        assert!(cx.debug_bounds("originals").is_none());
        give(&browser, Event::Sync(SyncState::On), cx);
        assert!(cx.debug_bounds("originals").is_some());

        // A sign-out asks first, because it deletes the copy.
        cx.dispatch_action(SignOut);
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        wait_for_sync(&browser, true, cx);
        cx.dispatch_action(SignOut);
        cx.simulate_prompt_answer("Sign Out");
        cx.run_until_parked();
        wait_for_sync(&browser, false, cx);

        cx.simulate_keystrokes("escape");
        assert!(!browser.read_with(cx, |browser, _| browser.settings_open));
    }
}

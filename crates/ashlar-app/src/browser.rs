//! The main view: the open channel as a grid of blocks.
//!
//! Each frame does the same small work at any channel size: it draws the
//! visible rows, and it tells the engine which pages and images it wants.

mod activity;
mod add;
mod care;
mod connect;
mod explore;
mod export;
mod menu;
mod news;
mod order;
mod revise;
mod search;
mod select;
pub mod talk;

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ashlar_core::api::Error;
use ashlar_core::channel::INFO_PAGE;
use ashlar_core::grid::{self, Bands, Grid, load_order};
use ashlar_core::{
    Account, Block, BlockJob, BlockOrder, ChannelOrder, ChannelState, ConnectionOrder, Engine,
    Event, FileState, Item, Kind, Original, Originals, Sight, Sights, SyncState, ThumbJob,
    ThumbKey, links, page, sync::Part,
};
use async_channel::Receiver;
use gpui::{
    Action, ClickEvent, Context, DispatchPhase, Entity, ExternalPaths, FocusHandle, Focusable,
    HitboxBehavior, IntoElement, KeyContext, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, PinchEvent, Pixels, Point, PromptLevel, Render, ScrollEvent, SharedString,
    StyleRefinement, Styled, Task, TouchPhase, UniformListScrollHandle, Window, actions, canvas,
    div, point, prelude::*, px, relative, uniform_list,
};

use crate::adder::Adder;
use crate::cell::{self, Sides};
use crate::field::{self, Changed, Field};
use crate::look::Rect;
use crate::menus::{CheckForUpdates, CloseWindow, Minimize, ToggleFullScreen, ZoomWindow};
use crate::palette::{self, Choice, Palette};
use crate::place;
use crate::scrollbar::Scrollbar;
use crate::secrets;
use crate::settings::{Mark, Settings, plural};
use crate::sidebar::{
    self, ChannelMenu, OpenChannel, OpenPage, ShowFollowed, Sidebar, WantFollowed,
};
use crate::slider::{Slide, Slider};
use crate::system;
use crate::theme::Theme;
use crate::thumbs::Thumbs;
use crate::tools::{self, Spot, TOOL, key_for, tip, tip_for, tool};
use crate::updates;
use crate::viewer::{Go, Scene, Viewer};
use crate::zoom::{At, GAP, Layout, Space, Zoom};

use activity::Activity;
pub use add::Quiet;
pub use care::{Care, Places};
use connect::Links;
use explore::Shuffle;
pub use explore::{Explore, OpenExplore, SearchArena};
use export::Exports;
pub use export::{CopyChannelLink, CopyLink, SaveFile};
use menu::{Act, Menu};
pub use menu::{order_blocks, order_channels};
pub use news::{OpenFeed, OpenNotices, ReadNotices};
use order::{Card, Carried};
use revise::Revisions;
pub use revise::reason;
use search::{BARS, Search};
pub use search::{Down, Left, Open, Right, Up};
use select::{Batch, Selection};
pub use select::{SelectAll, SelectBlock};

actions!(
    ashlar,
    [
        Paste,
        Back,
        Refresh,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        PageUp,
        PageDown,
        Top,
        Bottom,
        SignIn,
        SignOut,
        ToggleSidebar,
        ToggleSync,
        ToggleOriginals,
        TogglePlay,
        OpenSettings,
        OpenPalette,
        OpenSearch,
        FilterChannel,
        MoreLikeThis,
        CopyImage,
        RemoveBlock,
        MoveToTop,
        MoveToBottom,
        EditBlock,
        NewText,
        NewChannel,
        EditChannel,
        DeleteChannel,
        Connect,
        Undo,
        ToggleSilent,
        ToggleScenes,
        ToggleAlike,
        ToggleWords,
        PauseSights,
        FetchModel,
        ShowDataFolder,
        CheckData,
        RepairData,
        ToggleActivity,
        NextBlock,
        PreviousBlock,
        ToggleInfo,
        ToggleComments,
        PlayOrScroll,
        JumpForward,
        JumpBack,
        ToggleSound,
        Quit
    ]
);

/// Changes the order of the user's channels in the sidebar.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = ashlar, no_json)]
pub struct OrderChannels(pub ChannelOrder);

/// Changes the order of the blocks in the open channel.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = ashlar, no_json)]
pub struct OrderBlocks(pub BlockOrder);

/// Changes the order of the other channels of the open block.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = ashlar, no_json)]
pub struct OrderOthers(pub ConnectionOrder);

const MARGIN: f32 = 24.0;
/// The height of the area for files that go into more than one channel.
const DROP_MORE: f32 = 96.0;
pub const HEADER: f32 = 48.0;
/// The space for the window buttons of macOS, which are inside the header.
pub const WINDOW_BUTTONS: f32 = if cfg!(target_os = "macos") {
    80.0
} else {
    MARGIN
};
const SLIDER: f32 = 112.0;
/// A narrower header has no space for the slider.
const SLIDER_SPACE: f32 = 540.0;
/// How fast the mouse wheel changes the size.
pub const WHEEL_SPEED: f32 = 0.004;
/// The trackpad sends scroll events after the fingers left it. Those of a
/// zoom must not scroll the grid. A longer pause is a new scroll.
const MOMENTUM_PAUSE: Duration = Duration::from_millis(100);
/// A drag of the scrollbar passes many pages. Ashlar asks the server only
/// when the mouse stops for this time, because the server limits requests.
const DRAG_PAUSE: Duration = Duration::from_millis(120);

/// More events than this wait for the next frame.
const EVENTS_PER_FRAME: usize = 256;

/// After this time without news, the app gives its free memory back.
const REST: Duration = Duration::from_secs(3);

/// After this time at the same place, the images far from the screen go away.
const LONG_REST: Duration = Duration::from_secs(30);

/// The panel for the token, in place of the grid.
#[derive(PartialEq)]
enum SignInPanel {
    Closed,
    Open(Option<SharedString>),
    /// The server checks the token.
    Checking,
}

/// A place where the user was before.
struct Visit {
    slug: Option<Arc<str>>,
    /// The search over this channel.
    search: Option<Search>,
    scroll: f32,
}

pub struct Browser {
    engine: Arc<Engine>,
    events: Receiver<Event>,
    /// The number of the current opening; see [`Engine::open`].
    open: u64,
    slug: Option<Arc<str>>,
    channel: ChannelState,
    /// The results are in the grid, in place of `channel`.
    search: Option<Search>,
    /// The text of the search.
    field: Entity<Field>,
    selection: Selection,
    batch: Batch,
    exports: Exports,
    /// The words of the search in all of Are.na.
    finder: Entity<Field>,
    history: Vec<Visit>,
    thumbs: Thumbs,
    /// The images in the grid move, if the user wants it.
    plays: bool,
    /// The images that move now.
    moving: Vec<ThumbJob>,
    /// Draws the window again for the next frame of an image.
    play_timer: Option<Task<()>>,
    /// Draws the window each second, while it shows how old something is.
    clock: Option<Task<()>>,
    /// Saves the place of the window after its movement.
    place_timer: Option<Task<()>>,
    /// Gives free memory back to the system when the app has a rest.
    rest_timer: Option<Task<()>>,
    /// What the grid shows: the page, the items and the size of the images.
    place: (u64, Range<usize>, u32),
    /// The last change of `place`.
    moved: Instant,
    /// Something waits until the user stays at a place.
    waits: bool,
    scroll: UniformListScrollHandle,
    scrollbar: Scrollbar,
    /// The visible items in a drag of the scrollbar, and since when.
    drag: (Range<usize>, Instant),
    /// A scroll position to set when the content is there.
    restore: Option<f32>,
    /// The grid of this frame, and its place.
    grid: Grid,
    space: Space,
    zoom: Zoom,
    slider: Slider,
    /// The mouse went down on an empty part of the title bar.
    title_press: bool,
    /// The last scroll event that changed the size.
    wheel: Option<Instant>,
    /// The size of the images that the grid needs, in pixels.
    px: u32,
    visible: Range<usize>,
    /// The last request to the engine; the same one is not sent twice.
    asked: Option<(Range<usize>, u32, bool)>,
    down: bool,
    message: Option<SharedString>,
    /// Are.na says that the results need its Premium plan.
    no_plan: bool,
    menu: Option<Menu>,
    note: Option<menu::Note>,
    /// The connections that the user made.
    links: Links,
    /// There is no token, so the header offers the sign-in.
    guest: bool,
    sign_in: SignInPanel,
    /// The panel asks for a token that can write.
    needs_write: bool,
    /// The channels of the user who is signed in.
    sidebar: Option<Entity<Sidebar>>,
    sidebar_open: bool,
    channel_order: ChannelOrder,
    /// The channels whose blocks have another order than the normal one.
    block_orders: HashMap<Arc<str>, BlockOrder>,
    /// The buttons for the two orders.
    channel_order_spot: Spot,
    block_order_spot: Spot,
    sort_spot: Spot,
    scope_spot: Spot,
    settings_open: bool,
    palette: Option<Entity<Palette>>,
    /// The panel for a pasted block.
    adder: Option<Entity<Adder>>,
    /// The block that the user moves with the mouse.
    carried: Option<Carried>,
    /// The user can move the blocks of the grid.
    orders: bool,
    /// The changes to channels and to the texts of blocks.
    revisions: Revisions,
    /// The user holds files from another app over the window.
    holds_files: bool,
    /// What had the keys before the palette.
    before_palette: Option<FocusHandle>,
    sync: SyncState,
    /// What the sidebar and the header show of `sync`.
    mark: Mark,
    /// The search in images.
    sights: Sights,
    /// The engine keeps the model for the search in the memory.
    warm: bool,
    /// The user turned off the search with a description, and Ashlar deleted
    /// its model.
    deleted: bool,
    /// The user does not want the offer of the search with a description.
    declined: bool,
    /// The block below the mouse, if it can show "More like this".
    over: Option<usize>,
    /// The size of the local data, in bytes.
    storage: Option<u64>,
    /// The original images and files, for the settings page.
    originals: Option<Originals>,
    care: Care,
    activity: Option<Activity>,
    places: Places,
    /// One block in the full window.
    viewer: Entity<Viewer>,
    /// The position of the block in `viewer`, and the last step to it.
    at: usize,
    step: isize,
    /// A block to open outside of Ashlar, when its data is here.
    outside: Option<u64>,
    /// The file that the engine gets now.
    file: Option<Original>,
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
        let zoom = Zoom::new(engine.block_size());
        let (plays, declined) = (engine.plays_grid(), engine.declined_scenes());
        let (channel_order, block_orders) = (engine.channel_order(), engine.block_orders());
        let links = Links::new(engine.recent_channels(), engine.is_silent());
        let focus = cx.focus_handle();
        let viewer = cx.new(|cx| Viewer::new(engine.clone(), focus.clone(), cx));
        cx.subscribe(&viewer, |this, _, go: &Go, cx| match go {
            Go::Close => this.close_block(cx),
            Go::Step(step) => this.step_block(*step, cx),
            Go::Channel(slug) => this.open(slug.clone(), cx),
            Go::Open(block) => this.open_outside(block, cx),
            Go::Menu(at) => this.open_menu(this.at, *at, cx),
            Go::Order(button) => {
                this.menu = Some(Menu::Others(*button));
                cx.notify();
            }
        })
        .detach();
        let field = cx.new(|cx| Field::new(search::HINT, cx));
        cx.subscribe(&field, |this, _, _: &Changed, cx| this.ask_search(true, cx))
            .detach();
        let finder = cx.new(|cx| Field::new(explore::HINT, cx));
        Self {
            engine,
            events,
            open: 0,
            slug: None,
            channel: ChannelState::default(),
            search: None,
            field,
            finder,
            selection: Selection::default(),
            batch: Batch::default(),
            exports: Exports::default(),
            history: Vec::new(),
            thumbs: Thumbs::default(),
            plays,
            moving: Vec::new(),
            play_timer: None,
            clock: None,
            place_timer: None,
            rest_timer: None,
            place: Default::default(),
            moved: Instant::now(),
            waits: false,
            scroll: UniformListScrollHandle::new(),
            scrollbar: Scrollbar::default(),
            drag: (0..0, Instant::now()),
            restore: None,
            warm: false,
            deleted: false,
            declined,
            grid: Grid {
                bands: Bands::NONE,
                columns: 1,
                cell: 1.0,
                caption: cell::CAPTION,
                gap: GAP,
            },
            space: Space {
                width: 1.0,
                height: 1.0,
                caption: cell::CAPTION,
                items: 0,
                bands: Bands::NONE,
            },
            zoom,
            slider: Slider::default(),
            title_press: false,
            wheel: None,
            px: 0,
            visible: 0..0,
            asked: None,
            down: true,
            message: None,
            no_plan: false,
            menu: None,
            note: None,
            links,
            guest: false,
            sign_in: SignInPanel::Closed,
            needs_write: false,
            sidebar: None,
            sidebar_open: true,
            channel_order,
            block_orders,
            channel_order_spot: Spot::default(),
            block_order_spot: Spot::default(),
            sort_spot: Spot::default(),
            scope_spot: Spot::default(),
            settings_open: false,
            palette: None,
            adder: None,
            carried: None,
            orders: false,
            revisions: Revisions::default(),
            holds_files: false,
            before_palette: None,
            sync: SyncState::Off,
            mark: Mark::default(),
            sights: Sights::default(),
            over: None,
            storage: None,
            originals: None,
            care: Care::default(),
            activity: None,
            places: Places::default(),
            viewer,
            at: 0,
            step: 1,
            outside: None,
            file: None,
            focus,
            missing: 0,
        }
    }

    /// Opens a channel, and keeps the current place in the history.
    pub fn open(&mut self, slug: Arc<str>, cx: &mut Context<Self>) {
        if self.search.is_none() && self.slug.as_ref() == Some(&slug) {
            return;
        }
        if self.search.is_some() || self.slug.is_some() {
            self.history.push(Visit {
                scroll: self.scroll_top(),
                slug: self.slug.clone(),
                search: self.search.take(),
            });
        }
        let visit = Visit {
            slug: Some(slug),
            search: None,
            scroll: 0.0,
        };
        self.show(visit, cx);
    }

    fn show(&mut self, visit: Visit, cx: &mut Context<Self>) {
        (self.slug, self.search) = (visit.slug, visit.search);
        self.selection = Selection::default();
        self.open_slug();
        self.sign_in = SignInPanel::Closed;
        self.settings_open = false;
        self.leave_block(cx);
        self.select_in_sidebar(cx);
        self.channel = ChannelState::default();
        self.show_edits(cx);
        self.message = None;
        self.no_plan = false;
        self.start_list(visit.scroll);
        self.show_words(cx);
        if let Some(search) = &self.search {
            let query = search.query.clone();
            self.show_query(&query, cx);
            self.ask_search(false, cx);
        }
        cx.notify();
    }

    /// Asks the engine for the blocks of the channel.
    fn open_slug(&mut self) {
        let order = self.block_order();
        let slug = self.slug.clone();
        self.open = slug.map_or(0, |slug| self.engine.open(slug, order));
    }

    fn block_order(&self) -> BlockOrder {
        let order = self.slug.as_ref();
        let order = order.and_then(|slug| self.block_orders.get(slug));
        order.copied().unwrap_or_default()
    }

    /// The grid gets other blocks.
    fn start_list(&mut self, scroll: f32) {
        self.visible = 0..0;
        self.asked = None;
        self.zoom.stop();
        self.set_scroll_top(0.0);
        self.restore = (scroll > 0.0).then_some(scroll);
    }

    /// Shows data that is not on the server, for the measurements.
    pub fn show_local(
        &mut self,
        channel: ChannelState,
        account: Account,
        channels: Vec<Item>,
        cx: &mut Context<Self>,
    ) {
        self.slug = channel.info.as_ref().map(|info| info.slug.clone());
        self.channel = channel;
        self.signed_in(account, cx);
        self.set_channels(channels, cx);
        cx.notify();
    }

    fn signed_in(&mut self, account: Account, cx: &mut Context<Self>) {
        self.guest = false;
        if self.sidebar.is_none() {
            let shows_followed = self.engine.shows_following();
            let sidebar = cx.new(|_| Sidebar::new(account, self.channel_order, shows_followed));
            cx.subscribe(&sidebar, |this, _, OpenPage(address), cx| match *address {
                page::EXPLORE => this.start_explore(cx),
                news => this.open_news(news, cx),
            })
            .detach();
            cx.subscribe(&sidebar, |this, _, WantFollowed(page), _| {
                this.engine.find_following(*page);
            })
            .detach();
            cx.subscribe(&sidebar, |this, _, ShowFollowed(on), _| {
                this.engine.show_following(*on);
            })
            .detach();
            cx.subscribe(&sidebar, |this, _, OpenChannel(slug), cx| {
                this.open(slug.clone(), cx);
            })
            .detach();
            cx.subscribe(&sidebar, |this, _, menu: &ChannelMenu, cx| {
                let (channel, at) = (menu.0.clone(), menu.1);
                this.menu = Some(Menu::Channel { channel, at });
                cx.notify();
            })
            .detach();
            self.sidebar = Some(sidebar);
            self.select_in_sidebar(cx);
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
        self.care_for_sync(&sync, cx);
        // The copy can have more blocks for the search now.
        let is_new = self.sync != sync && matches!(sync, SyncState::Done(_));
        self.sync = sync;
        if is_new {
            self.ask_search(false, cx);
        }
    }

    fn set_channels(&mut self, mut channels: Vec<Item>, cx: &mut Context<Self>) {
        self.links.correct(&mut channels);
        self.revisions.correct(&mut channels);
        if let Some(sidebar) = &self.sidebar {
            sidebar.update(cx, |sidebar, cx| sidebar.set_channels(channels, cx));
        }
        self.refresh_picker(cx);
    }

    fn select_in_sidebar(&self, cx: &mut Context<Self>) {
        let slug = match &self.search {
            Some(search) => search.query.channel.clone(),
            None => self.slug.clone(),
        };
        if let Some(sidebar) = &self.sidebar {
            sidebar.update(cx, |sidebar, cx| sidebar.select(slug, cx));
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
        for index in 0..EVENTS_PER_FRAME {
            let Ok(event) = self.events.try_recv() else {
                return;
            };
            if index == 0 {
                self.rest_later(cx);
            }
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
                self.find_block(cx);
            }
            Event::PageFresh { open, page } if open == current => {
                self.message = None;
                self.channel.mark_fresh(page);
            }
            Event::PageFailed { open, page, error } if open == current => {
                // The budget comes back; the page is wanted again then.
                if error != Error::RateLimited {
                    self.channel.mark_failed(page, error.is_final());
                }
                self.no_plan |= error == Error::NoPlan;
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
                    let old = self.sidebar.take();
                    if old.is_some_and(|old| old.read(cx).account().id != account.id) {
                        self.links.clear();
                        self.batch = Batch::default();
                        self.revisions = Revisions::default();
                    }
                    self.show_parked_form(window, cx);
                    self.offer_failed(cx);
                    self.save_token(token, cx);
                    // A private channel can be available now.
                    self.channel.mark_stale();
                    self.message = None;
                }
                self.sign_in = SignInPanel::Closed;
                self.signed_in(account, cx);
            }
            Event::Guest => {
                self.guest = true;
                self.close_search(cx);
            }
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
            Event::Channels(channels) => {
                self.set_channels(channels, cx);
                self.ask_search(false, cx);
            }
            Event::Unread(unread) => {
                if let Some(sidebar) = &self.sidebar {
                    sidebar.update(cx, |sidebar, cx| sidebar.set_unread(unread, cx));
                }
            }
            Event::Following {
                page,
                channels,
                total,
            } => {
                if let Some(sidebar) = &self.sidebar {
                    sidebar.update(cx, |sidebar, cx| {
                        sidebar.put_followed(page, channels, total, cx);
                    });
                }
            }
            Event::FollowingFailed(_) => {
                if let Some(sidebar) = &self.sidebar {
                    sidebar.update(cx, |sidebar, cx| sidebar.followed_failed(cx));
                }
            }
            Event::Refreshed(slug) => {
                if self.slug.as_ref() == Some(&slug) {
                    self.channel.mark_stale();
                }
                self.ask_search(false, cx);
            }
            Event::Added { number, result } => self.take_added(number, result, cx),
            Event::Shifted {
                number,
                back,
                result,
            } => self.take_shift(number, back, result, cx),
            Event::Revised { number, result } => self.take_revised(number, result, window, cx),
            Event::Created { number, result } => self.take_created(number, result, window, cx),
            Event::Deleted { number, result } => self.take_deleted(number, result, window, cx),
            Event::Texts { item, texts } => self.take_texts(item, texts, cx),
            Event::Results { number, results } => self.take_results(number, results, cx),
            Event::Sync(sync) => self.set_sync(sync, cx),
            Event::Sights(sights) => {
                let old = self.sights;
                self.set_sights(sights, cx);
                self.care_for_sights(old, cx);
            }
            Event::Calls => self.read_calls(),
            Event::Checkup(checkup) => self.take_checkup(checkup),
            Event::Storage(bytes) => self.storage = Some(bytes),
            Event::Originals(originals) => self.originals = Some(originals),
            Event::SignedOut => {
                self.storage = Some(0);
                self.originals = None;
                self.care = Care::default();
                self.sidebar = None;
                self.guest = true;
                self.slug = None;
                self.search = None;
                self.channel = ChannelState::default();
                self.history.clear();
                self.thumbs.clear(window);
                // The sign-out deleted the settings too.
                self.plays = false;
                self.declined = false;
                self.channel_order = ChannelOrder::default();
                self.block_orders.clear();
                self.sights = Sights::default();
                self.leave_block(cx);
                self.viewer.update(cx, |viewer, cx| viewer.clear(cx));
                (self.message, self.menu, self.note) = (None, None, None);
                if self.has_panel() {
                    self.close_palette(window, cx);
                }
                self.links.clear();
                self.batch = Batch::default();
                self.revisions = Revisions::default();
                window.set_window_title("Ashlar");
            }
            Event::Thumb {
                key,
                px,
                pixels,
                shape,
            } => self.thumbs.put(key, px, pixels, shape, window),
            Event::ThumbFailed { key } => self.thumbs.fail(key),
            Event::Block(block) if self.outside == Some(block.id) => {
                self.outside = None;
                self.open_outside(&block, cx);
            }
            Event::BlockFailed { id, .. } if self.outside == Some(id) => {
                self.outside = None;
                cx.open_url(&links::block_url(id));
            }
            Event::File { block, state } => self.take_file(block, state, cx),
            Event::Copied(image) => self.take_copy(image, cx),
            Event::Original { block, file } => self.take_original(block, file, window, cx),
            Event::Saved(file) => self.take_saved(file, cx),
            Event::Lent { block, file } => self.take_lent(block, file, cx),
            Event::MyChannelsWith { block, channels } => self.take_my_channels(block, channels, cx),
            Event::Linked {
                number,
                channel,
                result,
            } => self.take_link(number, channel, result, cx),
            Event::Unlinked { number, result } => self.take_unlink(number, result, cx),
            Event::Comments {
                block,
                page,
                comments,
                total,
            } => {
                let talk = self.viewer.read(cx).talk().clone();
                talk.update(cx, |talk, cx| talk.put(block, page, comments, total, cx));
            }
            Event::CommentsFailed { block, error } => {
                let talk = self.viewer.read(cx).talk().clone();
                talk.update(cx, |talk, cx| talk.failed(block, &error, cx));
            }
            Event::Commented {
                number,
                block,
                result,
            } => {
                let talk = self.viewer.read(cx).talk().clone();
                let note = talk.update(cx, |talk, cx| {
                    talk.commented(number, block, result, window, cx)
                });
                if let Some(note) = note {
                    self.tell(note, cx);
                }
            }
            Event::Erased {
                block,
                comment,
                result,
            } => {
                let talk = self.viewer.read(cx).talk().clone();
                let note = talk.update(cx, |talk, cx| talk.erased(block, comment, result, cx));
                if let Some(note) = note {
                    self.tell(note, cx);
                }
            }
            Event::Block(_)
            | Event::BlockFailed { .. }
            | Event::Picture { .. }
            | Event::PictureFailed { .. }
            | Event::Found { .. }
            | Event::AlsoIn { .. }
            | Event::AlsoFailed { .. } => self.viewer.update(cx, |viewer, _| viewer.apply(event)),
            _ => {}
        }
    }

    /// True when the screen shows all it can show.
    pub fn is_filled(&self, cx: &gpui::App) -> bool {
        let viewer = self.viewer.read(cx);
        if viewer.is_visible() {
            return viewer.is_filled();
        }
        let search = self.search.as_ref();
        if search.is_some_and(|search| search.answered && search.results.places.is_empty()) {
            return true;
        }
        if self.settings_open {
            return self.has_numbers() && self.sync != SyncState::On;
        }
        self.sign_in != SignInPanel::Closed
            || self.list().is_loaded() && self.missing == 0 && !self.visible.is_empty()
    }

    fn row_height(&self) -> f32 {
        self.grid.row_height()
    }

    /// The space above the grid.
    fn above(&self) -> f32 {
        let bars = match self.search {
            Some(_) => BARS,
            None if self.shows_types() => explore::TYPES,
            None => 0.0,
        };
        HEADER + bars
    }

    /// The left side of the header, without the window buttons.
    fn header_left(&self) -> f32 {
        if self.sidebar_width() > 0.0 {
            MARGIN
        } else {
            WINDOW_BUTTONS
        }
    }

    /// The space for the title and the other parts of the header.
    fn header_width(&self) -> f32 {
        let tools = match (self.sidebar_width() > 0.0, &self.sidebar) {
            (true, _) => 0.0,
            (false, Some(_)) => 3.0 * TOOL,
            (false, None) => TOOL,
        };
        self.space.width + MARGIN - self.header_left() - tools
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
        (self.grid.height(self.list().len()) - self.space.height).max(0.0)
    }

    /// Calculates the grid for this frame. The first visible item stays at
    /// the top when the number of columns changes with the window.
    fn layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = window.viewport_size();
        let before = self.space.items;
        self.space = Space {
            width: size.width.as_f32() - self.sidebar_width() - 2.0 * MARGIN,
            height: size.height.as_f32() - self.above(),
            caption: match self.search {
                Some(_) => search::CAPTION,
                None if self.shows_news() => search::CAPTION,
                None => cell::CAPTION,
            },
            items: self.list().len(),
            bands: self.bands(),
        };
        if let Some(layout) = self.zoom.frame(self.space, Instant::now()) {
            self.put(layout);
            if !self.zoom.is_moving() {
                self.engine.save_block_size(self.zoom.wish());
            }
        }
        if self.zoom.needs_frames() {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        if !self.zoom.is_moving() {
            let grid = self.zoom.grid_at_rest(self.space);
            if grid != self.grid {
                let (old, top) = (self.grid, self.scroll_top());
                self.grid = grid;
                // At the start, the first title stays on the screen.
                if top > 0.0 {
                    let first = old.row_at(top, before);
                    let part = (top - old.top_of(first, before)) / old.row_height();
                    let row = grid.top_of(first, self.space.items);
                    self.set_scroll_top((row + part * grid.row_height()).max(0.0));
                }
            }
        }
        if let Some(top) = self.restore.take_if(|_| self.space.items > 0) {
            self.set_scroll_top(top);
        }
        let top = self.scroll_top().max(0.0);
        let bottom = top + self.space.height;
        let visible = self.grid.visible(top, bottom, self.space.items);
        if visible.start != self.visible.start {
            self.down = visible.start > self.visible.start;
        }
        self.visible = visible;
    }

    fn put(&mut self, layout: Layout) {
        self.grid = layout.grid;
        self.set_scroll_top(layout.top);
    }

    /// The zoom, its space and the scroll position, for a new gesture.
    fn zoom(&mut self, cx: &mut Context<Self>) -> (&mut Zoom, Space, f32, Instant) {
        let top = self.scroll_top();
        self.zoom.smooth = moves(cx);
        cx.notify();
        (&mut self.zoom, self.space, top, Instant::now())
    }

    pub fn zoom_step(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.block_is_open(cx) {
            let smooth = moves(cx);
            let viewer = self.viewer.clone();
            return viewer.update(cx, |viewer, cx| viewer.zoom_step(step, smooth, cx));
        }
        let (zoom, space, top, now) = self.zoom(cx);
        zoom.step(step, space, top, now);
    }

    fn zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        if self.block_is_open(cx) {
            let smooth = moves(cx);
            let viewer = self.viewer.clone();
            return viewer.update(cx, |viewer, cx| viewer.zoom_reset(smooth, cx));
        }
        let (zoom, space, top, now) = self.zoom(cx);
        zoom.reset(space, top, now);
    }

    pub fn slide(&mut self, slide: Slide, cx: &mut Context<Self>) {
        let (zoom, space, top, now) = self.zoom(cx);
        match slide {
            Slide::To(part) => zoom.slide(part, space, top, now),
            Slide::End => zoom.release(now),
        }
    }

    pub fn pinch(&mut self, event: &PinchEvent, at: At, cx: &mut Context<Self>) {
        let (zoom, space, top, now) = self.zoom(cx);
        zoom.pinch(1.0 + event.delta, at, space, top, now);
        if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            zoom.release(now);
        }
    }

    /// A scroll with ⌘ or Ctrl changes the size. Gives true when the list
    /// must not get the event.
    fn wheel(&mut self, event: &ScrollEvent, at: At, line: Pixels, cx: &mut Context<Self>) -> bool {
        let distance = event.delta.pixel_delta(line).y.as_f32();
        let now = Instant::now();
        if event.modifiers.secondary(cx) {
            self.wheel = Some(now);
            let (zoom, space, top, now) = self.zoom(cx);
            zoom.wheel((distance * WHEEL_SPEED).exp(), at, space, top, now);
            return true;
        }
        let old = self.wheel.take_if(|old| now - *old > MOMENTUM_PAUSE);
        let same_scroll = event.delta.precise() && event.touch_phase != TouchPhase::Started;
        if old.is_none()
            && same_scroll
            && let Some(wheel) = &mut self.wheel
        {
            *wheel = now;
            return true;
        }
        if self.zoom.is_moving() {
            self.zoom.pan(distance);
            cx.notify();
            return true;
        }
        false
    }

    /// False while the user drags the scrollbar or changes the size.
    fn rests(&mut self, cx: &mut Context<Self>) -> bool {
        if self.zoom.is_held() {
            return false;
        }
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
        // A gesture passes many sizes. The images load again only for the last.
        if self.px == 0 || !self.zoom.is_held() {
            self.px = self.zoom.grid_at_rest(self.space).thumb_px(scale);
            self.thumbs.want(self.px);
        }
        let px = self.px;
        let rests = self.rests(cx);
        let ask = Some((self.visible.clone(), px, rests));
        if self.asked == ask {
            return;
        }
        self.asked = ask;
        if let Some(slug) = &self.slug {
            let pages = match rests {
                true if self.search.is_none() => self.channel.wanted_pages(self.visible.clone()),
                _ => Vec::new(),
            };
            let order = self.block_order();
            self.engine.want_pages(self.open, slug, order, &pages);
        }
        let list = self.list();
        let jobs = load_order(self.visible.clone(), list.len(), self.down)
            .filter_map(|index| {
                let thumb = list.item(index)?.thumb.as_ref()?;
                let key = ThumbKey::new(&thumb.url);
                self.thumbs.needs(key).then(|| ThumbJob {
                    key,
                    url: thumb.url.clone(),
                    px,
                })
            })
            .chain(self.like_job())
            .collect();
        self.engine.want_thumbs(jobs);
    }

    /// Shows the next frames of the images that move: those of the grid, or
    /// that of the open block.
    fn play(&mut self, cx: &mut Context<Self>) {
        self.play_timer = None;
        let (moves, viewer) = (moves(cx), self.viewer.read(cx));
        let covered = viewer.is_visible();
        let block = viewer.moving().filter(|_| covered && moves);
        let mut moving = Vec::new();
        if self.plays && moves {
            let visible = self.visible.clone();
            let items = visible.filter_map(|index| self.list().item(index));
            let jobs = items.filter_map(|item| {
                let url = item.thumb.as_ref()?.url.clone();
                let (key, px) = (ThumbKey::new(&url), self.px);
                Some(ThumbJob { key, url, px })
            });
            moving.extend(jobs.filter(|job| self.thumbs.moves(job.key)));
        }
        // The image of the block goes on from its frame in the grid.
        if let Some(block) = &block {
            moving.retain(|job| job.key != block.key);
            moving.push(block.clone());
        }
        if self.moving != moving {
            self.engine.want_moving(&moving);
            self.thumbs.stop_others(&moving);
            self.moving = moving;
        }
        let now = Instant::now();
        let next = |key| self.engine.next_frame(key);
        let wake = if covered {
            let viewer = self.viewer.clone();
            viewer.update(cx, |viewer, _| viewer.play(now, next))
        } else if self.settings_open || self.sign_in != SignInPanel::Closed {
            None
        } else {
            self.thumbs.play(&self.moving, now, next)
        };
        self.play_timer = wake.map(|time| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(time - now).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
    }

    /// Remembers where the window is, for the next start.
    pub fn watch_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.engine.keep_window(place::of(window, cx));
        let watch = cx.observe_window_bounds(window, |this, window, cx| {
            this.engine.keep_window(place::of(window, cx));
            // A movement gives many places, and only the last one is of use.
            let (engine, wait) = (this.engine.clone(), Duration::from_millis(500));
            let timer = cx.background_executor().timer(wait);
            this.place_timer = Some(cx.background_spawn(async move {
                timer.await;
                engine.save_window();
            }));
        });
        watch.detach();
    }

    /// Waits until no news comes for some time: then no scroll needs the
    /// memory again.
    fn rest_later(&mut self, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(REST);
        self.rest_timer = Some(cx.background_spawn(async move {
            timer.await;
            system::give_memory_back();
        }));
    }

    /// While the user moves, the grid keeps many images for the way back. When
    /// the user stays at one place, the far ones go away.
    fn watch_place_in_grid(&mut self, window: &Window, cx: &mut Context<Self>) {
        let place = (self.open, self.visible.clone(), self.px);
        if self.place == place {
            return;
        }
        self.place = place;
        self.moved = cx.background_executor().now();
        if std::mem::replace(&mut self.waits, true) {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut wait = LONG_REST;
            while !wait.is_zero() {
                cx.background_executor().timer(wait).await;
                let rest = this.update_in(cx, |this, window, cx| {
                    let rest = cx.background_executor().now() - this.moved;
                    let wait = LONG_REST.saturating_sub(rest);
                    if wait.is_zero() {
                        this.waits = false;
                        this.free_far_images(window, cx);
                    }
                    wait
                });
                wait = rest.unwrap_or_default();
            }
        })
        .detach();
    }

    fn free_far_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.list();
        let near = grid::near(self.visible.clone(), list.len());
        let near = near.filter_map(|index| list.item(index)?.thumb.as_ref());
        let near = near.map(|thumb| ThumbKey::new(&thumb.url)).collect();
        if self.thumbs.keep(&near, window) > 0 {
            self.rest_later(cx);
        }
    }

    fn start_clock(&mut self, cx: &mut Context<Self>) {
        self.clock = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    }

    pub fn toggle_play(&mut self, _: &TogglePlay, _: &mut Window, cx: &mut Context<Self>) {
        self.set_plays(!self.plays, cx);
        self.engine.set_plays_grid(self.plays);
    }

    pub fn set_plays(&mut self, on: bool, cx: &mut Context<Self>) {
        self.rest_later(cx);
        self.plays = on;
        cx.notify();
    }

    /// The number of frames of moving images until now, for the measurements.
    pub fn played(&self) -> usize {
        self.thumbs.played
    }

    /// The item with the right shape of its image.
    fn item(&self, index: usize) -> Option<Arc<Item>> {
        let mut item = self.list().item(index)?.clone();
        let key = item.thumb.as_ref().map(|thumb| ThumbKey::new(&thumb.url));
        if let Some((width, height)) = key.and_then(|key| self.thumbs.moving_size(key))
            && let Some(thumb) = &mut Arc::make_mut(&mut item).thumb
        {
            thumb.aspect = width as f32 / height.max(1) as f32;
        }
        Some(item)
    }

    /// A click opens a block here. With ⌘ or Ctrl, it opens the page or the
    /// file of the block.
    fn click(&mut self, index: usize, outside: bool, cx: &mut Context<Self>) {
        let Some(item) = self.list().item(index).cloned() else {
            return;
        };
        self.read_news(index, cx);
        match item.page() {
            Some(page) => self.open(page.clone(), cx),
            // The server does not have it yet.
            _ if item.key().is_draft() => {}
            _ if outside => {
                self.outside = Some(item.id);
                self.engine.want_blocks(vec![self.job(index, &item)]);
            }
            _ => {
                self.click_result();
                let news = item.news.as_ref();
                if news.is_some_and(|news| news.words.is_some()) {
                    self.viewer.update(cx, |viewer, _| viewer.show_talk());
                }
                self.open_block(index, cx);
            }
        }
    }

    fn job(&self, index: usize, item: &Item) -> BlockJob {
        if let Some(search) = &self.search {
            return search.job(index, item.id);
        }
        BlockJob {
            slug: self.slug.clone().unwrap_or_default(),
            order: self.block_order(),
            page: self.channel.page_of(index),
            id: item.id,
        }
    }

    fn block_is_open(&self, cx: &gpui::App) -> bool {
        self.viewer.read(cx).is_open()
    }

    /// Shows one block in the full window.
    pub fn open_block(&mut self, index: usize, cx: &mut Context<Self>) {
        self.at = index;
        self.outside = None;
        self.set_cursor(index);
        let smooth = moves(cx);
        self.viewer.update(cx, |viewer, cx| viewer.show(smooth, cx));
        cx.notify();
    }

    /// Plays the file of the open block when its data is here, without sound.
    pub fn play_block(&mut self, cx: &mut Context<Self>) {
        self.viewer.update(cx, |viewer, _| viewer.start());
    }

    pub fn close_block(&mut self, cx: &mut Context<Self>) {
        self.rest_later(cx);
        self.forget_file(cx);
        let smooth = moves(cx);
        self.viewer
            .update(cx, |viewer, cx| viewer.close(smooth, cx));
        cx.notify();
    }

    /// Removes the block without a movement: another page comes.
    fn leave_block(&mut self, cx: &mut Context<Self>) {
        self.rest_later(cx);
        self.forget_file(cx);
        self.outside = None;
        self.viewer.update(cx, |viewer, _| viewer.shut());
    }

    /// The next block (1) or the previous one (-1). It can be on a page that
    /// is not here. The channels are not blocks.
    fn neighbor(&self, index: usize, step: isize) -> Option<usize> {
        let mut index = index;
        loop {
            index = index.checked_add_signed(step)?;
            if index >= self.list().len() {
                return None;
            }
            let item = self.list().item(index);
            if item.is_none_or(|item| item.is_block()) {
                return Some(index);
            }
        }
    }

    /// True when the open block shows its original image.
    pub fn block_is_filled(&self, cx: &gpui::App) -> bool {
        self.viewer.read(cx).is_filled()
    }

    pub fn step_block(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(index) = self.neighbor(self.at, step) else {
            return;
        };
        self.forget_file(cx);
        (self.at, self.step) = (index, step);
        self.set_cursor(index);
        self.reveal(index);
        cx.notify();
    }

    /// The grid follows the open block, so that the block goes back to a
    /// place that the user sees.
    fn reveal(&mut self, index: usize) {
        if let Some(layout) = self.zoom.stop() {
            self.put(layout);
        }
        let row = self.row_height();
        let top = self.grid.top_of(index, self.list().len());
        let screen = self.space.height;
        let now = self.scroll_top();
        if top < now || top + row > now + screen {
            let top = top - (screen - row).max(0.0) / 2.0;
            self.set_scroll_top(top.clamp(0.0, self.max_scroll_top()));
        }
    }

    /// After a change of the channel, the open block can have a new place.
    fn find_block(&mut self, cx: &mut Context<Self>) {
        let id = self.viewer.read(cx).id();
        if let Some(index) = id.and_then(|id| self.list().moved(id, self.at)) {
            self.at = index;
            self.reveal(index);
        }
    }

    /// Opens the page of a block in the browser, or its file in its app.
    fn open_outside(&mut self, block: &Block, cx: &mut Context<Self>) {
        match (&block.file, &block.source) {
            (Some(file), _) if block.kind == Kind::Attachment => {
                self.file = Some(file.clone());
                self.engine.fetch_file(file.clone());
            }
            (_, Some(source)) if matches!(block.kind, Kind::Link | Kind::Embed) => {
                cx.open_url(&source.url);
            }
            _ => cx.open_url(&links::block_url(block.id)),
        }
    }

    fn take_file(&mut self, block: u64, state: FileState, cx: &mut Context<Self>) {
        let Some(file) = self.file.take_if(|file| file.block == block) else {
            return;
        };
        let shows = self.viewer.read(cx).id() == Some(block);
        let (text, state) = match state {
            FileState::Ready(path) => {
                // Anybody can add a file to an open channel. The system
                // starts only what is a document for sure.
                if file.is_document() {
                    cx.open_with_system(&path);
                } else {
                    cx.reveal_path(&path);
                }
                (None, None)
            }
            FileState::Failed(error) => (Some(error.clone()), Some(FileState::Failed(error))),
            state => {
                self.file = Some(file);
                (Some("Downloads the file…".into()), Some(state))
            }
        };
        if shows {
            self.viewer
                .update(cx, |viewer, cx| viewer.set_file(state, cx));
        } else {
            self.message = text.map(Into::into);
        }
    }

    /// A file must not open after the user left its block.
    fn forget_file(&mut self, cx: &mut Context<Self>) {
        if self.file.take().is_some() {
            self.engine.forget_file();
            self.viewer
                .update(cx, |viewer, cx| viewer.set_file(None, cx));
        }
    }

    /// Tells the block view what it shows in this frame.
    fn prepare_block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let viewer = self.viewer.clone();
        if !viewer.read(cx).is_visible() {
            return viewer.update(cx, |viewer, cx| viewer.frame(Scene::default(), window, cx));
        }
        // For example in a window with a new size.
        if self.block_is_open(cx) && !self.visible.contains(&self.at) {
            self.reveal(self.at);
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        // The page of the block came, and the block is a channel.
        let item = self.list().item(self.at);
        if item.is_some_and(|item| item.page().is_some()) {
            let next = self.neighbor(self.at, self.step);
            match next.or_else(|| self.neighbor(self.at, -self.step)) {
                Some(index) => self.at = index,
                None => return self.leave_block(cx),
            }
        }
        let (at, side) = (self.at, self.grid.cell);
        let item = self.item(at);
        let (next, previous) = (self.neighbor(at, 1), self.neighbor(at, -1));
        let near = [Some(at), next, previous].into_iter().flatten();
        let near = near.filter_map(|index| {
            let item = self.list().item(index)?;
            Some((item.clone(), self.job(index, item)))
        });
        let near = near.collect();
        let items = self.space.items;
        let (row, column) = (self.grid.top_of(at, items), self.grid.column_of(at, items));
        let cell = Rect {
            left: self.sidebar_width() + MARGIN + column as f32 * (side + GAP),
            top: self.above() + row - self.scroll_top(),
            width: side,
            height: side,
        };
        let thumb = item.as_ref().and_then(|item| item.thumb.as_ref());
        let image = thumb.map_or(cell, |thumb| {
            let place = cell::image_place(side, thumb.aspect);
            Rect {
                left: cell.left + place.left,
                top: cell.top + place.top,
                ..place
            }
        });
        let key = thumb.map(|thumb| ThumbKey::new(&thumb.url));
        let info = self.channel.info.as_ref();
        let title = info.map(|info| info.title.clone().into());
        let scene = Scene {
            channel: match self.search {
                Some(_) => "Search".into(),
                None => title.unwrap_or_default(),
            },
            // A result shows all its channels.
            slug: self.slug.clone().filter(|_| self.search.is_none()),
            index: at,
            total: self.space.items,
            item,
            has_next: next.is_some(),
            has_previous: previous.is_some(),
            near,
            small: key.and_then(|key| self.thumbs.draw(key)),
            plays: key.is_some_and(|key| self.thumbs.is_playing(key)),
            size: key.and_then(|key| self.thumbs.moving_size(key)),
            cell,
            image,
            can_like: self.can_like() && key.is_some(),
            can_connect: self.item_to_connect(None, cx).is_some(),
            can_edit: self
                .item_to_connect(None, cx)
                .is_some_and(|item| self.can_edit(&item, cx)),
            can_comment: self.sidebar.is_some(),
        };
        viewer.update(cx, |viewer, cx| viewer.frame(scene, window, cx));
    }

    pub fn open_sign_in(&mut self, _: &SignIn, _: &mut Window, cx: &mut Context<Self>) {
        if self.sign_in == SignInPanel::Closed {
            self.leave_block(cx);
            (self.sign_in, self.needs_write) = (SignInPanel::Open(None), false);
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
        self.leave_block(cx);
        self.settings_open = true;
        self.engine.measure_storage();
        self.engine.measure_originals();
        self.begin_care(cx);
    }

    /// The commands that make sense now, for the palette.
    fn commands(&self, cx: &gpui::App) -> Vec<(&'static str, Box<dyn Action>)> {
        let signed_in = self.sidebar.is_some();
        let paste = match self.channel_to_fill(cx) {
            Some(_) => "Add from the Clipboard",
            None => "Open the Copied Link",
        };
        let mut commands: Vec<(&'static str, Box<dyn Action>)> = vec![
            (paste, Box::new(Paste)),
            ("Refresh", Box::new(Refresh)),
            ("Larger Blocks", Box::new(ZoomIn)),
            ("Smaller Blocks", Box::new(ZoomOut)),
            ("Default Block Size", Box::new(ZoomReset)),
            ("Go to the Top", Box::new(Top)),
            ("Go to the End", Box::new(Bottom)),
            (
                if self.plays {
                    "Stop the Images in the Grid"
                } else {
                    "Play the Images in the Grid"
                },
                Box::new(TogglePlay),
            ),
            ("Settings", Box::new(OpenSettings)),
            ("Show the Data Folder", Box::new(ShowDataFolder)),
            (
                match self.activity {
                    Some(_) => "Hide the Requests to Are.na",
                    None => "Show the Requests to Are.na",
                },
                Box::new(ToggleActivity),
            ),
        ];
        if self.search.is_none() && self.own_channel(cx).is_some() {
            commands.insert(0, ("Filter This Channel", Box::new(FilterChannel)));
        }
        if self.own_channel(cx).is_some() {
            commands.push(("Edit This Channel…", Box::new(EditChannel)));
            commands.push(("Delete This Channel…", Box::new(DeleteChannel)));
        }
        if signed_in {
            commands.insert(0, ("New Channel…", Box::new(NewChannel)));
            if self.channel_to_fill(cx).is_some() {
                commands.insert(0, ("New Text…", Box::new(NewText)));
            }
            commands.insert(0, ("Search in Your Channels", Box::new(OpenSearch)));
        }
        if signed_in {
            commands.push(("Search in All of Are.na", Box::new(SearchArena)));
            commands.push(("Feed", Box::new(OpenFeed)));
            commands.push(("Explore Are.na", Box::new(OpenExplore)));
            commands.push(("Notifications", Box::new(OpenNotices)));
        }
        if self.explores().is_some() {
            commands.push(("Shuffle the Results", Box::new(Shuffle)));
        }
        if self.unread(cx) > 0 {
            commands.push(("Mark All Notifications as Read", Box::new(ReadNotices)));
        }
        let block = self.block_is_open(cx);
        if block {
            commands.insert(0, ("Comments", Box::new(ToggleComments)));
        } else if signed_in && !self.list().is_empty() {
            commands.push(("Select All Blocks", Box::new(SelectAll)));
        }
        if self.item_to_like(cx).is_some() {
            commands.insert(0, ("More Like This Image", Box::new(MoreLikeThis)));
        }
        if self.item_to_connect(None, cx).is_some() {
            commands.insert(0, ("Connect to a Channel…", Box::new(Connect)));
        }
        let block_to_edit = self.item_to_connect(None, cx);
        if block_to_edit.is_some_and(|item| self.can_edit(&item, cx)) {
            commands.insert(0, ("Edit the Block…", Box::new(EditBlock)));
        }
        if self.item_to_remove(None, cx).is_some() {
            commands.insert(0, ("Remove from the Channel", Box::new(RemoveBlock)));
            if self.can_order(cx) {
                commands.insert(
                    0,
                    ("Move to the Bottom of the Channel", Box::new(MoveToBottom)),
                );
                commands.insert(0, ("Move to the Top of the Channel", Box::new(MoveToTop)));
            }
        }
        if self.channel_link().is_some() {
            commands.push(("Copy the Link to This Channel", Box::new(CopyChannelLink)));
        }
        if let Some(index) = self.target(None, cx) {
            commands.insert(0, ("Copy the Link to the Block", Box::new(CopyLink)));
            if self.file_at(index).is_some() {
                commands.insert(0, ("Save the File…", Box::new(SaveFile)));
            }
        }
        if self.image_to_copy(cx).is_some() {
            commands.insert(0, ("Copy the Image", Box::new(CopyImage)));
        }
        if self.has_block_order(cx) {
            for order in BlockOrder::ALL {
                if order != self.block_order() {
                    commands.push((order_blocks(order), Box::new(OrderBlocks(order))));
                }
            }
        }
        if block || self.search.is_some() || !self.history.is_empty() {
            commands.insert(0, ("Back", Box::new(Back)));
        }
        if block {
            commands.insert(0, ("Show or Hide the Information", Box::new(ToggleInfo)));
            commands.insert(0, ("Previous Block", Box::new(PreviousBlock)));
            commands.insert(0, ("Next Block", Box::new(NextBlock)));
            if self.viewer.read(cx).media().is_some() {
                commands.insert(0, ("Sound On or Off", Box::new(ToggleSound)));
                commands.insert(0, ("Play or Pause", Box::new(PlayOrScroll)));
            }
        }
        if signed_in {
            let (sidebar, sync) = (self.sidebar_open, self.sync != SyncState::Off);
            for order in ChannelOrder::ALL {
                if order != self.channel_order {
                    commands.push((order_channels(order), Box::new(OrderChannels(order))));
                }
            }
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
                commands.push(("Check the Local Data", Box::new(CheckData)));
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
        if updates::are_here() {
            commands.push(("Check for Updates…", Box::new(CheckForUpdates)));
        }
        commands.push(("Quit Ashlar", Box::new(Quit)));
        commands
    }

    pub fn open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            return self.close_palette(window, cx);
        }
        if self.has_panel() {
            self.close_palette(window, cx);
        }
        let commands = self.commands(cx);
        let mut channels = self.my_channels(cx);
        if let Some(sidebar) = &self.sidebar {
            let own: Vec<u64> = channels.iter().map(|channel| channel.id).collect();
            let followed = sidebar.read(cx).followed();
            channels.extend(followed.filter(|it| !own.contains(&it.id)).cloned());
        }
        let palette = cx.new(|cx| Palette::new(commands, &channels, cx));
        self.show_palette(palette, false, window, cx);
    }

    /// The channel for the filter of the search.
    fn pick_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let channels = self.my_channels(cx);
        let palette = cx.new(|cx| Palette::of_channels(&channels, cx));
        self.show_palette(palette, true, window, cx);
    }

    fn my_channels(&self, cx: &gpui::App) -> Vec<Item> {
        let sidebar = self.sidebar.as_ref();
        sidebar.map_or_else(Vec::new, |sidebar| sidebar.read(cx).channels().to_vec())
    }

    fn show_palette(
        &mut self,
        palette: Entity<Palette>,
        filters: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(
            &palette,
            window,
            move |this, _, closed: &palette::Closed, window, cx| {
                this.close_palette(window, cx);
                match closed.0.clone() {
                    Some(Choice::Command(action)) => window.dispatch_action(action, cx),
                    Some(Choice::Channel(slug)) if filters => {
                        this.filter(|query| query.channel = Some(slug), cx);
                    }
                    Some(Choice::Channel(slug)) => this.open(slug, cx),
                    Some(Choice::AllChannels) => this.filter(|query| query.channel = None, cx),
                    None => {}
                }
            },
        )
        .detach();
        self.before_palette = window.focused(cx);
        window.focus(&palette.focus_handle(cx), cx);
        self.palette = Some(palette);
        cx.notify();
    }

    /// A panel lies over the window, and has the keys.
    fn has_panel(&self) -> bool {
        self.palette.is_some()
            || self.links.picker.is_some()
            || self.adder.is_some()
            || self.revisions.panel.is_some()
    }

    /// Closes the panel over the window.
    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.palette, self.links.picker, self.adder) = (None, None, None);
        self.links.pieces.clear();
        self.links.many.clear();
        self.revisions.panel = None;
        self.forget_text();
        let field = self.field.focus_handle(cx);
        let before = self.before_palette.take();
        let focus = before.filter(|before| *before == field);
        window.focus(focus.as_ref().unwrap_or(&self.focus), cx);
        cx.notify();
    }

    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            return cx.notify();
        }
        if self.carried.take().is_some() {
            cx.stop_active_drag(window);
            return cx.notify();
        }
        if self.has_panel() {
            if self.can_leave_form(cx) {
                self.leave_palette(window, cx);
            }
            return;
        }
        // This note stays until the user saw it.
        let fails = |note: &mut menu::Note| matches!(note.act, Some(Act::TryAgain | Act::NewToken));
        if self.note.take_if(fails).is_some() {
            self.forget_failed();
            return cx.notify();
        }
        if self.sign_in != SignInPanel::Closed {
            self.sign_in = SignInPanel::Closed;
            return cx.notify();
        }
        if self.settings_open {
            self.settings_open = false;
            return cx.notify();
        }
        if self.block_is_open(cx) {
            if self.viewer.read(cx).is_writing(window, cx) {
                return window.focus(&self.focus, cx);
            }
            return self.close_block(cx);
        }
        if self.is_selecting() {
            return self.select_nothing(cx);
        }
        if self.search.is_some() {
            return self.search_back(cx);
        }
        if let Some(visit) = self.history.pop() {
            self.show(visit, cx);
        }
    }

    fn refresh(&mut self, _: &Refresh, window: &mut Window, cx: &mut Context<Self>) {
        if self.shows_news()
            && !self.block_is_open(cx)
            && let Some(slug) = self.slug.clone()
        {
            self.open_news(&slug, cx);
        }
        if self.has_random_results() && !self.block_is_open(cx) {
            self.shuffle(&Shuffle, window, cx);
        }
        let talk = self.viewer.read(cx).talk().clone();
        talk.update(cx, |talk, cx| {
            if talk.is_open() {
                talk.open(cx);
            }
        });
        self.channel.mark_stale();
        self.thumbs.retry();
        self.engine.refresh_channels();
        if let Some(sidebar) = &self.sidebar {
            sidebar.update(cx, |sidebar, cx| sidebar.refresh_followed(cx));
        }
        self.message = None;
        self.no_plan = false;
        self.asked = None;
        self.ask_search(false, cx);
        cx.notify();
    }

    fn scroll_by(&mut self, screens: f32, window: &Window, cx: &mut Context<Self>) {
        if self.block_is_open(cx) {
            let viewer = self.viewer.clone();
            return viewer.update(cx, |viewer, cx| viewer.scroll(screens, cx));
        }
        let screen =
            window.viewport_size().height.as_f32() - self.above() - self.row_height() / 2.0;
        self.scroll_to(self.scroll_top() + screens * screen, cx);
    }

    fn scroll_to(&mut self, top: f32, cx: &mut Context<Self>) {
        if let Some(layout) = self.zoom.stop() {
            self.put(layout);
            self.engine.save_block_size(self.zoom.wish());
        }
        self.set_scroll_top(top.clamp(0.0, self.max_scroll_top()));
        cx.notify();
    }

    /// On macOS the top of the window is ours, so Ashlar moves the window.
    fn press_title(&mut self, event: &MouseDownEvent, window: &mut Window, _: &mut Context<Self>) {
        if !cfg!(target_os = "macos") {
            return;
        }
        if event.click_count == 2 {
            window.titlebar_double_click();
        } else {
            self.title_press = true;
        }
    }

    fn drag_title(&mut self, event: &MouseMoveEvent, window: &mut Window, _: &mut Context<Self>) {
        let press = std::mem::take(&mut self.title_press);
        if press && event.pressed_button == Some(MouseButton::Left) {
            window.start_window_move();
        }
    }

    fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let info = self.channel.info.as_ref();
        let title = info.map(|info| SharedString::from(info.title.clone()));
        let owner = info.filter(|info| !info.owner.is_empty()).map(|info| {
            let owner = div().flex_none().text_color(theme.text_muted);
            let owner = owner.child(SharedString::from(info.owner.clone()));
            let Some(home) = info.home.clone() else {
                return owner.into_any_element();
            };
            let owner = owner
                .id("owner")
                .debug_selector(|| "owner".into())
                .cursor_pointer()
                .hover(|style| style.text_color(theme.text))
                .tooltip(tip("Show the channels of this person"))
                .on_click(cx.listener(move |this, _, _, cx| this.open(home.clone(), cx)));
            control(owner).into_any_element()
        });
        let about = info.and_then(|info| info.about.clone()).map(|about| {
            let about = SharedString::from(about);
            let line = div().min_w_0().truncate().text_color(theme.text_muted);
            line.child(about)
        });
        let back = (!self.history.is_empty()).then(|| {
            div()
                .id("back")
                .px_2()
                .cursor_pointer()
                .text_color(theme.text_muted)
                .hover(|style| style.text_color(theme.text))
                .tooltip(tip_for("Back", Back))
                .on_click(cx.listener(|this, _, window, cx| this.back(&Back, window, cx)))
                .child("←")
        });
        let right = self.message.clone().or_else(|| {
            let total = self.channel.len();
            let name = if self.shows_page() { "channel" } else { "item" };
            // The news have no number: the server does not know it.
            let info = info.filter(|_| !self.shows_news());
            info.map(|_| plural(total, name).into())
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
            .children(owner)
            .children(title.map(|title| div().min_w_0().truncate().child(title)))
            .children(about)
            .child(div().flex_1())
            .children(self.hidden_progress(theme).map(control))
            .children(right.map(|text| {
                div()
                    .debug_selector(|| "total".into())
                    .flex_none()
                    .text_color(theme.text_muted)
                    .child(text)
            }))
            .children(self.read_button(theme, cx).map(control))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .children(self.filter_button(theme, cx).map(control))
                    .children(self.block_order_button(theme, cx).map(control)),
            )
            .children(self.zoom_control(theme, cx).map(control))
            .children(self.sign_in_button(theme, cx).map(control))
    }

    /// The buttons that are always in the window. They are above the sidebar,
    /// or in the header when there is none.
    fn sidebar_button(&self, theme: &Theme) -> impl IntoElement + use<> {
        let text = if self.sidebar_open {
            "Hide the sidebar"
        } else {
            "Show the sidebar"
        };
        tool("tool-sidebar", tools::SIDEBAR, false, theme)
            .tooltip(tip_for(text, ToggleSidebar))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSidebar), cx))
    }

    fn search_button(&self, theme: &Theme) -> impl IntoElement + use<> {
        tool("tool-search", tools::LENS, self.search.is_some(), theme)
            .tooltip(tip_for("Search in your channels", OpenSearch))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSearch), cx))
    }

    fn commands_button(&self, theme: &Theme) -> impl IntoElement + use<> {
        tool("tool-commands", tools::COMMANDS, false, theme)
            .tooltip(tip_for("Commands", OpenPalette))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenPalette), cx))
    }

    fn new_channel_button(&self, theme: &Theme) -> impl IntoElement + use<> {
        tool("tool-new", tools::ADD, false, theme)
            .debug_selector(|| "tool-new".into())
            .tooltip(tip_for("New channel", NewChannel))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(NewChannel), cx))
    }

    fn channel_order_button(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_open = matches!(self.menu, Some(Menu::Channels(_)));
        tool("tool-channels", tools::ORDER, is_open, theme)
            .tooltip(tip("Order of the channels"))
            .child(self.channel_order_spot.mark())
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = Some(Menu::Channels(this.channel_order_spot.get()));
                cx.notify();
            }))
    }

    /// The grid shows the blocks of a channel.
    fn shows_channel(&self) -> bool {
        self.sign_in == SignInPanel::Closed
            && !self.settings_open
            && self.search.is_none()
            && !self.channel.is_empty()
    }

    /// The grid has a page that is not a channel, such as the one of a person.
    fn shows_page(&self) -> bool {
        self.slug.as_ref().is_some_and(|slug| page::is_page(slug))
    }

    /// The order can change. An open block would lose its neighbors.
    fn has_block_order(&self, cx: &gpui::App) -> bool {
        self.shows_channel() && !self.shows_page() && !self.block_is_open(cx)
    }

    fn filter_button(&self, theme: &Theme, cx: &gpui::App) -> Option<impl IntoElement + use<>> {
        let show = self.shows_channel() && self.own_channel(cx).is_some();
        show.then(|| {
            tool("tool-filter", tools::FILTER, false, theme)
                .tooltip(tip_for("Filter this channel", FilterChannel))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(FilterChannel), cx))
        })
    }

    fn block_order_button(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let is_open = matches!(self.menu, Some(Menu::Blocks(_)));
        let on = is_open || self.block_order() != BlockOrder::Channel;
        let button = tool("tool-blocks", tools::ORDER, on, theme)
            .tooltip(tip("Order of the blocks"))
            .child(self.block_order_spot.mark())
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = Some(Menu::Blocks(this.block_order_spot.get()));
                cx.notify();
            }));
        (self.shows_channel() && !self.shows_page()).then_some(button)
    }

    /// The top of the sidebar.
    fn sidebar_tools(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // The last icon is in line with the numbers of the blocks.
        let side = 16.0 - (TOOL - 16.0) / 2.0;
        div()
            .absolute()
            .top_0()
            .left_0()
            .w(px(sidebar::WIDTH))
            .h(px(HEADER))
            .pl(px(if cfg!(target_os = "macos") {
                WINDOW_BUTTONS
            } else {
                side
            }))
            .pr(px(side))
            .flex()
            .items_center()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_title))
            .child(control(self.sidebar_button(theme)))
            .child(div().flex_1())
            .child(control(self.new_channel_button(theme)))
            .child(control(self.channel_order_button(theme, cx)))
            .child(control(self.search_button(theme)))
            .child(control(self.commands_button(theme)))
    }

    /// The same buttons in the header, when the sidebar does not show. A guest
    /// has no channels, so there is only the button for the commands.
    fn header_tools(&self, theme: &Theme) -> Option<impl IntoElement + use<>> {
        let signed_in = self.sidebar.is_some();
        (self.sidebar_width() == 0.0).then(|| {
            div()
                .flex_none()
                .flex()
                .when(signed_in, |tools| {
                    tools
                        .child(control(self.sidebar_button(theme)))
                        .child(control(self.search_button(theme)))
                })
                .child(control(self.commands_button(theme)))
        })
    }

    /// The slider for the size, between a small and a large square.
    fn zoom_control(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let grid = self.shows_channel() && self.header_width() >= SLIDER_SPACE;
        let part = self.zoom.part(self.space).filter(|_| grid)?;
        let (muted, text) = (theme.text_muted, theme.text);
        let square = |id: &'static str, side: f32, step: isize| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .group(id)
                .size(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.zoom_step(step, cx)))
                .child(
                    div()
                        .size(px(side))
                        .border_1()
                        .border_color(muted)
                        .group_hover(id, move |style| style.border_color(text)),
                )
        };
        let browser = cx.weak_entity();
        let slide = move |slide, cx: &mut gpui::App| {
            let _ = browser.update(cx, |this, cx| this.slide(slide, cx));
        };
        let control = div()
            .flex_none()
            .flex()
            .items_center()
            // The large square is in line with the edge of the grid.
            .mr(px(-8.0))
            .child(square("smaller", 7.0, -1).tooltip(tip_for("Smaller blocks", ZoomOut)))
            .child(self.slider.show(part, slide, theme).w(px(SLIDER)))
            .child(square("larger", 12.0, 1).tooltip(tip_for("Larger blocks", ZoomIn)));
        Some(control)
    }

    /// Takes the pinch and the scroll events before the list gets them.
    fn sensor(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let browser = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let at = move |position: Point<Pixels>| {
                    let place = position - bounds.origin;
                    At::Point(place.x.as_f32() - MARGIN, place.y.as_f32())
                };
                window.on_mouse_event({
                    let (browser, hitbox) = (browser.clone(), hitbox.clone());
                    move |event: &PinchEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && hitbox.should_handle_scroll(window) {
                            let at = at(event.position);
                            let _ = browser.update(cx, |this, cx| this.pinch(event, at, cx));
                            cx.stop_propagation();
                        }
                    }
                });
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && hitbox.should_handle_scroll(window) {
                        let (at, line) = (at(event.position), window.line_height());
                        let taken = browser.update(cx, |this, cx| this.wheel(event, at, line, cx));
                        if taken.unwrap_or(false) {
                            cx.stop_propagation();
                        }
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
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
            _ if self.needs_write => "Your local data stays.".into(),
            _ => "The token stays on this computer, in the password store of the system.".into(),
        };
        let (title, reason, first) = match self.needs_write {
            true => (
                "Ashlar cannot change your channels",
                Some(
                    "Are.na refused the change. Usually the reason is a token that can only read.",
                ),
                "1. Create a new token on are.na with the permission “write”.",
            ),
            false => (
                "Sign in to Are.na",
                None,
                "1. Create a personal access token on are.na. With the permission “write”, you can \
                 connect blocks to your channels. “Read” is sufficient to look at them.",
            ),
        };
        let panel = div()
            .w(px(380.0))
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .text_size(px(13.0))
            .child(div().text_size(px(20.0)).child(title))
            .children(reason.map(step))
            .child(step(first))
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
        items: Range<usize>,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let sides = Sides {
            cell: self.grid.cell,
            text: self.grid.cell,
        };
        div()
            .h(px(self.row_height()))
            .px(px(MARGIN))
            .flex()
            .gap(px(GAP))
            .children(items.map(|index| self.block(index, sides, theme, window, cx)))
    }

    /// One block with its caption.
    fn block(
        &mut self,
        index: usize,
        sides: Sides,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let cell = div().id(index).w(px(sides.cell)).flex_none();
        let Some(item) = self.item(index) else {
            self.missing += 1;
            return cell.child(div().size(px(sides.cell)).bg(theme.empty));
        };
        let key = item.thumb.as_ref().map(|thumb| ThumbKey::new(&thumb.url));
        let image = key.and_then(|key| self.thumbs.draw(key));
        self.missing += usize::from(key.is_some() && image.is_none());
        let thumb = item.thumb.as_ref();
        let place = thumb.map(|thumb| cell::image_place(sides.cell, thumb.aspect));
        let line = theme.line_hover;
        let like = self.like_button(index, &item, place, theme, cx);
        let carried = self.carried.as_ref();
        let is_carried = carried.is_some_and(|carried| carried.key == item.key());
        let news = item.news.as_ref();
        let news = news.map(|news| self.news_line(index, news, sides, theme, cx));
        let can_select = self.can_select();
        let mark = can_select.then(|| self.select_box(index, &item, place, theme, cx));
        let is_free = self.orders && !self.is_selecting();
        let lends = self.can_lend(&item);
        let card = (lends || is_free && !item.key().is_draft()).then(|| image.clone());
        cell.cursor_pointer()
            .debug_selector(|| format!("block-{index}"))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_menu(index, event.position, cx);
                }),
            )
            .when(can_select || self.has_like(&item), |cell| {
                cell.group("block")
                    .on_hover(cx.listener(move |this, over, _, cx| this.set_over(index, *over, cx)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let modifiers = event.modifiers();
                if this.can_select() && (modifiers.shift || this.is_selecting()) {
                    return this.select(index, modifiers.shift, cx);
                }
                this.click(index, modifiers.secondary(cx), cx);
            }))
            .when_some(card, |cell, image| {
                let browser = cx.weak_entity();
                cell.on_drag(item.clone(), move |item, at, _, cx| {
                    let _ = browser.update(cx, |this, cx| this.start_out(index, item, cx));
                    Card::new(item.clone(), image.clone(), at, cx)
                })
            })
            .when(lends, |cell| {
                let browser = cx.weak_entity();
                cell.external_drag_payload(move |item: &Arc<Item>, _, cx| {
                    let file = browser.update(cx, |this, cx| this.hand_out(item, cx));
                    file.ok().flatten()
                })
            })
            .when(is_carried, |cell| cell.opacity(0.3))
            .relative()
            .child(cell::square(&item, image, sides, theme).hover(|style| style.border_color(line)))
            .children(self.over_result(index, place, theme, window))
            .children(like)
            .children(mark.flatten())
            .child(
                cell::caption(&item, self.grid.caption, sides, theme)
                    .children(self.result_channel(index, sides, theme, cx))
                    .children(news),
            )
    }

    /// All that the keys and the menus do.
    fn listen(root: gpui::Div, results: bool, block: bool, cx: &mut Context<Self>) -> gpui::Div {
        root.on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::open_sign_in))
            .on_action(cx.listener(Self::sign_out))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_sync))
            .on_action(cx.listener(Self::toggle_originals))
            .on_action(cx.listener(Self::check_data))
            .on_action(cx.listener(Self::repair_data))
            .on_action(cx.listener(Self::toggle_activity))
            .on_action(cx.listener(Self::open_feed))
            .on_action(cx.listener(Self::open_explore))
            .on_action(cx.listener(Self::sort_results))
            .on_action(cx.listener(Self::look_in))
            .on_action(cx.listener(Self::shuffle))
            .on_action(cx.listener(Self::open_notices))
            .on_action(cx.listener(Self::read_notices))
            .on_action(cx.listener(Self::toggle_play))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(Self::open_search))
            .on_action(cx.listener(Self::filter_channel))
            .on_action(cx.listener(Self::search_arena))
            .on_action(cx.listener(Self::more_like_this))
            .on_action(cx.listener(Self::copy_image))
            .on_action(cx.listener(Self::connect))
            .on_action(cx.listener(Self::select_block))
            .on_action(cx.listener(Self::select_all))
            // The lines of the menu "Edit". A field takes them first.
            .on_action(cx.listener(|this, _: &field::Undo, window, cx| {
                this.undo(&Undo, window, cx);
            }))
            .on_action(cx.listener(|this, _: &field::Copy, window, cx| {
                this.copy_image(&CopyImage, window, cx);
            }))
            .on_action(cx.listener(|this, _: &field::SelectAll, window, cx| {
                this.select_all(&SelectAll, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                if this.can_quit(cx) {
                    window.remove_window();
                }
            }))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
            .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(Self::remove_block))
            .on_action(cx.listener(Self::edit_block))
            .on_action(cx.listener(Self::new_text))
            .on_action(cx.listener(Self::move_to_top))
            .on_action(cx.listener(Self::move_to_bottom))
            .on_action(cx.listener(Self::new_channel))
            .on_action(cx.listener(Self::edit_channel))
            .on_action(cx.listener(Self::delete_channel))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::order_channels))
            .on_action(cx.listener(Self::order_blocks))
            .on_action(cx.listener(Self::order_others))
            .on_action(cx.listener(|this, _: &ToggleSilent, _, cx| {
                this.links.silent = !this.links.silent;
                this.engine.set_silent(this.links.silent);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleScenes, _, cx| {
                let on = this.sights.scenes.is_some();
                this.deleted = on;
                if on {
                    this.decline_scenes(cx);
                }
                this.engine.set_sight(Sight::Scenes, !on);
            }))
            .on_action(cx.listener(|this, _: &FetchModel, _, _| this.engine.fetch_model()))
            .on_action(cx.listener(|this, _: &ToggleAlike, _, _| {
                let on = this.sights.alike.is_some();
                this.engine.set_sight(Sight::Alike, !on);
            }))
            .on_action(cx.listener(|this, _: &ToggleWords, _, _| {
                let on = this.sights.words.is_some();
                this.engine.set_sight(Sight::Words, !on);
            }))
            .on_action(cx.listener(|this, _: &PauseSights, _, _| {
                this.engine.pause_sights(!this.sights.paused);
            }))
            .on_action(cx.listener(|this, _: &ShowDataFolder, _, cx| {
                cx.reveal_path(this.engine.data());
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom_step(1, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom_step(-1, cx)))
            .on_action(cx.listener(Self::zoom_reset))
            .on_action(
                cx.listener(|this, _: &PageDown, window, cx| this.scroll_by(1.0, window, cx)),
            )
            .on_action(cx.listener(|this, _: &PageUp, window, cx| this.scroll_by(-1.0, window, cx)))
            .on_action(cx.listener(|this, _: &Top, _, cx| this.scroll_to(0.0, cx)))
            .on_action(cx.listener(|this, _: &Bottom, _, cx| this.scroll_to(f32::MAX, cx)))
            .on_action(cx.listener(Self::save_file))
            .on_action(cx.listener(Self::copy_link))
            .on_action(cx.listener(Self::copy_channel_link))
            .when(results, |root| {
                root.on_action(cx.listener(|this, _: &Left, window, cx| {
                    this.move_cursor(-1, 0, window, cx);
                }))
                .on_action(cx.listener(|this, _: &Right, window, cx| {
                    this.move_cursor(1, 0, window, cx);
                }))
                .on_action(
                    cx.listener(|this, _: &Up, window, cx| this.move_cursor(0, -1, window, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &Down, window, cx| this.move_cursor(0, 1, window, cx)),
                )
                .on_action(cx.listener(|this, _: &Open, _, cx| this.open_result(cx)))
            })
            .when(block, |root| {
                root.on_action(cx.listener(|this, _: &NextBlock, _, cx| this.step_block(1, cx)))
                    .on_action(
                        cx.listener(|this, _: &PreviousBlock, _, cx| this.step_block(-1, cx)),
                    )
                    .on_action(cx.listener(|this, _: &PlayOrScroll, window, cx| {
                        let viewer = this.viewer.clone();
                        if !viewer.update(cx, |viewer, cx| viewer.toggle_play(cx)) {
                            this.scroll_by(1.0, window, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &JumpForward, _, cx| {
                        this.viewer.update(cx, |viewer, cx| viewer.jump(1.0, cx));
                    }))
                    .on_action(cx.listener(|this, _: &JumpBack, _, cx| {
                        this.viewer.update(cx, |viewer, cx| viewer.jump(-1.0, cx));
                    }))
                    .on_action(cx.listener(|this, _: &ToggleSound, _, cx| {
                        this.viewer.update(cx, |viewer, cx| viewer.toggle_sound(cx));
                    }))
                    .on_action(cx.listener(|this, _: &ToggleComments, window, cx| {
                        this.viewer
                            .update(cx, |viewer, cx| viewer.toggle_talk(window, cx));
                    }))
                    .on_action(cx.listener(|this, _: &ToggleInfo, _, cx| {
                        this.viewer.update(cx, |viewer, cx| viewer.toggle_info(cx));
                    }))
            })
    }

    /// The blocks in a zoom: each one has its own place.
    fn moving_blocks(
        &mut self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.missing = 0;
        let sides = Sides {
            cell: self.grid.cell,
            text: self.zoom.grid_at_rest(self.space).cell,
        };
        let blocks = self.zoom.blocks(Instant::now()).into_iter();
        let blocks = blocks.map(|(index, x, y)| {
            self.block(index, sides, theme, window, cx)
                .absolute()
                .left(px(MARGIN + x))
                .top(px(y))
        });
        let blocks: Vec<_> = blocks.collect();
        div()
            .debug_selector(|| "moving".into())
            .size_full()
            .relative()
            .overflow_hidden()
            .children(blocks)
            .children(self.titles(self.scroll_top(), theme, cx))
    }

    fn body(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if self.sign_in != SignInPanel::Closed {
            return self.sign_in_panel(theme, cx);
        }
        if self.settings_open {
            self.go_to_check(window, cx);
            let sidebar = self.sidebar.as_ref();
            let page = Settings {
                account: sidebar.map(|sidebar| sidebar.read(cx).account().name.clone().into()),
                plays: self.plays,
                still: !moves(cx),
                silent: self.links.silent,
                sync: &self.sync,
                originals: self.originals,
                sights: self.sights,
                has_eyes: self.engine.has_eyes(),
                model: (self.engine.has_describer()).then(|| self.engine.model_bytes()),
                deleted: self.deleted,
                care: &self.care,
                places: &self.places,
                limits: self.engine.limits(),
                now: unix_time(),
                storage: self.storage,
                folder: self.engine.data(),
                updates: updates::state(),
            };
            return page.show(theme);
        }
        let center = || div().flex_1().flex().items_center().justify_center();
        if self.search.is_some() && self.list().is_empty() {
            let text = self.no_results(theme, cx);
            return center().relative().children(text).into_any_element();
        }
        if self.list().is_empty() && self.no_plan {
            return center().child(self.offer_plan(theme)).into_any_element();
        }
        if self.list().is_empty() {
            let text = match (&self.message, &self.slug) {
                (Some(message), _) => message.clone(),
                (None, None) if self.sidebar.is_some() => "Select a channel".into(),
                (None, None) => format!(
                    "Copy an Are.na channel link, then press {}",
                    key_for(&Paste, cx).unwrap_or_default()
                )
                .into(),
                (None, Some(_)) if self.explores().is_some() => {
                    self.nothing_found().unwrap_or_default().into()
                }
                (None, Some(_)) if self.shows_page() => {
                    match (self.channel.is_fresh(1), self.shows_news()) {
                        (true, true) => "There is no news",
                        (true, false) => "There are no channels here",
                        _ => "",
                    }
                    .into()
                }
                (None, Some(_)) if self.channel.is_loaded() => match self.channel_to_fill(cx) {
                    Some(_) => "This channel is empty. Paste something, or drop files here.",
                    None => "This channel is empty",
                }
                .into(),
                (None, Some(_)) => "".into(),
            };
            return center()
                .text_color(theme.text_muted)
                .child(text)
                .into_any_element();
        }
        let rows = self.grid.rows(self.list().len());
        let theme = *theme;
        let max = self.max_scroll_top();
        let scrollbar = self.scrollbar.show(
            self.scroll.0.borrow().base_handle.clone(),
            Some(max),
            cx.entity_id(),
            &theme,
        );
        let body = div().relative().flex_1().min_h_0();
        if self.zoom.is_moving() {
            let blocks = self.moving_blocks(&theme, window, cx).into_any_element();
            return body
                .child(blocks)
                .child(self.sensor(cx))
                .child(scrollbar)
                .into_any_element();
        }
        if !self.grid.bands.is_empty() {
            let groups = self.groups(&theme, window, cx).into_any_element();
            return body
                .child(groups)
                .child(self.sensor(cx))
                .child(scrollbar)
                .into_any_element();
        }
        let list = uniform_list(
            "grid",
            rows,
            cx.processor(move |this, rows: Range<usize>, window, cx| {
                this.missing = 0;
                let (columns, total) = (this.grid.columns, this.list().len());
                let items = |row: usize| row * columns..((row + 1) * columns).min(total);
                let rows = rows.map(|row| this.row(items(row), &theme, window, cx));
                let rows = rows.collect();
                if this.thumbs.is_waiting() {
                    cx.on_next_frame(window, |_, _, cx| cx.notify());
                }
                rows
            }),
        )
        .track_scroll(&self.scroll);
        body.child(list.size_full())
            .children(self.gap_line(&theme))
            .child(self.sensor(cx))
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
        self.thumbs.begin_frame(window);
        self.layout(window, cx);
        self.warm_search();
        self.ask(window.scale_factor(), cx);
        self.watch_place_in_grid(window, cx);
        self.prepare_block(window, cx);
        self.prepare_picker(cx);
        self.play(cx);
        self.clock = None;
        if self.settings_open || self.activity.is_some() {
            self.start_clock(cx);
        }
        self.scroll_with_block(window, cx);
        self.orders = self.can_order(cx);
        let viewer = self.viewer.read(cx);
        let (block, covers) = (viewer.is_open(), viewer.covers());
        let viewer = viewer.is_visible().then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .when(block, |view| view.occlude())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        if event.position.y.as_f32() < HEADER {
                            this.press_title(event, window, cx);
                        }
                    }),
                )
                // The view is over the root, which then gets no movement.
                .on_mouse_move(cx.listener(Self::drag_title))
                .child(self.viewer.clone())
        });
        let sidebar = (self.sidebar_width() > 0.0 && !covers)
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
        let tools = sidebar.is_some().then(|| self.sidebar_tools(&theme, cx));
        let searches = self.searches();
        // Only a field on the screen can have the keys.
        let field = self.field.focus_handle(cx);
        let hidden = block || self.is_selecting();
        if field.is_focused(window) && (!searches || hidden) {
            window.focus(&self.focus, cx);
        }
        let explores = self.explores().is_some();
        let finder = self.finder.focus_handle(cx).is_focused(window);
        if finder && (!explores || hidden) {
            window.focus(&self.focus, cx);
        }
        let writes = self.viewer.read(cx).is_writing(window, cx);
        if !writes {
            let talk = self.viewer.read(cx).talk().clone();
            talk.update(cx, |talk, cx| talk.leave(window, cx));
        }
        // The scroll keys must not take the space key from the palette.
        let covered = self.has_panel() || self.settings_open || self.sign_in != SignInPanel::Closed;
        let mut keys = KeyContext::default();
        keys.add(match (covered, block) {
            (true, _) => "Page",
            (false, true) if writes => "Page",
            (false, true) => "Block",
            (false, false) if field.is_focused(window) => "Search",
            (false, false) if finder && explores => "Page",
            (false, false) => "Grid",
        });
        if searches && !covered && !block {
            keys.add("Results");
        }
        // The note offers the key, so it must work in a field too.
        if self
            .note
            .as_ref()
            .is_some_and(|note| note.act == Some(Act::Undo))
        {
            keys.add("Undo");
        }
        // It shows only while the user holds files over the grid.
        self.holds_files &= cx.has_active_drag();
        let target = self.channel_to_fill(cx).filter(|_| self.holds_files);
        let target = target.map(|channel| {
            let title = channel.title.unwrap_or_default();
            let color = theme.text;
            let more = div()
                .id("drop-more")
                .debug_selector(|| "drop-more".into())
                .absolute()
                .bottom_4()
                .left_4()
                .right_4()
                .h(px(DROP_MORE))
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.background)
                .border_1()
                .border_color(theme.line_hover)
                .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(color))
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    this.drop_for_many(paths, window, cx);
                }))
                .child("More channels…");
            div()
                .debug_selector(|| "drop-target".into())
                .absolute()
                .top(px(HEADER))
                .bottom_2()
                .left_2()
                .right_2()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.background.opacity(0.8))
                .border_1()
                .border_color(theme.line_hover)
                .child(format!("Add to {title}"))
                .child(more)
        });
        let main = (!covers).then(|| {
            let header = match (searches, explores) {
                _ if self.is_selecting() => self.select_header(&theme, cx).into_any_element(),
                (true, _) => self.search_header(&theme, cx).into_any_element(),
                (_, true) => self.explore_header(&theme, window, cx).into_any_element(),
                _ => self.header(&theme, cx).into_any_element(),
            };
            let bars = searches.then(|| self.search_bars(&theme, cx)).flatten();
            let types = self.explore_types(&theme, cx);
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .relative()
                .on_drag_move(cx.listener(Self::hold_files))
                .on_drag_move(cx.listener(Self::carry))
                .on_drop(cx.listener(|this, item: &Arc<Item>, _, cx| this.put_down(item, cx)))
                .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                    this.drop_files(paths, cx);
                }))
                .child(header)
                .children(bars)
                .children(types)
                .child(self.body(&theme, window, cx))
                .children(target)
        });
        div()
            .size_full()
            .relative()
            .flex()
            .bg(theme.background)
            .text_color(theme.text)
            .key_context(keys)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::quit))
            // The panel of the system has the keys. With these, a key there
            // could change a channel through the menu.
            .when(!self.exports.panel, |root| {
                Self::listen(root, searches && !block, block, cx)
            })
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.back(&Back, window, cx)),
            )
            .on_mouse_move(cx.listener(Self::drag_title))
            .children(sidebar)
            .children(tools)
            .children(main)
            .children(viewer)
            .children(self.activity(&theme, cx))
            .children(self.palette.clone())
            .children(self.adder.clone())
            .children(self.revisions.form())
            .children(self.links.picker.as_ref().map(|(picker, _)| picker.clone()))
            .children(self.note(&theme, cx))
            .children(self.menu(&theme, cx))
    }
}

pub fn unix_time() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map_or(0, |time| time.as_secs())
}

/// False when the user wants less movement on the screen.
pub fn moves(cx: &gpui::App) -> bool {
    !cx.reduce_motion() && !system::reduces_motion()
}

/// These keys do the same in a web view as in the rest of a block.
pub fn keep_keys(view: &gpui::NativeView) {
    view.reserve_action::<Back>();
    view.reserve_action::<NextBlock>();
    view.reserve_action::<PreviousBlock>();
    view.reserve_action::<PlayOrScroll>();
    view.reserve_action::<JumpForward>();
    view.reserve_action::<JumpBack>();
    view.reserve_action::<ToggleSound>();
    view.reserve_action::<ToggleInfo>();
    view.reserve_action::<ToggleComments>();
    view.reserve_action::<OpenPalette>();
    view.reserve_action::<OpenSearch>();
    view.reserve_action::<FilterChannel>();
    view.reserve_action::<MoreLikeThis>();
    view.reserve_action::<Connect>();
    view.reserve_action::<RemoveBlock>();
    view.reserve_action::<Undo>();
}

/// A part of the title bar that does not move the window.
pub fn control(child: impl IntoElement) -> gpui::Div {
    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(child)
}

pub fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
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
        .child(label.into())
}

/// The mouse and the keyboard, in the test window of gpui.
/// `cargo test --features shots --target-dir target/shots`
#[cfg(all(test, feature = "shots"))]
mod tests {
    use super::*;
    use ashlar_core::{ChannelInfo, Config, PER_PAGE, Visibility};
    use gpui::{ClipboardItem, Modifiers, TestAppContext, VisualTestContext, size};

    pub(super) const MAIN_KEY: &str = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    const PALETTE: &str = if cfg!(target_os = "macos") {
        "cmd-shift-p"
    } else {
        "ctrl-shift-p"
    };

    pub(super) fn channel(index: u64) -> Item {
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
            author: None,
            news: None,
        }
    }

    pub(super) fn window(cx: &mut TestAppContext) -> (Entity<Browser>, &mut VisualTestContext) {
        window_with(None, cx)
    }

    pub(super) fn window_with(
        eyes: Option<Box<dyn ashlar_core::Eyes>>,
        cx: &mut TestAppContext,
    ) -> (Entity<Browser>, &mut VisualTestContext) {
        window_of(|config| config.eyes = eyes, cx)
    }

    pub(super) fn window_of(
        change: impl FnOnce(&mut Config),
        cx: &mut TestAppContext,
    ) -> (Entity<Browser>, &mut VisualTestContext) {
        let dir = tempfile::tempdir().unwrap();
        // No server: the tests give the events themselves.
        let mut config = Config {
            api: "http://127.0.0.1:1".into(),
            ..Config::new(dir.path().into())
        };
        change(&mut config);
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

    pub(super) fn give(browser: &Entity<Browser>, event: Event, cx: &mut VisualTestContext) {
        browser.update_in(cx, |browser, window, cx| {
            browser.apply(event, window, cx);
            cx.notify();
        });
        cx.run_until_parked();
    }

    pub(super) fn sign_in(browser: &Entity<Browser>, cx: &mut VisualTestContext) {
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

    pub(super) fn fill(browser: &Entity<Browser>, total: usize, cx: &mut VisualTestContext) {
        let open = browser.read_with(cx, |browser, _| browser.open);
        let items = (100..100 + total as u64).map(channel).collect();
        let info = ChannelInfo {
            id: 1,
            slug: "x".into(),
            title: "X".into(),
            owner: "O".into(),
            total,
            home: Some(page::person(8, false)),
            ..ChannelInfo::default()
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

    pub(super) fn slug(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Option<String> {
        browser.read_with(cx, |browser, _| browser.slug.as_deref().map(str::to_owned))
    }

    fn click(x: f32, y: f32, cx: &mut VisualTestContext) {
        cx.simulate_click(point(px(x), px(y)), Modifiers::default());
    }

    pub(super) fn paste(text: &str, cx: &mut VisualTestContext) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        cx.dispatch_action(Paste);
    }

    #[gpui::test]
    fn the_app_remembers_the_place_of_the_window(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        let engine = browser.read_with(cx, |b, _| b.engine.clone());
        browser.update_in(cx, |b, window, cx| b.watch_place(window, cx));
        cx.simulate_resize(size(px(900.0), px(500.0)));
        cx.simulate_resize(size(px(1000.0), px(600.0)));
        // Not at each step of the movement.
        assert_eq!(engine.window(), None);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let place = engine.window().unwrap();
        assert_eq!((place.width, place.height), (1000.0, 600.0));
        // The app can end directly after a change.
        cx.simulate_resize(size(px(800.0), px(500.0)));
        engine.save_window();
        assert_eq!(engine.window().unwrap().width, 800.0);
        let (start, _) = cx.update(|_, cx| place::start(engine.window().as_ref(), cx));
        assert_eq!(start.get_bounds().size, size(px(800.0), px(500.0)));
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
        press("channel-2", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c2"));
        press("channel-4", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c4"));
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("c2"));
    }

    pub(super) fn press(name: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(name).expect(name).center();
        cx.simulate_click(at, Modifiers::default());
    }

    #[gpui::test]
    fn the_buttons_are_there_with_and_without_the_sidebar(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        let there = |name, cx: &mut VisualTestContext| cx.debug_bounds(name).is_some();
        // Without channels, only the commands make sense.
        assert!(there("tool-commands", cx) && !there("tool-search", cx));
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill(&browser, 50, cx);
        for has_sidebar in [true, false] {
            assert_eq!(there("tool-channels", cx), has_sidebar);
            press("tool-commands", cx);
            assert!(browser.read_with(cx, |b, _| b.palette.is_some()));
            cx.simulate_keystrokes("escape");
            press("tool-search", cx);
            assert!(browser.read_with(cx, |b, _| b.search.is_some()));
            cx.simulate_keystrokes("escape");
            assert!(browser.read_with(cx, |b, _| b.search.is_none()));
            press("tool-sidebar", cx);
            assert_ne!(browser.read_with(cx, |b, _| b.sidebar_open), has_sidebar);
        }
    }

    #[gpui::test]
    fn the_header_fits_in_a_small_window(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("c3", cx);
        fill(&browser, 50, cx);
        cx.dispatch_action(ToggleSidebar);
        for width in (360..1000).step_by(20) {
            cx.simulate_resize(size(px(width as f32), px(500.0)));
            cx.run_until_parked();
            let tools = cx.debug_bounds("tool-commands").unwrap();
            let total = cx.debug_bounds("total").unwrap();
            let last = cx.debug_bounds("larger");
            let last = last.or_else(|| cx.debug_bounds("tool-blocks")).unwrap();
            assert!(tools.right() < total.left(), "{width}");
            assert!(last.right() <= px(width as f32), "{width}");
        }
    }

    #[gpui::test]
    fn the_sidebar_has_the_followed_channels(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        // The followed channels are below the user's own ones.
        assert!(cx.debug_bounds("followed").is_none());
        give(&browser, Event::Channels((0..3).map(channel).collect()), cx);
        let own = browser.read_with(cx, |b, cx| b.my_channels(cx).len());
        let give_followed = |cx: &mut VisualTestContext| {
            let channels = (500..503).map(channel).collect();
            let event = Event::Following {
                page: 1,
                channels,
                total: 3,
            };
            give(&browser, event, cx);
        };
        give_followed(cx);
        assert!(cx.debug_bounds("followed-2").is_some());
        assert!(cx.debug_bounds("followed-3").is_none());
        press("followed-1", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c501"));
        // It is not a channel of the user, so nothing can change in it.
        browser.read_with(cx, |b, cx| {
            assert_eq!(b.my_channels(cx).len(), own);
            assert!(b.own_channel(cx).is_none());
        });
        cx.simulate_keystrokes("secondary-shift-p");
        cx.run_until_parked();
        cx.simulate_input("channel 502");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(slug(&browser, cx).as_deref(), Some("c502"));
        // The group closes, and stays closed.
        press("followed", cx);
        assert!(cx.debug_bounds("followed-0").is_none());
        give_followed(cx);
        assert!(cx.debug_bounds("followed-0").is_none());
        press("followed", cx);
        assert!(cx.debug_bounds("followed-0").is_some());
    }

    #[gpui::test]
    fn a_click_on_a_name_shows_the_channels_of_the_person(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        browser.update(cx, |browser, cx| browser.open("x".into(), cx));
        fill(&browser, 120, cx);
        assert!(cx.debug_bounds("tool-blocks").is_some());
        press("owner", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("@user/8"));
        let open = browser.read_with(cx, |browser, _| browser.open);
        let info = ChannelInfo {
            slug: "@user/8".into(),
            title: "Eva".into(),
            about: Some("Signs".into()),
            total: 3,
            ..ChannelInfo::default()
        };
        let fresh = true;
        give(&browser, Event::Info { open, info, fresh }, cx);
        let (items, total) = ((0..2).map(channel).collect(), 2);
        let page = Event::Page {
            open,
            page: 1,
            items,
            total,
            fresh,
        };
        give(&browser, page, cx);
        assert_eq!(browser.read_with(cx, |b, _| b.channel.len()), 2);
        // A person has no owner, and the server has no other order.
        for name in ["owner", "tool-blocks", "tool-filter"] {
            assert!(cx.debug_bounds(name).is_none(), "{name}");
        }
        press("block-1", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c1"));
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("@user/8"));
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("x"));
        paste("https://www.are.na/ana", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("@user/ana"));
    }

    #[gpui::test]
    fn the_sidebar_has_an_order(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        let names = [("Zebra", 4), ("apple", 1), ("Moss", 9)];
        let channels = names.iter().zip(1..).map(|(&(title, count), id)| Item {
            title: Some(title.into()),
            slug: Some(title.to_lowercase().into()),
            count,
            ..channel(id)
        });
        let channels: Vec<_> = channels.collect();
        give(&browser, Event::Channels(channels.clone()), cx);
        let first = |cx: &mut VisualTestContext| {
            press("count-0", cx);
            slug(&browser, cx).unwrap()
        };
        assert_eq!(first(cx), "zebra");
        press("tool-channels", cx);
        press("channels-name", cx);
        assert!(cx.debug_bounds("channels-name").is_none());
        assert_eq!(first(cx), "apple");
        // The order stays for a new list.
        give(&browser, Event::Channels(channels[1..].to_vec()), cx);
        give(&browser, Event::Channels(channels), cx);
        assert_eq!(first(cx), "apple");
        cx.simulate_keystrokes(PALETTE);
        cx.simulate_input("most blocks");
        cx.simulate_keystrokes("enter");
        assert_eq!(first(cx), "moss");
        // Esc closes only the menu.
        press("tool-channels", cx);
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("channels-name").is_none());
        assert_eq!(slug(&browser, cx).as_deref(), Some("moss"));
        give(&browser, Event::SignedOut, cx);
        let order = browser.read_with(cx, |b, _| b.channel_order);
        assert_eq!(order, ChannelOrder::Changed);
    }

    #[gpui::test]
    fn the_blocks_of_a_channel_have_an_order(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill(&browser, 50, cx);
        cx.simulate_keystrokes("end");
        let state = |cx: &mut VisualTestContext| {
            browser.read_with(cx, |b, _| (b.block_order(), b.open, b.scroll_top()))
        };
        let (order, open, _) = state(cx);
        assert_eq!(order, BlockOrder::Channel);
        press("tool-blocks", cx);
        press("blocks-newest", cx);
        // The title and the size stay, and the blocks load again from the top.
        assert_eq!(state(cx), (BlockOrder::Newest, open + 1, 0.0));
        browser.read_with(cx, |b, _| {
            assert_eq!((b.channel.len(), b.channel.item(0)), (50, None));
            assert_eq!(b.channel.info.as_ref().unwrap().title.as_ref(), "X");
            assert_eq!(b.channel.wanted_pages(0..10), [1]);
        });
        fill(&browser, 50, cx);
        let job = |cx: &mut VisualTestContext| {
            browser.read_with(cx, |b, _| b.job(0, b.channel.item(0).unwrap()).order)
        };
        assert_eq!(job(cx), BlockOrder::Newest);
        // The same order again does nothing.
        press("tool-blocks", cx);
        press("blocks-newest", cx);
        assert_eq!(state(cx).1, open + 1);

        // Each channel has its own order.
        paste("other-channel", cx);
        fill(&browser, 50, cx);
        assert_eq!(state(cx).0, BlockOrder::Channel);
        cx.simulate_keystrokes(PALETTE);
        cx.simulate_input("oldest blocks");
        cx.simulate_keystrokes("enter");
        assert_eq!(state(cx).0, BlockOrder::Oldest);
        cx.dispatch_action(Back);
        assert_eq!(state(cx).0, BlockOrder::Newest);

        // The results of a search have their own order.
        fill(&browser, 50, cx);
        assert!(cx.debug_bounds("tool-blocks").is_some());
        cx.dispatch_action(OpenSearch);
        assert!(cx.debug_bounds("tool-blocks").is_none());
        cx.dispatch_action(OrderBlocks(BlockOrder::Oldest));
        assert_eq!(state(cx).0, BlockOrder::Newest);
        give(&browser, Event::SignedOut, cx);
        assert!(browser.read_with(cx, |b, _| b.block_orders.is_empty()));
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
        for (key, after) in [("=", 4), ("=", 3), ("-", 4), ("-", 5), ("-", 6), ("0", 5)] {
            cx.simulate_keystrokes(&format!("{MAIN_KEY}-{key}"));
            assert_eq!(columns(cx), after);
        }
        wait_for_zoom(&browser, cx);
        assert_eq!(columns(cx), 5);
    }

    /// Draws frames until the blocks are at rest.
    pub(super) fn wait_for_zoom(browser: &Entity<Browser>, cx: &mut VisualTestContext) {
        let start = Instant::now();
        while browser.read_with(cx, |browser, _| browser.zoom.is_moving()) {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
            browser.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn a_pinch_and_a_scroll_with_the_key_change_the_size(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill(&browser, 500, cx);
        let side = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.grid.cell);
        let top = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.scroll_top());
        let columns = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.grid.columns);
        let position = point(px(700.0), px(400.0));
        let start = side(cx);
        let pinch = |delta: f32, phase, cx: &mut VisualTestContext| {
            cx.simulate_event(PinchEvent {
                position,
                delta,
                phase,
                ..Default::default()
            });
        };
        pinch(0.0, TouchPhase::Started, cx);
        pinch(0.05, TouchPhase::Moved, cx);
        let moving = cx.debug_bounds("moving").unwrap();
        assert_eq!(
            moving.size,
            size(px(1280.0 - sidebar::WIDTH), px(840.0 - HEADER))
        );
        // The blocks follow the fingers, and do not wait for a full step.
        assert!((side(cx) - start * 1.05).abs() < 0.5);
        assert_eq!(columns(cx), 4);
        pinch(0.3, TouchPhase::Moved, cx);
        assert_eq!(columns(cx), 3);
        pinch(0.0, TouchPhase::Ended, cx);
        wait_for_zoom(&browser, cx);
        assert_eq!(columns(cx), 3);

        let scroll = |y: f32, modifiers, cx: &mut VisualTestContext| {
            cx.simulate_event(ScrollEvent {
                position,
                delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(y))),
                modifiers,
                ..Default::default()
            });
        };
        let key = cx.update(|_, cx| Modifiers::secondary_key(cx));
        scroll(-200.0, key, cx);
        wait_for_zoom(&browser, cx);
        assert!(columns(cx) > 3);
        assert_eq!(top(cx), 0.0);
        // The rest of a zoom does not scroll. A new scroll does.
        scroll(-1.0, key, cx);
        scroll(-90.0, Modifiers::default(), cx);
        wait_for_zoom(&browser, cx);
        assert_eq!(top(cx), 0.0);
        std::thread::sleep(MOMENTUM_PAUSE * 2);
        scroll(-90.0, Modifiers::default(), cx);
        assert_eq!(top(cx), 90.0);
    }

    #[gpui::test]
    fn only_the_empty_title_bar_moves_the_window(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill(&browser, 500, cx);
        let mut press = |at: Point<Pixels>| {
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            let press = browser.read_with(cx, |browser, _| browser.title_press);
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(at, None, Modifiers::default());
            assert!(!browser.read_with(cx, |browser, _| browser.title_press));
            press
        };
        let macos = cfg!(target_os = "macos");
        assert_eq!(press(point(px(700.0), px(24.0))), macos);
        // Between the buttons of the sidebar.
        assert_eq!(press(point(px(117.0), px(24.0))), macos);
        // A block, and the first channel of the sidebar.
        assert!(!press(point(px(700.0), px(HEADER + 20.0))));
        assert!(!press(point(px(150.0), px(HEADER + 10.0))));
        // The search: its field, and the border of the title bar.
        cx.dispatch_action(OpenSearch);
        let mut press = |at: Point<Pixels>| {
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            let press = browser.read_with(cx, |browser, _| browser.title_press);
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            press
        };
        assert!(!press(point(px(700.0), px(24.0))));
        assert_eq!(press(point(px(700.0), px(4.0))), macos);
        cx.simulate_mouse_move(point(px(700.0), px(4.0)), None, Modifiers::default());
        cx.dispatch_action(Back);
        fill(&browser, 500, cx);
        let (smaller, larger) = (
            cx.debug_bounds("smaller").unwrap(),
            cx.debug_bounds("larger").unwrap(),
        );
        let middle = (smaller.center().x + larger.center().x) / 2.0;
        for x in [smaller.center().x, middle, larger.center().x] {
            cx.simulate_mouse_down(point(x, px(24.0)), MouseButton::Left, Modifiers::default());
            assert!(!browser.read_with(cx, |browser, _| browser.title_press));
            // Without the fix, this starts to move the window.
            cx.simulate_mouse_move(
                point(x + px(9.0), px(24.0)),
                MouseButton::Left,
                Modifiers::default(),
            );
            cx.simulate_mouse_up(
                point(x + px(9.0), px(24.0)),
                MouseButton::Left,
                Modifiers::default(),
            );
        }
    }

    #[gpui::test]
    fn the_slider_changes_the_size(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        sign_in(&browser, cx);
        assert!(cx.debug_bounds("larger").is_none());
        paste("some-channel", cx);
        fill(&browser, 500, cx);
        let columns = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.grid.columns);
        let larger = cx.debug_bounds("larger").unwrap();
        let smaller = cx.debug_bounds("smaller").unwrap();
        cx.simulate_click(larger.center(), Modifiers::default());
        assert_eq!(columns(cx), 3);
        cx.simulate_click(smaller.center(), Modifiers::default());
        assert_eq!(columns(cx), 4);
        // A press at the left end of the track, and a drag to the right end.
        let left = point(smaller.right() + px(2.0), smaller.center().y);
        let right = point(larger.left() - px(2.0), left.y);
        cx.simulate_mouse_down(left, MouseButton::Left, Modifiers::default());
        assert_eq!(columns(cx), 8);
        cx.simulate_mouse_move(right, MouseButton::Left, Modifiers::default());
        assert_eq!(columns(cx), 2);
        assert!(browser.read_with(cx, |browser, _| browser.zoom.is_held()));
        cx.simulate_mouse_up(right, MouseButton::Left, Modifiers::default());
        assert!(!browser.read_with(cx, |browser, _| browser.zoom.is_moving()));
        // The settings page has no blocks.
        cx.dispatch_action(OpenSettings);
        assert!(cx.debug_bounds("larger").is_none());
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
            let field = palette.read(cx).field();
            Some(field.read(cx).text().to_owned())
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
        let field = palette.read_with(cx, |palette, _| palette.field());
        field.update_in(cx, |field, window, cx| {
            field.replace_and_mark_text_in_range(None, "ˇ", None, window, cx);
            assert_eq!(field.marked_text_range(window, cx), Some(1..2));
            field.replace_text_in_range(None, "č", window, cx);
            assert_eq!(field.marked_text_range(window, cx), None);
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
    fn the_settings_scroll_in_a_small_window(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.simulate_resize(size(px(900.0), px(400.0)));
        cx.dispatch_action(OpenSettings);
        cx.run_until_parked();
        let folder = |cx: &mut VisualTestContext| {
            let button = cx.debug_bounds("show-folder").unwrap();
            button.bottom().as_f32()
        };
        assert!(folder(cx) > 400.0);
        cx.simulate_event(ScrollEvent {
            position: point(px(600.0), px(200.0)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-2000.0))),
            ..ScrollEvent::default()
        });
        assert!(folder(cx) < 400.0);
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

    /// A channel with one GIF of three frames. Gives its key and the folder of
    /// the data, which the test must delete.
    fn fill_gif(
        browser: &Entity<Browser>,
        cx: &mut VisualTestContext,
    ) -> (ThumbKey, std::path::PathBuf) {
        paste("some-channel", cx);
        fill_kinds(browser, &[Kind::Image, Kind::Text], 2, 1, cx);
        let key = ThumbKey::new("small-100");
        let folder = browser.read_with(cx, |browser, _| browser.engine.data().to_owned());
        let disk = ashlar_core::thumbs::DiskCache::new(folder.join("images")).unwrap();
        disk.write(key, &crate::measure::moving(1, (60, 20), 3))
            .unwrap();
        let px = browser.read_with(cx, |browser, _| browser.px);
        let shape = ashlar_core::thumbs::Shape {
            width: 60,
            height: 20,
            moves: true,
        };
        let pixels = empty(60, 20);
        let thumb = Event::Thumb {
            key,
            px,
            pixels,
            shape,
        };
        give(browser, thumb, cx);
        (key, folder)
    }

    #[gpui::test]
    fn the_far_images_go_away_when_the_app_rests(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Image; 50], 1000, 1, cx);
        let px = browser.read_with(cx, |browser, _| browser.px);
        let key = |id: u64| ThumbKey::new(&format!("small-{id}"));
        let thumb = |id: u64| Event::Thumb {
            key: key(id),
            px,
            pixels: empty(60, 20),
            shape: ashlar_core::thumbs::Shape {
                width: 60,
                height: 20,
                moves: false,
            },
        };
        // The last one is from a place that the user left.
        let near = browser.read_with(cx, |browser, _| browser.visible.end as u64 + 100);
        for id in [100, near, 900] {
            give(&browser, thumb(id), cx);
        }
        let here = |cx: &VisualTestContext| {
            browser.read_with(cx, |browser, _| {
                [100, near, 900].map(|id| !browser.thumbs.needs(key(id)))
            })
        };
        let wait = |seconds, cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_secs(seconds));
            cx.run_until_parked();
        };
        wait(20, cx);
        // A movement starts the time again, and an event of the engine does
        // not.
        browser.update(cx, |browser, cx| {
            browser.set_scroll_top(400.0);
            cx.notify();
        });
        cx.run_until_parked();
        wait(20, cx);
        give(&browser, thumb(100), cx);
        assert_eq!(here(cx), [true, true, true]);
        wait(11, cx);
        assert_eq!(here(cx), [true, true, false]);
        assert!(!browser.read_with(cx, |browser, _| browser.waits));

        // It works again after the next movement.
        give(&browser, thumb(900), cx);
        browser.update(cx, |browser, cx| {
            browser.set_scroll_top(0.0);
            cx.notify();
        });
        cx.run_until_parked();
        wait(31, cx);
        assert_eq!(here(cx), [true, true, false]);
    }

    fn empty(width: u32, height: u32) -> ashlar_core::Pixels {
        let bgra = vec![0; (width * height * 4) as usize];
        ashlar_core::Pixels {
            width,
            height,
            bgra,
        }
    }

    #[gpui::test]
    fn a_gif_moves_in_an_open_block(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        let (key, folder) = fill_gif(&browser, cx);
        browser.update(cx, |browser, cx| browser.open_block(0, cx));
        cx.run_until_parked();
        let picture = ashlar_core::block::Picture {
            url: "small-100".into(),
            backup: None,
            size: None,
        };
        let block = Block {
            picture: Some(picture),
            ..block(100, Kind::Image)
        };
        give(&browser, Event::Block(Box::new(block)), cx);
        // The view asked for one of these sizes.
        for px in (1..16).map(|step| step * 512) {
            let image = ashlar_core::thumbs::Decoded {
                size: (60, 20),
                pixels: empty(60, 20),
                moves: true,
            };
            give(&browser, Event::Picture { key, px, image }, cx);
        }
        // The grid does not play its images, but the block does.
        assert!(!browser.read_with(cx, |browser, _| browser.plays));
        let mut frames = std::collections::HashSet::new();
        let start = Instant::now();
        while frames.len() < 7 {
            assert!(start.elapsed() < Duration::from_secs(5));
            let image = browser.read_with(cx, |browser, cx| browser.viewer.read(cx).image());
            frames.insert(image.unwrap().id);
            std::thread::sleep(Duration::from_millis(5));
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
        cx.update(|_, cx| cx.set_reduce_motion(true));
        browser.update(cx, |browser, cx| browser.close_block(cx));
        cx.run_until_parked();
        assert!(browser.read_with(cx, |browser, _| browser.moving.is_empty()));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[gpui::test]
    fn the_images_in_the_grid_move_if_the_user_wants_it(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        let (key, folder) = fill_gif(&browser, cx);
        // The image tells its shape; Are.na said 1.5.
        let aspect = browser.read_with(cx, |browser, _| {
            browser.item(0).unwrap().thumb.as_ref().unwrap().aspect
        });
        assert_eq!(aspect, 3.0);

        let played = |cx: &mut VisualTestContext| browser.read_with(cx, |b, _| b.played());
        let wait_for = |count: usize, cx: &mut VisualTestContext| {
            let start = Instant::now();
            while played(cx) < count {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
                cx.executor().advance_clock(Duration::from_millis(100));
                cx.run_until_parked();
            }
        };
        let still = browser.update(cx, |browser, _| browser.thumbs.draw(key).unwrap().id);
        assert_eq!(played(cx), 0);
        cx.dispatch_action(OpenSettings);
        let switch = cx.debug_bounds("play").unwrap();
        cx.simulate_click(switch.center(), Modifiers::default());
        // The settings are over the grid.
        assert!(browser.read_with(cx, |browser, _| browser.play_timer.is_none()));
        cx.simulate_keystrokes("escape");
        // The three frames come again and again, without another event.
        wait_for(7, cx);
        let image = |cx: &mut VisualTestContext| {
            browser.update(cx, |browser, _| browser.thumbs.draw(key).unwrap().id)
        };
        assert_ne!(image(cx), still);

        // An open block covers the grid, and with less movement all stops.
        browser.update(cx, |browser, cx| browser.open_block(0, cx));
        cx.run_until_parked();
        assert!(browser.read_with(cx, |browser, _| browser.play_timer.is_none()));
        cx.update(|_, cx| cx.set_reduce_motion(true));
        browser.update(cx, |browser, cx| browser.close_block(cx));
        cx.run_until_parked();
        assert_eq!(image(cx), still);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let count = played(cx);
        browser.update(cx, |_, cx| cx.notify());
        wait_for(count + 2, cx);
        cx.dispatch_action(TogglePlay);
        assert_eq!(image(cx), still);
        let _ = std::fs::remove_dir_all(folder);
    }

    /// A channel with these kinds of blocks; the first one has the number 100.
    pub(super) fn item(id: u64, kind: Kind) -> Item {
        Item {
            kind,
            thumb: (kind == Kind::Image).then(|| ashlar_core::Thumb {
                url: format!("small-{id}").into(),
                tint: None,
                aspect: 1.5,
            }),
            ..channel(id)
        }
    }

    pub(super) fn fill_kinds(
        browser: &Entity<Browser>,
        kinds: &[Kind],
        total: usize,
        page: u32,
        cx: &mut VisualTestContext,
    ) {
        let open = browser.read_with(cx, |browser, _| browser.open);
        let first = 100 + u64::from(page - 1) * PER_PAGE as u64;
        let items = (first..).zip(kinds).map(|(id, &kind)| item(id, kind));
        let event = Event::Page {
            open,
            page,
            items: items.collect(),
            total,
            fresh: true,
        };
        give(browser, event, cx);
    }

    fn block(id: u64, kind: Kind) -> Block {
        Block {
            id,
            kind,
            title: None,
            description: Vec::new(),
            text: Vec::new(),
            source: None,
            picture: None,
            file: None,
            film: None,
            added_by: None,
            added_by_home: None,
            added: None,
            comments: None,
        }
    }

    /// The number of the open block.
    pub(super) fn shown(browser: &Entity<Browser>, cx: &mut VisualTestContext) -> Option<u64> {
        browser.read_with(cx, |browser, cx| browser.viewer.read(cx).id())
    }

    /// Draws frames until `done`.
    fn wait_until(
        browser: &Entity<Browser>,
        cx: &mut VisualTestContext,
        done: impl Fn(&Viewer) -> bool,
    ) {
        let start = Instant::now();
        while !browser.read_with(cx, |browser, cx| done(browser.viewer.read(cx))) {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
            browser.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        }
    }

    /// The place of the first block.
    const FIRST: (f32, f32) = (sidebar::WIDTH + MARGIN + 100.0, HEADER + 100.0);

    pub(super) fn open_first(browser: &Entity<Browser>, cx: &mut VisualTestContext) {
        click(FIRST.0, FIRST.1, cx);
        wait_until(browser, cx, Viewer::covers);
    }

    #[gpui::test]
    fn a_block_opens_and_goes_back_to_its_place(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        let mut kinds = vec![Kind::Image; 50];
        (kinds[1], kinds[2]) = (Kind::Channel, Kind::Text);
        fill_kinds(&browser, &kinds, 50, 1, cx);
        click(FIRST.0, FIRST.1, cx);
        // The block starts at its small image, in the grid.
        let start = cx.debug_bounds("picture").unwrap();
        assert!(start.size.width < px(400.0) && start.left() > px(sidebar::WIDTH));
        wait_until(&browser, cx, Viewer::covers);
        let end = cx.debug_bounds("picture").unwrap();
        assert!(end.size.width > px(900.0));
        assert_eq!(shown(&browser, cx), Some(100));
        assert_eq!(cx.opened_url(), None);
        // The channel between the blocks is not a block.
        cx.simulate_keystrokes("right");
        assert_eq!(shown(&browser, cx), Some(102));
        cx.simulate_keystrokes("left left");
        assert_eq!(shown(&browser, cx), Some(100));
        let wide = cx.debug_bounds("stage").map(|stage| stage.size.width);
        cx.simulate_keystrokes("i");
        assert!(cx.debug_bounds("stage").map(|stage| stage.size.width) >= wide);
        assert!(cx.debug_bounds("information").is_none());
        // The grid follows to the end of the channel.
        for _ in 0..60 {
            cx.simulate_keystrokes("right");
        }
        assert_eq!(shown(&browser, cx), Some(149));
        browser.read_with(cx, |browser, _| assert!(browser.visible.contains(&49)));
        cx.simulate_keystrokes("escape");
        assert_eq!(shown(&browser, cx), None);
        wait_until(&browser, cx, |viewer| !viewer.is_visible());
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
        browser.read_with(cx, |browser, _| assert!(browser.visible.contains(&49)));
        // The scroll keys are for the grid again.
        cx.simulate_keystrokes("home");
        assert_eq!(
            browser.read_with(cx, |browser, _| browser.scroll_top()),
            0.0
        );
    }

    #[gpui::test]
    fn the_next_block_can_be_on_a_page_that_is_not_here(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Image; 50], 120, 1, cx);
        browser.update(cx, |browser, cx| browser.open_block(49, cx));
        cx.run_until_parked();
        assert_eq!(shown(&browser, cx), Some(149));
        cx.simulate_keystrokes("right");
        assert_eq!(shown(&browser, cx), None);
        let mut kinds = [Kind::Image; 50];
        kinds[0] = Kind::Channel;
        fill_kinds(&browser, &kinds, 120, 2, cx);
        assert_eq!(shown(&browser, cx), Some(151));
        // A new block at the start of the channel moves all others.
        let mut kinds = [Kind::Image; 50];
        kinds[0] = Kind::Text;
        fill_kinds(&browser, &kinds, 120, 1, cx);
        assert_eq!(shown(&browser, cx), Some(151));
        // Another page closes the block.
        cx.dispatch_action(OpenSettings);
        assert_eq!(shown(&browser, cx), None);
    }

    #[gpui::test]
    fn the_mouse_enlarges_and_moves_the_image(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Image; 10], 10, 1, cx);
        open_first(&browser, cx);
        let picture = ashlar_core::block::Picture {
            url: "https://x.org/original".into(),
            backup: None,
            size: Some((3000, 2000)),
        };
        let image = Block {
            picture: Some(picture),
            ..block(100, Kind::Image)
        };
        give(&browser, Event::Block(Box::new(image)), cx);
        let place = |cx: &mut VisualTestContext| cx.debug_bounds("picture").unwrap();
        let rest = place(cx);
        let at = point(px(300.0), px(300.0));
        let press = |clicks, cx: &mut VisualTestContext| {
            cx.simulate_event(MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                click_count: clicks,
                ..Default::default()
            });
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        };
        press(2, cx);
        let large = place(cx);
        assert!(large.size.width > rest.size.width * 2.0);
        let part = |place: gpui::Bounds<Pixels>| (at.x - place.left()) / place.size.width;
        assert!((part(large) - part(rest)).abs() < 0.001);
        // A drag moves the image, and a scroll too.
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        let to = at + point(px(-50.0), px(-30.0));
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(at, None, Modifiers::default());
        assert!((place(cx).left() - large.left() + px(50.0)).abs() < px(0.1));
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-20.0))),
            ..Default::default()
        });
        assert!((place(cx).top() - large.top() + px(50.0)).abs() < px(0.1));
        press(2, cx);
        assert_eq!(place(cx), rest);
        cx.simulate_event(PinchEvent {
            position: at,
            delta: 0.5,
            ..Default::default()
        });
        assert!((place(cx).size.width - rest.size.width * 1.5).abs() < px(0.1));
        cx.simulate_keystrokes(&format!("{MAIN_KEY}-0"));
        assert_eq!(place(cx), rest);
        cx.simulate_keystrokes(&format!("{MAIN_KEY}-="));
        assert!(place(cx).size.width > rest.size.width);
        // The next block starts at rest, and the grid kept its size.
        cx.simulate_keystrokes("right left");
        assert_eq!(place(cx), rest);
    }

    fn file(id: u64, extension: &str) -> Block {
        let file = Original {
            block: id,
            url: "http://127.0.0.1:1/file".into(),
            name: "Guide".into(),
            extension: extension.into(),
            bytes: 10,
        };
        Block {
            file: Some(file),
            ..block(id, Kind::Attachment)
        }
    }

    fn ready(id: u64) -> Event {
        Event::File {
            block: id,
            state: FileState::Ready("/a/Guide.pdf".into()),
        }
    }

    #[gpui::test]
    fn the_key_and_a_click_open_the_page_or_the_file(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        let kinds = [Kind::Link, Kind::Attachment, Kind::Text];
        fill_kinds(&browser, &kinds, 3, 1, cx);
        let key = cx.update(|_, cx| Modifiers::secondary_key(cx));
        let step = browser.read_with(cx, |browser, _| browser.grid.cell + GAP);
        let click = |index: f32, cx: &mut VisualTestContext| {
            cx.simulate_click(point(px(FIRST.0 + index * step), px(FIRST.1)), key);
        };
        click(0.0, cx);
        assert_eq!(cx.opened_url(), None);
        let link = Block {
            source: Some(ashlar_core::block::Source {
                url: "https://x.org/page".into(),
                name: "x.org".into(),
            }),
            ..block(100, Kind::Link)
        };
        give(&browser, Event::Block(Box::new(link)), cx);
        assert_eq!(cx.opened_url().as_deref(), Some("https://x.org/page"));
        click(2.0, cx);
        give(&browser, Event::Block(Box::new(block(102, Kind::Text))), cx);
        assert_eq!(cx.opened_url(), Some(links::block_url(102)));
        click(1.0, cx);
        give(&browser, Event::Block(Box::new(file(101, "pdf"))), cx);
        // Another block has a file too.
        give(&browser, ready(7), cx);
        assert_eq!(cx.opened_path(), None);
        give(&browser, ready(101), cx);
        assert_eq!(cx.opened_path(), Some("/a/Guide.pdf".into()));
        assert_eq!(shown(&browser, cx), None);
    }

    #[gpui::test]
    fn a_file_does_not_open_after_the_user_left_its_block(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Attachment; 3], 3, 1, cx);
        browser.update(cx, |browser, cx| browser.open_block(0, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("open-block").is_none());
        give(&browser, Event::Block(Box::new(file(100, "pdf"))), cx);
        let button = cx.debug_bounds("open-block").unwrap().center();
        cx.simulate_click(button, Modifiers::default());
        cx.simulate_keystrokes("right");
        give(&browser, ready(100), cx);
        assert_eq!(cx.opened_path(), None);
        cx.simulate_keystrokes("left");
        cx.simulate_click(button, Modifiers::default());
        give(&browser, ready(100), cx);
        assert!(cx.opened_path().is_some());
    }

    /// A player without a system. It plays only when the test moves the time.
    #[derive(Default)]
    struct Fake {
        sources: Vec<ashlar_media::Source>,
        status: ashlar_media::Status,
        muted: bool,
        closed: usize,
        has_view: bool,
    }

    std::thread_local! {
        static FAKE: std::cell::RefCell<Fake> = std::cell::RefCell::default();
    }

    fn fake<T>(work: impl FnOnce(&mut Fake) -> T) -> T {
        FAKE.with_borrow_mut(work)
    }

    struct FakePlayer;

    impl ashlar_media::Play for FakePlayer {
        fn status(&self) -> ashlar_media::Status {
            fake(|fake| fake.status.clone())
        }
        fn new_frame(&mut self) -> Option<ashlar_media::Frame> {
            None
        }
        fn play(&mut self) {
            fake(|fake| fake.status.plays = true);
        }
        fn pause(&mut self) {
            fake(|fake| fake.status.plays = false);
        }
        fn seek(&mut self, time: f64) {
            fake(|fake| fake.status.time = time);
        }
        fn set_muted(&mut self, muted: bool) {
            fake(|fake| fake.muted = muted);
        }
        fn view(&self) -> Option<std::ptr::NonNull<std::ffi::c_void>> {
            // The test window does not read it.
            fake(|fake| fake.has_view).then(std::ptr::NonNull::dangling)
        }
    }

    impl Drop for FakePlayer {
        fn drop(&mut self) {
            fake(|fake| fake.closed += 1);
        }
    }

    /// Opens the first of two blocks, a file with this extension.
    fn open_media(browser: &Entity<Browser>, extension: &str, cx: &mut VisualTestContext) {
        fake(|fake| {
            fake.status.length = Some(100.0);
            fake.status.size = Some((800, 400));
        });
        cx.update(|_, cx| cx.set_reduce_motion(true));
        paste("some-channel", cx);
        fill_kinds(browser, &[Kind::Attachment, Kind::Text], 2, 1, cx);
        browser.update(cx, |browser, cx| {
            browser.viewer.update(cx, |viewer, _| {
                viewer.open_media = |source| {
                    fake(|fake| fake.sources.push(source.clone()));
                    Ok(Box::new(FakePlayer))
                };
            });
            browser.open_block(0, cx);
        });
        cx.run_until_parked();
        give(browser, Event::Block(Box::new(file(100, extension))), cx);
    }

    #[gpui::test]
    fn a_video_plays_in_its_block(cx: &mut TestAppContext) {
        use ashlar_media::Source;
        let (browser, cx) = window(cx);
        open_media(&browser, "mp4", cx);
        let found = |path: Option<&str>| Event::Found {
            block: 100,
            path: path.map(Into::into),
        };
        // Nothing plays before the user wants it.
        give(&browser, found(None), cx);
        assert!(fake(|fake| fake.sources.is_empty()));
        cx.simulate_keystrokes("space");
        give(&browser, found(Some("/a/film.mp4")), cx);
        assert_eq!(
            fake(|fake| fake.sources.clone()),
            [Source::File("/a/film.mp4".into())]
        );
        assert!(fake(|fake| fake.status.plays));
        // The picture has the shape of the video, above the controls.
        let picture = cx.debug_bounds("picture").unwrap();
        let shape = picture.size.width / picture.size.height;
        assert!((shape - 2.0).abs() < 0.01, "{shape}");
        let line = cx.debug_bounds("timeline").unwrap();
        assert!(line.top() >= picture.bottom() && line.bottom() <= px(840.0));

        cx.simulate_keystrokes("space");
        assert!(!fake(|fake| fake.status.plays));
        cx.simulate_click(picture.center(), Modifiers::default());
        assert!(fake(|fake| fake.status.plays));
        cx.simulate_click(line.center(), Modifiers::default());
        let time = fake(|fake| fake.status.time);
        assert!((time - 50.0).abs() < 0.5, "{time}");
        cx.simulate_keystrokes("shift-right shift-right shift-left m");
        assert!((fake(|fake| fake.status.time) - time - 5.0).abs() < 0.1);
        assert!(fake(|fake| fake.muted));

        // The next block, the settings and the grid stop it.
        assert_eq!(fake(|fake| fake.closed), 0);
        cx.simulate_keystrokes("right");
        assert_eq!(fake(|fake| fake.closed), 1);
        assert_eq!(shown(&browser, cx), Some(101));
        // Space does nothing at a text that fits.
        cx.simulate_keystrokes("space left");
        give(&browser, Event::Block(Box::new(file(100, "mp4"))), cx);
        cx.simulate_keystrokes("space");
        give(&browser, found(None), cx);
        let last = fake(|fake| fake.sources.last().cloned());
        assert!(matches!(last, Some(Source::Web(url)) if url.starts_with("http")));
        // The sound stays off.
        assert!(fake(|fake| fake.muted));
        cx.simulate_keystrokes("escape");
        assert_eq!(fake(|fake| fake.closed), 2);
    }

    #[gpui::test]
    fn a_video_without_a_preview_has_its_place(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        open_media(&browser, "mp4", cx);
        let shape = |cx: &mut VisualTestContext| {
            let size = cx.debug_bounds("picture").unwrap().size;
            size.width / size.height
        };
        assert!((shape(cx) - 16.0 / 9.0).abs() < 0.01);
        assert!(cx.debug_bounds("play-pause").is_some());
        let picture = cx.debug_bounds("picture").unwrap();
        cx.simulate_click(picture.center(), Modifiers::default());
        let found = Event::Found {
            block: 100,
            path: Some("/a/film.mp4".into()),
        };
        give(&browser, found, cx);
        assert!(fake(|fake| fake.status.plays));
        assert!((shape(cx) - 2.0).abs() < 0.01);
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn a_page_plays_in_its_block(cx: &mut TestAppContext) {
        use ashlar_media::Source;
        let (browser, cx) = window(cx);
        open_media(&browser, "pdf", cx);
        let film = |url: &str| ashlar_core::Film {
            url: url.into(),
            size: (640, 360),
        };
        let block = ashlar_core::Block {
            film: Some(film("https://p/1")),
            file: None,
            ..file(100, "")
        };
        fake(|fake| (fake.has_view, fake.status.size) = (true, None));
        give(&browser, Event::Block(Box::new(block)), cx);
        let picture = cx.debug_bounds("picture").unwrap();
        let shape = picture.size.width / picture.size.height;
        assert!((shape - 16.0 / 9.0).abs() < 0.01, "{shape}");
        assert!(fake(|fake| fake.sources.is_empty()));
        cx.simulate_click(picture.center(), Modifiers::default());
        assert_eq!(
            fake(|fake| fake.sources.clone()),
            [Source::Page("https://p/1".into())]
        );
        assert!(cx.debug_bounds("timeline").is_none());

        // The page has the focus after a click, and the keys still work.
        let view = browser.read_with(cx, |browser, cx| browser.viewer.read(cx).web_view());
        let view = view.unwrap();
        cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
        drop(view);
        cx.simulate_keystrokes("space");
        assert!(!fake(|fake| fake.status.plays));
        cx.simulate_keystrokes("right");
        assert_eq!(shown(&browser, cx), Some(101));
        assert_eq!(fake(|fake| fake.closed), 1);
        cx.simulate_keystrokes("left");
        assert_eq!(shown(&browser, cx), Some(100));
        cx.update(|window, cx| assert!(browser.focus_handle(cx).is_focused(window)));
    }

    #[gpui::test]
    fn a_sound_file_has_controls_and_an_error_shows(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        open_media(&browser, "mp3", cx);
        fake(|fake| fake.status.size = None);
        assert!(cx.debug_bounds("open-block").is_some());
        let play = cx.debug_bounds("play-pause").unwrap();
        cx.simulate_click(play.center(), Modifiers::default());
        // A late answer for another block changes nothing.
        let found = |block| Event::Found { block, path: None };
        give(&browser, found(101), cx);
        assert!(fake(|fake| fake.sources.is_empty()));
        give(&browser, found(100), cx);
        assert!(fake(|fake| fake.status.plays));
        fake(|fake| fake.status.error = Some("No".into()));
        browser.update(cx, |_, cx| cx.notify());
        wait_until(&browser, cx, |viewer| !viewer.has_player());
        assert!(cx.debug_bounds("play-pause").is_none());
        assert_eq!(fake(|fake| fake.closed), 1);
    }

    #[gpui::test]
    fn the_other_channels_of_a_block_open(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Image; 3], 3, 1, cx);
        open_first(&browser, cx);
        let here = Item {
            slug: Some("some-channel".into()),
            ..channel(1)
        };
        let event = Event::AlsoIn {
            block: 100,
            order: ConnectionOrder::Newest,
            page: 1,
            channels: vec![here, channel(2)],
            total: 2,
        };
        give(&browser, event, cx);
        assert!(cx.debug_bounds("also-1").is_none());
        let other = cx.debug_bounds("also-0").unwrap().center();
        cx.simulate_click(other, Modifiers::default());
        assert_eq!(slug(&browser, cx).as_deref(), Some("c2"));
        assert_eq!(shown(&browser, cx), None);
        cx.simulate_keystrokes("escape");
        assert_eq!(slug(&browser, cx).as_deref(), Some("some-channel"));
    }

    /// A page of 302 channels that have the first block. The one with the
    /// highest number is the newest one, and the last one by its name.
    fn others(order: ConnectionOrder, page: u32) -> Event {
        let mut ids: Vec<u64> = (1001..=1302).collect();
        if order == ConnectionOrder::Newest {
            ids.reverse();
        }
        let ids = ids.chunks(100).nth(page as usize - 1).unwrap();
        Event::AlsoIn {
            block: 100,
            order,
            page,
            channels: ids.iter().map(|&id| channel(id)).collect(),
            total: 302,
        }
    }

    #[gpui::test]
    fn all_channels_of_a_block_have_an_order(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Image; 3], 3, 1, cx);
        open_first(&browser, cx);
        give(&browser, others(ConnectionOrder::Newest, 1), cx);
        let press = |name: &'static str, cx: &mut VisualTestContext| {
            let place = cx.debug_bounds(name).expect(name).center();
            cx.simulate_click(place, Modifiers::default());
        };
        let wheel = |rows: f32, cx: &mut VisualTestContext| {
            let place = cx.debug_bounds("information").unwrap().center();
            cx.simulate_event(gpui::ScrollEvent {
                position: place,
                delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-26.0 * rows))),
                ..Default::default()
            });
        };
        let orders = |cx: &VisualTestContext| {
            browser.read_with(cx, |browser, cx| browser.viewer.read(cx).channel_orders())
        };
        wheel(100.0, cx);
        assert!(cx.debug_bounds("also-19").is_some());
        assert!(cx.debug_bounds("also-20").is_none());
        assert_eq!(orders(cx), None);

        // The list opens at its start, and draws only what the user sees.
        press("also-more", cx);
        let title = cx.debug_bounds("also-close").unwrap();
        let first = cx.debug_bounds("also-0").unwrap();
        assert!(first.top() >= title.bottom() && first.top() < title.bottom() + px(30.0));
        assert!(cx.debug_bounds("also-20").is_some());
        assert!(cx.debug_bounds("also-60").is_none());
        // The next page comes near the end of the first one.
        wheel(85.0, cx);
        assert!(cx.debug_bounds("also-0").is_none());
        assert!(cx.debug_bounds("also-95").is_some());
        assert!(cx.debug_bounds("also-101").is_none());
        give(&browser, others(ConnectionOrder::Newest, 2), cx);
        assert!(cx.debug_bounds("also-101").is_some());
        // The title is still at its place.
        assert_eq!(cx.debug_bounds("also-close").unwrap(), title);

        // An order that Are.na does not have needs all channels.
        press("also-order", cx);
        press("By name", cx);
        let (order, all) = orders(cx).unwrap();
        assert_eq!((order, all.len()), (ConnectionOrder::Name, 5));
        let failed = Event::AlsoFailed {
            block: 100,
            order: ConnectionOrder::Newest,
            page: 3,
            error: Error::RateLimited,
        };
        give(&browser, failed, cx);
        press("also-again", cx);
        assert!(cx.debug_bounds("also-again").is_none());
        give(&browser, others(ConnectionOrder::Newest, 3), cx);
        assert!(cx.debug_bounds("also-0").is_none());
        give(&browser, others(ConnectionOrder::Newest, 4), cx);
        // The new order starts at its first channel.
        assert_eq!(cx.debug_bounds("also-0").unwrap(), first);
        press("also-0", cx);
        assert_eq!(slug(&browser, cx).as_deref(), Some("c1001"));

        // The list is closed after the user was at another block.
        cx.simulate_keystrokes("escape");
        fill_kinds(&browser, &[Kind::Image; 3], 3, 1, cx);
        open_first(&browser, cx);
        assert_eq!(orders(cx), None);
        wheel(100.0, cx);
        press("also-more", cx);
        assert_eq!(orders(cx).unwrap().0, ConnectionOrder::Name);
        press("also-close", cx);
        assert!(cx.debug_bounds("also-20").is_none());
        assert!(cx.debug_bounds("information").is_some());
    }

    #[gpui::test]
    fn the_buttons_of_a_block_do_not_move_the_window(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        sign_in(&browser, cx);
        paste("some-channel", cx);
        fill_kinds(&browser, &[Kind::Image; 3], 3, 1, cx);
        open_first(&browser, cx);
        let press = |at: Point<Pixels>, cx: &mut VisualTestContext| {
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            let press = browser.read_with(cx, |browser, _| browser.title_press);
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(at, None, Modifiers::default());
            press
        };
        for name in ["next", "previous", "info", "info"] {
            let at = cx.debug_bounds(name).unwrap().center();
            assert!(!press(at, cx), "{name}");
        }
        assert_eq!(shown(&browser, cx), Some(100));
        let title = point(px(400.0), px(24.0));
        assert_eq!(press(title, cx), cfg!(target_os = "macos"));
        assert!(!press(point(px(400.0), px(300.0)), cx));
        let close = cx.debug_bounds("close").unwrap().center();
        assert!(!press(close, cx));
        assert_eq!(shown(&browser, cx), None);
    }
}

//! The block view: one block in the full window, over the grid. The browser
//! says in each frame which block it is; this view loads and draws it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ashlar_core::api::Error;
use ashlar_core::thumbs::Decoded;
use ashlar_core::{
    Block, BlockJob, Engine, Event, FileState, Item, Kind, Media as Type, Next, PictureJob,
    ThumbJob, ThumbKey, links,
};
use ashlar_media::Source;
use gpui::{
    AnyElement, ClickEvent, Context, Entity, EventEmitter, FocusHandle, ImageSource, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, NativeView, ObjectFit, ParentElement, PinchEvent,
    Pixels, Point, Render, RenderImage, ScrollEvent, ScrollHandle, SharedString, Styled, Window,
    div, img, point, prelude::*, px, relative, rgb,
};

use crate::browser::talk::{OpenPerson, Talk};
use crate::browser::{
    Back, Connect, EditBlock, HEADER, MoreLikeThis, NextBlock, PreviousBlock, ToggleInfo,
    WHEEL_SPEED, WINDOW_BUTTONS, button, control,
};
use crate::look::{Look, Rect, ease, mix};
use crate::player::{Open, Player, clock, detach, sign};
use crate::rich;
use crate::scrollbar::Scrollbar;
use crate::settings;
use crate::slider::{Slide, Slider};
use crate::theme::Theme;
use crate::thumbs::{Pause, Playing, render_image};
use crate::tools::tip_for;

/// The width of the information.
const INFO: f32 = 280.0;
/// A narrower window has no space for it.
const WIDE: f32 = 640.0;
const PADDING: f32 = 24.0;
/// The widest text, and the widest preview of a page.
const COLUMN: f32 = 640.0;
/// The height of the title and the button below a preview.
const PANEL: f32 = 132.0;
const PANEL_WIDTH: f32 = 480.0;
/// The controls of a video or a sound file.
const BAR: f32 = 44.0;
const BAR_WIDTH: f32 = 360.0;
/// The seconds of a jump with the keys.
const JUMP: f64 = 5.0;
/// How long a block grows from its place in the grid.
const GROW: Duration = Duration::from_millis(220);
const GLIDE: Duration = Duration::from_millis(180);
/// The user looks at the block, and does not only pass it. Only then does the
/// view ask for its other channels, because the server limits requests.
const SETTLE: Duration = Duration::from_millis(400);
/// The largest image on the GPU, and the step of the sizes below it.
const FULL: u32 = 8192;
const STEP: u32 = 512;
const ZOOM_STEP: f32 = 1.5;
/// More channels than this are a number.
const MAX_CHANNELS: usize = 20;

/// What the user wants from the browser.
pub enum Go {
    Close,
    /// To the next (1) or to the previous (-1) block.
    Step(isize),
    Channel(Arc<str>),
    /// The page or the file of the block.
    Open(Arc<Block>),
    /// The menu of its image, at this place of the window.
    Menu(Point<Pixels>),
}

/// What the browser knows of the open block.
#[derive(Default)]
pub struct Scene {
    pub channel: SharedString,
    pub slug: Option<Arc<str>>,
    pub index: usize,
    pub total: usize,
    /// Nothing before its page arrives.
    pub item: Option<Arc<Item>>,
    pub has_next: bool,
    pub has_previous: bool,
    /// This block, the next one, and the previous one.
    pub near: Vec<(Arc<Item>, BlockJob)>,
    /// The image from the grid.
    pub small: Option<Arc<RenderImage>>,
    /// `small` is a frame of a moving image, and not its first one.
    pub plays: bool,
    /// The size of the original image, if the grid knows it.
    pub size: Option<(u32, u32)>,
    /// The place of the block in the grid, and of its image.
    pub cell: Rect,
    pub image: Rect,
    /// The search can find images like this one.
    pub can_like: bool,
    /// The user can connect this block to a channel.
    pub can_connect: bool,
    /// The user can change the texts of this block.
    pub can_edit: bool,
    /// The user has an account.
    pub can_comment: bool,
}

/// A movement from one value to another one.
struct Grow {
    from: f32,
    to: f32,
    start: Instant,
}

impl Grow {
    fn at(&self, now: Instant) -> f32 {
        let time = now.duration_since(self.start).as_secs_f32() / GROW.as_secs_f32();
        if time >= 1.0 {
            return self.to;
        }
        mix(self.from, self.to, ease(time))
    }
}

struct Loaded {
    image: Arc<RenderImage>,
    /// It fits in a square with this side.
    px: u32,
    /// The image has no more pixels than these.
    complete: bool,
    /// This is the first frame of an image that moves.
    moves: bool,
}

/// The player of the open block.
enum Media {
    Closed,
    /// The engine looks for a local copy of the file.
    Opens,
    Open(Player),
    Failed(SharedString),
}

pub struct Viewer {
    engine: Arc<Engine>,
    scene: Scene,
    /// 0 is the grid, and 1 is the block in the full window.
    grow: Grow,
    /// `grow` in this frame.
    open: f32,
    size: (f32, f32),
    scale: f32,
    /// The block of the last frame.
    id: Option<u64>,
    blocks: HashMap<u64, Arc<Block>>,
    errors: HashMap<u64, SharedString>,
    /// The other channels of a block, and the number of all of them.
    also: HashMap<u64, (Vec<Item>, usize)>,
    /// The changes of the user to `also`: the block, a channel, and if the
    /// block is in it now.
    changed: Vec<(u64, Item, bool)>,
    /// The images that fit in the window, and (`true`) the full ones.
    pictures: HashMap<(ThumbKey, bool), Loaded>,
    failed: HashSet<ThumbKey>,
    /// The frame of the open block, if its image moves.
    playing: Option<(ThumbKey, Playing)>,
    /// Images that nothing draws after this frame.
    unused: Vec<Arc<RenderImage>>,
    /// The last request to the engine; the same one is not sent twice.
    asked: (Vec<BlockJob>, Vec<PictureJob>),
    look: Look,
    glide: Option<(Look, Look, Instant)>,
    /// The mouse holds the image, and was here.
    drag: Option<Point<Pixels>>,
    file: Option<FileState>,
    media: Media,
    /// The tests put their own player here.
    pub open_media: Open,
    /// The sound is off, for all blocks until the end of the app.
    muted: bool,
    /// Play the block without the user, for a picture of the window.
    starts: bool,
    timeline: Slider,
    /// The web view of a player that is closed now.
    old_view: Option<NativeView>,
    /// Gets the keys back from a web view.
    home: FocusHandle,
    /// The view looks at the player in the next frame of the screen.
    watches: bool,
    info: bool,
    talk: Entity<Talk>,
    /// The comments open with the next block.
    talks: bool,
    text: ScrollHandle,
    details: ScrollHandle,
    scrollbar: Scrollbar,
}

impl EventEmitter<Go> for Viewer {}

impl Viewer {
    pub fn new(engine: Arc<Engine>, home: FocusHandle, cx: &mut Context<Self>) -> Self {
        let talk = cx.new(|cx| Talk::new(engine.clone(), home.clone(), cx));
        cx.subscribe(&talk, |_, _, OpenPerson(home), cx| {
            cx.emit(Go::Channel(home.clone()));
        })
        .detach();
        // The title of the comments is a part of this view.
        cx.observe(&talk, |_, _, cx| cx.notify()).detach();
        Self {
            engine,
            scene: Scene::default(),
            grow: Grow {
                from: 0.0,
                to: 0.0,
                start: Instant::now(),
            },
            open: 0.0,
            size: (1.0, 1.0),
            scale: 1.0,
            id: None,
            blocks: HashMap::new(),
            errors: HashMap::new(),
            also: HashMap::new(),
            changed: Vec::new(),
            pictures: HashMap::new(),
            failed: HashSet::new(),
            playing: None,
            unused: Vec::new(),
            asked: Default::default(),
            look: Look::REST,
            glide: None,
            drag: None,
            file: None,
            media: Media::Closed,
            open_media: ashlar_media::open,
            muted: false,
            starts: false,
            timeline: Slider::default(),
            old_view: None,
            home,
            watches: false,
            info: true,
            talk,
            talks: false,
            text: ScrollHandle::new(),
            details: ScrollHandle::new(),
            scrollbar: Scrollbar::default(),
        }
    }

    /// The user looks at a block. False while the block goes back.
    pub fn is_open(&self) -> bool {
        self.grow.to == 1.0
    }

    /// Something of the view is on the screen.
    pub fn is_visible(&self) -> bool {
        self.is_open() || self.open > 0.0
    }

    /// Nothing of the grid is on the screen.
    pub fn covers(&self) -> bool {
        self.is_open() && self.open == 1.0
    }

    /// True when the screen shows all it can show of the block.
    pub fn is_filled(&self) -> bool {
        let Some(id) = self.id.filter(|_| self.covers()) else {
            return false;
        };
        let picture = self.block().and_then(|block| block.picture.as_ref());
        let key = picture.map(|picture| ThumbKey::new(&picture.url));
        let plays = match &self.media {
            Media::Closed => !self.starts,
            Media::Opens => false,
            Media::Open(player) => player.status().time >= 1.0,
            Media::Failed(_) => true,
        };
        plays
            && (self.blocks.contains_key(&id) || self.errors.contains_key(&id))
            && key.is_none_or(|key| {
                self.pictures.contains_key(&(key, false)) || self.failed.contains(&key)
            })
    }

    /// The number of the open block.
    pub fn id(&self) -> Option<u64> {
        self.id.filter(|_| self.is_open())
    }

    fn block(&self) -> Option<&Arc<Block>> {
        self.blocks.get(&self.id?)
    }

    /// Opens the view, or shows it again while it closes.
    pub fn show(&mut self, smooth: bool, cx: &mut Context<Self>) {
        if !self.is_open() {
            self.move_to(1.0, smooth);
        }
        cx.notify();
    }

    /// The block goes back to its place in the grid.
    pub fn close(&mut self, smooth: bool, cx: &mut Context<Self>) {
        self.move_to(0.0, smooth);
        self.drag = None;
        self.close_media();
        if !smooth {
            self.shut();
        }
        cx.notify();
    }

    fn move_to(&mut self, to: f32, smooth: bool) {
        self.grow = Grow {
            from: if smooth { self.open } else { to },
            to,
            start: Instant::now(),
        };
        self.open = self.grow.from;
    }

    /// Removes the view from the screen at once, and frees its images.
    pub fn shut(&mut self) {
        self.move_to(0.0, false);
        self.scene = Scene::default();
        self.id = None;
        self.file = None;
        self.failed.clear();
        self.errors.clear();
        self.blocks.clear();
        let pictures = std::mem::take(&mut self.pictures);
        self.unused
            .extend(pictures.into_values().map(|loaded| loaded.image));
        self.stop();
        self.close_media();
        self.request(Vec::new(), Vec::new());
    }

    // The player.

    /// What Ashlar can play of the open block.
    pub fn media(&self) -> Option<Type> {
        media_of(self.block().map(|block| &**block))
    }

    #[cfg(all(test, feature = "shots"))]
    pub fn has_player(&self) -> bool {
        matches!(self.media, Media::Open(_))
    }

    #[cfg(all(test, feature = "shots", target_os = "macos"))]
    pub fn web_view(&self) -> Option<NativeView> {
        match &self.media {
            Media::Open(player) => player.view.clone(),
            _ => None,
        }
    }

    fn close_media(&mut self) {
        if let Media::Open(player) = std::mem::replace(&mut self.media, Media::Closed) {
            self.old_view = player.close(&mut self.unused);
        }
    }

    /// Plays the file of the block, or stops it. False when there is nothing
    /// to play.
    pub fn toggle_play(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((block, media)) = self.block().cloned().zip(self.media()) else {
            return false;
        };
        match (&mut self.media, &block.film, &block.file) {
            (Media::Open(player), ..) => player.toggle(),
            (Media::Opens, ..) => self.media = Media::Closed,
            (_, Some(film), _) if media == Type::Page => {
                self.open_source(&Source::Page(film.url.to_string()));
            }
            (_, _, Some(file)) => {
                self.media = Media::Opens;
                self.engine.find_file(file.clone());
            }
            _ => {}
        }
        cx.notify();
        true
    }

    /// Plays the local copy. Without one, the player loads the file from the
    /// web address, only as far as it needs.
    fn open_media(&mut self, block: u64, path: Option<PathBuf>) {
        let waits = matches!(self.media, Media::Opens) && self.id() == Some(block);
        let file = self.block().and_then(|block| block.file.as_ref());
        let Some(file) = file.filter(|_| waits) else {
            return;
        };
        let source = match path {
            Some(path) => Source::File(path),
            None => Source::Web(file.url.to_string()),
        };
        self.open_source(&source);
    }

    fn open_source(&mut self, source: &Source) {
        self.media = match Player::open(self.open_media, source, self.muted) {
            Ok(player) => Media::Open(player),
            Err(error) => Media::Failed(error.into()),
        };
    }

    pub fn start(&mut self) {
        (self.starts, self.muted) = (true, true);
    }

    /// Some seconds forward (1) or back (-1).
    pub fn jump(&mut self, step: f64, cx: &mut Context<Self>) {
        if let Media::Open(player) = &mut self.media {
            player.jump(step * JUMP);
            cx.notify();
        }
    }

    pub fn toggle_sound(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        if let Media::Open(player) = &mut self.media {
            player.set_muted(self.muted);
        }
        cx.notify();
    }

    /// Takes the news of the player. True when the screen must change.
    fn look_at_player(&mut self) -> bool {
        let Media::Open(player) = &mut self.media else {
            return false;
        };
        let changes = player.look(self.size.0, &mut self.unused);
        if let Some(error) = player.status().error.clone() {
            self.close_media();
            self.media = Media::Failed(error.into());
        }
        changes
    }

    /// While the player works, looks at it in each frame of the screen, but
    /// draws the window only when something changed.
    fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let busy = matches!(&self.media, Media::Open(player) if player.is_busy());
        if !busy || self.watches {
            return;
        }
        self.watches = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.watches = false;
            if this.look_at_player() {
                cx.notify();
            } else {
                this.watch(window, cx);
            }
        });
    }

    /// The image of the open block, if it moves.
    pub fn moving(&self) -> Option<ThumbJob> {
        let url = self.block()?.picture.as_ref()?.url.clone();
        let key = ThumbKey::new(&url);
        let loaded = self.pictures.get(&(key, false))?;
        let px = if self.is_enlarged() { FULL } else { loaded.px };
        loaded.moves.then_some(ThumbJob { key, url, px })
    }

    /// Shows the next frame, if it is time. Gives the time of the next change.
    pub fn play(&mut self, now: Instant, next: impl Fn(ThumbKey) -> Next) -> Option<Instant> {
        let key = self.moving()?.key;
        let old = self.playing.as_ref().map(|(_, playing)| playing);
        if let Some(old) = old.filter(|old| !old.is_over(now)) {
            return Some(old.until);
        }
        match Playing::next(old, next(key), now) {
            Ok(playing) => {
                let until = playing.until;
                self.stop();
                self.playing = Some((key, playing));
                Some(until)
            }
            Err(Pause::Until(time)) => Some(time),
            Err(Pause::Always) => {
                if let Some(loaded) = self.pictures.get_mut(&(key, false)) {
                    loaded.moves = false;
                }
                None
            }
        }
    }

    fn stop(&mut self) {
        let old = self.playing.take();
        self.unused.extend(old.map(|(_, playing)| playing.image));
    }

    /// Forgets all data, for a sign-out.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.shut();
        self.talk.update(cx, |talk, cx| talk.clear(cx));
        self.also.clear();
        self.changed.clear();
    }

    /// Prepares a frame. The browser calls this before it draws.
    pub fn frame(&mut self, scene: Scene, window: &mut Window, cx: &mut Context<Self>) {
        for image in self.unused.drain(..) {
            let _ = window.drop_image(image);
        }
        self.release_view(window, cx);
        if !self.is_visible() {
            return;
        }
        let now = Instant::now();
        self.open = self.grow.at(now);
        if self.open == 0.0 && !self.is_open() {
            self.shut();
            // The next frame frees the images.
            return cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let size = window.viewport_size();
        self.size = (size.width.as_f32(), size.height.as_f32());
        self.scale = window.scale_factor();
        self.scene = scene;
        let id = self.scene.item.as_ref().map(|item| item.id);
        if id != self.id {
            self.id = id;
            self.talk.update(cx, |talk, cx| talk.set_block(id, cx));
            self.change(cx);
        }
        let can_comment = self.scene.can_comment;
        let opens = self.id.is_some() && std::mem::take(&mut self.talks);
        self.talk.update(cx, |talk, cx| {
            talk.set_can_write(can_comment);
            if opens {
                talk.open(cx);
            }
        });
        if let Some((from, to, start)) = self.glide {
            let time = (now - start).as_secs_f32() / GLIDE.as_secs_f32();
            self.look = from.between(to, ease(time));
            self.glide = self.glide.filter(|_| time < 1.0);
        }
        // The window can have a new size.
        if let Some(fit) = self.fit().filter(|_| self.glide.is_none()) {
            self.look = self.look.moved(0.0, 0.0, self.stage(), fit);
        }
        self.ask();
        if self.starts && self.media().is_some() && self.toggle_play(cx) {
            self.starts = false;
        }
        if let Media::Open(player) = &mut self.media
            && let Err(error) = player.attach(window, cx)
        {
            self.close_media();
            self.media = Media::Failed(error.into());
        }
        self.look_at_player();
        self.watch(window, cx);
        self.release_view(window, cx);
        let moving = self.moving().map(|job| job.key);
        if self.playing.as_ref().map(|(key, _)| *key) != moving {
            self.stop();
        }
        if self.open != self.grow.to || self.glide.is_some() {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
    }

    /// Removes the web view of a closed player, and takes the keys back.
    fn release_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.old_view.take() {
            detach(view, &self.home, window, cx);
        }
    }

    /// Another block is open now.
    fn change(&mut self, cx: &mut Context<Self>) {
        (self.look, self.glide, self.drag, self.file) = (Look::REST, None, None, None);
        self.close_media();
        self.text.set_offset(Point::default());
        self.details.set_offset(Point::default());
        let near: Vec<u64> = self.scene.near.iter().map(|(item, _)| item.id).collect();
        self.blocks.retain(|id, _| near.contains(id));
        let Some(id) = self.id.filter(|id| !self.also.contains_key(id)) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |this, _| {
                if this.id() == Some(id) {
                    this.engine.find_channels(id);
                }
            });
        })
        .detach();
    }

    /// Tells the engine what this block and the ones next to it need.
    fn ask(&mut self) {
        let (mut blocks, mut pictures, mut keys) = (Vec::new(), Vec::new(), Vec::new());
        for (index, (item, job)) in self.scene.near.iter().enumerate() {
            let Some(block) = self.blocks.get(&item.id) else {
                if !self.errors.contains_key(&item.id) {
                    blocks.push(job.clone());
                }
                continue;
            };
            let Some(picture) = &block.picture else {
                continue;
            };
            let key = ThumbKey::new(&picture.url);
            keys.push(key);
            if self.failed.contains(&key) {
                continue;
            }
            let place = self.place_of(item, Some(block));
            let side = place.map_or(1.0, |place| place.width.max(place.height));
            let px = (side * self.scale) as u32;
            let px = (px.div_ceil(STEP).max(1) * STEP).min(FULL - STEP);
            let job = |px| PictureJob {
                key,
                url: picture.url.clone(),
                backup: picture.backup.clone(),
                px,
            };
            let loaded = self.pictures.get(&(key, false));
            let complete = loaded.is_some_and(|loaded| loaded.complete);
            if !loaded.is_some_and(|loaded| loaded.complete || loaded.px >= px) {
                pictures.push(job(px));
            }
            if index == 0
                && self.is_enlarged()
                && !complete
                && !self.pictures.contains_key(&(key, true))
            {
                pictures.push(job(FULL));
            }
        }
        let enlarged = self.is_enlarged();
        let unused = &mut self.unused;
        self.pictures.retain(|(key, full), loaded| {
            let keep = if *full {
                enlarged && keys.first() == Some(key)
            } else {
                keys.contains(key)
            };
            if !keep {
                unused.push(loaded.image.clone());
            }
            keep
        });
        self.request(blocks, pictures);
    }

    fn request(&mut self, blocks: Vec<BlockJob>, pictures: Vec<PictureJob>) {
        if self.asked.0 != blocks {
            self.engine.want_blocks(blocks.clone());
            self.asked.0 = blocks;
        }
        if self.asked.1 != pictures {
            self.engine.want_pictures(pictures.clone());
            self.asked.1 = pictures;
        }
    }

    /// Takes the events of the engine for this view.
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Block(block) => {
                let near = |(item, _): &(Arc<Item>, BlockJob)| item.id == block.id;
                if self.is_visible() && self.scene.near.iter().any(near) {
                    self.blocks.insert(block.id, Arc::new(*block));
                }
            }
            // The limit ends; then the view asks again.
            Event::BlockFailed {
                error: Error::RateLimited,
                ..
            } => self.asked.0.clear(),
            Event::BlockFailed { id, error } => {
                self.errors.insert(id, error.to_string().into());
            }
            Event::Picture { key, px, image } => self.put(key, px, image),
            Event::PictureFailed { key } => {
                self.failed.insert(key);
            }
            Event::Found { block, path } => self.open_media(block, path),
            Event::AlsoIn {
                block,
                channels,
                total,
            } => {
                let mut also = (channels, total);
                let changed = self.changed.iter().filter(|(id, ..)| *id == block);
                changed.for_each(|(_, channel, there)| change(&mut also, channel, *there));
                self.also.insert(block, also);
            }
            _ => {}
        }
    }

    /// The block has other texts now: the local page has them.
    pub fn revise(&mut self, block: u64, cx: &mut Context<Self>) {
        self.blocks.remove(&block);
        self.asked.0.clear();
        cx.notify();
    }

    /// The user connected a block to a channel, or took it back.
    pub fn put_channel(&mut self, block: u64, channel: &Item, there: bool, cx: &mut Context<Self>) {
        let same = |(id, old, _): &(u64, Item, bool)| *id == block && old.id == channel.id;
        self.changed.retain(|changed| !same(changed));
        self.changed.push((block, channel.clone(), there));
        if let Some(also) = self.also.get_mut(&block) {
            change(also, channel, there);
        }
        cx.notify();
    }

    fn put(&mut self, key: ThumbKey, px: u32, image: Decoded) {
        // The user can be at another block now.
        if !self
            .asked
            .1
            .iter()
            .any(|job| job.key == key && job.px == px)
        {
            return;
        }
        // Are.na does not know the size of each image.
        for block in self.blocks.values_mut() {
            let picture = block.picture.as_ref();
            let unknown = picture.is_some_and(|picture| {
                picture.size.is_none() && ThumbKey::new(&picture.url) == key
            });
            if unknown && let Some(picture) = &mut Arc::make_mut(block).picture {
                picture.size = Some(image.size);
            }
        }
        let side = image.pixels.width.max(image.pixels.height);
        let moves = image.moves;
        let Some(image) = render_image(image.pixels) else {
            self.failed.insert(key);
            return;
        };
        let loaded = Loaded {
            image,
            px,
            complete: side < px,
            moves,
        };
        let old = self.pictures.insert((key, px == FULL), loaded);
        self.unused.extend(old.map(|old| old.image));
    }

    /// What happens with the file of the open block.
    pub fn set_file(&mut self, state: Option<FileState>, cx: &mut Context<Self>) {
        self.file = state;
        cx.notify();
    }

    // The places.

    fn info_width(&self) -> f32 {
        if self.info && self.size.0 >= WIDE {
            INFO
        } else {
            0.0
        }
    }

    /// The part of the window for the block.
    fn stage(&self) -> Rect {
        Rect {
            left: 0.0,
            top: HEADER,
            width: self.size.0 - self.info_width(),
            height: self.size.1 - HEADER,
        }
    }

    /// The size of the image in points. Before the size is known, the image
    /// has the shape of the small one and fills the window.
    fn natural(&self, item: &Item, block: Option<&Block>) -> Option<(f32, f32)> {
        let current = self.scene.item.as_ref().map(|item| item.id);
        // The player knows it for sure.
        if let Media::Open(player) = &self.media
            && let Some((width, height)) = player.status().size
            && current == Some(item.id)
        {
            return Some((width as f32, height as f32));
        }
        // A web page has a shape and no size.
        if let Some(film) = block.and_then(|block| block.film.as_ref())
            && media_of(block) == Some(Type::Page)
        {
            let (width, height) = film.size;
            return Some((width as f32 / height as f32 * 10_000.0, 10_000.0));
        }
        let size = block
            .and_then(|block| block.picture.as_ref()?.size)
            .or(self.scene.size.filter(|_| current == Some(item.id)));
        if let Some((width, height)) = size {
            return Some((width as f32, height as f32));
        }
        // The server makes no picture for some videos. The player gives the
        // right shape later.
        let video = (media_of(block) == Some(Type::Video)).then_some(16.0 / 9.0);
        let aspect = item.thumb.as_ref().map(|thumb| thumb.aspect).or(video)?;
        Some((aspect * 10_000.0, 10_000.0))
    }

    /// The place of the image of a block at rest.
    fn place_of(&self, item: &Item, block: Option<&Block>) -> Option<Rect> {
        let natural = self.natural(item, block)?;
        let area = self.stage().inset(PADDING);
        let media = media_of(block);
        if matches!(media, Some(Type::Video | Type::Page)) {
            let height = (area.height - BAR).max(1.0);
            return Some(Rect { height, ..area }.fit(natural));
        }
        if item.kind == Kind::Image {
            return Some(area.fit(natural));
        }
        let panel = panel_height(media);
        let width = area.width.min(COLUMN);
        let space = Rect {
            left: area.center().0 - width / 2.0,
            width,
            height: (area.height - panel).max(1.0),
            ..area
        };
        let place = space.fit(natural);
        // The image and the text below it are in the middle together.
        let top = area.top + (area.height - panel - place.height).max(0.0) / 2.0;
        Some(Rect { top, ..place })
    }

    fn fit(&self) -> Option<Rect> {
        let item = self.scene.item.as_ref()?;
        self.place_of(item, self.block().map(|block| &**block))
    }

    /// The scale that shows each pixel of the image as one point.
    fn actual(&self, fit: Rect) -> f32 {
        let size = self.block().and_then(|block| block.picture.as_ref()?.size);
        size.map_or(1.0, |(width, _)| width as f32 / fit.width)
    }

    // How the user looks at the image.

    fn is_enlarged(&self) -> bool {
        self.look.scale > 1.0 || self.glide.is_some_and(|(_, to, _)| to.scale > 1.0)
    }

    fn can_zoom(&self) -> bool {
        self.covers()
            && self
                .scene
                .item
                .as_ref()
                .is_some_and(|item| item.kind == Kind::Image)
    }

    fn zoom(&mut self, factor: f32, at: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(fit) = self.fit().filter(|_| self.can_zoom()) {
            let at = (at.x.as_f32(), at.y.as_f32());
            self.glide = None;
            self.look = self
                .look
                .zoomed(factor, at, self.actual(fit), self.stage(), fit);
            cx.notify();
        }
    }

    fn pan(&mut self, by: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(fit) = self.fit().filter(|_| self.can_zoom()) {
            let (x, y) = (by.x.as_f32(), by.y.as_f32());
            self.look = self.look.moved(x, y, self.stage(), fit);
            cx.notify();
        }
    }

    fn glide_to(&mut self, look: Look, smooth: bool, cx: &mut Context<Self>) {
        if smooth {
            self.glide = Some((self.look, look, Instant::now()));
        } else {
            (self.look, self.glide) = (look, None);
        }
        cx.notify();
    }

    /// The keys for a larger (1) and a smaller (-1) image.
    pub fn zoom_step(&mut self, step: isize, smooth: bool, cx: &mut Context<Self>) {
        if let Some(fit) = self.fit().filter(|_| self.can_zoom()) {
            let (stage, actual) = (self.stage(), self.actual(fit));
            // Fast steps add up.
            let look = self.glide.map_or(self.look, |(_, to, _)| to);
            let factor = ZOOM_STEP.powi(step as i32);
            let look = look.zoomed(factor, stage.center(), actual, stage, fit);
            self.glide_to(look, smooth, cx);
        }
    }

    pub fn zoom_reset(&mut self, smooth: bool, cx: &mut Context<Self>) {
        self.glide_to(Look::REST, smooth, cx);
    }

    fn press(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(fit) = self.fit().filter(|_| self.can_zoom()) else {
            return;
        };
        if event.click_count == 2 {
            let at = (event.position.x.as_f32(), event.position.y.as_f32());
            let (stage, actual) = (self.stage(), self.actual(fit));
            let look = self.look.toggled(at, actual, stage, fit);
            self.glide_to(look, crate::browser::moves(cx), cx);
        } else if self.is_enlarged() {
            self.drag = Some(event.position);
            cx.notify();
        }
    }

    fn drag(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.drag else {
            return;
        };
        if event.pressed_button == Some(MouseButton::Left) {
            self.drag = Some(event.position);
            self.glide = None;
            self.pan(event.position - from, cx);
        } else {
            self.drag = None;
            cx.notify();
        }
    }

    fn pinch(&mut self, event: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom(1.0 + event.delta, event.position, cx);
    }

    fn wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let distance = event.delta.pixel_delta(window.line_height());
        if event.modifiers.secondary(cx) {
            let factor = (distance.y.as_f32() * WHEEL_SPEED).exp();
            self.zoom(factor, event.position, cx);
        } else {
            self.pan(distance, cx);
        }
    }

    /// Scrolls a long text by a part of the window.
    pub fn scroll(&mut self, screens: f32, cx: &mut Context<Self>) {
        let max = self.text.max_offset().y.as_f32().abs();
        let distance = screens * (self.stage().height - 60.0);
        let y = (self.text.offset().y.as_f32() - distance).clamp(-max, 0.0);
        self.text.set_offset(point(px(0.0), px(y)));
        cx.notify();
    }

    pub fn talk(&self) -> &Entity<Talk> {
        &self.talk
    }

    /// The comments show with the block that opens now.
    pub fn show_talk(&mut self) {
        (self.info, self.talks) = (true, true);
    }

    pub fn toggle_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // In a narrow window there is no place for them.
        let shows = self.info_width() > 0.0;
        self.info = true;
        if self.info_width() > 0.0 {
            self.talk.update(cx, |talk, cx| {
                if shows || !talk.is_open() {
                    talk.toggle(true, window, cx);
                }
            });
        }
        cx.notify();
    }

    /// The user writes a comment, so the field has the keys.
    pub fn is_writing(&self, window: &Window, cx: &gpui::App) -> bool {
        let talk = self.talk.read(cx);
        self.is_open() && self.info_width() > 0.0 && talk.is_open() && talk.is_writing(window, cx)
    }

    pub fn toggle_info(&mut self, cx: &mut Context<Self>) {
        self.info = !self.info;
        cx.notify();
    }

    // The parts of the screen.

    fn header(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let scene = &self.scene;
        let (muted, text) = (theme.text_muted, theme.text);
        let icon = |id: &'static str, active: bool, child: AnyElement| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .size(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(16.0))
                .text_color(if active { muted } else { theme.line })
                .when(active, |icon| {
                    icon.cursor_pointer()
                        .hover(move |style| style.text_color(text))
                })
                .child(child)
        };
        let step = |id, active, name: &'static str, step| {
            let icon = icon(id, active, name.into_any_element());
            let icon = match step {
                1 => icon.tooltip(tip_for("Next block", NextBlock)),
                _ => icon.tooltip(tip_for("Previous block", PreviousBlock)),
            };
            icon.on_click(cx.listener(move |_, _, _, cx| {
                if active {
                    cx.emit(Go::Step(step));
                }
            }))
        };
        // A window with a column at the right.
        let column = div()
            .w(px(14.0))
            .h(px(11.0))
            .border_1()
            .border_color(if self.info { text } else { muted })
            .flex()
            .justify_end()
            .child(
                div()
                    .w(px(4.0))
                    .h_full()
                    .border_l_1()
                    .border_color(if self.info { text } else { muted }),
            );
        let title = scene.item.as_ref().and_then(|item| item.title.clone());
        let place = format!("{} of {}", scene.index + 1, scene.total);
        let back = div()
            .id("view-back")
            .debug_selector(|| "view-back".into())
            .max_w(px(self.size.0 * 0.3))
            .flex()
            .gap_2()
            .cursor_pointer()
            .text_color(muted)
            .hover(move |style| style.text_color(text))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Go::Close)))
            .child("←")
            .child(div().min_w_0().truncate().child(scene.channel.clone()));
        div()
            .h(px(HEADER))
            .flex_none()
            .pl(px(WINDOW_BUTTONS))
            .pr(px(PADDING - 8.0))
            .flex()
            .items_center()
            .child(control(back))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_4()
                    .flex()
                    .justify_center()
                    .gap_2()
                    .children(
                        title.map(|title| {
                            div().min_w_0().truncate().child(SharedString::from(title))
                        }),
                    )
                    .child(div().flex_none().text_color(muted).child(place)),
            )
            .child(control(step("previous", scene.has_previous, "←", -1)))
            .child(control(step("next", scene.has_next, "→", 1)))
            .when(self.size.0 >= WIDE, |header| {
                let icon = icon("info", true, column.into_any_element());
                let icon = icon.tooltip(tip_for("Information", ToggleInfo));
                header.child(control(
                    icon.on_click(cx.listener(|this, _, _, cx| this.toggle_info(cx))),
                ))
            })
            .child(control(
                icon("close", true, "×".into_any_element())
                    .tooltip(tip_for("Close", Back))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Go::Close))),
            ))
    }

    fn information(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = &self.scene.item else {
            return div().into_any_element();
        };
        let muted = theme.text_muted;
        let block = self.block();
        let title = item.title.clone().map(|title| {
            div()
                .text_size(px(17.0))
                .line_height(relative(1.3))
                .child(SharedString::from(title))
        });
        let description = block
            .filter(|block| !block.description.is_empty())
            .map(|block| rich::show("description", &block.description, 13.0, theme));
        let row = |name: &'static str, value: AnyElement| {
            div()
                .flex()
                .gap_2()
                .child(div().w(px(72.0)).flex_none().text_color(muted).child(name))
                .child(div().flex_1().min_w_0().child(value))
        };
        let mut rows = vec![row("Type", kind(item, block).into_any_element())];
        if let Some(block) = block {
            if let Some(file) = block.file.as_ref().filter(|file| file.bytes > 0) {
                let name = file.extension.to_ascii_uppercase();
                let text = format!("{name}, {}", settings::size(file.bytes));
                rows.push(row("Format", text.into_any_element()));
            }
            if let Some(source) = block.source.clone() {
                let link = div()
                    .id("source")
                    .debug_selector(|| "source".into())
                    .truncate()
                    .cursor_pointer()
                    .underline()
                    .text_decoration_color(theme.line_hover)
                    .on_click(move |_, _, cx| cx.open_url(&source.url))
                    .child(SharedString::from(source.name));
                rows.push(row("Source", link.into_any_element()));
            }
            if let Some(name) = block.added_by.clone() {
                let name = div().truncate().child(SharedString::from(name));
                let name = match block.added_by_home.clone() {
                    Some(home) => name
                        .id("added-by")
                        .debug_selector(|| "added-by".into())
                        .cursor_pointer()
                        .underline()
                        .text_decoration_color(theme.line_hover)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(Go::Channel(home.clone()));
                        }))
                        .into_any_element(),
                    None => name.into_any_element(),
                };
                rows.push(row("Added by", name));
            }
            if let Some(day) = block.added.clone() {
                rows.push(row("Added", day.into_any_element()));
            }
        }
        let id = item.id;
        let comments = block.and_then(|block| block.comments);
        let column = div()
            .p(px(PADDING))
            .pt(px(20.0))
            .flex()
            .flex_col()
            .gap_4()
            .children(title)
            .children(description)
            .child(div().flex().flex_col().gap_1p5().children(rows))
            .children(self.open_file(theme, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(self.scene.can_connect.then(|| {
                        button("block-connect", "Connect…", theme)
                            .debug_selector(|| "block-connect".into())
                            .flex()
                            .gap_2()
                            .child(div().text_color(muted).child("K"))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(Connect), cx);
                            })
                    }))
                    .children(self.scene.can_edit.then(|| {
                        button("block-edit", "Edit…", theme)
                            .debug_selector(|| "block-edit".into())
                            .flex()
                            .gap_2()
                            .child(div().text_color(muted).child("E"))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(EditBlock), cx);
                            })
                    }))
                    .child(
                        button("open-on-arena", "Open on Are.na", theme)
                            .on_click(move |_, _, cx| cx.open_url(&links::block_url(id))),
                    )
                    .children(self.scene.can_like.then(|| {
                        button("block-like", "More like this", theme)
                            .debug_selector(|| "block-like".into())
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(MoreLikeThis), cx);
                            })
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        self.talk
                            .update(cx, |talk, cx| talk.title(comments, theme, cx)),
                    )
                    .children(self.talk.read(cx).is_open().then(|| self.talk.clone())),
            )
            // This list comes late, so it must not move the buttons.
            .children(self.other_channels(id, theme, cx));
        div()
            .id("information")
            .debug_selector(|| "information".into())
            .w(px(INFO))
            .h_full()
            .flex_none()
            .border_l_1()
            .border_color(theme.line)
            .bg(theme.sidebar)
            .overflow_y_scroll()
            .track_scroll(&self.details)
            .child(column)
            .into_any_element()
    }

    fn other_channels(
        &self,
        id: u64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (channels, total) = self.also.get(&id)?;
        let here = self.scene.slug.as_ref();
        let others: Vec<&Item> = channels
            .iter()
            .filter(|channel| channel.slug.as_ref() != here)
            .collect();
        let total = total - (channels.len() - others.len()).min(*total);
        if others.is_empty() {
            return None;
        }
        let shown = others.len().min(MAX_CHANNELS);
        let rows = others.into_iter().take(shown).enumerate();
        let rows = rows.map(|(index, channel)| {
            let slug = channel.slug.clone();
            div()
                .id(("also", index))
                .debug_selector(move || format!("also-{index}"))
                .h(px(26.0))
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .hover(|style| style.text_color(theme.text_muted))
                .on_click(cx.listener(move |_, _, _, cx| {
                    if let Some(slug) = slug.clone() {
                        cx.emit(Go::Channel(slug));
                    }
                }))
                .child(
                    div()
                        .size(px(7.0))
                        .flex_none()
                        .bg(theme.channel(channel.visibility)),
                )
                .child(div().min_w_0().truncate().child(SharedString::from(
                    channel.title.clone().unwrap_or_default(),
                )))
        });
        let more = (total > shown).then(|| {
            div()
                .pt_1()
                .text_color(theme.text_muted)
                .child(format!("and {} more", total - shown))
        });
        let list = div()
            .flex()
            .flex_col()
            .child(div().pb_1().text_color(theme.text_muted).child("Also in"))
            .children(rows)
            .children(more);
        Some(list)
    }

    /// A message in the middle.
    fn center(text: impl Into<SharedString>, theme: &Theme) -> AnyElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme.text_muted)
            .child(text.into())
            .into_any_element()
    }

    /// All but the image.
    fn content(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let item = self.scene.item.as_ref()?;
        let error = self.errors.get(&item.id);
        match item.kind {
            Kind::Image => None,
            Kind::Text => match (self.block(), error) {
                (Some(block), _) if block.text.is_empty() => {
                    Some(Self::center("Empty text", theme))
                }
                (Some(block), _) => Some(self.text_page(block, theme, cx)),
                (None, Some(error)) => Some(Self::center(error.clone(), theme)),
                (None, None) => None,
            },
            _ if matches!(self.media(), Some(Type::Video | Type::Page)) => {
                self.video_bar(theme, cx)
            }
            _ => Some(self.panel(item, theme, cx)),
        }
    }

    /// The controls below a video.
    fn video_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        // A page has its own controls.
        if self.media() == Some(Type::Page) && !matches!(self.media, Media::Failed(_)) {
            return None;
        }
        let (stage, fit) = (self.stage(), self.fit()?);
        let width = fit.width.max(BAR_WIDTH).min(stage.width - 2.0 * PADDING);
        let bar = div()
            .absolute()
            .left(px(fit.center().0 - width / 2.0))
            .top(px(fit.top + fit.height - stage.top))
            .w(px(width))
            .child(self.controls(theme, cx));
        Some(bar.into_any_element())
    }

    /// The button, the time and the sound of the player.
    fn controls(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (muted, text) = (theme.text_muted, theme.text);
        let bar = div()
            .h(px(BAR))
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .text_size(px(12.0))
            .text_color(muted);
        if let Media::Failed(error) = &self.media {
            let what = match self.media() {
                Some(Type::Page) => "load this page",
                _ => "play this file",
            };
            let text = format!("Ashlar cannot {what}: {error}");
            return bar.justify_center().child(text);
        }
        let status = match &self.media {
            Media::Open(player) => Some(player.status()),
            _ => None,
        };
        let plays = status.is_some_and(|status| status.plays);
        let waits = matches!(self.media, Media::Opens)
            || status.is_some_and(|status| plays && status.waits);
        let length = status.and_then(|status| status.length);
        let right = match length {
            _ if waits => "Loads…".into(),
            Some(length) => clock(length),
            None => String::new(),
        };
        let part = match &self.media {
            Media::Open(player) => player.part(),
            _ => 0.0,
        };
        let view = cx.entity().downgrade();
        let slide = move |slide: Slide, cx: &mut gpui::App| {
            let Slide::To(part) = slide else { return };
            let _ = view.update(cx, |this, cx| {
                if let Media::Open(player) = &mut this.media {
                    player.seek(part);
                    cx.notify();
                }
            });
        };
        let button = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .flex_none()
                .h(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |style| style.text_color(text))
        };
        let play = button("play-pause")
            .w(px(28.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_play(cx);
            }))
            .child(sign(plays, 11.0, text));
        let sound = button("sound")
            .w(px(56.0))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_sound(cx)))
            .child(if self.muted { "Unmute" } else { "Mute" });
        let time = clock(status.map_or(0.0, |status| status.time));
        bar.child(play)
            .child(div().flex_none().min_w(px(32.0)).text_right().child(time))
            .child(
                div()
                    .debug_selector(|| "timeline".into())
                    .flex_1()
                    .min_w_0()
                    .child(self.timeline.show(part, slide, theme).w_full()),
            )
            .child(div().flex_none().min_w(px(32.0)).child(right))
            .child(sound)
    }

    fn text_page(&self, block: &Block, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let page = div()
            .min_h_full()
            .px(px(PADDING))
            .py(px(40.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(div().w_full().max_w(px(COLUMN)).child(rich::show(
                "text",
                &block.text,
                16.0,
                theme,
            )));
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .id("text-page")
                    .debug_selector(|| "text-page".into())
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.text)
                    .child(page),
            )
            .child(
                self.scrollbar
                    .show(self.text.clone(), None, cx.entity_id(), theme),
            )
            .into_any_element()
    }

    /// The title and the button of a link, a file or a video.
    fn panel(&self, item: &Item, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let block = self.block();
        let (stage, fit) = (self.stage(), self.fit());
        let height = panel_height(self.media());
        let top = match fit {
            Some(fit) => fit.top + fit.height,
            None => stage.center().1 - height / 2.0,
        };
        let file = block.and_then(|block| block.file.as_ref());
        let source = block.and_then(|block| block.source.as_ref());
        let detail = match (&self.file, file, source) {
            (Some(FileState::Failed(error)), ..) => Some(error.clone()),
            (Some(FileState::Loading(bytes)), Some(file), _) if file.bytes > 0 => {
                let part = (bytes * 100 / file.bytes).min(100);
                Some(format!("Downloads… {part} %"))
            }
            (Some(FileState::Loading(_)), ..) => Some("Downloads…".into()),
            (_, Some(file), _) => {
                let name = file.extension.to_ascii_uppercase();
                let size = (file.bytes > 0).then(|| settings::size(file.bytes));
                Some(
                    [Some(name), size]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            }
            (_, _, Some(source)) => Some(source.name.to_string()),
            _ => self.errors.get(&item.id).map(|error| error.to_string()),
        };
        let name = match (item.kind, file) {
            (Kind::Attachment, Some(file)) if file.is_document() => "Open the file",
            (Kind::Attachment, _) => "Show the file",
            (Kind::Link, _) => "Open the page",
            (Kind::Embed, _) => "Open in the browser",
            _ => "Open on Are.na",
        };
        let open = block.cloned().map(|block| {
            button("open-block", name, theme)
                .debug_selector(|| "open-block".into())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Go::Open(block.clone()))))
        });
        let title = item.title.clone();
        let width = PANEL_WIDTH.min(stage.width - 2.0 * PADDING);
        div()
            .absolute()
            .left(px(stage.center().0 - width / 2.0))
            .top(px(top - stage.top))
            .w(px(width))
            .h(px(height))
            .pt_4()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .children(title.map(|title| {
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(15.0))
                    .truncate()
                    .child(SharedString::from(title))
            }))
            .children(detail.map(|detail| {
                div()
                    .w_full()
                    .text_center()
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(detail)
            }))
            .children(self.media().map(|_| self.controls(theme, cx)))
            .children(open.map(|open| div().pt_1().child(open)))
            .into_any_element()
    }

    /// The way to the app of the system for a video, which has no space for a
    /// button.
    fn open_file(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let block = self.block().cloned()?;
        let bytes = block.file.as_ref().map_or(0, |file| file.bytes);
        let name = match (self.media()?, &self.file) {
            (Type::Sound, _) => return None,
            (Type::Page, _) => "Open in the browser".into(),
            (_, Some(FileState::Loading(done))) if bytes > 0 => {
                format!("Downloads… {} %", (done * 100 / bytes).min(100))
            }
            (_, Some(FileState::Loading(_))) => "Downloads…".into(),
            _ => "Open the file".into(),
        };
        let button = button("open-block", name, theme)
            .debug_selector(|| "open-block".into())
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Go::Open(block.clone()))));
        let error = match &self.file {
            Some(FileState::Failed(error)) => Some(error.clone()),
            _ => None,
        };
        let error = error.map(|error| div().text_color(theme.text_muted).child(error));
        Some(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(button)
                .children(error)
                .into_any_element(),
        )
    }

    /// The best image that is here, without a new copy to the GPU while the
    /// block moves.
    pub fn image(&self) -> Option<Arc<RenderImage>> {
        let picture = self.block().and_then(|block| block.picture.as_ref());
        let key = picture.map(|picture| ThumbKey::new(&picture.url));
        let playing = self.playing.as_ref();
        if let Some((_, playing)) = playing.filter(|(moving, _)| Some(*moving) == key) {
            return Some(playing.image.clone());
        }
        let loaded = |full| Some(&self.pictures.get(&(key?, full))?.image);
        let best = match self.look.scale > 1.0 {
            true => loaded(true).or_else(|| loaded(false)),
            false => loaded(false),
        };
        let small = self.scene.small.as_ref();
        let grows = self.is_open() && self.open < 1.0;
        // The first frame would be a jump back in a moment.
        let image = if grows || self.scene.plays {
            small.or(best)
        } else {
            best.or(small)
        };
        image.cloned()
    }

    /// The image over all other parts. At rest it stays in its part of the
    /// window; in a movement it comes from the grid.
    fn picture(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let item = self.scene.item.as_ref()?;
        let fit = self.fit()?;
        let window = Rect {
            width: self.size.0,
            height: self.size.1,
            ..Rect::default()
        };
        let clip = window.between(self.stage(), self.open);
        let place = self.scene.image.between(self.look.place(fit), self.open);
        let at = |rect: Rect, from: Rect| {
            div()
                .absolute()
                .left(px(rect.left - from.left))
                .top(px(rect.top - from.top))
                .w(px(rect.width))
                .h(px(rect.height))
        };
        let tint = item.thumb.as_ref().and_then(|thumb| thumb.tint);
        let image = at(place, clip)
            .id("picture")
            .debug_selector(|| "picture".into());
        let media = self.media();
        let (film, is_there) = match &self.media {
            // The page shows how it loads.
            Media::Open(player) => {
                let there = player.is_there() || media == Some(Type::Page);
                (player.picture(), there)
            }
            _ => (None, false),
        };
        let is_there = film.is_some() && is_there;
        let image = image.children(film);
        let image = match self.image() {
            _ if is_there => image,
            Some(image_data) => image.child(
                div().absolute().inset_0().child(
                    img(ImageSource::Render(image_data))
                        .id(("image", item.id))
                        // YouTube makes its pictures in another shape.
                        .object_fit(match media {
                            Some(Type::Page) => ObjectFit::Cover,
                            _ => ObjectFit::Fill,
                        })
                        .size_full(),
                ),
            ),
            None => image.bg(tint.map_or(theme.empty, rgb)),
        };
        let layer = at(clip, Rect::default()).id("stage").overflow_hidden();
        if !self.covers() {
            return Some(layer.child(image).into_any_element());
        }
        // A page has its own controls: the mouse goes there.
        if media == Some(Type::Page) && matches!(self.media, Media::Open(_)) {
            return Some(layer.child(image).into_any_element());
        }
        if matches!(media, Some(Type::Video | Type::Page)) {
            let rests = match &self.media {
                Media::Open(player) => !player.status().plays,
                Media::Closed => true,
                Media::Opens | Media::Failed(_) => false,
            };
            let start = rests.then(|| {
                div()
                    .size(px(64.0))
                    .rounded_full()
                    .bg(gpui::rgba(0x0000_0099))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(sign(false, 22.0, rgb(0xFF_FFFF)))
            });
            // Over a web view too: `occlude` keeps the mouse here.
            let start = div()
                .id("film")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .cursor_pointer()
                .children(start)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_play(cx);
                }));
            return Some(layer.child(image.child(start)).into_any_element());
        }
        let image = image.on_mouse_down(
            MouseButton::Right,
            cx.listener(|_, event: &MouseDownEvent, _, cx| cx.emit(Go::Menu(event.position))),
        );
        if item.kind != Kind::Image {
            let block = self.block().cloned();
            let image =
                image
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        if let Some(block) = block.clone() {
                            cx.emit(Go::Open(block));
                        }
                    }));
            return Some(layer.child(image).into_any_element());
        }
        let layer = layer
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .on_mouse_move(cx.listener(Self::drag))
            .on_pinch(cx.listener(Self::pinch))
            .on_scroll(cx.listener(Self::wheel));
        let layer = match (self.is_enlarged(), self.drag) {
            (_, Some(_)) => layer.cursor_grabbing(),
            (true, None) => layer.cursor_grab(),
            (false, None) => layer,
        };
        Some(layer.child(image).into_any_element())
    }

    /// The frame of a block without an image, in a movement.
    fn outline(&self, theme: &Theme) -> Option<impl IntoElement + use<>> {
        let moves = self.open < 1.0 && self.fit().is_none();
        moves.then(|| {
            let place = self.scene.cell.between(self.stage(), self.open);
            div()
                .absolute()
                .left(px(place.left))
                .top(px(place.top))
                .w(px(place.width))
                .h(px(place.height))
                .border_1()
                .border_color(theme.line_hover)
                .opacity(1.0 - self.open)
        })
    }
}

/// Puts a channel into the list of a block, or takes it out.
fn change((list, total): &mut (Vec<Item>, usize), channel: &Item, there: bool) {
    let place = list.iter().position(|old| old.id == channel.id);
    match (place, there) {
        (None, true) => {
            list.insert(0, channel.clone());
            *total += 1;
        }
        (Some(place), false) => {
            list.remove(place);
            *total = total.saturating_sub(1);
        }
        _ => {}
    }
}

/// What Ashlar can play of a block on this system.
fn media_of(block: Option<&Block>) -> Option<Type> {
    let media = block?.media();
    media.filter(|media| *media != Type::Page || ashlar_media::PAGES)
}

/// The height of the title, the controls and the button.
fn panel_height(media: Option<Type>) -> f32 {
    PANEL + if media.is_some() { BAR } else { 0.0 }
}

/// "Image, 2992 × 2244"
fn kind(item: &Item, block: Option<&Arc<Block>>) -> String {
    let size = block.and_then(|block| block.picture.as_ref()?.size);
    let media = media_of(block.map(|block| &**block));
    match (item.kind, size) {
        (Kind::Image, Some((width, height))) => format!("Image, {width} × {height}"),
        (Kind::Image, None) => "Image".into(),
        (Kind::Text, _) => "Text".into(),
        (Kind::Link | Kind::Embed, _) if media.is_some() => "Video".into(),
        (Kind::Link, _) => "Link".into(),
        (Kind::Attachment, _) => match media {
            Some(Type::Sound) => "Sound".into(),
            Some(_) => "Video".into(),
            None => "File".into(),
        },
        (Kind::Embed, _) => "Embed".into(),
        _ => "Not available".into(),
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let info = (self.info_width() > 0.0).then(|| self.information(&theme, cx));
        let content = self.content(&theme, cx);
        // The text of the grid goes before this text comes.
        let text = (self.open * 2.0 - 1.0).max(0.0);
        div()
            .size_full()
            .relative()
            .text_size(px(13.0))
            .text_color(theme.text)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(theme.background)
                    .opacity(self.open),
            )
            .child(
                div()
                    .size_full()
                    .opacity(text)
                    .flex()
                    .flex_col()
                    .child(self.header(&theme, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .relative()
                                    .overflow_hidden()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.talk.update(cx, |talk, cx| talk.leave(window, cx));
                                        }),
                                    )
                                    .children(content),
                            )
                            .children(info),
                    ),
            )
            .children(self.outline(&theme))
            .children(self.picture(&theme, cx))
    }
}

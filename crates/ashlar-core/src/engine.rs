//! The threads of the app. The UI says what it wants to see
//! ([`Engine::want_pages`], [`Engine::want_thumbs`]) and gets [`Event`]s.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fast_image_resize::Resizer;

use crate::PER_PAGE;
use crate::add;
use crate::api::{self, Client, Contents, Error};
use crate::block::Block;
use crate::channel::INFO_PAGE;
use crate::checkup::Checkup;
use crate::comments::Comment;
use crate::connect::{self, Linking, Refusal};
use crate::describe::{Describer, Home, Reader};
use crate::model::{self, Account, ChannelInfo, Item, Key};
use crate::moving::Reels;
use crate::news::Tapes;
use crate::order::{BlockOrder, ChannelOrder, ConnectionOrder};
use crate::originals::{Folder, Original, Originals};
use crate::page::{self, Page};
use crate::queue::{Job, Queue};
use crate::revise::Texts;
use crate::search::{Index, Results, SearchJob};
use crate::sight::{Eyes, Gaze, Sights};
use crate::store::{CachedPage, MY_CHANNELS, Store, WindowPlace};
use crate::sync::{self, Switch, SyncState};
use crate::thumbs::{
    Decoded, DiskCache, MAX_DISK_BYTES, Pixels, Shape, ThumbJob, ThumbKey, decode, shape,
};
use crate::traffic::{Call, Limits};
use crate::view::{BlockJob, FileState, Opened, PictureJob};

const PAGE_WORKERS: usize = 3;
const DOWNLOAD_WORKERS: usize = 12;
/// For the open block and the ones before and after it.
const PICTURE_WORKERS: usize = 3;

/// The lanes of the thumb queue.
const DISK: usize = 0;
const DOWNLOAD: usize = 1;

pub struct Config {
    /// The folder for the database and the images.
    pub data: PathBuf,
    /// The address of the API; the tests have their own.
    pub api: String,
    /// The time between two requests of the offline copy.
    pub pace: Duration,
    /// The time between the last change of the user and a new list of the
    /// channels.
    pub settle: Duration,
    /// How to look at images, if the system can do that.
    pub eyes: Option<Box<dyn Eyes>>,
    /// How to run the model for the search with a description.
    pub describer: Option<Box<dyn Describer>>,
    /// The address of the files of the model.
    pub models: String,
}

impl Config {
    pub fn new(data: PathBuf) -> Self {
        Self {
            data,
            api: api::BASE.into(),
            pace: sync::PACE,
            settle: connect::SETTLE,
            eyes: None,
            describer: None,
            models: String::new(),
        }
    }
}

/// An event of a channel has the number that [`Engine::open`] gave, so the
/// UI can ignore the events of a channel that is not open now.
pub enum Event {
    Info {
        open: u64,
        info: ChannelInfo,
        fresh: bool,
    },
    Page {
        open: u64,
        page: u32,
        items: Vec<Item>,
        total: usize,
        fresh: bool,
    },
    /// The cached page is still correct.
    PageFresh {
        open: u64,
        page: u32,
    },
    PageFailed {
        open: u64,
        page: u32,
        error: Error,
    },
    /// The user is signed in. `new_token` is there after
    /// [`Engine::sign_in`]: the app must keep it.
    SignedIn {
        account: Account,
        new_token: Option<String>,
    },
    /// There is no token.
    Guest,
    SignInFailed(Error),
    /// All local data is deleted.
    SignedOut,
    /// The user's channels, the last changed one first.
    Channels(Vec<Item>),
    ChannelsFailed(Error),
    /// A page of the channels that the user follows.
    Following {
        page: u32,
        channels: Vec<Item>,
        total: usize,
    },
    /// The page did not come.
    FollowingFailed(u32),
    /// The number of notifications that the user did not read.
    Unread(u32),
    /// The offline copy.
    Sync(SyncState),
    /// The search in images: its options and its progress.
    Sights(Sights),
    /// The size of all local data, after [`Engine::measure_storage`].
    Storage(u64),
    /// The original images and files, after [`Engine::measure_originals`].
    Originals(Originals),
    /// The list of the requests changed: see [`Engine::calls`]. This comes
    /// only after [`Engine::watch_calls`].
    Calls,
    /// The state of the local data, after [`Engine::check_data`].
    Checkup(Checkup),
    /// The API budget is empty for this time.
    Waiting(Duration),
    Thumb {
        key: ThumbKey,
        px: u32,
        pixels: Pixels,
        shape: Shape,
    },
    ThumbFailed {
        key: ThumbKey,
    },
    /// The full data of a block, after [`Engine::want_blocks`].
    Block(Box<Block>),
    BlockFailed {
        id: u64,
        error: Error,
    },
    /// An original image, after [`Engine::want_pictures`]. One that moves has
    /// more than one frame.
    Picture {
        key: ThumbKey,
        px: u32,
        image: Decoded,
    },
    PictureFailed {
        key: ThumbKey,
    },
    /// A page of the channels that have a block, after
    /// [`Engine::find_channels`]. `total` is the number of all channels.
    AlsoIn {
        block: u64,
        order: ConnectionOrder,
        page: u32,
        channels: Vec<Item>,
        total: usize,
    },
    AlsoFailed {
        block: u64,
        order: ConnectionOrder,
        page: u32,
        error: Error,
    },
    /// A page of the comments on a block, the oldest one first. The first
    /// page has the newest ones.
    Comments {
        block: u64,
        page: u32,
        comments: Vec<Comment>,
        total: usize,
    },
    CommentsFailed {
        block: u64,
        error: Error,
    },
    /// The answer to [`Engine::comment`].
    Commented {
        number: u64,
        block: u64,
        result: Result<Comment, Refusal>,
    },
    /// The answer to [`Engine::erase`].
    Erased {
        block: u64,
        comment: u64,
        result: Result<(), Refusal>,
    },
    /// The channels in which the user has a block, after
    /// [`Engine::find_my_channels`].
    MyChannelsWith {
        block: u64,
        channels: Vec<u64>,
    },
    /// The answer to [`Engine::connect`], and the channel that it made.
    Linked {
        number: u64,
        channel: Option<Item>,
        result: Linking,
    },
    /// The answer to [`Engine::disconnect`]. There is none if the link did
    /// not work.
    Unlinked {
        number: u64,
        result: Result<(), Refusal>,
    },
    /// An image as a PNG file, after [`Engine::copy_image`], or why there is
    /// none.
    Copied(Result<Vec<u8>, String>),
    /// The local copy of a file, after [`Engine::find_file`].
    Found {
        block: u64,
        path: Option<PathBuf>,
    },
    /// The file of a block, after [`Engine::fetch_file`].
    File {
        block: u64,
        state: FileState,
    },
    /// The original of a block, after [`Engine::find_original`], or why there
    /// is none.
    Original {
        block: u64,
        file: Result<Original, String>,
    },
    /// The new file, after [`Engine::save_file`], or why there is none.
    Saved(Result<PathBuf, String>),
    /// The file for another app, after [`Engine::lend_file`]. There is none
    /// when it is not on this computer.
    Lent {
        block: u64,
        file: Result<Option<PathBuf>, String>,
    },
    /// The first page of this channel, or another one, came again: the search
    /// can find more, and a new block can be complete.
    Refreshed(Arc<str>),
    /// The answer to [`Engine::shift`].
    Shifted {
        number: u64,
        back: bool,
        result: Result<(), Refusal>,
    },
    /// The answer to [`Engine::revise`]: the new state of the item.
    Revised {
        number: u64,
        result: Result<Item, Refusal>,
    },
    /// The answer to [`Engine::create`].
    Created {
        number: u64,
        result: Result<Item, Refusal>,
    },
    /// The answer to [`Engine::delete`].
    Deleted {
        number: u64,
        result: Result<(), Refusal>,
    },
    /// The answer to [`Engine::find_texts`].
    Texts {
        item: Key,
        texts: Result<Texts, Refusal>,
    },
    /// The answer to [`Engine::add`].
    Added {
        number: u64,
        result: Result<Item, Refusal>,
    },
    /// The blocks that match, after [`Engine::search`].
    Results {
        number: u64,
        results: Results,
    },
}

#[derive(Clone)]
struct PageJob {
    open: u64,
    slug: Arc<str>,
    order: BlockOrder,
    page: u32,
}

impl Job for PageJob {
    type Key = (u64, u32);
    fn key(&self) -> Self::Key {
        (self.open, self.page)
    }
}

pub(crate) type Sink = Box<dyn Fn(Event) + Send + Sync>;

pub(crate) struct Shared {
    pub(crate) client: Client,
    pub(crate) store: Store,
    pub(crate) disk: DiskCache,
    pub(crate) originals: Folder,
    pub(crate) opened: Opened,
    pub(crate) sync: Switch,
    pub(crate) pace: Duration,
    pub(crate) settle: Duration,
    pages: Queue<PageJob, 1>,
    thumbs: Queue<ThumbJob, 2>,
    pub(crate) blocks: Queue<BlockJob, 1>,
    pub(crate) pictures: Queue<PictureJob, 1>,
    pub(crate) reels: Reels,
    pub(crate) searches: Queue<SearchJob, 1>,
    index: Mutex<Index>,
    /// The blocks that the user removes in this moment, with their channels.
    hidden: Mutex<Vec<(Arc<str>, u64)>>,
    /// The feed and the notifications.
    pub(crate) tapes: Tapes,
    pub(crate) news_requests: Mutex<()>,
    /// The results that the user looked at since the start of the app.
    explored: Mutex<HashSet<Arc<str>>>,
    /// The number of changes and uploads that are not complete.
    pub(crate) open_changes: AtomicUsize,
    /// The additions whose files are not in the storage.
    uploads: Mutex<HashSet<u64>>,
    /// The number of the last watch of a channel: see [`Shared::watch`].
    watches: Mutex<HashMap<Arc<str>, u64>>,
    pub(crate) eyes: Option<Box<dyn Eyes>>,
    pub(crate) describer: Option<Box<dyn Describer>>,
    pub(crate) home: Option<Home>,
    pub(crate) reader: Mutex<Reader>,
    pub(crate) gaze: Gaze,
    /// The number of the last request for a file. A download with another
    /// number stops.
    pub(crate) file: AtomicU64,
    /// The number of the last image to copy.
    pub(crate) copy: AtomicU64,
    /// The last file for another app: see [`Engine::lend_file`].
    pub(crate) lent: AtomicU64,
    /// The number of the last check of the local data. An older one stops.
    pub(crate) checkup: AtomicU64,
    pub(crate) sink: Sink,
}

pub struct Engine {
    pub(crate) shared: Arc<Shared>,
    data: PathBuf,
    opens: AtomicU64,
    pub(crate) searches: AtomicU64,
    /// The changes of the user, in their order.
    pub(crate) changes: Sender<connect::Job>,
    /// The new files, in their order.
    pub(crate) uploads: Sender<add::Upload>,
    /// Where the window is now.
    place: Mutex<Option<WindowPlace>>,
}

impl Engine {
    /// Starts the threads. `sink` gets the events, on those threads. The API
    /// requests wait for [`Engine::set_token`].
    pub fn start(
        config: Config,
        sink: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let failed = |error: &dyn std::fmt::Display| {
            format!(
                "The data folder {} does not work: {error}",
                config.data.display()
            )
        };
        let disk = DiskCache::new(config.data.join("images")).map_err(|e| failed(&e))?;
        let store = Store::open(&config.data.join("cache.db")).map_err(|e| failed(&e))?;
        let sync = Switch::new(store.sync_is_on().map_err(|e| failed(&e))?);
        let describer = config.describer.as_deref();
        let home = describer.map(|it| Home::new(&config.data, config.models, it));
        let model = home.as_ref().map(Home::look).unwrap_or_default();
        let gaze = Gaze::new(|sight| store.sight_is_on(sight).unwrap_or(false), model);
        // Decoding uses all of a core. Two cores stay free for the UI and
        // the system.
        let cores = thread::available_parallelism().map_or(4, usize::from);
        let decoders = cores.saturating_sub(2).clamp(2, 6);
        let players = decoders.div_ceil(2);
        let sink = Arc::new(sink);
        let tell = sink.clone();
        let shared = Arc::new(Shared {
            client: Client::new(config.api, move || tell(Event::Calls)),
            store,
            disk,
            originals: Folder::new(&config.data),
            opened: Opened::new(&config.data),
            sync,
            pace: config.pace,
            settle: config.settle,
            pages: Queue::default(),
            thumbs: Queue::default(),
            blocks: Queue::default(),
            pictures: Queue::default(),
            reels: Reels::new(players),
            searches: Queue::default(),
            index: Mutex::default(),
            hidden: Mutex::default(),
            tapes: Mutex::default(),
            explored: Mutex::default(),
            news_requests: Mutex::default(),
            open_changes: AtomicUsize::new(0),
            uploads: Mutex::default(),
            watches: Mutex::default(),
            eyes: config.eyes,
            describer: config.describer,
            home,
            reader: Mutex::default(),
            gaze,
            file: AtomicU64::new(0),
            copy: AtomicU64::new(0),
            lent: AtomicU64::new(0),
            checkup: AtomicU64::new(0),
            sink: Box::new(move |event| sink(event)),
        });
        spawn(&shared, "pages", PAGE_WORKERS, Shared::work_on_pages);
        spawn(&shared, "decode", decoders, Shared::work_on_files);
        spawn(
            &shared,
            "download",
            DOWNLOAD_WORKERS,
            Shared::work_on_downloads,
        );
        let copier = shared.clone();
        spawn(&shared, "sync", 1, move |_| copier.work_on_sync());
        spawn(&shared, "blocks", 1, Shared::work_on_blocks);
        spawn(&shared, "search", 1, Shared::work_on_searches);
        spawn(&shared, "sights", 1, Shared::work_on_sights);
        spawn(&shared, "model", 1, Shared::work_on_model);
        spawn(
            &shared,
            "pictures",
            PICTURE_WORKERS,
            Shared::work_on_pictures,
        );
        for player in 0..players {
            spawn(&shared, "moving", 1, move |shared| {
                shared.work_on_moving(player);
            });
        }
        let (changes, jobs) = mpsc::channel();
        let worker = shared.clone();
        thread::Builder::new()
            .name("changes".into())
            .spawn(move || connect::work(&worker, &jobs))
            .map_err(|error| format!("No thread for the changes: {error}"))?;
        let (uploads, files) = mpsc::channel();
        let (worker, sender) = (shared.clone(), changes.clone());
        thread::Builder::new()
            .name("uploads".into())
            .spawn(move || add::work(&worker, &files, &sender))
            .map_err(|error| format!("No thread for the uploads: {error}"))?;
        Ok(Self {
            shared,
            changes,
            uploads,
            data: config.data,
            opens: AtomicU64::new(0),
            searches: AtomicU64::new(0),
            place: Mutex::default(),
        })
    }

    /// Gives the saved token, or tells that there is none. With a token, the
    /// cached account and channels come as events at once.
    pub fn set_token(&self, token: Option<String>) {
        let Some(token) = token else {
            self.shared.client.set_token(None);
            return (self.shared.sink)(Event::Guest);
        };
        self.in_background(move |shared| {
            if let Ok(Some(account)) = shared.store.account() {
                (shared.sink)(Event::SignedIn {
                    account,
                    new_token: None,
                });
                if let Ok(channels) = shared.store.my_channels() {
                    (shared.sink)(Event::Channels(channels));
                }
                if shared.sync.is_on() {
                    (shared.sink)(Event::Sync(SyncState::On));
                }
                (shared.sink)(Event::Sights(shared.gaze.sights()));
            }
            shared.client.set_token(Some(&token));
            shared.connect(&token, false);
        });
    }

    /// Checks a new token. If it is correct, the app uses it from now on.
    pub fn sign_in(&self, token: String) {
        self.in_background(move |shared| shared.connect(&token, true));
    }

    /// Forgets the token, and deletes all local data: it can contain private
    /// channels.
    pub fn sign_out(&self) {
        self.in_background(|shared| {
            shared.client.set_token(None);
            shared.wipe();
            (shared.sink)(Event::SignedOut);
        });
    }

    /// Asks the server for the user's channels again.
    pub fn refresh_channels(&self) {
        self.in_background(|shared| {
            if let Err(error) = shared.list_again() {
                (shared.sink)(Event::ChannelsFailed(error));
            }
        });
    }

    /// Turns the offline copy of the user's channels on or off. Off deletes
    /// nothing at once, but the images are then a normal cache.
    pub fn set_sync(&self, on: bool) {
        self.in_background(
            move |shared| match shared.store.set_sync(shared.store.session(), on) {
                Ok(()) => shared.switch_sync(on),
                Err(error) => eprintln!("ashlar: the setting is not saved: {error}"),
            },
        );
    }

    /// Adds the original images and files to the offline copy, or stops that.
    /// The files that are here stay.
    pub fn set_originals(&self, on: bool) {
        self.in_background(move |shared| {
            let saved = shared.store.set_originals(shared.store.session(), on);
            if let Err(error) = saved {
                eprintln!("ashlar: the setting is not saved: {error}");
            }
            // A new run has the new setting.
            if shared.sync.is_on() {
                shared.switch_sync(true);
            }
            shared.measure_originals();
        });
    }

    /// Counts the original images and files; [`Event::Originals`] has them.
    pub fn measure_originals(&self) {
        self.in_background(|shared| shared.measure_originals());
    }

    /// The size of the blocks from the last time, in points.
    pub fn block_size(&self) -> Option<f32> {
        self.shared.store.block_size().ok().flatten()
    }

    /// Where the window was at the last end of the app.
    pub fn window(&self) -> Option<WindowPlace> {
        self.shared.store.window().ok().flatten()
    }

    /// The window has this place now. [`Engine::save_window`] saves it.
    pub fn keep_window(&self, place: WindowPlace) {
        *self.place() = Some(place);
    }

    /// This works with the disk, so do not call it on the UI thread before
    /// the end of the app.
    pub fn save_window(&self) {
        let place = self.place().clone();
        if place.is_some()
            && place != self.window()
            && let Some(place) = place
            && let Err(error) = self.shared.store.set_window(&place)
        {
            eprintln!("ashlar: the place of the window is not saved: {error}");
        }
    }

    fn place(&self) -> MutexGuard<'_, Option<WindowPlace>> {
        self.place
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn save_block_size(&self, size: f32) {
        self.in_background(move |shared| {
            if let Err(error) = shared.store.set_block_size(size) {
                eprintln!("ashlar: the block size is not saved: {error}");
            }
        });
    }

    /// The order of the user's channels in the sidebar.
    pub fn channel_order(&self) -> ChannelOrder {
        self.shared.store.channel_order().unwrap_or_default()
    }

    pub fn save_channel_order(&self, order: ChannelOrder) {
        self.in_background(move |shared| {
            if let Err(error) = shared.store.set_channel_order(order) {
                eprintln!("ashlar: the order of the channels is not saved: {error}");
            }
        });
    }

    pub fn sync_is_on(&self) -> bool {
        self.shared.sync.is_on()
    }

    /// The folder with all local data.
    pub fn data(&self) -> &Path {
        &self.data
    }

    /// Tells if somebody looks at the list of the requests.
    pub fn watch_calls(&self, on: bool) {
        self.shared.client.traffic.watch(on);
    }

    /// The last requests, the newest one first; `with_files` adds the images
    /// and the files.
    pub fn calls(&self, with_files: bool) -> Vec<Call> {
        self.shared.client.traffic.calls(with_files)
    }

    /// What the last answers of Are.na say about its limits.
    pub fn limits(&self) -> Limits {
        self.shared.client.traffic.limits()
    }

    /// Finds the size of the local data; [`Event::Storage`] has it.
    pub fn measure_storage(&self) {
        self.in_background(|shared| {
            let images = shared.disk.size().unwrap_or(0);
            let database = shared.store.size().unwrap_or(0);
            let files = shared.originals.size() + shared.opened.size();
            (shared.sink)(Event::Storage(images + database + files));
        });
    }

    pub(crate) fn in_background(&self, work: impl FnOnce(&Shared) + Send + 'static) {
        let shared = self.shared.clone();
        thread::spawn(move || work(&shared));
    }

    /// The channels whose blocks have another order than the normal one.
    pub fn block_orders(&self) -> HashMap<Arc<str>, BlockOrder> {
        self.shared.store.block_orders().unwrap_or_default()
    }

    pub fn save_block_order(&self, slug: Arc<str>, order: BlockOrder) {
        let session = self.shared.store.session();
        self.in_background(move |shared| {
            if let Err(error) = shared.store.set_block_order(session, &slug, order) {
                eprintln!("ashlar: the order of the blocks is not saved: {error}");
            }
        });
    }

    /// Opens a channel: its cached contents come as events at once. Gives
    /// the number of this opening.
    pub fn open(&self, slug: Arc<str>, order: BlockOrder) -> u64 {
        let open = self.opens.fetch_add(1, Ordering::Relaxed) + 1;
        self.in_background(move |shared| {
            if Page::of(&slug) == Some(Page::News) {
                return shared.open_news(open, &slug);
            }
            if let Some(Page::Search(..)) = Page::of(&slug) {
                shared.start_results(&slug);
            }
            if let Ok(Some(info)) = shared.store.info(&slug) {
                let mut total = info.total;
                if let Some(Page::Search(..)) = Page::of(&slug) {
                    // Only the results know their number.
                    let first = shared.store.page(&slug, 1).ok().flatten();
                    total = first.map_or(0, |first| first.total);
                }
                (shared.sink)(Event::Info {
                    open,
                    info,
                    fresh: false,
                });
                shared.arrange(&slug, order);
                let pages = shared.store.pages(&order.key(&slug));
                let (pages, total) = close_gaps(pages.unwrap_or_default(), total);
                for (page, items) in pages {
                    (shared.sink)(Event::Page {
                        open,
                        page,
                        items,
                        total,
                        fresh: false,
                    });
                }
                shared.mark_opened(&slug);
            }
        });
        open
    }

    /// The next [`Engine::open`] shows only the start of these results, until
    /// the new ones are here.
    pub fn renew_results(&self, address: &str) {
        self.shared.explored().remove(address);
    }

    /// The number for a channel that stays open after a change: the answers to
    /// the requests from before the change are old.
    pub fn renew(&self) -> u64 {
        self.opens.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Replaces the list of the pages to ask the server for.
    pub fn want_pages(&self, open: u64, slug: &Arc<str>, order: BlockOrder, pages: &[u32]) {
        let job = |&page| PageJob {
            open,
            slug: slug.clone(),
            order,
            page,
        };
        self.shared.pages.replace(pages.iter().map(job).collect());
    }

    /// Replaces the list of the wanted images.
    pub fn want_thumbs(&self, jobs: Vec<ThumbJob>) {
        self.shared.thumbs.replace(jobs);
    }

    pub fn last_opened(&self) -> Option<Arc<str>> {
        self.shared
            .store
            .last_opened()
            .ok()
            .flatten()
            .map(Into::into)
    }

    /// Makes the disk cache smaller, in the background.
    pub fn tidy(&self) {
        self.in_background(|shared| {
            shared.opened.tidy();
            // Without a correct list, no image is safe to delete.
            if let Ok(keep) = shared.store.images_to_keep() {
                let _ = shared.disk.prune(MAX_DISK_BYTES, &keep);
            }
        });
    }
}

/// After a removal, a local page is shorter than on the server. This moves the
/// next items up, and gives the new total.
fn close_gaps(pages: Vec<(u32, Vec<Item>)>, total: usize) -> (Vec<(u32, Vec<Item>)>, usize) {
    let is_full = |(page, items): &(u32, Vec<Item>)| {
        let start = (*page as usize - 1) * PER_PAGE;
        items.len() >= PER_PAGE.min(total.saturating_sub(start))
    };
    if pages.iter().all(is_full) {
        return (pages, total);
    }
    let last = total.div_ceil(PER_PAGE) as u32;
    let is_complete = pages.iter().map(|(page, _)| *page).eq(1..=last);
    let count = pages.iter().map(|(_, items)| items.len()).sum();
    let runs = pages.chunk_by(|a, b| a.0 + 1 == b.0);
    let runs = runs.flat_map(|run| {
        let items: Vec<_> = run.iter().flat_map(|(_, items)| items).cloned().collect();
        let pages: Vec<_> = items.chunks(PER_PAGE).map(<[Item]>::to_vec).collect();
        (run[0].0..).zip(pages)
    });
    (runs.collect(), if is_complete { count } else { total })
}

fn spawn(
    shared: &Arc<Shared>,
    name: &str,
    count: usize,
    work: impl Fn(&Shared) + Clone + Send + 'static,
) {
    for index in 0..count {
        let (shared, work) = (shared.clone(), work.clone());
        let thread = thread::Builder::new().name(format!("{name}-{index}"));
        if let Err(error) = thread.spawn(move || work(&shared)) {
            eprintln!("ashlar: no thread {name}-{index}: {error}");
        }
    }
}

impl Shared {
    /// The search uses it, and a sign-out deletes it.
    pub(crate) fn index(&self) -> MutexGuard<'_, Index> {
        self.index
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub(crate) fn hidden(&self) -> Vec<(Arc<str>, u64)> {
        let hidden = self.hidden.lock();
        hidden.unwrap_or_else(|poison| poison.into_inner()).clone()
    }

    pub(crate) fn uploads(&self) -> MutexGuard<'_, HashSet<u64>> {
        let uploads = self.uploads.lock();
        uploads.unwrap_or_else(|poison| poison.into_inner())
    }

    pub(crate) fn watches(&self) -> MutexGuard<'_, HashMap<Arc<str>, u64>> {
        let watches = self.watches.lock();
        watches.unwrap_or_else(|poison| poison.into_inner())
    }

    /// The search does not show this block of this channel while the server
    /// removes it.
    pub(crate) fn hide(&self, slug: &Arc<str>, block: u64, on: bool) {
        let hidden = self.hidden.lock();
        let mut hidden = hidden.unwrap_or_else(|poison| poison.into_inner());
        hidden.retain(|(other, id)| (other, *id) != (slug, block));
        if on {
            hidden.push((slug.clone(), block));
        }
    }

    pub(crate) fn wait_for_budget(&self) {
        if let Some(wait) = self.client.wait_time(0) {
            (self.sink)(Event::Waiting(wait));
            thread::sleep(wait);
        }
    }

    /// Finds the account of `token`, then its channels. A `new` token becomes
    /// the token of the app only if the server accepts it.
    fn connect(&self, token: &str, new: bool) {
        let (account, unread) = match self.client.account(token) {
            Ok(answer) => answer,
            Err(error) => return (self.sink)(Event::SignInFailed(error)),
        };
        if new {
            // The cache can have private channels of another user.
            let other = |old: Account| old.id != account.id;
            if self.store.account().ok().flatten().is_some_and(other) {
                if self.sync.is_on() {
                    let text = "The offline copy of another account is here. Sign out first.";
                    return (self.sink)(Event::SignInFailed(Error::Other(text.into())));
                }
                self.wipe();
            }
            self.client.set_token(Some(token));
        }
        let _ = self.store.save_account(self.store.session(), &account);
        (self.sink)(Event::SignedIn {
            account: account.clone(),
            new_token: new.then(|| token.to_owned()),
        });
        (self.sink)(Event::Unread(unread));
        if let Err(error) = self.sync_channels(&account) {
            (self.sink)(Event::ChannelsFailed(error));
        }
    }

    /// Deletes all local data.
    fn wipe(&self) {
        self.switch_sync(false);
        self.gaze.close();
        match self.store.wipe() {
            Ok(files) => self.originals.delete(&files),
            Err(error) => eprintln!("ashlar: the database is not deleted: {error}"),
        }
        *self.index() = Index::default();
        let hidden = self.hidden.lock();
        hidden.unwrap_or_else(|poison| poison.into_inner()).clear();
        self.uploads().clear();
        self.tapes().clear();
        self.explored().clear();
        self.watches().clear();
        self.opened.wipe();
        if let Err(error) = self.disk.wipe() {
            eprintln!("ashlar: the images are not deleted: {error}");
        }
    }

    pub(crate) fn save_image(&self, session: u64, key: ThumbKey, file: &[u8]) -> io::Result<()> {
        self.disk.write(key, file)?;
        if self.store.session() != session {
            self.disk.remove(key);
        }
        Ok(())
    }

    /// Gets the list of channels again. With a token that is not valid now,
    /// the server gives only the public channels. Thus this checks it first.
    pub(crate) fn list_again(&self) -> Result<(), Error> {
        match self.client.known_token() {
            Some(token) => {
                let session = self.store.session();
                let (account, unread) = self.client.account(&token)?;
                if self.store.session() == session {
                    (self.sink)(Event::Unread(unread));
                }
                self.sync_channels(&account)
            }
            None => Ok(()),
        }
    }

    /// Gets the list of the user's channels, page by page. A first list shows
    /// while it grows; a known one is replaced only when it is complete.
    fn sync_channels(&self, account: &Account) -> Result<(), Error> {
        let session = self.store.session();
        let grows = self.store.my_channels().is_ok_and(|list| list.is_empty());
        let mut channels = Vec::new();
        let mut page = 1;
        loop {
            self.wait_for_budget();
            let cached = self.store.page(MY_CHANNELS, page).ok().flatten();
            let etag = cached.as_ref().and_then(|cached| cached.etag.as_deref());
            let data = match (self.client.channels_of(account.id, page, etag), cached) {
                (
                    Ok(Contents::New {
                        items,
                        total,
                        etag,
                        raw,
                    }),
                    _,
                ) => {
                    let data = CachedPage { etag, items, total };
                    let _ = self
                        .store
                        .save_page(session, MY_CHANNELS, page, &data, &raw);
                    data
                }
                (Ok(Contents::NotModified), Some(cached)) => cached,
                (Ok(Contents::NotModified), None) => return Ok(()),
                (Err(Error::RateLimited), _) => continue,
                (Err(error), _) => return Err(error),
            };
            if self.store.session() != session {
                return Ok(());
            }
            let last = data.items.is_empty() || page as usize * PER_PAGE >= data.total;
            channels.extend(data.items);
            model::last_changed_first(&mut channels);
            if last {
                (self.sink)(Event::Channels(channels));
                self.sync.ring();
                return Ok(());
            }
            if grows {
                (self.sink)(Event::Channels(channels.clone()));
            }
            page += 1;
        }
    }

    fn explored(&self) -> MutexGuard<'_, HashSet<Arc<str>>> {
        self.explored.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The local pages of results are correct only for a short time: after
    /// "Back" they all show, and later only the first one.
    fn start_results(&self, address: &Arc<str>) {
        let session = self.store.session();
        let (is_first, is_new) = {
            let mut explored = self.explored();
            (explored.is_empty(), explored.insert(address.clone()))
        };
        if is_first {
            let _ = self.store.forget_random(session);
        }
        if is_new {
            let _ = self.store.keep_start(session, address);
        }
    }

    /// The next start opens this channel. The other pages are not for that:
    /// each start would ask the server for them.
    fn mark_opened(&self, slug: &str) {
        if !page::is_page(slug) {
            let _ = self.store.mark_opened(slug, now());
        }
    }

    fn work_on_pages(&self) {
        loop {
            let job = self.pages.next(0);
            self.wait_for_budget();
            let event = self.fetch(&job);
            // Before the event: the UI answers it with a new list.
            self.pages.finish(job.key());
            (self.sink)(event);
        }
    }

    fn fetch(&self, job: &PageJob) -> Event {
        let PageJob {
            open,
            ref slug,
            order,
            page,
        } = *job;
        let session = self.store.session();
        if Page::of(slug) == Some(Page::News) {
            return self.fetch_news(open, slug, page);
        }
        if page == INFO_PAGE {
            return match self.client.channel(slug) {
                Ok(info) => {
                    // The cache is an extra: without it, the app still works.
                    let _ = self.store.save_info(session, &info);
                    self.mark_opened(&info.slug);
                    Event::Info {
                        open,
                        info,
                        fresh: true,
                    }
                }
                Err(error) => Event::PageFailed { open, page, error },
            };
        }
        let key = order.key(slug);
        let etag = self.store.etag(&key, page).ok().flatten();
        match self.client.contents(slug, order, page, etag.as_deref()) {
            // After a change, the UI does not always have this page.
            Ok(Contents::NotModified) => match self.store.page(&key, page) {
                Ok(Some(data)) => Event::Page {
                    open,
                    page,
                    items: data.items,
                    total: data.total,
                    fresh: true,
                },
                _ => Event::PageFresh { open, page },
            },
            Ok(Contents::New {
                items,
                total,
                etag,
                raw,
            }) => {
                let data = CachedPage { etag, items, total };
                let _ = self.store.save_page(session, &key, page, &data, &raw);
                Event::Page {
                    open,
                    page,
                    items: data.items,
                    total,
                    fresh: true,
                }
            }
            Err(error) => Event::PageFailed { open, page, error },
        }
    }

    /// Gets a page of a channel that is not open, for the search.
    pub(crate) fn fetch_page(&self, slug: &Arc<str>, page: u32) {
        self.wait_for_budget();
        self.fetch(&PageJob {
            open: 0,
            slug: slug.clone(),
            order: BlockOrder::Channel,
            page,
        });
        (self.sink)(Event::Refreshed(slug.clone()));
    }

    /// Makes the local pages in this order from the pages in the order of the
    /// channel, if all of these are here and newer.
    fn arrange(&self, slug: &str, order: BlockOrder) {
        if order == BlockOrder::Channel {
            return;
        }
        let (session, key) = (self.store.session(), order.key(slug));
        let Ok(Some((pages, newest))) = self.store.pages_to_arrange(slug, &key) else {
            return;
        };
        if let Some(pages) = order.arrange(&pages)
            && let Err(error) = self.store.save_arranged(session, &key, newest, &pages)
        {
            eprintln!("ashlar: the order of the blocks is not saved: {error}");
        }
    }

    fn work_on_files(&self) {
        let mut resizer = Resizer::new();
        loop {
            let job = self.thumbs.next(DISK);
            let file = self.disk.read(job.key);
            match file.map(|file| thumb(&file, job.px, &mut resizer)) {
                Some(Ok(thumb)) => self.thumb_done(&job, Some(thumb)),
                Some(Err(_)) => {
                    // A damaged file: download it again.
                    self.disk.remove(job.key);
                    self.thumbs.pass(job, DOWNLOAD);
                }
                None => self.thumbs.pass(job, DOWNLOAD),
            }
        }
    }

    fn work_on_downloads(&self) {
        let mut resizer = Resizer::new();
        loop {
            let job = self.thumbs.next(DOWNLOAD);
            let session = self.store.session();
            let thumb = self.client.image(&job.url).and_then(|file| {
                let thumb = thumb(&file, job.px, &mut resizer)?;
                let _ = self.save_image(session, job.key, &file);
                Ok(thumb)
            });
            self.thumb_done(&job, thumb.ok());
        }
    }

    fn thumb_done(&self, job: &ThumbJob, thumb: Option<(Pixels, Shape)>) {
        self.thumbs.finish(job.key());
        (self.sink)(match thumb {
            Some((pixels, shape)) => Event::Thumb {
                key: job.key,
                px: job.px,
                pixels,
                shape,
            },
            None => Event::ThumbFailed { key: job.key },
        });
    }
}

fn thumb(file: &[u8], px: u32, resizer: &mut Resizer) -> io::Result<(Pixels, Shape)> {
    let pixels = decode(file, px, resizer)?;
    let shape = shape(file).ok_or(io::ErrorKind::InvalidData)?;
    Ok((pixels, shape))
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

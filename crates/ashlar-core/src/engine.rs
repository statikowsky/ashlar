//! The threads of the app. The UI says what it wants to see
//! ([`Engine::want_pages`], [`Engine::want_thumbs`]) and gets [`Event`]s.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fast_image_resize::Resizer;

use crate::PER_PAGE;
use crate::api::{self, Client, Contents, Error};
use crate::channel::INFO_PAGE;
use crate::model::{Account, ChannelInfo, Item};
use crate::queue::{Job, Queue};
use crate::store::{CachedPage, MY_CHANNELS, Store};
use crate::thumbs::{DiskCache, MAX_DISK_BYTES, Pixels, ThumbJob, ThumbKey, decode};

const PAGE_WORKERS: usize = 3;
const DOWNLOAD_WORKERS: usize = 12;

/// The lanes of the thumb queue.
const DISK: usize = 0;
const DOWNLOAD: usize = 1;

pub struct Config {
    /// The folder for the database and the images. All of it is a cache.
    pub cache: PathBuf,
    /// The address of the API; the tests have their own.
    pub api: String,
}

impl Config {
    pub fn new(cache: PathBuf) -> Self {
        Self {
            cache,
            api: api::BASE.into(),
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
    /// The API budget is empty for this time.
    Waiting(Duration),
    Thumb {
        key: ThumbKey,
        px: u32,
        pixels: Pixels,
    },
    ThumbFailed {
        key: ThumbKey,
    },
}

#[derive(Clone)]
struct PageJob {
    open: u64,
    slug: Arc<str>,
    page: u32,
}

impl Job for PageJob {
    type Key = (u64, u32);
    fn key(&self) -> Self::Key {
        (self.open, self.page)
    }
}

type Sink = Box<dyn Fn(Event) + Send + Sync>;

struct Shared {
    client: Client,
    store: Store,
    disk: DiskCache,
    pages: Queue<PageJob, 1>,
    thumbs: Queue<ThumbJob, 2>,
    sink: Sink,
}

pub struct Engine {
    shared: Arc<Shared>,
    opens: AtomicU64,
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
                "The cache folder {} does not work: {error}",
                config.cache.display()
            )
        };
        let disk = DiskCache::new(config.cache.join("images")).map_err(|e| failed(&e))?;
        let store = Store::open(&config.cache.join("cache.db")).map_err(|e| failed(&e))?;
        let shared = Arc::new(Shared {
            client: Client::new(config.api),
            store,
            disk,
            pages: Queue::default(),
            thumbs: Queue::default(),
            sink: Box::new(sink),
        });
        // Decoding uses all of a core. Two cores stay free for the UI and
        // the system.
        let cores = thread::available_parallelism().map_or(4, usize::from);
        let decoders = cores.saturating_sub(2).clamp(2, 6);
        spawn(&shared, "pages", PAGE_WORKERS, Shared::work_on_pages);
        spawn(&shared, "decode", decoders, Shared::work_on_files);
        spawn(
            &shared,
            "download",
            DOWNLOAD_WORKERS,
            Shared::work_on_downloads,
        );
        Ok(Self {
            shared,
            opens: AtomicU64::new(0),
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
            if let Err(error) = shared.store.wipe() {
                eprintln!("ashlar: the cache is not deleted: {error}");
            }
            if let Err(error) = shared.disk.wipe() {
                eprintln!("ashlar: the images are not deleted: {error}");
            }
            (shared.sink)(Event::SignedOut);
        });
    }

    /// Asks the server for the user's channels again.
    pub fn refresh_channels(&self) {
        self.in_background(|shared| {
            if let Ok(Some(account)) = shared.store.account() {
                shared.sync_channels(&account);
            }
        });
    }

    fn in_background(&self, work: impl FnOnce(&Shared) + Send + 'static) {
        let shared = self.shared.clone();
        thread::spawn(move || work(&shared));
    }

    /// Opens a channel: its cached contents come as events at once. Gives
    /// the number of this opening.
    pub fn open(&self, slug: Arc<str>) -> u64 {
        let open = self.opens.fetch_add(1, Ordering::Relaxed) + 1;
        self.in_background(move |shared| {
            if let Ok(Some(channel)) = shared.store.load(&slug) {
                let total = channel.info.total;
                (shared.sink)(Event::Info {
                    open,
                    info: channel.info,
                    fresh: false,
                });
                for (page, items) in channel.pages {
                    (shared.sink)(Event::Page {
                        open,
                        page,
                        items,
                        total,
                        fresh: false,
                    });
                }
                let _ = shared.store.mark_opened(&slug, now());
            }
        });
        open
    }

    /// Replaces the list of the pages to ask the server for.
    pub fn want_pages(&self, open: u64, slug: &Arc<str>, pages: &[u32]) {
        let job = |&page| PageJob {
            open,
            slug: slug.clone(),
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
            let _ = shared.disk.prune(MAX_DISK_BYTES);
        });
    }
}

fn spawn(shared: &Arc<Shared>, name: &str, count: usize, work: fn(&Shared)) {
    for index in 0..count {
        let shared = shared.clone();
        let thread = thread::Builder::new().name(format!("{name}-{index}"));
        if let Err(error) = thread.spawn(move || work(&shared)) {
            eprintln!("ashlar: no thread {name}-{index}: {error}");
        }
    }
}

impl Shared {
    fn wait_for_budget(&self) {
        if let Some(wait) = self.client.wait_time() {
            (self.sink)(Event::Waiting(wait));
            thread::sleep(wait);
        }
    }

    /// Finds the account of `token`, then its channels. A `new` token becomes
    /// the token of the app only if the server accepts it.
    fn connect(&self, token: &str, new: bool) {
        let account = match self.client.account(token) {
            Ok(account) => account,
            Err(error) => return (self.sink)(Event::SignInFailed(error)),
        };
        if new {
            // The cache can have private channels of another user.
            let other = |old: Account| old.id != account.id;
            if self.store.account().ok().flatten().is_some_and(other) {
                let _ = self.store.wipe();
                let _ = self.disk.wipe();
            }
            self.client.set_token(Some(token));
        }
        let _ = self.store.save_account(self.store.session(), &account);
        (self.sink)(Event::SignedIn {
            account: account.clone(),
            new_token: new.then(|| token.to_owned()),
        });
        self.sync_channels(&account);
    }

    /// Gets the list of the user's channels, page by page. A first list shows
    /// while it grows; a known one is replaced only when it is complete.
    fn sync_channels(&self, account: &Account) {
        let session = self.store.session();
        let grows = self.store.my_channels().is_ok_and(|list| list.is_empty());
        let mut channels = Vec::new();
        let mut page = 1;
        loop {
            self.wait_for_budget();
            let cached = self.store.page(MY_CHANNELS, page).ok().flatten();
            let etag = cached.as_ref().and_then(|cached| cached.etag.as_deref());
            let data = match (self.client.channels_of(account.id, page, etag), cached) {
                (Ok(Contents::New { items, total, etag }), _) => {
                    let data = CachedPage { etag, items, total };
                    let _ = self.store.save_page(session, MY_CHANNELS, page, &data);
                    data
                }
                (Ok(Contents::NotModified), Some(cached)) => cached,
                (Ok(Contents::NotModified), None) => return,
                (Err(Error::RateLimited), _) => continue,
                (Err(error), _) => return (self.sink)(Event::ChannelsFailed(error)),
            };
            if self.store.session() != session {
                return;
            }
            let last = data.items.is_empty() || page as usize * PER_PAGE >= data.total;
            channels.extend(data.items);
            if last {
                return (self.sink)(Event::Channels(channels));
            }
            if grows {
                (self.sink)(Event::Channels(channels.clone()));
            }
            page += 1;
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
            page,
        } = *job;
        let session = self.store.session();
        if page == INFO_PAGE {
            return match self.client.channel(slug) {
                Ok(info) => {
                    // The cache is an extra: without it, the app still works.
                    let _ = self.store.save_info(session, &info);
                    let _ = self.store.mark_opened(&info.slug, now());
                    Event::Info {
                        open,
                        info,
                        fresh: true,
                    }
                }
                Err(error) => Event::PageFailed { open, page, error },
            };
        }
        let etag = self.store.etag(slug, page).ok().flatten();
        match self.client.contents(slug, page, etag.as_deref()) {
            Ok(Contents::NotModified) => Event::PageFresh { open, page },
            Ok(Contents::New { items, total, etag }) => {
                let data = CachedPage { etag, items, total };
                let _ = self.store.save_page(session, slug, page, &data);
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

    fn work_on_files(&self) {
        let mut resizer = Resizer::new();
        loop {
            let job = self.thumbs.next(DISK);
            let file = self.disk.read(job.key);
            match file.map(|file| decode(&file, job.px, &mut resizer)) {
                Some(Ok(pixels)) => self.thumb_done(&job, Some(pixels)),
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
            let pixels = self.client.image(&job.url).and_then(|file| {
                let pixels = decode(&file, job.px, &mut resizer)?;
                let _ = self.disk.write(job.key, &file);
                if self.store.session() != session {
                    self.disk.remove(job.key);
                }
                Ok(pixels)
            });
            self.thumb_done(&job, pixels.ok());
        }
    }

    fn thumb_done(&self, job: &ThumbJob, pixels: Option<Pixels>) {
        self.thumbs.finish(job.key());
        (self.sink)(match pixels {
            Some(pixels) => Event::Thumb {
                key: job.key,
                px: job.px,
                pixels,
            },
            None => Event::ThumbFailed { key: job.key },
        });
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

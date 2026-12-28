//! The threads of the app. The UI says what it wants to see
//! ([`Engine::want_pages`], [`Engine::want_thumbs`]) and gets [`Event`]s.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fast_image_resize::Resizer;

use crate::api::{Client, Contents, Error};
use crate::channel::INFO_PAGE;
use crate::model::{ChannelInfo, Item};
use crate::queue::{Job, Queue};
use crate::store::Store;
use crate::thumbs::{DiskCache, MAX_DISK_BYTES, Pixels, ThumbJob, ThumbKey, decode};

const PAGE_WORKERS: usize = 3;
const DOWNLOAD_WORKERS: usize = 12;

/// The lanes of the thumb queue.
const DISK: usize = 0;
const DOWNLOAD: usize = 1;

pub struct Paths {
    /// The folder for the database and the images. All of it is a cache.
    pub cache: PathBuf,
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
    /// Starts the threads. `sink` gets the events, on those threads.
    pub fn start(
        paths: Paths,
        token: Option<String>,
        sink: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let failed = |error: &dyn std::fmt::Display| {
            format!(
                "The cache folder {} does not work: {error}",
                paths.cache.display()
            )
        };
        let disk = DiskCache::new(paths.cache.join("images")).map_err(|e| failed(&e))?;
        let store = Store::open(&paths.cache.join("cache.db")).map_err(|e| failed(&e))?;
        let shared = Arc::new(Shared {
            client: Client::new(token),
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

    /// Opens a channel: its cached contents come as events at once. Gives
    /// the number of this opening.
    pub fn open(&self, slug: Arc<str>) -> u64 {
        let open = self.opens.fetch_add(1, Ordering::Relaxed) + 1;
        let shared = self.shared.clone();
        thread::spawn(move || {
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
        let shared = self.shared.clone();
        thread::spawn(move || shared.disk.prune(MAX_DISK_BYTES));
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
    fn work_on_pages(&self) {
        loop {
            let job = self.pages.next(0);
            if let Some(wait) = self.client.wait_time() {
                (self.sink)(Event::Waiting(wait));
                thread::sleep(wait);
            }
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
        if page == INFO_PAGE {
            return match self.client.channel(slug) {
                Ok(info) => {
                    // The cache is an extra: without it, the app still works.
                    let _ = self.store.save_info(&info);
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
                let _ = self
                    .store
                    .save_page(slug, page, etag.as_deref(), &items, total);
                Event::Page {
                    open,
                    page,
                    items,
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
            let pixels = self.client.image(&job.url).and_then(|file| {
                let pixels = decode(&file, job.px, &mut resizer)?;
                let _ = self.disk.write(job.key, &file);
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

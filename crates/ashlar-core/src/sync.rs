//! The offline copy: all blocks of the user's own channels, with their full
//! data and the images of the grid. It is slow on purpose. It never touches
//! the channels of other people.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::PER_PAGE;
use crate::api::{Contents, Error};
use crate::engine::{Event, Shared, now};
use crate::model::{ChannelInfo, Item, Kind, Thumb};
use crate::order::BlockOrder;
use crate::store::CachedPage;
use crate::thumbs::ThumbKey;

/// The time between two requests: 60 in a minute, which is half of the limit
/// of a free account.
pub const PACE: Duration = Duration::from_secs(1);
/// The part of the request budget that always stays free for the UI.
const RESERVE: u32 = 30;
const IMAGE_WORKERS: usize = 4;
const CHECK_AGAIN: Duration = Duration::from_secs(60 * 60);
const TRY_AGAIN: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, PartialEq)]
pub enum SyncState {
    Off,
    /// The first check since the start did not begin.
    On,
    /// The numbers of blocks or files in the channels that changed, and the
    /// channel that it copies now.
    Copies {
        part: Part,
        done: usize,
        total: usize,
        slug: Arc<str>,
    },
    /// The pass is complete, except for what the server did not give.
    Done(Missing),
    /// Ashlar tries again later.
    Failed(Error),
}

/// The blocks come first, and then the original images and files.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Blocks,
    Files,
}

/// What the server did not give in one pass.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Missing {
    pub channels: usize,
    pub images: usize,
    pub files: usize,
}

/// Why a pass ended early.
pub(crate) enum Stop {
    /// The user turned the copy off, or signed out.
    Off,
    Failed(Error),
}

#[derive(Default)]
struct State {
    on: bool,
    /// Changes with each switch, so that a pass from before it stops.
    run: u64,
    /// The list of channels is new, so there can be work.
    due: bool,
}

#[derive(Default)]
pub(crate) struct Switch {
    state: Mutex<State>,
    changed: Condvar,
}

impl Switch {
    pub fn new(on: bool) -> Self {
        let switch = Self::default();
        switch.lock().on = on;
        switch
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn is_on(&self) -> bool {
        self.lock().on
    }

    pub fn check(&self, run: u64) -> Result<(), Stop> {
        let state = self.lock();
        if state.on && state.run == run {
            Ok(())
        } else {
            Err(Stop::Off)
        }
    }

    /// Tells the worker that the list of channels is new.
    pub fn ring(&self) {
        self.lock().due = true;
        self.changed.notify_all();
    }

    /// Waits until there is work, or until the copy was on for `pause`
    /// without any. Gives the run, and if there is work.
    fn wait(&self, pause: Duration) -> (u64, bool) {
        let mut state = self.lock();
        let mut end = Instant::now() + pause;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if state.on && (state.due || left.is_zero()) {
                return (state.run, std::mem::take(&mut state.due));
            }
            if !state.on {
                end = Instant::now() + pause;
            }
            let waited = self.changed.wait_timeout(state, left.max(PACE));
            state = waited.unwrap_or_else(|poison| poison.into_inner()).0;
        }
    }
}

impl Shared {
    pub(crate) fn switch_sync(&self, on: bool) {
        let mut state = self.sync.lock();
        state.on = on;
        state.run += 1;
        state.due = on;
        // With the lock: a report of the old run cannot come after this.
        (self.sink)(Event::Sync(if on { SyncState::On } else { SyncState::Off }));
        self.sync.changed.notify_all();
    }

    pub(crate) fn report(&self, run: u64, report: SyncState) {
        let state = self.sync.lock();
        if state.on && state.run == run {
            (self.sink)(Event::Sync(report));
        }
    }

    pub(crate) fn work_on_sync(self: &Arc<Self>) {
        let mut pause = TRY_AGAIN;
        loop {
            let (run, due) = self.sync.wait(pause);
            let result = match due {
                true => self.copy_blocks_and_files(run).map(Some),
                // A new list rings the bell.
                false => self.list_again().map(|()| None).map_err(Stop::Failed),
            };
            pause = CHECK_AGAIN;
            match result {
                Ok(Some(missing)) => {
                    self.report(run, SyncState::Done(missing));
                    // New images are here.
                    self.gaze.ring();
                }
                Ok(None) | Err(Stop::Off) => {}
                Err(Stop::Failed(error)) => {
                    self.report(run, SyncState::Failed(error));
                    pause = TRY_AGAIN;
                }
            }
        }
    }

    fn copy_blocks_and_files(self: &Arc<Self>, run: u64) -> Result<Missing, Stop> {
        let mut missing = self.copy_all(run)?;
        if self.store.originals_are_on().map_err(broken)? {
            missing.files = self.copy_originals(run)?;
        }
        Ok(missing)
    }

    /// Copies the channels that changed.
    fn copy_all(self: &Arc<Self>, run: u64) -> Result<Missing, Stop> {
        let session = self.store.session();
        let channels = self.store.channels_to_copy(now()).map_err(broken)?;
        let size = |channel: &Item| channel.count as usize;
        let total = channels.iter().map(size).sum();
        let (mut before, mut missing) = (0, Missing::default());
        for channel in &channels {
            let progress = |blocks: usize| {
                let done = before + blocks.min(size(channel));
                let slug = channel.slug.clone().unwrap_or_default();
                self.report(
                    run,
                    SyncState::Copies {
                        part: Part::Blocks,
                        done,
                        total,
                        slug,
                    },
                );
            };
            match self.copy_channel(run, session, channel, progress) {
                Ok(images) => missing.images += images,
                // The channel changed its name or disappeared after the list.
                Err(Stop::Failed(Error::NotFound | Error::NoAccess)) => missing.channels += 1,
                Err(stop) => return Err(stop),
            }
            before += size(channel);
        }
        Ok(missing)
    }

    /// Gives the number of missing images.
    fn copy_channel(
        self: &Arc<Self>,
        run: u64,
        session: u64,
        channel: &Item,
        progress: impl Fn(usize),
    ) -> Result<usize, Stop> {
        let Some(slug) = channel.slug.clone() else {
            return Ok(0);
        };
        progress(0);
        let (mut page, mut missing, mut complete) = (1, 0, true);
        loop {
            let data = self.copy_page(run, session, &slug, page)?;
            if page == 1 {
                let info = ChannelInfo {
                    id: channel.id,
                    title: channel.title.clone().unwrap_or_else(|| slug.clone()),
                    slug: slug.clone(),
                    owner: channel.owner.clone().unwrap_or_default(),
                    total: data.total,
                    ..ChannelInfo::default()
                };
                self.store.save_info(session, &info).map_err(broken)?;
            }
            let thumbs = data.items.iter().filter_map(|item| item.thumb.as_ref());
            let images = self.copy_images(run, session, thumbs)?;
            missing += images.missing;
            complete &= !images.try_again;
            // The server did not make the image or the file of a new block.
            // Without this, they are missing until the next change.
            if data.items.iter().any(|item| item.kind == Kind::Pending) {
                complete = false;
                if page == 1 {
                    self.watch(&slug);
                }
            }
            let blocks = page as usize * PER_PAGE;
            progress(blocks);
            if data.items.is_empty() || blocks >= data.total {
                break;
            }
            page += 1;
        }
        if complete {
            let updated = channel.updated.as_deref().unwrap_or_default();
            self.store
                .mark_copied(session, &slug, updated, now())
                .map_err(broken)?;
        }
        Ok(missing)
    }

    /// One page from the server, or the cached one if it is still correct.
    fn copy_page(&self, run: u64, session: u64, slug: &str, page: u32) -> Result<CachedPage, Stop> {
        loop {
            thread::sleep(self.pace);
            while let Some(wait) = self.client.wait_time(RESERVE) {
                self.sync.check(run)?;
                thread::sleep(wait.min(Duration::from_secs(1)));
            }
            self.sync.check(run)?;
            let cached = self.store.page(slug, page).ok().flatten();
            let etag = cached.as_ref().and_then(|cached| cached.etag.as_deref());
            return match (
                self.client.contents(slug, BlockOrder::Channel, page, etag),
                cached,
            ) {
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
                    self.store
                        .save_page(session, slug, page, &data, &raw)
                        .map_err(broken)?;
                    Ok(data)
                }
                (Ok(Contents::NotModified), Some(cached)) => Ok(cached),
                (Ok(Contents::NotModified), None) => Err(broken("a page is missing")),
                (Err(Error::RateLimited), _) => continue,
                (Err(error), _) => Err(Stop::Failed(error)),
            };
        }
    }

    fn copy_images<'a>(
        &self,
        run: u64,
        session: u64,
        thumbs: impl Iterator<Item = &'a Thumb>,
    ) -> Result<Images, Stop> {
        let wanted: Vec<_> = thumbs
            .map(|thumb| (ThumbKey::new(&thumb.url), &thumb.url))
            .filter(|(key, _)| !self.disk.has(*key))
            .collect();
        let (next, missing) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let try_again = AtomicBool::new(false);
        let work = || {
            while let Some((key, url)) = wanted.get(next.fetch_add(1, Ordering::Relaxed)) {
                if self.sync.check(run).is_err() {
                    return;
                }
                let saved = self
                    .client
                    .image(url)
                    .and_then(|file| self.save_image(session, *key, &file));
                if let Err(error) = saved {
                    missing.fetch_add(1, Ordering::Relaxed);
                    let gone = error.kind() == std::io::ErrorKind::NotFound;
                    try_again.fetch_or(!gone, Ordering::Relaxed);
                }
            }
        };
        thread::scope(|scope| {
            for _ in 0..IMAGE_WORKERS.min(wanted.len()) {
                scope.spawn(work);
            }
        });
        self.sync.check(run)?;
        Ok(Images {
            missing: missing.into_inner(),
            try_again: try_again.into_inner(),
        })
    }
}

struct Images {
    missing: usize,
    /// An image can be there the next time; its channel is not complete.
    try_again: bool,
}

/// The local data does not work, for example because the disk is full.
pub(crate) fn broken(error: impl std::fmt::Display) -> Stop {
    Stop::Failed(Error::Other(format!("Ashlar cannot save data: {error}")))
}

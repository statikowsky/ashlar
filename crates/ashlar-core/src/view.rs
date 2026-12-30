//! The work for the block view: the full data of a block, its original
//! image, the other channels that have it, and its file.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use fast_image_resize::Resizer;

use crate::api::{Error, FileError};
use crate::block::{self, Block};
use crate::engine::{Engine, Event, Shared};
use crate::order::{BlockOrder, ConnectionOrder};
use crate::originals::{Original, mark_as_download, size_of};
use crate::queue::Job;
use crate::thumbs::{Decoded, ThumbKey, decode_original, to_png};

/// A larger image shows in the version that the server made.
const MAX_BYTES: usize = 96 << 20;
/// Ashlar deletes the file of a block after this time.
const KEEP_FILES: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const REPORT_PAUSE: Duration = Duration::from_millis(100);

/// The full data of the block `id`, which is on this page of the channel.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockJob {
    pub slug: Arc<str>,
    pub order: BlockOrder,
    pub page: u32,
    pub id: u64,
}

impl Job for BlockJob {
    type Key = u64;
    fn key(&self) -> u64 {
        self.id
    }
}

/// The original image. `backup` is for a format that Ashlar does not know.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureJob {
    pub key: ThumbKey,
    pub url: Arc<str>,
    pub backup: Option<Arc<str>>,
    /// The image must fit in a square with this side, in pixels.
    pub px: u32,
}

impl Job for PictureJob {
    type Key = (ThumbKey, u32);
    fn key(&self) -> Self::Key {
        (self.key, self.px)
    }
}

/// The file of a block, after [`Engine::fetch_file`].
#[derive(Clone, Debug, PartialEq)]
pub enum FileState {
    /// The number of bytes that are here.
    Loading(u64),
    Ready(PathBuf),
    Failed(String),
}

impl Engine {
    /// Replaces the list of the blocks whose data the UI needs.
    pub fn want_blocks(&self, jobs: Vec<BlockJob>) {
        self.shared.blocks.replace(jobs);
    }

    /// Replaces the list of the original images that the UI needs. The
    /// download of an image that is not in the list stops.
    pub fn want_pictures(&self, jobs: Vec<PictureJob>) {
        self.shared.pictures.replace(jobs);
    }

    /// Asks for a page of the channels that have the block: one API request.
    /// [`Event::AlsoIn`] has the answer.
    pub fn find_channels(&self, block: u64, order: ConnectionOrder, page: u32) {
        self.in_background(move |shared| {
            let session = shared.store.session();
            let answer = shared.client.channels_with(block, order, page);
            // The user signed out during the request.
            if shared.store.session() != session {
                return;
            }
            (shared.sink)(match answer {
                Ok((channels, total)) => Event::AlsoIn {
                    block,
                    order,
                    page,
                    channels,
                    total,
                },
                Err(error) => Event::AlsoFailed {
                    block,
                    order,
                    page,
                    error,
                },
            });
        });
    }

    /// Looks for a local copy of the file, and does not download it.
    pub fn find_file(&self, file: Original) {
        self.in_background(move |shared| {
            let opened = || Some(shared.opened_path(&file).1).filter(|path| path.exists());
            let path = shared.local_original(&file.url).or_else(opened);
            let block = file.block;
            (shared.sink)(Event::Found { block, path });
        });
    }

    /// Gets a local copy of the file. A new call, or
    /// [`Engine::forget_file`], stops the download before it.
    pub fn fetch_file(&self, file: Original) {
        let number = self.shared.file.fetch_add(1, Ordering::Relaxed) + 1;
        self.in_background(move |shared| {
            let block = file.block;
            let goes_on = || shared.file.load(Ordering::Relaxed) == number;
            let tell = |bytes| {
                let state = FileState::Loading(bytes);
                (shared.sink)(Event::File { block, state });
            };
            let state = match shared.fetch_file(&file, goes_on, tell) {
                Ok(path) => FileState::Ready(path),
                Err(FileError::Stopped) => return,
                Err(FileError::Gone) => FileState::Failed("This file is not on Are.na now".into()),
                Err(FileError::Network(error)) => {
                    FileState::Failed(format!("The download did not work: {error}"))
                }
                Err(FileError::Disk(error)) => {
                    FileState::Failed(format!("The file is not saved: {error}"))
                }
            };
            (shared.sink)(Event::File { block, state });
        });
    }

    pub fn forget_file(&self) {
        self.shared.file.fetch_add(1, Ordering::Relaxed);
    }

    /// Gets the original image of a block for another app. A new call stops
    /// the one before it.
    pub fn copy_image(&self, job: BlockJob) {
        let number = self.shared.copy.fetch_add(1, Ordering::Relaxed) + 1;
        self.in_background(move |shared| {
            let goes_on = || shared.copy.load(Ordering::Relaxed) == number;
            let image = shared.copy_image(&job, goes_on);
            if !goes_on() {
                return;
            }
            let image = image.map_err(|error| match error {
                FileError::Gone => "This image is not on Are.na now".into(),
                FileError::Network(error) => format!("The image did not arrive: {error}"),
                FileError::Disk(_) | FileError::Stopped => "Ashlar cannot copy this image".into(),
            });
            (shared.sink)(Event::Copied(image));
        });
    }
}

impl Shared {
    pub(crate) fn work_on_blocks(&self) {
        loop {
            let job = self.blocks.next(0);
            let found = self.find_block(&job);
            self.blocks.finish(job.id);
            (self.sink)(match found {
                Ok(block) => Event::Block(Box::new(block)),
                Err(error) => Event::BlockFailed { id: job.id, error },
            });
        }
    }

    pub(crate) fn local_block(&self, job: &BlockJob) -> Option<Block> {
        let slug = job.order.key(&job.slug);
        // After a change of the user, it can be on the page next to it.
        let pages = [job.page, job.page + 1, job.page.saturating_sub(1)];
        pages.into_iter().find_map(|page| {
            let page = self.store.raw_page(&slug, page).ok()??;
            block::find(&page, job.id)
        })
    }

    /// The local page has the block, except after a change in the channel.
    fn find_block(&self, job: &BlockJob) -> Result<Block, Error> {
        if let Some(block) = self.local_block(job) {
            return Ok(block);
        }
        self.wait_for_budget();
        if !self.blocks.wants(job.id) {
            return Err(Error::RateLimited);
        }
        self.client.block(job.id)
    }

    pub(crate) fn work_on_pictures(&self) {
        let mut resizer = Resizer::new();
        loop {
            let job = self.pictures.next(0);
            let event = match self.picture(&job, &mut resizer) {
                Ok(image) => Event::Picture {
                    key: job.key,
                    px: job.px,
                    image,
                },
                // The user can come back to it in this moment.
                Err(FileError::Stopped) => {
                    self.pictures.pass(job, 0);
                    continue;
                }
                Err(_) => Event::PictureFailed { key: job.key },
            };
            self.pictures.finish(job.key());
            (self.sink)(event);
        }
    }

    fn picture(&self, job: &PictureJob, resizer: &mut Resizer) -> Result<Decoded, FileError> {
        match (self.picture_from(&job.url, job, resizer), &job.backup) {
            (Err(FileError::Gone | FileError::Disk(_)), Some(backup)) => {
                self.picture_from(backup, job, resizer)
            }
            (result, _) => result,
        }
    }

    fn picture_from(
        &self,
        url: &str,
        job: &PictureJob,
        resizer: &mut Resizer,
    ) -> Result<Decoded, FileError> {
        let goes_on = || self.pictures.wants(job.key());
        self.read_image(url, goes_on, |file| decode_original(file, job.px, resizer))
    }

    /// The data of a block for an action of the user.
    pub(crate) fn full_block(&self, job: &BlockJob) -> Result<Block, FileError> {
        if let Some(block) = self.local_block(job) {
            return Ok(block);
        }
        self.wait_for_budget();
        let block = self.client.block(job.id);
        block.map_err(|error| FileError::Network(error.to_string()))
    }

    fn copy_image(&self, job: &BlockJob, goes_on: impl Fn() -> bool) -> Result<Vec<u8>, FileError> {
        let session = self.store.session();
        let block = self.full_block(job)?;
        let picture = block.picture.ok_or(FileError::Gone)?;
        let image = match (
            self.read_image(&picture.url, &goes_on, to_png),
            &picture.backup,
        ) {
            (Err(FileError::Gone | FileError::Disk(_)), Some(backup)) => {
                self.read_image(backup, &goes_on, to_png)
            }
            (result, _) => result,
        };
        // After a sign-out, a private image must not go to another app.
        if self.store.session() != session {
            return Err(FileError::Stopped);
        }
        image
    }

    /// Reads an image from the disk, or from the network if it is not there.
    fn read_image<T>(
        &self,
        url: &str,
        goes_on: impl Fn() -> bool,
        mut read: impl FnMut(&[u8]) -> io::Result<T>,
    ) -> Result<T, FileError> {
        let session = self.store.session();
        let key = ThumbKey::new(url);
        if let Some(file) = self.read_original(url).or_else(|| self.disk.read(key)) {
            match read(&file) {
                Ok(image) => return Ok(image),
                // A damaged file: download it again.
                Err(_) => self.disk.remove(key),
            }
        }
        let mut file = Limited(Vec::new());
        self.client.file(url, &mut file, goes_on)?;
        let image = read(&file.0)?;
        let _ = self.save_image(session, key, &file.0);
        Ok(image)
    }

    /// The file from the offline copy.
    pub(crate) fn read_original(&self, url: &str) -> Option<Vec<u8>> {
        fs::read(self.local_original(url)?).ok()
    }

    pub(crate) fn local_original(&self, url: &str) -> Option<PathBuf> {
        let (folder, name) = self.store.file_from(url).ok().flatten()?;
        let path = self.originals.path(&folder, &name);
        path.exists().then_some(path)
    }

    /// The folder and the path of a file that the user opened.
    fn opened_path(&self, file: &Original) -> (PathBuf, PathBuf) {
        let dir = self.opened.0.join(ThumbKey::new(&file.url).to_string());
        let path = dir.join(file.file_name());
        (dir, path)
    }

    /// The original image that the block view saved, if it is complete.
    fn cached_original(&self, file: &Original) -> Option<PathBuf> {
        let path = self.disk.path(ThumbKey::new(&file.url));
        let size = fs::metadata(&path).ok()?.len();
        (size > 0 && size == file.bytes).then_some(path)
    }

    /// True when [`Shared::fetch_file`] needs no network.
    pub(crate) fn has_file(&self, file: &Original) -> bool {
        self.local_original(&file.url).is_some()
            || self.opened_path(file).1.exists()
            || self.cached_original(file).is_some()
    }

    /// The path of a local copy. `tell` gets the number of bytes during a
    /// download, which stops when `goes_on` gives false.
    pub(crate) fn fetch_file(
        &self,
        file: &Original,
        goes_on: impl Fn() -> bool,
        tell: impl Fn(u64),
    ) -> Result<PathBuf, FileError> {
        static DOWNLOADS: AtomicU64 = AtomicU64::new(0);
        if let Some(path) = self.local_original(&file.url) {
            return Ok(path);
        }
        let session = self.store.session();
        let (dir, path) = self.opened_path(file);
        if path.exists() {
            return Ok(path);
        }
        fs::create_dir_all(&dir)?;
        // Two actions can get the same file at the same time.
        let number = DOWNLOADS.fetch_add(1, Ordering::Relaxed);
        let part = dir.join(format!("{number}.part"));
        let from_cache = self.cached_original(file);
        let from_cache = from_cache.is_some_and(|image| fs::copy(image, &part).is_ok());
        let result = match from_cache {
            true => Ok(()),
            false => self.download(file, &part, goes_on, tell),
        };
        let result = result.and_then(|()| {
            fs::rename(&part, &path)?;
            mark_as_download(&path);
            lock(&path)?;
            // After a sign-out, nothing would delete this file.
            if self.store.session() != session {
                let _ = fs::remove_file(&path);
                return Err(FileError::Stopped);
            }
            Ok(path)
        });
        if result.is_err() {
            let _ = fs::remove_file(&part);
            // Another action can have a file here: then the folder stays.
            let _ = fs::remove_dir(&dir);
        }
        result
    }

    fn download(
        &self,
        file: &Original,
        to: &Path,
        goes_on: impl Fn() -> bool,
        tell: impl Fn(u64),
    ) -> Result<(), FileError> {
        let mut file_on_disk = Counted {
            file: File::create(to)?,
            bytes: 0,
            told: Instant::now(),
            tell,
        };
        (file_on_disk.tell)(0);
        self.client.file(&file.url, &mut file_on_disk, &goes_on)?;
        if goes_on() {
            Ok(())
        } else {
            Err(FileError::Stopped)
        }
    }
}

/// An app that shows the file must not change it here, because Ashlar deletes
/// it later. The app then offers to save a copy.
fn lock(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o400))?;
    }
    let _ = path;
    Ok(())
}

/// The folder of the files that the user opened. Each file has its own
/// folder, so that it can keep its name.
pub(crate) struct Opened(PathBuf);

impl Opened {
    pub fn new(data: &Path) -> Self {
        Self(data.join("Opened"))
    }

    pub fn size(&self) -> u64 {
        size_of(&self.0)
    }

    pub fn wipe(&self) {
        if let Err(error) = fs::remove_dir_all(&self.0)
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("ashlar: {} is not deleted: {error}", self.0.display());
        }
    }

    /// Deletes the old files.
    pub fn tidy(&self) {
        let Some(limit) = SystemTime::now().checked_sub(KEEP_FILES) else {
            return;
        };
        for dir in fs::read_dir(&self.0).into_iter().flatten().flatten() {
            let time = dir.metadata().and_then(|data| data.modified());
            if time.is_ok_and(|time| time < limit) {
                let _ = fs::remove_dir_all(dir.path());
            }
        }
    }
}

/// A file in memory that cannot become too large.
struct Limited(Vec<u8>);

impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len() + bytes.len() > MAX_BYTES {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Tells how much of a file is here, some times in each second.
struct Counted<F: Fn(u64)> {
    file: File,
    bytes: u64,
    told: Instant,
    tell: F,
}

impl<F: Fn(u64)> Write for Counted<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.file.write(bytes)?;
        self.bytes += count as u64;
        if self.told.elapsed() >= REPORT_PAUSE {
            self.told = Instant::now();
            (self.tell)(self.bytes);
        }
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

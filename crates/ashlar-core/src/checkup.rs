//! The check of the local data: is all of the offline copy here, do the files
//! look complete, and did the search in images look at all of them? It reads
//! only the disk and sends no request. The repair does not get anything
//! itself: it tells the offline copy what to get again.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use fast_image_resize::Resizer;
use serde::Deserialize;

use crate::engine::{Engine, Event, Shared, now};
use crate::model::{Item, Kind};
use crate::originals::{self, Original};
use crate::sight::{Progress, REPORT, Sight};
use crate::store;
use crate::thumbs::{self, ThumbKey};

#[derive(Clone, Debug, PartialEq)]
pub enum Checkup {
    /// The number of files that it looked at.
    Works(Progress),
    Done(Report),
}

/// What is here, and what must be here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// The channels whose copy is not older than the list of the channels.
    pub channels: Progress,
    pub blocks: Progress,
    /// The images of the grid; an image in two channels counts one time.
    pub images: Progress,
    /// The original images and files, if the user wants them.
    pub files: Option<Progress>,
    /// What the search in images knows, for each part that is on.
    pub scenes: Option<Progress>,
    pub alike: Option<Progress>,
    pub words: Option<Progress>,
    /// The original files with another size than on Are.na. The user can
    /// change these files, so a repair does not touch them.
    pub changed: usize,
    /// The blocks that Are.na still makes. The copy gets them later.
    pub waiting: usize,
    /// The blocks that Are.na could not make.
    pub failed: Vec<u64>,
    /// The database is damaged.
    pub broken: bool,
}

impl Progress {
    pub fn is_complete(self) -> bool {
        self.done >= self.total
    }

    fn count(&mut self, is_here: bool) {
        self.total += 1;
        self.done += usize::from(is_here);
    }
}

impl Report {
    /// The offline copy can get something again.
    pub fn has_gaps(&self) -> bool {
        let parts = [Some(self.channels), Some(self.blocks), Some(self.images)];
        let mut parts = parts.into_iter().chain([self.files]).flatten();
        parts.any(|part| !part.is_complete())
    }

    /// The search in images did not look at all images.
    pub fn is_behind(&self) -> bool {
        let mut parts = [self.scenes, self.alike, self.words].into_iter().flatten();
        parts.any(|part| !part.is_complete())
    }
}

/// What a repair must do in one channel.
#[derive(Default)]
struct Gap {
    slug: Arc<str>,
    /// The pages must come again from the server.
    pages: bool,
    images: bool,
    files: bool,
}

#[derive(Default)]
struct Gaps {
    channels: Vec<Gap>,
    images: Vec<ThumbKey>,
    /// The original files without contents.
    empty: Vec<PathBuf>,
}

#[derive(Deserialize)]
struct WirePage {
    data: Vec<WireBlock>,
}

#[derive(Deserialize)]
struct WireBlock {
    id: u64,
    state: Option<String>,
}

/// One channel, from its local pages.
struct Channel {
    item: Item,
    items: Vec<Item>,
    /// The number of blocks on the server.
    total: usize,
    originals: Vec<Original>,
    /// All pages have their full data.
    is_full: bool,
}

impl Engine {
    /// Looks at all local data of the offline copy; [`Event::Checkup`] has
    /// the result. A second check stops the first one.
    pub fn check_data(&self) {
        self.start_checkup(false);
    }

    /// Gets what is missing again: [`Event::Sync`] tells when it is here.
    pub fn repair_data(&self) {
        self.start_checkup(true);
    }

    fn start_checkup(&self, repairs: bool) {
        let database = self.data().join("cache.db");
        let turn = self.shared.checkup.fetch_add(1, Ordering::AcqRel) + 1;
        self.in_background(move |shared| {
            let session = shared.store.session();
            let goes_on = || {
                shared.checkup.load(Ordering::Acquire) == turn && shared.store.session() == session
            };
            match shared.examine(&database, &goes_on) {
                Ok(Some((_, gaps))) if repairs => shared.repair(session, &gaps),
                Ok(Some((report, _))) => (shared.sink)(Event::Checkup(Checkup::Done(report))),
                Ok(None) => {}
                Err(error) => {
                    eprintln!("ashlar: the local data has an error: {error}");
                    let broken = true;
                    (shared.sink)(Event::Checkup(Checkup::Done(Report {
                        broken,
                        ..Report::default()
                    })));
                }
            }
        });
    }
}

impl Shared {
    /// Gives nothing when the check must stop.
    fn examine(
        &self,
        database: &Path,
        goes_on: &impl Fn() -> bool,
    ) -> rusqlite::Result<Option<(Report, Gaps)>> {
        let (mut report, mut gaps) = (Report::default(), Gaps::default());
        let old = self.store.channels_to_copy(now())?;
        let old: HashSet<u64> = old.iter().map(|channel| channel.id).collect();
        let wants_files = self.store.originals_are_on()?;
        let mut channels = Vec::new();
        for item in self.store.my_channels()? {
            if !goes_on() {
                return Ok(None);
            }
            let channel = self.read_channel(item, &mut report)?;
            let here = channel.items.len().min(channel.total);
            report.channels.count(!old.contains(&channel.item.id));
            report.blocks.done += here;
            report.blocks.total += channel.total;
            channels.push(channel);
        }
        report.failed.sort_unstable();
        report.failed.dedup();

        let thumbs = |channel: &Channel| -> Vec<ThumbKey> {
            let thumbs = channel.items.iter().filter_map(|item| item.thumb.as_ref());
            thumbs.map(|thumb| ThumbKey::new(&thumb.url)).collect()
        };
        let images: HashSet<ThumbKey> = channels.iter().flat_map(thumbs).collect();
        let files = channels.iter().map(|channel| channel.originals.len());
        let files = if wants_files { files.sum() } else { 0 };
        let mut progress = Progress {
            done: 0,
            total: images.len() + files,
        };
        let mut last = Instant::now();
        let mut step = || {
            progress.done += 1;
            if last.elapsed() >= REPORT {
                last = Instant::now();
                (self.sink)(Event::Checkup(Checkup::Works(progress)));
            }
        };

        let mut resizer = Resizer::new();
        let mut lost = HashSet::new();
        for key in &images {
            if !goes_on() {
                return Ok(None);
            }
            let is_here = is_whole(&self.disk.path(*key), &mut resizer);
            report.images.count(is_here);
            if !is_here {
                lost.insert(*key);
            }
            step();
        }
        for channel in &channels {
            let mut gap = Gap {
                slug: channel.item.slug.clone().unwrap_or_default(),
                pages: !channel.is_full || channel.items.len() < channel.total,
                images: thumbs(channel).iter().any(|key| lost.contains(key)),
                files: false,
            };
            for original in channel.originals.iter().filter(|_| wants_files) {
                if !goes_on() {
                    return Ok(None);
                }
                let is_here = match self.state_of(channel.item.id, original)? {
                    FileIs::Here => true,
                    FileIs::Changed => {
                        report.changed += 1;
                        true
                    }
                    FileIs::Empty(path) => {
                        gaps.empty.push(path);
                        false
                    }
                    FileIs::Missing => false,
                };
                report.files.get_or_insert_default().count(is_here);
                gap.files |= !is_here;
                step();
            }
            if gap.pages || gap.images || gap.files || old.contains(&channel.item.id) {
                gaps.channels.push(gap);
            }
        }
        gaps.images = lost.into_iter().collect();

        let sights = self.gaze.sights();
        let mut index = self.index();
        index.refresh(&self.store, self.versions())?;
        let known = |sight| {
            sights.get(sight)?;
            let known = images.iter().filter(|key| index.knows(sight, **key));
            Some(Progress {
                done: known.count(),
                total: images.len(),
            })
        };
        report.scenes = known(Sight::Scenes);
        report.alike = known(Sight::Alike);
        report.words = known(Sight::Words);
        drop(index);
        report.broken = !store::is_sound(database)?;
        Ok(goes_on().then_some((report, gaps)))
    }

    fn read_channel(&self, item: Item, report: &mut Report) -> rusqlite::Result<Channel> {
        let slug = item.slug.clone().unwrap_or_default();
        let total = self.store.page(&slug, 1)?.map(|page| page.total);
        let mut channel = Channel {
            total: total.unwrap_or(item.count as usize),
            item,
            items: Vec::new(),
            originals: Vec::new(),
            is_full: true,
        };
        for (page, items) in self.store.pages(&slug)? {
            report.waiting += items.iter().filter(|it| it.kind == Kind::Pending).count();
            channel.items.extend(items);
            let raw = self.store.raw_page(&slug, page)?;
            let blocks = raw.as_deref().map(serde_json::from_slice::<WirePage>);
            let Some(Ok(blocks)) = blocks else {
                channel.is_full = false;
                continue;
            };
            channel
                .originals
                .extend(originals::parse(&raw.unwrap_or_default()));
            let failed = blocks.data.iter();
            let failed = failed.filter(|block| block.state.as_deref() == Some("failed"));
            report.failed.extend(failed.map(|block| block.id));
        }
        Ok(channel)
    }

    fn state_of(&self, channel: u64, original: &Original) -> rusqlite::Result<FileIs> {
        let known = self.store.original(channel, original.block)?;
        let Some((_, folder, name)) = known.filter(|(url, ..)| **url == *original.url) else {
            return Ok(FileIs::Missing);
        };
        let path = self.originals.path(&folder, &name);
        Ok(match fs::metadata(&path).map(|about| about.len()) {
            Err(_) => FileIs::Missing,
            // The server does not know all sizes.
            Ok(_) if original.bytes == 0 => FileIs::Here,
            Ok(0) => FileIs::Empty(path),
            Ok(bytes) if bytes == original.bytes => FileIs::Here,
            Ok(_) => FileIs::Changed,
        })
    }

    /// Removes what is damaged, and wakes the copy and the search in images.
    fn repair(&self, session: u64, gaps: &Gaps) {
        for key in &gaps.images {
            self.disk.remove(*key);
        }
        for path in &gaps.empty {
            let _ = fs::remove_file(path);
        }
        for gap in &gaps.channels {
            let only_files = !gap.pages && !gap.images;
            let saved = match only_files && gap.files {
                true => self.store.forget_originals(session, &gap.slug),
                false => self.store.forget_copy(session, &gap.slug, gap.pages),
            };
            if let Err(error) = saved {
                eprintln!("ashlar: the repair does not work: {error}");
            }
        }
        self.sync.ring();
        self.gaze.ring();
    }
}

enum FileIs {
    Here,
    /// It has another size than on the server.
    Changed,
    Empty(PathBuf),
    Missing,
}

/// The first and the last bytes of a file, and its size.
fn ends(path: &Path) -> io::Result<(Vec<u8>, Vec<u8>, u64)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let (mut head, mut tail) = (Vec::new(), Vec::new());
    file.by_ref().take(16).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(size.saturating_sub(64)))?;
    file.read_to_end(&mut tail)?;
    Ok((head, tail, size))
}

/// Looks at the start and the end of an image: to decode all of them would
/// need minutes.
fn is_whole(path: &Path, resizer: &mut Resizer) -> bool {
    let Ok((head, tail, size)) = ends(path) else {
        return false;
    };
    let has = |end: &[u8]| tail.windows(end.len()).any(|part| part == end);
    match head.as_slice() {
        [0xFF, 0xD8, 0xFF, ..] => has(&[0xFF, 0xD9]),
        [0x89, b'P', b'N', b'G', ..] => has(b"IEND\xAE\x42\x60\x82"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            a,
            b,
            c,
            d,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => u64::from(u32::from_le_bytes([*a, *b, *c, *d])) + 8 <= size,
        // Some GIFs on Are.na have no correct end, and all apps show them.
        _ => {
            let is_gif = head.starts_with(b"GIF8");
            is_gif && tail.ends_with(b";")
                || fs::read(path).is_ok_and(|file| thumbs::decode(&file, 64, resizer).is_ok())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageFormat::{Gif, Jpeg, Png, WebP};

    #[test]
    fn a_damaged_image_is_not_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image");
        let look = |file: &[u8]| {
            fs::write(&path, file).unwrap();
            is_whole(&path, &mut Resizer::new())
        };
        for format in [Jpeg, Png, WebP, Gif] {
            let mut file = io::Cursor::new(Vec::new());
            let image = image::RgbImage::from_fn(60, 60, |x, y| image::Rgb([x as u8, y as u8, 9]));
            image.write_to(&mut file, format).unwrap();
            let file = file.into_inner();
            assert!(look(&file), "{format:?}");
            assert!(!look(&file[..file.len() / 2]), "{format:?}");
            // The end is not necessary for a GIF.
            assert_eq!(look(&file[..file.len() - 1]), format == Gif, "{format:?}");
        }
        assert!(!look(b"") && !look(b"<html>"));
        assert!(!is_whole(&dir.path().join("none"), &mut Resizer::new()));
    }

    #[test]
    fn a_report_tells_what_a_repair_can_do() {
        let part = |done, total| Progress { done, total };
        let good = Report {
            images: part(3, 3),
            files: Some(part(2, 2)),
            words: Some(part(3, 3)),
            changed: 1,
            ..Report::default()
        };
        assert!(!good.has_gaps() && !good.is_behind());
        let files = Some(part(1, 2));
        assert!(
            Report {
                files,
                ..good.clone()
            }
            .has_gaps()
        );
        let words = Some(part(1, 3));
        let behind = Report { words, ..good };
        assert!(behind.is_behind() && !behind.has_gaps());
    }
}

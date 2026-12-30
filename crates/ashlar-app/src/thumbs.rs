//! The decoded images in memory. The least recently used ones go first.
//! An image that moves has its first frame here, and the frame of this moment.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ashlar_core::thumbs::Shape;
use ashlar_core::{Next, Pixels, ThumbJob, ThumbKey};
use gpui::{RenderImage, Window};
use image::{Frame, RgbaImage};

/// About 250 images at the largest size: 6 to 8 full screens.
const MAX_BYTES: usize = 256 << 20;
/// Each new image is a copy to the GPU on the UI thread. More than this in
/// one frame can make the frame late; the others wait for the next frame.
const UPLOADS_PER_FRAME: usize = 6;
/// The part of them for images that move. The others are for new images.
const MOVES_PER_FRAME: usize = 4;
/// A frame of an image can come this much too early. Then more images change
/// in the same frame of the screen, and the app draws less often.
const EARLY: Duration = Duration::from_millis(6);
/// The shortest time until the app looks again for a frame.
const SOON: Duration = Duration::from_millis(12);

/// The frame of an image that moves, in the grid or in an open block.
pub struct Playing {
    pub image: Arc<RenderImage>,
    pub until: Instant,
}

impl Playing {
    /// Puts the next frame in place of `old`, or gives the reason why not.
    pub fn next(old: Option<&Self>, next: Next, now: Instant) -> Result<Self, Pause> {
        let frame = match next {
            Next::Frame(frame) => frame,
            Next::Later => return Err(Pause::Until(now + SOON)),
            Next::Never => return Err(Pause::Always),
        };
        // After a break, the image goes on from now.
        let start = old.map(|old| old.until);
        let start = start.filter(|until| now < *until + frame.time);
        Ok(Self {
            image: render_image(frame.pixels).ok_or(Pause::Always)?,
            until: start.unwrap_or(now) + frame.time,
        })
    }

    pub fn is_over(&self, now: Instant) -> bool {
        self.until <= now + EARLY
    }
}

/// How long an image shows its old frame.
pub enum Pause {
    Until(Instant),
    /// It has only one frame.
    Always,
}

struct Entry {
    image: Arc<RenderImage>,
    /// The image before this one. It stays until the new one is on the GPU,
    /// so that the screen never shows a hole.
    old: Option<Arc<RenderImage>>,
    px: u32,
    bytes: usize,
    used: u64,
    uploaded: bool,
    shape: Shape,
    moves: bool,
    playing: Option<Playing>,
}

#[derive(Default)]
pub struct Thumbs {
    entries: HashMap<ThumbKey, Entry>,
    failed: HashSet<ThumbKey>,
    bytes: usize,
    frame: u64,
    uploads: usize,
    waiting: bool,
    /// The number of frames of moving images until now, for the measurements.
    pub played: usize,
    /// The size that the grid needs now.
    wanted: u32,
    /// Images that nothing draws after this frame.
    unused: Vec<Arc<RenderImage>>,
}

impl Thumbs {
    pub fn begin_frame(&mut self, window: &mut Window) {
        for image in self.unused.drain(..) {
            let _ = window.drop_image(image);
        }
        self.frame += 1;
        self.uploads = 0;
        self.waiting = false;
    }

    /// True when an image of this frame must wait for the next one. Then the
    /// caller must request that frame.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// The size for the next images.
    pub fn want(&mut self, px: u32) {
        self.wanted = px;
    }

    /// True when the app must load the image, or load it again in another
    /// size. A much larger image flickers in a small cell.
    pub fn needs(&self, key: ThumbKey) -> bool {
        let good = self.wanted..=self.wanted * 2;
        let entry = self.entries.get(&key);
        entry.is_none_or(|entry| !good.contains(&entry.px)) && !self.failed.contains(&key)
    }

    /// The image to draw in this frame.
    pub fn draw(&mut self, key: ThumbKey) -> Option<Arc<RenderImage>> {
        let entry = self.entries.get_mut(&key)?;
        entry.used = self.frame;
        if let Some(playing) = &entry.playing {
            return Some(playing.image.clone());
        }
        if !entry.uploaded {
            if self.uploads == UPLOADS_PER_FRAME {
                self.waiting = true;
                return entry.old.clone();
            }
            self.uploads += 1;
            entry.uploaded = true;
            self.unused.extend(entry.old.take());
        }
        Some(entry.image.clone())
    }

    /// The size of a GIF. Its file in the grid is the original one, and
    /// Are.na does not always know its size.
    pub fn moving_size(&self, key: ThumbKey) -> Option<(u32, u32)> {
        let shape = self.entries.get(&key)?.shape;
        shape.moves.then_some((shape.width, shape.height))
    }

    pub fn moves(&self, key: ThumbKey) -> bool {
        self.entries.get(&key).is_some_and(|entry| entry.moves)
    }

    pub fn is_playing(&self, key: ThumbKey) -> bool {
        let entry = self.entries.get(&key);
        entry.is_some_and(|entry| entry.playing.is_some())
    }

    /// Stops all images that are not in `jobs`. They show their first frame.
    pub fn stop_others(&mut self, jobs: &[ThumbJob]) {
        for (key, entry) in &mut self.entries {
            if entry.playing.is_some() && !jobs.iter().any(|job| job.key == *key) {
                let playing = entry.playing.take();
                self.unused.extend(playing.map(|playing| playing.image));
            }
        }
    }

    /// Puts the next frames in the images whose time is over. Gives the time
    /// of the next change.
    pub fn play(
        &mut self,
        jobs: &[ThumbJob],
        now: Instant,
        next: impl Fn(ThumbKey) -> Next,
    ) -> Option<Instant> {
        let until = |entry: &Entry| entry.playing.as_ref().map(|playing| playing.until);
        // The image that waits longest is first, so that each one gets a turn.
        let mut order: Vec<(Option<Instant>, ThumbKey)> = jobs
            .iter()
            .filter_map(|job| Some((until(self.entries.get(&job.key)?), job.key)))
            .collect();
        order.sort_by_key(|(until, _)| *until);
        order.dedup_by_key(|(_, key)| *key);
        let mut wake: Option<Instant> = None;
        let mut wait = |time: Instant| {
            let time = time.max(now + SOON);
            wake = Some(wake.map_or(time, |wake| wake.min(time)));
        };
        for (until, key) in order {
            let Some(entry) = self.entries.get_mut(&key) else {
                continue;
            };
            let old = entry.playing.as_ref();
            if let Some(until) = until
                && old.is_some_and(|old| !old.is_over(now))
            {
                wait(until);
                continue;
            }
            if self.uploads == MOVES_PER_FRAME {
                wait(now);
                break;
            }
            match Playing::next(old, next(key), now) {
                Ok(playing) => {
                    wait(playing.until);
                    self.uploads += 1;
                    self.played += 1;
                    let old = entry.playing.replace(playing);
                    self.unused.extend(old.map(|old| old.image));
                }
                Err(Pause::Until(time)) => wait(time),
                Err(Pause::Always) => entry.moves = false,
            }
        }
        wake
    }

    pub fn put(
        &mut self,
        key: ThumbKey,
        px: u32,
        pixels: Pixels,
        shape: Shape,
        window: &mut Window,
    ) {
        // After a zoom, the old size can arrive after the new one.
        let distance = |px: u32| px.abs_diff(self.wanted);
        let entry = self.entries.get(&key);
        if entry.is_some_and(|entry| distance(entry.px) < distance(px)) {
            return;
        }
        let bytes = pixels.bgra.len();
        let Some(image) = render_image(pixels) else {
            self.failed.insert(key);
            return;
        };
        let mut playing = None;
        let old = self.entries.remove(&key).and_then(|entry| {
            self.bytes -= entry.bytes;
            playing = entry.playing;
            if entry.uploaded {
                Some(entry.image)
            } else {
                entry.old
            }
        });
        let entry = Entry {
            image,
            old,
            px,
            bytes,
            used: self.frame,
            uploaded: false,
            shape,
            moves: shape.moves,
            playing,
        };
        self.bytes += bytes;
        self.entries.insert(key, entry);
        if self.bytes > MAX_BYTES {
            self.evict(MAX_BYTES / 4 * 3, window);
        }
    }

    pub fn fail(&mut self, key: ThumbKey) {
        self.failed.insert(key);
    }

    /// Forgets all images, for a sign-out.
    pub fn clear(&mut self, window: &mut Window) {
        for (_, entry) in std::mem::take(&mut self.entries) {
            self.release(entry, window);
        }
        self.failed.clear();
    }

    /// Tries the failed images again.
    pub fn retry(&mut self) {
        self.failed.clear();
    }

    /// Removes the images that are not `near` and not on the screen, for an
    /// app that rests. Gives the number of bytes.
    pub fn keep(&mut self, near: &HashSet<ThumbKey>, window: &mut Window) -> usize {
        let bytes = self.bytes;
        let frame = self.frame;
        let far = |key: &ThumbKey, entry: &mut Entry| entry.used < frame && !near.contains(key);
        let far: Vec<Entry> = self
            .entries
            .extract_if(|key, entry| far(key, entry))
            .map(|(_, entry)| entry)
            .collect();
        for entry in far {
            self.release(entry, window);
        }
        bytes - self.bytes
    }

    /// Removes the oldest images until `max` bytes stay. The images of the
    /// current frame stay in all cases.
    fn evict(&mut self, max: usize, window: &mut Window) {
        let mut old: Vec<(u64, ThumbKey)> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.used < self.frame)
            .map(|(key, entry)| (entry.used, *key))
            .collect();
        old.sort_unstable_by_key(|(used, _)| *used);
        for (_, key) in old {
            if self.bytes <= max {
                break;
            }
            if let Some(entry) = self.entries.remove(&key) {
                self.release(entry, window);
            }
        }
    }

    fn release(&mut self, entry: Entry, window: &mut Window) {
        self.bytes -= entry.bytes;
        let playing = entry.playing.map(|playing| playing.image);
        for image in [Some(entry.image), entry.old, playing]
            .into_iter()
            .flatten()
        {
            let _ = window.drop_image(image);
        }
    }
}

pub fn render_image(pixels: Pixels) -> Option<Arc<RenderImage>> {
    // gpui wants BGRA bytes in the RGBA type.
    let buffer = RgbaImage::from_raw(pixels.width, pixels.height, pixels.bgra)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

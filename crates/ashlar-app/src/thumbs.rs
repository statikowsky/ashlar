//! The decoded images in memory. The least recently used ones go first.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ashlar_core::{Pixels, ThumbKey};
use gpui::{RenderImage, Window};
use image::{Frame, RgbaImage};

/// About 250 images at the largest size: 6 to 8 full screens.
const MAX_BYTES: usize = 256 << 20;
/// Each new image is a copy to the GPU on the UI thread. More than this in
/// one frame can make the frame late; the others wait for the next frame.
const UPLOADS_PER_FRAME: usize = 6;

struct Entry {
    image: Arc<RenderImage>,
    px: u32,
    bytes: usize,
    used: u64,
    uploaded: bool,
}

#[derive(Default)]
pub struct Thumbs {
    entries: HashMap<ThumbKey, Entry>,
    failed: HashSet<ThumbKey>,
    bytes: usize,
    frame: u64,
    uploads: usize,
    waiting: bool,
}

impl Thumbs {
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        self.uploads = 0;
        self.waiting = false;
    }

    /// True when an image of this frame must wait for the next one. Then the
    /// caller must request that frame.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// True when the app must load the image, or load it again larger.
    pub fn needs(&self, key: ThumbKey, px: u32) -> bool {
        self.entries.get(&key).is_none_or(|entry| entry.px < px) && !self.failed.contains(&key)
    }

    /// The image to draw in this frame.
    pub fn draw(&mut self, key: ThumbKey) -> Option<Arc<RenderImage>> {
        let entry = self.entries.get_mut(&key)?;
        entry.used = self.frame;
        if !entry.uploaded {
            if self.uploads == UPLOADS_PER_FRAME {
                self.waiting = true;
                return None;
            }
            self.uploads += 1;
            entry.uploaded = true;
        }
        Some(entry.image.clone())
    }

    pub fn put(&mut self, key: ThumbKey, px: u32, pixels: Pixels, window: &mut Window) {
        // After a zoom, the old size can arrive after the new one.
        if self.entries.get(&key).is_some_and(|entry| entry.px > px) {
            return;
        }
        let bytes = pixels.bgra.len();
        // gpui wants BGRA bytes in the RGBA type.
        let Some(buffer) = RgbaImage::from_raw(pixels.width, pixels.height, pixels.bgra) else {
            self.failed.insert(key);
            return;
        };
        let entry = Entry {
            image: Arc::new(RenderImage::new(vec![Frame::new(buffer)])),
            px,
            bytes,
            used: self.frame,
            uploaded: false,
        };
        self.bytes += bytes;
        if let Some(old) = self.entries.insert(key, entry) {
            self.release(old, window);
        }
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
        let _ = window.drop_image(entry.image);
    }
}

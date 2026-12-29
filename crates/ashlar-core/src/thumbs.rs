//! The image pipeline: disk cache, download, decode, scale. Its result is
//! ready for the GPU, so the UI thread does no work on pixels.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use fast_image_resize::images::Image;
use fast_image_resize::{PixelType, ResizeOptions, Resizer};
use image::codecs::gif::GifDecoder;
use image::metadata::Orientation;
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, RgbaImage,
};

use crate::queue::Job;

/// The size of the disk cache after [`DiskCache::prune`].
pub const MAX_DISK_BYTES: u64 = 1 << 30;

/// Identifies an image file. The URL has the hash of the original image, so
/// a changed image has another key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ThumbKey(u64);

impl ThumbKey {
    /// FNV-1a: the key is a file name, so it must be the same in each version.
    pub fn new(url: &str) -> Self {
        Self(url.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        }))
    }
}

#[derive(Clone, Debug)]
pub struct ThumbJob {
    pub key: ThumbKey,
    pub url: Arc<str>,
    /// The image must fit in a square with this side, in pixels.
    pub px: u32,
}

impl Job for ThumbJob {
    type Key = (ThumbKey, u32);
    fn key(&self) -> Self::Key {
        (self.key, self.px)
    }
}

impl std::fmt::Display for ThumbKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

/// A decoded image: BGRA, 8 bits, straight alpha.
#[derive(Debug, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Decodes an image file and scales it down to fit in a `px` square.
pub fn decode(file: &[u8], px: u32, resizer: &mut Resizer) -> io::Result<Pixels> {
    let image = image::load_from_memory(file).map_err(io::Error::other)?;
    fit(image.into_rgba8(), px, resizer)
}

/// What the first bytes of an image file tell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    /// The image can have more than one frame.
    pub moves: bool,
}

pub fn shape(file: &[u8]) -> Option<Shape> {
    let reader = ImageReader::new(Cursor::new(file));
    let reader = reader.with_guessed_format().ok()?;
    let moves = reader.format() == Some(ImageFormat::Gif);
    let (width, height) = reader.into_dimensions().ok()?;
    Some(Shape {
        width,
        height,
        moves,
    })
}

/// An original image: its size in pixels, and its pictures.
#[derive(Debug, PartialEq)]
pub struct Decoded {
    pub size: (u32, u32),
    pub frames: Vec<Still>,
}

/// One picture of an image that moves, or the only one of another image.
#[derive(Debug, PartialEq)]
pub struct Still {
    pub pixels: Pixels,
    /// How long it shows.
    pub time: Duration,
}

/// The memory for all pictures of one image that moves.
const MAX_MOVING: usize = 128 << 20;
/// Browsers show a picture without a good time for this time.
const USUAL_TIME: Duration = Duration::from_millis(100);

/// As [`decode`], for the file of a user: a photo can lie on its side, and a
/// GIF can move.
pub fn decode_original(file: &[u8], px: u32, resizer: &mut Resizer) -> io::Result<Decoded> {
    if let Some(shape) = shape(file).filter(|shape| shape.moves) {
        let size = (shape.width, shape.height);
        // A long GIF is smaller on the screen, and a very long one is still.
        for px in [px, px / 2, px / 4] {
            match moving(file, px.max(1), resizer)? {
                Some(frames) if frames.len() > 1 => return Ok(Decoded { size, frames }),
                Some(_) => break,
                None => {}
            }
        }
    }
    let reader = ImageReader::new(Cursor::new(file)).with_guessed_format()?;
    let mut decoder = reader.into_decoder().map_err(io::Error::other)?;
    let turn = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(io::Error::other)?;
    image.apply_orientation(turn);
    Ok(Decoded {
        size: (image.width(), image.height()),
        frames: vec![Still {
            pixels: fit(image.into_rgba8(), px, resizer)?,
            time: Duration::ZERO,
        }],
    })
}

/// The pictures of a GIF, or nothing when they need too much memory.
fn moving(file: &[u8], px: u32, resizer: &mut Resizer) -> io::Result<Option<Vec<Still>>> {
    let decoder = GifDecoder::new(Cursor::new(file)).map_err(io::Error::other)?;
    let (mut frames, mut bytes) = (Vec::new(), 0);
    for frame in decoder.into_frames() {
        // A damaged end: the pictures before it are good.
        let Ok(frame) = frame else { break };
        let still = still(frame, px, resizer)?;
        bytes += still.pixels.bgra.len();
        if bytes > MAX_MOVING {
            return Ok(None);
        }
        frames.push(still);
    }
    Ok(Some(frames))
}

pub(crate) fn still(frame: Frame, px: u32, resizer: &mut Resizer) -> io::Result<Still> {
    let time = Duration::from(frame.delay());
    Ok(Still {
        pixels: fit(frame.into_buffer(), px, resizer)?,
        time: if time > Duration::from_millis(10) {
            time
        } else {
            USUAL_TIME
        },
    })
}

fn fit(image: RgbaImage, px: u32, resizer: &mut Resizer) -> io::Result<Pixels> {
    let (width, height) = image.dimensions();
    let scale = f64::from(px) / f64::from(width.max(height).max(1));
    let (width, height, mut bgra) = if scale < 1.0 {
        let side = |length: u32| ((f64::from(length) * scale).round() as u32).max(1);
        let (to_width, to_height) = (side(width), side(height));
        let from = Image::from_vec_u8(width, height, image.into_raw(), PixelType::U8x4)
            .map_err(io::Error::other)?;
        let mut to = Image::new(to_width, to_height, PixelType::U8x4);
        resizer
            .resize(&from, &mut to, &ResizeOptions::new())
            .map_err(io::Error::other)?;
        (to_width, to_height, to.into_vec())
    } else {
        (width, height, image.into_raw())
    };
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(Pixels {
        width,
        height,
        bgra,
    })
}

/// The downloaded image files, as they came from the server.
pub struct DiskCache {
    dir: PathBuf,
}

impl DiskCache {
    pub fn new(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        // 256 folders, so that no folder becomes very large.
        for shard in 0..=255u8 {
            fs::create_dir_all(dir.join(format!("{shard:02x}")))?;
        }
        Ok(Self { dir })
    }

    fn path(&self, key: ThumbKey) -> PathBuf {
        let name = key.to_string();
        self.dir.join(&name[..2]).join(name)
    }

    pub fn has(&self, key: ThumbKey) -> bool {
        self.path(key).exists()
    }

    pub fn read(&self, key: ThumbKey) -> Option<Vec<u8>> {
        fs::read(self.path(key)).ok()
    }

    /// Writes to a second file first: a crash leaves no half image. The sync
    /// and the grid can write the same image at the same time, so each write
    /// has its own second file.
    pub fn write(&self, key: ThumbKey, file: &[u8]) -> io::Result<()> {
        let path = self.path(key);
        static WRITES: AtomicU64 = AtomicU64::new(0);
        let number = WRITES.fetch_add(1, Ordering::Relaxed);
        let part = path.with_extension(format!("{number}.part"));
        fs::write(&part, file)?;
        fs::rename(part, path)
    }

    pub fn remove(&self, key: ThumbKey) {
        let _ = fs::remove_file(self.path(key));
    }

    /// Deletes all images, for a sign-out.
    pub fn wipe(&self) -> io::Result<()> {
        self.prune(0, &HashSet::new())
    }

    fn files(&self) -> io::Result<Vec<(SystemTime, u64, PathBuf)>> {
        let mut files = Vec::new();
        for shard in fs::read_dir(&self.dir)? {
            files.extend(shard_files(&shard?.path())?);
        }
        Ok(files)
    }

    /// The size of all files, in bytes.
    pub fn size(&self) -> io::Result<u64> {
        Ok(self.files()?.iter().map(|(_, size, _)| size).sum())
    }

    /// Deletes the oldest files until at most `max` bytes are left. The files
    /// in `keep` do not count, and stay.
    pub fn prune(&self, max: u64, keep: &HashSet<ThumbKey>) -> io::Result<()> {
        let key = |path: &Path| u64::from_str_radix(path.file_name()?.to_str()?, 16).ok();
        let mut files = self.files()?;
        files.retain(|(_, _, path)| !key(path).is_some_and(|key| keep.contains(&ThumbKey(key))));
        let mut size: u64 = files.iter().map(|(_, size, _)| size).sum();
        if size <= max {
            return Ok(());
        }
        files.sort_unstable();
        let mut result = Ok(());
        for (_, bytes, path) in files {
            if size <= max {
                break;
            }
            // One file that stays must not stop the others.
            match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => result = Err(error),
                _ => size = size.saturating_sub(bytes),
            }
        }
        result
    }
}

fn shard_files(dir: &Path) -> io::Result<Vec<(SystemTime, u64, PathBuf)>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    // A file can disappear at any time: a write renames its second file.
    Ok(fs::read_dir(dir)?
        .flatten()
        .filter_map(|file| {
            let data = file.metadata().ok()?;
            Some((data.modified().ok()?, data.len(), file.path()))
        })
        .collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::Delay;
    use image::codecs::gif::GifEncoder;

    /// A GIF of 40 × 20 pixels with a frame for each delay, in milliseconds.
    pub(crate) fn gif(delays: &[u32]) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = GifEncoder::new(&mut file);
        for (index, &delay) in delays.iter().enumerate() {
            let color = image::Rgba([index as u8 * 80, 0, 0, 255]);
            let picture = RgbaImage::from_pixel(40, 20, color);
            let delay = Delay::from_numer_denom_ms(delay, 1);
            encoder
                .encode_frame(Frame::from_parts(picture, 0, 0, delay))
                .unwrap();
        }
        drop(encoder);
        file
    }

    fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        let mut file = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(width, height, image::Rgba(color))
            .write_to(&mut file, image::ImageFormat::Png)
            .unwrap();
        file.into_inner()
    }

    #[test]
    fn a_large_image_is_scaled_and_has_bgra_pixels() {
        let pixels = decode(&png(800, 400, [10, 20, 30, 255]), 256, &mut Resizer::new()).unwrap();
        assert_eq!((pixels.width, pixels.height), (256, 128));
        assert_eq!(pixels.bgra.len(), 256 * 128 * 4);
        assert_eq!(pixels.bgra[..4], [30, 20, 10, 255]);
    }

    #[test]
    fn a_small_image_keeps_its_size() {
        let pixels = decode(&png(3, 5, [1, 2, 3, 4]), 256, &mut Resizer::new()).unwrap();
        assert_eq!((pixels.width, pixels.height), (3, 5));
        assert_eq!(pixels.bgra[..4], [3, 2, 1, 4]);
        assert!(decode(b"no image", 256, &mut Resizer::new()).is_err());
    }

    #[test]
    fn a_gif_has_all_its_pictures() {
        let decode = |file: &[u8], px| decode_original(file, px, &mut Resizer::new()).unwrap();
        let Decoded { size, frames } = decode(&gif(&[50, 0, 200]), 20);
        assert_eq!(size, (40, 20));
        let times: Vec<_> = frames.iter().map(|frame| frame.time.as_millis()).collect();
        assert_eq!(times, [50, 100, 200]);
        assert!(frames.iter().all(|frame| frame.pixels.width == 20));
        assert_ne!(frames[0].pixels, frames[2].pixels);
        assert_eq!(decode(&gif(&[50]), 20).frames.len(), 1);
        assert!(shape(&gif(&[50])).unwrap().moves);
        assert_eq!(
            shape(&png(3, 5, [0; 4])),
            Some(Shape {
                width: 3,
                height: 5,
                moves: false
            })
        );
    }

    #[test]
    fn a_photo_on_its_side_stands_up() {
        let mut file = Cursor::new(Vec::new());
        image::RgbImage::new(30, 10)
            .write_to(&mut file, ImageFormat::Jpeg)
            .unwrap();
        let file = file.into_inner();
        // The mark "turn by 90°", as a camera writes it.
        let mark = b"\xFF\xE1\x00\x22Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        let photo = [&file[..2], mark, &file[2..]].concat();
        let size = |file: &[u8]| {
            let image = decode_original(file, 100, &mut Resizer::new()).unwrap();
            let pixels = &image.frames[0].pixels;
            assert_eq!(image.size, (pixels.width, pixels.height));
            image.size
        };
        assert_eq!(size(&file), (30, 10));
        assert_eq!(size(&photo), (10, 30));
    }

    #[test]
    fn a_very_long_image_has_at_least_one_pixel() {
        let pixels = decode(&png(3000, 1, [0; 4]), 128, &mut Resizer::new()).unwrap();
        assert_eq!((pixels.width, pixels.height), (128, 1));
    }

    #[test]
    fn prune_deletes_the_oldest_files_first() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(dir.path()).unwrap();
        let keys: Vec<_> = ["a", "b", "c"].map(ThumbKey::new).to_vec();
        for (age, key) in keys.iter().enumerate() {
            cache.write(*key, &[0; 100]).unwrap();
            let time = SystemTime::now() - Duration::from_secs(1000 * (3 - age as u64));
            fs::File::options()
                .write(true)
                .open(cache.path(*key))
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
        let none = HashSet::new();
        assert_eq!(cache.size().unwrap(), 300);
        cache.prune(300, &none).unwrap();
        assert!(cache.read(keys[0]).is_some());
        // The offline copy keeps the oldest one.
        cache.prune(200, &HashSet::from([keys[0]])).unwrap();
        assert!(keys.iter().all(|&key| cache.has(key)));
        cache.prune(250, &none).unwrap();
        assert!(cache.read(keys[0]).is_none());
        assert!(cache.read(keys[1]).is_some() && cache.read(keys[2]).is_some());
        cache.wipe().unwrap();
        assert!(cache.read(keys[1]).is_none() && cache.read(keys[2]).is_none());
    }

    #[test]
    fn the_key_is_stable() {
        assert_eq!(ThumbKey::new("a"), ThumbKey(0xaf63_dc4c_8601_ec8c));
    }
}

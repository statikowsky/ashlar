//! `--measure`: the start time and the frame times of a fast scroll, on a
//! made-up channel. `--shot`: a picture of the window. Both run in a ghost
//! window, so they do not disturb the user.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use ashlar_core::thumbs::DiskCache;
use ashlar_core::{
    Account, ChannelInfo, ChannelState, Item, Kind, PER_PAGE, Thumb, ThumbKey, Visibility,
};
use gpui::{App, Entity, Window};

use crate::browser::Browser;

const ITEMS: usize = 3000;
/// Different pictures; the items share their contents, not their files.
const PICTURES: usize = 32;
/// Points in one second: about four screens.
const SPEED: f32 = 3000.0;
const SCROLL_TIME: Duration = Duration::from_secs(6);
const FILL_LIMIT: Duration = Duration::from_secs(20);

/// A channel of images, with its image files in the cache `dir`.
pub fn channel(dir: &Path) -> std::io::Result<ChannelState> {
    let disk = DiskCache::new(dir.join("images"))?;
    let url = |index: usize| format!("ashlar-measure-{index}");
    if disk.read(ThumbKey::new(&url(ITEMS - 1))).is_none() {
        let pictures: Vec<Vec<u8>> = (0..PICTURES).map(picture).collect();
        for index in 0..ITEMS {
            disk.write(ThumbKey::new(&url(index)), &pictures[index % PICTURES])?;
        }
    }
    let items: Vec<Item> = (0..ITEMS)
        .map(|index| Item {
            id: index as u64,
            kind: if index % 6 == 5 {
                Kind::Text
            } else {
                Kind::Image
            },
            title: Some(format!("Block number {index}").into()),
            text: (index % 6 == 5).then(|| "Dressed stone, laid in courses. ".repeat(12).into()),
            thumb: (index % 6 != 5).then(|| Thumb {
                url: url(index).into(),
                tint: Some(0x88_8888),
                aspect: 4.0 / 3.0,
            }),
            slug: None,
            owner: None,
            count: 0,
            visibility: Visibility::Public,
            updated: None,
        })
        .collect();
    let mut channel = ChannelState::default();
    let text = |text: &str| text.into();
    let info = ChannelInfo {
        id: 0,
        slug: text("measure"),
        title: text("Measure"),
        owner: text("Ashlar"),
        total: ITEMS,
    };
    channel.put_info(info, true);
    for (page, items) in items.chunks(PER_PAGE).enumerate() {
        channel.put_page(page as u32 + 1, items.to_vec(), ITEMS, true);
    }
    Ok(channel)
}

/// A user with 300 channels, for the sidebar.
pub fn account() -> (Account, Vec<Item>) {
    let kinds = [Visibility::Public, Visibility::Closed, Visibility::Private];
    let channel = |index: usize| Item {
        id: index as u64,
        kind: Kind::Channel,
        title: Some(format!("Channel number {index}").into()),
        text: None,
        thumb: None,
        slug: Some(format!("channel-{index}").into()),
        owner: None,
        count: index as u32,
        visibility: kinds[index % 3],
        updated: None,
    };
    let account = Account {
        id: 0,
        name: "Measure".into(),
    };
    (account, (0..300).map(channel).collect())
}

/// An 800 × 600 JPEG with the detail of a photo.
fn picture(seed: usize) -> Vec<u8> {
    let wave = |x: u32, y: u32, k: usize| {
        let phase = (seed * k) as f32;
        let value = (x as f32 / (9.0 + k as f32) + phase).sin() * (y as f32 / 13.0 + phase).cos();
        (value * 100.0 + 128.0) as u8
    };
    let image = image::RgbImage::from_fn(800, 600, |x, y| {
        image::Rgb([wave(x, y, 1), wave(x, y, 2), wave(x, y, 5)])
    });
    let mut file = std::io::Cursor::new(Vec::new());
    let _ = image.write_to(&mut file, image::ImageFormat::Jpeg);
    file.into_inner()
}

struct Run {
    browser: Entity<Browser>,
    start: Instant,
    first_frame: Duration,
    filled: Option<Instant>,
    last: Instant,
    frames: Vec<f32>,
    /// The frames that drew a cell without its image: number and time.
    late: Vec<(usize, usize)>,
}

/// Measures, prints one line, and quits.
pub fn run(browser: Entity<Browser>, start: Instant, window: &mut Window, _: &mut App) {
    window.on_next_frame(move |window, _| {
        let now = Instant::now();
        let run = Run {
            browser,
            start,
            first_frame: now - start,
            filled: None,
            last: now,
            frames: Vec::new(),
            late: Vec::new(),
        };
        step(Rc::new(RefCell::new(run)), window);
    });
}

fn step(run: Rc<RefCell<Run>>, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        let browser = run.borrow().browser.clone();
        let done = run.borrow_mut().frame(cx);
        if done {
            run.borrow().print();
            cx.quit();
        } else {
            // Like a real scroll: only this view changes.
            browser.update(cx, |_, cx| cx.notify());
            step(run, window);
        }
    });
}

impl Run {
    /// One frame. Gives true at the end.
    fn frame(&mut self, cx: &mut App) -> bool {
        let now = Instant::now();
        let time = now - std::mem::replace(&mut self.last, now);
        let missing = self.browser.read(cx).missing;
        let Some(filled) = self.filled else {
            if missing == 0 || now - self.start > FILL_LIMIT {
                self.filled = Some(now);
            }
            return false;
        };
        self.frames.push(time.as_secs_f32() * 1000.0);
        if missing > 0 {
            self.late.push((self.frames.len(), missing));
        }
        self.browser.update(cx, |browser, _| {
            browser.set_scroll_top(browser.scroll_top() + SPEED * time.as_secs_f32());
        });
        now - filled > SCROLL_TIME
    }

    fn print(&self) {
        let mut frames = self.frames.clone();
        frames.sort_by(f32::total_cmp);
        let at = |part: f32| frames[((frames.len() - 1) as f32 * part) as usize];
        let filled = self
            .filled
            .map_or(0, |time| (time - self.start).as_millis());
        println!(
            "first frame {} ms, all images {filled} ms | scroll: {} frames, p50 {:.1} ms, p95 {:.1} ms, p99 {:.1} ms, max {:.1} ms, frames with a missing image: {} (first {:?}, last {:?})",
            self.first_frame.as_millis(),
            frames.len(),
            at(0.5),
            at(0.95),
            at(0.99),
            at(1.0),
            self.late.len(),
            self.late.first(),
            self.late.last(),
        );
    }
}

/// Saves a picture of the window when all its images are there, and quits.
pub fn shoot(browser: Entity<Browser>, path: PathBuf, start: Instant, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        let view = browser.read(cx);
        let ready = view.is_filled() || start.elapsed() > FILL_LIMIT;
        if ready {
            if let Err(error) = save(window, &path) {
                eprintln!("ashlar: no picture: {error}");
            }
            cx.quit();
        } else {
            shoot(browser, path, start, window);
        }
    });
    window.refresh();
}

#[cfg(feature = "shots")]
fn save(window: &Window, path: &Path) -> Result<(), String> {
    let image = window
        .render_to_image()
        .map_err(|error| error.to_string())?;
    image.save(path).map_err(|error| error.to_string())
}

#[cfg(not(feature = "shots"))]
fn save(_: &Window, _: &Path) -> Result<(), String> {
    Err("build with --features shots".into())
}

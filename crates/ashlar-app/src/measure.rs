//! `--measure`: the start time, and the frame times of a fast scroll, of a
//! zoom, of the block view and of moving images, on made-up channels.
//! `--shot`: a picture of the window. Both run in a ghost window, so they do
//! not disturb the user.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use ashlar_core::store::{CachedPage, Store};
use ashlar_core::thumbs::DiskCache;
use ashlar_core::{
    Account, ChannelInfo, ChannelState, Item, Kind, PER_PAGE, Thumb, ThumbKey, Visibility,
};
use gpui::{
    Action, App, ClipboardItem, Entity, ExternalPaths, FileDropEvent, InputEvent as _, Keystroke,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point,
    ScrollDelta, ScrollEvent, TouchPhase, Window, point, px,
};

use crate::browser::{Browser, MoreLikeThis};
use crate::zoom::At;

const ITEMS: usize = 3000;
/// Different pictures; the items share their contents, not their files.
const PICTURES: usize = 32;
/// Points in one second: about four screens.
const SPEED: f32 = 3000.0;
const SCROLL_TIME: Duration = Duration::from_secs(6);
/// Two fingers go to the smallest blocks, to the largest ones, and back. Then
/// the keys do the same.
const PINCH_TIME: f32 = 4.0;
const KEYS: [isize; 12] = [-1, -1, -1, -1, 1, 1, 1, 1, 1, 1, -1, -1];
const KEY_TIME: f32 = 0.25;
/// Open a block, go through the next ones, and go back to the grid.
const BLOCKS: usize = 14;
const BLOCK_TIME: f32 = 0.3;
/// The original images of the first blocks.
const ORIGINALS: usize = 8;
/// A channel where each image moves: first at rest, then in a slow scroll.
const MOVING: usize = 120;
/// Different images, each one with 24 frames.
const REELS: usize = 12;
const REST_TIME: f32 = 3.0;
const MOVING_TIME: f32 = 6.0;
const FILL_LIMIT: Duration = Duration::from_secs(20);

/// A channel of images, with its image files in the cache `dir`.
pub fn channel(dir: &Path) -> std::io::Result<ChannelState> {
    let disk = DiskCache::new(dir.join("images"))?;
    let url = |index: usize| format!("ashlar-measure-{index}");
    if disk.read(ThumbKey::new(&url(ITEMS - 1))).is_none() {
        let pictures = (0..PICTURES).map(|seed| picture(seed, 800, 600));
        let pictures: Vec<Vec<u8>> = pictures.collect();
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
            author: None,
            news: None,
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
        ..ChannelInfo::default()
    };
    channel.put_info(info, true);
    originals(dir, &disk, &items).map_err(std::io::Error::other)?;
    for (page, items) in items.chunks(PER_PAGE).enumerate() {
        channel.put_page(page as u32 + 1, items.to_vec(), ITEMS, true);
    }
    Ok(channel)
}

/// A channel where each image moves.
fn moving_channel(dir: &Path) -> std::io::Result<ChannelState> {
    let disk = DiskCache::new(dir.join("images"))?;
    let url = |index: usize| format!("ashlar-moving-{index}");
    if !disk.has(ThumbKey::new(&url(MOVING - 1))) {
        let reels: Vec<_> = (0..REELS)
            .map(|seed| moving(seed, (480, 360), 24))
            .collect();
        for index in 0..MOVING {
            disk.write(ThumbKey::new(&url(index)), &reels[index % REELS])?;
        }
    }
    let item = |index: usize| Item {
        id: index as u64,
        kind: Kind::Image,
        title: None,
        text: None,
        thumb: Some(Thumb {
            url: url(index).into(),
            tint: None,
            aspect: 4.0 / 3.0,
        }),
        slug: None,
        owner: None,
        count: 0,
        visibility: Visibility::Public,
        updated: None,
        author: None,
        news: None,
    };
    let mut channel = ChannelState::default();
    let items: Vec<Item> = (0..MOVING).map(item).collect();
    for (page, items) in items.chunks(PER_PAGE).enumerate() {
        channel.put_page(page as u32 + 1, items.to_vec(), MOVING, true);
    }
    Ok(channel)
}

/// A GIF with 50 ms for each frame.
pub fn moving(seed: usize, (width, height): (u32, u32), frames: usize) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = image::codecs::gif::GifEncoder::new_with_speed(&mut file, 30);
    for frame in 0..frames {
        let picture = image::RgbaImage::from_fn(width, height, |x, y| {
            let wave = ((x + 9 * frame as u32) as f32 / 23.0 + seed as f32).sin();
            let value = (wave * (y as f32 / 31.0).cos() * 100.0 + 128.0) as u8;
            image::Rgba([value, (seed * 20) as u8, 255 - value, 255])
        });
        let time = image::Delay::from_numer_denom_ms(50, 1);
        let _ = encoder.encode_frame(image::Frame::from_parts(picture, 0, 0, time));
    }
    drop(encoder);
    file
}

/// The full data of the first page, with images of 3000 × 2000 pixels.
fn originals(dir: &Path, disk: &DiskCache, items: &[Item]) -> Result<(), String> {
    let url = |index: usize| format!("http://127.0.0.1:1/{}.jpg", index % ORIGINALS);
    if !disk.has(ThumbKey::new(&url(ORIGINALS - 1))) {
        for index in 0..ORIGINALS {
            let file = picture(index, 3000, 2000);
            disk.write(ThumbKey::new(&url(index)), &file)
                .map_err(|error| error.to_string())?;
        }
    }
    let blocks = items.iter().take(PER_PAGE).enumerate();
    let blocks = blocks.map(|(index, item)| match &item.text {
        Some(text) => format!(
            r#"{{"id":{index},"type":"Text","content":{{"markdown":"{}"}}}}"#,
            text.repeat(8)
        ),
        None => format!(
            r#"{{"id":{index},"type":"Image","image":{{"src":"{}","width":3000,"height":2000}}}}"#,
            url(index)
        ),
    });
    let blocks: Vec<String> = blocks.collect();
    let json = format!(
        r#"{{"data":[{}],"meta":{{"total_count":{ITEMS}}}}}"#,
        blocks.join(",")
    );
    let page = CachedPage {
        etag: None,
        items: items[..PER_PAGE].to_vec(),
        total: ITEMS,
    };
    Store::open(&dir.join("cache.db"))
        .and_then(|store| store.save_page(0, "measure", 1, &page, json.as_bytes()))
        .map_err(|error| error.to_string())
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
        author: None,
        news: None,
    };
    let account = Account {
        id: 0,
        name: "Measure".into(),
    };
    (account, (0..300).map(channel).collect())
}

/// A JPEG with the detail of a photo.
fn picture(seed: usize, width: u32, height: u32) -> Vec<u8> {
    let wave = |x: u32, y: u32, k: usize| {
        let phase = (seed * k) as f32;
        let value = (x as f32 / (9.0 + k as f32) + phase).sin() * (y as f32 / 13.0 + phase).cos();
        (value * 100.0 + 128.0) as u8
    };
    let image = image::RgbImage::from_fn(width, height, |x, y| {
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
    zoom_frames: Vec<f32>,
    zoom_late: Vec<(usize, usize)>,
    /// The number of keys until now.
    keys: usize,
    /// The start of the block view.
    blocks: Option<Instant>,
    block_frames: Vec<f32>,
    /// The number of the blocks until now, and since when the last one waits
    /// for its original image.
    opened: usize,
    waits: Option<Instant>,
    sharp: Vec<f32>,
    /// The start of the moving images, and the number of their frames.
    moving: Option<Instant>,
    moving_frames: Vec<f32>,
    played: Option<usize>,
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
            zoom_frames: Vec::new(),
            zoom_late: Vec::new(),
            keys: 0,
            blocks: None,
            block_frames: Vec::new(),
            opened: 0,
            waits: None,
            sharp: Vec::new(),
            moving: None,
            moving_frames: Vec::new(),
            played: None,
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
        if now - filled > SCROLL_TIME {
            let zoom = (now - filled - SCROLL_TIME).as_secs_f32();
            let time = time.as_secs_f32();
            if let Some(start) = self.moving {
                return self.moving_frame((now - start).as_secs_f32(), time, cx);
            }
            if let Some(start) = self.blocks {
                if self.block_frame((now - start).as_secs_f32(), time, now, cx) {
                    self.show_moving(cx);
                }
                return false;
            }
            if self.zoom_frame(zoom, time, missing, cx) {
                self.blocks = Some(now);
            }
            return false;
        }
        self.frames.push(time.as_secs_f32() * 1000.0);
        if missing > 0 {
            self.late.push((self.frames.len(), missing));
        }
        self.browser.update(cx, |browser, _| {
            browser.set_scroll_top(browser.scroll_top() + SPEED * time.as_secs_f32());
        });
        false
    }

    fn zoom_frame(&mut self, at: f32, time: f32, missing: usize, cx: &mut App) -> bool {
        self.zoom_frames.push(time * 1000.0);
        if missing > 0 {
            self.zoom_late.push((self.zoom_frames.len(), missing));
        }
        let key = ((at - PINCH_TIME) / KEY_TIME) as usize;
        self.browser.update(cx, |browser, cx| {
            if at < PINCH_TIME {
                let speed = if (1.0..3.0).contains(&at) { 0.8 } else { -0.8 };
                let phase = if at + time * 2.0 < PINCH_TIME {
                    TouchPhase::Moved
                } else {
                    TouchPhase::Ended
                };
                let event = PinchEvent {
                    delta: speed * time,
                    phase,
                    ..Default::default()
                };
                browser.pinch(&event, At::Point(500.0, 400.0), cx);
            } else if self.keys <= key && key < KEYS.len() {
                browser.zoom_step(KEYS[key], cx);
                self.keys = key + 1;
            }
        });
        key > KEYS.len()
    }

    fn block_frame(&mut self, at: f32, time: f32, now: Instant, cx: &mut App) -> bool {
        self.block_frames.push(time * 1000.0);
        if self.browser.read(cx).block_is_filled(cx)
            && let Some(start) = self.waits.take()
        {
            self.sharp.push((now - start).as_secs_f32() * 1000.0);
        }
        let step = (at / BLOCK_TIME) as usize;
        if self.opened <= step && step <= BLOCKS {
            self.browser.update(cx, |browser, cx| match step {
                0 => browser.open_block(0, cx),
                BLOCKS => browser.close_block(cx),
                _ => browser.step_block(1, cx),
            });
            self.waits = (step < BLOCKS).then_some(now);
            self.opened = step + 1;
        }
        step > BLOCKS
    }

    fn show_moving(&mut self, cx: &mut App) {
        match moving_channel(&crate::data_dir(true)) {
            Ok(channel) => self.browser.update(cx, |browser, cx| {
                let (account, channels) = account();
                browser.show_local(channel, account, channels, cx);
                browser.set_plays(true, cx);
                browser.set_scroll_top(0.0);
            }),
            Err(error) => eprintln!("ashlar: no moving images to measure: {error}"),
        }
        self.last = Instant::now();
        self.moving = Some(self.last);
    }

    fn moving_frame(&mut self, at: f32, time: f32, cx: &mut App) -> bool {
        // The first images load.
        if at < 1.0 {
            return false;
        }
        self.moving_frames.push(time * 1000.0);
        self.browser.update(cx, |browser, _| {
            if at < 1.0 + REST_TIME {
                return;
            }
            self.played.get_or_insert(browser.played());
            browser.set_scroll_top(browser.scroll_top() + SPEED / 6.0 * time);
        });
        at > MOVING_TIME
    }

    fn print(&self) {
        let filled = self
            .filled
            .map_or(0, |time| (time - self.start).as_millis());
        println!(
            "first frame {} ms, all images {filled} ms",
            self.first_frame.as_millis()
        );
        print("scroll", &self.frames, &self.late);
        print("zoom", &self.zoom_frames, &self.zoom_late);
        print("block view", &self.block_frames, &[]);
        print("moving images", &self.moving_frames, &[]);
        let played = self.played.unwrap_or_default() as f32 / (1.0 + REST_TIME);
        println!("moving images: {played:.0} new frames in one second");
        let sharp: Vec<_> = self.sharp.iter().map(|time| time.round()).collect();
        println!("original image after {sharp:?} ms");
    }
}

fn print(name: &str, frames: &[f32], late: &[(usize, usize)]) {
    let mut frames = frames.to_vec();
    frames.sort_by(f32::total_cmp);
    let at = |part: f32| frames[((frames.len() - 1) as f32 * part) as usize];
    println!(
        "{name}: {} frames, p50 {:.1} ms, p95 {:.1} ms, p99 {:.1} ms, max {:.1} ms, \
         frames with a missing image: {} (first {:?}, last {:?})",
        frames.len(),
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0),
        late.len(),
        late.first(),
        late.last(),
    );
}

/// The time between two steps: the engine and the server answer in it.
const STEP: Duration = Duration::from_millis(400);

/// What happens before a picture.
pub enum Step {
    Action(Box<dyn Action>),
    Click(Point<Pixels>, MouseButton),
    /// A key, with the mouse at this place: the real mouse can move in between.
    Press(Keystroke, Option<Point<Pixels>>),
    /// The mouse stays there until the note of a button shows.
    Hover(Point<Pixels>),
    /// The wheel moves the content up by this much.
    Scroll(Point<Pixels>, Pixels),
    /// A text or an image file, without the clipboard: the user needs that.
    Paste(ClipboardItem),
    /// Moves a block with the mouse, from one place to another one. With
    /// `true`, it lets the block go there.
    Carry(Point<Pixels>, Point<Pixels>, bool),
    /// Files over the grid.
    Hold(ExternalPaths),
    Drop(ExternalPaths),
}

impl Step {
    /// Gives the time until the window shows the result.
    fn run(self, browser: &Entity<Browser>, window: &mut Window, cx: &mut App) -> Duration {
        let (position, button) = match self {
            Self::Action(action) => {
                window.dispatch_action(action, cx);
                return Duration::ZERO;
            }
            Self::Paste(item) => {
                browser.update(cx, |browser, cx| {
                    browser.take_clipboard(Some(item), window, cx)
                });
                return STEP;
            }
            Self::Hold(paths) => {
                let position = window.viewport_size().center();
                let event = FileDropEvent::Entered { position, paths };
                window.dispatch_event(event.to_platform_input(), cx);
                return STEP;
            }
            // The end of a real drop takes the focus.
            Self::Drop(paths) => {
                browser.update(cx, |browser, cx| browser.drop_files(&paths, cx));
                return STEP;
            }
            Self::Carry(from, to, ends) => {
                let mouse = |position, pressed_button| MouseMoveEvent {
                    position,
                    pressed_button,
                    ..Default::default()
                };
                let button = MouseButton::Left;
                window.dispatch_event(mouse(from, None).to_platform_input(), cx);
                let event = MouseDownEvent {
                    button,
                    position: from,
                    click_count: 1,
                    ..Default::default()
                };
                window.dispatch_event(event.to_platform_input(), cx);
                let beside = from + gpui::point(gpui::px(9.0), gpui::px(0.0));
                for position in [beside, to, to] {
                    window.dispatch_event(mouse(position, Some(button)).to_platform_input(), cx);
                }
                if ends {
                    let event = MouseUpEvent {
                        button,
                        position: to,
                        click_count: 1,
                        ..Default::default()
                    };
                    window.dispatch_event(event.to_platform_input(), cx);
                }
                return STEP;
            }
            Self::Press(key, at) => {
                if let Some(position) = at {
                    let event = MouseMoveEvent {
                        position,
                        ..Default::default()
                    };
                    window.dispatch_event(event.to_platform_input(), cx);
                }
                window.dispatch_keystroke(key, cx);
                return STEP;
            }
            Self::Scroll(position, by) => {
                let event = ScrollEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(0.0), -by)),
                    ..Default::default()
                };
                window.dispatch_event(event.to_platform_input(), cx);
                return STEP;
            }
            Self::Click(at, button) => (at, Some(button)),
            Self::Hover(at) => (at, None),
        };
        let event = MouseMoveEvent {
            position,
            ..Default::default()
        };
        window.dispatch_event(event.to_platform_input(), cx);
        let Some(button) = button else {
            return Duration::from_secs(1);
        };
        let event = MouseDownEvent {
            button,
            position,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(event.to_platform_input(), cx);
        let event = MouseUpEvent {
            button,
            position,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(event.to_platform_input(), cx);
        Duration::ZERO
    }
}

/// Saves a picture of the window when all its images are there, and quits.
/// Before that, it does the `steps`, and waits after each one.
pub fn shoot(
    browser: Entity<Browser>,
    path: PathBuf,
    steps: VecDeque<Step>,
    start: Instant,
    window: &mut Window,
) {
    shoot_after(browser, path, steps, start, start, window);
}

fn shoot_after(
    browser: Entity<Browser>,
    path: PathBuf,
    mut steps: VecDeque<Step>,
    start: Instant,
    pause: Instant,
    window: &mut Window,
) {
    window.on_next_frame(move |window, cx| {
        let view = browser.read(cx);
        let ready = view.is_filled(cx) || start.elapsed() > FILL_LIMIT;
        let ready = ready && Instant::now() >= pause;
        // Without the option, a question comes, and it takes the focus.
        if !view.finds_similar() {
            steps.retain(
                |step| !matches!(step, Step::Action(action) if action.partial_eq(&MoreLikeThis)),
            );
        }
        if !ready {
            shoot_after(browser, path, steps, start, pause, window);
        } else if let Some(step) = steps.pop_front() {
            let pause = Instant::now() + step.run(&browser, window, cx);
            shoot_after(browser, path, steps, start, pause, window);
        } else {
            // This frame draws the last event.
            window.on_next_frame(move |window, cx| {
                if let Err(error) = save(window, &path) {
                    eprintln!("ashlar: no picture: {error}");
                }
                cx.quit();
            });
            window.refresh();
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

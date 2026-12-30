//! The moving images of the grid and of an open block. A long GIF needs hundreds of megabytes when
//! all its frames are in memory. Thus the worker threads decode each frame a
//! short time before the UI shows it, again and again, and only for the
//! images on the screen. The file stays on the disk too: it can have 40 MB.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, BufReader, Seek};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use fast_image_resize::Resizer;
use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, Frames};

use crate::engine::{Engine, Shared};
use crate::thumbs::{Still, ThumbJob, ThumbKey, still};

/// The number of frames that wait for the UI, for each image.
const AHEAD: usize = 3;

/// The part of a file that is in the memory.
const PART: usize = 64 << 10;

/// The answer of [`Engine::next_frame`].
#[derive(Debug, PartialEq)]
pub enum Next {
    Frame(Still),
    /// The frame is not ready.
    Later,
    /// The image has only one frame.
    Never,
}

struct Reel {
    url: Arc<str>,
    /// The image must fit in a square with this side, in pixels.
    px: u32,
    /// The decoder cannot go to another thread.
    worker: usize,
    ready: VecDeque<Still>,
    moves: bool,
}

/// The images that the UI plays now.
pub(crate) struct Reels {
    reels: Mutex<HashMap<ThumbKey, Reel>>,
    changed: Condvar,
    workers: usize,
}

impl Reels {
    pub fn new(workers: usize) -> Self {
        Self {
            reels: Mutex::default(),
            changed: Condvar::new(),
            workers: workers.max(1),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<ThumbKey, Reel>> {
        self.reels
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn replace(&self, wanted: &[ThumbJob]) {
        let mut reels = self.lock();
        reels.retain(|key, _| wanted.iter().any(|job| job.key == *key));
        let mut loads = vec![0; self.workers];
        for reel in reels.values() {
            loads[reel.worker] += 1;
        }
        for job in wanted {
            reels
                .entry(job.key)
                .or_insert_with(|| {
                    let workers = 0..loads.len();
                    let worker = workers.min_by_key(|&worker| loads[worker]).unwrap_or(0);
                    loads[worker] += 1;
                    Reel {
                        url: job.url.clone(),
                        px: job.px,
                        worker,
                        ready: VecDeque::new(),
                        moves: true,
                    }
                })
                .px = job.px;
        }
        self.changed.notify_all();
    }

    fn take(&self, key: ThumbKey) -> Next {
        let mut reels = self.lock();
        let Some(reel) = reels.get_mut(&key) else {
            return Next::Later;
        };
        if !reel.moves {
            return Next::Never;
        }
        match reel.ready.pop_front() {
            Some(frame) => {
                self.changed.notify_all();
                Next::Frame(frame)
            }
            None => Next::Later,
        }
    }

    /// Waits for work: the image of `worker` with the smallest number of
    /// frames. Frees the decoders of the images that nobody wants now.
    fn next(&self, worker: usize, players: &mut HashMap<ThumbKey, Player>) -> ThumbJob {
        let mut reels = self.lock();
        loop {
            let mine = |reel: &&Reel| reel.worker == worker;
            players.retain(|key, _| reels.get(key).as_ref().is_some_and(mine));
            let work = reels
                .iter()
                .filter(|(_, reel)| mine(reel) && reel.moves && reel.ready.len() < AHEAD)
                .min_by_key(|(_, reel)| reel.ready.len());
            if let Some((key, reel)) = work {
                return ThumbJob {
                    key: *key,
                    url: reel.url.clone(),
                    px: reel.px,
                };
            }
            reels = self
                .changed
                .wait(reels)
                .unwrap_or_else(|poison| poison.into_inner());
        }
    }

    fn give(&self, worker: usize, key: ThumbKey, frame: Option<Still>) {
        let mut reels = self.lock();
        if let Some(reel) = reels.get_mut(&key).filter(|reel| reel.worker == worker) {
            reel.moves = frame.is_some();
            reel.ready.extend(frame);
        }
    }
}

/// Gives the frames of a GIF without an end.
struct Player {
    file: File,
    frames: Frames<'static>,
    /// The number of frames since the start of the file.
    count: usize,
}

impl Player {
    fn new(file: File) -> io::Result<Self> {
        Ok(Self {
            frames: Self::open(&file)?,
            file,
            count: 0,
        })
    }

    /// Starts at the first frame. Only one decoder can use the file.
    fn open(file: &File) -> io::Result<Frames<'static>> {
        let mut file = file.try_clone()?;
        file.rewind()?;
        let file = BufReader::with_capacity(PART, file);
        let decoder = GifDecoder::new(file).map_err(io::Error::other)?;
        Ok(decoder.into_frames())
    }

    /// Nothing when the image has only one frame, or when it is damaged.
    fn next(&mut self, px: u32, resizer: &mut Resizer) -> Option<Still> {
        loop {
            match self.frames.next() {
                Some(Ok(frame)) => {
                    self.count += 1;
                    return still(frame, px, resizer).ok();
                }
                // The end, or damaged data after some good frames.
                _ if self.count > 1 => {
                    self.frames = Self::open(&self.file).ok()?;
                    self.count = 0;
                }
                _ => return None,
            }
        }
    }
}

impl Engine {
    /// Replaces the list of the images that move now. Their files must be
    /// here. An image that stays in the list goes on from its last frame.
    pub fn want_moving(&self, images: &[ThumbJob]) {
        self.shared.reels.replace(images);
    }

    /// The next frame of an image from [`Engine::want_moving`]. This does not
    /// wait.
    pub fn next_frame(&self, key: ThumbKey) -> Next {
        self.shared.reels.take(key)
    }

    /// True when the images in the grid move.
    pub fn plays_grid(&self) -> bool {
        self.shared.store.plays_grid().unwrap_or(false)
    }

    pub fn set_plays_grid(&self, on: bool) {
        self.in_background(move |shared| {
            if let Err(error) = shared.store.set_plays_grid(on) {
                eprintln!("ashlar: the setting is not saved: {error}");
            }
        });
    }
}

impl Shared {
    pub(crate) fn work_on_moving(&self, worker: usize) {
        let mut resizer = Resizer::new();
        let mut players = HashMap::new();
        loop {
            let ThumbJob { key, url, px } = self.reels.next(worker, &mut players);
            if !players.contains_key(&key)
                && let Some(file) = self.open_file(key, &url)
                && let Ok(player) = Player::new(file)
            {
                players.insert(key, player);
            }
            let player = players.get_mut(&key);
            let frame = player.and_then(|player| player.next(px, &mut resizer));
            self.reels.give(worker, key, frame);
        }
    }

    fn open_file(&self, key: ThumbKey, url: &str) -> Option<File> {
        let file = File::open(self.disk.path(key)).ok();
        file.or_else(|| File::open(self.local_original(url)?).ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thumbs::tests::gif;
    use std::io::Write as _;

    fn file(bytes: &[u8]) -> File {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        file
    }

    #[test]
    fn a_player_starts_again_after_the_last_frame() {
        let mut resizer = Resizer::new();
        // A picture without a good time gets the usual one.
        let mut player = Player::new(file(&gif(&[50, 0, 70]))).unwrap();
        let mut times = Vec::new();
        for px in [40, 40, 20, 20, 20] {
            let frame = player.next(px, &mut resizer).unwrap();
            assert_eq!(frame.pixels.width, px);
            times.push(frame.time.as_millis());
        }
        assert_eq!(times, [50, 100, 70, 50, 100]);
    }

    #[test]
    fn one_frame_does_not_move() {
        let mut player = Player::new(file(&gif(&[50]))).unwrap();
        assert!(player.next(20, &mut Resizer::new()).is_some());
        assert!(player.next(20, &mut Resizer::new()).is_none());
        assert!(Player::new(file(b"no image")).is_err());
    }

    #[test]
    fn the_workers_share_the_images_and_stay_only_a_little_ahead() {
        let reels = Reels::new(2);
        let job = |name: &str| ThumbJob {
            key: ThumbKey::new(name),
            url: name.into(),
            px: 20,
        };
        let jobs = ["a", "b", "c", "d"].map(job);
        let keys = jobs.clone().map(|job| job.key);
        let mut resizer = Resizer::new();
        reels.replace(&jobs);
        let mut frames = 0;
        for worker in [0, 1] {
            let mut players = HashMap::new();
            let work = |reels: &Reels| {
                let reels = reels.lock();
                let mut mine = reels.values().filter(|reel| reel.worker == worker);
                mine.any(|reel| reel.moves && reel.ready.len() < AHEAD)
            };
            while work(&reels) {
                let ThumbJob { key, px, .. } = reels.next(worker, &mut players);
                let player = players
                    .entry(key)
                    .or_insert_with(|| Player::new(file(&gif(&[50, 60]))).unwrap());
                let frame = player.next(px, &mut resizer);
                reels.give(worker, key, frame);
                frames += 1;
            }
            assert_eq!(players.len(), 2);
        }
        assert_eq!(frames, 4 * AHEAD);
        assert!(matches!(reels.take(keys[0]), Next::Frame(_)));
        // An image that left the screen is gone.
        reels.replace(&jobs[1..2]);
        assert_eq!(reels.take(keys[0]), Next::Later);
        assert!(matches!(reels.take(keys[1]), Next::Frame(_)));
        let worker = reels.lock()[&keys[1]].worker;
        reels.give(worker, keys[1], None);
        assert_eq!(reels.take(keys[1]), Next::Never);
    }
}

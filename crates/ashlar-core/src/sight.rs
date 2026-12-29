//! The search in the contents of images, as an option: images that look
//! alike, and the words in them. The system looks once at each image of the
//! user's channels that is on this computer. Nothing goes to the network.

use std::collections::HashSet;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::engine::{Engine, Event, Shared};
use crate::thumbs::ThumbKey;

/// After this time, Ashlar looks for new images.
const CHECK_AGAIN: Duration = Duration::from_secs(60);
/// The UI does not need more reports than this.
const REPORT: Duration = Duration::from_millis(250);

/// How the system looks at images. The core has no code of a system.
pub trait Eyes: Send + Sync {
    /// The worker calls this first, on its own thread.
    fn begin(&self) {}
    /// Prints of another version do not fit to the new ones.
    fn version(&self) -> u32;
    /// The numbers that describe an image: almost the same ones for images
    /// that look alike.
    fn print(&self, file: &[u8]) -> Result<Vec<f32>, String>;
    fn words(&self, file: &[u8]) -> Result<String, String>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sight {
    /// Images that look alike.
    Alike,
    /// The words in the images.
    Words,
}

/// The options, and how far the work is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sights {
    /// `None` is off.
    pub alike: Option<Progress>,
    pub words: Option<Progress>,
    /// Until the user continues, or until the next start.
    pub paused: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: usize,
    /// The images that are on this computer.
    pub total: usize,
}

impl Sights {
    pub fn get(&self, sight: Sight) -> Option<Progress> {
        match sight {
            Sight::Alike => self.alike,
            Sight::Words => self.words,
        }
    }

    fn set(&mut self, sight: Sight, progress: Option<Progress>) {
        match sight {
            Sight::Alike => self.alike = progress,
            Sight::Words => self.words = progress,
        }
    }

    fn works(&self) -> bool {
        !self.paused && (self.alike.is_some() || self.words.is_some())
    }
}

impl Sight {
    pub const ALL: [Self; 2] = [Self::Alike, Self::Words];
}

/// The numbers of an image, with one byte for each: 38,000 images need 30 MB.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Print {
    numbers: Box<[i8]>,
    length: f32,
}

impl Print {
    pub fn new(numbers: &[f32]) -> Option<Self> {
        let most = numbers.iter().fold(0.0, |most: f32, n| most.max(n.abs()));
        if !(most > 0.0 && most.is_finite()) {
            return None;
        }
        let small = |number: &f32| (number / most * 127.0).round() as i8;
        Self::of(numbers.iter().map(small).collect())
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        Self::of(bytes.iter().map(|byte| byte.cast_signed()).collect())
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.numbers.iter().map(|n| n.cast_unsigned()).collect()
    }

    fn of(numbers: Box<[i8]>) -> Option<Self> {
        let length = (dot(&numbers, &numbers) as f32).sqrt();
        (length > 0.0).then_some(Self { numbers, length })
    }

    /// 1 for the same image, and about 0 for images with nothing in common.
    pub fn alike(&self, other: &Self) -> f32 {
        if self.numbers.len() != other.numbers.len() {
            return 0.0;
        }
        dot(&self.numbers, &other.numbers) as f32 / (self.length * other.length)
    }
}

fn dot(a: &[i8], b: &[i8]) -> i32 {
    let pairs = a.iter().zip(b);
    pairs.map(|(a, b)| i32::from(*a) * i32::from(*b)).sum()
}

#[derive(Default)]
struct State {
    sights: Sights,
    /// Changes with each option, so that the old work stops.
    run: u64,
    due: bool,
}

#[derive(Default)]
pub(crate) struct Gaze {
    state: Mutex<State>,
    changed: Condvar,
}

impl Gaze {
    pub fn new(on: impl Fn(Sight) -> bool) -> Self {
        let gaze = Self::default();
        let mut state = gaze.lock();
        for sight in Sight::ALL {
            let progress = on(sight).then(Progress::default);
            state.sights.set(sight, progress);
        }
        state.due = true;
        drop(state);
        gaze
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn sights(&self) -> Sights {
        self.lock().sights
    }

    /// Waits for work. Gives the run, and false if only the time is over.
    fn wait(&self) -> (u64, bool) {
        let mut state = self.lock();
        loop {
            let works = state.sights.works();
            if works && state.due {
                state.due = false;
                return (state.run, true);
            }
            let waited = self.changed.wait_timeout(state, CHECK_AGAIN);
            let (next, time) = waited.unwrap_or_else(|poison| poison.into_inner());
            state = next;
            if time.timed_out() && state.sights.works() && !state.due {
                return (state.run, false);
            }
        }
    }

    /// Stops the work after the current image.
    pub fn close(&self) {
        let mut state = self.lock();
        *state = State {
            run: state.run + 1,
            ..State::default()
        };
    }
}

impl Shared {
    /// `change` has the lock, so the worker saves nothing at that time.
    fn change_sights(&self, change: impl FnOnce(&mut Sights)) {
        let mut state = self.gaze.lock();
        change(&mut state.sights);
        state.run += 1;
        state.due = true;
        // With the lock: a report of the old run cannot come after this.
        (self.sink)(Event::Sights(state.sights));
        self.gaze.changed.notify_all();
    }

    /// Gives false when the work must stop.
    fn report_sight(&self, run: u64, sight: Sight, progress: Progress) -> bool {
        let mut state = self.gaze.lock();
        if state.run != run {
            return false;
        }
        if state.sights.get(sight) != Some(progress) {
            state.sights.set(sight, Some(progress));
            (self.sink)(Event::Sights(state.sights));
        }
        true
    }

    pub(crate) fn work_on_sights(&self) {
        let Some(eyes) = &self.eyes else {
            return;
        };
        eyes.begin();
        // The state of the database when all images were here and done.
        let mut complete = None;
        loop {
            let (run, due) = self.gaze.wait();
            let changes = self.store.changes();
            if !due && complete == Some(changes) {
                continue;
            }
            complete = match self.look(&**eyes, run) {
                Ok(all) => all.then_some(changes),
                Err(error) => {
                    eprintln!("ashlar: the images have no search: {error}");
                    None
                }
            };
        }
    }

    /// Looks at all images that are new. Gives true when none is left.
    fn look(&self, eyes: &dyn Eyes, run: u64) -> rusqlite::Result<bool> {
        let session = self.store.session();
        let sights = self.gaze.sights();
        let images = {
            let mut index = self.index();
            index.refresh(&self.store, Some(eyes))?;
            index.images()
        };
        let here = images.iter().copied().filter(|key| self.disk.has(*key));
        let here: Vec<ThumbKey> = here.collect();
        let works = Sight::ALL
            .into_iter()
            .filter(|sight| sights.get(*sight).is_some());
        let works: Vec<_> = works
            .map(|sight| {
                let index = self.index();
                let new = here.iter().copied();
                let new = new.filter(|key| !index.knows(sight, *key));
                (sight, new.collect::<Vec<_>>())
            })
            .collect();
        let total = here.len();
        for (sight, new) in &works {
            let done = total - new.len();
            if !self.report_sight(run, *sight, Progress { done, total }) {
                return Ok(false);
            }
        }
        for (sight, new) in works {
            let first = total - new.len();
            let mut last = Instant::now();
            for (index, key) in new.into_iter().enumerate() {
                if !self.look_at(eyes, run, sight, key)? {
                    return Ok(false);
                }
                let done = first + index + 1;
                if done == total || last.elapsed() >= REPORT {
                    last = Instant::now();
                    self.report_sight(run, sight, Progress { done, total });
                }
            }
        }
        let keep: HashSet<ThumbKey> = images.iter().copied().collect();
        for key in self.index().forget_others(&keep) {
            self.store.forget_image(session, key)?;
        }
        Ok(here.len() == images.len())
    }

    /// Gives false when the work must stop. An image that the system cannot
    /// read gets an empty result, so that it does not come again.
    fn look_at(
        &self,
        eyes: &dyn Eyes,
        run: u64,
        sight: Sight,
        key: ThumbKey,
    ) -> rusqlite::Result<bool> {
        let session = self.store.session();
        let Some(file) = self.disk.read(key) else {
            return Ok(true);
        };
        let (mut print, mut words) = (None, String::new());
        match sight {
            Sight::Alike => {
                let numbers = eyes.print(&file).unwrap_or_default();
                print = Print::new(&numbers);
            }
            Sight::Words => words = eyes.words(&file).unwrap_or_default(),
        }
        // With the lock: nothing comes back after "off" or a sign-out.
        let state = self.gaze.lock();
        if state.run != run {
            return Ok(false);
        }
        match sight {
            Sight::Alike => {
                let bytes = print.as_ref().map(Print::bytes).unwrap_or_default();
                self.store
                    .save_print(session, key, eyes.version(), &bytes)?;
                self.index().put_print(key, print);
            }
            Sight::Words => {
                self.store.save_words(session, key, &words)?;
                self.index().put_words(key, &words);
            }
        }
        Ok(true)
    }

    /// The print of an image for a search. It can be from another user's
    /// channel, and the worker does not look at those.
    pub(crate) fn print_of(&self, url: &str) -> Option<Print> {
        let key = ThumbKey::new(url);
        if let Some(print) = self.index().print(key) {
            return print;
        }
        let file = self.disk.read(key)?;
        Print::new(&self.eyes.as_ref()?.print(&file).ok()?)
    }
}

impl Engine {
    /// True when this system can look at images.
    pub fn has_eyes(&self) -> bool {
        self.shared.eyes.is_some()
    }

    /// Turns a part of the search in images on or off. Off deletes what
    /// Ashlar found. [`Event::Sights`] has the new state.
    pub fn set_sight(&self, sight: Sight, on: bool) {
        self.in_background(move |shared| {
            let session = shared.store.session();
            shared.change_sights(|sights| {
                if let Err(error) = shared.store.set_sight(session, sight, on) {
                    eprintln!("ashlar: the setting is not saved: {error}");
                }
                if !on {
                    shared.index().forget(sight);
                }
                let old = sights.get(sight).unwrap_or_default();
                sights.set(sight, on.then_some(old));
                sights.paused = false;
            });
        });
    }

    /// Stops the work, or continues it.
    pub fn pause_sights(&self, paused: bool) {
        self.in_background(move |shared| {
            shared.change_sights(|sights| sights.paused = paused);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_print_keeps_the_likeness_in_one_byte() {
        let print = |numbers: &[f32]| Print::new(numbers).unwrap();
        let a = print(&[0.5, -0.2, 0.1, 0.7]);
        let near = print(&[1.0, -0.4, 0.3, 1.3]);
        let other = print(&[-0.1, 0.9, 0.2, 0.0]);
        assert!((a.alike(&a) - 1.0).abs() < 0.001);
        assert!(a.alike(&near) > 0.98);
        assert!(a.alike(&other) < 0.0);
        assert_eq!(Print::from_bytes(&a.bytes()), Some(a.clone()));
        // Another version of the system has another number of parts.
        assert_eq!(a.alike(&print(&[1.0])), 0.0);
        for numbers in [&[][..], &[0.0, 0.0], &[f32::NAN, 0.0], &[f32::INFINITY]] {
            assert_eq!(Print::new(numbers), None, "{numbers:?}");
        }
        assert_eq!(Print::from_bytes(&[]), None);
    }
}

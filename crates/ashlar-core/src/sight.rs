//! The search in the contents of images, as an option: what they show, the
//! images that look alike, and the words in them. The system looks once at
//! each image of the user's channels that is on this computer. Nothing goes
//! to the network.

use std::collections::HashSet;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use fast_image_resize::Resizer;

use crate::describe::{self, Model, Step};
use crate::engine::{Engine, Event, Shared, Sink};
use crate::thumbs::ThumbKey;

/// After this time, Ashlar looks for new images.
const CHECK_AGAIN: Duration = Duration::from_secs(60);
/// The first images say nothing about the time that is left.
const WARM_UP: usize = 8;
/// The UI does not need more reports than this.
pub(crate) const REPORT: Duration = Duration::from_millis(250);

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
    /// What the images show, for a search with a description.
    Scenes,
    /// Images that look alike.
    Alike,
    /// The words in the images.
    Words,
}

/// The options, and how far the work is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sights {
    /// `None` is off.
    pub scenes: Option<Progress>,
    pub alike: Option<Progress>,
    pub words: Option<Progress>,
    /// Until the user continues, or until the next start.
    pub paused: bool,
    /// The model for `scenes`.
    pub model: Model,
    /// The time until `scenes` is complete, in seconds.
    pub left: Option<u64>,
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
            Sight::Scenes => self.scenes,
            Sight::Alike => self.alike,
            Sight::Words => self.words,
        }
    }

    fn set(&mut self, sight: Sight, progress: Option<Progress>) {
        match sight {
            Sight::Scenes => self.scenes = progress,
            Sight::Alike => self.alike = progress,
            Sight::Words => self.words = progress,
        }
    }

    fn works(&self) -> bool {
        !self.paused && Sight::ALL.iter().any(|sight| self.has_work(*sight))
    }

    /// The option is on, and the worker has all that it needs.
    fn has_work(&self, sight: Sight) -> bool {
        self.get(sight).is_some() && (sight != Sight::Scenes || self.model.step == Step::Ready)
    }
}

/// What the user wants from the thread of the model.
#[derive(Clone, Copy)]
pub(crate) struct Wish {
    pub number: u64,
    pub on: bool,
    /// First delete the files that are here.
    pub again: bool,
}

/// The versions of the numbers that this system makes.
#[derive(Clone, Copy, Default)]
pub(crate) struct Versions {
    pub scenes: Option<u32>,
    pub alike: Option<u32>,
}

impl Versions {
    pub fn of(self, sight: Sight) -> Option<u32> {
        match sight {
            Sight::Scenes => self.scenes,
            Sight::Alike => self.alike,
            Sight::Words => None,
        }
    }
}

impl Sight {
    pub const ALL: [Self; 3] = [Self::Scenes, Self::Alike, Self::Words];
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
    /// Changes when the user turns the model on or off, or tries again.
    wish: u64,
    /// The thread of the model did not see the last wish.
    asked: bool,
    /// The files of the model are not correct, so they come again.
    again: bool,
}

#[derive(Default)]
pub(crate) struct Gaze {
    state: Mutex<State>,
    changed: Condvar,
}

impl Gaze {
    /// `model` is what is on the disk.
    pub fn new(on: impl Fn(Sight) -> bool, model: Model) -> Self {
        let gaze = Self::default();
        let mut state = gaze.lock();
        for sight in Sight::ALL {
            let progress = on(sight).then(Progress::default);
            state.sights.set(sight, progress);
        }
        if state.sights.scenes.is_some() {
            state.sights.model = model;
        }
        // Files of a model without the option go away.
        (state.due, state.asked) = (true, true);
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

    /// Tells the worker that there can be new images.
    pub fn ring(&self) {
        self.lock().due = true;
        self.changed.notify_all();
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
            wish: state.wish + 1,
            asked: true,
            ..State::default()
        };
        self.changed.notify_all();
    }

    /// Waits until the user turns the model on or off, or tries again.
    pub fn wait_for_model(&self) -> Wish {
        let mut state = self.lock();
        while !std::mem::take(&mut state.asked) {
            let waited = self.changed.wait(state);
            state = waited.unwrap_or_else(|poison| poison.into_inner());
        }
        Wish {
            number: state.wish,
            on: state.sights.scenes.is_some(),
            again: std::mem::take(&mut state.again),
        }
    }

    /// Tells the thread of the model that the option changed.
    fn ask_for_model(&self) {
        let mut state = self.lock();
        (state.wish, state.asked) = (state.wish + 1, true);
        self.changed.notify_all();
    }

    /// The system cannot use the files of the model.
    fn model_fails(&self, run: u64, sink: &Sink) {
        let mut state = self.lock();
        if state.run == run {
            state.sights.model.step = Step::Broken;
            state.run += 1;
            state.due = true;
            sink(Event::Sights(state.sights));
        }
    }

    pub fn wants_model(&self, wish: u64) -> bool {
        self.lock().wish == wish
    }

    /// Starts the download again.
    pub fn want_model(&self, model: Model, sink: &Sink) {
        let mut state = self.lock();
        if state.sights.scenes.is_some() {
            state.again = state.sights.model.step == Step::Broken;
            state.sights.model = Model {
                step: Step::Loads,
                ..model
            };
            (state.wish, state.asked) = (state.wish + 1, true);
            sink(Event::Sights(state.sights));
            self.changed.notify_all();
        }
    }

    /// What the thread of the model did for this wish.
    pub fn put_model(&self, wish: u64, model: Model, sink: &Sink) {
        let mut state = self.lock();
        if state.wish != wish || state.sights.model == model {
            return;
        }
        state.sights.model = model;
        if model.step == Step::Ready {
            (state.run, state.due) = (state.run + 1, true);
            self.changed.notify_all();
        }
        sink(Event::Sights(state.sights));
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

    /// The time that is left for [`Sight::Scenes`].
    fn report_left(&self, run: u64, left: Option<u64>) {
        let mut state = self.gaze.lock();
        if state.run == run {
            state.sights.left = left;
        }
    }

    pub(crate) fn work_on_sights(&self) {
        match &self.eyes {
            Some(eyes) => eyes.begin(),
            None if self.describer.is_none() => return,
            None => {}
        }
        let mut resizer = Resizer::new();
        // The state of the database when all images were here and done.
        let mut complete = None;
        loop {
            let (run, due) = self.gaze.wait();
            let changes = self.store.changes();
            if !due && complete == Some(changes) {
                continue;
            }
            complete = match self.look(run, &mut resizer) {
                Ok(all) => all.then_some(changes),
                Err(error) => {
                    eprintln!("ashlar: the images have no search: {error}");
                    None
                }
            };
        }
    }

    /// Looks at all images that are new. Gives true when none is left.
    fn look(&self, run: u64, resizer: &mut Resizer) -> rusqlite::Result<bool> {
        let session = self.store.session();
        let sights = self.gaze.sights();
        let images = {
            let mut index = self.index();
            index.refresh(&self.store, self.versions())?;
            index.images()
        };
        let here = images.iter().copied().filter(|key| self.disk.has(*key));
        let here: Vec<ThumbKey> = here.collect();
        let works = Sight::ALL
            .into_iter()
            .filter(|sight| sights.has_work(*sight));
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
            let result = self.look_at_all(run, sight, new, total, resizer);
            if let (Sight::Scenes, Some(describer)) = (sight, &self.describer) {
                describer.forget_images();
            }
            if !result? {
                return Ok(false);
            }
        }
        let keep: HashSet<ThumbKey> = images.iter().copied().collect();
        for key in self.index().forget_others(&keep) {
            self.store.forget_image(session, key)?;
        }
        Ok(here.len() == images.len())
    }

    /// Gives false when the work must stop.
    fn look_at_all(
        &self,
        run: u64,
        sight: Sight,
        new: Vec<ThumbKey>,
        total: usize,
        resizer: &mut Resizer,
    ) -> rusqlite::Result<bool> {
        let (first, count) = (total - new.len(), new.len());
        let start = Instant::now();
        let mut last = start;
        for (index, key) in (1..).zip(new) {
            if !self.look_at(run, sight, key, resizer)? {
                return Ok(false);
            }
            let done = first + index;
            if done == total || last.elapsed() >= REPORT {
                last = Instant::now();
                if sight == Sight::Scenes {
                    let left = start.elapsed().as_secs() * (count - index) as u64 / index as u64;
                    let knows = index >= WARM_UP && done < total;
                    self.report_left(run, knows.then_some(left));
                }
                self.report_sight(run, sight, Progress { done, total });
            }
        }
        Ok(true)
    }

    /// Gives false when the work must stop. An image that the system cannot
    /// read gets an empty result, so that it does not come again.
    fn look_at(
        &self,
        run: u64,
        sight: Sight,
        key: ThumbKey,
        resizer: &mut Resizer,
    ) -> rusqlite::Result<bool> {
        let session = self.store.session();
        let Some(file) = self.disk.read(key) else {
            return Ok(true);
        };
        let (mut print, mut words) = (None, String::new());
        match (sight, &self.eyes, &self.describer, &self.home) {
            (Sight::Scenes, _, Some(describer), Some(home)) => {
                if let Ok(pixels) = describe::square(&file, resizer) {
                    match describer.image(home.path(), &pixels) {
                        Ok(numbers) => print = Print::new(&numbers),
                        Err(error) => {
                            eprintln!("ashlar: the model does not work: {error}");
                            self.gaze.model_fails(run, &self.sink);
                            return Ok(false);
                        }
                    }
                }
            }
            (Sight::Alike, Some(eyes), ..) => {
                let numbers = eyes.print(&file).unwrap_or_default();
                print = Print::new(&numbers);
            }
            (Sight::Words, Some(eyes), ..) => words = eyes.words(&file).unwrap_or_default(),
            _ => return Ok(false),
        }
        // With the lock: nothing comes back after "off" or a sign-out.
        let state = self.gaze.lock();
        if state.run != run {
            return Ok(false);
        }
        match sight {
            Sight::Scenes | Sight::Alike => {
                let bytes = print.as_ref().map(Print::bytes).unwrap_or_default();
                let version = self.versions().of(sight).unwrap_or_default();
                self.store
                    .save_print(session, sight, key, version, &bytes)?;
                self.index().put_print(sight, key, print);
            }
            Sight::Words => {
                self.store.save_words(session, key, &words)?;
                self.index().put_words(key, &words);
            }
        }
        Ok(true)
    }

    pub(crate) fn versions(&self) -> Versions {
        Versions {
            scenes: self.describer.as_ref().map(|d| d.version()),
            alike: self.eyes.as_ref().map(|eyes| eyes.version()),
        }
    }

    /// The print of an image for a search. It can be from another user's
    /// channel, and the worker does not look at those.
    pub(crate) fn print_of(&self, url: &str) -> Option<Print> {
        let key = ThumbKey::new(url);
        if let Some(print) = self.index().print(Sight::Alike, key) {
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
                if sight == Sight::Scenes {
                    let model = shared.home.as_ref().filter(|_| on);
                    sights.model = model.map(|home| home.look()).unwrap_or_default();
                    sights.left = None;
                }
            });
            if sight == Sight::Scenes {
                shared.gaze.ask_for_model();
            }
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

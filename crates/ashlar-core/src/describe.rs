//! The search for what an image shows: "a red gate" finds a photo of one,
//! also when its block has no words. A small AI model gives numbers to an
//! image and to a text, and they are near when the text describes the image.
//! Ashlar downloads the model once, when the user turns this on. The images
//! and the texts of the search stay on this computer.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use icu_normalizer::ComposingNormalizerBorrowed;
use sha2::{Digest, Sha256};

use crate::api::FileError;
use crate::engine::{Engine, Shared};
use crate::sight::{Print, REPORT, Sight};

/// The model gets an image as a square with this side, in pixels.
pub const SIDE: u32 = 448;
/// The model gets this number of words, or parts of words.
pub const WORDS: usize = 64;
/// The model learned from captions, so it reads the words as one of these. In
/// the test for `SHOWS` in `search.rs`, this helped the most with one word.
const CAPTION: &str = "a photo of ";
/// More text than this has more than [`WORDS`] parts, and costs time.
const MAX_TEXT: usize = 400;
/// The list with the parts of words, in the folder of the model.
const LIST: &str = "words.txt";
/// The numbers of the list: first the control signs, then the 256 bytes.
const FIRST_BYTE: i32 = 4;
/// After this number of errors without a new byte, the download stops.
const TRIES: u32 = 3;

/// A file of the model. On the server, its name has "-" in place of "/".
#[derive(Clone, Copy, Debug)]
pub struct ModelFile {
    /// The place in the folder of the model.
    pub path: &'static str,
    pub bytes: u64,
    /// As hexadecimal text, in lower case.
    pub sha256: &'static str,
}

/// How the system runs the model. The core has no code of a system.
pub trait Describer: Send + Sync {
    /// The numbers of another version do not fit to the new ones, and it can
    /// have other files.
    fn version(&self) -> u32;
    fn files(&self) -> &'static [ModelFile];
    /// The numbers for an image: red, green and blue for each pixel of a
    /// square with [`SIDE`]. An error means that the model does not work.
    fn image(&self, folder: &Path, pixels: &[u8]) -> Result<Vec<f32>, String>;
    /// The numbers for a text. Zero is an empty place.
    fn text(&self, folder: &Path, words: &[i32; WORDS]) -> Result<Vec<f32>, String>;
    /// There are no more images now, so their part leaves the memory.
    fn forget_images(&self) {}
    /// The user closed the search.
    fn forget_texts(&self) {}
}

/// The model on this computer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Model {
    pub step: Step,
    /// The bytes that are here.
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Step {
    /// The option is off.
    #[default]
    Off,
    Loads,
    Ready,
    /// The download stopped, and can go on.
    NoConnection,
    /// The disk has only this number of free bytes.
    NoSpace(u64),
    /// The files are not correct, or the system cannot use them.
    Broken,
}

/// Why the download stopped.
enum Failure {
    /// The user turned the option off.
    Stopped,
    Is(Step),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        eprintln!("ashlar: the model is not saved: {error}");
        Self::Is(match error.kind() {
            io::ErrorKind::StorageFull => Step::NoSpace(0),
            _ => Step::Broken,
        })
    }
}

/// The place of the model of this version.
pub(crate) struct Home {
    /// The folder with the models of all versions.
    all: PathBuf,
    folder: PathBuf,
    url: String,
    files: &'static [ModelFile],
}

impl Home {
    pub fn new(data: &Path, url: String, describer: &dyn Describer) -> Self {
        let all = data.join("model");
        Self {
            folder: all.join(describer.version().to_string()),
            all,
            url,
            files: describer.files(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.folder
    }

    fn total(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }

    /// What is on the disk now. A file gets its name only when it is correct,
    /// so this does not read the files.
    pub fn look(&self) -> Model {
        let size = |path: PathBuf| fs::metadata(path).map_or(0, |file| file.len());
        let done = self.files.iter().map(|file| {
            let full = size(self.folder.join(file.path));
            match full == file.bytes {
                true => (true, full),
                false => (false, size(self.part(file)).min(file.bytes)),
            }
        });
        let done: Vec<(bool, u64)> = done.collect();
        Model {
            step: match done.iter().all(|(ready, _)| *ready) {
                true => Step::Ready,
                false => Step::Loads,
            },
            done: done.iter().map(|(_, bytes)| bytes).sum(),
            total: self.total(),
        }
    }

    fn part(&self, file: &ModelFile) -> PathBuf {
        self.folder.join(format!("{}.part", file.path))
    }

    fn delete(&self) {
        if let Err(error) = fs::remove_dir_all(&self.all)
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("ashlar: the model is not deleted: {error}");
        }
    }

    /// Deletes the models of the versions before this one.
    fn delete_old(&self) {
        let folders = fs::read_dir(&self.all).into_iter().flatten().flatten();
        for old in folders.filter(|entry| entry.path() != self.folder) {
            let _ = fs::remove_dir_all(old.path());
        }
    }
}

fn hash(file: &mut File) -> io::Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let (mut hash, mut buffer) = (Sha256::new(), vec![0; 1 << 20]);
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            count => hash.update(&buffer[..count]),
        }
    }
    let bytes = hash.finalize();
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl Shared {
    /// The only thread that changes the folder of the model.
    pub(crate) fn work_on_model(&self) {
        let (Some(describer), Some(home)) = (&self.describer, &self.home) else {
            return;
        };
        loop {
            let wish = self.gaze.wait_for_model();
            if !wish.on || wish.again {
                describer.forget_images();
                describer.forget_texts();
                *self.reader() = Reader::default();
                home.delete();
            }
            if !wish.on {
                continue;
            }
            home.delete_old();
            let wish = wish.number;
            let step = match self.fetch_model(home, wish) {
                Ok(()) => Step::Ready,
                Err(Failure::Is(step)) => step,
                Err(Failure::Stopped) => continue,
            };
            let model = Model {
                step,
                ..home.look()
            };
            self.report_model(wish, model);
        }
    }

    fn fetch_model(&self, home: &Home, wish: u64) -> Result<(), Failure> {
        let here = home.look();
        let left = here.total - here.done;
        if here.step == Step::Ready {
            return Ok(());
        }
        fs::create_dir_all(&home.folder)?;
        let free = fs4::available_space(&home.folder)?;
        if free < left {
            return Err(Failure::Is(Step::NoSpace(free)));
        }
        for file in home.files {
            let path = home.folder.join(file.path);
            if fs::metadata(&path).is_ok_and(|there| there.len() == file.bytes) {
                continue;
            }
            let part = home.part(file);
            if let Some(folder) = part.parent() {
                fs::create_dir_all(folder)?;
            }
            let mut options = File::options();
            let options = options.create(true).truncate(false);
            let mut to = options.read(true).write(true).open(&part)?;
            self.fetch_part(home, file, &mut to, wish)?;
            if hash(&mut to)? != file.sha256 {
                drop(to);
                fs::remove_file(&part)?;
                eprintln!("ashlar: a file of the model is not correct: {}", file.path);
                return Err(Failure::Is(Step::Broken));
            }
            to.sync_all()?;
            drop(to);
            fs::rename(&part, &path)?;
        }
        Ok(())
    }

    /// Gets the bytes of a file that are not here, after an error too.
    fn fetch_part(
        &self,
        home: &Home,
        file: &ModelFile,
        to: &mut File,
        wish: u64,
    ) -> Result<(), Failure> {
        let url = format!("{}/{}", home.url, file.path.replace('/', "-"));
        let before = home.look().done - to.metadata()?.len().min(file.bytes);
        let mut last = Instant::now();
        let mut tries = 0;
        loop {
            let start = to.metadata()?.len();
            if start == file.bytes {
                return Ok(());
            }
            if start > file.bytes {
                to.set_len(0)?;
                continue;
            }
            let result = self.client.file_from(&url, start, to, |done| {
                if last.elapsed() >= REPORT {
                    last = Instant::now();
                    let model = Model {
                        step: Step::Loads,
                        done: before + done,
                        total: home.total(),
                    };
                    self.report_model(wish, model);
                }
                self.gaze.wants_model(wish) && done <= file.bytes
            });
            if !self.gaze.wants_model(wish) {
                return Err(Failure::Stopped);
            }
            let error = match result {
                Ok(()) => "the file is too short".into(),
                Err(FileError::Network(error)) => error,
                Err(FileError::Disk(error)) => return Err(error.into()),
                Err(FileError::Gone) => "the file is not on the server".into(),
                // The file is too long.
                Err(FileError::Stopped) => return Err(Failure::Is(Step::Broken)),
            };
            let now = to.metadata()?.len();
            if now == file.bytes {
                return Ok(());
            }
            tries = if now > start { 1 } else { tries + 1 };
            if tries >= TRIES {
                eprintln!("ashlar: the model does not arrive: {error}");
                return Err(Failure::Is(Step::NoConnection));
            }
            thread::sleep(self.pace.min(Duration::from_secs(2)));
        }
    }

    fn report_model(&self, wish: u64, model: Model) {
        self.gaze.put_model(wish, model, &self.sink);
    }

    fn reader(&self) -> MutexGuard<'_, Reader> {
        self.reader.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The numbers of a text, when the option is on and the model is here.
    pub(crate) fn describe(&self, text: &str) -> Option<Print> {
        if !self.can_describe_now() {
            return None;
        }
        let (describer, home) = (self.describer.as_ref()?, self.home.as_ref()?);
        let words = {
            let mut reader = self.reader();
            if reader.words.is_none() {
                reader.words = Words::read(&home.folder.join(LIST)).ok();
            }
            reader.words.as_ref()?.split(&format!("{CAPTION}{text}"))
        };
        match describer.text(&home.folder, &words) {
            Ok(numbers) => {
                self.reader().warm = true;
                Print::new(&numbers)
            }
            Err(error) => {
                eprintln!("ashlar: the model cannot read the text: {error}");
                None
            }
        }
    }

    /// False when the next [`Shared::describe`] must first read the model.
    pub(crate) fn reader_is_warm(&self) -> bool {
        self.reader().warm
    }

    /// True when [`Shared::describe`] gives a result.
    pub(crate) fn can_describe_now(&self) -> bool {
        let sights = self.gaze.sights();
        sights.get(Sight::Scenes).is_some() && sights.model.step == Step::Ready
    }
}

impl Engine {
    /// True when this system can look for what an image shows.
    pub fn has_describer(&self) -> bool {
        self.shared.describer.is_some()
    }

    /// The size of the download, in bytes.
    pub fn model_bytes(&self) -> u64 {
        self.shared.home.as_ref().map_or(0, Home::total)
    }

    /// True when the user closed the offer of the search with a description.
    pub fn declined_scenes(&self) -> bool {
        self.shared.store.declined_scenes().unwrap_or(false)
    }

    pub fn decline_scenes(&self) {
        self.in_background(|shared| {
            if let Err(error) = shared.store.decline_scenes() {
                eprintln!("ashlar: the setting is not saved: {error}");
            }
        });
    }

    /// Continues a download that stopped.
    pub fn fetch_model(&self) {
        self.in_background(|shared| {
            if let Some(home) = &shared.home {
                shared.gaze.want_model(home.look(), &shared.sink);
            }
        });
    }

    /// The user opens the search. The model needs half a second to come into
    /// the memory, so it starts before the first word.
    pub fn warm_search(&self) {
        self.in_background(|shared| {
            shared.describe("a room");
        });
    }

    /// The user closed the search, so the model leaves the memory.
    pub fn cool_search(&self) {
        self.in_background(|shared| {
            if let Some(describer) = &shared.describer {
                describer.forget_texts();
                *shared.reader() = Reader::default();
            }
        });
    }
}

/// The pixels of an image file as the model wants them: red, green and blue,
/// in a square with [`SIDE`]. The image loses its proportions; the model
/// learned it like this.
pub(crate) fn square(file: &[u8], resizer: &mut Resizer) -> io::Result<Vec<u8>> {
    let image = image::load_from_memory(file).map_err(io::Error::other)?;
    let (width, height) = (image.width(), image.height());
    let pixels = if image.color().has_alpha() {
        let image = image.into_rgba8();
        let over_white = |pixel: &[u8; 4]| {
            let [red, green, blue, alpha] = pixel.map(u32::from);
            [red, green, blue].map(|c| ((c * alpha + 255 * (255 - alpha)) / 255) as u8)
        };
        let pixels = image.as_raw().as_chunks::<4>().0;
        pixels.iter().flat_map(over_white).collect()
    } else {
        image.into_rgb8().into_raw()
    };
    let from = Image::from_vec_u8(width, height, pixels, PixelType::U8x3);
    let from = from.map_err(io::Error::other)?;
    let mut to = Image::new(SIDE, SIDE, PixelType::U8x3);
    let way = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear));
    resizer
        .resize(&from, &mut to, &way)
        .map_err(io::Error::other)?;
    Ok(to.into_vec())
}

/// Some invisible signs are a space for the model too.
fn is_space(char: char) -> bool {
    char.is_whitespace()
        || matches!(
            char,
            '\u{200B}'..='\u{200F}' | '\u{FEFF}' | '\u{FFFD}' | '\u{2581}'
        )
}

/// What a search with a description needs, while the search is open.
#[derive(Default)]
pub(crate) struct Reader {
    words: Option<Words>,
    /// The model for texts is in the memory.
    warm: bool,
}

/// The parts of words that the model knows. The number of a part is its line
/// in the list, and a part with a smaller number is more frequent.
pub(crate) struct Words(HashMap<Box<str>, i32>);

impl Words {
    fn read(path: &Path) -> io::Result<Self> {
        Ok(Self::of(&fs::read_to_string(path)?))
    }

    fn of(list: &str) -> Self {
        let lines = list.lines().zip(0..);
        let lines = lines.filter(|(line, _)| !line.is_empty());
        Self(lines.map(|(line, number)| (line.into(), number)).collect())
    }

    /// Splits a text as the model learned it (byte pair encoding): first into
    /// letters, and then the most frequent pair becomes one part, again and
    /// again. A letter that is not in the list becomes its bytes.
    fn split(&self, text: &str) -> [i32; WORDS] {
        let text: String = text.to_lowercase().chars().take(MAX_TEXT).collect();
        let text = ComposingNormalizerBorrowed::new_nfkc().normalize(&text);
        let mut parts = Vec::<String>::new();
        for word in text.split(is_space).filter(|word| !word.is_empty()) {
            parts.push('\u{2581}'.into());
            let letters = word.chars().filter(|char| !char.is_control());
            parts.extend(letters.map(String::from));
        }
        loop {
            let pairs = parts.windows(2).zip(0..);
            let known = pairs.filter_map(|(pair, place)| {
                let number = self.0.get(pair.concat().as_str())?;
                Some((*number, place))
            });
            let Some((_, place)) = known.min() else {
                break;
            };
            let end = parts.remove(place + 1);
            parts[place].push_str(&end);
        }
        let mut words = [0; WORDS];
        let numbers = parts.iter().flat_map(|part| match self.0.get(&**part) {
            Some(number) => vec![*number],
            None => part.bytes().map(|b| FIRST_BYTE + i32::from(b)).collect(),
        });
        for (word, number) in words.iter_mut().zip(numbers) {
            *word = number;
        }
        words
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_becomes_the_parts_that_the_model_knows() {
        // As in the list of the model: 260 lines without a part, and then the
        // most frequent part first.
        let parts = "\u{2581}r\ned\nat\n\u{2581}red\ng\na\nt\ne\nr\nd\n\u{2581}\ngat\n\u{2581}gate";
        let words = Words::of(&("\n".repeat(260) + parts));
        let split = |text| {
            let words = words.split(text).into_iter();
            words.take_while(|word| *word != 0).collect::<Vec<_>>()
        };
        assert_eq!(split("Red"), [263]);
        assert_eq!(split("  red \n red "), [263, 263]);
        // "at" comes before "gat", and nothing joins "▁" and "gat".
        assert_eq!(split("gate"), [270, 271, 267]);
        // The bytes of "é".
        assert_eq!(split("é"), [270, 4 + 0xC3, 4 + 0xA9]);
        assert_eq!(split(""), [0; 0]);
        assert_eq!(split(&"red ".repeat(300)).len(), WORDS);
    }

    /// `ASHLAR_MODEL_TEST` is a folder with `words.txt`, and `tokens.json`
    /// with texts and their numbers from the code of the model.
    #[test]
    fn the_parts_are_the_same_as_those_of_the_model() {
        let Some(folder) = std::env::var_os("ASHLAR_MODEL_TEST") else {
            return;
        };
        let folder = Path::new(&folder);
        let words = Words::read(&folder.join(LIST)).unwrap();
        let texts = fs::read(folder.join("tokens.json")).unwrap();
        let texts: Vec<(String, Vec<i32>)> = serde_json::from_slice(&texts).unwrap();
        for (text, mut numbers) in texts {
            numbers.resize(WORDS, 0);
            assert_eq!(words.split(&text).as_slice(), numbers, "{text:?}");
        }
    }

    #[test]
    fn an_image_becomes_a_square_on_white() {
        let mut image = image::RgbaImage::new(40, 10);
        for (x, _, pixel) in image.enumerate_pixels_mut() {
            pixel.0 = if x < 20 { [200, 40, 0, 255] } else { [0; 4] };
        }
        let mut file = io::Cursor::new(Vec::new());
        image.write_to(&mut file, image::ImageFormat::Png).unwrap();
        let pixels = square(file.get_ref(), &mut Resizer::new()).unwrap();
        assert_eq!(pixels.len(), (SIDE * SIDE * 3) as usize);
        assert_eq!(pixels[..3], [200, 40, 0]);
        assert_eq!(pixels[pixels.len() - 3..], [255; 3]);
        assert!(square(b"not an image", &mut Resizer::new()).is_err());
    }
}

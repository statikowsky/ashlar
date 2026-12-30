//! New blocks. A text or a web address goes to the API at once. A file goes
//! to the storage of Are.na first, and then the server makes a block from it.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Cursor, Read};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::Duration;

use crate::api::{Contents, Error};
use crate::connect::{Change, Job, Link, Made, Refusal};
use crate::engine::{Engine, Event, Shared};
use crate::links;
use crate::model::{self, Item, Kind, Written};
use crate::order::BlockOrder;
use crate::thumbs::to_png;

/// The API makes no more upload addresses than this in one request, and the
/// UI takes no more files in one step.
pub const MOST_FILES: usize = 50;

/// An upload waits no longer than this for the limit of the server.
const PATIENCE: Duration = Duration::from_secs(120);

/// What the user adds.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// A text, or a web address.
    Text(Arc<str>),
    File(Arc<Path>),
    /// An image without a file, and its type, for example "image/png".
    Image(Arc<[u8]>, &'static str),
}

/// A new block for a channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Addition {
    /// See [`crate::Link::number`]. A [`crate::Removal`] with the same number
    /// takes the block back.
    pub number: u64,
    pub piece: Piece,
    pub channel: u64,
    pub slug: Arc<str>,
    /// The block is possibly there from the first try.
    pub check: bool,
    /// The connection does not show in the feed.
    pub silent: bool,
    /// The block also goes into these channels, but only after the server made
    /// it. Each link has its own answer, and the engine knows its real item.
    pub then: Vec<Link>,
}

/// An addition whose file goes to the storage first.
pub(crate) type Upload = (u64, Addition);

impl Piece {
    /// What the grid shows until the server has the block.
    pub fn draft(&self, number: u64) -> Item {
        let (kind, title, text) = match self {
            Piece::Text(text) if is_address(text) => (Kind::Pending, Some(text.clone()), None),
            Piece::Text(text) => (Kind::Text, None, Some(text.clone())),
            Piece::File(path) => (Kind::Pending, Some(name_of(path).into()), None),
            Piece::Image(..) => (Kind::Pending, None, None),
        };
        Item::draft(number, kind, title, text)
    }

    fn title(&self) -> Option<String> {
        match self {
            Piece::File(path) => Some(name_of(path)),
            Piece::Text(_) | Piece::Image(..) => None,
        }
    }

    /// True for the block that the server made from this piece. It has no
    /// data until it is complete.
    fn is(&self, new: &Written) -> bool {
        match self {
            _ if new.item.kind == Kind::Channel => false,
            Piece::Text(text) if !is_address(text) => {
                let text = text.trim();
                let is = |other: &Option<String>| other.as_deref().map(str::trim) == Some(text);
                is(&new.markdown) || is(&new.plain)
            }
            _ if new.item.kind == Kind::Pending => true,
            Piece::Text(address) => {
                let plain = |address: &str| address.trim().trim_end_matches('/').to_owned();
                new.source.as_deref().map(plain) == Some(plain(address))
            }
            Piece::File(path) => new.item.title.as_deref() == Some(&name_of(path)),
            Piece::Image(..) => new.item.kind == Kind::Image && new.item.title.is_none(),
        }
    }
}

/// The server makes a link, an image or a video from an address, and a text
/// block from all other texts.
pub fn is_address(text: &str) -> bool {
    let text = text.trim();
    links::is_web(text) && !text.contains(char::is_whitespace)
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// A name for the storage. It becomes a part of an address, so it has only
/// plain letters. The block has the real name as its title.
fn plain_name(name: &str) -> String {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let plain = |text: &str| -> String {
        let letters = text.chars().map(|letter| match letter {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => letter,
            _ => '-',
        });
        letters.take(80).collect()
    };
    let stem = plain(stem);
    let stem = match stem.trim_matches('-') {
        "" => "file",
        stem => stem,
    };
    match plain(extension).trim_matches('-') {
        "" => stem.into(),
        extension => format!("{stem}.{}", extension.to_ascii_lowercase()),
    }
}

/// The type of a file, from its name.
fn type_of(path: &Path) -> &'static str {
    let extension = path.extension().and_then(|extension| extension.to_str());
    match extension.unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "aif" | "aiff" => "audio/aiff",
        "flac" => "audio/flac",
        "ogg" => "audio/ogg",
        "zip" => "application/zip",
        "epub" => "application/epub+zip",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => "application/octet-stream",
    }
}

/// Gives the bytes of a file while the user still wants its block.
struct Wanted<'a, R> {
    file: R,
    shared: &'a Shared,
    number: u64,
}

impl<R: Read> Read for Wanted<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if !self.shared.waits_for_upload(self.number) {
            return Err(io::Error::other("the user does not want it now"));
        }
        self.file.read(buffer)
    }
}

impl Engine {
    /// Makes a block in a channel; [`Event::Added`] has the answer.
    pub fn add(&self, addition: Addition) {
        if let Piece::Text(text) = &addition.piece {
            let value = text.to_string();
            return self.send(Change::Add(addition, value));
        }
        let session = self.shared.store.session();
        self.shared.uploads().insert(addition.number);
        self.shared.open_changes.fetch_add(1, Ordering::AcqRel);
        let _ = self.uploads.send((session, addition));
    }
}

/// Uploads the files one after the other. A large one needs minutes, and the
/// other changes must not wait for it.
pub(crate) fn work(shared: &Shared, jobs: &Receiver<Upload>, changes: &Sender<Job>) {
    for (session, addition) in jobs {
        let result = shared.upload(session, &addition);
        // The user can take it back before the end.
        let is_wanted = shared.uploads().remove(&addition.number);
        let is_open = match result {
            _ if !is_wanted || shared.store.session() != session => false,
            Ok(value) => {
                let change = Change::Add(addition, value);
                changes.send(Job { session, change }).is_ok()
            }
            Err(error) => {
                (shared.sink)(Event::Added {
                    number: addition.number,
                    result: Err(shared.refusal(error)),
                });
                false
            }
        };
        // The other thread ends an open one.
        if !is_open {
            shared.open_changes.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

impl Shared {
    pub(crate) fn waits_for_upload(&self, number: u64) -> bool {
        self.uploads().contains(&number)
    }

    /// Gives the address of the file for the API.
    fn upload(&self, session: u64, addition: &Addition) -> Result<String, Error> {
        let Some(token) = self.client.known_token() else {
            return Err(Error::Network("no token".into()));
        };
        let number = addition.number;
        // Many files can reach the limit of the server.
        let mut waited = Duration::ZERO;
        while let Some(wait) = self.client.wait_to_write() {
            if waited + wait > PATIENCE {
                return Err(Error::RateLimited);
            }
            let step = wait.min(Duration::from_millis(500));
            thread::sleep(step);
            waited += step;
            if !self.waits_for_upload(number) {
                break;
            }
        }
        if !self.waits_for_upload(number) || self.store.session() != session {
            return Err(Error::Network("the user does not want it now".into()));
        }
        let failed = |text: &str| Error::Other(text.into());
        match &addition.piece {
            Piece::Text(text) => Ok(text.to_string()),
            Piece::Image(bytes, kind) => {
                // The clipboard also has types that no browser shows.
                let png = matches!(*kind, "image/tiff" | "image/bmp").then(|| to_png(bytes));
                let png = png.transpose();
                let png = png.map_err(|_| failed("Ashlar cannot read the image"))?;
                let (bytes, kind) = match &png {
                    Some(png) => (png.as_slice(), "image/png"),
                    None => (&**bytes, *kind),
                };
                let end = kind.rsplit('/').next().unwrap_or("png");
                let name = plain_name(&format!("image.{end}"));
                let mut file = Wanted {
                    file: Cursor::new(bytes),
                    shared: self,
                    number,
                };
                let length = bytes.len() as u64;
                self.client.upload(&name, kind, &mut file, length, &token)
            }
            Piece::File(path) => {
                let unread = |_: io::Error| failed("Ashlar cannot read the file");
                let file = File::open(path).map_err(unread)?;
                let about = file.metadata().map_err(unread)?;
                if !about.is_file() {
                    return Err(failed("a folder cannot be a block"));
                }
                if about.len() == 0 {
                    return Err(failed("the file is empty"));
                }
                let mut file = Wanted {
                    file,
                    shared: self,
                    number,
                };
                let name = plain_name(&name_of(path));
                self.client
                    .upload(&name, type_of(path), &mut file, about.len(), &token)
            }
        }
    }

    /// Makes the block. `value` is a text, or an address.
    pub(crate) fn add(
        &self,
        addition: &Addition,
        value: &str,
        made: &mut Made,
        token: &str,
    ) -> Result<Item, Error> {
        let number = addition.number;
        // The blocks from before the first try cannot be the new one.
        let known = made.known.entry(number).or_insert_with(|| {
            let page = self.store.page(&addition.slug, 1).ok().flatten();
            let items = page.map(|page| page.items).unwrap_or_default();
            items.iter().map(|item| item.id).collect()
        });
        let mut known: HashSet<u64> = known.clone();
        known.extend(made.added.values().map(|item| item.id));
        if addition.check
            && let Some(item) = self.find_added(addition, &known)?
        {
            made.known.remove(&number);
            return Ok(item);
        }
        let title = addition.piece.title();
        let silent = addition.silent;
        let new =
            self.client
                .create_block(value, title.as_deref(), addition.channel, silent, token);
        let new = match new {
            // The answer is lost, but possibly the block is there.
            Err(Error::Network(error)) => match self.find_added(addition, &known) {
                Ok(Some(item)) => Ok(item),
                _ => Err(Error::Network(error)),
            },
            new => new,
        };
        if new.is_ok() {
            made.known.remove(&number);
        }
        new
    }

    /// Looks for the new block at the top of its channel.
    fn find_added(&self, addition: &Addition, known: &HashSet<u64>) -> Result<Option<Item>, Error> {
        let user = self
            .store
            .account()
            .ok()
            .flatten()
            .map(|account| account.id);
        let contents = self
            .client
            .contents(&addition.slug, BlockOrder::Channel, 1, None)?;
        let Contents::New { raw, .. } = contents else {
            return Ok(None);
        };
        let new = model::parse_written(&raw).unwrap_or_default().into_iter();
        let mut new =
            new.filter(|new| !known.contains(&new.item.id) && (new.by.is_none() || new.by == user));
        Ok(new.find(|new| addition.piece.is(new)).map(|new| new.item))
    }

    /// The server needs some seconds to make a block from an address or a
    /// file. This gets the page again until all blocks are complete. Then the
    /// offline copy can have their images and files.
    pub(crate) fn watch(self: &Arc<Self>, slug: &Arc<str>) {
        let turn = {
            let mut watches = self.watches();
            let turn = watches.entry(slug.clone()).or_default();
            *turn += 1;
            *turn
        };
        let (shared, slug) = (self.clone(), slug.clone());
        let session = self.store.session();
        thread::spawn(move || {
            for wait in [1, 1, 2, 4, 8, 16] {
                thread::sleep(shared.settle * wait);
                // A later addition has its own watch.
                let is_last = shared.watches().get(&slug) == Some(&turn);
                if !is_last || shared.store.session() != session {
                    return;
                }
                shared.fetch_page(&slug, 1);
                let page = shared.store.page(&slug, 1).ok().flatten();
                let waits = |item: &Item| item.kind == Kind::Pending;
                if !page.is_some_and(|page| page.items.iter().any(waits)) {
                    return shared.sync.ring();
                }
            }
        });
    }
}

/// The answer for the UI.
pub(crate) fn answer(number: u64, result: Result<Item, Refusal>) -> Event {
    Event::Added { number, result }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_for_the_storage_is_plain() {
        assert_eq!(plain_name("Šuma, zimi 1.JPG"), "uma--zimi-1.jpg");
        assert_eq!(plain_name("../../a b"), "file.a-b");
        assert_eq!(plain_name("水.png"), "file.png");
        assert_eq!(plain_name("notes"), "notes");
        assert!(plain_name(&"a".repeat(500)).len() <= 80);
    }

    #[test]
    fn an_address_is_one_word() {
        assert!(is_address(" https://example.com/a?b=c "));
        for text in ["see https://example.com", "https://a.b c", "file:///a", "x"] {
            assert!(!is_address(text), "{text}");
        }
    }

    #[test]
    fn a_draft_shows_what_comes() {
        let text = Piece::Text("Some words".into()).draft(4);
        assert_eq!((text.kind, text.title.as_deref()), (Kind::Text, None));
        assert_eq!(text.text.as_deref(), Some("Some words"));
        assert!(text.key().is_draft());
        let link = Piece::Text("https://example.com".into()).draft(5);
        assert_eq!(link.kind, Kind::Pending);
        assert_ne!(link.id, text.id);
        let file = Piece::File(Path::new("/a/A photo.png").into()).draft(6);
        assert_eq!(file.title.as_deref(), Some("A photo.png"));
    }
}

//! The original images and files of the offline copy. They are normal files
//! in one folder for each channel, so the user can open them without Ashlar.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use serde::Deserialize;

use crate::api::{Error, FileError};
use crate::engine::{Event, Shared, now};
use crate::links;
use crate::model::Item;
use crate::sync::{Part, Stop, SyncState, broken};

/// The copy of the files stops before the disk is full.
const MIN_FREE: u64 = 5_000_000_000;
/// After this number of failures without a success, there is no connection.
const MAX_FAILURES: u32 = 3;
/// The longest name without the extension, in bytes. All systems accept it.
const MAX_NAME: usize = 120;

/// What the originals of all channels are.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Originals {
    /// The user wants them.
    pub on: bool,
    /// All channels are counted. Before the blocks are here, their files are
    /// not known.
    pub complete: bool,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Media {
    Video,
    Sound,
    /// A web page with a player: see [`Film`](crate::Film).
    Page,
}

/// The original image or the file of one block.
#[derive(Clone, Debug, PartialEq)]
pub struct Original {
    pub block: u64,
    pub url: Arc<str>,
    /// A safe file name, without the extension.
    pub name: String,
    /// In lower case, without the dot; it can be empty.
    pub extension: String,
    /// 0 when the server does not know it.
    pub bytes: u64,
}

#[derive(Deserialize)]
struct WirePage {
    data: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct WireBlock {
    id: u64,
    #[serde(rename = "type")]
    kind: String,
    title: Option<String>,
    image: Option<WireFile>,
    attachment: Option<WireFile>,
}

#[derive(Deserialize)]
pub(crate) struct WireFile {
    #[serde(alias = "src")]
    url: Option<String>,
    pub(crate) filename: Option<String>,
    content_type: Option<String>,
    file_extension: Option<String>,
    file_size: Option<u64>,
}

/// The originals of a page. The picture of a link or a video is not an
/// original: the server made it.
pub(crate) fn parse(raw: &[u8]) -> Vec<Original> {
    let page: Option<WirePage> = serde_json::from_slice(raw).ok();
    let blocks = page.iter().flat_map(|page| &page.data);
    blocks.filter_map(original).collect()
}

pub(crate) fn original(block: &serde_json::Value) -> Option<Original> {
    let block = WireBlock::deserialize(block).ok()?;
    let file = match block.kind.as_str() {
        "Image" => block.image?,
        "Attachment" => block.attachment?,
        _ => return None,
    };
    let url = file.url.as_deref().filter(|url| links::is_web(url))?;
    let extension = extension(&file);
    let filename = file.filename.as_deref().unwrap_or_default();
    let title = block.title.as_deref().unwrap_or_default();
    let name = [title, filename]
        .into_iter()
        .find_map(|name| clean(without_extension(name, &extension)))
        .unwrap_or_else(|| format!("Block {}", block.id));
    Some(Original {
        block: block.id,
        url: url.into(),
        name,
        extension,
        bytes: file.file_size.unwrap_or(0),
    })
}

impl Original {
    /// The name with the extension.
    pub fn file_name(&self) -> String {
        match &*self.extension {
            "" => self.name.clone(),
            extension => format!("{}.{extension}", self.name),
        }
    }

    /// A file that Ashlar can play.
    pub fn media(&self) -> Option<Media> {
        media_of(&self.extension)
    }

    /// True for a document that an app only shows. Anybody can add a file to
    /// an open channel, so Ashlar does not start any other type.
    pub fn is_document(&self) -> bool {
        const DOCUMENTS: &str = " pdf epub txt md csv rtf jpg png gif webp avif heic tif tiff bmp \
             mp3 m4a aac wav aif aiff flac ogg oga opus mp4 m4v mov webm mkv ";
        !self.extension.is_empty() && DOCUMENTS.contains(&format!(" {} ", self.extension))
    }
}

pub(crate) fn media_of(extension: &str) -> Option<Media> {
    match extension {
        "mp4" | "m4v" | "mov" | "webm" => Some(Media::Video),
        "mp3" | "m4a" | "aac" | "wav" | "aif" | "aiff" | "flac" | "ogg" | "oga" | "opus" => {
            Some(Media::Sound)
        }
        _ => None,
    }
}

pub(crate) fn extension(file: &WireFile) -> String {
    let filename = file.filename.as_deref().map(Path::new);
    let from_name = filename.and_then(|name| name.extension()?.to_str());
    let from_type = file.content_type.as_deref();
    let from_type = from_type.and_then(|kind| kind.split(['/', ';', '+']).nth(1));
    let extension = [file.file_extension.as_deref(), from_name, from_type]
        .into_iter()
        .flatten()
        .map(|text| text.trim_start_matches('.').to_ascii_lowercase())
        .find(|text| {
            (1..=10).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric())
        });
    match extension.as_deref() {
        Some("jpeg") => "jpg".into(),
        _ => extension.unwrap_or_default(),
    }
}

fn without_extension<'a>(name: &'a str, extension: &str) -> &'a str {
    match name.rsplit_once('.') {
        Some((start, end)) if end.eq_ignore_ascii_case(extension) => start,
        _ => name,
    }
}

/// Makes a file name from a text that anybody can write. The result is one
/// name on all systems: no path, no hidden file, and no reserved name.
fn clean(text: &str) -> Option<String> {
    let allowed = |char: char| match char {
        '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
        // These characters can show an extension in a wrong place.
        '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => ' ',
        char if char.is_control() => ' ',
        char => char,
    };
    let text: String = text.chars().map(allowed).collect();
    let mut name = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = (0..=MAX_NAME.min(name.len()))
        .rev()
        .find(|&end| name.is_char_boundary(end));
    name.truncate(end.unwrap_or(0));
    let name = name.trim_matches(['.', ' ']);
    let first = name.split('.').next().unwrap_or_default().trim();
    let first = first.to_ascii_uppercase();
    let port = |start| {
        first
            .strip_prefix(start)
            .is_some_and(|number: &str| number.len() == 1)
    };
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&&*first) || port("COM") || port("LPT");
    match (name.is_empty(), reserved) {
        (true, _) => None,
        (false, true) => Some(format!("_{name}")),
        (false, false) => Some(name.to_owned()),
    }
}

/// A name in `dir` that no file has: "a.jpg", "a 2.jpg", "a 3.jpg"…
fn free_name(dir: &Path, name: &str, extension: &str) -> String {
    let dot = if extension.is_empty() { "" } else { "." };
    let first = format!("{name}{dot}{extension}");
    let others = (2..).map(|number| format!("{name} {number}{dot}{extension}"));
    std::iter::once(first)
        .chain(others)
        .find(|name| dir.join(name).symlink_metadata().is_err())
        .unwrap_or_default()
}

/// Marks a file as a download, as browsers do. Other people can add files to
/// an open channel, and the system must warn before it runs one.
pub(crate) fn mark_as_download(path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = xattr::set(
        path,
        "com.apple.quarantine",
        format!("0081;{:x};Ashlar;", now()).as_bytes(),
    );
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (path, now);
}

/// The folder of the originals.
pub(crate) struct Folder(PathBuf);

impl Folder {
    pub fn new(data: &Path) -> Self {
        Self(data.join("Originals"))
    }

    /// The size of all files, in bytes.
    pub fn size(&self) -> u64 {
        size_of(&self.0)
    }

    pub fn path(&self, folder: &str, name: &str) -> PathBuf {
        self.0.join(folder).join(name)
    }

    /// Deletes the files that Ashlar made. A folder with other files stays.
    pub fn delete(&self, files: &[(String, String)]) {
        for (folder, name) in files {
            let path = self.0.join(folder).join(name);
            if let Err(error) = fs::remove_file(&path)
                && error.kind() != io::ErrorKind::NotFound
            {
                eprintln!("ashlar: {} is not deleted: {error}", path.display());
            }
        }
        let folders: HashSet<_> = files.iter().map(|(folder, _)| folder).collect();
        for folder in folders {
            let _ = fs::remove_dir(self.0.join(folder));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

/// The size of the files in the folders of `dir`.
pub(crate) fn size_of(dir: &Path) -> u64 {
    let files = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten();
    files(dir)
        .flat_map(|folder| files(&folder.path()))
        .filter_map(|file| file.metadata().ok())
        .map(|data| data.len())
        .sum()
}

impl Shared {
    /// The originals of a channel, from its local pages.
    fn originals_of(&self, channel: &Item) -> Result<Vec<Original>, Stop> {
        let slug = channel.slug.as_deref().unwrap_or_default();
        let mut originals = Vec::new();
        for page in 1.. {
            match self.store.raw_page(slug, page).map_err(broken)? {
                Some(raw) => originals.extend(parse(&raw)),
                None => break,
            }
        }
        Ok(originals)
    }

    pub(crate) fn measure_originals(&self) {
        let mut result = Originals {
            on: self.store.originals_are_on().unwrap_or(false),
            complete: self
                .store
                .channels_to_copy(now())
                .is_ok_and(|channels| channels.is_empty()),
            ..Originals::default()
        };
        for channel in self.store.my_channels().unwrap_or_default() {
            for original in self.originals_of(&channel).unwrap_or_default() {
                result.files += 1;
                result.bytes += original.bytes;
            }
        }
        (self.sink)(Event::Originals(result));
    }

    /// Copies the originals of the channels whose blocks are here. Gives the
    /// number of files that the server did not give.
    pub(crate) fn copy_originals(&self, run: u64) -> Result<usize, Stop> {
        let session = self.store.session();
        let mut work = Vec::new();
        for channel in self.store.channels_without_originals().map_err(broken)? {
            self.sync.check(run)?;
            let originals = self.originals_of(&channel)?;
            work.push((channel, originals));
        }
        let total = work.iter().map(|(_, originals)| originals.len()).sum();
        let (mut done, mut missing, mut failures) = (0, 0, 0);
        for (channel, originals) in &work {
            let slug = channel.slug.clone().unwrap_or_default();
            let mut complete = true;
            for original in originals {
                self.sync.check(run)?;
                self.report(
                    run,
                    SyncState::Copies {
                        part: Part::Files,
                        done,
                        total,
                        slug: slug.clone(),
                    },
                );
                match self.copy_original(run, session, channel, original) {
                    Ok(()) => failures = 0,
                    Err(FileError::Gone) => missing += 1,
                    Err(FileError::Stopped) => return Err(Stop::Off),
                    Err(FileError::Disk(error)) => return Err(broken(error)),
                    Err(FileError::Network(error)) => {
                        (missing, failures, complete) = (missing + 1, failures + 1, false);
                        if failures == MAX_FAILURES {
                            let text = format!("Are.na does not give the files: {error}");
                            return Err(Stop::Failed(Error::Other(text)));
                        }
                    }
                }
                done += 1;
            }
            if complete {
                self.store.mark_originals(session, &slug).map_err(broken)?;
            }
        }
        Ok(missing)
    }

    fn copy_original(
        &self,
        run: u64,
        session: u64,
        channel: &Item,
        original: &Original,
    ) -> Result<(), FileError> {
        let database = |error: rusqlite::Error| FileError::Disk(io::Error::other(error));
        let root = &self.originals.0;
        let old = self
            .store
            .original(channel.id, original.block)
            .map_err(database)?;
        if let Some((url, folder, name)) = &old
            && **url == *original.url
            && root.join(folder).join(name).exists()
        {
            return Ok(());
        }
        fs::create_dir_all(root)?;
        // One file at a time, so one name is sufficient. A crash leaves no
        // half file under a real name.
        let part = root.with_file_name("download.part");
        let same = self.store.file_from(&original.url).map_err(database)?;
        let same = same.map(|(folder, name)| root.join(folder).join(name));
        if let Some(same) = same.filter(|path| path.exists()) {
            // The block is in more than one channel.
            fs::copy(same, &part)?;
        } else {
            let free = fs4::available_space(root)?;
            if free < MIN_FREE + original.bytes {
                let text = "the disk has less than 5 GB of free space";
                return Err(FileError::Disk(io::Error::other(text)));
            }
            thread::sleep(self.pace / 4);
            let mut file = File::create(&part)?;
            let goes_on = || self.sync.check(run).is_ok();
            self.client.file(&original.url, &mut file, goes_on)?;
        }
        // Only now: a folder without a file could go to a second channel with
        // the same title.
        let folder = match self.store.folder(channel.id).map_err(database)? {
            Some(folder) => folder,
            None => {
                let title = channel.title.as_deref().and_then(clean);
                let title = title.unwrap_or_else(|| format!("Channel {}", channel.id));
                let folder = free_name(root, &title, "");
                self.store
                    .save_folder(session, channel.id, &folder)
                    .map_err(database)?;
                folder
            }
        };
        let dir = root.join(&folder);
        fs::create_dir_all(&dir)?;
        // A new version of the image takes the place of the old one.
        if let Some((_, folder, name)) = &old {
            let _ = fs::remove_file(root.join(folder).join(name));
        }
        let name = free_name(&dir, &original.name, &original.extension);
        let path = dir.join(&name);
        fs::rename(&part, &path)?;
        mark_as_download(&path);
        let saved =
            self.store
                .save_original(session, channel.id, original.block, &original.url, &name);
        if !matches!(saved, Ok(true)) {
            // After a sign-out, nothing would delete this file.
            let _ = fs::remove_file(&path);
            let _ = fs::remove_dir(&dir);
            let _ = fs::remove_dir(root);
            saved.map_err(database)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_gives_its_original_images_and_files() {
        let json = br#"{"data":[
            {"id":1,"type":"Image","title":"A photo.JPG","image":{"src":"https://x/1","filename":"f.jpg","content_type":"image/jpeg","file_size":100}},
            {"id":2,"type":"Attachment","title":null,"image":{"src":"https://x/preview"},"attachment":{"url":"https://x/2","filename":"My report.pdf","file_extension":"pdf","file_size":null}},
            {"id":3,"type":"Link","title":"L","image":{"src":"https://x/3"}},
            {"id":4,"type":"Image","title":"","image":{"src":"https://x/4","content_type":"image/svg+xml"}},
            {"id":5,"type":"Image","title":"x","image":{"src":"file:///etc/passwd"}},
            {"id":6,"type":"Image","title":"x","image":null},
            {"id":"bad"}
        ]}"#;
        let found = parse(json);
        let names: Vec<_> = found
            .iter()
            .map(|o| (o.block, &*o.name, &*o.extension, o.bytes))
            .collect();
        assert_eq!(
            names,
            [
                (1, "A photo", "jpg", 100),
                (2, "My report", "pdf", 0),
                (4, "Block 4", "svg", 0)
            ]
        );
        assert_eq!(&*found[1].url, "https://x/2");
        assert_eq!(found[1].file_name(), "My report.pdf");
        assert!(found[1].is_document() && !found[2].is_document());
        let media = |extension: &str| {
            let extension = extension.into();
            let file = Original {
                extension,
                ..found[1].clone()
            };
            assert!(file.media().is_none() || file.is_document());
            file.media()
        };
        assert_eq!(media("mp4"), Some(Media::Video));
        assert_eq!(media("webm"), Some(Media::Video));
        assert_eq!(media("mp3"), Some(Media::Sound));
        assert_eq!((media("ogg"), media("opus")), (media("mp3"), media("mp3")));
        assert_eq!((media("pdf"), media("exe"), media("")), (None, None, None));
        assert!(parse(b"no json").is_empty());
    }

    #[test]
    fn a_name_cannot_leave_its_folder() {
        let clean = |text| clean(text).unwrap_or_default();
        assert_eq!(clean("../../etc/passwd"), "etc passwd");
        assert_eq!(clean("..\\..\\a:b"), "a b");
        assert_eq!(clean(".hidden"), "hidden");
        assert_eq!(clean(" a\n b. "), "a b");
        assert_eq!(clean("photo\u{202E}gpj.exe"), "photo gpj.exe");
        assert_eq!(clean("con"), "_con");
        assert_eq!(clean("COM1.txt"), "_COM1.txt");
        assert_eq!(clean("Comics"), "Comics");
        assert_eq!(clean("Čaša – 日本"), "Čaša – 日本");
        assert_eq!(clean("..."), "");
        let long = clean(&"č".repeat(500));
        assert!(long.len() <= MAX_NAME && long.ends_with('č'));
    }

    #[test]
    fn a_file_never_replaces_another_one() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(free_name(dir.path(), "a", "jpg"), "a.jpg");
        fs::write(dir.path().join("a.jpg"), "").unwrap();
        fs::write(dir.path().join("a 2.jpg"), "").unwrap();
        assert_eq!(free_name(dir.path(), "a", "jpg"), "a 3.jpg");
        assert_eq!(free_name(dir.path(), "a", ""), "a");
    }
}

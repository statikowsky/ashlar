//! The search in the user's channels. It uses only the local copy, so it
//! needs no network. The texts of all blocks are in memory in a simple form:
//! a search looks at each block, which takes a millisecond for thousands.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use icu_normalizer::DecomposingNormalizerBorrowed;
use serde::Deserialize;

use crate::channel::ChannelState;
use crate::color::{Color, Shares};
use crate::engine::{Engine, Event, Shared};
use crate::film;
use crate::links;
use crate::model::{Item, Kind, Visibility};
use crate::originals::{self, Media};
use crate::queue::Job;
use crate::sight::{Eyes, Print, Sight};
use crate::store::{Store, Version};
use crate::thumbs::ThumbKey;

/// An image has a color if this part of it has the color, in percent.
const ENOUGH: u8 = 20;
/// Images with less than this in common do not look alike. In a test with
/// public photos, 0.55 kept 71 % of those with the same subject, and 6 % of
/// the others. 0.4 kept 45 % of the others.
const ALIKE: f32 = 0.55;
const MOST_ALIKE: usize = 200;
/// A shorter word matches only at the start of another word.
const INSIDE: usize = 3;

/// What the user looks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// Words and filters, for example `poster -red type:gif in:stone`.
    pub text: String,
    pub kind: Option<Type>,
    /// The slug of a channel.
    pub channel: Option<Arc<str>>,
    pub shape: Option<Shape>,
    pub color: Option<Color>,
    /// Images that look like the image of this block.
    pub like: Option<Arc<Item>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    /// This includes the GIFs.
    Image,
    Gif,
    Video,
    Sound,
    File,
    Link,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Wide,
    Tall,
    Square,
}

/// The blocks that match, the best one first.
#[derive(Default)]
pub struct Results {
    pub list: ChannelState,
    /// Where each block of `list` is.
    pub places: Vec<Place>,
    /// The number of channels that have them.
    pub channels: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub kind: Type,
    pub slug: Arc<str>,
    pub page: u32,
    /// The title of the channel.
    pub channel: Arc<str>,
    pub visibility: Visibility,
    /// The number of other channels where the block matches too.
    pub others: usize,
}

impl Query {
    /// True when all blocks match.
    pub fn is_empty(&self) -> bool {
        self.parts().is_empty() && self.like.is_none()
    }

    /// The best match is first, and not the newest one.
    pub fn has_words(&self) -> bool {
        let word = |part: &Part| !part.not && matches!(part.test, Test::Word(_));
        self.parts().iter().any(word)
    }

    pub fn has_color(&self) -> bool {
        let color = |part: &Part| !part.not && matches!(part.test, Test::Color(_));
        self.parts().iter().any(color)
    }

    fn parts(&self) -> Vec<Part> {
        let mut parts = parse(&self.text);
        let tests = [
            self.kind.map(Test::Kind),
            self.channel.clone().map(Test::Slug),
            self.shape.map(|shape| Test::Shape(vec![shape])),
            self.color.map(|color| Test::Color(vec![color])),
        ];
        let tests = tests.into_iter().flatten();
        parts.extend(tests.map(|test| Part { test, not: false }));
        parts
    }
}

impl Type {
    const ALL: [Self; 7] = [
        Self::Image,
        Self::Gif,
        Self::Video,
        Self::Sound,
        Self::File,
        Self::Link,
        Self::Text,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Gif => "gif",
            Self::Video => "video",
            Self::Sound => "sound",
            Self::File => "file",
            Self::Link => "link",
            Self::Text => "text",
        }
    }

    fn includes(self, other: Self) -> bool {
        self == other || (self, other) == (Self::Image, Self::Gif)
    }
}

impl Shape {
    const ALL: [Self; 3] = [Self::Wide, Self::Tall, Self::Square];

    fn name(self) -> &'static str {
        match self {
            Self::Wide => "wide",
            Self::Tall => "tall",
            Self::Square => "square",
        }
    }

    fn of(aspect: f32) -> Self {
        match aspect {
            1.12.. => Self::Wide,
            ..0.89 => Self::Tall,
            _ => Self::Square,
        }
    }
}

// The query.

#[derive(Debug, PartialEq)]
struct Part {
    test: Test,
    /// The block must not match.
    not: bool,
}

#[derive(Debug, PartialEq)]
enum Test {
    /// A word, or some words together.
    Word(String),
    Kind(Type),
    /// A type that starts with this text, or the extension of a file.
    KindName(String),
    /// A part of the title of a channel.
    Channel(String),
    Slug(Arc<str>),
    By(String),
    Site(String),
    /// One of these; the text can fit more than one name.
    Shape(Vec<Shape>),
    Color(Vec<Color>),
    /// The time as in [`time`].
    After(u64),
    Before(u64),
}

/// Reads `poster -"dry wall" type:gif`. A filter without a value is a filter
/// that the user still writes, so it does nothing.
fn parse(text: &str) -> Vec<Part> {
    let text = fold(text);
    let mut rest = text.trim_start();
    let mut parts = Vec::new();
    while !rest.is_empty() {
        let not = rest.starts_with('-');
        rest = rest.strip_prefix('-').unwrap_or(rest);
        let key = rest
            .split_once(':')
            .map(|(key, _)| key)
            .filter(|key| test(key, "").is_some());
        if let Some(key) = key {
            rest = &rest[key.len() + 1..];
        }
        let value;
        (value, rest) = match rest.strip_prefix('"') {
            Some(quote) => quote.split_once('"').unwrap_or((quote, "")),
            None => rest.split_once(' ').unwrap_or((rest, "")),
        };
        let value = value.trim();
        rest = rest.trim_start();
        if !value.is_empty() {
            let test = key.and_then(|key| test(key, value));
            let test = test.unwrap_or_else(|| Test::Word(value.into()));
            parts.push(Part { test, not });
        }
    }
    parts
}

fn test(key: &str, value: &str) -> Option<Test> {
    let text = value.to_owned();
    Some(match key {
        "type" => Test::KindName(text),
        "in" => Test::Channel(text),
        "by" => Test::By(text),
        "site" => Test::Site(text),
        "shape" => {
            let fits = |shape: &Shape| shape.name().starts_with(value);
            Test::Shape(Shape::ALL.into_iter().filter(fits).collect())
        }
        "color" | "colour" => {
            let value = if value == "gray" { "grey" } else { value };
            let fits = |color: &Color| color.name().starts_with(value);
            Test::Color(Color::ALL.into_iter().filter(fits).collect())
        }
        "after" => Test::After(time(value)),
        "before" => Test::Before(time(value)),
        _ => return None,
    })
}

/// The digits of a date and a time as one number: "2026-05" is
/// 20260500000000, which is less than each moment in May 2026.
fn time(text: &str) -> u64 {
    let digits = text.bytes().filter(u8::is_ascii_digit).map(u64::from);
    digits
        .map(|digit| digit - u64::from(b'0'))
        .chain(std::iter::repeat(0))
        .take(14)
        .fold(0, |sum, digit| sum * 10 + digit)
}

/// Lower case, without accents, and with single spaces: "Čaša" and "casa" are
/// the same for a search.
fn fold(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let decomposed = DecomposingNormalizerBorrowed::new_nfd().normalize_iter(text.chars());
    let mut simple = String::with_capacity(text.len());
    for char in decomposed.filter(|char| !('\u{300}'..='\u{36F}').contains(char)) {
        match char {
            'đ' | 'Đ' | 'ð' | 'Ð' => simple.push('d'),
            'ł' | 'Ł' => simple.push('l'),
            'ø' | 'Ø' => simple.push('o'),
            'ı' => simple.push('i'),
            'æ' | 'Æ' => simple.push_str("ae"),
            'œ' | 'Œ' => simple.push_str("oe"),
            'ß' => simple.push_str("ss"),
            '‘' | '’' => simple.push('\''),
            '“' | '”' | '„' => simple.push('"'),
            char => simple.extend(char.to_lowercase()),
        }
    }
    simple
}

// The blocks.

/// What a search knows about one block in one channel. All texts have the
/// form of [`fold`].
struct Entry {
    item: Arc<Item>,
    image: Option<ThumbKey>,
    title: String,
    /// The description and the other texts that somebody wrote.
    words: String,
    /// The file name and the address. A part of a word in them is noise.
    names: String,
    site: String,
    by: String,
    kind: Type,
    extension: String,
    /// See [`time`].
    added: u64,
    colors: Shares,
}

#[derive(Deserialize)]
struct WirePage {
    data: Vec<Wire>,
}

#[derive(Default, Deserialize)]
struct Wire {
    description: Option<WireText>,
    content: Option<WireText>,
    source: Option<WireSource>,
    embed: Option<WireEmbed>,
    image: Option<WireImage>,
    attachment: Option<originals::WireFile>,
    user: Option<WireName>,
    connection: Option<WireConnection>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct WireText {
    plain: Option<String>,
}

#[derive(Deserialize)]
struct WireSource {
    url: Option<String>,
    title: Option<String>,
    provider: Option<WireName>,
}

#[derive(Deserialize)]
struct WireEmbed {
    #[serde(rename = "type")]
    kind: Option<String>,
    source_url: Option<String>,
    author_name: Option<String>,
}

#[derive(Deserialize)]
struct WireImage {
    blurhash: Option<String>,
    alt_text: Option<String>,
    #[serde(flatten)]
    file: originals::WireFile,
}

#[derive(Deserialize)]
struct WireName {
    name: Option<String>,
}

#[derive(Deserialize)]
struct WireConnection {
    connected_at: Option<String>,
    connected_by: Option<WireName>,
}

/// The details of the blocks of a page, in the order of the page. One block
/// with an unknown form must not hide the others.
fn details(raw: &[u8]) -> Vec<Wire> {
    #[derive(Deserialize)]
    struct Values {
        data: Vec<serde_json::Value>,
    }
    if let Ok(page) = serde_json::from_slice::<WirePage>(raw) {
        return page.data;
    }
    let values = serde_json::from_slice::<Values>(raw).map(|page| page.data);
    let parse = |value| serde_json::from_value(value).unwrap_or_default();
    values.unwrap_or_default().into_iter().map(parse).collect()
}

impl Entry {
    fn new(item: Item, wire: Wire) -> Option<Self> {
        let source = wire.source.as_ref();
        let embed = wire.embed.as_ref();
        let url = source
            .and_then(|source| source.url.as_deref())
            .or(embed.and_then(|embed| embed.source_url.as_deref()))
            .unwrap_or_default();
        let provider = source
            .and_then(|source| source.provider.as_ref()?.name.as_deref())
            .unwrap_or_default();
        let image = wire.image.as_ref();
        let file = match item.kind {
            Kind::Attachment => wire.attachment.as_ref(),
            Kind::Image => image.map(|image| &image.file),
            _ => None,
        };
        let extension = file.map(originals::extension).unwrap_or_default();
        let kind = match item.kind {
            Kind::Channel | Kind::Other => return None,
            Kind::Text => Type::Text,
            Kind::Image if extension == "gif" => Type::Gif,
            Kind::Image => Type::Image,
            Kind::Attachment => match originals::media_of(&extension) {
                Some(Media::Sound) => Type::Sound,
                Some(_) => Type::Video,
                None => Type::File,
            },
            Kind::Link | Kind::Embed => {
                let video = embed.is_some_and(|embed| embed.kind.as_deref() == Some("video"));
                if is_sound(links::host(url)) {
                    Type::Sound
                } else if video || film::film(url, None).is_some() {
                    Type::Video
                } else {
                    Type::Link
                }
            }
        };
        let text = |text: &Option<WireText>| text.as_ref()?.plain.clone();
        let texts = [
            text(&wire.description),
            text(&wire.content),
            source.and_then(|source| source.title.clone()),
            image.and_then(|image| image.alt_text.clone()),
            embed.and_then(|embed| embed.author_name.clone()),
        ];
        let texts: Vec<String> = texts.into_iter().flatten().collect();
        let name = file.and_then(|file| file.filename.as_deref());
        let (by, at) = match wire.connection {
            Some(connection) => (connection.connected_by, connection.connected_at),
            None => (None, None),
        };
        let by = by.or(wire.user).and_then(|user| user.name);
        let blurhash = image.and_then(|image| image.blurhash.as_deref());
        Some(Self {
            title: fold(item.title.as_deref().unwrap_or_default()),
            words: fold(&texts.join("\n")),
            names: fold(&[name.unwrap_or_default(), url, provider].join(" ")),
            site: fold(&format!("{} {provider}", links::host(url))),
            by: fold(&by.unwrap_or_default()),
            kind,
            extension,
            added: time(&at.or(wire.created_at).unwrap_or_default()),
            colors: blurhash.and_then(Shares::from_blurhash).unwrap_or_default(),
            image: item.thumb.as_ref().map(|thumb| ThumbKey::new(&thumb.url)),
            item: Arc::new(item),
        })
    }

    /// How well a word matches; a smaller number is better. `seen` are the
    /// words in the image.
    fn rank(&self, word: &str, seen: &str) -> Option<u32> {
        let inside = word.chars().count() >= INSIDE;
        match (find(&self.title, word), find(&self.words, word)) {
            (Some(true), _) => Some(0),
            (Some(false), _) if inside => Some(1),
            (_, Some(true)) => Some(2),
            _ if find(&self.names, word) == Some(true) => Some(3),
            _ if find(seen, word) == Some(true) => Some(4),
            (_, Some(false)) if inside => Some(5),
            _ => None,
        }
    }

    fn fits(&self, test: &Test, channel: &Channel, seen: &str) -> bool {
        match test {
            Test::Word(word) => self.rank(word, seen).is_some(),
            Test::Kind(kind) => kind.includes(self.kind),
            Test::KindName(name) => {
                let one = name.strip_suffix('s').unwrap_or(name);
                let mut kinds = Type::ALL.into_iter();
                *name == self.extension
                    || kinds.any(|kind| kind.name().starts_with(one) && kind.includes(self.kind))
            }
            Test::Channel(title) => find(&channel.simple, title).is_some(),
            Test::Slug(slug) => *slug == channel.slug,
            Test::By(name) => find(&self.by, name) == Some(true),
            Test::Site(site) => find(&self.site, site) == Some(true),
            Test::Shape(shapes) => {
                let thumb = self.item.thumb.as_ref();
                thumb.is_some_and(|thumb| shapes.contains(&Shape::of(thumb.aspect)))
            }
            Test::Color(colors) => self.share(colors) >= ENOUGH,
            Test::After(time) => self.added >= *time,
            Test::Before(time) => self.added < *time,
        }
    }

    fn share(&self, colors: &[Color]) -> u8 {
        let shares = colors.iter().map(|&color| self.colors.of(color));
        shares.max().unwrap_or(0)
    }

    /// The rank of all words together and the share of the colors, if the
    /// block matches.
    fn matches(&self, parts: &[Part], channel: &Channel, seen: &str) -> Option<(u32, Reverse<u8>)> {
        let (mut rank, mut share) = (0, 100);
        for part in parts {
            match &part.test {
                Test::Word(word) if !part.not => rank += self.rank(word, seen)?,
                test if self.fits(test, channel, seen) == part.not => return None,
                Test::Color(colors) if !part.not => share = share.min(self.share(colors)),
                _ => {}
            }
        }
        Some((rank, Reverse(share)))
    }
}

/// These pages play a sound and no video.
fn is_sound(host: &str) -> bool {
    [
        "soundcloud.com",
        "bandcamp.com",
        "mixcloud.com",
        "spotify.com",
    ]
    .iter()
    .any(|site| {
        host.strip_suffix(site)
            .is_some_and(|start| start.is_empty() || start.ends_with('.'))
    })
}

/// `Some(true)` when `word` is at the start of a word of `text`, and
/// `Some(false)` when it is only inside of one.
fn find(text: &str, word: &str) -> Option<bool> {
    let mut inside = None;
    for (at, _) in text.match_indices(word) {
        if !text[..at].ends_with(char::is_alphanumeric) {
            return Some(true);
        }
        inside = Some(false);
    }
    inside
}

// The index.

struct Channel {
    slug: Arc<str>,
    title: Arc<str>,
    /// The title as in [`fold`].
    simple: String,
    visibility: Visibility,
    pages: Vec<Page>,
}

struct Page {
    number: u32,
    version: Version,
    entries: Vec<Entry>,
}

/// The blocks of the user's channels, as the database had them last.
#[derive(Default)]
pub(crate) struct Index {
    changes: Option<u64>,
    channels: Vec<Channel>,
    /// The tables with the prints and the words are in memory.
    has_sights: bool,
    /// `None` is an image that the system cannot read.
    prints: HashMap<ThumbKey, Option<Print>>,
    words: HashMap<ThumbKey, String>,
}

impl Index {
    pub(crate) fn print(&self, key: ThumbKey) -> Option<Option<Print>> {
        self.prints.get(&key).cloned()
    }

    pub(crate) fn put_print(&mut self, key: ThumbKey, print: Option<Print>) {
        self.prints.insert(key, print);
    }

    pub(crate) fn put_words(&mut self, key: ThumbKey, words: &str) {
        self.words.insert(key, fold(words));
    }

    pub(crate) fn knows(&self, sight: Sight, key: ThumbKey) -> bool {
        match sight {
            Sight::Alike => self.prints.contains_key(&key),
            Sight::Words => self.words.contains_key(&key),
        }
    }

    pub(crate) fn forget(&mut self, sight: Sight) {
        match sight {
            Sight::Alike => self.prints.clear(),
            Sight::Words => self.words.clear(),
        }
    }

    /// Forgets the images that are not in `keep`, and gives them.
    pub(crate) fn forget_others(&mut self, keep: &HashSet<ThumbKey>) -> HashSet<ThumbKey> {
        let old = |key: &ThumbKey| !keep.contains(key);
        let mut others: HashSet<_> = self
            .prints
            .extract_if(|key, _| old(key))
            .map(|(key, _)| key)
            .collect();
        others.extend(self.words.extract_if(|key, _| old(key)).map(|(key, _)| key));
        others
    }

    /// Each image of the user's channels once.
    pub(crate) fn images(&self) -> Vec<ThumbKey> {
        let pages = self.channels.iter().flat_map(|channel| &channel.pages);
        let entries = pages.flat_map(|page| &page.entries);
        let mut known = HashSet::new();
        let images = entries.filter_map(|entry| entry.image);
        images.filter(|image| known.insert(*image)).collect()
    }

    /// Reads the pages that changed. With `eyes`, the first call also reads
    /// what the system found in the images.
    pub(crate) fn refresh(
        &mut self,
        store: &Store,
        eyes: Option<&dyn Eyes>,
    ) -> rusqlite::Result<()> {
        if let Some(eyes) = eyes.filter(|_| !self.has_sights) {
            for (key, print) in store.prints(eyes.version())? {
                self.put_print(key, Print::from_bytes(&print));
            }
            for (key, words) in store.words()? {
                self.put_words(key, &words);
            }
            self.has_sights = true;
        }
        // First this number: a page that changes from now on is new later.
        let changes = Some(store.changes());
        if self.changes == changes {
            return Ok(());
        }
        let mut versions = store.versions()?;
        let old = std::mem::take(&mut self.channels).into_iter();
        let mut old: HashMap<_, _> = old.map(|channel| (channel.slug, channel.pages)).collect();
        for channel in store.my_channels()? {
            let Some(slug) = channel.slug else { continue };
            let title = channel.title.unwrap_or_else(|| slug.clone());
            let mut known = old.remove(&slug).unwrap_or_default();
            let mut pages = Vec::new();
            for (number, version) in versions.remove(&*slug).unwrap_or_default() {
                let same = |page: &Page| (page.number, &page.version) == (number, &version);
                pages.push(match known.iter().position(same) {
                    Some(place) => known.swap_remove(place),
                    None => Page {
                        number,
                        version,
                        entries: entries(store, &slug, number)?,
                    },
                });
            }
            self.channels.push(Channel {
                simple: fold(&title),
                visibility: channel.visibility,
                slug,
                title,
                pages,
            });
        }
        self.changes = changes;
        Ok(())
    }

    /// `like` is the print of the image in the query.
    pub(crate) fn find(&self, query: &Query, like: Option<&Print>) -> Results {
        let parts = query.parts();
        let itself = query.like.as_ref().and_then(|item| item.thumb.as_ref());
        let itself = itself.map(|thumb| ThumbKey::new(&thumb.url));
        // Zero is the same image.
        let distance = |entry: &Entry| {
            let image = entry.image.filter(|image| Some(*image) != itself)?;
            let alike = self.prints.get(&image)?.as_ref()?.alike(like?);
            (alike >= ALIKE).then_some(((1.0 - alike.min(1.0)) * 1000.0) as u32)
        };
        let mut found = Vec::new();
        for channel in &self.channels {
            for page in &channel.pages {
                for entry in &page.entries {
                    let seen = entry.image.and_then(|image| self.words.get(&image));
                    let seen = seen.map_or("", String::as_str);
                    let Some(mut rank) = entry.matches(&parts, channel, seen) else {
                        continue;
                    };
                    if query.like.is_some() {
                        let Some(distance) = distance(entry) else {
                            continue;
                        };
                        rank.0 = distance;
                    }
                    found.push((rank, entry, channel, page.number));
                }
            }
        }
        found.sort_unstable_by_key(|(rank, entry, ..)| {
            (*rank, Reverse(entry.added), Reverse(entry.item.id))
        });
        if query.like.is_some() {
            found.truncate(MOST_ALIKE);
        }
        let mut channels = HashSet::new();
        // A block can be in more than one channel, but it shows once.
        let mut known: HashMap<u64, usize> = HashMap::with_capacity(found.len());
        let (mut list, mut places) = (Vec::new(), Vec::<Place>::new());
        for (_, entry, channel, page) in found {
            channels.insert(&channel.slug);
            if let Some(&index) = known.get(&entry.item.id) {
                let place = &mut places[index];
                place.others += usize::from(place.slug != channel.slug);
                continue;
            }
            known.insert(entry.item.id, places.len());
            list.push(entry.item.clone());
            places.push(Place {
                kind: entry.kind,
                slug: channel.slug.clone(),
                page,
                channel: channel.title.clone(),
                visibility: channel.visibility,
                others: 0,
            });
        }
        Results {
            list: ChannelState::of(list),
            places,
            channels: channels.len(),
        }
    }
}

fn entries(store: &Store, slug: &str, page: u32) -> rusqlite::Result<Vec<Entry>> {
    let Some((items, raw)) = store.contents(slug, page)? else {
        return Ok(Vec::new());
    };
    let details = raw.map(|raw| details(&raw)).unwrap_or_default();
    let details = details
        .into_iter()
        .map(Some)
        .chain(std::iter::repeat_with(|| None));
    let entries = items.into_iter().zip(details);
    Ok(entries
        .filter_map(|(item, details)| Entry::new(item, details.unwrap_or_default()))
        .collect())
}

// The engine.

#[derive(Clone)]
pub(crate) struct SearchJob {
    number: u64,
    query: Query,
}

impl Job for SearchJob {
    type Key = u64;
    fn key(&self) -> u64 {
        self.number
    }
}

impl Engine {
    /// Looks for blocks in the user's channels. [`Event::Results`] has the
    /// number that this gives. A new search replaces the one before it.
    pub fn search(&self, query: Query) -> u64 {
        let number = self.searches.fetch_add(1, Ordering::Relaxed) + 1;
        self.shared
            .searches
            .replace(vec![SearchJob { number, query }]);
        number
    }
}

impl Shared {
    pub(crate) fn work_on_searches(&self) {
        loop {
            let SearchJob { number, query } = self.searches.next(0);
            if let Err(error) = self.index().refresh(&self.store, self.eyes.as_deref()) {
                eprintln!("ashlar: the search has old data: {error}");
            }
            let like = query.like.as_ref().and_then(|item| item.thumb.as_ref());
            let like = like.and_then(|thumb| self.print_of(&thumb.url));
            let results = self.index().find(&query, like.as_ref());
            self.searches.finish(number);
            (self.sink)(Event::Results { number, results });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_page;
    use crate::store::{CachedPage, MY_CHANNELS};

    fn word(text: &str) -> Part {
        Part {
            test: Test::Word(text.into()),
            not: false,
        }
    }

    #[test]
    fn a_query_has_words_and_filters() {
        assert_eq!(parse("  Dry  WALL "), [word("dry"), word("wall")]);
        let not = |test| Part { test, not: true };
        assert_eq!(
            parse("\"dry wall\" -\"a b\" -c"),
            [
                word("dry wall"),
                not(Test::Word("a b".into())),
                not(Test::Word("c".into()))
            ]
        );
        assert_eq!(
            parse("in:\"Walls and\" -type:GIF"),
            [
                Part {
                    test: Test::Channel("walls and".into()),
                    not: false
                },
                not(Test::KindName("gif".into()))
            ]
        );
        assert_eq!(
            parse("https://x.org/a 4:3"),
            [word("https://x.org/a"), word("4:3")]
        );
        // The user still writes these.
        for text in ["", " ", "-", "type:", "-in:", "\"", "in:\"", "after: "] {
            assert_eq!(parse(text), [], "{text}");
        }
        assert_eq!(parse("\"dry wa"), [word("dry wa")]);
    }

    #[test]
    fn accents_and_the_case_do_not_matter() {
        assert_eq!(fold("Čaša\n đ ŁØ"), "casa d lo");
        assert_eq!(fold("“Straße” ’n"), "\"strasse\" 'n");
        assert_eq!(fold("ÉCOLE"), fold("e\u{301}cole"));
        assert_eq!(fold("石 Ж"), "石 ж");
    }

    #[test]
    fn a_short_date_is_the_start_of_its_time() {
        assert_eq!(time("2026-05"), 20_260_500_000_000);
        assert_eq!(time("2026-05-12T10:03:09.000Z"), 20_260_512_100_309);
        assert!(time("2026-05-01") > time("2026-05"));
        assert_eq!(time("may"), 0);
    }

    const BLURHASH: &str = "LEHV6nWB2yk8pyo0adR*.7kCMdnj";

    /// A store with three channels; the block 3 is in two of them.
    fn store() -> Store {
        let store = Store::in_memory().unwrap();
        save(
            &store,
            MY_CHANNELS,
            r#"{"id":1,"type":"Channel","slug":"stone","title":"Stone","visibility":"private"},
               {"id":2,"type":"Channel","slug":"walls","title":"Walls and Čaše"},
               {"id":3,"type":"Channel","slug":"empty","title":"Empty"}"#,
        );
        save(
            &store,
            "stone",
            &format!(
                r#"{{"id":1,"type":"Image","title":"Dry wall","image":{{"src":"https://i.org/a.jpg","filename":"ridge.jpg",
                    "blurhash":"{BLURHASH}","small":{{"src":"s","width":400,"height":200}}}},
                    "connection":{{"connected_at":"2026-05-12T10:00:00Z","connected_by":{{"name":"Ana Horvat"}}}}}},
                {{"id":2,"type":"Text","title":"Notes","content":{{"plain":"A wall of dry stone.\nUse no mortar."}},
                    "created_at":"2025-01-02T00:00:00Z","user":{{"name":"Eva"}}}},
                {{"id":3,"type":"Embed","title":"Cutting","source":{{"url":"https://www.youtube.com/watch?v=aaaaaaaaaaa",
                    "title":"How to cut","provider":{{"name":"YouTube"}}}},
                    "connection":{{"connected_at":"2026-06-01T00:00:00Z","connected_by":{{"name":"Ana Horvat"}}}}}},
                {{"id":9,"type":"Channel","slug":"q","title":"Dry quarries"}},
                {{"id":4,"type":"Image","title":"Spin","image":{{"src":"https://i.org/b.gif","filename":"b.gif",
                    "small":{{"src":"s","width":200,"height":400}}}}}}"#
            ),
        );
        save(
            &store,
            "walls",
            r#"{"id":3,"type":"Embed","title":"Cutting","source":{"url":"https://www.youtube.com/watch?v=aaaaaaaaaaa"},
                    "connection":{"connected_at":"2024-01-01T00:00:00Z","connected_by":{"name":"Eva"}}},
               {"id":5,"type":"Attachment","title":"Drywall guide",
                    "attachment":{"url":"https://i.org/g","filename":"guide.pdf"}},
               {"id":6,"type":"Link","title":null,"source":{"url":"https://example.org/wall/dry"}},
               {"id":10,"type":"Text","title":"Odd","description":7}"#,
        );
        save(
            &store,
            "of-another-user",
            r#"{"id":8,"type":"Text","title":"Dry wall"}"#,
        );
        store
    }

    fn save(store: &Store, slug: &str, blocks: &str) {
        let raw = format!(r#"{{"data":[{blocks}],"meta":{{"total_count":5}}}}"#);
        let (items, total) = parse_page(raw.as_bytes()).unwrap();
        let etag = Some("x".into());
        let page = CachedPage { etag, items, total };
        let session = store.session();
        store
            .save_page(session, slug, 1, &page, raw.as_bytes())
            .unwrap();
    }

    fn index(store: &Store) -> Index {
        let mut index = Index::default();
        index.refresh(store, None).unwrap();
        index
    }

    fn ids(index: &Index, query: &Query) -> Vec<u64> {
        let list = index.find(query, None).list;
        let items = (0..list.len()).filter_map(|index| list.item(index));
        items.map(|item| item.id).collect()
    }

    fn find_text(text: &str) -> Vec<u64> {
        let query = Query {
            text: text.into(),
            ..Query::default()
        };
        ids(&index(&store()), &query)
    }

    #[test]
    fn the_best_match_is_first() {
        // The title, then the text, then the address.
        assert_eq!(find_text("dry wall"), [1, 5, 2, 6]);
        assert_eq!(find_text("\"dry wall\""), [1]);
        assert_eq!(find_text("dry -wall"), [] as [u64; 0]);
        assert_eq!(find_text("guide.pdf"), [5]);
        assert_eq!(find_text("mortar"), [2]);
        // "ll" is only inside of words, and it is short.
        assert_eq!(find_text("ll"), [] as [u64; 0]);
        assert_eq!(find_text("all"), [1, 5, 2]);
        // Without words, the newest one is first. No channel, and nothing
        // from the channels of other people.
        assert_eq!(find_text(""), [3, 1, 2, 10, 6, 5, 4]);
    }

    #[test]
    fn the_filters() {
        for (text, found) in [
            ("type:image", vec![1, 4]),
            ("type:gif", vec![4]),
            ("type:images -type:gif", vec![1]),
            ("type:video", vec![3]),
            ("type:vi", vec![3]),
            ("type:pdf", vec![5]),
            ("type:file", vec![5]),
            ("type:link", vec![6]),
            ("type:x", vec![]),
            ("in:case type:video", vec![3]),
            ("in:stone", vec![3, 1, 2, 4]),
            ("in:\"walls and\"", vec![3, 10, 6, 5]),
            ("by:eva", vec![2, 3]),
            ("by:horvat", vec![3, 1]),
            ("site:youtube", vec![3]),
            ("site:example", vec![6]),
            ("shape:wide", vec![1]),
            ("shape:tall", vec![4]),
            ("after:2026", vec![3, 1]),
            ("after:2026-05 before:2026-06", vec![1]),
            ("dry type:pdf", vec![5]),
        ] {
            assert_eq!(find_text(text), found, "{text}");
        }
    }

    #[test]
    fn the_buttons_do_the_same_as_the_words() {
        let index = index(&store());
        let all = Query::default();
        let ids = |query| ids(&index, &query);
        let kind = Some(Type::Image);
        assert_eq!(
            ids(Query {
                kind,
                ..all.clone()
            }),
            [1, 4]
        );
        let channel = Some("walls".into());
        assert_eq!(
            ids(Query {
                channel,
                ..all.clone()
            }),
            [3, 10, 6, 5]
        );
        let shape = Some(Shape::Tall);
        assert_eq!(
            ids(Query {
                shape,
                ..all.clone()
            }),
            [4]
        );
        let shares = Shares::from_blurhash(BLURHASH).unwrap();
        for color in Color::ALL {
            let query = Query {
                color: Some(color),
                ..all.clone()
            };
            let has = shares.of(color) >= ENOUGH;
            assert_eq!(ids(query), if has { vec![1] } else { vec![] }, "{color:?}");
        }
        assert!(all.is_empty() && !all.has_words());
    }

    #[test]
    fn a_block_in_two_channels_shows_once() {
        let query = Query {
            text: "cutting".into(),
            ..Query::default()
        };
        let results = index(&store()).find(&query, None);
        assert_eq!((results.list.len(), results.places.len()), (1, 1));
        assert_eq!(results.channels, 2);
        let hit = &results.places[0];
        // The newest place.
        assert_eq!((&*hit.slug, &*hit.channel, hit.page), ("stone", "Stone", 1));
        assert_eq!((hit.visibility, hit.others), (Visibility::Private, 1));
    }

    #[test]
    fn the_index_follows_the_store() {
        let store = store();
        let mut index = index(&store);
        let find = |index: &Index, text: &str| {
            let text = text.into();
            ids(
                index,
                &Query {
                    text,
                    ..Query::default()
                },
            )
        };
        assert_eq!(find(&index, "arch"), [] as [u64; 0]);
        save(
            &store,
            "empty",
            r#"{"id":7,"type":"Text","title":"An arch"}"#,
        );
        index.refresh(&store, None).unwrap();
        assert_eq!(find(&index, "arch"), [7]);
        // The same place has other contents now.
        save(
            &store,
            "empty",
            r#"{"id":7,"type":"Text","title":"A gate"}"#,
        );
        index.refresh(&store, None).unwrap();
        assert_eq!(find(&index, "arch"), [] as [u64; 0]);
        assert_eq!(find(&index, "gate"), [7]);
        store.wipe().unwrap();
        index.refresh(&store, None).unwrap();
        assert_eq!(find(&index, ""), [] as [u64; 0]);
    }
}

//! The slim types that the app keeps, and the conversion from the API JSON.
//! The API sends about 10 KB for each block; an [`Item`] keeps what a grid
//! cell needs.

use std::borrow::Cow;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::color;
use crate::links;
use crate::news::News;
use crate::page;
use crate::revise::Texts;

/// The longest text that a grid cell can show, in characters.
const MAX_TEXT: usize = 600;
/// The longest error text of the server that shows, in characters.
const MAX_REASON: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Image,
    Text,
    Link,
    Attachment,
    Embed,
    Channel,
    /// A person or a group.
    Person,
    /// A type that this version does not know.
    Other,
    /// The server makes the block now.
    Pending,
}

/// Who can see a channel, and who can add to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Visibility {
    /// Everybody can see it and add to it.
    #[default]
    Public,
    /// Everybody can see it.
    Closed,
    Private,
}

impl Visibility {
    /// The name in the API.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Closed => "closed",
            Self::Private => "private",
        }
    }
}

/// A channel that has a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Linked {
    pub channel: u64,
    /// The number of the connection, if the server gives it.
    pub connection: Option<u64>,
}

/// The user who signed in. The API also sends the email address; Ashlar does
/// not need it, so it does not keep it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub id: u64,
    pub name: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thumb {
    /// The 800 px version. The server never enlarges, so it can be smaller.
    pub url: Arc<str>,
    /// The mean color (0xRRGGBB), to show before the image arrives.
    pub tint: Option<u32>,
    /// Width divided by height. The placeholder has the shape of the image,
    /// so nothing moves when the image arrives.
    pub aspect: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub kind: Kind,
    pub title: Option<Arc<str>>,
    /// The text of a text block, cut to the length that a cell can show.
    pub text: Option<Arc<str>>,
    pub thumb: Option<Thumb>,
    /// The slug of a channel, or the address of the page of a person.
    pub slug: Option<Arc<str>>,
    /// The owner of a channel.
    pub owner: Option<Arc<str>>,
    /// The number of items in a channel, or of the channels of a person.
    pub count: u32,
    pub visibility: Visibility,
    /// When a channel changed last, as the server writes it.
    #[serde(default)]
    pub updated: Option<Arc<str>>,
    /// The number of the person who added a block. The older local pages do
    /// not have it.
    #[serde(default)]
    pub author: Option<u64>,
    /// What somebody did with it, in the feed and in the notifications.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub news: Option<Arc<News>>,
}

/// Which item this is. A block and a channel can have the same number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub id: u64,
    pub is_channel: bool,
}

/// An item with a number from here on is not on the server.
const DRAFTS: u64 = 1 << 63;

impl Key {
    /// The server does not have this item.
    pub fn is_draft(self) -> bool {
        self.draft_number().is_some()
    }

    /// The number of the addition: see [`Item::draft`].
    pub fn draft_number(self) -> Option<u64> {
        self.id.checked_sub(DRAFTS)
    }

    pub fn block(id: u64) -> Self {
        Self {
            id,
            is_channel: false,
        }
    }
}

impl Item {
    /// An item that the user adds, before the server has it.
    pub fn draft(number: u64, kind: Kind, title: Option<Arc<str>>, text: Option<Arc<str>>) -> Self {
        Self {
            title: title.map(|title| one_line(&title).into()),
            text: text.map(|text| cut(text.trim(), MAX_TEXT).into()),
            ..Self::empty(DRAFTS + number, kind)
        }
    }

    pub(crate) fn empty(id: u64, kind: Kind) -> Self {
        Self {
            id,
            kind,
            title: None,
            text: None,
            thumb: None,
            slug: None,
            owner: None,
            count: 0,
            visibility: Visibility::default(),
            updated: None,
            author: None,
            news: None,
        }
    }

    /// The page that a click opens. A block has none.
    pub fn page(&self) -> Option<&Arc<str>> {
        let has_page = matches!(self.kind, Kind::Channel | Kind::Person);
        self.slug.as_ref().filter(|_| has_page)
    }

    /// True for something that the block view can show.
    pub fn is_block(&self) -> bool {
        !matches!(self.kind, Kind::Channel | Kind::Person) && !self.key().is_draft()
    }

    pub fn key(&self) -> Key {
        Key {
            id: self.id,
            is_channel: self.kind == Kind::Channel,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelInfo {
    pub id: u64,
    pub slug: Arc<str>,
    pub title: Arc<str>,
    pub owner: Arc<str>,
    pub total: usize,
    /// The address of the page of the owner; see [`crate::page`]. The older
    /// local data does not have it.
    #[serde(default)]
    pub home: Option<Arc<str>>,
    /// What a person says about themselves.
    #[serde(default)]
    pub about: Option<Arc<str>>,
}

#[derive(Deserialize)]
struct WireImageVersion {
    src: Option<String>,
    src_2x: Option<String>,
    width: Option<f32>,
    height: Option<f32>,
}

#[derive(Deserialize)]
struct WireImage {
    blurhash: Option<String>,
    small: Option<WireImageVersion>,
}

#[derive(Deserialize)]
struct WireContent {
    plain: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct WireOwner {
    pub name: Option<String>,
    id: Option<u64>,
    #[serde(rename = "type")]
    kind: Option<String>,
    avatar: Option<String>,
    counts: Option<WirePersonCounts>,
}

#[derive(Deserialize)]
struct WirePersonCounts {
    #[serde(default)]
    channels: u32,
}

impl WireOwner {
    /// The address of the page of this person or group.
    pub fn home(&self) -> Option<Arc<str>> {
        Some(page::person(
            self.id?,
            self.kind.as_deref() == Some("Group"),
        ))
    }
}

#[derive(Deserialize)]
struct WireCounts {
    #[serde(default)]
    contents: u32,
}

#[derive(Deserialize)]
struct WireAttachment {
    filename: Option<String>,
}

#[derive(Deserialize)]
struct WireItem {
    id: u64,
    #[serde(rename = "type")]
    kind: String,
    title: Option<String>,
    content: Option<WireContent>,
    image: Option<WireImage>,
    attachment: Option<WireAttachment>,
    slug: Option<String>,
    owner: Option<WireOwner>,
    counts: Option<WireCounts>,
    visibility: Option<String>,
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct WireMe {
    id: u64,
    name: Option<String>,
    counts: Option<WireUnread>,
}

#[derive(Deserialize)]
struct WireUnread {
    notifications: Option<u32>,
}

#[derive(Deserialize)]
struct WireId {
    id: u64,
}

#[derive(Deserialize)]
struct WireLinked {
    id: u64,
    connection: Option<WireId>,
}

#[derive(Deserialize)]
struct WireList<T> {
    data: Vec<T>,
}

#[derive(Deserialize)]
struct WireDetails {
    message: Option<String>,
}

#[derive(Deserialize)]
struct WireError {
    details: Option<WireDetails>,
}

#[derive(Deserialize)]
struct WireMeta {
    total_count: usize,
}

#[derive(Deserialize)]
struct WirePage {
    data: Vec<serde_json::Value>,
    meta: WireMeta,
}

#[derive(Deserialize)]
struct WireChannel {
    id: u64,
    slug: String,
    title: Option<String>,
    owner: Option<WireOwner>,
    counts: Option<WireCounts>,
}

/// The server gives the rows of a page in the opposite order.
pub fn last_changed_first(channels: &mut [Item]) {
    channels.sort_by(|a, b| b.updated.cmp(&a.updated));
}

/// Parses one page of channel contents: the items and the total count. An
/// item that does not parse becomes [`Kind::Other`], so that the items after
/// it keep their positions.
pub fn parse_page(json: &[u8]) -> Result<(Vec<Item>, usize), serde_json::Error> {
    let page: WirePage = serde_json::from_slice(json)?;
    let items = page.data.into_iter().map(parse_item).collect();
    Ok((items, page.meta.total_count))
}

pub fn parse_channel(json: &[u8]) -> Result<ChannelInfo, serde_json::Error> {
    let wire: WireChannel = serde_json::from_slice(json)?;
    Ok(ChannelInfo {
        id: wire.id,
        home: wire.owner.as_ref().and_then(WireOwner::home),
        about: None,
        title: wire.title.unwrap_or_else(|| wire.slug.clone()).into(),
        slug: wire.slug.into(),
        owner: wire.owner.and_then(|o| o.name).unwrap_or_default().into(),
        total: wire.counts.map_or(0, |c| c.contents as usize),
    })
}

/// A person or a group, as the page with this address.
pub(crate) fn parse_person(address: &str, json: &[u8]) -> Result<ChannelInfo, serde_json::Error> {
    #[derive(Deserialize)]
    struct Counts {
        channels: usize,
    }
    #[derive(Deserialize)]
    struct Wire {
        name: Option<String>,
        bio: Option<WireContent>,
        /// The same for a group.
        description: Option<WireContent>,
        counts: Option<Counts>,
    }
    let wire: Wire = serde_json::from_slice(json)?;
    let about = wire.bio.or(wire.description).and_then(|bio| bio.plain);
    let about = about.map(|text| one_line(cut(text.trim(), MAX_TEXT)));
    Ok(ChannelInfo {
        // A channel can have the same number as a person.
        id: 0,
        slug: address.into(),
        title: one_line(&wire.name.unwrap_or_default()).into(),
        owner: "".into(),
        total: wire.counts.map_or(0, |counts| counts.channels),
        home: None,
        about: about.filter(|text| !text.is_empty()).map(Into::into),
    })
}

/// The user, and the number of notifications that they did not read.
pub fn parse_me(json: &[u8]) -> Result<(Account, u32), serde_json::Error> {
    let wire: WireMe = serde_json::from_slice(json)?;
    let account = Account {
        id: wire.id,
        name: wire.name.unwrap_or_default().into(),
    };
    let unread = wire.counts.and_then(|counts| counts.notifications);
    Ok((account, unread.unwrap_or(0)))
}

/// The channels that have a block.
pub fn parse_linked(json: &[u8]) -> Result<Vec<Linked>, serde_json::Error> {
    let list: WireList<WireLinked> = serde_json::from_slice(json)?;
    let linked = list.data.into_iter().map(|channel| Linked {
        channel: channel.id,
        connection: channel.connection.map(|connection| connection.id),
    });
    Ok(linked.collect())
}

/// The answer to a new channel.
pub fn parse_new_channel(json: &[u8]) -> Result<Item, serde_json::Error> {
    let item = parse_item(serde_json::from_slice(json)?);
    if item.kind != Kind::Channel || item.slug.is_none() {
        return Err(serde::de::Error::custom("this is not a channel"));
    }
    Ok(item)
}

/// The answer to a new block.
pub fn parse_new_block(json: &[u8]) -> Result<Item, serde_json::Error> {
    let item = parse_item(serde_json::from_slice(json)?);
    if item.kind == Kind::Channel || item.id == 0 {
        return Err(serde::de::Error::custom("this is not a block"));
    }
    Ok(item)
}

/// Where a file goes.
#[derive(Debug, Deserialize)]
pub struct Place {
    pub upload_url: String,
    pub key: String,
    pub content_type: String,
}

/// The answer to the request for an upload.
pub fn parse_place(json: &[u8]) -> Result<Place, serde_json::Error> {
    #[derive(Deserialize)]
    struct Wire {
        files: Vec<Place>,
    }
    let wire: Wire = serde_json::from_slice(json)?;
    let first = wire.files.into_iter().next();
    first.ok_or_else(|| serde::de::Error::custom("there is no address"))
}

/// An item of a page, with what somebody wrote into it.
pub(crate) struct Written {
    pub item: Item,
    /// The number of the user who connected it.
    pub by: Option<u64>,
    pub source: Option<String>,
    pub markdown: Option<String>,
    pub plain: Option<String>,
}

pub(crate) fn parse_written(json: &[u8]) -> Result<Vec<Written>, serde_json::Error> {
    let page: WirePage = serde_json::from_slice(json)?;
    let written = page.data.into_iter().map(|value| {
        let text = |path: &str| Some(value.pointer(path)?.as_str()?.to_owned());
        let by = value.pointer("/connection/connected_by/id");
        Written {
            by: by.and_then(serde_json::Value::as_u64),
            source: text("/source/url"),
            markdown: text("/content/markdown"),
            plain: text("/content/plain"),
            item: parse_item(value),
        }
    });
    Ok(written.collect())
}

/// The number of a new connection.
pub fn parse_connection(json: &[u8]) -> Result<u64, serde_json::Error> {
    let list: WireList<WireId> = serde_json::from_slice(json)?;
    let first = list.data.first();
    first
        .map(|connection| connection.id)
        .ok_or_else(|| serde::de::Error::custom("there is no connection"))
}

/// The place of a connection in its channel. The one at the top has the
/// highest number.
pub fn parse_position(json: &[u8]) -> Result<u64, serde_json::Error> {
    #[derive(Deserialize)]
    struct Wire {
        position: u64,
    }
    serde_json::from_slice(json).map(|wire: Wire| wire.position)
}

/// A page whose items stay as the server wrote them.
#[derive(Deserialize)]
struct RawPage<'a> {
    #[serde(borrow)]
    data: Vec<&'a RawValue>,
    #[serde(borrow)]
    meta: &'a RawValue,
}

#[derive(Deserialize)]
struct WireKey<'a> {
    id: u64,
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    connection: Option<WireId>,
}

impl WireKey<'_> {
    fn is(&self, item: Key) -> bool {
        // A person can have the same number as a block.
        let is_person = is_person(&self.kind);
        self.id == item.id && (self.kind == "Channel") == item.is_channel && !is_person
    }
}

/// The number of the connection of an item, from the JSON of its page.
pub(crate) fn find_connection(page: &[u8], item: Key) -> Option<u64> {
    let page: RawPage = serde_json::from_slice(page).ok()?;
    let items = page.data.iter();
    let mut items = items.filter_map(|json| serde_json::from_str::<WireKey>(json.get()).ok());
    Some(items.find(|other| other.is(item))?.connection?.id)
}

/// The JSON of a page without one of its items.
pub(crate) fn without(page: &[u8], item: Key) -> Option<Vec<u8>> {
    let mut page: RawPage = serde_json::from_slice(page).ok()?;
    let stays = |json: &&RawValue| {
        let other = serde_json::from_str::<WireKey>(json.get());
        other.map_or(true, |other| !other.is(item))
    };
    page.data.retain(stays);
    let items: Vec<_> = page.data.iter().map(|json| json.get()).collect();
    let (items, meta) = (items.join(","), page.meta);
    Some(format!(r#"{{"data":[{items}],"meta":{meta}}}"#).into_bytes())
}

/// The page with the new state of one of its items. The connection of the item
/// is only in the page.
pub(crate) fn with(page: &[u8], item: Key, new: &[u8]) -> Option<Vec<u8>> {
    let mut page: Value = serde_json::from_slice(page).ok()?;
    let new: serde_json::Map<String, Value> = serde_json::from_slice(new).ok()?;
    for json in page.get_mut("data")?.as_array_mut()? {
        let is_channel = json["type"] == "Channel";
        if json["id"] == item.id && is_channel == item.is_channel {
            let fields = new.iter().filter(|(name, _)| *name != "connection");
            let old = json.as_object_mut()?;
            old.extend(fields.map(|(name, value)| (name.clone(), value.clone())));
        }
    }
    serde_json::to_vec(&page).ok()
}

/// The texts of an item, as its owner wrote them.
pub(crate) fn parse_texts(json: &[u8]) -> Result<Texts, serde_json::Error> {
    let json: Value = serde_json::from_slice(json)?;
    let text = |path: &str| json.pointer(path).and_then(Value::as_str);
    let can = |what: &str| json["can"][what].as_bool();
    let is_text = json["type"] == "Text";
    Ok(Texts {
        title: text("/title").unwrap_or_default().into(),
        description: text("/description/markdown").unwrap_or_default().into(),
        text: text("/content/markdown")
            .filter(|_| is_text)
            .map(str::to_owned),
        // Without an answer to this, the server says it after the change.
        is_own: can("manage").or(can("update")).unwrap_or(true),
    })
}

/// Why the server refused a change, in its own words.
pub fn parse_reason(json: &[u8]) -> Option<String> {
    let error: WireError = serde_json::from_slice(json).ok()?;
    let text = one_line(&error.details?.message?);
    (!text.is_empty()).then(|| cut(&text, MAX_REASON).to_owned())
}

pub(crate) fn is_person(kind: &str) -> bool {
    matches!(kind, "User" | "Group")
}

/// A person or a group as an item, and its JSON.
pub(crate) fn person_item(person: &WireOwner) -> Option<(Item, String)> {
    let home = person.home()?;
    let avatar = person.avatar.as_deref().filter(|url| links::is_web(url));
    let item = Item {
        title: person.name.as_deref().map(|name| one_line(name).into()),
        thumb: avatar.map(|url| Thumb {
            url: url.into(),
            tint: None,
            aspect: 1.0,
        }),
        slug: Some(home),
        count: person.counts.as_ref().map_or(0, |counts| counts.channels),
        ..Item::empty(person.id?, Kind::Person)
    };
    Some((item, "{}".into()))
}

/// One item, as the server wrote it.
pub(crate) fn parse_one(json: &str) -> Result<Item, serde_json::Error> {
    serde_json::from_str(json).map(parse_item)
}

pub(crate) fn kind_of(name: &str) -> Kind {
    match name {
        "Image" => Kind::Image,
        "Text" => Kind::Text,
        "Link" => Kind::Link,
        "Attachment" => Kind::Attachment,
        "Embed" => Kind::Embed,
        "Channel" => Kind::Channel,
        _ if is_person(name) => Kind::Person,
        "PendingBlock" => Kind::Pending,
        _ => Kind::Other,
    }
}

fn parse_item(value: serde_json::Value) -> Item {
    let id = value.get("id").and_then(|id| id.as_u64()).unwrap_or(0);
    let author = value.pointer("/user/id").and_then(|id| id.as_u64());
    if value["type"].as_str().is_some_and(is_person) {
        let person = serde_json::from_value::<WireOwner>(value).ok();
        let person = person.as_ref().and_then(person_item);
        return person.map_or(Item::empty(id, Kind::Other), |(person, _)| person);
    }
    let Ok(wire) = serde_json::from_value::<WireItem>(value) else {
        return Item::empty(id, Kind::Other);
    };
    let kind = kind_of(&wire.kind);
    let thumb = wire.image.and_then(|image| {
        let small = image.small?;
        let aspect = match (small.width, small.height) {
            (Some(width), Some(height)) if width > 0.0 && height > 0.0 => width / height,
            _ => 1.0,
        };
        Some(Thumb {
            aspect,
            url: small.src_2x.or(small.src)?.into(),
            tint: image.blurhash.as_deref().and_then(color::mean),
        })
    });
    let title = wire
        .title
        .or_else(|| wire.attachment.and_then(|a| a.filename))
        .filter(|title| !title.trim().is_empty());
    Item {
        id: wire.id,
        kind,
        title: title.map(|title| one_line(&title).into()),
        text: wire
            .content
            .and_then(|content| content.plain)
            .filter(|text| !text.trim().is_empty())
            .map(|text| cut(text.trim(), MAX_TEXT).into()),
        thumb,
        slug: wire.slug.map(Into::into),
        owner: wire.owner.and_then(|o| o.name).map(Into::into),
        count: wire.counts.map_or(0, |c| c.contents),
        visibility: match wire.visibility.as_deref() {
            Some("private") => Visibility::Private,
            Some("closed") => Visibility::Closed,
            _ => Visibility::Public,
        },
        updated: (kind == Kind::Channel)
            .then_some(wire.updated_at)
            .flatten()
            .map(Into::into),
        author,
        news: None,
    }
}

/// The caption is one line, and a line break in it would add a second one.
pub(crate) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first `max` characters of `text`.
pub(crate) fn cut(text: &str, max: usize) -> &str {
    text.char_indices()
        .nth(max)
        .map_or(text, |(end, _)| &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_changed_channel_is_the_first_one() {
        let row = |id: u64, time: &str| {
            format!(r#"{{"id":{id},"type":"Channel","slug":"c{id}","updated_at":"{time}"}}"#)
        };
        let rows = [
            row(1, "2026-04-02T14:35:24Z"),
            row(2, "2026-12-29T17:09:59Z"),
            row(3, "2026-12-29T17:25:30Z"),
        ];
        let json = format!(
            r#"{{"data":[{}],"meta":{{"total_count":3}}}}"#,
            rows.join(",")
        );
        let (mut channels, _) = parse_page(json.as_bytes()).unwrap();
        last_changed_first(&mut channels);
        assert_eq!(channels.iter().map(|c| c.id).collect::<Vec<_>>(), [3, 2, 1]);
    }

    #[test]
    fn a_page_keeps_the_position_of_a_bad_item() {
        let json = br#"{"data":[
            {"id":1,"type":"Image","title":" A\n b ","image":{"blurhash":"LEHV6nWB2yk8pyo0adR*.7kCMdnj","small":{"src":"s","src_2x":"s2","width":400,"height":200}}},
            {"id":2,"type":7},
            {"id":3,"type":"Channel","slug":"c","title":"C","owner":{"name":"O"},"counts":{"contents":9},"visibility":"private","updated_at":"2026"},
            {"id":4,"type":"Text","title":"","content":{"plain":" hello "}},
            {"id":5,"type":"Link","image":null,"content":null}
        ],"meta":{"total_count":128}}"#;
        let (items, total) = parse_page(json).unwrap();
        assert_eq!((items.len(), total), (5, 128));
        assert_eq!(items[0].title.as_deref(), Some("A b"));
        let thumb = items[0].thumb.as_ref().unwrap();
        assert_eq!((&*thumb.url, thumb.tint.is_some()), ("s2", true));
        assert_eq!(thumb.aspect, 2.0);
        assert_eq!((items[1].id, items[1].kind), (2, Kind::Other));
        assert_eq!((items[2].count, items[2].owner.as_deref()), (9, Some("O")));
        assert_eq!(items[2].visibility, Visibility::Private);
        assert_eq!(items[2].updated.as_deref(), Some("2026"));
        assert_eq!(items[3].title, None);
        assert_eq!(items[3].text.as_deref(), Some("hello"));
        assert!(items[4].thumb.is_none());
    }

    #[test]
    fn the_answers_to_changes() {
        let linked = parse_linked(
            br#"{"data":[{"id":4,"slug":"a","connection":{"id":9}},{"id":5,"connection":null}]}"#,
        );
        let of = |channel, connection| Linked {
            channel,
            connection,
        };
        assert_eq!(linked.unwrap(), [of(4, Some(9)), of(5, None)]);
        assert_eq!(parse_connection(br#"{"data":[{"id":7}]}"#).unwrap(), 7);
        assert!(parse_connection(br#"{"data":[]}"#).is_err());
        let channel = parse_new_channel(
            br#"{"id":3,"type":"Channel","slug":"s","title":"S","visibility":"closed"}"#,
        );
        assert_eq!(channel.unwrap().visibility, Visibility::Closed);
        assert!(parse_new_channel(br#"{"id":3,"type":"Text"}"#).is_err());
        let reason = parse_reason(br#"{"code":422,"details":{"message":"No\n more blocks"}}"#);
        assert_eq!(reason.as_deref(), Some("No more blocks"));
        assert_eq!(parse_reason(br#"{"details":{"message":" "}}"#), None);
        assert_eq!(parse_reason(b"<html>"), None);
    }

    #[test]
    fn a_cut_does_not_split_a_character() {
        assert_eq!(cut("čćš", 2), "čć");
        assert_eq!(cut("ab", 5), "ab");
    }
}

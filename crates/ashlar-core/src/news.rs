//! The feed and the notifications: what other people did on Are.na. In the app
//! they are pages of items as a channel, and each item has its [`News`].
//!
//! The server gives these lists in parts, and each part has the cursor of the
//! next one. There are no page numbers and no total. A [`Tape`] makes full
//! pages of the parts.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::PER_PAGE;
use crate::api::Error;
use crate::channel::INFO_PAGE;
use crate::engine::{Engine, Event, Shared};
use crate::model::{self, ChannelInfo, Item, Kind, WireOwner};
use crate::store::CachedPage;

pub const FEED: &str = "@feed";
pub const NOTICES: &str = "@notifications";

/// A part can have fewer items than a page. After this number of parts, the
/// page is not full, but the user sees something.
const MOST_PARTS: usize = 3;
/// The longest part of a comment that shows, in characters.
const MAX_WORDS: usize = 200;

/// What somebody did with an item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct News {
    /// The number of this on the server.
    pub id: u64,
    pub who: Arc<str>,
    /// The address of the page of this person.
    pub home: Option<Arc<str>>,
    /// Such as "follows". Nothing for a connection.
    pub did: Arc<str>,
    /// The channel that has the item now, or the other person: the name and
    /// the address.
    pub to: Option<(Arc<str>, Arc<str>)>,
    /// The words of a comment.
    pub words: Option<Arc<str>>,
    /// The time in seconds, as Unix has it.
    pub at: u64,
    /// The user did not open this notification.
    pub unread: bool,
}

/// One item, and its JSON for the local page.
pub(crate) type Entry = (Item, String);

/// The start of a list, up to its last full page.
#[derive(Default)]
pub(crate) struct Tape {
    /// The full pages, which are local.
    pages: u32,
    /// The items after them.
    rest: Vec<Entry>,
    /// The cursor of the next part.
    next: Option<String>,
    /// There is no next part.
    is_over: bool,
    /// The number of all items, when the last page is here.
    end: Option<usize>,
    /// Another number after each new start of the list.
    turn: u64,
}

pub(crate) type Tapes = Mutex<HashMap<Arc<str>, Tape>>;

impl Tape {
    fn is_started(&self) -> bool {
        self.pages > 0
    }

    /// The number of places in the grid. The end is not known before the last
    /// part, so there is always one page more.
    fn total(&self) -> usize {
        self.end.unwrap_or((self.pages as usize + 1) * PER_PAGE)
    }
}

/// The name of a list.
pub(crate) fn title(address: &str) -> Option<&'static str> {
    match address {
        FEED => Some("Feed"),
        NOTICES => Some("Notifications"),
        _ => None,
    }
}

impl Engine {
    /// The next [`Engine::open`] gets the list from its start.
    pub fn renew_news(&self, address: &str) {
        let mut tapes = self.shared.tapes();
        let tape = tapes.entry(address.into()).or_default();
        *tape = Tape {
            turn: tape.turn + 1,
            ..Tape::default()
        };
    }

    /// The user opened a notification, or all of them if there is no number.
    pub fn read_news(&self, id: Option<u64>) {
        self.shared.open_changes.fetch_add(1, Ordering::AcqRel);
        self.in_background(move |shared| {
            shared.read_news(id);
            shared.open_changes.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

impl Shared {
    pub(crate) fn tapes(&self) -> MutexGuard<'_, HashMap<Arc<str>, Tape>> {
        self.tapes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows the first local page of a list until the answer of the server.
    pub(crate) fn open_news(&self, open: u64, address: &str) {
        let is_started = self.tapes().get(address).is_some_and(Tape::is_started);
        if !is_started && let Ok(Some(data)) = self.store.page(address, 1) {
            (self.sink)(Event::Page {
                open,
                page: 1,
                // The list goes on, but the cursor of the next part is old.
                total: data.items.len(),
                items: data.items,
                fresh: false,
            });
        }
    }

    pub(crate) fn fetch_news(&self, open: u64, address: &Arc<str>, page: u32) -> Event {
        if page == INFO_PAGE {
            let info = ChannelInfo {
                slug: address.clone(),
                title: title(address).unwrap_or_default().into(),
                ..ChannelInfo::default()
            };
            let fresh = true;
            return Event::Info { open, info, fresh };
        }
        match self.news(address, page) {
            Ok(data) => Event::Page {
                open,
                page,
                items: data.items,
                total: data.total,
                fresh: true,
            },
            Err(error) => Event::PageFailed { open, page, error },
        }
    }

    fn news(&self, address: &Arc<str>, page: u32) -> Result<CachedPage, Error> {
        // One request after the other: each one needs the cursor of the last.
        let requests = self.news_requests.lock();
        let _requests = requests.unwrap_or_else(PoisonError::into_inner);
        let session = self.store.session();
        // The UI thread must never wait for a request, so the tapes are free
        // during it.
        let mut tape = {
            let mut tapes = self.tapes();
            let place = tapes.entry(address.clone()).or_default();
            // Another opening can see that the list is started.
            let stays = Tape {
                pages: place.pages,
                turn: place.turn,
                ..Tape::default()
            };
            std::mem::replace(place, stays)
        };
        let turn = tape.turn;
        let data = self.next_page(address, &mut tape, page);
        let mut tapes = self.tapes();
        // The user signed out during the request.
        if self.store.session() != session {
            return Err(Error::BadToken);
        }
        let place = tapes.entry(address.clone()).or_default();
        if place.turn == turn {
            *place = tape;
        }
        drop(tapes);
        let (data, raw) = data?;
        if let Some(raw) = raw {
            let _ = self
                .store
                .save_page(session, address, page, &data, raw.as_bytes());
        }
        Ok(data)
    }

    /// A page of the list, and its JSON if it is not local.
    fn next_page(
        &self,
        address: &str,
        tape: &mut Tape,
        page: u32,
    ) -> Result<(CachedPage, Option<String>), Error> {
        if page <= tape.pages {
            let data = self.store.page(address, page).ok().flatten();
            let mut data = data.ok_or(Error::NoPage)?;
            data.total = tape.total();
            return Ok((data, None));
        }
        if page != tape.pages + 1 || tape.end.is_some() {
            return Err(Error::NoPage);
        }
        let mut parts = 0;
        while tape.rest.len() < PER_PAGE && !tape.is_over && parts < MOST_PARTS {
            let (entries, next) = self.client.news(address, tape.next.as_deref())?;
            tape.rest.extend(entries);
            tape.is_over = next.is_none();
            tape.next = next;
            parts += 1;
        }
        let count = tape.rest.len().min(PER_PAGE);
        let entries: Vec<Entry> = tape.rest.drain(..count).collect();
        if count < PER_PAGE || tape.is_over && tape.rest.is_empty() {
            tape.end = Some(tape.pages as usize * PER_PAGE + count);
        }
        tape.pages = page;
        let total = tape.total();
        let (items, json): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
        // The block view finds the full data of a block in it.
        let json = json.join(",");
        let raw = format!(r#"{{"data":[{json}],"meta":{{"total_count":{total}}}}}"#);
        let etag = None;
        Ok((CachedPage { etag, items, total }, Some(raw)))
    }

    fn read_news(&self, id: Option<u64>) {
        let Some(token) = self.client.known_token() else {
            return;
        };
        let session = self.store.session();
        let _ = self.store.read_news(session, id);
        // Without an answer, the notification is new again the next time.
        if let Ok(left) = self.client.read_news(id, &token)
            && self.store.session() == session
        {
            (self.sink)(Event::Unread(left));
        }
    }
}

#[derive(Deserialize)]
struct WireMeta {
    next_cursor: Option<String>,
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize)]
struct WireList<'a> {
    #[serde(borrow)]
    data: Vec<&'a RawValue>,
    meta: WireMeta,
}

#[derive(Deserialize)]
struct WireNews<'a> {
    id: u64,
    kind: String,
    created_at: Option<String>,
    actor: Option<WireOwner>,
    #[serde(borrow)]
    item: Option<&'a RawValue>,
    #[serde(borrow)]
    target: Option<&'a RawValue>,
    #[serde(borrow)]
    parent: Option<&'a RawValue>,
    is_read: Option<bool>,
}

/// The items of one part of a list, and the cursor of the next part. News that
/// this version does not know are not in it.
pub(crate) fn parse(json: &[u8]) -> Result<(Vec<Entry>, Option<String>), serde_json::Error> {
    let list: WireList = serde_json::from_slice(json)?;
    let news = list.data.iter().filter_map(|json| entry(json.get()));
    let next = list.meta.next_cursor.filter(|_| list.meta.has_more);
    Ok((news.collect(), next))
}

fn entry(json: &str) -> Option<Entry> {
    let wire: WireNews = serde_json::from_str(json).ok()?;
    let actor = wire.actor?;
    let is_notice = wire.is_read.is_some();
    let item = |json: Option<&RawValue>| {
        let json = json?.get();
        let item = model::parse_one(json).ok()?;
        (item.kind != Kind::Other).then(|| (item, json.to_owned()))
    };
    let name = |json: Option<&RawValue>| {
        let (item, _) = item(json)?;
        Some((item.title.clone().unwrap_or_default(), item.slug.clone()?))
    };
    let mut words = None;
    let mut comment = || {
        let json = serde_json::from_str::<serde_json::Value>(wire.item?.get()).ok()?;
        let text = json.pointer("/body/plain")?.as_str()?;
        words = Some(model::one_line(model::cut(text.trim(), MAX_WORDS)).into());
        Some(())
    };
    let (shown, did, to) = match wire.kind.as_str() {
        // The other person is more interesting than the user.
        "followed_user" if is_notice => {
            let person = model::person_item(&actor)?;
            (person, "follows you", None)
        }
        "followed_user" | "followed_channel" | "followed_group" => {
            (item(wire.item)?, "follows", None)
        }
        "added_block_to_channel" | "added_channel_to_channel" => {
            (item(wire.item)?, "", name(wire.target))
        }
        "created_channel" => (item(wire.item)?, "made this channel", None),
        "collaborating_with_user_on_channel"
        | "collaborating_with_group_on_channel"
        | "added_user_to_group" => (item(wire.target)?, "added", name(wire.item)),
        "commented_on_block" => {
            comment();
            (item(wire.target)?, "says", None)
        }
        "mentioned_you" => {
            comment();
            (item(wire.parent)?, "mentions you", None)
        }
        _ => return None,
    };
    let (mut item, json) = shown;
    item.news = Some(Arc::new(News {
        id: wire.id,
        home: actor.home(),
        who: model::one_line(&actor.name.unwrap_or_default()).into(),
        did: did.into(),
        to,
        words,
        at: wire.created_at.as_deref().and_then(seconds).unwrap_or(0),
        unread: wire.is_read == Some(false),
    }));
    Some((item, json))
}

/// The Unix time of a date of the server, such as "2024-08-03T01:37:15Z".
pub(crate) fn seconds(time: &str) -> Option<u64> {
    let number = |from: usize, to: usize| time.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // The year starts in March, so the day more of a leap year is at its end.
    let year = if month <= 2 { year - 1 } else { year };
    let (era, of_era) = (year.div_euclid(400), year.rem_euclid(400));
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_is_a_number_of_seconds() {
        for (time, number) in [
            ("1970-01-01T00:00:00Z", Some(0)),
            ("2000-02-29T12:00:01.5Z", Some(951_825_601)),
            ("2026-12-30T03:04:05Z", Some(1_798_599_845)),
            ("2026-13-30T03:04:05Z", None),
            ("soon", None),
        ] {
            assert_eq!(seconds(time), number, "{time}");
        }
    }

    fn news(kind: &str, rest: &str) -> Option<Entry> {
        let actor = r#"{"id":8,"type":"User","name":"Eva"}"#;
        entry(&format!(
            r#"{{"id":1,"kind":"{kind}","created_at":"1970-01-01T00:01:00Z","actor":{actor},{rest}}}"#
        ))
    }

    const BLOCK: &str = r#"{"id":5,"type":"Text","content":{"plain":"words"}}"#;
    const SIGNS: &str = r#"{"id":6,"type":"Channel","slug":"signs","title":"Signs"}"#;
    const ANA: &str = r#"{"id":7,"type":"User","name":"Ana","avatar":"https://x/7.png"}"#;
    const COMMENT: &str = r#"{"id":9,"type":"Comment","body":{"plain":"Very\ngood"}}"#;

    #[test]
    fn each_kind_of_news_shows_its_item() {
        for (kind, rest, id, line) in [
            (
                "added_block_to_channel",
                format!(r#""item":{BLOCK},"target":{SIGNS}"#),
                5,
                "/Signs/signs",
            ),
            ("followed_user", format!(r#""item":{ANA}"#), 7, "follows"),
            (
                "followed_user",
                format!(r#""item":{ANA},"is_read":false"#),
                8,
                "follows you",
            ),
            (
                "created_channel",
                format!(r#""item":{SIGNS},"target":null"#),
                6,
                "made this channel",
            ),
            (
                "collaborating_with_user_on_channel",
                format!(r#""item":{ANA},"target":{SIGNS}"#),
                6,
                "added/Ana/@user/7",
            ),
            (
                "commented_on_block",
                format!(r#""item":{COMMENT},"target":{BLOCK}"#),
                5,
                "says",
            ),
            (
                "mentioned_you",
                format!(r#""item":{COMMENT},"target":{ANA},"parent":{BLOCK}"#),
                5,
                "mentions you",
            ),
        ] {
            let (item, json) = news(kind, &rest).unwrap();
            let news = item.news.unwrap();
            assert_eq!(item.id, id, "{kind}");
            // The server gives only a part of the data of the actor.
            assert!(id == 8 || json.contains(&format!(r#""id":{id}"#)), "{kind}");
            let to = news
                .to
                .as_ref()
                .map(|(name, address)| format!("/{name}/{address}"));
            assert_eq!(format!("{}{}", news.did, to.unwrap_or_default()), line);
            assert_eq!((&*news.who, news.home.as_deref()), ("Eva", Some("@user/8")));
            assert_eq!((news.at, news.unread), (60, rest.contains("is_read")));
            let is_comment = rest.contains("Comment");
            assert_eq!(news.words.as_deref(), is_comment.then_some("Very good"));
        }
        // A block that nobody can see now, and news of a later version.
        assert!(news("added_block_to_channel", r#""item":null"#).is_none());
        assert!(news("danced", &format!(r#""item":{BLOCK}"#)).is_none());
    }
}

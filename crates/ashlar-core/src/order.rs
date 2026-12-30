//! The orders that the user can select.

use std::borrow::Cow;
use std::cmp::Reverse;

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::PER_PAGE;
use crate::model::{self, Item};
use crate::search::fold;
use crate::store::CachedPage;

/// The order of the user's channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChannelOrder {
    /// The last changed one is first.
    #[default]
    Changed,
    Name,
    /// The one with the most blocks is first.
    Size,
}

impl ChannelOrder {
    pub const ALL: [Self; 3] = [Self::Changed, Self::Name, Self::Size];

    /// The number in the database, which must stay the same.
    pub(crate) fn number(self) -> u8 {
        match self {
            Self::Changed => 0,
            Self::Name => 1,
            Self::Size => 2,
        }
    }

    pub(crate) fn of_number(number: f64) -> Self {
        let is = |order: &Self| f64::from(order.number()) == number;
        Self::ALL.into_iter().find(is).unwrap_or_default()
    }

    /// The positions of the channels in this order. In `channels`, the last
    /// changed one is first; it stays before others with the same key.
    pub fn places(self, channels: &[Item]) -> Vec<usize> {
        let mut places: Vec<usize> = (0..channels.len()).collect();
        match self {
            Self::Changed => {}
            Self::Name => places.sort_by_cached_key(|&place| {
                by_name(channels[place].title.as_deref().unwrap_or_default())
            }),
            Self::Size => places.sort_by_key(|&place| Reverse(channels[place].count)),
        }
        places
    }
}

/// The order of the channels that have a block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionOrder {
    /// The last channel that got the block is first.
    #[default]
    Newest,
    Oldest,
    Name,
    /// The channel with the most blocks is first.
    Size,
    /// The last changed one is first.
    Changed,
}

impl ConnectionOrder {
    pub const ALL: [Self; 5] = [
        Self::Newest,
        Self::Oldest,
        Self::Name,
        Self::Size,
        Self::Changed,
    ];

    /// Are.na does not have this order: all channels must be here for it.
    pub fn needs_all(self) -> bool {
        !matches!(self, Self::Newest | Self::Oldest)
    }

    /// The name of the order in the API.
    pub(crate) fn sort(self) -> &'static str {
        match self {
            Self::Oldest => "created_at_asc",
            _ => "created_at_desc",
        }
    }

    /// The places of the channels in this order. The first two orders are
    /// the ones of the server, so they change nothing.
    pub(crate) fn places(self, channels: &[Item]) -> Vec<usize> {
        match self {
            Self::Name => ChannelOrder::Name.places(channels),
            Self::Size => ChannelOrder::Size.places(channels),
            Self::Newest | Self::Oldest => (0..channels.len()).collect(),
            Self::Changed => {
                let mut places: Vec<usize> = (0..channels.len()).collect();
                places.sort_by(|&a, &b| channels[b].updated.cmp(&channels[a].updated));
                places
            }
        }
    }
}

/// The order of the blocks in a channel. The order "last changed" of Are.na is
/// not here: it uses the time when a connection changed, which nobody sees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlockOrder {
    /// The one that the owner of the channel made.
    #[default]
    Channel,
    /// The last connected block is first.
    Newest,
    Oldest,
}

impl BlockOrder {
    pub const ALL: [Self; 3] = [Self::Channel, Self::Newest, Self::Oldest];

    /// The number in the database, which must stay the same.
    pub(crate) fn number(self) -> u8 {
        match self {
            Self::Channel => 0,
            Self::Newest => 1,
            Self::Oldest => 2,
        }
    }

    pub(crate) fn of_number(number: f64) -> Self {
        let is = |order: &Self| f64::from(order.number()) == number;
        Self::ALL.into_iter().find(is).unwrap_or_default()
    }

    /// The name of the order in the API. Are.na uses the time of the
    /// connection for it, and not the time of the block.
    pub(crate) fn sort(self) -> Option<&'static str> {
        match self {
            Self::Channel => None,
            Self::Newest => Some("created_at_desc"),
            Self::Oldest => Some("created_at_asc"),
        }
    }

    /// Each order of a channel has its own local pages, and this is their
    /// name in the database. A slug cannot contain "@".
    pub(crate) fn key(self, slug: &str) -> Cow<'_, str> {
        match self.sort() {
            Some(sort) => format!("{slug}@{sort}").into(),
            None => slug.into(),
        }
    }

    /// Makes the pages in this order from the JSON of all pages in the order
    /// of the channel.
    pub(crate) fn arrange(self, pages: &[Vec<u8>]) -> Option<Vec<(CachedPage, Vec<u8>)>> {
        let pages: Option<Vec<Page>> = pages
            .iter()
            .map(|json| serde_json::from_slice(json).ok())
            .collect();
        let pages = pages?;
        let total = pages.first()?.meta.total_count;
        let blocks = pages.iter().flat_map(|page| &page.data);
        let mut blocks: Vec<_> = blocks.map(|json| (date(json), json.get())).collect();
        // Of two blocks with the same date, the one on top is newer.
        if self != Self::Channel {
            blocks.sort_by(|a, b| b.0.cmp(&a.0));
        }
        if self == Self::Oldest {
            blocks.reverse();
        }
        let blocks: Vec<_> = blocks.into_iter().map(|(_, json)| json).collect();
        let pages = blocks.chunks(PER_PAGE).map(|blocks| {
            let blocks = blocks.join(",");
            let json = format!(r#"{{"data":[{blocks}],"meta":{{"total_count":{total}}}}}"#);
            let (items, total) = model::parse_page(json.as_bytes()).ok()?;
            // Without an ETag, the server gives the page again.
            let etag = None;
            Some((CachedPage { etag, items, total }, json.into_bytes()))
        });
        pages.collect()
    }
}

#[derive(Deserialize)]
struct Page<'a> {
    #[serde(borrow)]
    data: Vec<&'a RawValue>,
    meta: Meta,
}

#[derive(Deserialize)]
struct Meta {
    total_count: usize,
}

#[derive(Default, Deserialize)]
struct Dates {
    connection: Option<Connection>,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct Connection {
    connected_at: Option<String>,
}

/// When the block came into the channel. All dates of Are.na have the same
/// form, so a date that is later is also a larger text.
fn date(block: &RawValue) -> String {
    let dates: Dates = serde_json::from_str(block.get()).unwrap_or_default();
    let connected = dates.connection.and_then(|it| it.connected_at);
    connected.or(dates.created_at).unwrap_or_default()
}

/// The key of a name: "Part 2" comes before "part 10", and "Čaša" is with C.
fn by_name(name: &str) -> String {
    let name = fold(name);
    let mut key = String::with_capacity(name.len());
    let mut rest = name.as_str();
    while let Some(start) = rest.find(|char: char| char.is_ascii_digit()) {
        let (text, number) = rest.split_at(start);
        let end = number.find(|char: char| !char.is_ascii_digit());
        let (number, after) = number.split_at(end.unwrap_or(number.len()));
        key.push_str(text);
        key.push_str(&format!("{number:0>20}"));
        rest = after;
    }
    key.push_str(rest);
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, Visibility};

    fn channel(title: &str, count: u32) -> Item {
        Item {
            id: 1,
            kind: Kind::Channel,
            title: Some(title.into()),
            text: None,
            thumb: None,
            slug: None,
            owner: None,
            count,
            visibility: Visibility::Public,
            updated: None,
            author: None,
            news: None,
        }
    }

    #[test]
    fn channels_have_three_orders() {
        let channels = [
            channel("Part 10", 5),
            channel("zebra", 9),
            channel("Čaša", 5),
            channel("part 2", 0),
            channel("Design", 9),
        ];
        assert_eq!(ChannelOrder::Changed.places(&channels), [0, 1, 2, 3, 4]);
        assert_eq!(ChannelOrder::Name.places(&channels), [2, 4, 3, 0, 1]);
        assert_eq!(ChannelOrder::Size.places(&channels), [1, 4, 0, 2, 3]);
    }

    #[test]
    fn the_blocks_of_all_pages_get_another_order() {
        // The block 60 is at the top. Its date of creation is not important.
        let block = |id: usize| {
            let day = [28, 3, 14][id % 3];
            format!(
                r#"{{"id":{id},"type":"Text","created_at":"2000-01-01T00:00:00Z","new":{{"a":1}},
                "connection":{{"connected_at":"20{:02}-01-{day:02}T00:00:00Z"}}}}"#,
                10 + id / 3
            )
        };
        let page = |ids: std::ops::RangeInclusive<usize>| {
            let blocks: Vec<_> = ids.rev().map(block).collect();
            let blocks = blocks.join(",");
            format!(r#"{{"meta":{{"total_count":60}},"data":[{blocks}]}}"#).into_bytes()
        };
        let pages = [page(11..=60), page(1..=10)];
        let ids = |order: BlockOrder| -> Vec<u64> {
            let pages = order.arrange(&pages).unwrap();
            assert_eq!(
                pages.iter().map(|(p, _)| p.items.len()).collect::<Vec<_>>(),
                [50, 10]
            );
            assert!(pages.iter().all(|(page, _)| page.total == 60));
            // The full data goes with its block.
            let json = String::from_utf8(pages[0].1.clone()).unwrap();
            assert_eq!(json.matches(r#""new":{"a":1}"#).count(), 50);
            let items = pages.iter().flat_map(|(page, _)| &page.items);
            items.map(|item| item.id).collect()
        };
        assert_eq!(ids(BlockOrder::Newest)[..7], [60, 57, 59, 58, 54, 56, 55]);
        assert_eq!(ids(BlockOrder::Oldest)[..5], [1, 2, 4, 5, 3]);
        assert_eq!(ids(BlockOrder::Channel)[..3], [60, 59, 58]);
        assert!(BlockOrder::Newest.arrange(&[b"{}".to_vec()]).is_none());
    }

    #[test]
    fn blocks_without_a_date_keep_their_order() {
        let page = br#"{"data":[{"id":1},{"id":2},{"id":3}],"meta":{"total_count":3}}"#;
        let ids = |order: BlockOrder| {
            let pages = order.arrange(&[page.to_vec()]).unwrap();
            String::from_utf8(pages[0].1.clone()).unwrap()
        };
        assert!(ids(BlockOrder::Newest).starts_with(r#"{"data":[{"id":1},{"id":2}"#));
        assert!(ids(BlockOrder::Oldest).starts_with(r#"{"data":[{"id":3},{"id":2}"#));
    }

    #[test]
    fn an_unknown_number_is_the_normal_order() {
        for order in ChannelOrder::ALL {
            assert_eq!(ChannelOrder::of_number(order.number().into()), order);
        }
        assert_eq!(ChannelOrder::of_number(99.0), ChannelOrder::Changed);
        for order in BlockOrder::ALL {
            assert_eq!(BlockOrder::of_number(order.number().into()), order);
        }
        assert_eq!(BlockOrder::of_number(99.0), BlockOrder::Channel);
    }
}

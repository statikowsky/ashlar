//! The orders that the user can select.

use std::cmp::Reverse;

use crate::model::Item;
use crate::search::fold;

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
    fn an_unknown_number_is_the_normal_order() {
        for order in ChannelOrder::ALL {
            assert_eq!(ChannelOrder::of_number(order.number().into()), order);
        }
        assert_eq!(ChannelOrder::of_number(99.0), ChannelOrder::Changed);
    }
}

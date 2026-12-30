//! The pages of Are.na that are not a channel. In the app, each one has an
//! address in the place of the slug of a channel. Then the grid, the local
//! pages and the block view work for it too. An address starts with "@",
//! which a slug cannot contain.

use std::sync::Arc;

use crate::news;

const PERSON: &str = "@user/";
const GROUP: &str = "@group/";

/// What an address means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page<'a> {
    /// The channels of a person, with the number or the slug of the person.
    Person(&'a str),
    /// The channels of a group.
    Group(&'a str),
    /// The feed or the notifications: see [`crate::news`].
    News,
}

impl<'a> Page<'a> {
    /// There is no page if this is the slug of a channel.
    pub fn of(address: &'a str) -> Option<Self> {
        let person = address.strip_prefix(PERSON).map(Self::Person);
        let group = || address.strip_prefix(GROUP).map(Self::Group);
        let news = || news::title(address).map(|_| Self::News);
        person.or_else(group).or_else(news)
    }

    /// The path in the API.
    pub(crate) fn path(self) -> String {
        match self {
            Self::News => "/me/feed".into(),
            Self::Person(id) => format!("/users/{id}"),
            Self::Group(id) => format!("/groups/{id}"),
        }
    }
}

/// The address of a person or a group.
pub fn person(id: impl std::fmt::Display, is_group: bool) -> Arc<str> {
    let kind = if is_group { GROUP } else { PERSON };
    format!("{kind}{id}").into()
}

/// True for an address that is not a channel.
pub fn is_page(address: &str) -> bool {
    address.starts_with('@')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_says_what_it_is() {
        assert_eq!(Page::of("arena-influences"), None);
        assert!(!is_page("arena-influences"));
        for (id, is_group, page) in [
            ("7", false, Page::Person("7")),
            ("ana", false, Page::Person("ana")),
            ("3", true, Page::Group("3")),
        ] {
            let address = person(id, is_group);
            assert!(is_page(&address));
            assert_eq!(Page::of(&address), Some(page));
        }
        assert_eq!(Page::of(news::FEED), Some(Page::News));
        assert_eq!(Page::Group("3").path(), "/groups/3");
    }
}

//! The pages of Are.na that are not a channel. In the app, each one has an
//! address in the place of the slug of a channel. Then the grid, the local
//! pages and the block view work for it too. An address starts with "@",
//! which a slug cannot contain.

use std::sync::Arc;

use crate::api::encoded;
use crate::news;

const PERSON: &str = "@user/";
const GROUP: &str = "@group/";
const SEARCH: &str = "@search/";

/// What the search in all of Are.na looks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wanted {
    #[default]
    All,
    Channels,
    Images,
    Texts,
    Links,
    Videos,
    Files,
    People,
}

impl Wanted {
    pub const ALL: [Self; 8] = [
        Self::All,
        Self::Channels,
        Self::Images,
        Self::Texts,
        Self::Links,
        Self::Videos,
        Self::Files,
        Self::People,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Channels => "Channels",
            Self::Images => "Images",
            Self::Texts => "Texts",
            Self::Links => "Links",
            Self::Videos => "Videos",
            Self::Files => "Files",
            Self::People => "People",
        }
    }

    /// The types in the API.
    fn types(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Channels => "Channel",
            Self::Images => "Image",
            Self::Texts => "Text",
            Self::Links => "Link",
            Self::Videos => "Embed",
            Self::Files => "Attachment",
            Self::People => "User,Group",
        }
    }
}

/// What an address means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page<'a> {
    /// The channels of a person, with the number or the slug of the person.
    Person(&'a str),
    /// The channels of a group.
    Group(&'a str),
    /// The feed or the notifications: see [`crate::news`].
    News,
    /// The results of the search in all of Are.na. Without a text, it is a
    /// page without results, and there is no request.
    Search(Wanted, &'a str),
}

impl<'a> Page<'a> {
    /// There is no page if this is the slug of a channel.
    pub fn of(address: &'a str) -> Option<Self> {
        let person = address.strip_prefix(PERSON).map(Self::Person);
        let group = || address.strip_prefix(GROUP).map(Self::Group);
        let news = || news::title(address).map(|_| Self::News);
        let search = || {
            let (name, text) = address.strip_prefix(SEARCH)?.split_once('/')?;
            let wanted = Wanted::ALL.into_iter().find(|it| it.name() == name)?;
            Some(Self::Search(wanted, text))
        };
        person.or_else(group).or_else(news).or_else(search)
    }

    /// The path in the API.
    pub(crate) fn path(self) -> String {
        match self {
            Self::News => "/me/feed".into(),
            Self::Person(id) => format!("/users/{id}"),
            Self::Group(id) => format!("/groups/{id}"),
            Self::Search(wanted, text) => {
                let (text, types) = (encoded(text), wanted.types());
                format!("/search?query={text}&type={types}&sort=score_desc&")
            }
        }
    }
}

/// The address of a person or a group.
pub fn person(id: impl std::fmt::Display, is_group: bool) -> Arc<str> {
    let kind = if is_group { GROUP } else { PERSON };
    format!("{kind}{id}").into()
}

/// The address of the results for these words.
pub fn search(wanted: Wanted, text: &str) -> Arc<str> {
    let words: Vec<&str> = text.split_whitespace().collect();
    format!("{SEARCH}{}/{}", wanted.name(), words.join(" ")).into()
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
        for (text, wanted, path) in [
            ("a  b/č ", Wanted::All, "query=a%20b%2F%C4%8D&type=All&"),
            (
                "50% & more",
                Wanted::People,
                "query=50%25%20%26%20more&type=User,Group&",
            ),
        ] {
            let address = search(wanted, text);
            let page = Page::of(&address).unwrap();
            assert!(page.path().contains(path), "{}", page.path());
        }
        assert_eq!(
            Page::of(&search(Wanted::Files, " ")),
            Some(Page::Search(Wanted::Files, ""))
        );
        assert_eq!(Page::of("@search/Other/a"), None);
    }
}

//! The pages of Are.na that are not a channel. In the app, each one has an
//! address in the place of the slug of a channel. Then the grid, the local
//! pages and the block view work for it too. An address starts with "@",
//! which a slug cannot contain.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::api::encoded;
use crate::news;

const PERSON: &str = "@user/";
const GROUP: &str = "@group/";
const SEARCH: &str = "@search/";
/// The newest things on Are.na.
pub const EXPLORE: &str = "@search/All/";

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

    /// The types in the API. Without words, all is all things: the people have
    /// nothing to show there.
    fn types(self, has_words: bool) -> &'static str {
        match self {
            Self::All if !has_words => "Block,Channel",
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

/// The order of the results.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    /// The best result is first. Without words, it is the newest one.
    #[default]
    Best,
    Newest,
    Changed,
    Connected,
    /// The same number gives the same order. Thus the pages fit together.
    Random(u32),
}

impl Sort {
    /// All of them for results with words. Without words, the first one is
    /// the same as the second one.
    pub const ALL: [Self; 5] = [
        Self::Best,
        Self::Newest,
        Self::Changed,
        Self::Connected,
        Self::Random(0),
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Best => "Best match",
            Self::Newest => "Newest first",
            Self::Changed => "Recently changed",
            Self::Connected => "Most connected",
            Self::Random(_) => "Random",
        }
    }

    pub fn is_random(self) -> bool {
        matches!(self, Self::Random(_))
    }

    /// The orders that the user can select.
    pub fn choices(has_words: bool) -> &'static [Self] {
        const ALL: &[Sort] = &Sort::ALL;
        if has_words { ALL } else { &ALL[1..] }
    }

    /// A new random order.
    pub fn shuffled() -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_micros() as u64);
        // Are.na has a number with 31 bits here.
        Self::Random((now ^ (now >> 31)) as u32 & 0x7FFF_FFFF)
    }

    /// The order in the API.
    fn sort(self) -> &'static str {
        match self {
            Self::Best => "score_desc",
            Self::Newest => "created_at_desc",
            Self::Changed => "updated_at_desc",
            Self::Connected => "connections_count_desc",
            Self::Random(_) => "random",
        }
    }
}

/// Where the search looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Everything,
    /// The people and the channels that the user follows.
    Followed,
    Own,
}

impl Scope {
    pub const ALL: [Self; 3] = [Self::Everything, Self::Followed, Self::Own];

    pub fn name(self) -> &'static str {
        match self {
            Self::Everything => "All of Are.na",
            Self::Followed => "What I follow",
            Self::Own => "My own",
        }
    }
}

/// What a page of results shows, apart from the words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub wanted: Wanted,
    pub sort: Sort,
    pub scope: Scope,
}

impl Look {
    /// The same things have only one address.
    fn plain(mut self, has_words: bool) -> Self {
        if !has_words && self.sort == Sort::Newest {
            self.sort = Sort::Best;
        }
        self
    }

    /// The order that the user sees.
    pub fn sort(self, has_words: bool) -> Sort {
        match self.sort {
            Sort::Best if !has_words => Sort::Newest,
            sort => sort,
        }
    }

    /// Such as "Images", or "Images,random=5,own".
    fn address(self) -> String {
        let sort = match self.sort {
            Sort::Best => String::new(),
            Sort::Newest => ",newest".into(),
            Sort::Changed => ",changed".into(),
            Sort::Connected => ",connected".into(),
            Sort::Random(seed) => format!(",random={seed}"),
        };
        let scope = match self.scope {
            Scope::Everything => "",
            Scope::Followed => ",followed",
            Scope::Own => ",own",
        };
        format!("{}{sort}{scope}", self.wanted.name())
    }

    fn of(address: &str) -> Option<Self> {
        let mut parts = address.split(',');
        let name = parts.next()?;
        let wanted = Wanted::ALL.into_iter().find(|it| it.name() == name)?;
        let mut look = Self {
            wanted,
            ..Self::default()
        };
        for part in parts {
            match part {
                "newest" => look.sort = Sort::Newest,
                "changed" => look.sort = Sort::Changed,
                "connected" => look.sort = Sort::Connected,
                "followed" => look.scope = Scope::Followed,
                "own" => look.scope = Scope::Own,
                _ => {
                    let seed = part.strip_prefix("random=")?;
                    look.sort = Sort::Random(seed.parse().ok()?);
                }
            }
        }
        Some(look)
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
    /// The results of the search in all of Are.na. Without words, it is
    /// "Explore": all that is there.
    Search(Look, &'a str),
}

impl<'a> Page<'a> {
    /// There is no page if this is the slug of a channel.
    pub fn of(address: &'a str) -> Option<Self> {
        let person = address.strip_prefix(PERSON).map(Self::Person);
        let group = || address.strip_prefix(GROUP).map(Self::Group);
        let news = || news::title(address).map(|_| Self::News);
        let search = || {
            let (look, text) = address.strip_prefix(SEARCH)?.split_once('/')?;
            Some(Self::Search(Look::of(look)?, text))
        };
        person.or_else(group).or_else(news).or_else(search)
    }

    /// The path in the API.
    pub(crate) fn path(self) -> String {
        match self {
            Self::News => "/me/feed".into(),
            Self::Person(id) => format!("/users/{id}"),
            Self::Group(id) => format!("/groups/{id}"),
            Self::Search(look, text) => {
                let has_words = !text.is_empty();
                let types = look.wanted.types(has_words);
                let sort = look.sort(has_words);
                let text = if has_words { encoded(text) } else { "*".into() };
                let seed = match sort {
                    Sort::Random(seed) => format!("&seed={seed}"),
                    _ => String::new(),
                };
                let scope = match look.scope {
                    Scope::Everything => "",
                    Scope::Followed => "&scope=following",
                    Scope::Own => "&scope=my",
                };
                let sort = sort.sort();
                format!("/search?query={text}&type={types}&sort={sort}{seed}{scope}&")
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
pub fn search(look: Look, text: &str) -> Arc<str> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let look = look.plain(!words.is_empty()).address();
    format!("{SEARCH}{look}/{}", words.join(" ")).into()
}

/// The start of the addresses of all results.
pub(crate) const RESULTS: &str = SEARCH;

/// Nobody can find these results again after the app closes.
pub(crate) fn is_random(address: &str) -> bool {
    matches!(Page::of(address), Some(Page::Search(look, _)) if look.sort.is_random())
}

/// True for an address that is not a channel.
pub fn is_page(address: &str) -> bool {
    address.starts_with('@')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(wanted: Wanted) -> Look {
        Look {
            wanted,
            ..Look::default()
        }
    }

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
            let address = search(only(wanted), text);
            let page = Page::of(&address).unwrap();
            assert!(page.path().contains(path), "{}", page.path());
        }
        assert_eq!(
            Page::of(&search(only(Wanted::Files), " ")),
            Some(Page::Search(only(Wanted::Files), ""))
        );
        assert_eq!(Page::of("@search/Other/a"), None);
        assert_eq!(Page::of("@search/All,other/a"), None);
    }

    #[test]
    fn each_look_has_its_address() {
        for wanted in Wanted::ALL {
            for sort in Sort::ALL.into_iter().chain([Sort::shuffled()]) {
                for scope in Scope::ALL {
                    let look = Look {
                        wanted,
                        sort,
                        scope,
                    };
                    // A text can have the signs of an address.
                    let address = search(look, "a/b,own");
                    assert_eq!(Page::of(&address), Some(Page::Search(look, "a/b,own")));
                    assert_eq!(is_random(&address), sort.is_random());
                }
            }
        }
        // The addresses from before the orders.
        assert_eq!(&*search(only(Wanted::Images), "red"), "@search/Images/red");
        assert!(!is_random("@search/All/random=5"));
        assert_eq!(&*search(Look::default(), ""), EXPLORE);
        // Without words, the newest results are the normal ones.
        let newest = Look {
            sort: Sort::Newest,
            ..Look::default()
        };
        assert_eq!(search(newest, ""), search(Look::default(), " "));
        assert_ne!(search(newest, "a"), search(Look::default(), "a"));
    }

    #[test]
    fn explore_asks_for_all_things() {
        let path = |sort, scope, text| {
            let look = Look {
                sort,
                scope,
                ..Look::default()
            };
            Page::of(&search(look, text)).unwrap().path()
        };
        let start = "/search?query=*&type=Block,Channel&sort=";
        for (sort, scope, end) in [
            (Sort::Best, Scope::Everything, "created_at_desc&"),
            (Sort::Changed, Scope::Own, "updated_at_desc&scope=my&"),
            (
                Sort::Random(7),
                Scope::Followed,
                "random&seed=7&scope=following&",
            ),
        ] {
            assert_eq!(path(sort, scope, ""), format!("{start}{end}"));
        }
        assert_eq!(
            path(Sort::Connected, Scope::Everything, "a"),
            "/search?query=a&type=All&sort=connections_count_desc&"
        );
    }
}

//! Are.na links.

use crate::page;

/// The channel slug in a pasted text: a channel link, or the slug alone.
pub fn channel_slug(text: &str) -> Option<String> {
    let text = text.trim();
    let path = match text.split_once("are.na/") {
        Some(("" | "https://" | "http://" | "www." | "https://www." | "http://www.", path)) => path,
        Some(_) => return None,
        None if text.contains('/') => return None,
        None => text,
    };
    let path = path.split(['?', '#']).next()?.trim_end_matches('/');
    let mut parts = path.split('/');
    let slug = match (parts.next()?, parts.next(), parts.next()) {
        // are.na/block/123 is not a channel.
        ("block", ..) => return None,
        ("channel" | "channels", Some(slug), None) => slug,
        // are.na/<user>/<channel>
        (_, Some(slug), None) => slug,
        // A bare slug, but not are.na/<user>.
        (slug, None, _) if path == text => slug,
        _ => return None,
    };
    let valid = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    (!slug.is_empty() && slug.chars().all(valid)).then(|| slug.to_owned())
}

/// The channel, or the page of a person, in a pasted text. See
/// [`crate::page`].
pub fn address(text: &str) -> Option<String> {
    channel_slug(text).or_else(|| Some(page::person(profile(text)?, false).to_string()))
}

/// "charles" in "https://www.are.na/charles".
fn profile(text: &str) -> Option<&str> {
    /// Pages of the website that are not a person.
    const OTHERS: [&str; 16] = [
        "about",
        "account",
        "blog",
        "developers",
        "editorial",
        "explore",
        "feed",
        "help",
        "login",
        "notifications",
        "premium",
        "pricing",
        "privacy",
        "search",
        "settings",
        "terms",
    ];
    let (start, path) = text.trim().split_once("are.na/")?;
    let is_start = [
        "",
        "https://",
        "http://",
        "www.",
        "https://www.",
        "http://www.",
    ];
    let path = path.split(['?', '#']).next()?.trim_end_matches('/');
    let valid = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    let is_name = !path.is_empty() && path.chars().all(valid);
    (is_start.contains(&start) && is_name && !OTHERS.contains(&path)).then_some(path)
}

/// "Explore" on the website.
pub const EXPLORE_URL: &str = "https://www.are.na/explore";

/// The page where the user creates a token.
pub const TOKENS_URL: &str = "https://www.are.na/settings/personal-access-tokens";

/// True when `text` can be a token: this stops a wrong paste before it goes
/// to the server.
pub fn is_token(text: &str) -> bool {
    let valid = |c: char| c.is_ascii_alphanumeric() || "-_.~+/=".contains(c);
    (16..=512).contains(&text.len()) && text.chars().all(valid)
}

/// True for an address that is safe to open in the browser. Other people write
/// the links in a channel, and `file:` or the address of an app is not safe.
pub fn is_web(url: &str) -> bool {
    let start = |scheme: &str| {
        let head = url.get(..scheme.len());
        head.is_some_and(|head| head.eq_ignore_ascii_case(scheme))
            && url[scheme.len()..].starts_with(|char: char| char.is_alphanumeric())
    };
    start("https://") || start("http://")
}

/// "example.com" from "https://www.example.com/a".
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit('@').next().unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host)
}

pub fn block_url(id: u64) -> String {
    format!("https://www.are.na/block/{id}")
}

/// The website finds the channel without the name of its owner.
pub fn channel_url(slug: &str) -> String {
    format!("https://www.are.na/channel/{slug}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_slug() {
        for text in [
            "https://www.are.na/are-na-team/arena-influences",
            " https://are.na/channel/arena-influences/ ",
            "www.are.na/a/arena-influences?x=1#y",
            "arena-influences",
        ] {
            assert_eq!(
                channel_slug(text).as_deref(),
                Some("arena-influences"),
                "{text}"
            );
        }
        for text in [
            "",
            "https://www.are.na/block/5",
            "https://are.na/charles",
            "https://example.com/a/b",
            "two words",
            "https://evil.com/are.na/x/y",
        ] {
            assert_eq!(channel_slug(text), None, "{text}");
        }
    }

    #[test]
    fn a_copied_link_opens_the_same_channel() {
        assert_eq!(address(&channel_url("a-b_1")).as_deref(), Some("a-b_1"));
    }

    #[test]
    fn finds_the_address_of_a_person() {
        for (text, address) in [
            ("https://www.are.na/charles", Some("@user/charles")),
            ("are.na/ana-1/?x", Some("@user/ana-1")),
            ("https://www.are.na/a/b", Some("b")),
            ("https://www.are.na/about", None),
            ("https://www.are.na/block/5", None),
            ("https://example.com/are.na/x", None),
            ("https://are.na/", None),
            ("two words", None),
        ] {
            assert_eq!(super::address(text).as_deref(), address, "{text}");
        }
    }

    #[test]
    fn only_web_addresses_are_safe() {
        for url in ["https://x.org", "HTTP://x.org/a"] {
            assert!(is_web(url), "{url}");
        }
        for url in ["", "https://", "file:///a", "https:x", "ftp://x", "žhttps"] {
            assert!(!is_web(url), "{url}");
        }
        assert_eq!(host("https://www.example.com/a?b"), "example.com");
        assert_eq!(host("http://are.na@evil.com#x"), "evil.com");
    }

    #[test]
    fn knows_what_can_be_a_token() {
        assert!(is_token("aB3_-xyz0123456789.~+/="));
        for text in [
            "",
            "short",
            "two words 0123456789",
            "quote\"0123456789012",
            "line\n0123456789012",
        ] {
            assert!(!is_token(text), "{text}");
        }
    }
}

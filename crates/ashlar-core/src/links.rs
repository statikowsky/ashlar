//! Are.na links.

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

pub fn block_url(id: u64) -> String {
    format!("https://www.are.na/block/{id}")
}

#[cfg(test)]
mod tests {
    use super::channel_slug;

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
}

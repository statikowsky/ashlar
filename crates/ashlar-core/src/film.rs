//! Videos of YouTube and Vimeo: the web page that has only their player.

use std::sync::Arc;

use crate::links;

#[derive(Clone, Debug, PartialEq)]
pub struct Film {
    /// The page with the player. It starts to play when it loads.
    pub url: Arc<str>,
    /// The shape of the video.
    pub size: (u32, u32),
}

/// The player for the address of a video. Other people write these addresses,
/// so only an id that is correct goes into the new one.
pub fn film(url: &str, size: Option<(u32, u32)>) -> Option<Film> {
    if !links::is_web(url) {
        return None;
    }
    let address = url.split_once("://")?.1.split('#').next()?;
    let (address, query) = address.split_once('?').unwrap_or((address, ""));
    let mut path = address.split('/').skip(1).filter(|part| !part.is_empty());
    let value = |name: &str| {
        let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
        pairs.find(|(key, _)| *key == name).map(|(_, value)| value)
    };
    let host = links::host(url).to_ascii_lowercase();
    let mut size = size.unwrap_or((16, 9));
    let url = match &*host {
        "youtu.be"
        | "youtube.com"
        | "m.youtube.com"
        | "music.youtube.com"
        | "youtube-nocookie.com" => {
            let id = match (&*host, path.next()) {
                ("youtu.be", id) => id,
                (_, Some("watch")) => value("v"),
                (_, Some(kind @ ("shorts" | "embed" | "live" | "v"))) => {
                    if kind == "shorts" {
                        size = (9, 16);
                    }
                    path.next()
                }
                _ => None,
            };
            let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
            let id = id.filter(|id| id.len() == 11 && id.chars().all(valid))?;
            let start = value("t").or(value("start")).and_then(seconds);
            let start = start.map_or(String::new(), |start| format!("&start={start}"));
            format!(
                "https://www.youtube-nocookie.com/embed/{id}?autoplay=1&playsinline=1&rel=0{start}"
            )
        }
        "vimeo.com" | "player.vimeo.com" => {
            let number = |part: &&str| part.len() > 4 && part.chars().all(|c| c.is_ascii_digit());
            let id = path.find(number)?;
            // A video that is not listed has a second code.
            let code = path.next().or(value("h"));
            let code = code.filter(|code| {
                (6..=16).contains(&code.len()) && code.chars().all(|c| c.is_ascii_hexdigit())
            });
            let code = code.map_or(String::new(), |code| format!("&h={code}"));
            format!("https://player.vimeo.com/video/{id}?autoplay=1&dnt=1{code}")
        }
        _ => return None,
    };
    let url = url.into();
    Some(Film { url, size })
}

/// 90 from "90", "90s" or "1m30s".
fn seconds(time: &str) -> Option<u32> {
    let (mut all, mut number) = (0_u32, 0_u32);
    for char in time.chars() {
        let unit = match char {
            '0'..='9' => {
                let digit = char.to_digit(10)?;
                number = number.checked_mul(10)?.checked_add(digit)?;
                continue;
            }
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        all = all.checked_add(number.checked_mul(unit)?)?;
        number = 0;
    }
    all.checked_add(number).filter(|all| *all > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_player_of_a_video() {
        const YOUTUBE: &str =
            "https://www.youtube-nocookie.com/embed/aqz-KE-bpKQ?autoplay=1&playsinline=1&rel=0";
        const VIMEO: &str = "https://player.vimeo.com/video/1084537?autoplay=1&dnt=1";
        for (url, start, more) in [
            ("https://www.youtube.com/watch?v=aqz-KE-bpKQ", YOUTUBE, ""),
            (
                "http://youtube.com/watch?a=b&v=aqz-KE-bpKQ&list=x",
                YOUTUBE,
                "",
            ),
            (
                "https://youtu.be/aqz-KE-bpKQ?si=x&t=90",
                YOUTUBE,
                "&start=90",
            ),
            (
                "https://m.youtube.com/watch?v=aqz-KE-bpKQ&t=1h1m5s",
                YOUTUBE,
                "&start=3665",
            ),
            (
                "https://www.youtube.com/embed/aqz-KE-bpKQ?start=7",
                YOUTUBE,
                "&start=7",
            ),
            (
                "https://www.youtube.com/live/aqz-KE-bpKQ?t=later",
                YOUTUBE,
                "",
            ),
            ("https://vimeo.com/1084537", VIMEO, ""),
            (
                "https://vimeo.com/channels/staffpicks/1084537#t=5",
                VIMEO,
                "",
            ),
            (
                "https://vimeo.com/1084537/ab12cd34ef",
                VIMEO,
                "&h=ab12cd34ef",
            ),
            (
                "https://player.vimeo.com/video/1084537?h=ab12cd34ef",
                VIMEO,
                "&h=ab12cd34ef",
            ),
        ] {
            let film = film(url, None).unwrap_or_else(|| panic!("{url}"));
            assert_eq!(&*film.url, format!("{start}{more}"), "{url}");
            assert_eq!(film.size, (16, 9));
        }
        let short = film("https://youtube.com/shorts/aqz-KE-bpKQ", Some((600, 338)));
        assert_eq!(short.unwrap().size, (9, 16));
        let old = film("https://youtu.be/aqz-KE-bpKQ", Some((640, 480)));
        assert_eq!(old.unwrap().size, (640, 480));
    }

    #[test]
    fn other_addresses_have_no_player() {
        for url in [
            "",
            "https://www.youtube.com/",
            "https://www.youtube.com/@somebody",
            "https://www.youtube.com/watch?v=too-short",
            "https://www.youtube.com/watch?v=aqz-KE-bp\"Q",
            "https://youtube.com.evil.org/watch?v=aqz-KE-bpKQ",
            "https://evil.org/https://youtu.be/aqz-KE-bpKQ",
            "https://youtu.be@evil.org/aqz-KE-bpKQ",
            "javascript:https://youtu.be/aqz-KE-bpKQ",
            "https://vimeo.com/about",
            "https://www.instagram.com/p/aqz-KE-bpKQ/",
        ] {
            assert_eq!(film(url, None), None, "{url}");
        }
    }
}

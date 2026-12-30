//! One block with all that the block view shows. An [`Item`](crate::Item) has
//! only what a grid cell needs.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use crate::film::{self, Film};
use crate::links;
use crate::model::{Kind, is_person, kind_of};
use crate::originals::{self, Media, Original};
use crate::page;
use crate::rich::{self, Part};

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub id: u64,
    pub kind: Kind,
    pub title: Option<Arc<str>>,
    pub description: Vec<Part>,
    /// The content of a text block.
    pub text: Vec<Part>,
    pub source: Option<Source>,
    /// The image, or the preview that the server made.
    pub picture: Option<Picture>,
    /// The file of an image or of an attachment.
    pub file: Option<Original>,
    /// The player, if the source is a video of YouTube or Vimeo.
    pub film: Option<Film>,
    pub added_by: Option<Arc<str>>,
    /// The address of the page of that person.
    pub added_by_home: Option<Arc<str>>,
    /// The day, for example "3 Aug 2024".
    pub added: Option<String>,
    /// The number of comments, if the page has it.
    pub comments: Option<u32>,
}

/// Where a block comes from. The address is always a web address.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub url: Arc<str>,
    /// "example.com", or the name of the service.
    pub name: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub url: Arc<str>,
    /// A version that the server made. All of them have a usual format.
    pub backup: Option<Arc<str>>,
    /// The size in pixels, if the server knows it.
    pub size: Option<(u32, u32)>,
}

#[derive(Deserialize)]
struct Wire {
    id: u64,
    #[serde(rename = "type")]
    kind: String,
    title: Option<String>,
    description: Option<WireText>,
    content: Option<WireText>,
    source: Option<WireSource>,
    embed: Option<WireEmbed>,
    image: Option<WireImage>,
    user: Option<WireUser>,
    created_at: Option<String>,
    connection: Option<WireConnection>,
    comment_count: Option<u32>,
}

#[derive(Deserialize)]
struct WireText {
    markdown: Option<String>,
    plain: Option<String>,
}

#[derive(Deserialize)]
struct WireSource {
    url: Option<String>,
    provider: Option<WireUser>,
}

#[derive(Deserialize)]
struct WireEmbed {
    source_url: Option<String>,
    url: Option<String>,
    width: Option<Value>,
    height: Option<Value>,
}

#[derive(Deserialize)]
struct WireImage {
    src: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    small: Option<WireVersion>,
    large: Option<WireVersion>,
}

#[derive(Deserialize)]
struct WireVersion {
    src: Option<String>,
    src_2x: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
}

#[derive(Deserialize)]
struct WireUser {
    name: Option<String>,
    id: Option<u64>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

impl WireUser {
    fn home(&self) -> Option<Arc<str>> {
        Some(page::person(
            self.id?,
            self.kind.as_deref() == Some("Group"),
        ))
    }
}

#[derive(Deserialize)]
struct WireConnection {
    connected_at: Option<String>,
    connected_by: Option<WireUser>,
}

#[derive(Deserialize)]
struct WirePage {
    data: Vec<Value>,
}

impl Block {
    /// What Ashlar can play of this block.
    pub fn media(&self) -> Option<Media> {
        let film = self.film.as_ref().map(|_| Media::Page);
        film.or_else(|| self.file.as_ref()?.media())
    }
}

/// Finds a block in the JSON of a page.
pub(crate) fn find(page: &[u8], id: u64) -> Option<Block> {
    let page: WirePage = serde_json::from_slice(page).ok()?;
    let of = |value: &Value| value.get("id").and_then(Value::as_u64);
    // A channel or a person can have the same number as a block.
    let other = |value: &Value| {
        let kind = value.get("type").and_then(Value::as_str);
        kind.is_some_and(|kind| kind == "Channel" || is_person(kind))
    };
    let mut blocks = page.data.into_iter();
    blocks
        .find(|value| of(value) == Some(id) && !other(value))
        .and_then(|value| parse(value).ok())
}

pub(crate) fn parse(value: Value) -> Result<Block, serde_json::Error> {
    let file = originals::original(&value);
    let wire: Wire = serde_json::from_value(value)?;
    let kind = kind_of(&wire.kind);
    let text = |text: Option<WireText>| {
        let text = text.and_then(|text| text.markdown.or(text.plain));
        rich::parse(&text.unwrap_or_default())
    };
    let source = wire.source.and_then(|source| {
        let provider = source.provider.and_then(|provider| provider.name);
        Some((source.url?, provider))
    });
    let side = |side: &Option<Value>| {
        let side = side.as_ref()?.as_f64()?;
        (1.0..=10_000.0).contains(&side).then_some(side as u32)
    };
    let shape = wire.embed.as_ref();
    let shape = shape.and_then(|embed| side(&embed.width).zip(side(&embed.height)));
    let embed = wire.embed.and_then(|embed| embed.source_url.or(embed.url));
    let source = source.or_else(|| Some((embed?, None)));
    let shows_page = matches!(kind, Kind::Embed | Kind::Link);
    let film = source.as_ref().filter(|_| shows_page);
    let film = film.and_then(|(url, _)| film::film(url, shape));
    let (by, at) = match wire.connection {
        Some(connection) => (connection.connected_by, connection.connected_at),
        None => (None, None),
    };
    let by = by.or(wire.user);
    Ok(Block {
        id: wire.id,
        comments: wire.comment_count,
        kind,
        title: wire
            .title
            .filter(|title| !title.trim().is_empty())
            .map(Into::into),
        description: text(wire.description),
        text: text(wire.content),
        source: source
            .filter(|(url, _)| links::is_web(url))
            .map(|(url, name)| Source {
                name: name
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| links::host(&url).into())
                    .into(),
                url: url.into(),
            }),
        picture: wire.image.and_then(picture),
        file,
        film,
        added_by_home: by.as_ref().and_then(WireUser::home),
        added_by: by.and_then(|user| user.name).map(Into::into),
        added: at.or(wire.created_at).as_deref().and_then(day),
    })
}

fn picture(image: WireImage) -> Option<Picture> {
    let side = |version: &WireVersion| Some((version.width?, version.height?));
    let is_wide = |(width, height): (u32, u32)| width > height;
    let shown = image.small.as_ref().and_then(side);
    let size = image.width.zip(image.height);
    let size = size.filter(|(width, height)| *width > 0 && *height > 0);
    // A photo can be saved on its side, with a mark that says so. The small
    // version has the correct shape.
    let turned = size.zip(shown).is_some_and(|(size, shown)| {
        size.0 != size.1 && shown.0 != shown.1 && is_wide(size) != is_wide(shown)
    });
    let backup = image.large.and_then(|large| large.src_2x.or(large.src));
    Some(Picture {
        url: image.src.filter(|url| links::is_web(url))?.into(),
        backup: backup.filter(|url| links::is_web(url)).map(Into::into),
        size: size.map(|(width, height)| {
            if turned {
                (height, width)
            } else {
                (width, height)
            }
        }),
    })
}

/// "2024-08-03T01:37:15Z" is "3 Aug 2024".
/// The day of a time that the server wrote.
pub fn day(time: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = time.get(..10)?.split('-').map(str::parse::<usize>);
    let mut next = || parts.next()?.ok();
    let (year, month, day) = (next()?, next()?, next()?);
    let month = MONTHS.get(month.checked_sub(1)?)?;
    Some(format!("{day} {month} {year}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(json: &str) -> Block {
        parse(serde_json::from_str(json).unwrap()).unwrap()
    }

    #[test]
    fn a_block_has_all_its_data() {
        let image = block(
            r##"{"id":5,"type":"Image","title":"Hill","description":{"markdown":"*old*"},
            "source":{"url":"https://www.example.com/a?b","title":null,"provider":null},
            "image":{"src":"https://x/o","width":3000,"height":2000,"content_type":"image/jpeg","file_size":9,
                "small":{"src":"https://x/s","width":267,"height":400},
                "large":{"src":"https://x/l","src_2x":"https://x/l2"}},
            "user":{"name":"Eva"},"created_at":"2020-11-23T07:48:34Z",
            "connection":{"connected_at":"2024-08-03T01:37:15Z","connected_by":{"name":"Ana"}}}"##,
        );
        assert_eq!(image.kind, Kind::Image);
        assert!(image.description[0].spans[0].style.italic);
        assert_eq!(&*image.source.unwrap().name, "example.com");
        let picture = image.picture.unwrap();
        assert_eq!(picture.backup.as_deref(), Some("https://x/l2"));
        // The small version shows that the photo stands.
        assert_eq!(picture.size, Some((2000, 3000)));
        assert_eq!(image.file.unwrap().extension, "jpg");
        assert_eq!(image.added_by.as_deref(), Some("Ana"));
        assert_eq!(image.added.as_deref(), Some("3 Aug 2024"));
    }

    #[test]
    fn missing_and_bad_data_leave_a_hole() {
        let text = block(
            r#"{"id":1,"type":"Text","title":" ","content":{"plain":"words"},
            "source":{"url":"file:///etc/passwd"},"image":{"src":"javascript:x"},
            "user":{"name":"Eva"},"created_at":"2020-13-01"}"#,
        );
        assert_eq!((text.title, text.source, text.picture), (None, None, None));
        assert_eq!(text.text[0].text, "words");
        assert_eq!((text.added_by.as_deref(), text.added), (Some("Eva"), None));
        let video = block(
            r#"{"id":1,"type":"Embed","embed":{"url":"https://p/1","source_url":"https://v.org/2"}}"#,
        );
        assert_eq!(&*video.source.as_ref().unwrap().url, "https://v.org/2");
        assert_eq!((video.media(), video.film), (None, None));
        let video = block(
            r#"{"id":1,"type":"Embed","source":{"url":"https://youtu.be/aqz-KE-bpKQ"},
            "embed":{"type":"video","width":640,"height":360.0,"html":"<iframe>"}}"#,
        );
        assert_eq!(video.media(), Some(Media::Page));
        assert_eq!(video.film.unwrap().size, (640, 360));
        // The source of an image is only a link.
        let image = block(
            r#"{"id":1,"type":"Image","source":{"url":"https://youtu.be/aqz-KE-bpKQ"},
            "embed":{"width":"wide"}}"#,
        );
        assert_eq!(image.media(), None);
    }

    #[test]
    fn finds_a_block_in_a_page() {
        let page =
            br#"{"data":[{"id":1,"type":"Channel"},{"id":2,"type":7},{"id":1,"type":"Text"}]}"#;
        assert_eq!(find(page, 1).unwrap().kind, Kind::Text);
        assert!(find(page, 2).is_none() && find(page, 3).is_none());
        assert!(find(b"no json", 1).is_none());
    }
}

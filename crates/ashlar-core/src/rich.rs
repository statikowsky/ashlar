//! Text with a format: Markdown as a flat list of parts, which a UI can draw
//! one below the other.

use std::ops::Range;
use std::sync::Arc;

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::links;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PartKind {
    #[default]
    Text,
    /// From 1 (the largest) to 6.
    Heading(u8),
    Code,
    /// A horizontal line; it has no text.
    Rule,
}

/// A paragraph, a heading, or an item of a list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub kind: PartKind,
    /// The part is in this number of quotes, one inside the other.
    pub quotes: usize,
    /// The part is in this number of lists.
    pub lists: usize,
    /// What a list shows before its item: "•" or "3.".
    pub marker: Option<String>,
    pub text: String,
    /// All of `text`, in its order.
    pub spans: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// Bytes of the text.
    pub range: Range<usize>,
    pub style: Style,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// Always a web address: other people write these texts.
    pub link: Option<Arc<str>>,
}

#[derive(Default)]
struct Builder {
    parts: Vec<Part>,
    part: Option<Part>,
    styles: Vec<Style>,
    quotes: usize,
    /// The number of the next item, or nothing in a list with bullets.
    lists: Vec<Option<u64>>,
}

/// Are.na shows a line break in the source as a line break, and so does this.
pub fn parse(markdown: &str) -> Vec<Part> {
    let mut builder = Builder::default();
    for event in Parser::new_ext(markdown, Options::ENABLE_STRIKETHROUGH) {
        builder.take(event);
    }
    builder.end();
    builder.parts
}

impl Builder {
    fn take(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => match tag {
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => self.pop(),
                TagEnd::Link | TagEnd::Image => self.pop(),
                TagEnd::BlockQuote(_) => {
                    self.end();
                    self.quotes = self.quotes.saturating_sub(1);
                }
                TagEnd::List(_) => {
                    self.end();
                    self.lists.pop();
                }
                _ => self.end(),
            },
            Event::Text(text) => self.push(&text, false),
            Event::Code(text) => self.push(&text, true),
            Event::SoftBreak | Event::HardBreak => self.push("\n", false),
            Event::Html(html) | Event::InlineHtml(html) => self.push(&without_tags(&html), false),
            Event::Rule => {
                self.begin(PartKind::Rule, None);
                self.parts.extend(self.part.take());
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        let mut style = self.styles.last().cloned().unwrap_or_default();
        match tag {
            Tag::Emphasis => style.italic = true,
            Tag::Strong => style.bold = true,
            Tag::Strikethrough => style.strike = true,
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                style.link = links::is_web(&dest_url).then(|| (&*dest_url).into());
            }
            Tag::Paragraph => {
                // The first paragraph of a list item is on the line of its
                // marker.
                let empty = |part: &Part| part.marker.is_some() && part.text.is_empty();
                if !self.part.as_ref().is_some_and(empty) {
                    self.begin(PartKind::Text, None);
                }
                return;
            }
            Tag::Heading { level, .. } => return self.begin(PartKind::Heading(level as u8), None),
            Tag::CodeBlock(CodeBlockKind::Fenced(_) | CodeBlockKind::Indented) => {
                return self.begin(PartKind::Code, None);
            }
            Tag::BlockQuote(_) => {
                self.end();
                self.quotes += 1;
                return;
            }
            Tag::List(first) => {
                self.end();
                self.lists.push(first);
                return;
            }
            Tag::Item => {
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}.", *number - 1)
                    }
                    _ => "•".into(),
                };
                return self.begin(PartKind::Text, Some(marker));
            }
            _ => return,
        }
        self.styles.push(style);
    }

    fn pop(&mut self) {
        self.styles.pop();
    }

    fn begin(&mut self, kind: PartKind, marker: Option<String>) {
        self.end();
        self.part = Some(Part {
            kind,
            quotes: self.quotes,
            lists: self.lists.len(),
            marker,
            ..Part::default()
        });
    }

    fn push(&mut self, text: &str, code: bool) {
        if text.is_empty() {
            return;
        }
        if self.part.is_none() {
            self.begin(PartKind::Text, None);
        }
        let mut style = self.styles.last().cloned().unwrap_or_default();
        style.code = code;
        if let Some(part) = &mut self.part {
            let start = part.text.len();
            part.text.push_str(text);
            let range = start..part.text.len();
            match part.spans.last_mut() {
                Some(last) if last.style == style => last.range.end = range.end,
                _ => part.spans.push(Span { range, style }),
            }
        }
    }

    fn end(&mut self) {
        let Some(mut part) = self.part.take() else {
            return;
        };
        let length = part.text.trim_end().len();
        part.text.truncate(length);
        part.spans.retain_mut(|span| {
            span.range.end = span.range.end.min(length);
            !span.range.is_empty()
        });
        if part.kind != PartKind::Code {
            part.spans = with_addresses(&part.text, part.spans);
        }
        if !part.text.trim().is_empty() || part.marker.is_some() {
            self.parts.push(part);
        }
    }
}

/// Makes a link of each web address in the text.
fn with_addresses(text: &str, spans: Vec<Span>) -> Vec<Span> {
    let mut result = Vec::with_capacity(spans.len());
    let addresses = addresses(text);
    for span in spans {
        if span.style.link.is_some() || span.style.code {
            result.push(span);
            continue;
        }
        let mut at = span.range.start;
        let mut add = |range: Range<usize>, link: Option<Arc<str>>| {
            if !range.is_empty() {
                let style = Style {
                    link,
                    ..span.style.clone()
                };
                result.push(Span { range, style });
            }
        };
        for address in &addresses {
            let start = address.start.max(at);
            let end = address.end.min(span.range.end);
            if start < end {
                add(at..start, None);
                add(start..end, Some(text[address.clone()].into()));
                at = end;
            }
        }
        add(at..span.range.end, None);
    }
    result
}

fn addresses(text: &str) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    for (start, _) in text.match_indices("http") {
        let rest = &text[start..];
        if !links::is_web(rest) || found.last().is_some_and(|last| start < last.end) {
            continue;
        }
        let end = rest.find(|char: char| char.is_whitespace() || "<>\"”’".contains(char));
        let mut address = &rest[..end.unwrap_or(rest.len())];
        // The end of the sentence is not a part of the address.
        while let Some(shorter) = address.strip_suffix(['.', ',', ';', ':', '!', '?', ')', ']']) {
            if address.ends_with(')') && shorter.contains('(') {
                break;
            }
            address = shorter;
        }
        found.push(start..start + address.len());
    }
    found
}

/// The text of a piece of HTML.
fn without_tags(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some((before, tag)) = rest.split_once('<') {
        text.push_str(before);
        if tag.to_ascii_lowercase().starts_with("br") {
            text.push('\n');
        }
        rest = tag.split_once('>').map_or("", |(_, after)| after);
    }
    text.push_str(rest);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(markdown: &str) -> Vec<String> {
        parse(markdown).into_iter().map(|part| part.text).collect()
    }

    /// The links of the first part: text and address.
    fn links(markdown: &str) -> Vec<(String, String)> {
        let part = parse(markdown).remove(0);
        let links = part.spans.iter().filter_map(|span| {
            let link = span.style.link.as_ref()?;
            Some((part.text[span.range.clone()].into(), link.to_string()))
        });
        links.collect()
    }

    #[test]
    fn the_parts_of_a_text() {
        let parts =
            parse("# Title\nfirst\nsecond\n\n> a quote\n> > inside\n\n---\n```\nlet a;\n```");
        let found: Vec<_> = parts
            .iter()
            .map(|part| (part.kind, part.quotes, &*part.text))
            .collect();
        assert_eq!(
            found,
            [
                (PartKind::Heading(1), 0, "Title"),
                (PartKind::Text, 0, "first\nsecond"),
                (PartKind::Text, 1, "a quote"),
                (PartKind::Text, 2, "inside"),
                (PartKind::Rule, 0, ""),
                (PartKind::Code, 0, "let a;"),
            ]
        );
        assert!(parse(" \n ").is_empty());
    }

    #[test]
    fn a_list_in_a_list() {
        let parts = parse("3. three\n4. four\n   - inside\n5. five\n\n- loose\n\n  more\n- last");
        let found: Vec<_> = parts
            .iter()
            .map(|part| (part.lists, part.marker.as_deref(), &*part.text))
            .collect();
        assert_eq!(
            found,
            [
                (1, Some("3."), "three"),
                (1, Some("4."), "four"),
                (2, Some("•"), "inside"),
                (1, Some("5."), "five"),
                (1, Some("•"), "loose"),
                (1, None, "more"),
                (1, Some("•"), "last"),
            ]
        );
    }

    #[test]
    fn the_styles_cover_the_text_in_order() {
        let part = parse("a *b **c*** ~~d~~ `e`").remove(0);
        let mut end = 0;
        for span in &part.spans {
            assert_eq!(span.range.start, end);
            end = span.range.end;
        }
        assert_eq!(end, part.text.len());
        let style = |text: &str| {
            let at = part.text.find(text).unwrap();
            let span = part.spans.iter().find(|span| span.range.contains(&at));
            span.unwrap().style.clone()
        };
        assert_eq!(style("a"), Style::default());
        assert!(style("b").italic && !style("b").bold);
        assert!(style("c").italic && style("c").bold);
        assert!(style("d").strike && style("e").code);
    }

    #[test]
    fn only_a_web_address_is_a_link() {
        let link = |text: &str, to: &str| vec![(text.to_owned(), to.to_owned())];
        assert_eq!(links("[a](https://x.org)"), link("a", "https://x.org"));
        for bad in ["[a](file:///etc/passwd)", "[a](javascript:x)", "[a](b)"] {
            assert!(links(bad).is_empty(), "{bad}");
        }
        assert_eq!(
            links("see https://x.org/a_b_(c)."),
            link("https://x.org/a_b_(c)", "https://x.org/a_b_(c)")
        );
        assert_eq!(
            links("(http://x.org)"),
            link("http://x.org", "http://x.org")
        );
        assert_eq!(
            links("**é https://x.org/a_y_b** z"),
            link("https://x.org/a_y_b", "https://x.org/a_y_b")
        );
        assert!(links("`https://x.org`").is_empty());
        assert!(links("https:// is not one").is_empty());
    }

    #[test]
    fn html_becomes_text() {
        assert_eq!(texts("a<br>b <b>c</b>"), ["a\nb c"]);
        assert_eq!(texts("<div>\nx <i>y</i>\n</div>"), ["\nx y"]);
        assert_eq!(without_tags("a < b"), "a ");
    }
}

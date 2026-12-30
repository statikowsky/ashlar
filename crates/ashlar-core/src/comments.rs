//! The comments on a block. They come only when the user opens them, and
//! nothing keeps them on the disk.

use std::collections::HashSet;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde::Deserialize;

use crate::api::Error;
use crate::connect::Change;
use crate::engine::{Engine, Event, Shared};
use crate::model::WireOwner;
use crate::news::seconds;
use crate::rich::{self, Part};

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub id: u64,
    pub who: Arc<str>,
    /// The address of the page of that person.
    pub home: Option<Arc<str>>,
    pub text: Vec<Part>,
    /// The number of seconds since 1970, or 0.
    pub at: u64,
    /// The user wrote it, thus the user can delete it.
    pub is_own: bool,
}

/// A new comment of the user.
#[derive(Clone, Debug)]
pub struct Remark {
    pub number: u64,
    pub block: u64,
    pub text: String,
    /// The comments from before the first try, if the answer to it was lost.
    /// The comment can be on Are.na already.
    pub known: Option<HashSet<u64>>,
}

#[derive(Deserialize)]
struct Wire {
    id: u64,
    body: Option<WireBody>,
    created_at: Option<String>,
    user: Option<WireOwner>,
}

#[derive(Deserialize)]
struct WireBody {
    markdown: Option<String>,
    plain: Option<String>,
}

#[derive(Deserialize)]
struct WirePage {
    data: Vec<Wire>,
    meta: WireMeta,
}

#[derive(Deserialize)]
struct WireMeta {
    total_count: usize,
}

impl Wire {
    fn source(&self) -> &str {
        let body = self.body.as_ref();
        let text = body.and_then(|body| body.markdown.as_ref().or(body.plain.as_ref()));
        text.map_or("", String::as_str)
    }

    fn comment(self, user: u64) -> Comment {
        let owner = self.user.as_ref();
        let home = owner.and_then(WireOwner::home);
        Comment {
            id: self.id,
            text: rich::parse(self.source()),
            at: self.created_at.as_deref().and_then(seconds).unwrap_or(0),
            is_own: home.as_deref() == Some(&*crate::page::person(user, false)),
            home,
            who: self
                .user
                .and_then(|user| user.name)
                .unwrap_or_default()
                .into(),
        }
    }
}

/// The comments of a page, the oldest one first, and the number of all.
pub(crate) struct Comments {
    list: Vec<Wire>,
    total: usize,
}

impl Comments {
    pub fn parse(json: &[u8]) -> Result<Self, serde_json::Error> {
        let page: WirePage = serde_json::from_slice(json)?;
        let mut list = page.data;
        // The server does not promise an order in a page.
        list.sort_by(|a, b| (&a.created_at, a.id).cmp(&(&b.created_at, b.id)));
        Ok(Self {
            list,
            total: page.meta.total_count,
        })
    }

    /// The user's comment with this text that was not there before.
    fn find(self, remark: &Remark, known: &HashSet<u64>, user: u64) -> Option<Comment> {
        let same = |wire: &Wire| {
            let (there, new) = (wire.source(), remark.text.as_str());
            !known.contains(&wire.id) && there.split_whitespace().eq(new.split_whitespace())
        };
        let list = self.list.into_iter().rev().filter(same);
        let mut comments = list.map(|wire| wire.comment(user));
        comments.find(|comment| comment.is_own)
    }
}

pub(crate) fn parse_one(json: &[u8], user: u64) -> Result<Comment, serde_json::Error> {
    serde_json::from_slice::<Wire>(json).map(|wire| wire.comment(user))
}

impl Engine {
    /// Gets a page of the comments, the newest ones first:
    /// [`Event::Comments`] has the answer.
    pub fn find_comments(&self, block: u64, page: u32) {
        self.in_background(move |shared| {
            let session = shared.store.session();
            let answer = shared.comments(block, page);
            // The user signed out during the request.
            if shared.store.session() != session {
                return;
            }
            (shared.sink)(match answer {
                Ok(comments) => {
                    let user = shared.user();
                    let list = comments.list.into_iter();
                    Event::Comments {
                        block,
                        page,
                        total: comments.total,
                        comments: list.map(|wire| wire.comment(user)).collect(),
                    }
                }
                Err(error) => Event::CommentsFailed { block, error },
            });
        });
    }

    /// Writes a comment; [`Event::Commented`] has the answer.
    pub fn comment(&self, remark: Remark) {
        self.send(Change::Comment(remark));
    }

    /// Deletes a comment of the user; [`Event::Erased`] has the answer.
    pub fn erase(&self, block: u64, comment: u64) {
        self.send(Change::Erase { block, comment });
    }
}

impl Shared {
    fn user(&self) -> u64 {
        let account = self.store.account().ok().flatten();
        account.map_or(0, |account| account.id)
    }

    fn comments(&self, block: u64, page: u32) -> Result<Comments, Error> {
        loop {
            self.wait_for_budget();
            match self.client.comments(block, page) {
                Err(Error::RateLimited) => thread::sleep(Duration::from_millis(100)),
                answer => return answer,
            }
        }
    }

    pub(crate) fn comment(&self, remark: &Remark, token: &str) -> Result<Comment, Error> {
        let user = self.user();
        // The server has no key against double comments.
        if let Some(known) = &remark.known
            && let Some(comment) = self.comments(remark.block, 1)?.find(remark, known, user)
        {
            return Ok(comment);
        }
        self.client.comment(remark.block, &remark.text, user, token)
    }

    pub(crate) fn erase(&self, comment: u64, token: &str) -> Result<(), Error> {
        match self.client.erase(comment, token) {
            // The answer to the first try was possibly lost.
            Err(Error::NotFound) => Ok(()),
            answer => answer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Comments {
        let comment = |id: u64, user: u64, text: &str, day: u32| {
            serde_json::json!({
                "id": id, "type": "Comment", "created_at": format!("2026-01-{day:02}T00:00:00Z"),
                "body": { "markdown": text, "plain": "other" },
                "user": { "id": user, "type": "User", "name": "Eva", "slug": "eva" },
            })
        };
        let mut data = vec![
            comment(4, 8, "Yes", 3),
            comment(3, 7, "**Yes** I do\n", 2),
            comment(2, 7, "Yes", 1),
        ];
        data.push(serde_json::json!({ "id": 5, "body": null, "user": null }));
        let json = serde_json::json!({ "data": data, "meta": { "total_count": 60 } });
        Comments::parse(json.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn the_oldest_comment_is_the_first_one() {
        let page = page();
        assert_eq!(page.total, 60);
        let comments: Vec<_> = page.list.into_iter().map(|wire| wire.comment(7)).collect();
        let ids: Vec<_> = comments.iter().map(|comment| comment.id).collect();
        assert_eq!(ids, [5, 2, 3, 4]);
        let own: Vec<_> = comments.iter().map(|comment| comment.is_own).collect();
        assert_eq!(own, [false, true, true, false]);
        assert_eq!(comments[2].text[0].text, "Yes I do");
        assert_eq!(comments[2].home.as_deref(), Some("@user/7"));
        assert!(comments[2].at > 1_700_000_000);
    }

    #[test]
    fn a_lost_comment_is_a_new_one_of_the_user() {
        let find = |text: &str, known: &[u64]| {
            let known = known.iter().copied().collect();
            let remark = Remark {
                number: 1,
                block: 1,
                text: text.into(),
                known: None,
            };
            page().find(&remark, &known, 7).map(|comment| comment.id)
        };
        assert_eq!(find("**Yes**  I do", &[2]), Some(3));
        assert_eq!(find("**Yes** I do", &[2, 3]), None);
        assert_eq!(find("No", &[]), None);
        // The newest one with this text is of another person.
        assert_eq!(find("Yes", &[]), Some(2));
    }
}

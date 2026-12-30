//! The channels that the user follows. Other people can have thousands of
//! them, so each page comes only when the user looks at it, and there is no
//! offline copy of the channels.

use std::time::Duration;

use crate::PER_PAGE;
use crate::api::{Contents, Error};
use crate::engine::{Engine, Event, Shared};
use crate::store::{CachedPage, FOLLOWING};

impl Engine {
    /// Gets a page of the list: the local one at once, then the one of the
    /// server if it is different.
    pub fn find_following(&self, page: u32) {
        self.in_background(move |shared| shared.find_following(page));
    }

    /// True when the user wants to see the list.
    pub fn shows_following(&self) -> bool {
        self.shared.store.shows_following().unwrap_or(true)
    }

    pub fn show_following(&self, on: bool) {
        let session = self.shared.store.session();
        self.in_background(move |shared| {
            if let Err(error) = shared.store.set_following(session, on) {
                eprintln!("ashlar: the setting is not saved: {error}");
            }
        });
    }
}

impl Shared {
    fn find_following(&self, page: u32) {
        let session = self.store.session();
        let Ok(Some(account)) = self.store.account() else {
            return (self.sink)(Event::FollowingFailed(page));
        };
        let cached = self.store.page(FOLLOWING, page).ok().flatten();
        let tell = |data: CachedPage| {
            (self.sink)(Event::Following {
                page,
                channels: data.items,
                total: data.total,
            });
        };
        let etag = cached.as_ref().and_then(|cached| cached.etag.clone());
        if let Some(cached) = cached {
            tell(cached);
        }
        let answer = loop {
            self.wait_for_budget();
            match self.client.followed_by(account.id, page, etag.as_deref()) {
                Err(Error::RateLimited) => std::thread::sleep(Duration::from_millis(100)),
                answer => break answer,
            }
        };
        // The user signed out during the request.
        if self.store.session() != session {
            return;
        }
        match answer {
            Ok(Contents::New {
                items,
                total,
                etag,
                raw,
            }) => {
                let data = CachedPage { etag, items, total };
                let _ = self.store.save_page(session, FOLLOWING, page, &data, &raw);
                tell(data);
            }
            Ok(Contents::NotModified) => {}
            Err(_) => (self.sink)(Event::FollowingFailed(page)),
        }
    }
}

/// The page that has the item at this place of a list.
pub fn page_at(index: usize) -> u32 {
    (index / PER_PAGE) as u32 + 1
}

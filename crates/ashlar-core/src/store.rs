//! The local cache of channels, in SQLite. One row is one API page: opening
//! a channel reads a few rows, and an ETag belongs to one page.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, Result, params};

use crate::PER_PAGE;
use crate::model::{ChannelInfo, Item};

/// The cache has no user data, so another version starts with an empty one.
const VERSION: i32 = 1;

pub struct Store(Mutex<Connection>);

pub struct CachedChannel {
    pub info: ChannelInfo,
    pub pages: Vec<(u32, Vec<Item>)>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::prepare(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(db: Connection) -> Result<Self> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != VERSION {
            db.execute_batch(
                "BEGIN;
                 DROP TABLE IF EXISTS pages;
                 DROP TABLE IF EXISTS channels;
                 CREATE TABLE channels (
                     slug TEXT PRIMARY KEY, info TEXT NOT NULL,
                     opened INTEGER NOT NULL DEFAULT 0
                 ) WITHOUT ROWID;
                 CREATE TABLE pages (
                     slug TEXT NOT NULL, page INTEGER NOT NULL, etag TEXT, items TEXT NOT NULL,
                     PRIMARY KEY (slug, page)
                 );
                 COMMIT;",
            )?;
            db.pragma_update(None, "user_version", VERSION)?;
        }
        Ok(Self(Mutex::new(db)))
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn load(&self, slug: &str) -> Result<Option<CachedChannel>> {
        let db = self.db();
        let info: Option<String> = db
            .prepare_cached("SELECT info FROM channels WHERE slug = ?1")?
            .query_row([slug], |row| row.get(0))
            .optional()?;
        let Some(info) = info.and_then(|json| serde_json::from_str(&json).ok()) else {
            return Ok(None);
        };
        let mut query =
            db.prepare_cached("SELECT page, items FROM pages WHERE slug = ?1 ORDER BY page")?;
        let pages = query
            .query_map([slug], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?
            .filter_map(|row| {
                let (page, json) = row.ok()?;
                Some((page, serde_json::from_str(&json).ok()?))
            })
            .collect();
        Ok(Some(CachedChannel { info, pages }))
    }

    pub fn save_info(&self, info: &ChannelInfo) -> Result<()> {
        self.db()
            .prepare_cached(
                "INSERT INTO channels (slug, info) VALUES (?1, ?2)
                 ON CONFLICT (slug) DO UPDATE SET info = excluded.info",
            )?
            .execute(params![&*info.slug, json(info)?])?;
        Ok(())
    }

    /// Saves a page, and removes the pages after the end of the channel.
    pub fn save_page(
        &self,
        slug: &str,
        page: u32,
        etag: Option<&str>,
        items: &[Item],
        total: usize,
    ) -> Result<()> {
        let items = json(items)?;
        let db = self.db();
        db.prepare_cached("REPLACE INTO pages (slug, page, etag, items) VALUES (?1, ?2, ?3, ?4)")?
            .execute(params![slug, page, etag, items])?;
        let last = total.div_ceil(PER_PAGE).max(1) as u32;
        db.prepare_cached("DELETE FROM pages WHERE slug = ?1 AND page > ?2")?
            .execute(params![slug, last])?;
        Ok(())
    }

    pub fn etag(&self, slug: &str, page: u32) -> Result<Option<String>> {
        let etag = self
            .db()
            .prepare_cached("SELECT etag FROM pages WHERE slug = ?1 AND page = ?2")?
            .query_row(params![slug, page], |row| row.get(0))
            .optional()?;
        Ok(etag.flatten())
    }

    /// Notes that the user opened the channel at the time `now`.
    pub fn mark_opened(&self, slug: &str, now: u64) -> Result<()> {
        self.db()
            .prepare_cached("UPDATE channels SET opened = ?2 WHERE slug = ?1")?
            .execute(params![slug, now as i64])?;
        Ok(())
    }

    /// The channel that was open last.
    pub fn last_opened(&self) -> Result<Option<String>> {
        self.db()
            .prepare_cached(
                "SELECT slug FROM channels WHERE opened > 0 ORDER BY opened DESC LIMIT 1",
            )?
            .query_row([], |row| row.get(0))
            .optional()
    }
}

fn json(value: &(impl serde::Serialize + ?Sized)) -> Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    fn info(slug: &str) -> ChannelInfo {
        ChannelInfo {
            id: 1,
            slug: slug.into(),
            title: "T".into(),
            owner: "O".into(),
            total: 60,
        }
    }

    fn item(id: u64) -> Item {
        Item {
            id,
            kind: Kind::Text,
            title: Some("t".into()),
            text: None,
            thumb: None,
            slug: None,
            owner: None,
            count: 0,
        }
    }

    #[test]
    fn a_channel_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        {
            let store = Store::open(&path).unwrap();
            assert!(store.load("a").unwrap().is_none());
            store.save_info(&info("a")).unwrap();
            store.save_info(&info("b")).unwrap();
            store.save_page("a", 2, None, &[item(9)], 60).unwrap();
            store
                .save_page("a", 1, Some("tag"), &[item(1), item(2)], 60)
                .unwrap();
            store.mark_opened("b", 5).unwrap();
            store.mark_opened("a", 7).unwrap();
            // New channel data must not forget the time.
            store.save_info(&info("a")).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let channel = store.load("a").unwrap().unwrap();
        assert_eq!(channel.info, info("a"));
        assert_eq!(
            channel.pages,
            [(1, vec![item(1), item(2)]), (2, vec![item(9)])]
        );
        assert_eq!(store.etag("a", 1).unwrap().as_deref(), Some("tag"));
        assert_eq!(store.etag("a", 2).unwrap(), None);
        assert_eq!(store.last_opened().unwrap().as_deref(), Some("a"));
    }

    #[test]
    fn a_smaller_channel_loses_its_last_pages() {
        let store = Store::in_memory().unwrap();
        store.save_info(&info("a")).unwrap();
        store.save_page("a", 2, None, &[item(9)], 60).unwrap();
        store.save_page("a", 1, None, &[item(1)], 1).unwrap();
        assert_eq!(store.load("a").unwrap().unwrap().pages.len(), 1);
    }
}

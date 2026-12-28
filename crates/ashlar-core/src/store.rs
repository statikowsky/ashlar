//! The local cache of channels, in SQLite. One row is one API page: opening
//! a channel reads a few rows, and an ETag belongs to one page.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, Result, params};

use crate::PER_PAGE;
use crate::model::{Account, ChannelInfo, Item};

/// The cache has no user data, so another version starts with an empty one.
const VERSION: i32 = 2;

/// The list of the user's channels has pages like a channel. A slug cannot
/// contain "@".
pub const MY_CHANNELS: &str = "@channels";

pub struct Store {
    db: Mutex<Connection>,
    /// Changes at each [`Store::wipe`]. An answer to a request from before a
    /// sign-out must not go into the empty cache.
    session: AtomicU64,
}

pub struct CachedChannel {
    pub info: ChannelInfo,
    pub pages: Vec<(u32, Vec<Item>)>,
}

/// One API page.
#[derive(Debug, PartialEq)]
pub struct CachedPage {
    pub etag: Option<String>,
    pub items: Vec<Item>,
    pub total: usize,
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
        // Deleted data is overwritten: a sign-out must remove it for real.
        db.pragma_update(None, "secure_delete", "ON")?;
        let version: i32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != VERSION {
            db.execute_batch(
                "BEGIN;
                 DROP TABLE IF EXISTS pages;
                 DROP TABLE IF EXISTS channels;
                 DROP TABLE IF EXISTS account;
                 CREATE TABLE channels (
                     slug TEXT PRIMARY KEY, info TEXT NOT NULL,
                     opened INTEGER NOT NULL DEFAULT 0
                 ) WITHOUT ROWID;
                 CREATE TABLE pages (
                     slug TEXT NOT NULL, page INTEGER NOT NULL, etag TEXT,
                     items TEXT NOT NULL, total INTEGER NOT NULL,
                     PRIMARY KEY (slug, page)
                 );
                 CREATE TABLE account (id INTEGER PRIMARY KEY CHECK (id = 0), info TEXT NOT NULL);
                 COMMIT;",
            )?;
            db.pragma_update(None, "user_version", VERSION)?;
        }
        Ok(Self {
            db: Mutex::new(db),
            session: AtomicU64::new(0),
        })
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    /// The number to give to the `save` functions. Get it before the request.
    pub fn session(&self) -> u64 {
        self.session.load(Ordering::Acquire)
    }

    /// The database for a write, if `session` did not end.
    fn db_in(&self, session: u64) -> Option<MutexGuard<'_, Connection>> {
        let db = self.db();
        (self.session() == session).then_some(db)
    }

    /// Deletes everything, for a sign-out.
    pub fn wipe(&self) -> Result<()> {
        let db = self.db();
        self.session.fetch_add(1, Ordering::AcqRel);
        db.execute_batch("DELETE FROM pages; DELETE FROM channels; DELETE FROM account;")?;
        // The write-ahead log still has the old rows.
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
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
        let pages = pages(&db, slug)?;
        Ok(Some(CachedChannel { info, pages }))
    }

    /// The cached list of the user's channels.
    pub fn my_channels(&self) -> Result<Vec<Item>> {
        let pages = pages(&self.db(), MY_CHANNELS)?;
        Ok(pages.into_iter().flat_map(|(_, items)| items).collect())
    }

    pub fn save_info(&self, session: u64, info: &ChannelInfo) -> Result<()> {
        let Some(db) = self.db_in(session) else {
            return Ok(());
        };
        db.prepare_cached(
            "INSERT INTO channels (slug, info) VALUES (?1, ?2)
             ON CONFLICT (slug) DO UPDATE SET info = excluded.info",
        )?
        .execute(params![&*info.slug, json(info)?])?;
        Ok(())
    }

    /// Saves a page, and removes the pages after the end of the channel.
    pub fn save_page(&self, session: u64, slug: &str, page: u32, data: &CachedPage) -> Result<()> {
        let items = json(&data.items)?;
        let Some(db) = self.db_in(session) else {
            return Ok(());
        };
        db.prepare_cached(
            "REPLACE INTO pages (slug, page, etag, items, total) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![slug, page, data.etag, items, data.total as i64])?;
        let last = data.total.div_ceil(PER_PAGE).max(1) as u32;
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

    pub fn page(&self, slug: &str, page: u32) -> Result<Option<CachedPage>> {
        self.db()
            .prepare_cached("SELECT etag, items, total FROM pages WHERE slug = ?1 AND page = ?2")?
            .query_row(params![slug, page], |row| {
                Ok((row.get(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
            })
            .optional()
            .map(|row| {
                let (etag, items, total) = row?;
                Some(CachedPage {
                    etag,
                    items: serde_json::from_str(&items).ok()?,
                    total: total as usize,
                })
            })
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

    pub fn account(&self) -> Result<Option<Account>> {
        let json: Option<String> = self
            .db()
            .query_row("SELECT info FROM account", [], |row| row.get(0))
            .optional()?;
        Ok(json.and_then(|json| serde_json::from_str(&json).ok()))
    }

    pub fn save_account(&self, session: u64, account: &Account) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            db.execute(
                "REPLACE INTO account (id, info) VALUES (0, ?1)",
                [json(account)?],
            )?;
        }
        Ok(())
    }
}

fn pages(db: &Connection, slug: &str) -> Result<Vec<(u32, Vec<Item>)>> {
    let mut query =
        db.prepare_cached("SELECT page, items FROM pages WHERE slug = ?1 ORDER BY page")?;
    let rows = query.query_map([slug], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?;
    Ok(rows
        .filter_map(|row| {
            let (page, json) = row.ok()?;
            Some((page, serde_json::from_str(&json).ok()?))
        })
        .collect())
}

fn json(value: &(impl serde::Serialize + ?Sized)) -> Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, Visibility};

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
            visibility: Visibility::Private,
        }
    }

    fn page(ids: &[u64], etag: Option<&str>, total: usize) -> CachedPage {
        CachedPage {
            etag: etag.map(Into::into),
            items: ids.iter().copied().map(item).collect(),
            total,
        }
    }

    #[test]
    fn a_channel_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        {
            let store = Store::open(&path).unwrap();
            assert!(store.load("a").unwrap().is_none());
            store.save_info(0, &info("a")).unwrap();
            store.save_info(0, &info("b")).unwrap();
            store.save_page(0, "a", 2, &page(&[9], None, 60)).unwrap();
            store
                .save_page(0, "a", 1, &page(&[1, 2], Some("tag"), 60))
                .unwrap();
            store.mark_opened("b", 5).unwrap();
            store.mark_opened("a", 7).unwrap();
            // New channel data must not forget the time.
            store.save_info(0, &info("a")).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let channel = store.load("a").unwrap().unwrap();
        assert_eq!(channel.info, info("a"));
        assert_eq!(
            channel.pages,
            [(1, vec![item(1), item(2)]), (2, vec![item(9)])]
        );
        assert_eq!(
            store.page("a", 1).unwrap(),
            Some(page(&[1, 2], Some("tag"), 60))
        );
        assert_eq!(store.etag("a", 1).unwrap().as_deref(), Some("tag"));
        assert_eq!(store.etag("a", 2).unwrap(), None);
        assert_eq!(store.last_opened().unwrap().as_deref(), Some("a"));
    }

    #[test]
    fn a_smaller_channel_loses_its_last_pages() {
        let store = Store::in_memory().unwrap();
        store.save_info(0, &info("a")).unwrap();
        store.save_page(0, "a", 2, &page(&[9], None, 60)).unwrap();
        store.save_page(0, "a", 1, &page(&[1], None, 1)).unwrap();
        assert_eq!(store.load("a").unwrap().unwrap().pages.len(), 1);
    }

    #[test]
    fn a_wipe_deletes_all_and_stops_late_answers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        let store = Store::open(&path).unwrap();
        let account = Account {
            id: 7,
            name: "SecretName".into(),
        };
        let session = store.session();
        store.save_account(session, &account).unwrap();
        store.save_info(session, &info("a")).unwrap();
        store
            .save_page(session, MY_CHANNELS, 1, &page(&[1], None, 1))
            .unwrap();
        assert_eq!(store.account().unwrap(), Some(account.clone()));
        store.wipe().unwrap();
        // The answers of requests from before the wipe.
        store.save_account(session, &account).unwrap();
        store.save_info(session, &info("a")).unwrap();
        store
            .save_page(session, MY_CHANNELS, 1, &page(&[1], None, 1))
            .unwrap();
        assert_eq!(store.account().unwrap(), None);
        assert!(store.load("a").unwrap().is_none());
        assert!(store.my_channels().unwrap().is_empty());
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            assert!(!bytes.windows(10).any(|part| part == b"SecretName"));
        }
    }
}

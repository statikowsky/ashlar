//! The local channels, in SQLite. One row is one API page: opening a channel
//! reads a few rows, and an ETag belongs to one page. A page has the slim
//! items for the grid, and the full JSON of the server.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Result, params};
use serde::{Deserialize, Serialize};

use crate::PER_PAGE;
use crate::model::{self, Account, ChannelInfo, Item, Key};
use crate::news::NOTICES;
use crate::order::{BlockOrder, ChannelOrder};
use crate::page;
use crate::sight::Sight;
use crate::thumbs::ThumbKey;

/// The oldest version that Ashlar can upgrade. Older data was only a cache.
const FIRST_VERSION: i32 = 2;

/// The tables of [`FIRST_VERSION`].
const TABLES: &str = "BEGIN;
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
    COMMIT;";

/// Each upgrade is one version more. The offline copy is in this database, so
/// a change of the tables is a new line here, and never a change of an old one.
const UPGRADES: [&str; 5] = [
    // The full JSON of a page. Without the ETag, the server sends it again.
    "ALTER TABLE pages ADD COLUMN raw BLOB;
     UPDATE pages SET etag = NULL;
     CREATE TABLE settings (name TEXT PRIMARY KEY) WITHOUT ROWID;
     CREATE TABLE copied (
         slug TEXT PRIMARY KEY, updated TEXT NOT NULL, time INTEGER NOT NULL
     ) WITHOUT ROWID;",
    // The original images and files: the folder of a channel, and the file of
    // each of its blocks.
    "ALTER TABLE copied ADD COLUMN originals INTEGER NOT NULL DEFAULT 0;
     CREATE TABLE folders (channel INTEGER PRIMARY KEY, name TEXT NOT NULL);
     CREATE TABLE originals (
         channel INTEGER NOT NULL, block INTEGER NOT NULL,
         url TEXT NOT NULL, name TEXT NOT NULL,
         PRIMARY KEY (channel, block)
     ) WITHOUT ROWID;
     CREATE INDEX originals_url ON originals (url);",
    // A setting can have a value.
    "ALTER TABLE settings ADD COLUMN value REAL;",
    // What the system found in the images; the number is a `ThumbKey`.
    "CREATE TABLE prints (
         image INTEGER PRIMARY KEY, version INTEGER NOT NULL, data BLOB NOT NULL
     );
     CREATE TABLE words (image INTEGER PRIMARY KEY, text TEXT NOT NULL);",
    // What the images show, in the numbers of the model.
    "CREATE TABLE scenes (
         image INTEGER PRIMARY KEY, version INTEGER NOT NULL, data BLOB NOT NULL
     );",
];

/// An edit of a block possibly does not change the date of its channel. Thus
/// each channel gets a check of all its pages after this time, in seconds.
const FULL_CHECK: u64 = 7 * 24 * 60 * 60;

/// The list of the user's channels has pages like a channel. A slug cannot
/// contain "@".
pub const MY_CHANNELS: &str = "@channels";
/// The list of the channels that the user follows.
pub const FOLLOWING: &str = "@following";

/// The name of the setting for the blocks of a channel, before its slug.
const BLOCK_ORDER: &str = "block order ";

/// The setting and the table of a part of the search in images.
fn names(sight: Sight) -> (&'static str, &'static str) {
    match sight {
        Sight::Scenes => ("scenes", "scenes"),
        Sight::Alike => ("alike", "prints"),
        Sight::Words => ("words", "words"),
    }
}

/// Where a window is on its screen, and its size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub is_maximized: bool,
    /// The name of the screen that the system gives.
    pub display: Option<String>,
}

pub struct Store {
    db: Mutex<Connection>,
    /// Changes at each [`Store::wipe`]. An answer to a request from before a
    /// sign-out must not go into the empty cache.
    session: AtomicU64,
    /// Goes up at each change of a page.
    changes: AtomicU64,
}

/// A page with another version can have other contents.
#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    row: i64,
    etag: Option<String>,
    bytes: Option<i64>,
}

/// The items of a page, and its full JSON.
type Contents = (Vec<Item>, Option<Vec<u8>>);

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
        if version < FIRST_VERSION {
            db.execute_batch(TABLES)?;
        }
        let version = version.max(FIRST_VERSION);
        let done = (version - FIRST_VERSION) as usize;
        for (index, upgrade) in UPGRADES.iter().enumerate().skip(done) {
            let next = FIRST_VERSION + index as i32 + 1;
            db.execute_batch(&format!(
                "BEGIN; {upgrade} PRAGMA user_version = {next}; COMMIT;"
            ))?;
        }
        Ok(Self {
            db: Mutex::new(db),
            session: AtomicU64::new(0),
            changes: AtomicU64::new(0),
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

    /// Deletes everything, for a sign-out. Gives the folder and the name of
    /// each original file, because nothing else knows them now.
    pub fn wipe(&self) -> Result<Vec<(String, String)>> {
        let db = self.db();
        self.session.fetch_add(1, Ordering::AcqRel);
        self.changes.fetch_add(1, Ordering::AcqRel);
        let files = db
            .prepare(
                "SELECT folders.name, originals.name FROM originals
                 JOIN folders USING (channel)",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_>>()?;
        db.execute_batch(
            "DELETE FROM pages; DELETE FROM channels; DELETE FROM account;
             DELETE FROM settings; DELETE FROM copied;
             DELETE FROM folders; DELETE FROM originals;
             DELETE FROM prints; DELETE FROM words; DELETE FROM scenes;",
        )?;
        // The write-ahead log still has the old rows.
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(files)
    }

    pub fn info(&self, slug: &str) -> Result<Option<ChannelInfo>> {
        let info: Option<String> = self
            .db()
            .prepare_cached("SELECT info FROM channels WHERE slug = ?1")?
            .query_row([slug], |row| row.get(0))
            .optional()?;
        Ok(info.and_then(|json| serde_json::from_str(&json).ok()))
    }

    /// The items of all local pages of a channel. For the pages in another
    /// order, `slug` is [`BlockOrder::key`], also in the next functions.
    pub fn pages(&self, slug: &str) -> Result<Vec<(u32, Vec<Item>)>> {
        pages(&self.db(), slug)
    }

    /// The full JSON of all pages of a channel, and the number of the newest
    /// one. There is nothing if a page is missing, or if no page of `arranged`
    /// is older.
    pub(crate) fn pages_to_arrange(
        &self,
        slug: &str,
        arranged: &str,
    ) -> Result<Option<(Vec<Vec<u8>>, i64)>> {
        let db = self.db();
        let mut query = db
            .prepare_cached("SELECT page, rowid, total FROM pages WHERE slug = ?1 ORDER BY page")?;
        let mut rows = |slug: &str| -> Result<Vec<(u32, i64, i64)>> {
            query
                .query_map([slug], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect()
        };
        let (pages, arranged) = (rows(slug)?, rows(arranged)?);
        let Some(&(.., total)) = pages.first() else {
            return Ok(None);
        };
        let last = (total as usize).div_ceil(PER_PAGE).max(1) as u32;
        let complete = pages.iter().map(|page| page.0).eq(1..=last)
            && pages.iter().all(|page| page.2 == total);
        let newest = pages.iter().map(|page| page.1).max().unwrap_or_default();
        let newer = arranged.iter().filter(|page| page.1 > newest);
        if !complete || newer.map(|page| page.0).eq(1..=last) {
            return Ok(None);
        }
        let raw: Vec<Option<Vec<u8>>> = db
            .prepare_cached("SELECT raw FROM pages WHERE slug = ?1 ORDER BY page")?
            .query_map([slug], |row| row.get(0))?
            .collect::<Result<_>>()?;
        drop(query);
        drop(db);
        let raw = raw.iter().map(|raw| raw.as_deref().and_then(unpack));
        let raw: Option<Vec<_>> = raw.collect();
        Ok(raw.map(|raw| (raw, newest)))
    }

    /// Saves all pages of a channel in another order. A page that came from
    /// the server after the page with the number `newest` stays.
    pub(crate) fn save_arranged(
        &self,
        session: u64,
        slug: &str,
        newest: i64,
        pages: &[(CachedPage, Vec<u8>)],
    ) -> Result<()> {
        let pages = pages.iter().map(|(page, raw)| {
            let (items, total) = (json(&page.items)?, page.total as i64);
            Ok((items, total, pack(raw)?))
        });
        let pages = pages.collect::<Result<Vec<_>>>()?;
        let Some(mut db) = self.db_in(session) else {
            return Ok(());
        };
        let change = db.transaction()?;
        change.execute(
            "DELETE FROM pages WHERE slug = ?1 AND rowid <= ?2",
            params![slug, newest],
        )?;
        for ((items, total, raw), page) in pages.into_iter().zip(1..) {
            change.execute(
                "INSERT OR IGNORE INTO pages (slug, page, items, total, raw)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![slug, page, items, total, raw],
            )?;
        }
        change.commit()
    }

    /// The number of the connection between an item and a channel, from the
    /// local pages.
    pub(crate) fn connection(&self, slug: &str, item: Key) -> Result<Option<u64>> {
        for order in BlockOrder::ALL {
            let key = order.key(slug);
            for (page, items) in self.pages(&key)? {
                if items.iter().any(|other| other.key() == item)
                    && let Some(raw) = self.raw_page(&key, page)?
                    && let Some(connection) = model::find_connection(&raw, item)
                {
                    return Ok(Some(connection));
                }
            }
        }
        Ok(None)
    }

    /// Removes an item from the local pages of a channel, in each order. The
    /// page is then shorter, until the server gives it again. Gives the page
    /// that had it, in the order of the channel.
    pub(crate) fn take_out(&self, session: u64, slug: &str, item: Key) -> Result<Option<u32>> {
        let mut place = None;
        for order in BlockOrder::ALL {
            let key = order.key(slug);
            for (page, mut items) in self.pages(&key)? {
                if items.iter().all(|other| other.key() != item) {
                    continue;
                }
                if order == BlockOrder::Channel {
                    place = Some(page);
                }
                items.retain(|other| other.key() != item);
                let raw = self.raw_page(&key, page)?;
                let raw = raw.and_then(|raw| model::without(&raw, item));
                let (items, raw) = (json(&items)?, raw.map(|raw| pack(&raw)).transpose()?);
                if let Some(db) = self.db_in(session) {
                    db.execute(
                        "UPDATE pages SET items = ?3, raw = ?4, etag = NULL
                         WHERE slug = ?1 AND page = ?2",
                        params![key, page, items, raw],
                    )?;
                    self.changes.fetch_add(1, Ordering::AcqRel);
                }
            }
        }
        Ok(place)
    }

    /// Puts the new state of an item into all local pages that have it. They
    /// lose their ETag, so the server gives them again.
    pub(crate) fn revise(&self, session: u64, item: &Item, new: &[u8]) -> Result<()> {
        let key = item.key();
        // The number is in the items as text. The next step looks at them.
        let places: Vec<(String, u32, String)> = self
            .db()
            .prepare("SELECT slug, page, items FROM pages WHERE instr(items, ?1)")?
            .query_map([format!("\"id\":{}", item.id)], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<_>>()?;
        for (slug, page, items) in places {
            let mut items: Vec<Item> = serde_json::from_str(&items).unwrap_or_default();
            if items.iter().all(|old| old.key() != key) {
                continue;
            }
            let same = items.iter_mut().filter(|old| old.key() == key);
            same.for_each(|old| *old = item.clone());
            let raw = self.raw_page(&slug, page)?;
            let raw = raw.and_then(|raw| model::with(&raw, key, new));
            let (items, raw) = (json(&items)?, raw.map(|raw| pack(&raw)).transpose()?);
            if let Some(db) = self.db_in(session) {
                // The new row number is another version for the search.
                db.execute(
                    "UPDATE pages SET items = ?3, raw = ?4, etag = NULL,
                     rowid = (SELECT max(rowid) + 1 FROM pages)
                     WHERE slug = ?1 AND page = ?2",
                    params![slug, page, items, raw],
                )?;
                self.changes.fetch_add(1, Ordering::AcqRel);
            }
        }
        if let (Some(slug), Some(title)) = (&item.slug, &item.title)
            && let Some(mut info) = self.info(slug)?
        {
            info.title = title.clone();
            self.save_info(session, &info)?;
        }
        Ok(())
    }

    /// Marks a local notification as read, or all of them.
    pub(crate) fn read_news(&self, session: u64, id: Option<u64>) -> Result<()> {
        for (page, mut items) in self.pages(NOTICES)? {
            for news in items.iter_mut().filter_map(|item| item.news.as_mut()) {
                if news.unread && id.is_none_or(|id| id == news.id) {
                    Arc::make_mut(news).unread = false;
                }
            }
            if let Some(db) = self.db_in(session) {
                db.execute(
                    "UPDATE pages SET items = ?3 WHERE slug = ?1 AND page = ?2",
                    params![NOTICES, page, json(&items)?],
                )?;
            }
        }
        Ok(())
    }

    /// Deletes all pages and settings of a channel that is not on Are.na now.
    /// The original files stay: they belong to the user.
    pub(crate) fn forget_channel(&self, session: u64, slug: &str, channel: Key) -> Result<()> {
        self.take_out(session, MY_CHANNELS, channel)?;
        let Some(mut db) = self.db_in(session) else {
            return Ok(());
        };
        let step = db.transaction()?;
        for order in BlockOrder::ALL {
            step.execute("DELETE FROM pages WHERE slug = ?1", [order.key(slug)])?;
        }
        step.execute("DELETE FROM channels WHERE slug = ?1", [slug])?;
        step.execute("DELETE FROM copied WHERE slug = ?1", [slug])?;
        let order = format!("{BLOCK_ORDER}{slug}");
        step.execute("DELETE FROM settings WHERE name = ?1", [order])?;
        step.commit()?;
        self.changes.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    /// Keeps only the first page of these results. The next ones are from
    /// another day, and do not fit to a new first page.
    pub(crate) fn keep_start(&self, session: u64, results: &str) -> Result<()> {
        let Some(db) = self.db_in(session) else {
            return Ok(());
        };
        db.execute("DELETE FROM pages WHERE slug = ?1 AND page > 1", [results])?;
        Ok(())
    }

    /// Deletes the results in a random order.
    pub(crate) fn forget_random(&self, session: u64) -> Result<()> {
        let Some(mut db) = self.db_in(session) else {
            return Ok(());
        };
        let step = db.transaction()?;
        for table in ["pages", "channels"] {
            let found = format!("SELECT DISTINCT slug FROM {table} WHERE slug LIKE ?1 || '%'");
            let slugs = step
                .prepare(&found)?
                .query_map([page::RESULTS], |row| row.get(0))?
                .collect::<Result<Vec<String>>>()?;
            for slug in slugs.iter().filter(|slug| page::is_random(slug)) {
                step.execute(&format!("DELETE FROM {table} WHERE slug = ?1"), [slug])?;
            }
        }
        step.commit()
    }

    /// The cached list of the user's channels.
    pub fn my_channels(&self) -> Result<Vec<Item>> {
        let pages = pages(&self.db(), MY_CHANNELS)?;
        let mut channels: Vec<Item> = pages.into_iter().flat_map(|(_, items)| items).collect();
        model::last_changed_first(&mut channels);
        Ok(channels)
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

    /// Saves a page and its full JSON, and removes the pages after the end of
    /// the channel.
    pub fn save_page(
        &self,
        session: u64,
        slug: &str,
        page: u32,
        data: &CachedPage,
        raw: &[u8],
    ) -> Result<()> {
        let items = json(&data.items)?;
        let raw = pack(raw)?;
        let Some(db) = self.db_in(session) else {
            return Ok(());
        };
        db.prepare_cached(
            "REPLACE INTO pages (slug, page, etag, items, total, raw)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .execute(params![
            slug,
            page,
            data.etag,
            items,
            data.total as i64,
            raw
        ])?;
        let last = data.total.div_ceil(PER_PAGE).max(1) as u32;
        db.prepare_cached("DELETE FROM pages WHERE slug = ?1 AND page > ?2")?
            .execute(params![slug, last])?;
        self.changes.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    /// A new number means that a page changed.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }

    /// The versions of all pages, for each channel.
    pub fn versions(&self) -> Result<HashMap<String, Vec<(u32, Version)>>> {
        let db = self.db();
        let mut query = db.prepare_cached(
            "SELECT slug, page, rowid, etag, length(raw) FROM pages ORDER BY slug, page",
        )?;
        let mut rows = query.query([])?;
        let mut versions: HashMap<_, Vec<_>> = HashMap::new();
        while let Some(row) = rows.next()? {
            let version = Version {
                row: row.get(2)?,
                etag: row.get(3)?,
                bytes: row.get(4)?,
            };
            let pages = versions.entry(row.get(0)?).or_default();
            pages.push((row.get(1)?, version));
        }
        Ok(versions)
    }

    pub fn contents(&self, slug: &str, page: u32) -> Result<Option<Contents>> {
        let row: Option<(String, _)> = self
            .db()
            .prepare_cached("SELECT items, raw FROM pages WHERE slug = ?1 AND page = ?2")?
            .query_row(params![slug, page], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        Ok(row.and_then(|(items, raw): (_, Option<Vec<u8>>)| {
            let items = serde_json::from_str(&items).ok()?;
            Some((items, raw.as_deref().and_then(unpack)))
        }))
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

    /// The full JSON of a page.
    pub fn raw_page(&self, slug: &str, page: u32) -> Result<Option<Vec<u8>>> {
        let raw: Option<Option<Vec<u8>>> = self
            .db()
            .prepare_cached("SELECT raw FROM pages WHERE slug = ?1 AND page = ?2")?
            .query_row(params![slug, page], |row| row.get(0))
            .optional()?;
        Ok(raw.flatten().as_deref().and_then(unpack))
    }

    fn setting(&self, name: &str) -> Result<bool> {
        self.db()
            .query_row("SELECT 1 FROM settings WHERE name = ?1", [name], |_| Ok(()))
            .optional()
            .map(|row| row.is_some())
    }

    /// The value of a setting.
    fn number(&self, name: &str) -> Result<Option<f64>> {
        let row = self
            .db()
            .query_row(
                "SELECT value FROM settings WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .optional()?;
        Ok(row.flatten())
    }

    fn set_number(&self, name: &str, value: f64) -> Result<()> {
        self.db()
            .execute(
                "REPLACE INTO settings (name, value) VALUES (?1, ?2)",
                params![name, value],
            )
            .map(|_| ())
    }

    /// The place of the window at the last end of the app.
    pub fn window(&self) -> Result<Option<WindowPlace>> {
        let row = self.db().query_row(
            "SELECT value FROM settings WHERE name = 'window'",
            [],
            |row| row.get::<_, String>(0),
        );
        let json = row.optional()?;
        Ok(json.and_then(|json| serde_json::from_str(&json).ok()))
    }

    pub fn set_window(&self, place: &WindowPlace) -> Result<()> {
        // SQLite keeps a text in a column for numbers.
        let json = serde_json::to_string(place).unwrap_or_default();
        self.db()
            .execute(
                "REPLACE INTO settings (name, value) VALUES ('window', ?1)",
                [json],
            )
            .map(|_| ())
    }

    /// The size of the blocks that the user selected.
    pub fn block_size(&self) -> Result<Option<f32>> {
        Ok(self.number("block size")?.map(|size| size as f32))
    }

    pub fn set_block_size(&self, size: f32) -> Result<()> {
        self.set_number("block size", size.into())
    }

    /// The order of the user's channels in the sidebar.
    pub fn channel_order(&self) -> Result<ChannelOrder> {
        let number = self.number("channel order")?;
        Ok(number.map(ChannelOrder::of_number).unwrap_or_default())
    }

    pub fn set_channel_order(&self, order: ChannelOrder) -> Result<()> {
        self.set_number("channel order", order.number().into())
    }

    /// The channels whose blocks have another order than the normal one.
    pub fn block_orders(&self) -> Result<HashMap<Arc<str>, BlockOrder>> {
        let db = self.db();
        let mut query =
            db.prepare("SELECT name, value FROM settings WHERE name LIKE 'block order %'")?;
        let rows = query.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?;
        rows.map(|row| {
            let (name, number) = row?;
            let slug = name.strip_prefix(BLOCK_ORDER).unwrap_or(&name);
            Ok((slug.into(), BlockOrder::of_number(number)))
        })
        .collect()
    }

    pub fn set_block_order(&self, session: u64, slug: &str, order: BlockOrder) -> Result<()> {
        let Some(db) = self.db_in(session) else {
            return Ok(());
        };
        let name = format!("{BLOCK_ORDER}{slug}");
        if order == BlockOrder::Channel {
            db.execute("DELETE FROM settings WHERE name = ?1", [name])?;
        } else {
            db.execute(
                "REPLACE INTO settings (name, value) VALUES (?1, ?2)",
                params![name, order.number()],
            )?;
        }
        Ok(())
    }

    /// True when the user wants an offline copy of the channels.
    pub fn sync_is_on(&self) -> Result<bool> {
        self.setting("sync")
    }

    /// True when the offline copy must have the original images and files.
    pub fn originals_are_on(&self) -> Result<bool> {
        self.setting("originals")
    }

    pub fn set_originals(&self, session: u64, on: bool) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            db.execute_batch(if on {
                "REPLACE INTO settings (name) VALUES ('originals')"
            } else {
                "DELETE FROM settings WHERE name = 'originals'"
            })?;
        }
        Ok(())
    }

    /// True when the search uses this part of the images.
    pub fn sight_is_on(&self, sight: Sight) -> Result<bool> {
        self.setting(names(sight).0)
    }

    /// Off also deletes the results.
    pub fn set_sight(&self, session: u64, sight: Sight, on: bool) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            let (name, table) = names(sight);
            db.execute_batch(&if on {
                format!("REPLACE INTO settings (name) VALUES ('{name}')")
            } else {
                format!("DELETE FROM settings WHERE name = '{name}'; DELETE FROM {table};")
            })?;
        }
        Ok(())
    }

    /// The prints or the scenes of all images. Those of another version are
    /// not correct now, so this deletes them. An empty one is an image that
    /// the system cannot read.
    pub fn prints(&self, sight: Sight, version: u32) -> Result<Vec<(ThumbKey, Vec<u8>)>> {
        let (db, table) = (self.db(), names(sight).1);
        db.execute(
            &format!("DELETE FROM {table} WHERE version != ?1"),
            [version],
        )?;
        db.prepare(&format!("SELECT image, data FROM {table}"))?
            .query_map([], |row| Ok((ThumbKey::from_row(row.get(0)?), row.get(1)?)))?
            .collect()
    }

    /// The words of all images that the system looked at.
    pub fn words(&self) -> Result<Vec<(ThumbKey, String)>> {
        self.db()
            .prepare("SELECT image, text FROM words")?
            .query_map([], |row| Ok((ThumbKey::from_row(row.get(0)?), row.get(1)?)))?
            .collect()
    }

    pub fn save_print(
        &self,
        session: u64,
        sight: Sight,
        image: ThumbKey,
        version: u32,
        data: &[u8],
    ) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            let table = names(sight).1;
            db.prepare_cached(&format!(
                "REPLACE INTO {table} (image, version, data) VALUES (?1, ?2, ?3)"
            ))?
            .execute(params![image.to_row(), version, data])?;
        }
        Ok(())
    }

    pub fn save_words(&self, session: u64, image: ThumbKey, text: &str) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            db.prepare_cached("REPLACE INTO words (image, text) VALUES (?1, ?2)")?
                .execute(params![image.to_row(), text])?;
        }
        Ok(())
    }

    /// The image is not in a channel of the user now.
    pub fn forget_image(&self, session: u64, image: ThumbKey) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            for (_, table) in Sight::ALL.map(names) {
                db.prepare_cached(&format!("DELETE FROM {table} WHERE image = ?1"))?
                    .execute([image.to_row()])?;
            }
        }
        Ok(())
    }

    /// True when the images in the grid move.
    pub fn plays_grid(&self) -> Result<bool> {
        self.setting("plays grid")
    }

    pub fn set_plays_grid(&self, on: bool) -> Result<()> {
        self.db().execute_batch(if on {
            "REPLACE INTO settings (name) VALUES ('plays grid')"
        } else {
            "DELETE FROM settings WHERE name = 'plays grid'"
        })
    }

    /// True when new connections do not show in the feed.
    pub fn is_silent(&self) -> Result<bool> {
        self.setting("silent")
    }

    pub fn set_silent(&self, on: bool) -> Result<()> {
        self.db().execute_batch(if on {
            "REPLACE INTO settings (name) VALUES ('silent')"
        } else {
            "DELETE FROM settings WHERE name = 'silent'"
        })
    }

    /// True when the sidebar shows the channels that the user follows.
    pub fn shows_following(&self) -> Result<bool> {
        self.setting("no following").map(|hidden| !hidden)
    }

    pub fn set_following(&self, session: u64, on: bool) -> Result<()> {
        let Some(db) = self.db_in(session) else {
            return Ok(());
        };
        db.execute_batch(if on {
            "DELETE FROM settings WHERE name = 'no following'"
        } else {
            "REPLACE INTO settings (name) VALUES ('no following')"
        })
    }

    /// The numbers of the channels that got the last blocks from the user.
    pub fn recent_channels(&self) -> Result<Vec<u64>> {
        self.db()
            .prepare(
                "SELECT value FROM settings
                 WHERE name LIKE 'recent channel %' ORDER BY name",
            )?
            .query_map([], |row| Ok(row.get::<_, f64>(0)? as u64))?
            .collect()
    }

    pub fn set_recent_channels(&self, session: u64, channels: &[u64]) -> Result<()> {
        let Some(mut db) = self.db_in(session) else {
            return Ok(());
        };
        let change = db.transaction()?;
        change.execute(
            "DELETE FROM settings WHERE name LIKE 'recent channel %'",
            [],
        )?;
        for (place, channel) in channels.iter().take(9).enumerate() {
            change.execute(
                "INSERT INTO settings (name, value) VALUES (?1, ?2)",
                params![format!("recent channel {place}"), *channel as f64],
            )?;
        }
        change.commit()
    }

    /// True when the user does not want the offer of [`Sight::Scenes`].
    pub fn declined_scenes(&self) -> Result<bool> {
        self.setting("declined scenes")
    }

    pub fn decline_scenes(&self) -> Result<()> {
        self.db()
            .execute_batch("REPLACE INTO settings (name) VALUES ('declined scenes')")
    }

    /// The user's channels with all their blocks here, but not all files.
    pub fn channels_without_originals(&self) -> Result<Vec<Item>> {
        let mut channels = self.my_channels()?;
        let db = self.db();
        let mut query = db.prepare_cached("SELECT slug FROM copied WHERE originals = 0")?;
        let slugs: HashSet<String> = query
            .query_map([], |row| row.get(0))?
            .collect::<Result<_>>()?;
        channels.retain(|channel| channel.slug.as_deref().is_some_and(|s| slugs.contains(s)));
        Ok(channels)
    }

    /// Notes that all files of a channel are here.
    pub fn mark_originals(&self, session: u64, slug: &str) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            db.prepare_cached("UPDATE copied SET originals = 1 WHERE slug = ?1")?
                .execute([slug])?;
        }
        Ok(())
    }

    /// The name of the folder for the files of a channel. It stays the same
    /// when the channel gets another title.
    pub fn folder(&self, channel: u64) -> Result<Option<String>> {
        self.db()
            .prepare_cached("SELECT name FROM folders WHERE channel = ?1")?
            .query_row([channel as i64], |row| row.get(0))
            .optional()
    }

    pub fn save_folder(&self, session: u64, channel: u64, name: &str) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            db.prepare_cached("REPLACE INTO folders (channel, name) VALUES (?1, ?2)")?
                .execute(params![channel as i64, name])?;
        }
        Ok(())
    }

    /// The URL, the folder and the name of the file of a block in a channel.
    pub fn original(&self, channel: u64, block: u64) -> Result<Option<(String, String, String)>> {
        self.db()
            .prepare_cached(
                "SELECT url, folders.name, originals.name FROM originals
                 JOIN folders USING (channel) WHERE channel = ?1 AND block = ?2",
            )?
            .query_row(params![channel as i64, block as i64], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()
    }

    /// The folder and the name of a file that came from `url`.
    pub fn file_from(&self, url: &str) -> Result<Option<(String, String)>> {
        self.db()
            .prepare_cached(
                "SELECT folders.name, originals.name FROM originals
                 JOIN folders USING (channel) WHERE url = ?1 LIMIT 1",
            )?
            .query_row([url], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
    }

    /// Gives false when the session ended: the file must not stay.
    pub fn save_original(
        &self,
        session: u64,
        channel: u64,
        block: u64,
        url: &str,
        name: &str,
    ) -> Result<bool> {
        let Some(db) = self.db_in(session) else {
            return Ok(false);
        };
        db.prepare_cached(
            "REPLACE INTO originals (channel, block, url, name) VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![channel as i64, block as i64, url, name])?;
        Ok(true)
    }

    pub fn set_sync(&self, session: u64, on: bool) -> Result<()> {
        let Some(db) = self.db_in(session) else {
            return Ok(());
        };
        // Without the sync, old images disappear. Thus "off" also forgets
        // which channels are complete.
        db.execute_batch(if on {
            "REPLACE INTO settings (name) VALUES ('sync')"
        } else {
            "DELETE FROM settings WHERE name = 'sync'; DELETE FROM copied;"
        })
    }

    /// The user's channels that changed after their last copy, or that had no
    /// check for a long time.
    pub fn channels_to_copy(&self, now: u64) -> Result<Vec<Item>> {
        let mut channels = self.my_channels()?;
        let db = self.db();
        let mut query = db.prepare_cached("SELECT slug, updated, time FROM copied")?;
        let copied: HashMap<String, (String, i64)> = query
            .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?
            .collect::<Result<_>>()?;
        channels.retain(|channel| {
            let copy = channel.slug.as_deref().and_then(|slug| copied.get(slug));
            copy.is_none_or(|(updated, time)| {
                channel.updated.as_deref() != Some(updated) || *time as u64 + FULL_CHECK <= now
            })
        });
        Ok(channels)
    }

    /// Notes that the copy of a channel is complete, as of `updated`.
    pub fn mark_copied(&self, session: u64, slug: &str, updated: &str, now: u64) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            db.prepare_cached("REPLACE INTO copied (slug, updated, time) VALUES (?1, ?2, ?3)")?
                .execute(params![slug, updated, now as i64])?;
        }
        Ok(())
    }

    /// The next pass copies this channel again. With `pages`, the server must
    /// send its blocks again too.
    pub fn forget_copy(&self, session: u64, slug: &str, pages: bool) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            db.prepare_cached("DELETE FROM copied WHERE slug = ?1")?
                .execute([slug])?;
            if pages {
                db.prepare_cached("UPDATE pages SET etag = NULL WHERE slug = ?1")?
                    .execute([slug])?;
            }
        }
        Ok(())
    }

    /// The next pass looks at the original files of this channel again.
    pub fn forget_originals(&self, session: u64, slug: &str) -> Result<()> {
        if let Some(db) = self.db_in(session) {
            db.prepare_cached("UPDATE copied SET originals = 0 WHERE slug = ?1")?
                .execute([slug])?;
        }
        Ok(())
    }

    /// The images of the user's channels, if there is an offline copy.
    pub fn images_to_keep(&self) -> Result<HashSet<ThumbKey>> {
        let mut keys = HashSet::new();
        if self.sync_is_on()? {
            for channel in self.my_channels()? {
                let slug = channel.slug.unwrap_or_default();
                let items = pages(&self.db(), &slug)?;
                let thumbs = items.iter().flat_map(|(_, items)| items);
                let thumbs = thumbs.filter_map(|item| item.thumb.as_ref());
                keys.extend(thumbs.map(|thumb| ThumbKey::new(&thumb.url)));
            }
        }
        Ok(keys)
    }

    /// The size of the database, in bytes.
    pub fn size(&self) -> Result<u64> {
        let db = self.db();
        let number = |name| db.pragma_query_value(None, name, |row| row.get::<_, i64>(0));
        Ok((number("page_count")? * number("page_size")?) as u64)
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

/// Lets SQLite look for damage. This has its own connection, so that the
/// others do not wait.
pub(crate) fn is_sound(path: &Path) -> Result<bool> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let answer: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    Ok(answer == "ok")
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

fn unpack(raw: &[u8]) -> Option<Vec<u8>> {
    let mut json = Vec::new();
    GzDecoder::new(raw).read_to_end(&mut json).ok()?;
    Some(json)
}

fn pack(raw: &[u8]) -> Result<Vec<u8>> {
    let mut packed = GzEncoder::new(Vec::new(), Compression::default());
    packed
        .write_all(raw)
        .and_then(|()| packed.finish())
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))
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
            ..ChannelInfo::default()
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
            updated: None,
            author: None,
            news: None,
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
    fn old_results_go_away() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let random = "@search/All,random=5/";
        let slugs = ["a", "@search/All/", random, "@search/All/random=5"];
        for slug in slugs {
            store.save_info(0, &info(slug)).unwrap();
            for number in [1, 2] {
                let page = page(&[number], None, 60);
                store
                    .save_page(0, slug, number as u32, &page, b"{}")
                    .unwrap();
            }
        }
        store.forget_random(0).unwrap();
        for slug in slugs {
            let left = if slug == random { 0 } else { 2 };
            assert_eq!(store.pages(slug).unwrap().len(), left, "{slug}");
            assert_eq!(store.info(slug).unwrap().is_some(), slug != random);
        }
        store.keep_start(0, "@search/All/").unwrap();
        let left = store.pages("@search/All/").unwrap();
        assert_eq!(left.iter().map(|page| page.0).collect::<Vec<_>>(), [1]);
        assert_eq!(store.pages("a").unwrap().len(), 2);
    }

    #[test]
    fn a_channel_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        {
            let store = Store::open(&path).unwrap();
            assert!(store.info("a").unwrap().is_none());
            store.save_info(0, &info("a")).unwrap();
            store.save_info(0, &info("b")).unwrap();
            store
                .save_page(0, "a", 2, &page(&[9], None, 60), b"{}")
                .unwrap();
            store
                .save_page(0, "a", 1, &page(&[1, 2], Some("tag"), 60), b"{}")
                .unwrap();
            store.mark_opened("b", 5).unwrap();
            store.mark_opened("a", 7).unwrap();
            // New channel data must not forget the time.
            store.save_info(0, &info("a")).unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.info("a").unwrap(), Some(info("a")));
        assert_eq!(
            store.pages("a").unwrap(),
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
    fn the_blocks_of_a_channel_have_an_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        let store = Store::open(&path).unwrap();
        store.set_block_order(0, "a", BlockOrder::Newest).unwrap();
        store.set_block_order(0, "b", BlockOrder::Oldest).unwrap();
        store.set_block_order(0, "b", BlockOrder::Channel).unwrap();
        let store = Store::open(&path).unwrap();
        let orders = store.block_orders().unwrap();
        assert_eq!(orders, HashMap::from([("a".into(), BlockOrder::Newest)]));
        // The name of a private channel must not come back after a sign-out.
        store.wipe().unwrap();
        store.set_block_order(0, "a", BlockOrder::Newest).unwrap();
        assert!(store.block_orders().unwrap().is_empty());
    }

    #[test]
    fn an_item_goes_out_of_the_local_pages() {
        let store = Store::in_memory().unwrap();
        // A channel and a block with the same number.
        let raw = |number: u64| {
            format!(
                r#"{{"meta":{{"total_count":4}},"data":[
                {{"id":1,"type":"Channel","connection":{{"id":{number}}}}},
                {{"id":1,"type":"Text","title":"\u00e9","connection":{{"id":{}}}}},{{"id":2}}]}}"#,
                number + 1
            )
        };
        for (slug, page, number) in [("a", 2, 70), ("a@created_at_asc", 1, 70), ("b", 1, 90)] {
            let raw = raw(number);
            let (items, total) = model::parse_page(raw.as_bytes()).unwrap();
            let data = CachedPage {
                etag: Some("tag".into()),
                items,
                total,
            };
            // A channel with two pages.
            let data = CachedPage { total: 60, ..data };
            store
                .save_page(0, slug, page, &data, raw.as_bytes())
                .unwrap();
        }
        let block = Key::block(1);
        assert_eq!(store.connection("a", block).unwrap(), Some(71));
        assert_eq!(store.connection("c", block).unwrap(), None);
        let changes = store.changes();
        assert_eq!(store.take_out(0, "a", block).unwrap(), Some(2));
        assert!(store.changes() > changes);
        for slug in ["a", "a@created_at_asc"] {
            let page = store.pages(slug).unwrap().remove(0);
            let ids: Vec<_> = page.1.iter().map(|item| item.id).collect();
            assert_eq!(ids, [1, 2]);
            assert_eq!(store.etag(slug, page.0).unwrap(), None);
            let raw = store.raw_page(slug, page.0).unwrap().unwrap();
            let (items, total) = model::parse_page(&raw).unwrap();
            assert_eq!((items, total), (page.1, 4));
        }
        assert_eq!(store.connection("a", block).unwrap(), None);
        assert_eq!(store.connection("b", block).unwrap(), Some(91));
        // After a sign-out, nothing changes.
        assert_eq!(store.take_out(9, "b", block).unwrap(), Some(1));
        assert_eq!(store.connection("b", block).unwrap(), Some(91));
    }

    #[test]
    fn arranged_pages_are_as_new_as_the_channel() {
        let store = Store::in_memory().unwrap();
        let save = |slug: &str, number: u32, id: u64| {
            let data = page(&[id], Some("tag"), 60);
            store.save_page(0, slug, number, &data, b"{}").unwrap();
        };
        let newest = || store.pages_to_arrange("a", "a@x").unwrap().map(|it| it.1);
        let arrange = |newest: i64, ids: [u64; 2]| {
            let pages = ids.map(|id| (page(&[id], None, 60), b"{}".to_vec()));
            store.save_arranged(0, "a@x", newest, &pages).unwrap();
        };
        let ids = || -> Vec<u64> {
            let pages = store.pages("a@x").unwrap();
            pages.iter().map(|(_, items)| items[0].id).collect()
        };
        save("a", 1, 1);
        assert_eq!(newest(), None, "a page is missing");
        save("a", 2, 2);
        arrange(newest().unwrap(), [2, 1]);
        assert_eq!((ids(), newest()), (vec![2, 1], None));
        // The channel changed. In the same moment, the server gives a page.
        save("a", 1, 3);
        let change = newest().unwrap();
        save("a@x", 2, 7);
        arrange(change, [3, 2]);
        assert_eq!((ids(), newest()), (vec![3, 7], None));
        assert_eq!(store.etag("a@x", 1).unwrap(), None);
        assert_eq!(store.etag("a@x", 2).unwrap().as_deref(), Some("tag"));
        assert_eq!(store.pages("a").unwrap().len(), 2);
    }

    #[test]
    fn a_smaller_channel_loses_its_last_pages() {
        let store = Store::in_memory().unwrap();
        store.save_info(0, &info("a")).unwrap();
        store
            .save_page(0, "a", 2, &page(&[9], None, 60), b"{}")
            .unwrap();
        store
            .save_page(0, "a", 1, &page(&[1], None, 1), b"{}")
            .unwrap();
        assert_eq!(store.pages("a").unwrap().len(), 1);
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
            .save_page(session, MY_CHANNELS, 1, &page(&[1], None, 1), b"{}")
            .unwrap();
        assert_eq!(store.account().unwrap(), Some(account.clone()));
        store.wipe().unwrap();
        // The answers of requests from before the wipe.
        store.save_account(session, &account).unwrap();
        store.save_info(session, &info("a")).unwrap();
        store
            .save_page(session, MY_CHANNELS, 1, &page(&[1], None, 1), b"{}")
            .unwrap();
        assert_eq!(store.account().unwrap(), None);
        assert!(store.info("a").unwrap().is_none());
        assert!(store.my_channels().unwrap().is_empty());
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            assert!(!bytes.windows(10).any(|part| part == b"SecretName"));
        }
    }

    /// A channel of the user, which changed at the time `updated`.
    fn mine(slug: &str, updated: &str) -> Item {
        Item {
            kind: Kind::Channel,
            slug: Some(slug.into()),
            updated: Some(updated.into()),
            ..item(1)
        }
    }

    fn list(channels: &[Item]) -> CachedPage {
        CachedPage {
            etag: None,
            items: channels.to_vec(),
            total: channels.len(),
        }
    }

    fn due(store: &Store, now: u64) -> Vec<String> {
        let channels = store.channels_to_copy(now).unwrap();
        let slugs = channels.iter().map(|c| c.slug.as_deref().unwrap().into());
        slugs.collect()
    }

    #[test]
    fn only_changed_channels_are_copied_again() {
        let store = Store::in_memory().unwrap();
        let channels = list(&[mine("a", "1"), mine("b", "1")]);
        store.save_page(0, MY_CHANNELS, 1, &channels, b"").unwrap();
        assert_eq!(due(&store, 100), ["a", "b"]);
        store.mark_copied(0, "a", "1", 100).unwrap();
        store.mark_copied(0, "b", "1", 100).unwrap();
        assert!(due(&store, 100).is_empty());
        let channels = list(&[mine("a", "1"), mine("b", "2")]);
        store.save_page(0, MY_CHANNELS, 1, &channels, b"").unwrap();
        assert_eq!(due(&store, 100), ["b"]);
        // The last changed channel is the first one.
        assert_eq!(due(&store, 100 + FULL_CHECK), ["b", "a"]);
        // Off and on again: the images are possibly not there now.
        store.set_sync(0, false).unwrap();
        assert_eq!(due(&store, 100), ["b", "a"]);
    }

    #[test]
    fn the_copy_keeps_its_images_and_the_full_data() {
        let store = Store::in_memory().unwrap();
        let mut block = item(5);
        block.thumb = Some(crate::model::Thumb {
            url: "u".into(),
            tint: None,
            aspect: 1.0,
        });
        store
            .save_page(0, MY_CHANNELS, 1, &list(&[mine("a", "1")]), b"")
            .unwrap();
        for slug in ["a", "other"] {
            store
                .save_page(0, slug, 1, &list(&[block.clone()]), b"full")
                .unwrap();
            block.thumb.as_mut().unwrap().url = "not mine".into();
        }
        assert!(store.images_to_keep().unwrap().is_empty());
        store.set_sync(0, true).unwrap();
        assert!(store.sync_is_on().unwrap());
        assert_eq!(
            store.images_to_keep().unwrap(),
            HashSet::from([ThumbKey::new("u")])
        );
        assert_eq!(
            store.raw_page("a", 1).unwrap().as_deref(),
            Some(&b"full"[..])
        );
        store.wipe().unwrap();
        assert!(!store.sync_is_on().unwrap());
    }

    #[test]
    fn the_window_has_a_place() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("cache.db")).unwrap();
        assert_eq!(store.window().unwrap(), None);
        let mut place = WindowPlace {
            x: -20.0,
            y: 38.5,
            width: 900.0,
            height: 700.0,
            is_maximized: false,
            display: Some("a-1".into()),
        };
        store.set_window(&place).unwrap();
        place.is_maximized = true;
        store.set_window(&place).unwrap();
        assert_eq!(store.window().unwrap(), Some(place));
        // Another version of the app can write something else.
        store.set_number("window", 7.0).unwrap();
        assert!(store.window().is_err() || store.window().unwrap().is_none());
    }

    #[test]
    fn version_2_keeps_its_data() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE channels (slug TEXT PRIMARY KEY, info TEXT NOT NULL,
                 opened INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
             CREATE TABLE pages (slug TEXT NOT NULL, page INTEGER NOT NULL, etag TEXT,
                 items TEXT NOT NULL, total INTEGER NOT NULL, PRIMARY KEY (slug, page));
             CREATE TABLE account (id INTEGER PRIMARY KEY CHECK (id = 0), info TEXT NOT NULL);
             INSERT INTO account VALUES (0, '{\"id\":7,\"name\":\"Ana\"}');
             INSERT INTO pages VALUES ('@channels', 1, 'tag', '[{\"id\":1,\"kind\":\"Channel\",
                 \"title\":null,\"text\":null,\"thumb\":null,\"slug\":\"a\",\"owner\":null,
                 \"count\":3,\"visibility\":\"Private\"}]', 1);
             PRAGMA user_version = 2;",
        )
        .unwrap();
        let store = Store::prepare(db).unwrap();
        assert_eq!(store.account().unwrap().unwrap().id, 7);
        assert_eq!(store.my_channels().unwrap()[0].slug.as_deref(), Some("a"));
        assert_eq!(store.etag(MY_CHANNELS, 1).unwrap(), None);
        assert!(!store.sync_is_on().unwrap());
        store.save_page(0, "a", 1, &list(&[]), b"x").unwrap();
        assert_eq!(store.block_size().unwrap(), None);
        store.set_block_size(150.5).unwrap();
        assert_eq!(store.block_size().unwrap(), Some(150.5));
        assert_eq!(store.channel_order().unwrap(), ChannelOrder::Changed);
        store.set_channel_order(ChannelOrder::Size).unwrap();
        assert_eq!(store.channel_order().unwrap(), ChannelOrder::Size);
        for on in [true, true, false] {
            store.set_plays_grid(on).unwrap();
            assert_eq!(store.plays_grid().unwrap(), on);
        }
        assert!(!store.declined_scenes().unwrap());
        store.decline_scenes().unwrap();
        assert!(store.declined_scenes().unwrap());
    }
}

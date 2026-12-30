//! The Are.na API, version 3. Blocking calls, for the engine's threads.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use ureq::http::{HeaderMap, Response};
use ureq::{Agent, Body, SendBody};

use crate::PER_PAGE;
use crate::also;
use crate::block::{self, Block};
use crate::comments::{self, Comment, Comments};
use crate::model::{self, Account, ChannelInfo, Item, Key, Linked, Visibility};
use crate::news;
use crate::order::{BlockOrder, ConnectionOrder};
use crate::page::Page;
use crate::revise::{Fields, Texts};
use crate::shift::Movement;
use crate::traffic::{Sent, Traffic, Way, place};

pub const BASE: &str = "https://api.are.na/v3";
const USER_AGENT: &str = concat!("Ashlar/", env!("CARGO_PKG_VERSION"));
const TIMEOUT: Duration = Duration::from_secs(20);
/// The shortest time to wait after the answer 429, in seconds.
const REFUSED_WAIT: u64 = 10;
/// The longest limit of the server is for one hour.
const MAX_WAIT: u64 = 60 * 60;
/// The largest page that the server gives.
const MAX_PER_PAGE: u32 = 100;
/// The channels of a person or a group.
const CHANNELS_OF: &str = "contents?type=Channel&sort=updated_at_desc&";
const MAX_IMAGE_BYTES: u64 = 32 << 20;
/// The server takes a new file only from here.
const STORAGE: &str = "https://s3.amazonaws.com/arena_images-temp/";

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    NotFound,
    NoAccess,
    /// There is no person, group or other page with this address.
    NoPage,
    /// The user does not pay for this part of Are.na.
    NoPlan,
    /// The token is not valid.
    BadToken,
    RateLimited,
    /// The answer did not come. The server can have the request.
    Network(String),
    Other(String),
}

impl Error {
    /// The answer will be the same one until the user does something.
    pub fn is_final(&self) -> bool {
        use Error::{BadToken, NoAccess, NoPage, NoPlan, NotFound};
        matches!(self, NotFound | NoAccess | NoPage | NoPlan | BadToken)
    }

    /// The same error for a page that is not a channel.
    fn of_page(self) -> Self {
        match self {
            Error::NotFound | Error::NoAccess => Error::NoPage,
            error => error,
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotFound => f.write_str("This channel does not exist, or it is private."),
            Error::NoPage => f.write_str("This page does not exist, or it is private."),
            Error::NoPlan => f.write_str("Only Are.na Premium lets apps search in all of Are.na."),
            Error::NoAccess => f.write_str("You do not have access to this channel."),
            Error::BadToken => f.write_str("Are.na does not accept this token."),
            Error::RateLimited => f.write_str("Are.na received too many requests. Ashlar waits."),
            Error::Network(error) => write!(f, "No connection to Are.na: {error}"),
            Error::Other(text) => f.write_str(text),
        }
    }
}

impl From<ureq::Error> for Error {
    fn from(error: ureq::Error) -> Self {
        Error::Network(error.to_string())
    }
}

/// One page of contents, or nothing when the cached page is still correct.
pub enum Contents {
    New {
        items: Vec<Item>,
        total: usize,
        etag: Option<String>,
        /// The JSON of the server, with all that `items` leaves out.
        raw: Vec<u8>,
    },
    NotModified,
}

/// The server gives the rows of a page in the opposite order.
fn last_changed_first(mut contents: Contents) -> Contents {
    if let Contents::New { items, .. } = &mut contents {
        model::last_changed_first(items);
    }
    contents
}

/// Why a file did not arrive.
#[derive(Debug)]
pub enum FileError {
    /// Another try is of no use.
    Gone,
    Network(String),
    Disk(io::Error),
    /// The caller does not want it now.
    Stopped,
}

impl From<io::Error> for FileError {
    fn from(error: io::Error) -> Self {
        Self::Disk(error)
    }
}

/// The request budget that the server reports in each answer.
#[derive(Debug, Default, PartialEq)]
struct Budget {
    remaining: Option<u32>,
    /// The Unix time at which the budget is full again.
    reset: u64,
}

impl Budget {
    fn update(&mut self, remaining: Option<u32>, reset: Option<u64>) {
        if let (Some(remaining), Some(reset)) = (remaining, reset) {
            // Answers can arrive in a different order than the requests:
            // inside one window, the lowest number is the correct one.
            self.remaining = match self.remaining {
                Some(old) if reset == self.reset => Some(old.min(remaining)),
                _ if reset < self.reset => self.remaining,
                _ => Some(remaining),
            };
            self.reset = self.reset.max(reset);
        }
    }

    /// The server refused a request. Without this, an answer that has no
    /// budget headers would cause a fast loop of requests.
    fn refused(&mut self, now: u64, wait: Option<u64>) {
        self.remaining = Some(0);
        let wait = wait.unwrap_or(0).clamp(REFUSED_WAIT, MAX_WAIT);
        self.reset = self.reset.max(now + wait);
    }

    /// The time until the budget is full again, if it has no more than
    /// `reserve` requests.
    fn wait(&self, reserve: u32, now: u64) -> Option<Duration> {
        (self.remaining.is_some_and(|left| left <= reserve) && now < self.reset)
            .then(|| Duration::from_secs(self.reset - now))
    }

    /// Takes one request, or gives the time to wait.
    fn take(&mut self, now: u64) -> Result<(), Duration> {
        match self.remaining {
            Some(0) if now < self.reset => Err(Duration::from_secs(self.reset - now)),
            Some(0) => {
                self.remaining = None;
                Ok(())
            }
            Some(left) => {
                self.remaining = Some(left - 1);
                Ok(())
            }
            None => Ok(()),
        }
    }
}

/// The token of the user, when the app knows if there is one.
type Auth = Option<Option<Arc<str>>>;

pub struct Client {
    base: String,
    agent: Agent,
    /// Images come from other hosts, and the token must not go there.
    images: Agent,
    /// For large files: no limit for the full time, only for each wait.
    files: Agent,
    auth: Mutex<Auth>,
    auth_known: Condvar,
    budget: Mutex<Budget>,
    /// Changes have their own limits.
    writes: Mutex<Budget>,
    pub(crate) traffic: Traffic,
}

impl Client {
    /// The requests wait for the first [`Client::set_token`]: a request
    /// without the token would report a private channel as missing.
    /// `tell` runs when the list of the requests changed.
    pub fn new(base: String, tell: impl Fn() + Send + Sync + 'static) -> Self {
        let agent = |connections| {
            Agent::config_builder()
                .timeout_global(Some(TIMEOUT))
                .http_status_as_error(false)
                .user_agent(USER_AGENT)
                .max_idle_connections_per_host(connections)
                .build()
                .new_agent()
        };
        Self {
            base,
            agent: agent(4),
            images: agent(16),
            files: Agent::config_builder()
                .timeout_connect(Some(TIMEOUT))
                .timeout_recv_response(Some(TIMEOUT))
                .timeout_per_read(Some(TIMEOUT))
                .http_status_as_error(false)
                .user_agent(USER_AGENT)
                .build()
                .new_agent(),
            auth: Mutex::default(),
            auth_known: Condvar::new(),
            budget: Mutex::default(),
            writes: Mutex::default(),
            traffic: Traffic::new(tell),
        }
    }

    pub fn set_token(&self, token: Option<&str>) {
        *lock(&self.auth) = Some(token.map(Into::into));
        // Another account has another budget.
        *lock(&self.budget) = Budget::default();
        *lock(&self.writes) = Budget::default();
        self.traffic.clear();
        self.auth_known.notify_all();
    }

    /// The token, if the user is signed in. This does not wait.
    pub fn known_token(&self) -> Option<Arc<str>> {
        lock(&self.auth).clone().flatten()
    }

    fn token(&self) -> Option<Arc<str>> {
        let mut auth = lock(&self.auth);
        loop {
            if let Some(token) = &*auth {
                return token.clone();
            }
            auth = self
                .auth_known
                .wait(auth)
                .unwrap_or_else(|poison| poison.into_inner());
        }
    }

    /// The time to wait before the next API request, if the budget has no more
    /// than `reserve` requests.
    pub fn wait_time(&self, reserve: u32) -> Option<Duration> {
        lock(&self.budget).wait(reserve, now())
    }

    /// The time to wait before the next change.
    pub fn wait_to_write(&self) -> Option<Duration> {
        lock(&self.writes).wait(0, now())
    }

    /// The account of `token`. This does not use or change the token of the
    /// client.
    ///
    /// The number of notifications that the user did not read comes with it.
    pub fn account(&self, token: &str) -> Result<(Account, u32), Error> {
        let answer = self.get("/me", None, Some(token))?;
        model::parse_me(&answer.body).map_err(bad_json)
    }

    /// A channel, or another page: see [`Page`].
    pub fn channel(&self, slug: &str) -> Result<ChannelInfo, Error> {
        if let Some(page) = Page::of(slug) {
            if let Page::Search(_, text) = page {
                let title = if text.is_empty() { "Explore" } else { text };
                return Ok(ChannelInfo {
                    slug: slug.into(),
                    title: title.into(),
                    ..ChannelInfo::default()
                });
            }
            let answer = self.get(&page.path(), None, self.token().as_deref());
            let answer = answer.map_err(Error::of_page)?;
            return model::parse_person(slug, &answer.body).map_err(bad_json);
        }
        let answer = self.get(&format!("/channels/{slug}"), None, self.token().as_deref())?;
        model::parse_channel(&answer.body).map_err(bad_json)
    }

    /// `page` starts at 1.
    pub fn contents(
        &self,
        slug: &str,
        order: BlockOrder,
        page: u32,
        etag: Option<&str>,
    ) -> Result<Contents, Error> {
        if let Some(of @ Page::Search(..)) = Page::of(slug) {
            return self
                .page(&of.path(), page, etag)
                .map_err(|error| match error {
                    Error::NoAccess => Error::NoPlan,
                    error => error,
                });
        }
        if let Some(of) = Page::of(slug) {
            let path = format!("{}/{CHANNELS_OF}", of.path());
            let answer = self.page(&path, page, etag).map_err(Error::of_page)?;
            return Ok(last_changed_first(answer));
        }
        let sort = order.sort().map(|sort| format!("sort={sort}&"));
        let sort = sort.unwrap_or_default();
        self.page(&format!("/channels/{slug}/contents?{sort}"), page, etag)
    }

    /// The channels of a user, the last changed ones on the first page. With
    /// the token of that user, the private ones too. The list comes from the
    /// search of Are.na: it can be some seconds late, and the rows of a page
    /// have the opposite order.
    pub fn channels_of(&self, user: u64, page: u32, etag: Option<&str>) -> Result<Contents, Error> {
        let path = format!("/users/{user}/{CHANNELS_OF}");
        self.page(&path, page, etag)
    }

    /// A part of the feed or of the notifications, and the cursor of the next
    /// part.
    pub(crate) fn news(
        &self,
        address: &str,
        next: Option<&str>,
    ) -> Result<(Vec<news::Entry>, Option<String>), Error> {
        let name = if address == news::NOTICES {
            "notifications"
        } else {
            "feed"
        };
        let next = next.map(|next| format!("&next={}", encoded(next)));
        let next = next.unwrap_or_default();
        let path = format!("/me/{name}?limit={PER_PAGE}{next}");
        let answer = self.get(&path, None, self.token().as_deref());
        news::parse(&answer.map_err(Error::of_page)?.body).map_err(bad_json)
    }

    /// Marks a notification as read, or all of them. Gives the number of the
    /// others.
    pub(crate) fn read_news(&self, id: Option<u64>, token: &str) -> Result<u32, Error> {
        let path = match id {
            Some(id) => format!("/me/notifications/{id}/read"),
            None => "/me/notifications/read".into(),
        };
        let answer = self.write(&path, &json!({}), token)?;
        let json: Value = serde_json::from_slice(&answer).map_err(bad_json)?;
        let left = json.pointer("/meta/notifications").and_then(Value::as_u64);
        Ok(left.unwrap_or(0) as u32)
    }

    /// The channels that a user follows, the last followed one first.
    pub fn followed_by(&self, user: u64, page: u32, etag: Option<&str>) -> Result<Contents, Error> {
        self.page(
            &format!("/users/{user}/following?type=Channel&"),
            page,
            etag,
        )
    }

    pub fn block(&self, id: u64) -> Result<Block, Error> {
        let answer = self.get(&format!("/blocks/{id}"), None, self.token().as_deref())?;
        let json = serde_json::from_slice(&answer.body).map_err(bad_json)?;
        block::parse(json).map_err(bad_json)
    }

    /// The comments on a block. The first page has the newest ones.
    pub(crate) fn comments(&self, block: u64, page: u32) -> Result<Comments, Error> {
        let path =
            format!("/blocks/{block}/comments?sort=created_at_desc&per={PER_PAGE}&page={page}");
        let answer = self.get(&path, None, self.token().as_deref())?;
        Comments::parse(&answer.body).map_err(bad_json)
    }

    pub(crate) fn comment(
        &self,
        block: u64,
        text: &str,
        user: u64,
        token: &str,
    ) -> Result<Comment, Error> {
        let path = format!("/blocks/{block}/comments");
        let answer = self.write(&path, &json!({ "body": text }), token)?;
        comments::parse_one(&answer, user).map_err(bad_json)
    }

    /// Deletes a comment of the user. Nobody can take this back.
    pub(crate) fn erase(&self, comment: u64, token: &str) -> Result<(), Error> {
        self.delete(&format!("/comments/{comment}"), token)
    }

    /// A page of the channels that have the block, and the number of all of
    /// them. The order is [`ConnectionOrder::Newest`] or the opposite one.
    pub fn channels_with(
        &self,
        block: u64,
        order: ConnectionOrder,
        page: u32,
    ) -> Result<(Vec<Item>, usize), Error> {
        let (sort, per) = (order.sort(), also::PER);
        let path = format!("/blocks/{block}/connections?sort={sort}&per={per}&page={page}");
        let answer = self.get(&path, None, self.token().as_deref())?;
        model::parse_page(&answer.body).map_err(bad_json)
    }

    /// The channels that the user connected the block to, each one with the
    /// number of the connection. A block has one page of them, or less.
    pub fn my_channels_with(&self, block: u64, token: &str) -> Result<Vec<Linked>, Error> {
        let path = format!("/blocks/{block}/connections?filter=OWN&per={MAX_PER_PAGE}");
        let answer = self.get(&path, None, Some(token))?;
        model::parse_linked(&answer.body).map_err(bad_json)
    }

    /// The newest channels of the user. The list can be some seconds late.
    pub fn newest_channels(&self, user: u64, token: &str) -> Result<Vec<Item>, Error> {
        let path = format!("/users/{user}/contents?type=Channel&sort=created_at_desc&per=10");
        let answer = self.get(&path, None, Some(token))?;
        let (channels, _) = model::parse_page(&answer.body).map_err(bad_json)?;
        Ok(channels)
    }

    /// An empty description is none.
    pub fn create_channel(
        &self,
        title: &str,
        description: &str,
        visibility: Visibility,
        token: &str,
    ) -> Result<Item, Error> {
        let mut body = json!({ "title": title, "visibility": visibility.name() });
        if !description.is_empty() {
            body["description"] = description.into();
        }
        let answer = self.write("/channels", &body, token)?;
        model::parse_new_channel(&answer).map_err(bad_json)
    }

    /// Changes the fields of a channel or a block, and gives its new state,
    /// also as the server wrote it.
    pub fn revise(
        &self,
        item: Key,
        fields: &Fields,
        token: &str,
    ) -> Result<(Item, Vec<u8>), Error> {
        let mut body = json!({});
        let texts = [
            ("title", &fields.title),
            ("description", &fields.description),
            ("content", &fields.text),
        ];
        for (name, text) in texts {
            if let Some(text) = text {
                // A channel has no empty description: it has none.
                body[name] = match text.is_empty() && item.is_channel {
                    true => Value::Null,
                    false => text.as_str().into(),
                };
            }
        }
        if let Some(visibility) = fields.visibility {
            body["visibility"] = visibility.name().into();
        }
        let path = path_of(item);
        let answer = self.send("PUT", &path, &body, token)?;
        let new = match item.is_channel {
            true => model::parse_new_channel(&answer),
            false => model::parse_new_block(&answer),
        };
        Ok((new.map_err(bad_json)?, answer))
    }

    /// The texts of a channel or a block, as its owner wrote them.
    pub fn texts(&self, item: Key) -> Result<Texts, Error> {
        let answer = self.get(&path_of(item), None, self.token().as_deref())?;
        model::parse_texts(&answer.body).map_err(bad_json)
    }

    /// Nobody can take this back.
    pub fn delete_channel(&self, channel: u64, token: &str) -> Result<(), Error> {
        self.delete(&format!("/channels/{channel}"), token)
    }

    /// Connects an item to a channel, and gives the number of the connection.
    /// Without a position, it goes to the top. `silent` keeps it out of the
    /// feed.
    pub fn connect(
        &self,
        item: Key,
        channel: u64,
        position: Option<u64>,
        silent: bool,
        token: &str,
    ) -> Result<u64, Error> {
        let to = match position {
            Some(position) => json!({ "id": channel, "position": position }),
            None => json!({ "id": channel }),
        };
        let body = json!({
            "connectable_id": item.id,
            "connectable_type": if item.is_channel { "Channel" } else { "Block" },
            "channels": [to],
            "silent": silent,
        });
        let answer = self.write("/connections", &body, token)?;
        model::parse_connection(&answer).map_err(bad_json)
    }

    /// Makes a block in a channel. `value` is a text, or an address.
    pub fn create_block(
        &self,
        value: &str,
        title: Option<&str>,
        channel: u64,
        silent: bool,
        token: &str,
    ) -> Result<Item, Error> {
        let mut body = json!({
            "value": value,
            "channels": [{ "id": channel }],
            "silent": silent,
        });
        if let Some(title) = title {
            body["title"] = title.into();
        }
        let answer = self.write("/blocks", &body, token)?;
        model::parse_new_block(&answer).map_err(bad_json)
    }

    /// Sends a file to the storage of Are.na, and gives its address for
    /// [`Client::create_block`]. `length` is its size in bytes.
    pub fn upload(
        &self,
        name: &str,
        kind: &str,
        file: &mut dyn io::Read,
        length: u64,
        token: &str,
    ) -> Result<String, Error> {
        let body = json!({ "files": [{ "filename": name, "content_type": kind }] });
        let answer = self.write("/uploads/presign", &body, token)?;
        let place = model::parse_place(&answer).map_err(bad_json)?;
        let is_test = !self.base.starts_with("https://");
        if !place.upload_url.starts_with("https://") && !is_test {
            return Err(Error::Other("the address for the file is not safe".into()));
        }
        // This address has its own permission. The token must not go there.
        let request = self
            .files
            .put(&place.upload_url)
            .header("Content-Type", &place.content_type)
            .header("Content-Length", length);
        let sent = self.note_file("PUT", &place.upload_url);
        let answer = request.send(SendBody::from_reader(file));
        self.note(sent, &answer);
        let answer = answer?;
        match answer.status().as_u16() {
            200..=299 => Ok(format!("{STORAGE}{}", place.key)),
            408 | 429 | 500..=599 => Err(Error::Network("the storage did not take it".into())),
            status => Err(Error::Other(format!("the storage gave the error {status}"))),
        }
    }

    /// The place of a connection in its channel.
    pub fn position(&self, connection: u64, token: &str) -> Result<u64, Error> {
        let answer = self.get(&format!("/connections/{connection}"), None, Some(token))?;
        model::parse_position(&answer.body).map_err(bad_json)
    }

    /// Gives a connection another position.
    pub fn shift(&self, connection: u64, to: Movement, token: &str) -> Result<(), Error> {
        let body = match to {
            Movement::Top => json!({ "movement": "move_to_top" }),
            Movement::Bottom => json!({ "movement": "move_to_bottom" }),
            Movement::To(position) => json!({ "movement": "insert_at", "position": position }),
        };
        self.write(&format!("/connections/{connection}/move"), &body, token)
            .map(|_| ())
    }

    /// Removes a connection. The block stays on Are.na.
    pub fn disconnect(&self, connection: u64, token: &str) -> Result<(), Error> {
        self.delete(&format!("/connections/{connection}"), token)
    }

    fn delete(&self, path: &str, token: &str) -> Result<(), Error> {
        self.take_write()?;
        let request = self.agent.delete(format!("{}{path}", self.base));
        let sent = self.traffic.send(Way::Change, "DELETE", path, now());
        let answer = request
            .header("Authorization", format!("Bearer {token}"))
            .call();
        self.written(self.heard(sent, answer)?).map(|_| ())
    }

    fn write(&self, path: &str, body: &Value, token: &str) -> Result<Vec<u8>, Error> {
        self.send("POST", path, body, token)
    }

    fn send(
        &self,
        method: &'static str,
        path: &str,
        body: &Value,
        token: &str,
    ) -> Result<Vec<u8>, Error> {
        self.take_write()?;
        let address = format!("{}{path}", self.base);
        let request = match method {
            "PUT" => self.agent.put(address),
            _ => self.agent.post(address),
        };
        let sent = self.traffic.send(Way::Change, method, path, now());
        let answer = request
            .header("Authorization", format!("Bearer {token}"))
            .content_type("application/json")
            .send(body.to_string());
        self.written(self.heard(sent, answer)?)
    }

    /// Notes what the answer says about the limits.
    fn heard(
        &self,
        sent: Sent,
        answer: Result<Response<Body>, ureq::Error>,
    ) -> Result<Response<Body>, Error> {
        self.note(sent, &answer);
        Ok(answer?)
    }

    fn note(&self, sent: Sent, answer: &Result<Response<Body>, ureq::Error>) {
        let about = answer.as_ref().ok();
        let about = about.map(|answer| (answer.status().as_u16(), answer.headers()));
        self.traffic.end(sent, about, now());
    }

    /// Notes a request for an image or a file.
    fn note_file(&self, method: &'static str, url: &str) -> Sent {
        self.traffic.send(Way::File, method, &place(url), now())
    }

    fn take_write(&self) -> Result<(), Error> {
        let taken = lock(&self.writes).take(now());
        taken.map_err(|_| Error::RateLimited)
    }

    /// The body of the answer to a change, or why the server refused it.
    fn written(&self, mut answer: Response<Body>) -> Result<Vec<u8>, Error> {
        let headers = answer.headers();
        let remaining = number(headers, "x-ratelimit-remaining").map(|n| n as u32);
        lock(&self.writes).update(remaining, number(headers, "x-ratelimit-reset"));
        let wait = number(headers, "retry-after");
        let status = answer.status().as_u16();
        // A gateway that waited too long does not know what the server did.
        if matches!(status, 408 | 502..=504) {
            return Err(Error::Network(format!("status {status}")));
        }
        let body = answer.body_mut().read_to_vec();
        match status {
            200..=299 => Ok(body?),
            401 => Err(Error::BadToken),
            403 => Err(Error::NoAccess),
            404 => Err(Error::NotFound),
            429 => {
                lock(&self.writes).refused(now(), wait);
                Err(Error::RateLimited)
            }
            _ => {
                let reason = body.ok().and_then(|body| model::parse_reason(&body));
                let text = reason.unwrap_or_else(|| format!("Are.na gave the error {status}."));
                Err(Error::Other(text))
            }
        }
    }

    fn page(&self, path: &str, page: u32, etag: Option<&str>) -> Result<Contents, Error> {
        let path = format!("{path}per={PER_PAGE}&page={page}");
        let answer = self.get(&path, etag, self.token().as_deref())?;
        if answer.status == 304 {
            return Ok(Contents::NotModified);
        }
        let (items, total) = model::parse_page(&answer.body).map_err(bad_json)?;
        Ok(Contents::New {
            items,
            total,
            etag: answer.etag,
            raw: answer.body,
        })
    }

    fn get(&self, path: &str, etag: Option<&str>, token: Option<&str>) -> Result<Answer, Error> {
        lock(&self.budget)
            .take(now())
            .map_err(|_| Error::RateLimited)?;
        let mut request = self.agent.get(format!("{}{path}", self.base));
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let sent = self.traffic.send(Way::Read, "GET", path, now());
        let mut response = self.heard(sent, request.call())?;
        let headers = response.headers();
        let remaining = number(headers, "x-ratelimit-remaining").map(|n| n as u32);
        lock(&self.budget).update(remaining, number(headers, "x-ratelimit-reset"));
        let etag = headers
            .get("etag")
            .and_then(|tag| tag.to_str().ok())
            .map(str::to_owned);
        match response.status().as_u16() {
            status @ (200 | 304) => Ok(Answer {
                status,
                body: response.body_mut().read_to_vec()?,
                etag,
            }),
            401 => Err(Error::BadToken),
            403 => Err(Error::NoAccess),
            404 => Err(Error::NotFound),
            429 => {
                lock(&self.budget).refused(now(), None);
                Err(Error::RateLimited)
            }
            status => Err(Error::Other(format!("Are.na gave the error {status}."))),
        }
    }

    /// Downloads an image. WebP is much smaller than JPEG here. The error has
    /// the kind `NotFound` when another try is of no use.
    pub fn image(&self, url: &str) -> io::Result<Vec<u8>> {
        let sent = self.note_file("GET", url);
        let request = self.images.get(url);
        let answer = request.header("Accept", "image/webp,image/*").call();
        self.note(sent, &answer);
        let mut response = answer.map_err(io::Error::other)?;
        let kind = match response.status().as_u16() {
            200 => None,
            403 | 404 | 410 => Some(io::ErrorKind::NotFound),
            _ => Some(io::ErrorKind::Other),
        };
        if let Some(kind) = kind {
            return Err(io::Error::new(
                kind,
                format!("status {}", response.status()),
            ));
        }
        let body = response.body_mut().with_config().limit(MAX_IMAGE_BYTES);
        body.read_to_vec().map_err(io::Error::other)
    }

    /// Downloads a file of any size, without the token. It stops when
    /// `goes_on` gives false.
    pub fn file(
        &self,
        url: &str,
        to: &mut impl io::Write,
        goes_on: impl Fn() -> bool,
    ) -> Result<(), FileError> {
        let sent = self.note_file("GET", url);
        let answer = self.files.get(url).call();
        self.note(sent, &answer);
        let mut response = answer.map_err(|error| FileError::Network(error.to_string()))?;
        arrived(response.status().as_u16())?;
        copy(&mut response, to, |_| goes_on())
    }

    /// As [`Client::file`], for a file that has its first `start` bytes.
    /// `goes_on` gets the number of bytes that are in the file.
    pub fn file_from(
        &self,
        url: &str,
        start: u64,
        to: &mut File,
        mut goes_on: impl FnMut(u64) -> bool,
    ) -> Result<(), FileError> {
        let mut request = self.files.get(url);
        if start > 0 {
            request = request.header("Range", format!("bytes={start}-"));
        }
        let sent = self.note_file("GET", url);
        let answer = request.call();
        self.note(sent, &answer);
        let mut response = answer.map_err(|error| FileError::Network(error.to_string()))?;
        let start = match response.status().as_u16() {
            206 => start,
            // The server sends the full file again.
            status => {
                arrived(status)?;
                to.set_len(0)?;
                0
            }
        };
        to.seek(SeekFrom::Start(start))?;
        copy(&mut response, to, |count| goes_on(start + count))
    }
}

/// A text as a part of an address.
pub(crate) fn encoded(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte.into());
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn arrived(status: u16) -> Result<(), FileError> {
    match status {
        200 => Ok(()),
        403 | 404 | 410 => Err(FileError::Gone),
        status => Err(FileError::Network(format!("status {status}"))),
    }
}

/// `goes_on` gets the number of bytes that are written.
fn copy(
    response: &mut Response<Body>,
    to: &mut impl io::Write,
    mut goes_on: impl FnMut(u64) -> bool,
) -> Result<(), FileError> {
    let mut body = response.body_mut().as_reader();
    let (mut buffer, mut done) = (vec![0; 64 << 10], 0);
    while goes_on(done) {
        match body.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                to.write_all(&buffer[..count])?;
                done += count as u64;
            }
            Err(error) => return Err(FileError::Network(error.to_string())),
        }
    }
    Err(FileError::Stopped)
}

struct Answer {
    status: u16,
    body: Vec<u8>,
    etag: Option<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn number(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

fn path_of(item: Key) -> String {
    let kind = if item.is_channel {
        "channels"
    } else {
        "blocks"
    };
    format!("/{kind}/{}", item.id)
}

fn bad_json(error: serde_json::Error) -> Error {
    Error::Other(format!("Are.na sent data that Ashlar cannot read: {error}"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_stops_at_zero_until_the_reset() {
        let mut budget = Budget::default();
        assert_eq!(budget.take(100), Ok(()));
        budget.update(Some(1), Some(160));
        assert_eq!(budget.take(100), Ok(()));
        assert_eq!(budget.take(100), Err(Duration::from_secs(60)));
        assert_eq!(budget.take(160), Ok(()));
        assert_eq!(budget.take(160), Ok(()));
    }

    #[test]
    fn a_refused_request_always_causes_a_wait() {
        let mut budget = Budget::default();
        budget.refused(100, None);
        assert_eq!(budget.take(100), Err(Duration::from_secs(REFUSED_WAIT)));
        budget.refused(100, Some(37));
        assert_eq!(budget.wait(0, 100), Some(Duration::from_secs(37)));
        assert_eq!(budget.wait(0, 137), None);
    }

    #[test]
    fn a_late_answer_does_not_increase_the_budget() {
        let mut budget = Budget::default();
        budget.update(Some(5), Some(160));
        budget.update(Some(9), Some(160));
        budget.update(Some(30), Some(100));
        assert_eq!(
            budget,
            Budget {
                remaining: Some(5),
                reset: 160
            }
        );
        budget.update(Some(29), Some(220));
        assert_eq!(budget.remaining, Some(29));
    }
}

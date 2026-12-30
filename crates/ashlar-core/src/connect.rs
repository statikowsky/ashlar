//! The changes of the user on Are.na: a block goes into a channel, or out of
//! it. One thread sends them in their order. The UI shows a change at once,
//! and each change gets one answer.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::PER_PAGE;
use crate::add::{self, Addition};
use crate::api::{Contents, Error};
use crate::comments::Remark;
use crate::engine::{Engine, Event, Shared};
use crate::model::{self, Item, Key, Linked, Visibility};
use crate::order::BlockOrder;
use crate::revise::{Deletion, NewChannel, Revision};
use crate::shift::Shift;

/// After the last change, Ashlar waits for this time. Then it gets the list
/// of channels again: the search and the offline copy need it.
pub(crate) const SETTLE: Duration = Duration::from_secs(3);
/// The number of channels that the UI offers first.
pub const RECENT: usize = 3;

/// The channel for a block.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// The number of a channel.
    Channel(u64),
    /// A channel that is not there now.
    New {
        title: String,
        visibility: Visibility,
    },
}

/// Ashlar looks for a connection in this number of pages of a channel.
const MOST_PAGES: u32 = 20;

/// A block or a channel for a channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// The UI knows the change by this number. A second try has the same one.
    /// With the number of a [`Removal`], the item goes back to its place.
    pub number: u64,
    pub item: Key,
    pub to: Target,
    /// The block is possibly in this channel now. The server has no other
    /// safe way for a second try: without this, a block can be there twice.
    pub check: bool,
    /// The connection does not show in the feed.
    pub silent: bool,
}

/// An item that goes out of a channel. It can be there for years.
#[derive(Clone, Debug, PartialEq)]
pub struct Removal {
    /// See [`Link::number`].
    pub number: u64,
    pub item: Key,
    pub channel: u64,
    pub slug: Arc<str>,
}

/// What the server did with a [`Link`].
#[derive(Clone, Debug, PartialEq)]
pub enum Linking {
    Done,
    /// The block was in the channel before, so nothing changed.
    WasThere,
    Failed(Refusal),
}

/// Why a change is not on Are.na.
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    /// Usually the token can only read.
    NoAccess,
    NoConnection,
    /// Are.na permits no more changes for this time.
    Limit(Duration),
    /// The reason in words, without a full stop.
    Other(String),
}

pub(crate) struct Job {
    pub session: u64,
    pub change: Change,
}

pub(crate) enum Change {
    Link(Link),
    /// A new block, and its text or its address.
    Add(Addition, String),
    /// Takes back the link with this number.
    Unlink(u64),
    Remove(Removal),
    Shift(Shift),
    Revise(Revision),
    Create(NewChannel),
    Delete(Deletion),
    Comment(Remark),
    /// Deletes a comment.
    Erase {
        block: u64,
        comment: u64,
    },
}

/// The number of a channel, and an item in it.
pub(crate) type Spot = (u64, Key);

/// What Ashlar changed since its start.
#[derive(Default)]
pub(crate) struct Made {
    /// The new blocks, by the number of their addition.
    pub added: HashMap<u64, Key>,
    /// The blocks that were there before the first try of an addition.
    pub known: HashMap<u64, HashSet<u64>>,
    /// The links that worked, by their number.
    links: HashMap<u64, Spot>,
    /// The connections that the server has now for them.
    pub connections: HashMap<Spot, u64>,
    /// Where the item of a removal was.
    places: HashMap<u64, Place>,
}

impl Made {
    /// The item on the server. An addition that did not work has none.
    pub fn real(&self, item: Key) -> Option<Key> {
        match item.draft_number() {
            Some(number) => self.added.get(&number).copied(),
            None => Some(item),
        }
    }
}

struct Place {
    position: Option<u64>,
    slug: Arc<str>,
    /// The local page that had it.
    page: Option<u32>,
}

impl Engine {
    /// Connects a block to a channel; [`Event::Linked`] has the answer.
    pub fn connect(&self, link: Link) {
        self.send(Change::Link(link));
    }

    /// Takes back a link; [`Event::Unlinked`] has the answer.
    pub fn disconnect(&self, number: u64) {
        self.send(Change::Unlink(number));
    }

    /// Removes an item from a channel; [`Event::Unlinked`] has the answer. A
    /// [`Link`] with the same number puts it back.
    pub fn remove(&self, removal: Removal) {
        // A file that did not arrive is only here.
        if self.shared.uploads().remove(&removal.number) {
            return (self.shared.sink)(Event::Unlinked {
                number: removal.number,
                result: Ok(()),
            });
        }
        if !removal.item.is_channel {
            let (slug, block) = (&removal.slug, removal.item.id);
            self.shared.hide(slug, block, true);
        }
        self.send(Change::Remove(removal));
    }

    pub(crate) fn send(&self, change: Change) {
        let session = self.shared.store.session();
        self.shared.open_changes.fetch_add(1, Ordering::AcqRel);
        let _ = self.changes.send(Job { session, change });
    }

    /// Waits until the server has all changes, but not longer than `limit`:
    /// the app quits.
    pub fn finish_changes(&self, limit: Duration) {
        let start = Instant::now();
        while self.shared.open_changes.load(Ordering::Acquire) > 0 && start.elapsed() < limit {
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Asks in which channels the user has the block: one API request.
    pub fn find_my_channels(&self, block: u64) {
        self.in_background(move |shared| {
            let Some(token) = shared.client.known_token() else {
                return;
            };
            if let Ok(linked) = shared.client.my_channels_with(block, &token) {
                let channels = linked.iter().map(|linked| linked.channel).collect();
                (shared.sink)(Event::MyChannelsWith { block, channels });
            }
        });
    }

    /// The time until Are.na permits the next change, if there is a limit now.
    pub fn wait_to_write(&self) -> Option<Duration> {
        self.shared.client.wait_to_write()
    }

    /// The channels that the user connected blocks to, the last one first.
    pub fn recent_channels(&self) -> Vec<u64> {
        self.shared.store.recent_channels().unwrap_or_default()
    }

    pub fn save_recent_channels(&self, channels: Vec<u64>) {
        let session = self.shared.store.session();
        self.in_background(move |shared| {
            if let Err(error) = shared.store.set_recent_channels(session, &channels) {
                eprintln!("ashlar: the last channels are not saved: {error}");
            }
        });
    }

    /// True when new connections do not show in the feed.
    pub fn is_silent(&self) -> bool {
        self.shared.store.is_silent().unwrap_or(false)
    }

    pub fn set_silent(&self, on: bool) {
        self.in_background(move |shared| {
            if let Err(error) = shared.store.set_silent(on) {
                eprintln!("ashlar: the setting is not saved: {error}");
            }
        });
    }
}

pub(crate) fn work(shared: &Arc<Shared>, jobs: &Receiver<Job>) {
    let mut made = Made::default();
    // The list of the channels can be late on the server, so it comes two
    // times after the last change.
    let mut lists = 0;
    loop {
        let job = match lists {
            2 => jobs.recv_timeout(shared.settle),
            1 => jobs.recv_timeout(shared.settle * 10),
            _ => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match job {
            Ok(job) => {
                if shared.change(job, &mut made) {
                    lists = 2;
                }
                shared.open_changes.fetch_sub(1, Ordering::AcqRel);
            }
            Err(RecvTimeoutError::Timeout) => {
                lists -= 1;
                let shared = shared.clone();
                // The list can wait for the limit of the server, and the next
                // change must not. An error is no problem: the next check of
                // the list finds the change too.
                thread::spawn(move || shared.list_again());
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

impl Shared {
    /// Gives true when something is new on Are.na.
    fn change(self: &Arc<Self>, job: Job, made: &mut Made) -> bool {
        // First the token: after a sign-out, the session is another one.
        let token = self.client.known_token();
        if self.store.session() != job.session {
            return false;
        }
        let Some(token) = token else {
            // The start of the app, or of a sign-out.
            if let Change::Remove(removal) = &job.change {
                self.hide(&removal.slug, removal.item.id, false);
            }
            (self.sink)(match job.change {
                Change::Link(Link { number, .. }) => Event::Linked {
                    number,
                    channel: None,
                    result: Linking::Failed(Refusal::NoConnection),
                },
                Change::Add(Addition { number, .. }, _) => {
                    add::answer(number, Err(Refusal::NoConnection))
                }
                Change::Shift(Shift { number, back, .. }) => Event::Shifted {
                    number,
                    back,
                    result: Err(Refusal::NoConnection),
                },
                Change::Revise(Revision { number, .. }) => Event::Revised {
                    number,
                    result: Err(Refusal::NoConnection),
                },
                Change::Create(NewChannel { number, .. }) => Event::Created {
                    number,
                    result: Err(Refusal::NoConnection),
                },
                Change::Delete(Deletion { number, .. }) => Event::Deleted {
                    number,
                    result: Err(Refusal::NoConnection),
                },
                Change::Comment(Remark { number, block, .. }) => Event::Commented {
                    number,
                    block,
                    result: Err(Refusal::NoConnection),
                },
                Change::Erase { block, comment } => Event::Erased {
                    block,
                    comment,
                    result: Err(Refusal::NoConnection),
                },
                Change::Unlink(number) | Change::Remove(Removal { number, .. }) => {
                    Event::Unlinked {
                        number,
                        result: Err(Refusal::NoConnection),
                    }
                }
            });
            return false;
        };
        match job.change {
            Change::Link(link) => {
                let mut channel = None;
                let back = made.places.get(&link.number);
                let position = back.and_then(|place| place.position);
                let result = self.link(&link, position, &mut channel, &token);
                let is_new = channel.is_some() || matches!(result, Ok(Some(_)));
                let result = match result {
                    Ok(Some((id, connection))) => {
                        let spot = (id, link.item);
                        made.links.insert(link.number, spot);
                        made.connections.insert(spot, connection);
                        if let Some(place) = made.places.remove(&link.number)
                            && let Some(page) = place.page
                        {
                            // The search needs its page again. This can wait
                            // for the limit of the server.
                            let shared = self.clone();
                            thread::spawn(move || shared.fetch_page(&place.slug, page));
                        }
                        Linking::Done
                    }
                    Ok(None) => Linking::WasThere,
                    Err(error) => Linking::Failed(self.refusal(error)),
                };
                (self.sink)(Event::Linked {
                    number: link.number,
                    channel,
                    result,
                });
                is_new
            }
            Change::Add(addition, value) => {
                let number = addition.number;
                let result = self.add(&addition, &value, made, &token);
                let new = result.as_ref().ok().map(Item::key);
                if let Some(item) = new {
                    made.added.insert(number, item);
                    self.watch(&addition.slug);
                }
                let result = result.map_err(|error| self.refusal(error));
                (self.sink)(add::answer(number, result));
                // An undo of the user is in the queue, thus it comes later.
                for link in addition.then.into_iter().filter(|_| new.is_some()) {
                    let item = new.unwrap_or(link.item);
                    let change = Change::Link(Link { item, ..link });
                    let session = job.session;
                    self.change(Job { session, change }, made);
                }
                new.is_some()
            }
            Change::Shift(shift) => {
                let result = self.shift(&shift, made, &token);
                let (number, back) = (shift.number, shift.back);
                let result = result.map_err(|error| self.refusal(error));
                let is_new = result.is_ok();
                (self.sink)(Event::Shifted {
                    number,
                    back,
                    result,
                });
                is_new
            }
            Change::Revise(revision) => {
                let result = self.revise(&revision, job.session, &token);
                let number = revision.number;
                (self.sink)(Event::Revised { number, result });
                revision.item.is_channel
            }
            Change::Comment(remark) => {
                let result = self.comment(&remark, &token);
                let result = result.map_err(|error| self.refusal(error));
                let (number, block) = (remark.number, remark.block);
                (self.sink)(Event::Commented {
                    number,
                    block,
                    result,
                });
                false
            }
            Change::Erase { block, comment } => {
                let result = self.erase(comment, &token);
                let result = result.map_err(|error| self.refusal(error));
                (self.sink)(Event::Erased {
                    block,
                    comment,
                    result,
                });
                false
            }
            Change::Create(channel) => {
                let (number, result) = (channel.number, self.create(&channel, &token));
                (self.sink)(Event::Created { number, result });
                true
            }
            Change::Delete(deletion) => {
                let result = self.delete(&deletion, job.session, &token);
                let number = deletion.number;
                (self.sink)(Event::Deleted { number, result });
                true
            }
            Change::Unlink(number) => {
                // Without a connection, the link did not work.
                let Some(&spot) = made.links.get(&number) else {
                    return false;
                };
                let connection = made.connections.get(&spot);
                let result = match connection.map(|it| self.client.disconnect(*it, &token)) {
                    // Another app removed it.
                    None | Some(Ok(()) | Err(Error::NotFound)) => {
                        made.links.remove(&number);
                        made.connections.remove(&spot);
                        Ok(())
                    }
                    Some(Err(error)) => Err(self.refusal(error)),
                };
                let is_new = result.is_ok();
                (self.sink)(Event::Unlinked { number, result });
                is_new
            }
            Change::Remove(mut removal) => {
                let number = removal.number;
                self.hide(&removal.slug, removal.item.id, false);
                match made.added.remove(&number) {
                    // The UI possibly did not know its number.
                    Some(item) => removal.item = item,
                    // The server did not make this block.
                    None if removal.item.is_draft() => return false,
                    None => {}
                }
                self.hide(&removal.slug, removal.item.id, !removal.item.is_channel);
                let result = self.remove(&removal, made, &token);
                let is_new = result.is_ok();
                let result = match result {
                    Ok(position) => {
                        let slug = removal.slug.clone();
                        let page = self.store.take_out(job.session, &slug, removal.item);
                        let page = page.unwrap_or_else(|error| {
                            eprintln!("ashlar: the local page is old: {error}");
                            None
                        });
                        made.connections.remove(&(removal.channel, removal.item));
                        let place = Place {
                            position,
                            slug,
                            page,
                        };
                        made.places.insert(number, place);
                        Ok(())
                    }
                    Err(error) => Err(self.refusal(error)),
                };
                self.hide(&removal.slug, removal.item.id, false);
                (self.sink)(Event::Unlinked { number, result });
                is_new
            }
        }
    }

    /// Removes an item, and gives its position. There is none when it was not
    /// in the channel.
    fn remove(&self, removal: &Removal, made: &Made, token: &str) -> Result<Option<u64>, Error> {
        let spot = (removal.channel, removal.item);
        let connection = match made.connections.get(&spot) {
            Some(connection) => Some(*connection),
            None => self.connection(spot, &removal.slug, token)?,
        };
        let Some(connection) = connection else {
            return Ok(None);
        };
        let position = match self.client.position(connection, token) {
            Ok(position) => position,
            Err(Error::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        match self.client.disconnect(connection, token) {
            Ok(()) | Err(Error::NotFound) => Ok(Some(position)),
            Err(error) => Err(error),
        }
    }

    /// Looks for the connection of an item: in the local pages, in the list
    /// of the user's connections, and then in the pages of the server.
    pub(crate) fn connection(
        &self,
        (channel, item): Spot,
        slug: &str,
        token: &str,
    ) -> Result<Option<u64>, Error> {
        if let Ok(Some(connection)) = self.store.connection(slug, item) {
            return Ok(Some(connection));
        }
        if !item.is_channel
            && let Some(linked) = self.linked(item.id, channel, token)?
            && let Some(connection) = linked.connection
        {
            return Ok(Some(connection));
        }
        self.search_pages(slug, item)
    }

    /// Looks for the connection of an item in the pages of the server.
    /// `channel` is a slug or a number.
    fn search_pages(&self, channel: &str, item: Key) -> Result<Option<u64>, Error> {
        for page in 1..=MOST_PAGES {
            self.wait_for_budget();
            let contents = self
                .client
                .contents(channel, BlockOrder::Channel, page, None)?;
            let Contents::New { raw, total, .. } = contents else {
                break;
            };
            if let Some(connection) = model::find_connection(&raw, item) {
                return Ok(Some(connection));
            }
            if page as usize * PER_PAGE >= total {
                return Ok(None);
            }
        }
        let text = "Ashlar does not find it in this large channel";
        Err(Error::Other(text.into()))
    }

    /// Gives the channel and the number of the new connection, or `None` when
    /// the item was there before. `channel` gets the new channel, also when
    /// only the connection failed.
    fn link(
        &self,
        link: &Link,
        position: Option<u64>,
        channel: &mut Option<Item>,
        token: &str,
    ) -> Result<Option<(u64, u64)>, Error> {
        let id = match &link.to {
            Target::Channel(id) => *id,
            Target::New { title, visibility } => {
                let new = self.make_channel(title, "", *visibility, link.check, token)?;
                channel.insert(new).id
            }
        };
        // The list of the server has only blocks, and not channels.
        let linked = || match link.item.is_channel {
            true => {
                let connection = self.search_pages(&id.to_string(), link.item)?;
                Ok(connection.map(|connection| Linked {
                    channel: id,
                    connection: Some(connection),
                }))
            }
            false => self.linked(link.item.id, id, token),
        };
        if link.check && linked()?.is_some() {
            return Ok(None);
        }
        let connected = self
            .client
            .connect(link.item, id, position, link.silent, token);
        match connected {
            Ok(connection) => Ok(Some((id, connection))),
            // The answer is lost, but possibly the connection is there.
            Err(Error::Network(error)) => match linked() {
                Ok(Some(Linked {
                    connection: Some(connection),
                    ..
                })) => Ok(Some((id, connection))),
                Ok(Some(_)) => Ok(None),
                _ => Err(Error::Network(error)),
            },
            Err(error) => Err(error),
        }
    }

    fn linked(&self, block: u64, channel: u64, token: &str) -> Result<Option<Linked>, Error> {
        let mut linked = self.client.my_channels_with(block, token)?.into_iter();
        Ok(linked.find(|linked| linked.channel == channel))
    }

    /// Makes a channel. With `check`, it can be there from the first try.
    pub(crate) fn make_channel(
        &self,
        title: &str,
        description: &str,
        visibility: Visibility,
        check: bool,
        token: &str,
    ) -> Result<Item, Error> {
        if check && let Some(channel) = self.new_channel(title, token)? {
            return Ok(channel);
        }
        let new = self
            .client
            .create_channel(title, description, visibility, token);
        match new {
            Err(Error::Network(error)) => match self.late_channel(title, token) {
                Ok(Some(channel)) => Ok(channel),
                _ => Err(Error::Network(error)),
            },
            result => result,
        }
    }

    /// Looks for a new channel some times, because the list can be late. An
    /// error means that there is no network, and ends it at once.
    fn late_channel(&self, title: &str, token: &str) -> Result<Option<Item>, Error> {
        for wait in 1..=3 {
            if let Some(channel) = self.new_channel(title, token)? {
                return Ok(Some(channel));
            }
            thread::sleep(self.settle * wait);
        }
        self.new_channel(title, token)
    }

    /// A channel with this title that the local list does not have.
    fn new_channel(&self, title: &str, token: &str) -> Result<Option<Item>, Error> {
        let Ok(Some(account)) = self.store.account() else {
            return Ok(None);
        };
        let known = self.store.my_channels().unwrap_or_default();
        let mut newest = self.client.newest_channels(account.id, token)?.into_iter();
        Ok(newest.find(|channel| {
            channel.title.as_deref() == Some(title) && !known.iter().any(|old| old.id == channel.id)
        }))
    }

    pub(crate) fn refusal(&self, error: Error) -> Refusal {
        match error {
            Error::NoAccess | Error::NoPlan | Error::BadToken => Refusal::NoAccess,
            Error::Network(_) => Refusal::NoConnection,
            Error::NotFound | Error::NoPage => Refusal::Other("it is not on Are.na now".into()),
            Error::RateLimited => {
                let wait = self.client.wait_to_write();
                let wait = wait
                    .or_else(|| self.client.wait_time(0))
                    .unwrap_or_default();
                Refusal::Limit(wait)
            }
            Error::Other(text) => Refusal::Other(text.trim_end_matches('.').into()),
        }
    }
}

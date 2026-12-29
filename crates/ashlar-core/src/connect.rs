//! The changes of the user on Are.na: a block goes into a channel, or out of
//! it. One thread sends them in their order. The UI shows a change at once,
//! and each change gets one answer.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use crate::api::Error;
use crate::engine::{Engine, Event, Shared};
use crate::model::{Item, Linked, Visibility};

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

/// A block for a channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// The UI knows the change by this number. A second try has the same one.
    pub number: u64,
    pub block: u64,
    pub to: Target,
    /// The block is possibly in this channel now. The server has no other
    /// safe way for a second try: without this, a block can be there twice.
    pub check: bool,
    /// The connection does not show in the feed.
    pub silent: bool,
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
    /// The reason in words, without a full stop.
    Other(String),
}

pub(crate) struct Job {
    session: u64,
    change: Change,
}

enum Change {
    Link(Link),
    /// Takes back the link with this number.
    Unlink(u64),
}

/// The connections that Ashlar made since its start.
type Made = HashMap<u64, u64>;

impl Engine {
    /// Connects a block to a channel; [`Event::Linked`] has the answer.
    pub fn connect(&self, link: Link) {
        self.send(Change::Link(link));
    }

    /// Takes back a link; [`Event::Unlinked`] has the answer.
    pub fn disconnect(&self, number: u64) {
        self.send(Change::Unlink(number));
    }

    fn send(&self, change: Change) {
        let session = self.shared.store.session();
        let _ = self.changes.send(Job { session, change });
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
    let mut made = Made::new();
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
    fn change(&self, job: Job, made: &mut Made) -> bool {
        // First the token: after a sign-out, the session is another one.
        let token = self.client.known_token();
        if self.store.session() != job.session {
            return false;
        }
        let Some(token) = token else {
            // The start of the app, or of a sign-out.
            (self.sink)(match job.change {
                Change::Link(Link { number, .. }) => Event::Linked {
                    number,
                    channel: None,
                    result: Linking::Failed(Refusal::NoConnection),
                },
                Change::Unlink(number) => Event::Unlinked {
                    number,
                    result: Err(Refusal::NoConnection),
                },
            });
            return false;
        };
        match job.change {
            Change::Link(link) => {
                let mut channel = None;
                let result = self.link(&link, &mut channel, &token);
                let is_new = channel.is_some() || matches!(result, Ok(Some(_)));
                let result = match result {
                    Ok(Some(connection)) => {
                        made.insert(link.number, connection);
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
            Change::Unlink(number) => {
                // Without a connection, the link did not work.
                let Some(connection) = made.get(&number) else {
                    return false;
                };
                let result = match self.client.disconnect(*connection, &token) {
                    // Another app removed it.
                    Ok(()) | Err(Error::NotFound) => {
                        made.remove(&number);
                        Ok(())
                    }
                    Err(error) => Err(self.refusal(error)),
                };
                let is_new = result.is_ok();
                (self.sink)(Event::Unlinked { number, result });
                is_new
            }
        }
    }

    /// Gives the number of the new connection, or `None` when the block was
    /// there before. `channel` gets the new channel, also when only the
    /// connection failed.
    fn link(
        &self,
        link: &Link,
        channel: &mut Option<Item>,
        token: &str,
    ) -> Result<Option<u64>, Error> {
        let id = match &link.to {
            Target::Channel(id) => *id,
            Target::New { title, visibility } => {
                let new = self.make_channel(title, *visibility, link.check, token)?;
                channel.insert(new).id
            }
        };
        if link.check && self.linked(link.block, id, token)?.is_some() {
            return Ok(None);
        }
        match self.client.connect(link.block, id, link.silent, token) {
            Ok(connection) => Ok(Some(connection)),
            // The answer is lost, but possibly the connection is there.
            Err(Error::Network(error)) => match self.linked(link.block, id, token) {
                Ok(Some(Linked {
                    connection: Some(connection),
                    ..
                })) => Ok(Some(connection)),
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
    fn make_channel(
        &self,
        title: &str,
        visibility: Visibility,
        check: bool,
        token: &str,
    ) -> Result<Item, Error> {
        if check && let Some(channel) = self.new_channel(title, token)? {
            return Ok(channel);
        }
        match self.client.create_channel(title, visibility, token) {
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

    fn refusal(&self, error: Error) -> Refusal {
        match error {
            Error::NoAccess | Error::BadToken => Refusal::NoAccess,
            Error::Network(_) => Refusal::NoConnection,
            Error::NotFound => Refusal::Other("it is not on Are.na now".into()),
            Error::RateLimited => {
                let wait = self.client.wait_to_write();
                let wait = wait
                    .or_else(|| self.client.wait_time(0))
                    .unwrap_or_default();
                let minutes = wait.as_secs().div_ceil(60).max(1);
                let unit = if minutes == 1 { "minute" } else { "minutes" };
                Refusal::Other(format!(
                    "Are.na allows no more changes for {minutes} {unit}"
                ))
            }
            Error::Other(text) => Refusal::Other(text.trim_end_matches('.').into()),
        }
    }
}

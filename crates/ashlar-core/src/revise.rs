//! New channels, changes to the name, the text or the state of a channel or a
//! block, and the deletion of a channel.

use std::sync::Arc;

use crate::api::Error;
use crate::connect::{Change, Refusal};
use crate::engine::{Engine, Event, Shared};
use crate::model::{Item, Key, Visibility};

/// What the user writes. A part without a change is `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fields {
    pub title: Option<String>,
    pub description: Option<String>,
    /// The text of a text block.
    pub text: Option<String>,
    pub visibility: Option<Visibility>,
}

/// The texts of an item, as its owner wrote them. The local pages have them
/// too, but a change must start from the newest ones.
#[derive(Clone, Debug, PartialEq)]
pub struct Texts {
    pub title: String,
    pub description: String,
    /// Only a text block has it.
    pub text: Option<String>,
    /// The server accepts a change of this user.
    pub is_own: bool,
}

impl Fields {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A change to a channel or a block. The server gets only the fields that
/// changed, so a second try does the same as the first one.
#[derive(Clone, Debug, PartialEq)]
pub struct Revision {
    /// See [`crate::Link::number`].
    pub number: u64,
    pub item: Key,
    pub fields: Fields,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewChannel {
    /// See [`crate::Link::number`].
    pub number: u64,
    pub title: String,
    pub description: String,
    pub visibility: Visibility,
    /// The channel is possibly there from the first try.
    pub check: bool,
}

/// The end of a channel on Are.na. Nobody can take this back.
#[derive(Clone, Debug, PartialEq)]
pub struct Deletion {
    /// See [`crate::Link::number`].
    pub number: u64,
    pub channel: u64,
    pub slug: Arc<str>,
}

impl Engine {
    /// Changes an item; [`Event::Revised`] has the answer.
    pub fn revise(&self, revision: Revision) {
        self.send(Change::Revise(revision));
    }

    /// Makes a channel; [`Event::Created`] has the answer.
    pub fn create(&self, channel: NewChannel) {
        self.send(Change::Create(channel));
    }

    /// Deletes a channel; [`Event::Deleted`] has the answer.
    pub fn delete(&self, deletion: Deletion) {
        self.send(Change::Delete(deletion));
    }

    /// Asks for the texts of an item: [`Event::Texts`] has the answer.
    pub fn find_texts(&self, item: Key) {
        self.in_background(move |shared| {
            let texts = shared.client.texts(item);
            let texts = texts.map_err(|error| shared.refusal(error));
            (shared.sink)(Event::Texts { item, texts });
        });
    }
}

impl Shared {
    pub(crate) fn revise(
        &self,
        revision: &Revision,
        session: u64,
        token: &str,
    ) -> Result<Item, Refusal> {
        let answer = self.client.revise(revision.item, &revision.fields, token);
        let (item, raw) = answer.map_err(|error| self.refusal(error))?;
        if let Err(error) = self.store.revise(session, &item, &raw) {
            eprintln!("ashlar: a change is not saved: {error}");
        }
        Ok(item)
    }

    pub(crate) fn create(&self, channel: &NewChannel, token: &str) -> Result<Item, Refusal> {
        let new = self.make_channel(
            &channel.title,
            &channel.description,
            channel.visibility,
            channel.check,
            token,
        );
        new.map_err(|error| self.refusal(error))
    }

    /// Deletes the channel, and all pages of it on this computer.
    pub(crate) fn delete(
        &self,
        deletion: &Deletion,
        session: u64,
        token: &str,
    ) -> Result<(), Refusal> {
        match self.client.delete_channel(deletion.channel, token) {
            // It can be gone after a first try without an answer.
            Ok(()) | Err(Error::NotFound) => {}
            Err(error) => return Err(self.refusal(error)),
        }
        let key = Key {
            id: deletion.channel,
            is_channel: true,
        };
        if let Err(error) = self.store.forget_channel(session, &deletion.slug, key) {
            eprintln!("ashlar: a deleted channel is still on the disk: {error}");
        }
        Ok(())
    }
}

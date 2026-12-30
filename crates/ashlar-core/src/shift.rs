//! An item gets another place in its channel.

use std::sync::Arc;

use crate::api::Error;
use crate::channel::Where;
use crate::connect::{Change, Made, Spot};
use crate::engine::{Engine, Shared};
use crate::model::Key;

/// The place comes from the items next to it, and not from a number: other
/// people and other apps can change the channel too. Thus a second try does
/// the same as the first one.
#[derive(Clone, Debug, PartialEq)]
pub struct Shift {
    /// See [`crate::Link::number`].
    pub number: u64,
    pub item: Key,
    pub channel: u64,
    pub slug: Arc<str>,
    pub to: Where,
    /// This takes back the shift with the same number.
    pub back: bool,
}

/// How a connection moves on the server.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Movement {
    Top,
    Bottom,
    /// The position after the move. The top has the highest one.
    To(u64),
}

impl Engine {
    /// Moves an item; [`crate::Event::Shifted`] has the answer.
    pub fn shift(&self, shift: Shift) {
        self.send(Change::Shift(shift));
    }
}

impl Shared {
    pub(crate) fn shift(&self, shift: &Shift, made: &Made, token: &str) -> Result<(), Error> {
        let spot = (shift.channel, made.real(shift.item).ok_or(Error::NotFound)?);
        let connection = match self.near(spot, &shift.slug, made) {
            Some(connection) => Some(connection),
            None => self.connection(spot, &shift.slug, token)?,
        };
        let connection = connection.ok_or(Error::NotFound)?;
        let to = match &shift.to {
            Where::Top => Movement::Top,
            Where::Bottom => Movement::Bottom,
            Where::Below { above, all } => {
                let now = self.client.position(connection, token)?;
                match self.position_of(above, shift, made, token)? {
                    // The item leaves its old place first, and the ones above
                    // that place go down.
                    Some(above) if above > now => Movement::To(above - 1),
                    Some(above) => Movement::To(above),
                    None if *all => Movement::Top,
                    None => return Err(Error::Other("its neighbors are not there now".into())),
                }
            }
        };
        self.client.shift(connection, to, token)
    }

    /// The connection of an item, without a request.
    fn near(&self, spot: Spot, slug: &str, made: &Made) -> Option<u64> {
        let known = made.connections.get(&spot).copied();
        known.or_else(|| self.store.connection(slug, spot.1).ok().flatten())
    }

    /// The position of the first of these items that is in the channel.
    fn position_of(
        &self,
        items: &[Key],
        shift: &Shift,
        made: &Made,
        token: &str,
    ) -> Result<Option<u64>, Error> {
        let mut asked = false;
        for item in items.iter().filter_map(|item| made.real(*item)) {
            let spot = (shift.channel, item);
            let connection = match self.near(spot, &shift.slug, made) {
                // The search on the server needs many requests.
                None if !std::mem::replace(&mut asked, true) => {
                    self.connection(spot, &shift.slug, token)?
                }
                near => near,
            };
            let Some(connection) = connection else {
                continue;
            };
            match self.client.position(connection, token) {
                Ok(position) => return Ok(Some(position)),
                Err(Error::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }
}

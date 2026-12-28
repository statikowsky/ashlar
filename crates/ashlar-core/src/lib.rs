//! Ashlar without a UI: the Are.na API, the local cache, the image pipeline
//! and the grid math. Nothing here blocks the UI thread: the [`Engine`] runs
//! its own threads and reports through one event sink.

pub mod api;
pub mod channel;
pub mod engine;
pub mod grid;
pub mod links;
pub mod model;
pub mod originals;
pub mod queue;
pub mod store;
pub mod sync;
pub mod thumbs;

pub use channel::ChannelState;
pub use engine::{Config, Engine, Event};
pub use model::{Account, ChannelInfo, Item, Kind, Thumb, Visibility};
pub use originals::Originals;
pub use sync::{Missing, Part, SyncState};
pub use thumbs::{Pixels, ThumbJob, ThumbKey};

/// The number of items in one API page. 50 items are about 27 KB with gzip.
pub const PER_PAGE: usize = 50;

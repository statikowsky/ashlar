//! Ashlar without a UI: the Are.na API, the local cache, the image pipeline
//! and the grid math. Nothing here blocks the UI thread: the [`Engine`] runs
//! its own threads and reports through one event sink.

pub mod add;
pub mod also;
pub mod api;
pub mod block;
pub mod channel;
pub mod checkup;
pub mod color;
pub mod comments;
pub mod connect;
pub mod describe;
pub mod engine;
pub mod export;
pub mod film;
pub mod follow;
pub mod grid;
pub mod links;
pub mod model;
pub mod moving;
pub mod news;
pub mod order;
pub mod originals;
pub mod page;
pub mod queue;
pub mod revise;
pub mod rich;
pub mod search;
pub mod shift;
pub mod sight;
pub mod store;
pub mod sync;
pub mod thumbs;
pub mod traffic;
pub mod view;

pub use add::{Addition, Piece};
pub use also::Also;
pub use block::Block;
pub use channel::{ChannelState, Edit, Where};
pub use checkup::{Checkup, Report};
pub use color::Color;
pub use comments::{Comment, Remark};
pub use connect::{Link, Linking, Refusal, Removal, Target};
pub use describe::{Describer, Model, ModelFile, Step};
pub use engine::{Config, Engine, Event};
pub use film::Film;
pub use model::{Account, ChannelInfo, Item, Key, Kind, Thumb, Visibility};
pub use moving::Next;
pub use news::News;
pub use order::{BlockOrder, ChannelOrder, ConnectionOrder};
pub use originals::{Media, Original, Originals};
pub use revise::{Deletion, Fields, NewChannel, Revision, Texts};
pub use search::{Groups, Place, Query, Results, Shape, Type};
pub use shift::Shift;
pub use sight::{Eyes, Progress, Sight, Sights};
pub use store::WindowPlace;
pub use sync::{Missing, Part, SyncState};
pub use thumbs::{Pixels, ThumbJob, ThumbKey};
pub use traffic::{Call, Limit, Limits, Outcome, Problem};
pub use view::{BlockJob, FileState, PictureJob};

/// The number of items in one API page. 50 items are about 27 KB with gzip.
pub const PER_PAGE: usize = 50;

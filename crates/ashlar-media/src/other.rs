use crate::{Play, Source, Status};

/// There are no frames on this system.
#[derive(Clone, Debug)]
pub enum Frame {}

pub enum Player {}

impl Player {
    pub fn open(_: &Source) -> Result<Self, String> {
        Err("Ashlar cannot play files on this system".into())
    }
}

impl Play for Player {
    fn status(&self) -> Status {
        match *self {}
    }
    fn new_frame(&mut self) -> Option<Frame> {
        match *self {}
    }
    fn play(&mut self) {
        match *self {}
    }
    fn pause(&mut self) {
        match *self {}
    }
    fn seek(&mut self, _: f64) {
        match *self {}
    }
    fn set_muted(&mut self, _: bool) {
        match *self {}
    }
}

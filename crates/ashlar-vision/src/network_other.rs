use std::path::Path;

use crate::Numbers;

/// This system cannot run a network yet.
pub enum Network {}

pub fn runs_networks() -> bool {
    false
}

impl Network {
    pub fn open(_: &Path) -> Result<Self, String> {
        Err("this system cannot run a network yet".into())
    }

    pub fn run(&self, _: &[usize], _: Numbers) -> Result<Vec<f32>, String> {
        match *self {}
    }
}

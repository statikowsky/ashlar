//! The system looks at images for the search. macOS can do it; Windows cannot
//! do it yet.

use ashlar_core::Eyes;

struct System;

impl Eyes for System {
    fn begin(&self) {
        ashlar_vision::go_slowly();
    }

    fn version(&self) -> u32 {
        ashlar_vision::version()
    }

    fn print(&self, file: &[u8]) -> Result<Vec<f32>, String> {
        ashlar_vision::print(file)
    }

    fn words(&self, file: &[u8]) -> Result<String, String> {
        ashlar_vision::words(file)
    }
}

pub fn of_system() -> Option<Box<dyn Eyes>> {
    ashlar_vision::WORKS.then(|| Box::new(System) as _)
}

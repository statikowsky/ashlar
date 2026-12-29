//! The AI model for the search with a description: TIPSv2-B/14 of Google, with
//! the Apache License 2.0. Its numbers have 8 bits, and Core ML of macOS runs
//! it. `model/make.py` made the files.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use ashlar_core::describe::{SIDE, WORDS};
use ashlar_core::{Describer, ModelFile};
use ashlar_vision::{Network, Numbers, runs_networks};

/// Another model, or other files, need another version.
const VERSION: u32 = 1;

const FILES: &[ModelFile] = &[
    ModelFile {
        path: "words.txt",
        bytes: 235_772,
        sha256: "244a2402413123cdd7c5975f8dd9fa3a0bb8c59f011590e52507f935b16d8f0d",
    },
    ModelFile {
        path: "text.mlmodelc/coremldata.bin",
        bytes: 460,
        sha256: "8fd9716c6e0071e9fdfad857e76d9913e13f1ac9714d267267cd3c6ce3f877dd",
    },
    ModelFile {
        path: "text.mlmodelc/model.mil",
        bytes: 145_270,
        sha256: "4d86bc3c08591cf9ca2972dc4cde7f458927b874f8c33e119c3d201e519e30b2",
    },
    ModelFile {
        path: "text.mlmodelc/weights/weight.bin",
        bytes: 110_083_456,
        sha256: "d88df6f5cbd464e5fcde8a4599d7287065221ba72318bd5463ec1774a478cab9",
    },
    ModelFile {
        path: "image.mlmodelc/coremldata.bin",
        bytes: 465,
        sha256: "39be0167f205d3bd2b9115644a1390572fe06724d53a2a42ffb9e1b37dffc1d1",
    },
    ModelFile {
        path: "image.mlmodelc/model.mil",
        bytes: 146_122,
        sha256: "dfc9aa3de4b3da893073f712081dfe26c899dbee0b3a900a616eda18e6a9d3f0",
    },
    ModelFile {
        path: "image.mlmodelc/weights/weight.bin",
        bytes: 86_606_528,
        sha256: "0a2a228c93a79357920e3680715b3555cb000fc768a04ed0267a3502b6b24eef",
    },
];

/// The two networks of the model. Each one is in the memory only while
/// something uses it.
#[derive(Default)]
struct Tips {
    images: Mutex<Option<Network>>,
    texts: Mutex<Option<Network>>,
}

fn run(
    network: &Mutex<Option<Network>>,
    folder: &Path,
    sides: &[usize],
    numbers: Numbers,
) -> Result<Vec<f32>, String> {
    let mut network = network.lock().unwrap_or_else(PoisonError::into_inner);
    let network = match &mut *network {
        Some(network) => network,
        empty => empty.insert(Network::open(folder)?),
    };
    network.run(sides, numbers)
}

fn forget(network: &Mutex<Option<Network>>) {
    *network.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

impl Describer for Tips {
    fn version(&self) -> u32 {
        VERSION
    }

    fn files(&self) -> &'static [ModelFile] {
        FILES
    }

    fn image(&self, folder: &Path, pixels: &[u8]) -> Result<Vec<f32>, String> {
        // First all the red, then all the green, then all the blue.
        let pixels = pixels.as_chunks::<3>().0;
        let color = |color: usize| pixels.iter().map(move |p| f32::from(p[color]) / 255.0);
        let numbers: Vec<f32> = (0..3).flat_map(color).collect();
        let sides = [1, 3, SIDE as usize, SIDE as usize];
        let folder = folder.join("image.mlmodelc");
        run(&self.images, &folder, &sides, Numbers::Real(&numbers))
    }

    fn text(&self, folder: &Path, words: &[i32; WORDS]) -> Result<Vec<f32>, String> {
        let folder = folder.join("text.mlmodelc");
        run(&self.texts, &folder, &[1, WORDS], Numbers::Whole(words))
    }

    fn forget_images(&self) {
        forget(&self.images);
    }

    fn forget_texts(&self) {
        forget(&self.texts);
    }
}

pub fn of_system() -> Option<Box<dyn Describer>> {
    runs_networks().then(|| Box::new(Tips::default()) as _)
}

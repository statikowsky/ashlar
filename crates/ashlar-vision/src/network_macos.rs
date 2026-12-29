use std::path::Path;
use std::ptr::copy_nonoverlapping;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, available};
use objc2_core_ml::{
    MLComputeUnits, MLDictionaryFeatureProvider, MLFeatureProvider as _, MLFeatureValue, MLModel,
    MLModelConfiguration, MLMultiArray, MLMultiArrayDataType,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString, NSURL};

use crate::Numbers;

/// One network of a model, in the memory. It has one input and one output.
pub struct Network(Retained<MLModel>);

// SAFETY: Core ML permits a model on any thread, but only on one at a time.
// The type is not `Sync`, so two threads cannot use it together.
unsafe impl Send for Network {}

/// Core ML knows the small numbers of our networks since macOS 13.
pub fn runs_networks() -> bool {
    available!(macos = 13.0)
}

impl Network {
    /// Reads a compiled network, which is a folder.
    pub fn open(folder: &Path) -> Result<Self, String> {
        if !runs_networks() {
            return Err("this version of macOS is too old".into());
        }
        autoreleasepool(|_| {
            let url = NSURL::from_directory_path(folder).ok_or("not a path")?;
            // SAFETY: a new configuration has no other conditions.
            let model = unsafe {
                let settings = MLModelConfiguration::new();
                // The graphics chip belongs to the scroll. The neural chip is
                // not much faster, and it prepares a network for 35 s.
                settings.setComputeUnits(MLComputeUnits::CPUOnly);
                MLModel::modelWithContentsOfURL_configuration_error(&url, &settings)
            };
            model.map(Self).map_err(text)
        })
    }

    /// Runs the network. The shape of the input has a side for each of
    /// `sides`.
    pub fn run(&self, sides: &[usize], numbers: Numbers) -> Result<Vec<f32>, String> {
        autoreleasepool(|_| {
            let input = array(sides, numbers)?;
            // SAFETY: the array has the type that the value wants, and the
            // dictionary has only values with the correct type.
            let output = unsafe {
                let value = MLFeatureValue::featureValueWithMultiArray(&input);
                let value: &AnyObject = &value;
                let inputs = NSDictionary::from_slices(&[&*NSString::from_str("input")], &[value]);
                let inputs = MLDictionaryFeatureProvider::initWithDictionary_error(
                    MLDictionaryFeatureProvider::alloc(),
                    &inputs,
                );
                let inputs = inputs.map_err(text)?;
                let outputs = self
                    .0
                    .predictionFromFeatures_error(ProtocolObject::from_ref(&*inputs));
                let output = outputs
                    .map_err(text)?
                    .featureValueForName(&NSString::from_str("output"));
                output.and_then(|output| output.multiArrayValue())
            };
            read(&*output.ok_or("no result")?)
        })
    }
}

fn text(error: Retained<NSError>) -> String {
    error.localizedDescription().to_string()
}

#[expect(deprecated, reason = "the new way needs a block for each access")]
fn array(sides: &[usize], numbers: Numbers) -> Result<Retained<MLMultiArray>, String> {
    let (kind, count) = match numbers {
        Numbers::Real(numbers) => (MLMultiArrayDataType::Float32, numbers.len()),
        Numbers::Whole(numbers) => (MLMultiArrayDataType::Int32, numbers.len()),
    };
    if sides.iter().product::<usize>() != count {
        return Err("the shape does not fit to the numbers".into());
    }
    let shape: Vec<_> = sides
        .iter()
        .map(|side| NSNumber::new_usize(*side))
        .collect();
    let shape = NSArray::from_retained_slice(&shape);
    // SAFETY: the shape has only positive numbers.
    let array =
        unsafe { MLMultiArray::initWithShape_dataType_error(MLMultiArray::alloc(), &shape, kind) };
    let array = array.map_err(text)?;
    // SAFETY: a new array has its numbers without spaces between them, and it
    // has the same count and the same type as `numbers`.
    unsafe {
        let to = array.dataPointer();
        match numbers {
            Numbers::Real(from) => copy_nonoverlapping(from.as_ptr(), to.cast().as_ptr(), count),
            Numbers::Whole(from) => copy_nonoverlapping(from.as_ptr(), to.cast().as_ptr(), count),
        }
    }
    Ok(array)
}

#[expect(deprecated, reason = "the new way needs a block for each access")]
fn read(array: &MLMultiArray) -> Result<Vec<f32>, String> {
    // SAFETY: nothing changes the array now.
    let (kind, count, steps, from) = unsafe {
        let steps = array.strides().lastObject();
        (array.dataType(), array.count(), steps, array.dataPointer())
    };
    let near = steps.is_some_and(|step| step.as_usize() == 1);
    if kind != MLMultiArrayDataType::Float32 || !near {
        return Err("a result with an unknown form".into());
    }
    let mut numbers = vec![0.0; count.max(0) as usize];
    // SAFETY: the output is one line of numbers of this type.
    unsafe { copy_nonoverlapping(from.cast().as_ptr(), numbers.as_mut_ptr(), numbers.len()) };
    Ok(numbers)
}

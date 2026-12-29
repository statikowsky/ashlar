use objc2::rc::{Retained, autoreleasepool};
use objc2::{AnyThread, ClassType, available};
use objc2_foundation::{NSArray, NSData, NSDictionary};
use objc2_vision::{
    VNElementType, VNGenerateImageFeaturePrintRequest, VNImageRequestHandler,
    VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
};

unsafe extern "C" {
    fn pthread_set_qos_class_self_np(class: u32, priority: i32) -> i32;
}

const QOS_CLASS_UTILITY: u32 = 0x11;

/// Tells the system that the user does not wait for this thread.
pub fn go_slowly() {
    // SAFETY: this changes only the thread that calls it.
    unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) };
}

/// Changes when macOS makes other numbers in [`print`].
pub fn version() -> u32 {
    // SAFETY: a new request has no other conditions.
    unsafe { VNGenerateImageFeaturePrintRequest::new().revision() as u32 }
}

/// The numbers that describe what a picture shows. Two pictures that look
/// alike have almost the same numbers. Another version of macOS can give
/// another number of them.
pub fn print(file: &[u8]) -> Result<Vec<f32>, String> {
    autoreleasepool(|_| {
        // SAFETY: a new request has no other conditions.
        let request = unsafe { VNGenerateImageFeaturePrintRequest::new() };
        perform(file, request.as_super().as_super())?;
        // SAFETY: the request is complete, so nothing changes its results.
        let results = unsafe { request.results() };
        let print = results.and_then(|results| results.firstObject());
        let print = print.ok_or("no result")?;
        // SAFETY: the same.
        let (kind, count, data) =
            unsafe { (print.elementType(), print.elementCount(), print.data()) };
        let numbers = data.to_vec();
        if kind != VNElementType::Float || numbers.len() != count * 4 {
            return Err("a result with an unknown form".into());
        }
        let numbers = numbers.as_chunks::<4>().0.iter();
        Ok(numbers.map(|bytes| f32::from_ne_bytes(*bytes)).collect())
    })
}

/// The words in a picture, with a line for each line.
pub fn words(file: &[u8]) -> Result<String, String> {
    autoreleasepool(|_| {
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        if available!(macos = 13.0) {
            request.setAutomaticallyDetectsLanguage(true);
        }
        perform(file, request.as_super().as_super())?;
        let lines = request.results().map(|lines| lines.to_vec());
        let lines = lines
            .unwrap_or_default()
            .into_iter()
            .filter_map(|line| line.topCandidates(1).firstObject());
        let lines: Vec<String> = lines.map(|line| line.string().to_string()).collect();
        Ok(lines.join("\n"))
    })
}

fn perform(file: &[u8], request: &VNRequest) -> Result<(), String> {
    let handler: Retained<_> = VNImageRequestHandler::initWithData_options(
        VNImageRequestHandler::alloc(),
        &NSData::with_bytes(file),
        &NSDictionary::new(),
    );
    handler
        .performRequests_error(&NSArray::from_slice(&[request]))
        .map_err(|error| error.localizedDescription().to_string())
}

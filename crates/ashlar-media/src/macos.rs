//! AVFoundation. Its player gives pixel buffers that stay on the GPU.

use std::cell::Cell;
use std::ptr;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_av_foundation::{
    AVMediaTypeVideo, AVPlayer, AVPlayerActionAtItemEnd, AVPlayerItem, AVPlayerItemStatus,
    AVPlayerItemVideoOutput, AVPlayerTimeControlStatus, AVVideoColorPrimaries_ITU_R_709_2,
    AVVideoColorPrimariesKey, AVVideoColorPropertiesKey, AVVideoComposition,
    AVVideoTransferFunction_ITU_R_709_2, AVVideoTransferFunctionKey,
    AVVideoYCbCrMatrix_ITU_R_601_4, AVVideoYCbCrMatrixKey,
};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_core_video::{
    CVPixelBuffer, kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

use crate::{Play, Source, Status};

/// A picture of the video, in the only format that GPUI draws.
pub type Frame = CFRetained<CVPixelBuffer>;

/// The player goes to one place at a time. When it is there, it goes to the
/// last place that the user asked for in the meantime.
#[derive(Default)]
struct Seek {
    runs: Cell<bool>,
    next: Cell<Option<f64>>,
    /// The place of the last seek, until the player is there.
    goal: Cell<Option<f64>>,
}

pub struct Player {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    output: Retained<AVPlayerItemVideoOutput>,
    seek: Rc<Seek>,
    /// The user wants it to play.
    plays: bool,
    /// The video stands up; see [`Player::turn`].
    turned: Cell<bool>,
}

impl Player {
    pub fn open(source: &Source) -> Result<Self, String> {
        let main = MainThreadMarker::new().ok_or("The player needs the main thread")?;
        let url = match source {
            Source::File(path) => {
                let path = path.to_str().ok_or("The name of the file is not text")?;
                NSURL::fileURLWithPath(&NSString::from_str(path))
            }
            Source::Web(url) | Source::Page(url) => NSURL::URLWithString(&NSString::from_str(url))
                .ok_or("The address is not correct")?,
        };
        // SAFETY: this is the main thread. The dictionary has the keys and
        // the types that the documentation of the output gives.
        unsafe {
            let item = AVPlayerItem::playerItemWithURL(&url, main);
            let settings = settings();
            let output = AVPlayerItemVideoOutput::initWithOutputSettings(
                AVPlayerItemVideoOutput::alloc(),
                Some(&settings),
            );
            item.addOutput(&output);
            let player = AVPlayer::playerWithPlayerItem(Some(&item), main);
            player.setActionAtItemEnd(AVPlayerActionAtItemEnd::Pause);
            Ok(Self {
                player,
                item,
                output,
                seek: Rc::default(),
                plays: false,
                turned: Cell::new(false),
            })
        }
    }

    fn time(&self) -> f64 {
        // SAFETY: the player lives, and this is the main thread, because
        // `AVPlayer` cannot leave it.
        let time = unsafe { self.player.currentTime().seconds() };
        let time = self
            .seek
            .next
            .get()
            .or(self.seek.goal.get())
            .unwrap_or(time);
        if time.is_finite() { time.max(0.0) } else { 0.0 }
    }

    fn length(&self) -> Option<f64> {
        // SAFETY: as in `time`.
        let length = unsafe { self.item.duration().seconds() };
        (length.is_finite() && length > 0.0).then_some(length)
    }

    fn has_ended(&self) -> bool {
        // SAFETY: as in `time`.
        let stands = unsafe { self.player.rate() } == 0.0;
        // The last frame starts a moment before the end.
        stands
            && self
                .length()
                .is_some_and(|length| self.time() >= length - 0.05)
    }

    /// A phone saves a video on its side, with a mark that says so. The frames
    /// of the output do not follow the mark, except with a composition.
    fn turn(&self) {
        if self.turned.replace(true) {
            return;
        }
        // SAFETY: as in `time`. The item is ready, so its tracks are loaded,
        // as the composition needs.
        #[allow(deprecated)]
        unsafe {
            let asset = self.item.asset();
            let Some(kind) = AVMediaTypeVideo else { return };
            let tracks = asset.tracksWithMediaType(kind);
            let Some(track) = tracks.firstObject() else {
                return;
            };
            let turn = track.preferredTransform();
            if (turn.a, turn.b, turn.c, turn.d) != (1.0, 0.0, 0.0, 1.0) {
                let composition = AVVideoComposition::videoCompositionWithPropertiesOfAsset(&asset);
                self.item.setVideoComposition(Some(&composition));
            }
        }
    }
}

/// GPUI draws only this pixel format, and it uses the BT.601 colors for it.
/// So the system converts the colors of an HD video, which are BT.709.
fn settings() -> Retained<NSDictionary<NSString, AnyObject>> {
    // SAFETY: these constants of the system live as long as the app, and a
    // `CFString` is an `NSString`.
    unsafe {
        let text = |text: &'static CFString| &*ptr::from_ref(text).cast::<NSString>();
        let colors = [
            (AVVideoColorPrimariesKey, AVVideoColorPrimaries_ITU_R_709_2),
            (
                AVVideoTransferFunctionKey,
                AVVideoTransferFunction_ITU_R_709_2,
            ),
            (AVVideoYCbCrMatrixKey, AVVideoYCbCrMatrix_ITU_R_601_4),
        ];
        let colors = colors.map(|(key, value)| Some((key?, value?)));
        let (keys, values): (Vec<_>, Vec<_>) = colors.into_iter().flatten().unzip();
        let colors: Retained<NSDictionary<NSString, NSString>> =
            NSDictionary::from_slices(&keys, &values);
        let format = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
        let metal = NSNumber::new_bool(true);
        let mut keys = vec![
            text(kCVPixelBufferPixelFormatTypeKey),
            text(kCVPixelBufferMetalCompatibilityKey),
        ];
        let mut values: Vec<&AnyObject> = vec![&format, &metal];
        if let Some(key) = AVVideoColorPropertiesKey {
            keys.push(key);
            values.push(&colors);
        }
        NSDictionary::from_slices(&keys, &values)
    }
}

/// Goes to `time`, and then to the place that the user asked for last.
fn go(player: &Retained<AVPlayer>, seek: &Rc<Seek>, time: f64) {
    seek.runs.set(true);
    seek.goal.set(Some(time));
    let done = {
        let (player, seek) = (player.clone(), seek.clone());
        RcBlock::new(move |_: Bool| {
            seek.runs.set(false);
            match seek.next.take() {
                Some(time) => go(&player, &seek, time),
                None => seek.goal.set(None),
            }
        })
    };
    // SAFETY: AVPlayer calls the block on the main thread, where `player` and
    // `seek` live.
    unsafe {
        player.seekToTime_toleranceBefore_toleranceAfter_completionHandler(
            CMTime::with_seconds(time, 600),
            kCMTimeZero,
            kCMTimeZero,
            &done,
        );
    }
}

impl Play for Player {
    fn status(&self) -> Status {
        // SAFETY: as in `time`.
        let (state, error, size, waits) = unsafe {
            (
                self.item.status(),
                self.item.error(),
                self.item.presentationSize(),
                self.player.timeControlStatus()
                    == AVPlayerTimeControlStatus::WaitingToPlayAtSpecifiedRate,
            )
        };
        let ready = state == AVPlayerItemStatus::ReadyToPlay;
        if ready {
            self.turn();
        }
        let failed = state == AVPlayerItemStatus::Failed;
        let ended = ready && self.has_ended();
        Status {
            size: (size.width >= 1.0 && size.height >= 1.0)
                .then_some((size.width as u32, size.height as u32)),
            length: self.length(),
            time: self.time(),
            plays: self.plays && !ended && !failed,
            waits: !failed && (!ready || waits || self.seek.runs.get()),
            ended,
            error: failed.then(|| {
                let text = error.map(|error| error.localizedDescription().to_string());
                text.unwrap_or_else(|| "macOS cannot play this file".into())
            }),
        }
    }

    fn new_frame(&mut self) -> Option<Frame> {
        // SAFETY: as in `time`. The output accepts a null pointer.
        unsafe {
            let time = self.output.itemTimeForHostTime(CACurrentMediaTime());
            if !self.output.hasNewPixelBufferForItemTime(time) {
                return None;
            }
            let frame = self
                .output
                .copyPixelBufferForItemTime_itemTimeForDisplay(time, ptr::null_mut())?;
            Some(frame.into())
        }
    }

    fn play(&mut self) {
        if self.has_ended() {
            self.seek(0.0);
        }
        self.plays = true;
        // SAFETY: as in `time`.
        unsafe { self.player.play() };
    }

    fn pause(&mut self) {
        self.plays = false;
        // SAFETY: as in `time`.
        unsafe { self.player.pause() };
    }

    fn seek(&mut self, time: f64) {
        let time = time.clamp(0.0, self.length().unwrap_or(f64::MAX));
        if self.seek.runs.get() {
            self.seek.next.set(Some(time));
        } else {
            go(&self.player, &self.seek, time);
        }
    }

    fn set_muted(&mut self, muted: bool) {
        // SAFETY: as in `time`.
        unsafe { self.player.setMuted(muted) };
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // Something of the system can keep the player for a moment.
        // SAFETY: as in `time`.
        unsafe {
            self.player.pause();
            self.player.replaceCurrentItemWithPlayerItem(None);
        }
    }
}

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    safe fn CACurrentMediaTime() -> f64;
}

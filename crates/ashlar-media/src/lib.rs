//! Plays a video or a sound file with the player of the system: AVFoundation
//! on macOS, and Media Foundation on Windows. On macOS, the web view of the
//! system plays what AVFoundation does not know: WebM files, and the players
//! of YouTube and Vimeo. This crate does not know GPUI, so a Mac can check its
//! Windows code:
//! `cargo clippy -p ashlar-media --target x86_64-pc-windows-msvc`.
//!
//! Nothing here calls the app back. While something happens, the app asks for
//! the [`Status`] and the newest [`Frame`] each time it can draw.

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::NonNull;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;
#[cfg(not(any(target_os = "macos", windows)))]
#[path = "other.rs"]
mod system;

#[cfg(target_os = "macos")]
mod web;

pub use system::Frame;

/// True if this system can show a [`Source::Page`].
pub const PAGES: bool = cfg!(target_os = "macos");

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    File(PathBuf),
    /// A web address. The player loads only the parts that it needs.
    Web(String),
    /// The address of a web page with a player that has its own controls.
    Page(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The size of the video on the screen. A sound file has none.
    pub size: Option<(u32, u32)>,
    /// In seconds, when the player knows it.
    pub length: Option<f64>,
    /// In seconds from the start.
    pub time: f64,
    /// The user wants it to play. It can still wait for data.
    pub plays: bool,
    /// It loads, or it waits for data.
    pub waits: bool,
    pub ended: bool,
    /// The system cannot play the file.
    pub error: Option<String>,
}

/// What the app needs of a player. The UI tests have their own one.
pub trait Play {
    fn status(&self) -> Status;
    /// The frame for this moment, if it is not the last one that this gave.
    fn new_frame(&mut self) -> Option<Frame>;
    /// Plays from here, or from the start after the end.
    fn play(&mut self);
    fn pause(&mut self);
    /// Goes to a time in seconds. Many calls one after the other are cheap.
    fn seek(&mut self, time: f64);
    fn set_muted(&mut self, muted: bool);
    /// The view of the system that shows the video, in place of frames: an
    /// `NSView` that is in no window yet. It lives as long as this player.
    fn view(&self) -> Option<NonNull<c_void>> {
        None
    }
}

/// Opens a file or a page. It does not play yet. Call it on the main thread.
pub fn open(source: &Source) -> Result<Box<dyn Play>, String> {
    #[cfg(target_os = "macos")]
    if web::plays(source) {
        return Ok(Box::new(web::Player::open(source)?));
    }
    Ok(Box::new(system::Player::open(source)?))
}

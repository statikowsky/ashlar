//! What gpui does not give: a setting of the system, and its memory.

/// The memory of old images is free, but macOS keeps it for the app: after a
/// long scroll that is 150 MB and more. This gives it back. It needs some
/// milliseconds, so do not call it on the UI thread.
#[cfg(target_os = "macos")]
pub fn give_memory_back() {
    use std::ffi::c_void;
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
    }
    // SAFETY: this has no conditions. No zone and no goal are "all of it",
    // and only memory that nobody uses goes back.
    unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
}

/// Windows takes the memory of large images back at once.
#[cfg(not(target_os = "macos"))]
pub fn give_memory_back() {}

/// True when the user asked the system for less movement on the screen.
#[cfg(target_os = "macos")]
pub fn reduces_motion() -> bool {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    // SAFETY: NSWorkspace is in AppKit, which gpui loads. The two selectors
    // take no arguments, and the shared workspace lives as long as the app.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if workspace.is_null() {
            return false;
        }
        let reduces: Bool = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
        reduces.as_bool()
    }
}

#[cfg(windows)]
pub fn reduces_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut animates: i32 = 1;
    // SAFETY: this action writes one BOOL to the pointer.
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animates).cast(), 0)
    };
    ok != 0 && animates == 0
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn reduces_motion() -> bool {
    false
}

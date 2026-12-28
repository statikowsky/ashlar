//! The ghost window of a measurement: fully transparent, click-through, above
//! the other windows, and never activated. macOS reports it as visible, so
//! gpui draws each frame, while the user keeps the focus, the mouse and the
//! screen. (From BisBIM.)

use gpui::Window;

/// Makes `window` a ghost window. On platforms other than macOS nothing is
/// done: Windows keeps compositing covered windows.
#[cfg(target_os = "macos")]
pub fn make_ghost(window: &Window) -> Result<(), String> {
    use objc2::msg_send;
    use objc2::runtime::{AnyObject, Bool};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    /// `NSPopUpMenuWindowLevel`: above the normal and the floating windows.
    const LEVEL: isize = 101;
    /// `NSWindowCollectionBehaviorCanJoinAllSpaces |
    /// NSWindowCollectionBehaviorFullScreenAuxiliary |
    /// NSWindowCollectionBehaviorIgnoresCycle`: on every Space, also next
    /// to a full-screen app, and not in the window cycle.
    const COLLECTION_BEHAVIOR: usize = (1 << 0) | (1 << 8) | (1 << 6);

    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err("the window is not an AppKit window".into());
    };
    let view = appkit.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: the handle holds the window's live NSView, and this runs on
    // the main thread, where gpui uses it. The selectors are plain NSWindow
    // setters with the argument types given here.
    unsafe {
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return Err("the view has no window".into());
        }
        let () = msg_send![ns_window, setLevel: LEVEL];
        let () = msg_send![ns_window, setAlphaValue: 0.0f64];
        let () = msg_send![ns_window, setIgnoresMouseEvents: Bool::YES];
        let () = msg_send![ns_window, setHasShadow: Bool::NO];
        let () = msg_send![ns_window, setCollectionBehavior: COLLECTION_BEHAVIOR];
        let () = msg_send![ns_window, orderFrontRegardless];
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn make_ghost(_: &Window) -> Result<(), String> {
    Ok(())
}

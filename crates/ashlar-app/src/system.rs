//! What gpui does not give: a setting of the system, its memory, and its
//! window with the version of an app.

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

/// macOS puts a line for the full screen into the menu "View" when it finds
/// none with its own action. Ashlar has its own line, so this stops that. Call
/// it before the app starts.
#[cfg(target_os = "macos")]
pub fn keep_menus() {
    use objc2::rc::autoreleasepool;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    // SAFETY: these are plain calls of Foundation with the types given here.
    // The registered values are only in memory, and only for this app.
    autoreleasepool(|_| unsafe {
        let name: *mut AnyObject = msg_send![
            class!(NSString),
            stringWithUTF8String: c"NSFullScreenMenuItemEverywhere".as_ptr()
        ];
        let off: *mut AnyObject = msg_send![class!(NSNumber), numberWithBool: Bool::NO];
        let values: *mut AnyObject =
            msg_send![class!(NSDictionary), dictionaryWithObject: off, forKey: name];
        let defaults: *mut AnyObject = msg_send![class!(NSUserDefaults), standardUserDefaults];
        let () = msg_send![defaults, registerDefaults: values];
    });
}

#[cfg(not(target_os = "macos"))]
pub fn keep_menus() {}

/// The window that each app on a Mac has for its version. The name and the
/// icon come from the app.
#[cfg(target_os = "macos")]
pub fn show_about() {
    use std::ffi::CString;

    use objc2::rc::autoreleasepool;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    use crate::version;

    let texts = [
        ("ApplicationName", "Ashlar".to_owned()),
        ("ApplicationVersion", version::NUMBER.to_owned()),
        ("Version", version::details()),
    ];
    // SAFETY: gpui made the shared application, and this runs on its thread.
    // Each text lives until the end of the call that reads it, and the three
    // names are what the panel accepts, all with a string.
    autoreleasepool(|_| unsafe {
        let options: *mut AnyObject = msg_send![class!(NSMutableDictionary), dictionary];
        let string = |text: &str| -> *mut AnyObject {
            let text = CString::new(text).unwrap_or_default();
            msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()]
        };
        for (name, text) in &texts {
            let () = msg_send![options, setObject: string(text), forKey: string(name)];
        }
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let () = msg_send![app, orderFrontStandardAboutPanelWithOptions: options];
    });
}

/// The settings show the version on all systems.
#[cfg(not(target_os = "macos"))]
pub fn show_about() {}

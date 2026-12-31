//! New versions of Ashlar, with Sparkle <https://sparkle-project.org>. It
//! looks, asks the user, checks our signature and puts the new app in place.
//! `bundle.sh` puts it into the app, with the address of the list and our
//! public key. A build of `cargo` alone has none of this, and shows nothing.

/// What the settings show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Updates {
    /// Ashlar looks by itself.
    pub looks: bool,
    /// The Unix time of the last look.
    pub last: Option<u64>,
}

pub use system::{are_here, look, restart, start, state, toggle};

#[cfg(target_os = "macos")]
mod system {
    use std::cell::{Cell, OnceCell};
    use std::ffi::{CStr, CString};
    use std::path::PathBuf;
    use std::ptr;

    use async_channel::{Receiver, Sender};
    use block2::{Block, RcBlock};
    use objc2::rc::{Allocated, Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
    use objc2::{AnyThread, DefinedClass, class, define_class, msg_send, sel};

    use super::Updates;

    /// All of it is only for the main thread, and stays until the app ends.
    struct Sparkle {
        updater: Retained<AnyObject>,
        /// The updater does not keep it.
        _delegate: Retained<Delegate>,
    }

    thread_local! {
        static SPARKLE: OnceCell<Sparkle> = const { OnceCell::new() };
        /// Ends this app and starts the new one.
        static RESTART: Cell<Option<RcBlock<dyn Fn()>>> = const { Cell::new(None) };
    }

    define_class!(
        // SAFETY: NSObject has no rules for its subclasses, and Delegate has no
        // Drop. The type of the method is the one in SPUUpdaterDelegate.h.
        #[unsafe(super(NSObject))]
        #[name = "AshlarUpdates"]
        #[ivars = Sender<()>]
        struct Delegate;

        impl Delegate {
            /// The user wants the new version now. It waits for our `restart`.
            #[unsafe(method(updater:shouldPostponeRelaunchForUpdate:untilInvokingBlock:))]
            fn postpone(&self, _: &AnyObject, _: &AnyObject, go: &Block<dyn Fn()>) -> bool {
                RESTART.set(Some(go.copy()));
                self.ivars().try_send(()).is_ok()
            }
        }
    );

    fn framework() -> Option<PathBuf> {
        let program = std::env::current_exe().ok()?;
        let path = program.parent()?.parent()?;
        let path = path.join("Frameworks/Sparkle.framework");
        path.exists().then_some(path)
    }

    /// True when this app can get new versions.
    pub fn are_here() -> bool {
        framework().is_some()
    }

    /// Reads Sparkle and lets it look when a day is over. The first time, it
    /// asks the user. After each message, call [`restart`] when Ashlar can end.
    pub fn start() -> Option<Receiver<()>> {
        let path = CString::new(framework()?.to_str()?).ok()?;
        let (sender, restarts) = async_channel::unbounded();
        // SAFETY: this runs on the main thread, as Sparkle wants it. The types
        // are those of its headers, and all objects live during their calls.
        let sparkle = autoreleasepool(|_| unsafe {
            let path: *mut AnyObject =
                msg_send![class!(NSString), stringWithUTF8String: path.as_ptr()];
            let framework: *mut AnyObject = msg_send![class!(NSBundle), bundleWithPath: path];
            let is_loaded: Bool = msg_send![framework, load];
            if !is_loaded.as_bool() {
                return Err("the framework does not start".to_owned());
            }
            let missing = || "a part of it is missing".to_owned();
            let driver = AnyClass::get(c"SPUStandardUserDriver").ok_or_else(missing)?;
            let updater = AnyClass::get(c"SPUUpdater").ok_or_else(missing)?;

            let app: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
            let driver: Allocated<AnyObject> = msg_send![driver, alloc];
            let driver: Retained<AnyObject> =
                msg_send![driver, initWithHostBundle: app, delegate: ptr::null::<AnyObject>()];
            let delegate = Delegate::alloc().set_ivars(sender);
            let delegate: Retained<Delegate> = msg_send![super(delegate), init];
            let updater: Allocated<AnyObject> = msg_send![updater, alloc];
            let updater: Retained<AnyObject> = msg_send![
                updater,
                initWithHostBundle: app,
                applicationBundle: app,
                userDriver: &*driver,
                delegate: &*delegate
            ];
            // Without this, each request says which version and which language
            // the user has.
            let string = |text: &CStr| -> *mut AnyObject {
                msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()]
            };
            let () = msg_send![&updater, setUserAgentString: string(c"Ashlar")];
            let headers: *mut AnyObject = msg_send![
                class!(NSDictionary),
                dictionaryWithObject: string(c"en"),
                forKey: string(c"Accept-Language")
            ];
            let () = msg_send![&updater, setHttpHeaders: headers];
            let mut error: *mut AnyObject = ptr::null_mut();
            let is_started: Bool = msg_send![&updater, startUpdater: &mut error];
            if !is_started.as_bool() {
                return Err("its settings are not correct".to_owned());
            }
            Ok(Sparkle {
                updater,
                _delegate: delegate,
            })
        });
        match sparkle {
            Ok(sparkle) => SPARKLE.with(|it| it.set(sparkle).ok()).map(|()| restarts),
            Err(error) => {
                eprintln!("ashlar: no updates: {error}");
                None
            }
        }
    }

    /// Nothing before the start, and on another thread.
    fn with<T>(run: impl FnOnce(&AnyObject) -> T) -> Option<T> {
        SPARKLE.with(|it| it.get().map(|sparkle| run(&sparkle.updater)))
    }

    pub fn state() -> Option<Updates> {
        // SAFETY: the types are those of SPUUpdater.h and of NSDate.
        with(|updater| {
            autoreleasepool(|_| unsafe {
                let looks: Bool = msg_send![updater, automaticallyChecksForUpdates];
                let date: *mut AnyObject = msg_send![updater, lastUpdateCheckDate];
                let last = (!date.is_null()).then(|| {
                    let seconds: f64 = msg_send![date, timeIntervalSince1970];
                    seconds as u64
                });
                Updates {
                    looks: looks.as_bool(),
                    last,
                }
            })
        })
    }

    /// Turns the daily look on or off.
    pub fn toggle() {
        let Some(Updates { looks, .. }) = state() else {
            return;
        };
        // SAFETY: the type is that of SPUUpdater.h.
        with(|updater| unsafe {
            let () = msg_send![updater, setAutomaticallyChecksForUpdates: Bool::new(!looks)];
        });
    }

    /// Looks now, and shows the result in a window of Sparkle. This only puts
    /// the call into the run loop: a window can wait for its answer, and gpui
    /// must not wait with it.
    pub fn look() {
        // SAFETY: the method takes no arguments and gives nothing back.
        with(|updater| unsafe {
            let () = msg_send![
                updater,
                performSelectorOnMainThread: sel!(checkForUpdates),
                withObject: ptr::null::<AnyObject>(),
                waitUntilDone: Bool::NO
            ];
        });
    }

    /// Ends Ashlar and starts the new version. Do not call it in an update of
    /// gpui: the end of the app needs its state too.
    pub fn restart() {
        if let Some(go) = RESTART.take() {
            go.call(());
        }
    }

    #[cfg(test)]
    mod tests {
        use std::rc::Rc;

        use super::*;

        #[test]
        fn a_new_version_waits_until_ashlar_can_end() {
            let (sender, restarts) = async_channel::unbounded();
            let ends = Rc::new(Cell::new(0));
            let count = ends.clone();
            let go: RcBlock<dyn Fn()> = RcBlock::new(move || count.set(count.get() + 1));
            // SAFETY: the types are the same as those of the method above.
            let waits: bool = unsafe {
                let delegate = Delegate::alloc().set_ivars(sender);
                let delegate: Retained<Delegate> = msg_send![super(delegate), init];
                let item: Retained<NSObject> = msg_send![class!(NSObject), new];
                msg_send![
                    &delegate,
                    updater: &*item,
                    shouldPostponeRelaunchForUpdate: &*item,
                    untilInvokingBlock: &*go
                ]
            };
            assert!(waits);
            assert!(restarts.try_recv().is_ok());
            assert_eq!(ends.get(), 0);
            restart();
            restart();
            assert_eq!(ends.get(), 1);
        }

        #[test]
        fn a_build_of_cargo_has_no_updates() {
            assert!(!are_here());
            assert!(start().is_none());
            assert_eq!(state(), None);
            toggle();
            look();
        }
    }
}

/// Sparkle is only for macOS.
#[cfg(not(target_os = "macos"))]
mod system {
    use super::Updates;

    pub fn are_here() -> bool {
        false
    }

    pub fn start() -> Option<async_channel::Receiver<()>> {
        None
    }

    pub fn state() -> Option<Updates> {
        None
    }

    pub fn toggle() {}

    pub fn look() {}

    pub fn restart() {}
}

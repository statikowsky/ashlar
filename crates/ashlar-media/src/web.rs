//! The web view of macOS as a player. It shows one video and nothing else:
//! it keeps no cookies, and a link opens in the browser.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSColor, NSView, NSWorkspace};
use objc2_foundation::{
    NSError, NSMutableURLRequest, NSNumber, NSObjectNSKeyValueCoding, NSPoint, NSRect, NSSize,
    NSString, NSURL, ns_string,
};
use objc2_web_kit::{
    WKAudiovisualMediaTypes, WKContentWorld, WKNavigation, WKNavigationAction,
    WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationType, WKScriptMessage,
    WKScriptMessageHandler, WKUIDelegate, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
    WKWindowFeatures,
};

use crate::{Frame, Play, Source, Status};

const SCRIPT: &str = include_str!("web.js");
/// YouTube plays only for a page that says where it is. An app has no address,
/// and `.invalid` can never be the address of somebody.
const REFERER: &str = "https://app.invalid/";
/// The web view is Safari without its window, but it does not say so. Vimeo then
/// gives some videos in a format that does not start.
const NAME: &str = "Version/18.6 Safari/605.1.15";
/// The first bytes of a WebM file.
const WEBM: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];

/// True for a file that AVFoundation cannot play and WebKit can.
pub fn plays(source: &Source) -> bool {
    match source {
        Source::Page(_) => true,
        Source::Web(url) => {
            let path = url.split(['?', '#']).next().unwrap_or(url);
            path.to_ascii_lowercase().ends_with(".webm")
        }
        Source::File(path) => {
            let mut start = [0; 4];
            let read = File::open(path).and_then(|mut file| file.read_exact(&mut start));
            read.is_ok() && start == WEBM
        }
    }
}

struct State {
    status: RefCell<Status>,
    muted: Cell<bool>,
    /// The page has its own controls.
    is_page: bool,
    /// The page is there; from now on it stays.
    is_there: Cell<bool>,
    /// The script runs, and the video has its first data.
    talks: Cell<bool>,
}

impl State {
    fn fail(&self, error: &NSError) {
        // The page can fail after the video started, for example at a stop.
        if !self.talks.get() {
            self.status.borrow_mut().error = Some(error.localizedDescription().to_string());
        }
    }
}

/// The news of the script: see `web.js`.
fn read(news: &str, is_page: bool) -> Option<Status> {
    let values: Vec<f64> = news
        .split(' ')
        .map(|value| value.parse().ok())
        .collect::<Option<_>>()?;
    let [time, length, width, height, plays, waits, ended, error] = values[..] else {
        return None;
    };
    let size = (width as u32, height as u32);
    Some(Status {
        // The size of an advertisement is not the size of the video.
        size: (!is_page && size.0 > 0 && size.1 > 0).then_some(size),
        length: Some(length).filter(|length| length.is_finite() && *length > 0.0),
        time,
        plays: plays > 0.0,
        waits: waits > 0.0,
        ended: ended > 0.0,
        // A page shows its errors.
        error: (!is_page && error > 0.0).then(|| "The format is not known".into()),
    })
}

define_class!(
    /// Receives what the web view says and asks.
    // SAFETY: NSObject has no rules for its subclasses, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rc<State>]
    struct Guard;

    unsafe impl NSObjectProtocol for Guard {}

    unsafe impl WKScriptMessageHandler for Guard {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn news(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            let state = self.ivars();
            // SAFETY: this is the main thread, and the types are correct.
            let (body, view) = unsafe { (message.body(), message.webView()) };
            let text = body.downcast_ref::<NSString>().map(NSString::to_string);
            let Some(status) = text.and_then(|text| read(&text, state.is_page)) else {
                return;
            };
            if !state.talks.replace(true)
                && let Some(view) = view
            {
                // The user can change these before the page is there.
                let plays = state.status.borrow().plays;
                run(&view, if plays { "play()" } else { "pause()" });
                run(&view, &format!("mute({})", state.muted.get()));
            }
            *state.status.borrow_mut() = status;
        }
    }

    unsafe impl WKNavigationDelegate for Guard {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // SAFETY: this is the main thread.
            let (frame, kind) = unsafe { (action.targetFrame(), action.navigationType()) };
            // SAFETY: as above.
            let is_main = frame.is_none_or(|frame| unsafe { frame.isMainFrame() });
            let stays = is_main && self.ivars().is_there.get();
            if stays && kind == WKNavigationType::LinkActivated {
                open_outside(action);
            }
            decide.call((match stays {
                true => WKNavigationActionPolicy::Cancel,
                false => WKNavigationActionPolicy::Allow,
            },));
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn commit(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            self.ivars().is_there.set(true);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn fail(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            self.ivars().fail(error);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn end(&self, _: &WKWebView) {
            self.ivars().status.borrow_mut().error = Some("The web view stopped".into());
        }
    }

    unsafe impl WKUIDelegate for Guard {
        /// A link that wants a new window.
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn window(
            &self,
            _: &WKWebView,
            _: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            open_outside(action);
            None
        }
    }
);

/// Opens a link of the page in the browser. The address comes from the page,
/// so only a web address is safe.
fn open_outside(action: &WKNavigationAction) {
    // SAFETY: this is the main thread.
    let Some(url) = (unsafe { action.request().URL() }) else {
        return;
    };
    let scheme = url
        .scheme()
        .map(|scheme| scheme.to_string().to_ascii_lowercase());
    if matches!(scheme.as_deref(), Some("https" | "http")) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

/// Runs a function of `web.js`.
fn run(view: &WKWebView, call: &str) {
    let script = NSString::from_str(&format!("globalThis.ashlar?.{call}; null"));
    let main = MainThreadMarker::from(view);
    // SAFETY: this is the main thread, and nothing waits for the answer.
    unsafe {
        let world = WKContentWorld::defaultClientWorld(main);
        view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
            &script, None, &world, None,
        );
    }
}

pub struct Player {
    /// The parent of the web view. In full screen, WebKit takes the web view
    /// out of its parent, and the app must not see that.
    frame: Retained<NSView>,
    view: Retained<WKWebView>,
    /// The web view does not keep it.
    _guard: Retained<Guard>,
    state: Rc<State>,
    /// What to load at the first call of `play`: a page can start its video
    /// alone.
    waits: Option<Source>,
}

impl Player {
    pub fn open(source: &Source) -> Result<Self, String> {
        let main = MainThreadMarker::new().ok_or("The player needs the main thread")?;
        let state = Rc::new(State {
            status: RefCell::new(Status {
                waits: true,
                ..Status::default()
            }),
            muted: Cell::new(false),
            is_page: matches!(source, Source::Page(_)),
            is_there: Cell::new(false),
            talks: Cell::new(false),
        });
        let guard = Guard::alloc(main).set_ivars(state.clone());
        // SAFETY: `init` of NSObject.
        let guard: Retained<Guard> = unsafe { msg_send![super(guard), init] };
        let zero = NSRect::new(NSPoint::ZERO, NSSize::new(640.0, 360.0));
        let frame = NSView::initWithFrame(NSView::alloc(main), zero);
        // SAFETY: this is the main thread. `drawsBackground` is a key that
        // WKWebView has on macOS; without it, the view is white at the start.
        let view = unsafe {
            let config = WKWebViewConfiguration::new(main);
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(main));
            // The user pressed the button of the app to come here.
            config.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::None);
            config.setApplicationNameForUserAgent(Some(&NSString::from_str(NAME)));
            let options = config.preferences();
            options.setElementFullscreenEnabled(true);
            options.setJavaScriptCanOpenWindowsAutomatically(false);
            let view =
                WKWebView::initWithFrame_configuration(WKWebView::alloc(main), zero, &config);
            view.setValue_forKey(
                Some(&NSNumber::new_bool(false)),
                ns_string!("drawsBackground"),
            );
            view.setUnderPageBackgroundColor(Some(&NSColor::blackColor()));
            view.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*guard)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*guard)));
            view
        };
        frame.addSubview(&view);
        Ok(Self {
            frame,
            view,
            _guard: guard,
            state,
            waits: Some(source.clone()),
        })
    }

    fn load(&self, source: &Source) -> Result<(), String> {
        const BAD: &str = "The address is not correct";
        let web = |url: &str| NSURL::URLWithString(&NSString::from_str(url)).ok_or(BAD);
        self.add_script();
        // SAFETY: this is the main thread.
        unsafe {
            match source {
                Source::File(path) => {
                    let path = path.to_str().ok_or("The name of the file is not text")?;
                    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
                    self.view.loadFileURL_allowingReadAccessToURL(&url, &url);
                }
                Source::Web(url) => {
                    web(url)?;
                    let page = format!(
                        "<!doctype html><video autoplay playsinline src=\"{}\"></video>",
                        escape(url)
                    );
                    self.view
                        .loadHTMLString_baseURL(&NSString::from_str(&page), None);
                }
                Source::Page(url) => {
                    let request = NSMutableURLRequest::requestWithURL(&*web(url)?);
                    request.setValue_forHTTPHeaderField(
                        Some(&NSString::from_str(REFERER)),
                        ns_string!("Referer"),
                    );
                    self.view.loadRequest(&request);
                }
            }
        }
        Ok(())
    }

    /// `web.js` runs in its own world: the page cannot see it or call the app.
    fn add_script(&self) {
        let main = MainThreadMarker::from(&*self.view);
        let script = SCRIPT
            .replace("PAGE_IS_FILE", &(!self.state.is_page).to_string())
            .replace("MUTED", &self.state.muted.get().to_string());
        // SAFETY: this is the main thread.
        unsafe {
            let world = WKContentWorld::defaultClientWorld(main);
            let scripts = self.view.configuration().userContentController();
            scripts.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*self._guard),
                &world,
                ns_string!("ashlar"),
            );
            let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                WKUserScript::alloc(main),
                &NSString::from_str(&script),
                WKUserScriptInjectionTime::AtDocumentStart,
                true,
                &world,
            );
            scripts.addUserScript(&script);
        }
    }

    fn call(&self, call: &str) {
        if self.state.talks.get() {
            run(&self.view, call);
        }
    }
}

/// Text in an attribute of HTML.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

impl Play for Player {
    fn status(&self) -> Status {
        self.state.status.borrow().clone()
    }

    fn new_frame(&mut self) -> Option<Frame> {
        None
    }

    fn play(&mut self) {
        self.state.status.borrow_mut().plays = true;
        if let Some(source) = self.waits.take()
            && let Err(error) = self.load(&source)
        {
            self.state.status.borrow_mut().error = Some(error);
        }
        self.call("play()");
    }

    fn pause(&mut self) {
        self.state.status.borrow_mut().plays = false;
        self.call("pause()");
    }

    fn seek(&mut self, time: f64) {
        if self.state.talks.get() && time.is_finite() {
            self.state.status.borrow_mut().time = time;
            self.call(&format!("seek({time})"));
        }
    }

    fn set_muted(&mut self, muted: bool) {
        self.state.muted.set(muted);
        self.call(&format!("mute({muted})"));
    }

    fn view(&self) -> Option<NonNull<c_void>> {
        Some(NonNull::from(&*self.frame).cast())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // WebKit can keep its processes for a moment.
        // SAFETY: this is the main thread; the player cannot leave it.
        unsafe {
            self.view.stopLoading();
            self.view.pauseAllMediaPlaybackWithCompletionHandler(None);
            self.view.setNavigationDelegate(None);
            self.view.setUIDelegate(None);
            let scripts = self.view.configuration().userContentController();
            scripts.removeAllScriptMessageHandlers();
        }
        self.view.removeFromSuperview();
    }
}

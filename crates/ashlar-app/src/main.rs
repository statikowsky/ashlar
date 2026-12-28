//! Ashlar: a fast native Are.na client.

// A shipped Windows app has no console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod browser;
mod cell;
mod ghost;
mod measure;
mod scrollbar;
mod secrets;
mod sidebar;
mod theme;
mod thumbs;

use std::path::PathBuf;
use std::process;
use std::sync::Arc;
use std::time::Instant;

use ashlar_core::{Config, Engine, Event, links};
use gpui::{
    App, AppContext as _, Bounds, Focusable as _, KeyBinding, Menu, MenuItem, TitlebarOptions,
    WindowBounds, WindowOptions, actions, point, px, size,
};

use crate::browser::{
    Back, Bottom, Browser, PageDown, PageUp, Paste, Refresh, SignIn, SignOut, ToggleSidebar, Top,
    ZoomIn, ZoomOut,
};

actions!(ashlar, [Quit]);

/// A shortcut with ⌘ on macOS and Ctrl on the other systems.
#[cfg(target_os = "macos")]
macro_rules! main_key {
    ($key:literal) => {
        concat!("cmd-", $key)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! main_key {
    ($key:literal) => {
        concat!("ctrl-", $key)
    };
}

const USAGE: &str =
    "usage: ashlar [channel link or slug] [--sign-in] [--ghost] [--measure] [--shot file.png]";

#[derive(Default)]
struct Options {
    slug: Option<Arc<str>>,
    /// An invisible window that does not take the focus.
    ghost: bool,
    measure: bool,
    shot: Option<PathBuf>,
    /// Starts with the sign-in panel.
    sign_in: bool,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ghost" => options.ghost = true,
            "--measure" => options.measure = true,
            "--sign-in" => options.sign_in = true,
            "--shot" => options.shot = Some(args.next().ok_or(USAGE)?.into()),
            flag if flag.starts_with('-') => return Err(USAGE.into()),
            text => {
                let slug = links::channel_slug(text);
                options.slug = Some(slug.ok_or(format!("{text} is not a channel"))?.into());
            }
        }
    }
    options.ghost |= options.measure || options.shot.is_some();
    Ok(options)
}

/// The cache folder: `ASHLAR_CACHE`, or the cache folder of the system.
fn cache_dir(measure: bool) -> PathBuf {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if measure {
        return std::env::temp_dir().join("ashlar-measure");
    }
    let system = if cfg!(target_os = "macos") {
        var("HOME").map(|home| home.join("Library/Caches/Ashlar"))
    } else if cfg!(windows) {
        var("LOCALAPPDATA").map(|data| data.join("Ashlar").join("Cache"))
    } else {
        var("XDG_CACHE_HOME")
            .or_else(|| var("HOME").map(|home| home.join(".cache")))
            .map(|cache| cache.join("ashlar"))
    };
    var("ASHLAR_CACHE")
        .or(system)
        .unwrap_or_else(|| std::env::temp_dir().join("ashlar"))
}

fn main() {
    let start = Instant::now();
    let options = parse(std::env::args().skip(1)).unwrap_or_else(|error| {
        eprintln!("{error}");
        process::exit(2);
    });
    let (sender, events) = async_channel::unbounded();
    let mut config = Config::new(cache_dir(options.measure));
    if cfg!(debug_assertions)
        && let Ok(api) = std::env::var("ASHLAR_API")
    {
        config.api = api;
    }
    let engine = Engine::start(config, move |event| {
        let _ = sender.try_send(event);
    })
    .unwrap_or_else(|error| {
        eprintln!("ashlar: {error}");
        process::exit(1);
    });
    gpui_platform::application().run(move |cx: &mut App| {
        commands(cx);
        let engine = Arc::new(engine);
        give_token(&engine, options.ghost, cx);
        open_window(engine, events, options, start, cx);
    });
}

/// The token is in `ARENA_TOKEN`, or in the password store of the system. A
/// ghost window does not read the store: that can open a system dialog.
fn give_token(engine: &Arc<Engine>, ghost: bool, cx: &App) {
    let token = std::env::var("ARENA_TOKEN")
        .ok()
        .filter(|token| !token.is_empty());
    if ghost || token.is_some() {
        return engine.set_token(token);
    }
    let engine = engine.clone();
    secrets::read(move |token| engine.set_token(token), cx);
}

fn commands(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    cx.bind_keys(shortcuts());
    cx.set_menus([
        Menu::new("Ashlar").items([
            MenuItem::action("Sign In…", SignIn),
            MenuItem::action("Sign Out", SignOut),
            MenuItem::separator(),
            MenuItem::action("Quit Ashlar", Quit),
        ]),
        Menu::new("Channel").items([
            MenuItem::action("Open the Copied Link", Paste),
            MenuItem::action("Back", Back),
            MenuItem::action("Refresh", Refresh),
        ]),
        Menu::new("View").items([
            MenuItem::action("Show or Hide the Sidebar", ToggleSidebar),
            MenuItem::action("Larger Blocks", ZoomIn),
            MenuItem::action("Smaller Blocks", ZoomOut),
        ]),
    ]);
}

fn shortcuts() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new(main_key!("q"), Quit, None),
        KeyBinding::new(main_key!("v"), Paste, None),
        KeyBinding::new(main_key!("["), Back, None),
        KeyBinding::new(main_key!("left"), Back, None),
        KeyBinding::new(main_key!("b"), ToggleSidebar, None),
        KeyBinding::new("escape", Back, None),
        KeyBinding::new(main_key!("r"), Refresh, None),
        KeyBinding::new(main_key!("="), ZoomIn, None),
        KeyBinding::new(main_key!("+"), ZoomIn, None),
        KeyBinding::new(main_key!("-"), ZoomOut, None),
        KeyBinding::new("space", PageDown, None),
        KeyBinding::new("shift-space", PageUp, None),
        KeyBinding::new("pagedown", PageDown, None),
        KeyBinding::new("pageup", PageUp, None),
        KeyBinding::new("home", Top, None),
        KeyBinding::new("end", Bottom, None),
        KeyBinding::new(main_key!("up"), Top, None),
        KeyBinding::new(main_key!("down"), Bottom, None),
    ]
}

fn open_window(
    engine: Arc<Engine>,
    events: async_channel::Receiver<Event>,
    options: Options,
    start: Instant,
    cx: &mut App,
) {
    let bounds = Bounds::centered(None, size(px(1280.0), px(840.0)), cx);
    let mut window_options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(360.0), px(320.0))),
        focus: !options.ghost,
        titlebar: Some(TitlebarOptions {
            title: Some("Ashlar".into()),
            // The header has the window buttons, on macOS only.
            appears_transparent: cfg!(target_os = "macos"),
            traffic_light_position: Some(point(px(18.0), px(17.0))),
        }),
        ..Default::default()
    };
    if options.ghost {
        // gpui draws a window without the focus at 30 fps.
        window_options.inactive_frame_interval = None;
        window_options.low_power_frame_interval = None;
    }
    let ghost = options.ghost;
    let window = cx.open_window(window_options, move |window, cx| {
        if options.ghost
            && let Err(error) = ghost::make_ghost(window)
        {
            eprintln!("ashlar: the window stays visible: {error}");
        }
        let browser = cx.new(|cx| Browser::new(engine.clone(), events, window, cx));
        window.focus(&browser.focus_handle(cx), cx);
        window
            .observe_window_appearance(|window, _| window.refresh())
            .detach();
        browser.update(cx, |browser, cx| {
            if options.measure {
                match measure::channel(&cache_dir(true)) {
                    Ok(channel) => {
                        let (account, channels) = measure::account();
                        browser.show_local(channel, account, channels, cx);
                    }
                    Err(error) => eprintln!("ashlar: no channel to measure: {error}"),
                }
            } else if let Some(slug) = options.slug.or_else(|| engine.last_opened()) {
                browser.open(slug, cx);
            }
            if options.sign_in {
                browser.open_sign_in(&SignIn, window, cx);
            }
        });
        if options.measure {
            measure::run(browser.clone(), start, window, cx);
        } else if let Some(path) = options.shot {
            measure::shoot(browser.clone(), path, start, window);
        }
        window.on_next_frame(move |_, _| engine.tidy());
        browser
    });
    cx.spawn(async move |cx| match window.await {
        Ok(_) => cx.update(|cx| {
            if !ghost {
                cx.activate(true);
            }
        }),
        Err(error) => {
            eprintln!("ashlar: no window: {error}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// gpui panics at the start of the app when a shortcut is not valid.
    #[test]
    fn the_shortcuts_are_valid() {
        assert!(!shortcuts().is_empty());
    }

    #[test]
    fn the_arguments() {
        let parse = |args: &[&str]| parse(args.iter().map(|arg| arg.to_string()));
        let options = parse(&["https://www.are.na/a/some-channel"]).unwrap();
        assert_eq!(
            (options.slug.as_deref(), options.ghost),
            (Some("some-channel"), false)
        );
        assert!(parse(&["--measure"]).unwrap().ghost);
        assert!(parse(&["x", "--shot", "a.png"]).unwrap().ghost);
        assert!(parse(&["--shot"]).is_err());
        assert!(parse(&["--other"]).is_err());
    }
}

//! Ashlar: a fast native Are.na client.

// A shipped Windows app has no console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod adder;
mod browser;
mod cell;
mod describer;
mod eyes;
mod field;
mod form;
mod ghost;
mod look;
mod measure;
mod palette;
mod picker;
mod place;
mod player;
mod rich;
mod scrollbar;
mod secrets;
mod settings;
mod sidebar;
mod slider;
mod system;
mod theme;
mod thumbs;
mod tools;
mod viewer;
mod zoom;

use std::path::{Path, PathBuf};
use std::process;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ashlar_core::{BlockOrder, ChannelOrder, Config, Engine, Event, links, page};
use gpui::{
    Action, App, AppContext as _, ClipboardItem, ExternalPaths, Focusable as _, Image, ImageFormat,
    KeyBinding, Keystroke, Menu, MenuItem, MouseButton, Pixels, Point, TitlebarOptions,
    WindowOptions, point, px, size,
};

use crate::browser::{
    Back, Bottom, Browser, Connect, CopyImage, DeleteChannel, EditBlock, EditChannel,
    FilterChannel, JumpBack, JumpForward, MoreLikeThis, MoveToBottom, MoveToTop, NewChannel,
    NewText, NextBlock, OpenFeed, OpenNotices, OpenPalette, OpenSearch, OpenSettings, OrderBlocks,
    OrderChannels, PageDown, PageUp, Paste, PlayOrScroll, PreviousBlock, Quit, Refresh,
    RemoveBlock, SearchArena, SelectAll, SelectBlock, ShowDataFolder, SignIn, SignOut,
    ToggleComments, ToggleInfo, TogglePlay, ToggleSidebar, ToggleSound, ToggleSync, Top, Undo,
    ZoomIn, ZoomOut, ZoomReset, order_blocks, order_channels,
};

use measure::Step;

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

/// The address of the files of the AI model for descriptions. Without it, the
/// app does not show the option.
const MODELS: &str = "https://github.com/statikowsky/ashlar-model/releases/download/v1";

const USAGE: &str = "usage: ashlar [channel link or slug] [--show grid|sign-in|settings|check|activity|commands|connect] \
     [--search text] [--block number] [--play] [--like] [--click x,y] [--menu x,y] [--hover x,y] [--press key] \
     [--paste text] [--hold file] [--drop file] \
     [--ghost] [--measure] [--shot file.png]";

/// What the window shows at the start, for pictures of the app.
#[derive(Clone, Copy, PartialEq)]
enum Page {
    /// The grid without the sidebar.
    Grid,
    SignIn,
    Settings,
    /// The settings, at the check of the local data.
    Check,
    Activity,
    Commands,
    /// The channels for the open block, only for a picture.
    Connect,
}

#[derive(Default)]
struct Options {
    slug: Option<Arc<str>>,
    /// An invisible window that does not take the focus.
    ghost: bool,
    measure: bool,
    shot: Option<PathBuf>,
    show: Option<Page>,
    /// Searches in the channels of the user.
    search: Option<String>,
    /// The number of the block to open: 1 is the first one.
    block: Option<usize>,
    /// Plays the file of this block, without sound.
    play: bool,
    /// Finds the images that look like this block, for a picture.
    like: bool,
    /// What the mouse and the keys do before a picture.
    mouse: Vec<Step>,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ghost" => options.ghost = true,
            "--measure" => options.measure = true,
            "--show" => {
                options.show = Some(match args.next().as_deref() {
                    Some("grid") => Page::Grid,
                    Some("sign-in") => Page::SignIn,
                    Some("settings") => Page::Settings,
                    Some("check") => Page::Check,
                    Some("activity") => Page::Activity,
                    Some("commands") => Page::Commands,
                    Some("connect") => Page::Connect,
                    _ => return Err(USAGE.into()),
                });
            }
            "--search" => options.search = Some(args.next().ok_or(USAGE)?),
            "--play" => options.play = true,
            "--like" => options.like = true,
            "--click" => {
                let at = place(args.next())?;
                options.mouse.push(Step::Click(at, MouseButton::Left));
            }
            "--menu" => {
                let at = place(args.next())?;
                options.mouse.push(Step::Click(at, MouseButton::Right));
            }
            "--press" => {
                // GPUI wants a text that stays.
                let key = args.next().ok_or(USAGE)?.leak();
                let key = Keystroke::parse(key).map_err(|error| error.to_string())?;
                let at = options.mouse.iter().rev().find_map(|step| match step {
                    Step::Click(at, _) | Step::Hover(at) | Step::Press(_, Some(at)) => Some(*at),
                    _ => None,
                });
                options.mouse.push(Step::Press(key, at));
            }
            "--carry" | "--move" => {
                let (from, to) = (place(args.next())?, place(args.next())?);
                let ends = arg == "--move";
                options.mouse.push(Step::Carry(from, to, ends));
            }
            "--hover" => options.mouse.push(Step::Hover(place(args.next())?)),
            "--paste" => {
                let text = args.next().ok_or(USAGE)?;
                let item = match std::fs::read(&text) {
                    Ok(bytes) => {
                        ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, bytes))
                    }
                    Err(_) => ClipboardItem::new_string(text),
                };
                options.mouse.push(Step::Paste(item));
            }
            "--hold" | "--drop" => {
                let path = PathBuf::from(args.next().ok_or(USAGE)?);
                let paths = ExternalPaths([path].into_iter().collect());
                options.mouse.push(match arg.as_str() {
                    "--hold" => Step::Hold(paths),
                    _ => Step::Drop(paths),
                });
            }
            "--block" => {
                let number = args.next().and_then(|number| number.parse().ok());
                options.block = Some(number.filter(|&number| number > 0).ok_or(USAGE)?);
            }
            "--shot" => options.shot = Some(args.next().ok_or(USAGE)?.into()),
            flag if flag.starts_with('-') => return Err(USAGE.into()),
            text => {
                // Such as "@user/7", for a picture of another page.
                let is_page = page::is_page(text);
                let slug = links::address(text).or(is_page.then(|| text.to_owned()));
                options.slug = Some(slug.ok_or(format!("{text} is not a channel"))?.into());
            }
        }
    }
    options.ghost |= options.measure || options.shot.is_some();
    Ok(options)
}

/// A place in the window, such as `200,24`.
fn place(text: Option<String>) -> Result<Point<Pixels>, String> {
    let text = text.unwrap_or_default();
    let numbers = text.split_once(',');
    let numbers = numbers.and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
    let (x, y) = numbers.ok_or(USAGE)?;
    Ok(point(px(x), px(y)))
}

/// The data folder: `ASHLAR_CACHE`, or a folder of the user. It is not the
/// cache folder of the system, because macOS can delete files there, and the
/// offline copy must stay.
fn data_dir(measure: bool) -> PathBuf {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if measure {
        return std::env::temp_dir().join("ashlar-measure");
    }
    if let Some(dir) = var("ASHLAR_CACHE") {
        return dir;
    }
    let system = if cfg!(target_os = "macos") {
        var("HOME").map(|home| {
            let library = home.join("Library");
            let dir = library.join("Application Support/Ashlar");
            move_old_data(&library.join("Caches/Ashlar"), &dir);
            dir
        })
    } else if cfg!(windows) {
        var("LOCALAPPDATA").map(|data| data.join("Ashlar").join("Data"))
    } else {
        var("XDG_DATA_HOME")
            .or_else(|| var("HOME").map(|home| home.join(".local/share")))
            .map(|data| data.join("ashlar"))
    };
    system.unwrap_or_else(|| std::env::temp_dir().join("ashlar"))
}

/// The first versions had the data in the cache folder of macOS.
fn move_old_data(old: &Path, new: &Path) {
    if old.exists()
        && !new.exists()
        && let Err(error) = std::fs::rename(old, new)
    {
        eprintln!("ashlar: {} stays: {error}", old.display());
    }
}

fn main() {
    let start = Instant::now();
    let options = parse(std::env::args().skip(1)).unwrap_or_else(|error| {
        eprintln!("{error}");
        process::exit(2);
    });
    let (sender, events) = async_channel::unbounded();
    let mut config = Config::new(data_dir(options.measure));
    let real = config.api.clone();
    config.eyes = eyes::of_system();
    config.models = MODELS.into();
    if cfg!(debug_assertions) {
        if let Ok(api) = std::env::var("ASHLAR_API") {
            config.api = api;
        }
        if let Ok(models) = std::env::var("ASHLAR_MODELS") {
            config.models = models;
        }
    }
    // These steps can change channels, and the token can be the real one.
    let changes = |step: &Step| {
        !matches!(
            step,
            Step::Action(_) | Step::Hover(_) | Step::Click(_, MouseButton::Left)
        )
    };
    if config.api == real && options.mouse.iter().any(changes) {
        eprintln!(
            "ashlar: --press, --menu, --move, --paste and --drop need ASHLAR_API, the address of a server for tests"
        );
        std::process::exit(2);
    }
    if !config.models.is_empty() {
        config.describer = describer::of_system();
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
        if options.ghost {
            cx.set_global(browser::Quiet);
        }
        let engine = Arc::new(engine);
        let changes = engine.clone();
        cx.on_app_quit(move |_| {
            changes.save_window();
            changes.finish_changes(QUIT_TIME);
            async {}
        })
        .detach();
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
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::action("Turn the Offline Copy On or Off", ToggleSync),
            MenuItem::action("Show the Data Folder", ShowDataFolder),
            MenuItem::separator(),
            MenuItem::action("Sign In…", SignIn),
            MenuItem::action("Sign Out", SignOut),
            MenuItem::separator(),
            MenuItem::action("Quit Ashlar", Quit),
        ]),
        Menu::new("Channel").items([
            MenuItem::action("New Channel…", NewChannel),
            MenuItem::action("Edit This Channel…", EditChannel),
            MenuItem::action("Delete This Channel…", DeleteChannel),
            MenuItem::separator(),
            MenuItem::action("New Text…", NewText),
            MenuItem::action("Paste a Block, or Open the Copied Link", Paste),
            MenuItem::action("Back", Back),
            MenuItem::action("Refresh", Refresh),
            MenuItem::separator(),
            MenuItem::action("Search in Your Channels…", OpenSearch),
            MenuItem::action("Filter This Channel…", FilterChannel),
            MenuItem::action("Search in All of Are.na…", SearchArena),
            MenuItem::action("More Like This Image", MoreLikeThis),
            MenuItem::action("Select the Block", SelectBlock),
            MenuItem::action("Select All Blocks", SelectAll),
            MenuItem::action("Connect to a Channel…", Connect),
            MenuItem::action("Edit the Block…", EditBlock),
            MenuItem::action("Remove the Block from the Channel", RemoveBlock),
            MenuItem::action("Move the Block to the Top", MoveToTop),
            MenuItem::action("Move the Block to the Bottom", MoveToBottom),
            MenuItem::action("Undo the Last Change", Undo),
            MenuItem::action("Copy the Image", CopyImage),
        ]),
        Menu::new("View").items([
            MenuItem::action("Commands…", OpenPalette),
            MenuItem::action("Feed", OpenFeed),
            MenuItem::action("Notifications", OpenNotices),
            MenuItem::action("Show or Hide the Sidebar", ToggleSidebar),
            MenuItem::submenu(
                Menu::new("Order of the Blocks").items(
                    BlockOrder::ALL
                        .map(|order| MenuItem::action(order_blocks(order), OrderBlocks(order))),
                ),
            ),
            MenuItem::submenu(
                Menu::new("Order of the Channels")
                    .items(ChannelOrder::ALL.map(|order| {
                        MenuItem::action(order_channels(order), OrderChannels(order))
                    })),
            ),
            MenuItem::separator(),
            MenuItem::action("Larger Blocks", ZoomIn),
            MenuItem::action("Smaller Blocks", ZoomOut),
            MenuItem::action("Default Block Size", ZoomReset),
            MenuItem::action("Play or Stop the Images in the Grid", TogglePlay),
            MenuItem::separator(),
            MenuItem::action("Next Block", NextBlock),
            MenuItem::action("Previous Block", PreviousBlock),
            MenuItem::action("Show or Hide the Information", ToggleInfo),
            MenuItem::action("Play or Pause", PlayOrScroll),
            MenuItem::action("Sound On or Off", ToggleSound),
        ]),
    ]);
}

/// The system shortcuts for text.
#[cfg(target_os = "macos")]
macro_rules! word_key {
    ($key:literal) => {
        concat!("alt-", $key)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! word_key {
    ($key:literal) => {
        concat!("ctrl-", $key)
    };
}
const ALL_DELETE: &str = if cfg!(target_os = "macos") {
    "cmd-backspace"
} else {
    "ctrl-shift-backspace"
};

/// The key to remove a file in the system.
const REMOVE: &str = if cfg!(target_os = "macos") {
    "cmd-backspace"
} else {
    "delete"
};

/// To the start and to the end of a text, and the same with a selection.
#[cfg(target_os = "macos")]
const TEXT_KEYS: [&str; 4] = ["cmd-up", "cmd-down", "cmd-shift-up", "cmd-shift-down"];
#[cfg(not(target_os = "macos"))]
const TEXT_KEYS: [&str; 4] = ["ctrl-home", "ctrl-end", "ctrl-shift-home", "ctrl-shift-end"];

/// The app waits this long at its end, if Are.na does not have all changes.
const QUIT_TIME: Duration = Duration::from_secs(4);

const FIELD: Option<&str> = Some("Field");
const LINES: Option<&str> = Some("Lines");
/// The grid has the keys, and not the field of the search.
const RESULTS: Option<&str> = Some("Results && Grid");

fn shortcuts() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new(main_key!("q"), Quit, None),
        KeyBinding::new(main_key!("n"), NewChannel, None),
        KeyBinding::new(main_key!("shift-n"), NewText, None),
        KeyBinding::new(main_key!("v"), Paste, None),
        KeyBinding::new(main_key!("["), Back, None),
        KeyBinding::new(main_key!("left"), Back, None),
        KeyBinding::new(main_key!("b"), ToggleSidebar, None),
        KeyBinding::new("escape", Back, None),
        KeyBinding::new(main_key!("r"), Refresh, None),
        KeyBinding::new(main_key!("="), ZoomIn, None),
        KeyBinding::new(main_key!("+"), ZoomIn, None),
        KeyBinding::new(main_key!("-"), ZoomOut, None),
        KeyBinding::new(main_key!("0"), ZoomReset, None),
        KeyBinding::new(main_key!(","), OpenSettings, None),
        KeyBinding::new(main_key!("shift-p"), OpenPalette, None),
        KeyBinding::new(main_key!("f"), OpenSearch, None),
        KeyBinding::new(main_key!("shift-f"), FilterChannel, None),
        KeyBinding::new(main_key!("alt-f"), SearchArena, None),
        KeyBinding::new("enter", browser::Explore, Some("Explore")),
        KeyBinding::new(main_key!("l"), MoreLikeThis, None),
        KeyBinding::new(main_key!("c"), CopyImage, None),
        KeyBinding::new("down", browser::Down, Some("Search")),
        KeyBinding::new("enter", browser::Down, Some("Search")),
        KeyBinding::new("pagedown", PageDown, Some("Search")),
        KeyBinding::new("pageup", PageUp, Some("Search")),
        KeyBinding::new("left", browser::Left, RESULTS),
        KeyBinding::new("right", browser::Right, RESULTS),
        KeyBinding::new("up", browser::Up, RESULTS),
        KeyBinding::new("down", browser::Down, RESULTS),
        KeyBinding::new("enter", browser::Open, RESULTS),
        KeyBinding::new("space", PageDown, Some("Grid")),
        KeyBinding::new("shift-space", PageUp, Some("Grid")),
        KeyBinding::new("pagedown", PageDown, Some("Grid")),
        KeyBinding::new("pageup", PageUp, Some("Grid")),
        KeyBinding::new(main_key!("up"), Top, Some("Grid")),
        KeyBinding::new(main_key!("down"), Bottom, Some("Grid")),
        KeyBinding::new("home", Top, Some("Grid")),
        KeyBinding::new("end", Bottom, Some("Grid")),
        KeyBinding::new("right", NextBlock, Some("Block")),
        KeyBinding::new("left", PreviousBlock, Some("Block")),
        KeyBinding::new("i", ToggleInfo, Some("Block")),
        KeyBinding::new("c", ToggleComments, Some("Block")),
        KeyBinding::new(
            main_key!("enter"),
            browser::talk::SendComment,
            Some("Comment"),
        ),
        KeyBinding::new(main_key!("z"), field::Undo, Some("Comment > Field")),
        KeyBinding::new(main_key!("shift-z"), field::Redo, Some("Comment > Field")),
        KeyBinding::new("space", PlayOrScroll, Some("Block")),
        KeyBinding::new("shift-right", JumpForward, Some("Block")),
        KeyBinding::new("shift-left", JumpBack, Some("Block")),
        KeyBinding::new("m", ToggleSound, Some("Block")),
        KeyBinding::new("shift-space", PageUp, Some("Block")),
        KeyBinding::new("pagedown", PageDown, Some("Block")),
        KeyBinding::new("pageup", PageUp, Some("Block")),
        KeyBinding::new("up", palette::Up, Some("Palette")),
        KeyBinding::new("down", palette::Down, Some("Palette")),
        KeyBinding::new("enter", palette::Run, Some("Palette")),
        KeyBinding::new("shift-enter", picker::Select, Some("Picker || Adder")),
        KeyBinding::new("alt-enter", picker::Remove, Some("Picker")),
        KeyBinding::new("tab", picker::NextVisibility, Some("Picker")),
        KeyBinding::new("shift-tab", picker::PreviousVisibility, Some("Picker")),
        KeyBinding::new("x", SelectBlock, Some("Grid")),
        KeyBinding::new(main_key!("a"), SelectAll, Some("Grid")),
        KeyBinding::new("k", Connect, Some("Grid")),
        KeyBinding::new("k", Connect, Some("Block")),
        KeyBinding::new("e", EditBlock, Some("Grid")),
        KeyBinding::new("e", EditBlock, Some("Block")),
        KeyBinding::new(REMOVE, RemoveBlock, Some("Grid")),
        KeyBinding::new(REMOVE, RemoveBlock, Some("Block")),
        KeyBinding::new(main_key!("z"), Undo, Some("Grid")),
        KeyBinding::new(main_key!("z"), Undo, Some("Block")),
        KeyBinding::new(main_key!("z"), Undo, Some("Picker")),
        KeyBinding::new(main_key!("z"), Undo, Some("Undo")),
        KeyBinding::new(main_key!("enter"), form::Save, Some("Form")),
        KeyBinding::new(main_key!("shift-enter"), form::SaveMore, Some("Form")),
        KeyBinding::new("tab", form::NextField, Some("Form")),
        KeyBinding::new("shift-tab", form::PreviousField, Some("Form")),
        KeyBinding::new("right", picker::NextVisibility, Some("Choice")),
        KeyBinding::new("left", picker::PreviousVisibility, Some("Choice")),
        KeyBinding::new(main_key!("z"), field::Undo, Some("Form > Field")),
        KeyBinding::new(main_key!("shift-z"), field::Redo, Some("Form > Field")),
        KeyBinding::new("enter", field::NewLine, LINES),
        KeyBinding::new("up", field::Up, LINES),
        KeyBinding::new("down", field::Down, LINES),
        KeyBinding::new("shift-up", field::SelectUp, LINES),
        KeyBinding::new("shift-down", field::SelectDown, LINES),
        KeyBinding::new(TEXT_KEYS[0], field::Top, LINES),
        KeyBinding::new(TEXT_KEYS[1], field::Bottom, LINES),
        KeyBinding::new(TEXT_KEYS[2], field::SelectTop, LINES),
        KeyBinding::new(TEXT_KEYS[3], field::SelectBottom, LINES),
        KeyBinding::new("left", field::Left, FIELD),
        KeyBinding::new("right", field::Right, FIELD),
        KeyBinding::new("shift-left", field::SelectLeft, FIELD),
        KeyBinding::new("shift-right", field::SelectRight, FIELD),
        KeyBinding::new(word_key!("left"), field::WordLeft, FIELD),
        KeyBinding::new(word_key!("right"), field::WordRight, FIELD),
        KeyBinding::new(word_key!("shift-left"), field::SelectWordLeft, FIELD),
        KeyBinding::new(word_key!("shift-right"), field::SelectWordRight, FIELD),
        KeyBinding::new("home", field::Start, FIELD),
        KeyBinding::new("end", field::End, FIELD),
        KeyBinding::new("shift-home", field::SelectStart, FIELD),
        KeyBinding::new("shift-end", field::SelectEnd, FIELD),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-left", field::Start, FIELD),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-right", field::End, FIELD),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-left", field::SelectStart, FIELD),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-right", field::SelectEnd, FIELD),
        KeyBinding::new(main_key!("a"), field::SelectAll, FIELD),
        KeyBinding::new(main_key!("c"), field::Copy, FIELD),
        KeyBinding::new(main_key!("x"), field::Cut, FIELD),
        KeyBinding::new("backspace", field::DeleteBack, FIELD),
        KeyBinding::new("shift-backspace", field::DeleteBack, FIELD),
        KeyBinding::new("delete", field::DeleteForward, FIELD),
        KeyBinding::new(word_key!("backspace"), field::DeleteWord, FIELD),
        KeyBinding::new(ALL_DELETE, field::DeleteAll, FIELD),
    ]
}

fn open_window(
    engine: Arc<Engine>,
    events: async_channel::Receiver<Event>,
    options: Options,
    start: Instant,
    cx: &mut App,
) {
    // A measurement and a picture always have the same size.
    let is_fixed = options.measure || options.shot.is_some();
    let saved = engine.window().filter(|_| !is_fixed);
    let (bounds, display_id) = place::start(saved.as_ref(), cx);
    let mut window_options = WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        window_min_size: Some(size(px(place::MIN_WIDTH), px(place::MIN_HEIGHT))),
        focus: !options.ghost,
        // The header is the title bar on macOS. Without this, macOS moves the
        // window when the user drags the slider.
        app_owns_titlebar_drag: cfg!(target_os = "macos"),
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
        let of_window = browser.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let can_quit = of_window.update(cx, |browser, cx| browser.can_quit(cx));
            can_quit.unwrap_or(true)
        });
        browser.update(cx, |browser, cx| {
            if !is_fixed {
                browser.watch_place(window, cx);
            }
            if options.measure {
                match measure::channel(&data_dir(true)) {
                    Ok(channel) => {
                        let (account, channels) = measure::account();
                        browser.show_local(channel, account, channels, cx);
                    }
                    Err(error) => eprintln!("ashlar: no channel to measure: {error}"),
                }
            } else if let Some(slug) = options.slug.or_else(|| engine.last_opened()) {
                browser.open(slug, cx);
            }
            if let Some(text) = &options.search {
                browser.search_for(text, window, cx);
            }
            if let Some(number) = options.block {
                browser.open_block(number - 1, cx);
                if options.play {
                    browser.play_block(cx);
                }
            }
            match options.show {
                Some(Page::Grid) => browser.toggle_sidebar(&ToggleSidebar, window, cx),
                Some(Page::SignIn) => browser.open_sign_in(&SignIn, window, cx),
                Some(Page::Settings) => browser.open_settings(&OpenSettings, window, cx),
                Some(Page::Check) => browser.check_data(&browser::CheckData, window, cx),
                Some(Page::Activity) => {
                    browser.toggle_activity(&browser::ToggleActivity, window, cx);
                }
                Some(Page::Commands) => browser.open_palette(&OpenPalette, window, cx),
                Some(Page::Connect) | None => {}
            }
        });
        if options.measure {
            measure::run(browser.clone(), start, window, cx);
        } else if let Some(path) = options.shot {
            let action: Option<Box<dyn Action>> = match options.show {
                Some(Page::Connect) => Some(Box::new(Connect)),
                _ if options.like => Some(Box::new(MoreLikeThis)),
                _ => None,
            };
            let steps = action.into_iter().map(Step::Action);
            let steps = steps.chain(options.mouse).collect();
            measure::shoot(browser.clone(), path, steps, start, window);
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
    fn old_data_moves_only_to_an_empty_place() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        move_old_data(&old, &new);
        assert!(!new.exists());
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("cache.db"), "1").unwrap();
        move_old_data(&old, &new);
        assert!(!old.exists() && new.join("cache.db").exists());
        std::fs::create_dir(&old).unwrap();
        move_old_data(&old, &new);
        assert!(old.exists() && new.join("cache.db").exists());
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
        assert!(parse(&["--show", "settings"]).unwrap().show == Some(Page::Settings));
        assert!(parse(&["--show", "connect"]).unwrap().show == Some(Page::Connect));
        assert!(parse(&["--show", "x"]).is_err());
        assert!(parse(&["--shot"]).is_err());
        assert_eq!(parse(&["--block", "3"]).unwrap().block, Some(3));
        assert!(parse(&["--block", "0"]).is_err());
        assert!(parse(&["--play"]).unwrap().play);
        assert!(parse(&["--like"]).unwrap().like);
        let steps = ["--hover", "1,2", "--click", "200,24.5", "--press", "cmd-z"];
        let mouse = parse(&steps).unwrap().mouse;
        let [Step::Hover(_), Step::Click(at, _), Step::Press(_, before)] = mouse[..] else {
            panic!("other steps");
        };
        assert_eq!((at.y, before), (px(24.5), Some(at)));
        assert!(parse(&["--press"]).is_err());
        assert!(parse(&["--click", "7"]).is_err());
        let search = parse(&["--search", "dry wall"]).unwrap().search;
        assert_eq!(search.as_deref(), Some("dry wall"));
        assert!(parse(&["--other"]).is_err());
    }
}

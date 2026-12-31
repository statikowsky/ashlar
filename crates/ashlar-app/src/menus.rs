//! The menus of the app, and what each app on a Mac can do with its window.

use ashlar_core::{BlockOrder, ChannelOrder};
use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, actions};

use crate::browser::{
    Back, CheckData, Connect, CopyChannelLink, CopyImage, CopyLink, DeleteChannel, EditBlock,
    EditChannel, FilterChannel, MoreLikeThis, MoveToBottom, MoveToTop, NewChannel, NewText,
    NextBlock, OpenExplore, OpenFeed, OpenNotices, OpenPalette, OpenSearch, OpenSettings,
    OrderBlocks, OrderChannels, Paste, PlayOrScroll, PreviousBlock, Quit, Refresh, RemoveBlock,
    SaveFile, SearchArena, SelectBlock, ShowDataFolder, SignIn, SignOut, ToggleActivity,
    ToggleComments, ToggleInfo, TogglePlay, ToggleSidebar, ToggleSound, ToggleSync, ZoomIn,
    ZoomOut, ZoomReset, order_blocks, order_channels,
};
use crate::{field, system, updates};

actions!(
    window,
    [
        About,
        CheckForUpdates,
        /// The daily look for a new version.
        ToggleUpdates,
        HideApp,
        HideOthers,
        ShowAll,
        CloseWindow,
        Minimize,
        /// The size of the window, and not of the blocks.
        ZoomWindow,
        ToggleFullScreen
    ]
);

/// What works without a window too.
pub fn listen(cx: &mut App) {
    cx.on_action(|_: &About, _| system::show_about());
    cx.on_action(|_: &CheckForUpdates, _| updates::look());
    cx.on_action(|_: &ToggleUpdates, cx| {
        updates::toggle();
        cx.refresh_windows();
    });
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.set_menus(menus(updates::are_here()));
}

/// The keys that all apps on a Mac have. Windows has its own ones for its
/// windows.
pub fn keys() -> Vec<KeyBinding> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    vec![
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
    ]
}

/// macOS adds its own lines to the menus with the names "Edit" and "Window".
/// The lines for a text have the system action too, for the panel that asks
/// where to save a file.
fn menus(has_updates: bool) -> Vec<Menu> {
    let blocks = BlockOrder::ALL;
    let blocks = blocks.map(|order| MenuItem::action(order_blocks(order), OrderBlocks(order)));
    let channels = ChannelOrder::ALL;
    let channels =
        channels.map(|order| MenuItem::action(order_channels(order), OrderChannels(order)));
    let about = [MenuItem::action("About Ashlar", About)].into_iter();
    let updates = has_updates.then(|| MenuItem::action("Check for Updates…", CheckForUpdates));
    vec![
        Menu::new("Ashlar").items(about.chain(updates).chain([
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::action("Turn the Offline Copy On or Off", ToggleSync),
            MenuItem::action("Show the Data Folder", ShowDataFolder),
            MenuItem::separator(),
            MenuItem::action("Sign In…", SignIn),
            MenuItem::action("Sign Out", SignOut),
            MenuItem::separator(),
            MenuItem::action("Hide Ashlar", HideApp),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Ashlar", Quit),
        ])),
        Menu::new("File").items([
            MenuItem::action("New Channel…", NewChannel),
            MenuItem::action("New Text…", NewText),
            MenuItem::separator(),
            MenuItem::action("Save the File of the Block…", SaveFile),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        // In a field, these change the text. In the grid, the browser has them.
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", field::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", field::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", field::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", field::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", field::SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Search in Your Channels…", OpenSearch),
            MenuItem::action("Filter This Channel…", FilterChannel),
            MenuItem::action("Search in All of Are.na…", SearchArena),
        ]),
        Menu::new("Channel").items([
            MenuItem::action("Back", Back),
            MenuItem::action("Refresh", Refresh),
            MenuItem::separator(),
            MenuItem::action("Copy the Link to This Channel", CopyChannelLink),
            MenuItem::action("Edit This Channel…", EditChannel),
            MenuItem::action("Delete This Channel…", DeleteChannel),
        ]),
        Menu::new("Block").items([
            MenuItem::action("Select", SelectBlock),
            MenuItem::action("Connect to a Channel…", Connect),
            MenuItem::action("Edit…", EditBlock),
            MenuItem::separator(),
            MenuItem::action("Copy the Image", CopyImage),
            MenuItem::action("Copy the Link", CopyLink),
            MenuItem::action("More Like This Image", MoreLikeThis),
            MenuItem::separator(),
            MenuItem::action("Move to the Top of the Channel", MoveToTop),
            MenuItem::action("Move to the Bottom of the Channel", MoveToBottom),
            MenuItem::action("Remove from the Channel", RemoveBlock),
            MenuItem::separator(),
            MenuItem::action("Next Block", NextBlock),
            MenuItem::action("Previous Block", PreviousBlock),
            MenuItem::action("Show or Hide the Information", ToggleInfo),
            MenuItem::action("Comments", ToggleComments),
            MenuItem::action("Play or Pause", PlayOrScroll),
            MenuItem::action("Sound On or Off", ToggleSound),
        ]),
        Menu::new("View").items([
            MenuItem::action("Feed", OpenFeed),
            MenuItem::action("Explore", OpenExplore),
            MenuItem::action("Notifications", OpenNotices),
            MenuItem::action("Show or Hide the Sidebar", ToggleSidebar),
            MenuItem::submenu(Menu::new("Order of the Blocks").items(blocks)),
            MenuItem::submenu(Menu::new("Order of the Channels").items(channels)),
            MenuItem::separator(),
            MenuItem::action("Larger Blocks", ZoomIn),
            MenuItem::action("Smaller Blocks", ZoomOut),
            MenuItem::action("Default Block Size", ZoomReset),
            MenuItem::action("Play or Stop the Images in the Grid", TogglePlay),
            MenuItem::separator(),
            MenuItem::action("Full Screen", ToggleFullScreen),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", ZoomWindow),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Commands and Keys…", OpenPalette),
            MenuItem::action("Check the Local Data", CheckData),
            MenuItem::action("Show the Requests to Are.na", ToggleActivity),
        ]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names in all menus, with the lines of each one.
    fn names(menu: &Menu) -> Vec<String> {
        let mut all = Vec::new();
        for item in &menu.items {
            match item {
                MenuItem::Action { name, .. } => all.push(format!("{}/{name}", menu.name)),
                MenuItem::Submenu(menu) => all.extend(names(menu)),
                _ => {}
            }
        }
        all
    }

    #[test]
    fn each_line_is_in_one_menu() {
        let menus = menus(true);
        let all: Vec<String> = menus.iter().flat_map(names).collect();
        let last = |name: &String| name.split_once('/').unwrap().1.to_owned();
        let unique: std::collections::HashSet<String> = all.iter().map(last).collect();
        assert_eq!(unique.len(), all.len(), "{all:?}");
        // macOS finds these menus by their names.
        for name in ["Edit", "Window", "Help"] {
            assert!(menus.iter().any(|menu| menu.name == name), "{name}");
        }
        for name in [
            "Edit/Copy",
            "File/Close Window",
            "Ashlar/About Ashlar",
            "Ashlar/Check for Updates…",
        ] {
            assert!(all.iter().any(|it| it == name), "{name}");
        }
    }
}

//! The settings page, in place of the grid.

use std::path::Path;
use std::sync::Arc;

use ashlar_core::{
    Limit, Limits, Missing, Model, Originals, Part, Problem, Progress, Sights, Step, SyncState,
};
use gpui::{
    Action, AnyElement, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
    relative,
};

use crate::browser::{
    Care, FetchModel, PauseSights, Places, ShowDataFolder, SignIn, SignOut, ToggleActivity,
    ToggleAlike, ToggleOriginals, TogglePlay, ToggleScenes, ToggleSilent, ToggleSync, ToggleWords,
    button,
};
use crate::menus::{CheckForUpdates, ToggleUpdates};
use crate::theme::Theme;
use crate::updates::Updates;
use crate::version;

/// What the page shows.
pub struct Settings<'a> {
    /// The name of the user, if there is a sign-in.
    pub account: Option<SharedString>,
    /// The images in the grid move.
    pub plays: bool,
    /// The system asks for less movement.
    pub still: bool,
    /// New connections do not show in the feed.
    pub silent: bool,
    pub sync: &'a SyncState,
    pub originals: Option<Originals>,
    /// The search in images.
    pub sights: Sights,
    /// The system can find similar images and words.
    pub has_eyes: bool,
    /// The size of the model for descriptions, if the system can run it.
    pub model: Option<u64>,
    /// The model was here, and the user turned it off.
    pub deleted: bool,
    /// The check of the offline copy.
    pub care: &'a Care,
    pub places: &'a Places,
    pub limits: Limits,
    /// The Unix time.
    pub now: u64,
    /// The size of the local data, in bytes.
    pub storage: Option<u64>,
    pub folder: &'a Path,
    /// The look for new versions, if this app can do it.
    pub updates: Option<Updates>,
}

pub fn plural(count: usize, name: &str) -> String {
    let end = if count == 1 { "" } else { "s" };
    format!("{count} {name}{end}")
}

/// The state of the offline copy, in words.
pub fn status(sync: &SyncState) -> String {
    match sync {
        SyncState::Off => "The copy is off.".into(),
        SyncState::On => "Ashlar will check your channels.".into(),
        SyncState::Copies {
            part: Part::Blocks,
            done,
            total,
            ..
        } => format!("{done} of {}", plural(*total, "block")),
        SyncState::Copies { done, total, .. } => {
            format!(
                "The blocks are complete. {done} of {}",
                plural(*total, "file")
            )
        }
        SyncState::Done(Missing {
            channels: 0,
            images: 0,
            files: 0,
        }) => "The copy is complete.".into(),
        SyncState::Done(Missing {
            channels,
            images,
            files,
        }) => {
            let missing = [(channels, "channel"), (images, "image"), (files, "file")];
            let missing = missing.iter().filter(|(count, _)| **count > 0);
            let missing: Vec<_> = missing.map(|(count, name)| plural(**count, name)).collect();
            format!(
                "The copy is complete, except for {} that Are.na did not give.",
                missing.join(", ")
            )
        }
        SyncState::Failed(error) => {
            let error = error.to_string();
            let error = error.trim_end_matches('.');
            format!("{error}. Ashlar tries again in 5 minutes.")
        }
    }
}

/// The state of the offline copy at the bottom of the sidebar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mark {
    pub status: SharedString,
    /// The length of the progress line, in percent.
    pub part: Option<u8>,
    /// The channel that Ashlar copies now. Without it, the line stands still.
    pub slug: Option<Arc<str>>,
}

impl Mark {
    /// The mark after `self`. When the copy fails, its line stays.
    pub fn next(&self, sync: &SyncState) -> Self {
        match sync {
            SyncState::Off | SyncState::On => Self::default(),
            SyncState::Copies {
                part,
                done,
                total,
                slug,
            } => {
                let what = match part {
                    Part::Blocks => "Copy",
                    Part::Files => "Files",
                };
                let part = (done * 100 / (*total).max(1)).min(100) as u8;
                Self {
                    status: format!("{what} {part} %").into(),
                    part: Some(part),
                    slug: Some(slug.clone()),
                }
            }
            SyncState::Done(_) => Self {
                status: "Offline copy".into(),
                ..Self::default()
            },
            SyncState::Failed(_) => Self {
                status: "Copy waits".into(),
                part: self.part,
                slug: None,
            },
        }
    }
}

pub fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1e6;
    match megabytes {
        ..0.95 => format!("{:.0} KB", (megabytes * 1000.0).ceil()),
        ..9.95 => format!("{megabytes:.1} MB"),
        ..999.5 => format!("{megabytes:.0} MB"),
        _ => format!("{:.1} GB", megabytes / 1000.0),
    }
}

/// The number of megabytes, for a text such as "86 of 197 MB".
pub fn megabytes(bytes: u64) -> u64 {
    (bytes + 500_000) / 1_000_000
}

impl Settings<'_> {
    pub fn show(self, theme: &Theme) -> AnyElement {
        let signed_in = self.account.is_some();
        let in_images = (self.has_eyes || self.model.is_some()).then(|| self.images(theme));
        let account = match self.account {
            Some(name) => line(
                name,
                button("settings-sign-out", "Sign out", theme)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(SignOut), cx)),
            ),
            None => line(
                "You are not signed in.",
                button("settings-sign-in", "Sign in", theme)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(SignIn), cx)),
            ),
        };
        let has_copy = *self.sync != SyncState::Off;
        let care = has_copy.then(|| {
            div()
                .id("check")
                .anchor_scroll(Some(self.places.check.clone()))
                .child(self.care.show(self.sync, self.sights.paused, theme))
        });
        let folder = self.folder.display().to_string();
        let storage = self.storage.map_or_else(|| "…".into(), size);
        let data = line(
            format!("{storage} on this computer"),
            button("show-folder", "Show the folder", theme)
                .debug_selector(|| "show-folder".into())
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowDataFolder), cx)),
        );
        let page = div()
            .w_full()
            .max_w(px(560.0))
            .flex()
            .flex_col()
            .gap_8()
            .child(div().text_size(px(20.0)).child("Settings"))
            .child(section("Account", theme).child(account))
            .child(server(&self.limits, self.now, theme))
            .child(
                section("Grid", theme)
                    .child(switch(
                        "play",
                        self.plays,
                        "Always play moving images",
                        || Box::new(TogglePlay),
                        theme,
                    ))
                    .child(note(
                        if self.still {
                            "GIFs do not move now, because your system asks for less movement."
                        } else {
                            "GIFs move in the grid, not only when you open them. This needs more \
                             power."
                        },
                        theme,
                    )),
            )
            .when(signed_in, |page| {
                page.child(connections(self.silent, theme))
                    .child(offline(self.sync, self.originals, theme))
                    .children(care)
                    .children(in_images)
            })
            .child(
                section("Local data", theme)
                    .child(data)
                    .child(note(folder, theme))
                    .child(note("A sign-out deletes all local data.", theme)),
            )
            .child(versions(self.updates, self.now, theme));
        div()
            .id("settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.places.page)
            .flex()
            // The page keeps its full height. If not, there is nothing to scroll.
            .items_start()
            .justify_center()
            .px_6()
            .py_8()
            .text_size(px(13.0))
            .child(page)
            .into_any_element()
    }
}

pub fn section(title: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().text_color(theme.text_muted).child(title))
        .child(div().h(px(1.0)).bg(theme.line))
}

pub fn line(text: impl Into<SharedString>, control: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_4()
        .child(div().flex_1().min_w_0().truncate().child(text.into()))
        .child(control)
}

pub fn note(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div().text_color(theme.text_muted).child(text.into())
}

fn switch(
    id: &'static str,
    on: bool,
    label: &'static str,
    action: fn() -> Box<dyn Action>,
    theme: &Theme,
) -> impl IntoElement + use<> {
    div()
        .id(id)
        .debug_selector(|| id.into())
        .flex()
        .items_center()
        .gap_3()
        .cursor_pointer()
        .on_click(move |_, window, cx| window.dispatch_action(action(), cx))
        .child(tick(on, theme))
        .child(label)
}

/// The box that shows if something is on.
pub fn tick(on: bool, theme: &Theme) -> gpui::Div {
    let mark = div().size(px(8.0)).when(on, |mark| mark.bg(theme.text));
    div()
        .flex_none()
        .size(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(theme.line_hover)
        .child(mark)
}

/// The plan and the limits of Are.na.
fn server(limits: &Limits, now: u64, theme: &Theme) -> gpui::Div {
    let row = |name: &'static str, value: String| line(name, value).text_color(theme.text_muted);
    let part = |name, limit: Option<Limit>| {
        let limit = limit?;
        let color = match limit.left(now) {
            0 => theme.text,
            _ => theme.text_muted,
        };
        Some(line(name, left(limit, now)).text_color(color))
    };
    let knows_changes = limits.changes.is_some() || limits.changes_in_hour.is_some();
    let changes = (limits.reads.is_some() && !knows_changes)
        .then(|| row("Changes", "known after your next change".into()));
    let plan = limits.plan.as_deref().map(plan);
    let rows = div()
        .flex()
        .flex_col()
        .gap_1()
        .children(plan.map(|plan| row("Plan", plan)))
        .children(part("Requests in a minute", limits.reads))
        .children(part("Changes in a minute", limits.changes))
        .children(part("Changes in an hour", limits.changes_in_hour))
        .children(changes)
        .children(
            limits
                .problem
                .as_ref()
                .map(|problem| row("Last error", trouble(problem, now))),
        );
    let show = button("show-activity", "Show the requests", theme)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleActivity), cx));
    section("Are.na", theme)
        .child(rows)
        .child(note(
            "Are.na limits the requests of each account, and other apps with your account use the \
             same limits. The numbers are from its last answer.",
            theme,
        ))
        .child(div().flex().child(show))
}

/// "118 of 120 left, all again in 42 s"
pub fn left(limit: Limit, now: u64) -> String {
    let left = format!("{} of {} left", limit.left(now), limit.all);
    match limit.wait(now) {
        Some(wait) => format!("{left}, all again in {}", short(wait)),
        None => left,
    }
}

fn plan(name: &str) -> String {
    let mut letters = name.chars();
    match name {
        // Are.na gave it another name.
        "supporter" => "Plus Plus".into(),
        _ => letters
            .next()
            .map(|first| first.to_uppercase().chain(letters).collect())
            .unwrap_or_default(),
    }
}

/// A time such as "42 s" or "3 min".
pub fn short(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        3600..86400 => format!("{} h", seconds / 3600),
        _ => plural(seconds as usize / 86400, "day"),
    }
}

fn trouble(problem: &Problem, now: u64) -> String {
    let text = match problem.status {
        None => "no answer".into(),
        Some(401) => "it did not accept the token".into(),
        Some(403) => "no access".into(),
        Some(404) => "not found".into(),
        Some(429) => "too many requests".into(),
        Some(status) => format!("error {status}"),
    };
    format!("{text}, {} ago", short(now.saturating_sub(problem.at)))
}

fn connections(silent: bool, theme: &Theme) -> gpui::Div {
    section("Connections", theme)
        .child(switch(
            "feed",
            !silent,
            "Show my connections in the feed",
            || Box::new(ToggleSilent),
            theme,
        ))
        .child(note(
            "The people who follow you see when you connect a block to a public or closed channel. \
             This is the normal way of Are.na.",
            theme,
        ))
}

/// This version, and the look for a new one.
fn versions(updates: Option<Updates>, now: u64, theme: &Theme) -> gpui::Div {
    let name = format!("Ashlar {}", version::NUMBER);
    let details = note(version::details(), theme);
    let section = section("Version", theme);
    let Some(updates) = updates else {
        return section.child(name).child(details);
    };
    let check = button("check-updates", "Check now", theme)
        .debug_selector(|| "check-updates".into())
        .on_click(|_, window, cx| window.dispatch_action(Box::new(CheckForUpdates), cx));
    section
        .child(line(name, check))
        .child(details)
        .child(switch(
            "updates",
            updates.looks,
            "Look for new versions",
            || Box::new(ToggleUpdates),
            theme,
        ))
        .child(note(
            format!(
                "Ashlar asks GitHub one time in a day, and sends nothing about you. {}",
                last_look(updates.last, now)
            ),
            theme,
        ))
}

fn last_look(last: Option<u64>, now: u64) -> String {
    match last {
        Some(last) => format!("The last time was {} ago.", short(now.saturating_sub(last))),
        None => "It did not look yet.".into(),
    }
}

/// How much the original images and files are.
fn amount(originals: Option<Originals>) -> String {
    match originals {
        Some(Originals {
            complete: true,
            files,
            bytes,
            ..
        }) => format!("About {} for {}.", size(bytes), plural(files, "file")),
        _ => "The size shows here when all blocks are copied.".into(),
    }
}

fn offline(sync: &SyncState, originals: Option<Originals>, theme: &Theme) -> gpui::Div {
    let on = *sync != SyncState::Off;
    let files = switch(
        "originals",
        originals.is_some_and(|originals| originals.on),
        "Also copy original images and files",
        || Box::new(ToggleOriginals),
        theme,
    );
    let files = div()
        .pt_3()
        .flex()
        .flex_col()
        .gap_2()
        .child(files)
        .child(note(
            format!(
                "Normal files, such as JPG and PDF, in one folder for each channel. {}",
                amount(originals)
            ),
            theme,
        ));
    section("Offline copy", theme)
        .child(switch(
            "sync",
            on,
            "Keep my channels on this computer",
            || Box::new(ToggleSync),
            theme,
        ))
        .child(note(
            "Ashlar copies all blocks of your own channels, with their full text and data, and the \
             images of the grid. It works slowly while the app is open. After the first time, it \
             copies only what changed.",
            theme,
        ))
        .when(on, |section| section.child(status(sync)))
        .when_some(progress(sync), |section, part| {
            section.child(bar(part, theme))
        })
        .when(on, |section| section.child(files))
}

pub fn bar(part: f32, theme: &Theme) -> gpui::Div {
    div()
        .h(px(3.0))
        .bg(theme.line)
        .child(div().h_full().w(relative(part)).bg(theme.text))
}

/// How far the search in images is, in words.
pub fn looks(progress: Progress) -> String {
    let Progress { done, total } = progress;
    if total == 0 {
        "No images are on this computer yet.".into()
    } else if done < total {
        format!("{done} of {}", plural(total, "image"))
    } else {
        format!("Ready for {}", plural(total, "image"))
    }
}

/// The time that the first pass still needs.
fn time_left(seconds: u64) -> String {
    match seconds {
        0..90 => "about a minute left".into(),
        90..5400 => format!("about {} minutes left", (seconds + 30) / 60),
        _ => format!("about {} hours left", (seconds + 1800) / 3600),
    }
}

/// A computer that needs more time than this is slow for the model.
const SLOW: u64 = 3600;

/// The search for what the images show, and its model.
fn scenes(sights: Sights, bytes: u64, deleted: bool, has_copy: bool, theme: &Theme) -> gpui::Div {
    let part = |done: u64, total: u64| bar(done as f32 / total.max(1) as f32, theme);
    let small = |id: &'static str, name: &'static str, action: fn() -> Box<dyn Action>| {
        button(id, name, theme)
            .debug_selector(|| id.into())
            .on_click(move |_, window, cx| window.dispatch_action(action(), cx))
    };
    let again = |name| small("fetch-model", name, || Box::new(FetchModel));
    let off = |name| small("stop-scenes", name, || Box::new(ToggleScenes));
    let Model { step, done, total } = sights.model;
    let (here, all) = (megabytes(done), megabytes(total));
    let block = div().flex().flex_col().gap_2();
    let state = sights.scenes.map(|progress| match step {
        Step::Off | Step::Loads => block
            .child(part(done, total))
            .child(line(format!("{here} of {all} MB"), off("Cancel"))),
        Step::NoConnection => block.child(part(done, total)).child(line(
            format!("No connection. {here} of {all} MB are here."),
            again("Continue"),
        )),
        Step::NoSpace(free) => {
            let (needs, free) = (megabytes(total - done), megabytes(free));
            let text = format!("This needs {needs} MB, but only {free} MB are free.");
            block.child(line(text, again("Try again")))
        }
        Step::Broken => block.child(line(
            "The model does not work. Ashlar can download it again.",
            again("Try again"),
        )),
        Step::Ready if progress.done < progress.total => {
            let name = if sights.paused { "Continue" } else { "Pause" };
            let pause = small("pause-scenes", name, || Box::new(PauseSights));
            let left = sights.left.filter(|_| !sights.paused);
            let slow = left.is_some_and(|left| left >= SLOW);
            let left = left.map(|left| format!(", {}", time_left(left)));
            let text = looks(progress) + &left.unwrap_or_default();
            let control = div().flex().gap_2().child(pause);
            let control = control.children(slow.then(|| off("Turn off")));
            block
                .child(part(progress.done as u64, progress.total as u64))
                .child(line(text, control))
                .child(note(
                    if slow {
                        "This computer needs more time than most. You can search now."
                    } else {
                        "You can search now."
                    },
                    theme,
                ))
        }
        Step::Ready => block.child(looks(progress)).child(note(
            format!("The model uses {all} MB on this computer."),
            theme,
        )),
    });
    let text = if deleted && sights.scenes.is_none() {
        "Ashlar deleted the model and what it found. You can turn it on again at any time.".into()
    } else {
        format!(
            "Search for “a foggy concrete staircase”. Ashlar downloads a small AI model once \
             ({} MB). Then the model must look at each image. This can take some minutes, and \
             you can search during that time.",
            megabytes(bytes)
        )
    };
    let which = if has_copy {
        "Only for offline images. Your offline copy is on, so it saves the images of all your \
         channels for this."
    } else {
        "Only for offline images: now these are the images that you saw in Ashlar. For the images \
         of all your channels, turn on the offline copy."
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(switch(
            "scenes",
            sights.scenes.is_some(),
            "Find images by description",
            || Box::new(ToggleScenes),
            theme,
        ))
        .child(note(text, theme))
        .child(note(which, theme))
        .children(state)
}

impl Settings<'_> {
    fn images(&self, theme: &Theme) -> gpui::Div {
        let has_copy = *self.sync != SyncState::Off;
        // The search with a description says this itself.
        let some = if !has_copy && self.model.is_none() {
            " It works for the images that are on this computer: the offline copy gets all of them."
        } else {
            ""
        };
        let model = if self.model.is_some() {
            " Ashlar uses the network only to download the model."
        } else {
            ""
        };
        let scenes = |bytes| scenes(self.sights, bytes, self.deleted, has_copy, theme);
        let scenes = self.model.map(scenes);
        let has_scenes = scenes.is_some();
        let text = format!(
            "All of this happens on this computer. Your images do not go to the \
             network.{model}{some}"
        );
        section("Search in images", theme)
            .children(scenes)
            .when(self.has_eyes, |section| {
                section.child(system(self.sights, theme).when(has_scenes, |part| part.pt_3()))
            })
            .child(note(text, theme).pt_3())
    }
}

/// What the system finds in images without a model.
fn system(sights: Sights, theme: &Theme) -> gpui::Div {
    let state = |id: &'static str, progress: Progress| {
        let works = progress.done < progress.total;
        let part = progress.done as f32 / progress.total.max(1) as f32;
        let name = if sights.paused { "Continue" } else { "Pause" };
        let pause = button(id, name, theme)
            .debug_selector(|| id.into())
            .on_click(|_, window, cx| window.dispatch_action(Box::new(PauseSights), cx));
        let status = div().child(looks(progress));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(works, |state| {
                state
                    .child(bar(part, theme))
                    .child(line(looks(progress), pause))
            })
            .when(!works, |state| state.child(status))
    };
    let alike = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(switch(
            "alike",
            sights.alike.is_some(),
            "Find similar images",
            || Box::new(ToggleAlike),
            theme,
        ))
        .child(note(
            "Adds “More like this” to each image, and finds images that look alike.",
            theme,
        ))
        .children(sights.alike.map(|progress| state("pause-alike", progress)));
    let words = div()
        .pt_3()
        .flex()
        .flex_col()
        .gap_2()
        .child(switch(
            "words",
            sights.words.is_some(),
            "Read the words in images",
            || Box::new(ToggleWords),
            theme,
        ))
        .child(note(
            "Finds the words on posters, book pages and screenshots.",
            theme,
        ))
        .children(sights.words.map(|progress| state("pause-words", progress)));
    div().flex().flex_col().gap_2().child(alike).child(words)
}

fn progress(sync: &SyncState) -> Option<f32> {
    match sync {
        SyncState::Copies { done, total, .. } => Some(*done as f32 / (*total).max(1) as f32),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ashlar_core::api::Error;

    #[test]
    fn the_status_tells_what_is_missing() {
        let done = |channels, images, files| {
            status(&SyncState::Done(Missing {
                channels,
                images,
                files,
            }))
        };
        assert_eq!(done(0, 0, 0), "The copy is complete.");
        assert!(done(0, 1, 0).contains("except for 1 image that"));
        assert!(done(2, 3, 1).contains("except for 2 channels, 3 images, 1 file that"));
        let copies = SyncState::Copies {
            part: Part::Blocks,
            done: 50,
            total: 200,
            slug: "a".into(),
        };
        assert_eq!(status(&copies), "50 of 200 blocks");
    }

    #[test]
    fn the_settings_say_when_ashlar_looked_for_a_new_version() {
        assert_eq!(last_look(None, 9000), "It did not look yet.");
        assert_eq!(last_look(Some(1800), 9000), "The last time was 2 h ago.");
        // The clock of the computer can go back.
        assert_eq!(last_look(Some(9100), 9000), "The last time was 0 s ago.");
    }

    #[test]
    fn the_mark_keeps_its_line_when_the_copy_fails() {
        let copies = SyncState::Copies {
            part: Part::Blocks,
            done: 50,
            total: 200,
            slug: "a".into(),
        };
        let mark = Mark::default().next(&SyncState::On);
        assert_eq!(mark, Mark::default());
        let mark = mark.next(&copies);
        assert_eq!((&*mark.status, mark.part), ("Copy 25 %", Some(25)));
        assert_eq!(mark.slug.as_deref(), Some("a"));
        let mark = mark.next(&SyncState::Failed(Error::RateLimited));
        assert_eq!((&*mark.status, mark.part), ("Copy waits", Some(25)));
        assert_eq!(mark.slug, None);
        let mark = mark.next(&SyncState::Done(Missing::default()));
        assert_eq!((&*mark.status, mark.part), ("Offline copy", None));
    }

    #[test]
    fn the_progress_of_the_search_in_images() {
        let looks = |done, total| looks(Progress { done, total });
        assert_eq!(looks(0, 0), "No images are on this computer yet.");
        assert_eq!(looks(412, 1200), "412 of 1200 images");
        assert_eq!(looks(1, 1), "Ready for 1 image");
    }

    #[test]
    fn the_limits_and_the_last_error_in_words() {
        assert_eq!(
            (plan("free"), plan("supporter")),
            ("Free".into(), "Plus Plus".into())
        );
        let times = [9, 150, 7300, 90_000].map(short);
        assert_eq!(times, ["9 s", "2 min", "2 h", "1 day"]);
        let problem = |status| trouble(&Problem { at: 100, status }, 130);
        assert_eq!(problem(None), "no answer, 30 s ago");
        assert_eq!(problem(Some(502)), "error 502, 30 s ago");
        assert_eq!(left(Limit::default(), 0), "0 of 0 left");
    }

    #[test]
    fn sizes() {
        assert_eq!(size(12_300_000), "12 MB");
        assert_eq!(size(1_840_000), "1.8 MB");
        assert_eq!((&*size(300), &*size(0)), ("1 KB", "0 KB"));
        assert_eq!(size(1_250_000_000), "1.2 GB");
    }
}

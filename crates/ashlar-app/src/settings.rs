//! The settings page, in place of the grid.

use std::path::Path;
use std::sync::Arc;

use ashlar_core::{Missing, Originals, Part, Progress, Sights, SyncState};
use gpui::{
    Action, AnyElement, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
    relative,
};

use crate::browser::{
    PauseSights, ShowDataFolder, SignIn, SignOut, ToggleAlike, ToggleOriginals, TogglePlay,
    ToggleSync, ToggleWords, button,
};
use crate::theme::Theme;

/// What the page shows.
pub struct Settings<'a> {
    /// The name of the user, if there is a sign-in.
    pub account: Option<SharedString>,
    /// The images in the grid move.
    pub plays: bool,
    /// The system asks for less movement.
    pub still: bool,
    pub sync: &'a SyncState,
    pub originals: Option<Originals>,
    /// The search in images, if the system can do it.
    pub sights: Option<Sights>,
    /// The size of the local data, in bytes.
    pub storage: Option<u64>,
    pub folder: &'a Path,
}

fn plural(count: usize, name: &str) -> String {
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

impl Settings<'_> {
    pub fn show(self, theme: &Theme) -> AnyElement {
        let signed_in = self.account.is_some();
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
        let folder = self.folder.display().to_string();
        let storage = self.storage.map_or_else(|| "…".into(), size);
        let data = line(
            format!("{storage} on this computer"),
            button("show-folder", "Show the folder", theme)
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
                page.child(offline(self.sync, self.originals, theme))
                    .children(self.sights.map(|sights| images(sights, self.sync, theme)))
            })
            .child(
                section("Local data", theme)
                    .child(data)
                    .child(note(folder, theme))
                    .child(note("A sign-out deletes all local data.", theme)),
            );
        div()
            .id("settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .px_6()
            .py_8()
            .text_size(px(13.0))
            .child(page)
            .into_any_element()
    }
}

fn section(title: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().text_color(theme.text_muted).child(title))
        .child(div().h(px(1.0)).bg(theme.line))
}

fn line(text: impl Into<SharedString>, control: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_4()
        .child(div().flex_1().min_w_0().truncate().child(text.into()))
        .child(control)
}

fn note(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div().text_color(theme.text_muted).child(text.into())
}

fn switch(
    id: &'static str,
    on: bool,
    label: &'static str,
    action: fn() -> Box<dyn Action>,
    theme: &Theme,
) -> impl IntoElement + use<> {
    let mark = div().size(px(8.0)).when(on, |mark| mark.bg(theme.text));
    let square = div()
        .flex_none()
        .size(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(theme.line_hover)
        .child(mark);
    div()
        .id(id)
        .debug_selector(|| id.into())
        .flex()
        .items_center()
        .gap_3()
        .cursor_pointer()
        .on_click(move |_, window, cx| window.dispatch_action(action(), cx))
        .child(square)
        .child(label)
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

fn bar(part: f32, theme: &Theme) -> gpui::Div {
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

fn images(sights: Sights, sync: &SyncState, theme: &Theme) -> gpui::Div {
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
    let some = if *sync == SyncState::Off {
        " It works for the images that are on this computer: the offline copy gets all of them."
    } else {
        ""
    };
    section("Search in images", theme)
        .child(alike)
        .child(words)
        .child(
            note(
                format!("All of this happens on your Mac. Nothing goes to the network.{some}"),
                theme,
            )
            .pt_3(),
        )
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
    fn sizes() {
        assert_eq!(size(12_300_000), "12 MB");
        assert_eq!(size(1_840_000), "1.8 MB");
        assert_eq!((&*size(300), &*size(0)), ("1 KB", "0 KB"));
        assert_eq!(size(1_250_000_000), "1.2 GB");
    }
}

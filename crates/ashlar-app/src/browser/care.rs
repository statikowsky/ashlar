//! The check of the local data, in the settings: what is here, what is
//! missing, and the button that gets it again.

use ashlar_core::{Checkup, Progress, Report, Sight, Sights, SyncState, links};
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Point, ScrollAnchor, ScrollHandle, Styled,
    Window, div, prelude::*,
};

use super::{Browser, CheckData, RepairData, button};
use crate::settings::{bar, line, note, plural, section};
use crate::theme::Theme;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Repair {
    #[default]
    No,
    /// The offline copy gets the missing data.
    Works,
    Done,
}

#[derive(Clone, Debug, Default)]
pub struct Care {
    /// The check works, and the last one stays on the screen.
    checks: bool,
    progress: Option<Progress>,
    report: Option<Report>,
    repair: Repair,
}

/// The place of the check in the settings, which can be below the edge.
pub struct Places {
    pub page: ScrollHandle,
    pub check: ScrollAnchor,
    /// The user asked for the check, so it must be on the screen.
    goes_to_check: bool,
}

impl Default for Places {
    fn default() -> Self {
        let page = ScrollHandle::new();
        let check = ScrollAnchor::for_handle(page.clone());
        Self {
            page,
            check,
            goes_to_check: false,
        }
    }
}

impl Browser {
    pub fn check_data(&mut self, _: &CheckData, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open {
            self.care.repair = Repair::No;
            return self.look_at_data(cx);
        }
        // This also starts the check.
        self.open_settings(&super::OpenSettings, window, cx);
        self.places.goes_to_check = true;
    }

    /// The settings show the check in this frame, thus its place is known in
    /// the next one.
    pub(super) fn go_to_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sync != SyncState::Off && self.places.goes_to_check {
            // The result makes the page longer: then it can scroll further.
            self.places.goes_to_check = self.care.report.is_none();
            cx.on_next_frame(window, |this, window, cx| {
                this.places.check.scroll_to(window, cx);
                cx.on_next_frame(window, |_, _, cx| cx.notify());
            });
        }
    }

    /// The settings have all numbers, for a picture.
    pub(super) fn has_numbers(&self) -> bool {
        let copies = !self.engine.sync_is_on()
            || self.originals.is_some() && self.care.report.is_some() && !self.care.checks;
        let is_calm = self.care.repair != Repair::Works && !self.places.goes_to_check;
        self.storage.is_some() && copies && is_calm
    }

    pub(super) fn repair_data(&mut self, _: &RepairData, _: &mut Window, cx: &mut Context<Self>) {
        let can_repair = self.care.can_repair(&self.sync);
        if self.settings_open && can_repair {
            self.care.repair = Repair::Works;
            self.engine.repair_data();
            cx.notify();
        }
    }

    /// The settings are open now: the last report can be old.
    pub(super) fn begin_care(&mut self, cx: &mut Context<Self>) {
        self.care = Care::default();
        self.places.page.set_offset(Point::default());
        self.places.goes_to_check = false;
        self.look_at_data(cx);
    }

    fn look_at_data(&mut self, cx: &mut Context<Self>) {
        // Without the offline copy, nothing must be here.
        if self.settings_open && self.engine.sync_is_on() {
            self.care.checks = true;
            self.engine.check_data();
        }
        cx.notify();
    }

    pub(super) fn take_checkup(&mut self, checkup: Checkup) {
        match checkup {
            Checkup::Works(progress) => self.care.progress = Some(progress),
            Checkup::Done(report) => {
                (self.care.checks, self.care.progress) = (false, None);
                self.care.report = Some(report);
            }
        }
    }

    /// The copy did a pass, or it cannot work now.
    pub(super) fn care_for_sync(&mut self, sync: &SyncState, cx: &mut Context<Self>) {
        let works = self.care.repair == Repair::Works;
        match sync {
            SyncState::Done(_) => {
                if works {
                    self.care.repair = Repair::Done;
                }
                self.look_at_data(cx);
            }
            SyncState::Off | SyncState::Failed(_) if works => self.care.repair = Repair::No,
            _ => {}
        }
    }

    /// The search in images is ready, or the user changed its options.
    pub(super) fn care_for_sights(&mut self, old: Sights, cx: &mut Context<Self>) {
        let ready =
            |sights: &Sights| Sight::ALL.map(|sight| sights.get(sight).map(Progress::is_complete));
        if ready(&old) != ready(&self.sights) {
            self.look_at_data(cx);
        }
    }
}

impl Care {
    fn can_repair(&self, sync: &SyncState) -> bool {
        let has_gaps = self.report.as_ref().is_some_and(Report::has_gaps);
        let copies = matches!(sync, SyncState::Copies { .. });
        has_gaps && !copies && self.repair != Repair::Works
    }

    /// The result in one sentence.
    fn verdict(&self, sync: &SyncState, paused: bool) -> &'static str {
        let Some(report) = &self.report else {
            return "Ashlar looks at your data.";
        };
        let copies = matches!(sync, SyncState::Copies { .. });
        match self.repair {
            _ if report.broken => {
                "The database is damaged. Sign out and sign in again to make a new copy."
            }
            Repair::Works => "Ashlar gets the missing data again.",
            _ if copies => "The offline copy is not complete yet.",
            Repair::Done if report.has_gaps() => "Are.na did not give all of the missing data.",
            _ if report.has_gaps() => "Some data is missing.",
            _ if report.is_behind() && paused => "The search in images is paused.",
            _ if report.is_behind() => "The search in images is not ready for all images.",
            _ => "Everything is here and ready.",
        }
    }

    pub fn show(&self, sync: &SyncState, paused: bool, theme: &Theme) -> impl IntoElement + use<> {
        let control = match self.can_repair(sync) {
            true => button("repair-data", "Repair", theme)
                .debug_selector(|| "repair-data".into())
                .on_click(|_, window, cx| window.dispatch_action(Box::new(RepairData), cx)),
            false => button("check-data", "Check again", theme)
                .debug_selector(|| "check-data".into())
                .on_click(|_, window, cx| window.dispatch_action(Box::new(CheckData), cx)),
        };
        let part = self.progress.filter(|_| self.checks);
        let part = part.map(|it| it.done as f32 / it.total.max(1) as f32);
        section("Check of the local data", theme)
            .child(line(self.verdict(sync, paused), control))
            .children(part.map(|part| bar(part, theme)))
            .children(self.report.as_ref().map(|report| table(report, theme)))
    }
}

fn table(report: &Report, theme: &Theme) -> AnyElement {
    let rows = [
        ("Channels", Some(report.channels)),
        ("Blocks", Some(report.blocks)),
        ("Images of the grid", Some(report.images)),
        ("Original images and files", report.files),
        ("Search by description", report.scenes),
        ("Similar images", report.alike),
        ("Words in images", report.words),
    ];
    let rows = rows.into_iter().filter_map(|(name, part)| {
        let part = part?;
        let color = match part.is_complete() {
            true => theme.text_muted,
            false => theme.text,
        };
        let count = format!("{} of {}", part.done, part.total);
        Some(line(name, count).text_color(color))
    });
    let failed = report.failed.first().map(|&id| {
        let blocks = plural(report.failed.len(), "block");
        let open = button("open-failed", "Open on Are.na", theme)
            .on_click(move |_, _, cx| cx.open_url(&links::block_url(id)));
        line(format!("Are.na could not make {blocks}."), open)
    });
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(rows)
        .children(
            notes(report)
                .into_iter()
                .map(|text| note(text, theme).pt_1()),
        )
        .children(failed)
        .into_any_element()
}

fn notes(report: &Report) -> Vec<String> {
    let waiting = (report.waiting > 0).then(|| {
        let blocks = plural(report.waiting, "block");
        format!("Are.na still makes {blocks}. The offline copy gets the rest later.")
    });
    let changed = (report.changed > 0).then(|| {
        let files = plural(report.changed, "original file");
        let (have, them) = match report.changed {
            1 => ("has", "it"),
            _ => ("have", "them"),
        };
        format!(
            "{files} {have} another size than on Are.na. This is normal if you changed {them}. A \
             repair does not touch {them}."
        )
    });
    waiting.into_iter().chain(changed).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ashlar_core::Missing;

    fn part(done: usize, total: usize) -> Progress {
        Progress { done, total }
    }

    #[test]
    fn the_verdict_has_one_sentence() {
        let done = SyncState::Done(Missing::default());
        let good = Report {
            blocks: part(9, 9),
            words: Some(part(4, 4)),
            ..Report::default()
        };
        let care = |report: Report, repair| Care {
            report: Some(report),
            repair,
            ..Care::default()
        };
        let say = |report: &Report, repair| care(report.clone(), repair).verdict(&done, false);
        assert_eq!(say(&good, Repair::No), "Everything is here and ready.");
        assert_eq!(say(&good, Repair::Done), "Everything is here and ready.");
        let words = Some(part(3, 4));
        let behind = Report {
            words,
            ..good.clone()
        };
        assert!(say(&behind, Repair::No).contains("not ready for all"));
        let paused = care(behind, Repair::No).verdict(&done, true);
        assert!(paused.contains("paused"));
        let gaps = Report {
            blocks: part(8, 9),
            ..good.clone()
        };
        assert_eq!(say(&gaps, Repair::No), "Some data is missing.");
        assert!(say(&gaps, Repair::Done).starts_with("Are.na did not give"));
        let broken = true;
        assert!(say(&Report { broken, ..good }, Repair::No).contains("damaged"));
    }

    #[test]
    fn the_notes_tell_what_a_repair_does_not_do() {
        assert!(notes(&Report::default()).is_empty());
        let report = Report {
            changed: 1,
            waiting: 2,
            ..Report::default()
        };
        let notes = notes(&report);
        assert!(notes[0].starts_with("Are.na still makes 2 blocks."));
        assert!(notes[1].starts_with("1 original file has another size"));
    }
}

#[cfg(all(test, feature = "shots"))]
mod ui_tests {
    use super::super::tests::{give, sign_in, window};
    use super::super::{Event, OpenSettings};
    use super::*;
    use ashlar_core::Missing;
    use gpui::TestAppContext;

    #[gpui::test]
    fn the_settings_repair_the_local_data(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        cx.dispatch_action(OpenSettings);
        cx.run_until_parked();
        // Without an offline copy there is nothing to check.
        assert!(cx.debug_bounds("check-data").is_none());
        let done = || Event::Sync(SyncState::Done(Missing::default()));
        give(&browser, done(), cx);
        assert!(cx.debug_bounds("check-data").is_some());
        let report = |done| {
            let images = Progress { done, total: 4 };
            Event::Checkup(Checkup::Done(Report {
                images,
                ..Report::default()
            }))
        };
        give(&browser, report(4), cx);
        assert!(cx.debug_bounds("repair-data").is_none());
        give(&browser, report(3), cx);
        assert!(cx.debug_bounds("repair-data").is_some());
        cx.dispatch_action(RepairData);
        let state = |cx: &mut gpui::VisualTestContext| browser.read_with(cx, |b, _| b.care.repair);
        assert_eq!(state(cx), Repair::Works);
        assert!(cx.debug_bounds("repair-data").is_none());
        give(&browser, done(), cx);
        assert_eq!(state(cx), Repair::Done);
        // The button stays for a second try.
        assert!(cx.debug_bounds("repair-data").is_some());
        // Another visit starts again.
        cx.simulate_keystrokes("escape");
        cx.dispatch_action(OpenSettings);
        assert_eq!(state(cx), Repair::No);
    }
}

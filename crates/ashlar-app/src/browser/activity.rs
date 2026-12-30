//! The panel with the last requests to Are.na and their answers. It stays
//! over the grid, so that the user can work and look at it.

use std::ops::Range;
use std::time::Duration;

use ashlar_core::{Call, Outcome};
use gpui::{
    Context, IntoElement, MouseButton, ParentElement, Styled, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};

use super::{Browser, ToggleActivity, unix_time};
use crate::scrollbar::Scrollbar;
use crate::settings::{left, short};
use crate::theme::Theme;
use crate::tools::{self, tool};

const ROW: f32 = 22.0;
const HEIGHT: f32 = 300.0;
const WIDTH: f32 = 600.0;

#[derive(Default)]
pub struct Activity {
    /// The images and files too.
    files: bool,
    calls: Vec<Call>,
    scroll: UniformListScrollHandle,
    scrollbar: Scrollbar,
}

impl Browser {
    pub fn toggle_activity(&mut self, _: &ToggleActivity, _: &mut Window, cx: &mut Context<Self>) {
        self.activity = match self.activity {
            Some(_) => None,
            None => Some(Activity::default()),
        };
        self.engine.watch_calls(self.activity.is_some());
        self.read_calls();
        cx.notify();
    }

    pub(super) fn read_calls(&mut self) {
        if let Some(activity) = &mut self.activity {
            activity.calls = self.engine.calls(activity.files);
        }
    }

    pub(super) fn activity(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let activity = self.activity.as_ref()?;
        let now = unix_time();
        let reads = self.engine.limits().reads;
        let reads = reads.map(|limit| left(limit, now));
        let (id, rows_theme) = (cx.entity_id(), *theme);
        let list = uniform_list(
            "calls",
            activity.calls.len(),
            cx.processor(move |this, rows: Range<usize>, _, _| {
                let calls = this.activity.as_ref().map(|activity| &activity.calls);
                let calls = calls.and_then(|calls| calls.get(rows));
                let calls = calls.unwrap_or_default().iter();
                calls
                    .map(|call| row(call, now, &rows_theme))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&activity.scroll);
        let base = activity.scroll.0.borrow().base_handle.clone();
        let scrollbar = activity.scrollbar.show(base, None, id, theme);
        let files = tool("activity-files", tools::PICTURE, activity.files, theme)
            .tooltip(tools::tip("Images and files too"))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(activity) = &mut this.activity {
                    activity.files = !activity.files;
                }
                this.read_calls();
                cx.notify();
            }));
        let close = tool("activity-close", tools::CLOSE, false, theme)
            .tooltip(tools::tip("Close"))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleActivity), cx));
        let header = div()
            .flex_none()
            .h(px(36.0))
            .pl_3()
            .pr_1()
            .flex()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(theme.line)
            .child(div().flex_1().child("Requests to Are.na"))
            .children(reads.map(|reads| {
                let reads = div().text_color(theme.text_muted).child(reads);
                reads.pr_2()
            }))
            .child(files)
            .child(close);
        let empty = activity.calls.is_empty().then(|| {
            let text = "No requests since the start";
            div().p_3().text_color(theme.text_muted).child(text)
        });
        let panel = div()
            .debug_selector(|| "activity".into())
            .occlude()
            .w_full()
            .max_w(px(WIDTH))
            .h(px(HEIGHT))
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_1()
            .border_color(theme.line_hover)
            .text_size(px(12.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .children(empty)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .child(list.size_full())
                    .child(scrollbar),
            );
        Some(
            div()
                .absolute()
                .bottom_2()
                .right_2()
                .left_2()
                .flex()
                .justify_end()
                .child(panel),
        )
    }
}

fn row(call: &Call, now: u64, theme: &Theme) -> impl IntoElement + use<> {
    let color = match call.outcome {
        Outcome::Waits => theme.text,
        outcome if outcome.is_problem() => theme.text,
        _ => theme.text_muted,
    };
    let (result, time) = outcome(call.outcome);
    let cell = |width: f32| div().flex_none().w(px(width));
    div()
        .h(px(ROW))
        .w_full()
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .text_color(color)
        .child(cell(44.0).child(short(now.saturating_sub(call.at))))
        .child(cell(52.0).child(call.method))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(call.what.to_string()),
        )
        .child(cell(92.0).text_right().child(result))
        .child(cell(56.0).text_right().child(time))
}

/// The answer and its time, in words.
fn outcome(outcome: Outcome) -> (String, String) {
    let time = |time: Duration| match time.as_millis() {
        time @ 0..10_000 => format!("{time} ms"),
        time => format!("{} s", time / 1000),
    };
    match outcome {
        Outcome::Waits => ("…".into(), String::new()),
        Outcome::Lost(after) => ("no answer".into(), time(after)),
        Outcome::Answer(status, after) => {
            let text = match status {
                200..=299 => "OK".into(),
                // The local page is still correct.
                304 => "not changed".into(),
                _ => status.to_string(),
            };
            (text, time(after))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_in_words() {
        let after = Duration::from_millis;
        let say = |it| {
            let (text, time) = outcome(it);
            format!("{text}|{time}")
        };
        assert_eq!(say(Outcome::Waits), "…|");
        assert_eq!(say(Outcome::Answer(201, after(132))), "OK|132 ms");
        assert_eq!(say(Outcome::Answer(304, after(9))), "not changed|9 ms");
        assert_eq!(say(Outcome::Answer(429, after(9))), "429|9 ms");
        assert_eq!(say(Outcome::Lost(after(20_100))), "no answer|20 s");
    }
}

#[cfg(all(test, feature = "shots"))]
mod ui_tests {
    use super::super::tests::{paste, sign_in, window};
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    #[gpui::test]
    fn the_panel_shows_the_requests(cx: &mut TestAppContext) {
        let (browser, cx) = window(cx);
        sign_in(&browser, cx);
        paste("some-channel", cx);
        assert!(cx.debug_bounds("activity").is_none());
        cx.dispatch_action(ToggleActivity);
        assert!(cx.debug_bounds("activity").is_some());
        let files = |cx: &mut VisualTestContext| {
            browser.read_with(cx, |b, _| b.activity.as_ref().map(|it| it.files))
        };
        assert_eq!(files(cx), Some(false));
        let click = |name: &'static str, cx: &mut VisualTestContext| {
            let at = cx.debug_bounds(name).unwrap().center();
            cx.simulate_click(at, Modifiers::default());
        };
        click("activity-files", cx);
        assert_eq!(files(cx), Some(true));
        click("activity-close", cx);
        assert_eq!(files(cx), None);
        assert!(cx.debug_bounds("activity").is_none());
    }
}

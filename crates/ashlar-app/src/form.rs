//! The panel with the fields of a channel or a block. It stays open until the
//! server has the change, so that a long text is not lost.

use std::rc::Rc;
use std::sync::Arc;

use ashlar_core::{Fields, Texts, Visibility};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, MouseButton,
    ParentElement, Render, SharedString, Styled, Window, actions, div, prelude::*, px,
};

use crate::browser::button;
use crate::field::{Changed, Field};
use crate::palette::{Run, board, veil};
use crate::picker::{
    ENTER, NextVisibility, PreviousVisibility, key, next_visibility, visibilities,
};
use crate::theme::Theme;
use crate::tools::{key_for, tip};

actions!(form, [Save, SaveMore, NextField, PreviousField]);

/// The height of a line of text.
const LINE: f32 = 19.0;
/// The height of the panel without its largest field, and the space around it.
const OTHERS: f32 = 450.0;

pub enum Answer {
    Save,
    /// The user wants to select the channels for the new text.
    More,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Title,
    Description,
    Text,
    /// The user types the name of the channel again, to delete it.
    Name,
}

struct Part {
    what: What,
    field: Entity<Field>,
    /// The number of lines that show.
    rows: usize,
    /// The text on the server. Nothing while Ashlar does not know it: then the
    /// user cannot change it.
    old: Option<String>,
    /// The server did not give the text.
    lost: bool,
}

impl Part {
    fn label(&self) -> &'static str {
        match self.what {
            What::Title => "Title",
            What::Description => "Description",
            What::Text => "Text",
            What::Name => "Type the name of the channel",
        }
    }

    /// The new text, if it is another one.
    fn change(&self, cx: &App) -> Option<String> {
        let text = self.field.read(cx).text();
        let text = match self.what {
            What::Title | What::Name => text.trim(),
            What::Description | What::Text => text,
        };
        let is_new = self.old.as_ref().is_some_and(|old| old != text);
        is_new.then(|| text.to_owned())
    }
}

#[derive(Default)]
enum State {
    #[default]
    Ready,
    /// The server has no answer yet.
    Waits,
    /// This item is not the user's.
    Locked,
}

pub struct Form {
    title: SharedString,
    verb: &'static str,
    warning: Option<SharedString>,
    parts: Vec<Part>,
    /// Who can see the channel: on the server, and in the panel.
    visibility: Option<(Visibility, Visibility)>,
    choice: FocusHandle,
    /// The name that the user must type.
    name: Option<Arc<str>>,
    state: State,
    note: Option<SharedString>,
    /// The user pressed Esc one time.
    leaves: bool,
    /// The user can select more channels.
    has_more: bool,
}

impl EventEmitter<Answer> for Form {}

impl Focusable for Form {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        let part = self.parts.iter().find(|part| part.old.is_some());
        part.map_or(self.choice.clone(), |part| part.field.focus_handle(cx))
    }
}

/// White space at the ends, or two times, is not a part of a name.
fn same(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

impl Form {
    pub fn new(title: String, verb: &'static str, cx: &mut Context<Self>) -> Self {
        Self {
            title: title.into(),
            verb,
            warning: None,
            parts: Vec::new(),
            visibility: None,
            choice: cx.focus_handle(),
            name: None,
            state: State::default(),
            note: None,
            leaves: false,
            has_more: false,
        }
    }

    pub fn with_more(mut self) -> Self {
        self.has_more = true;
        self
    }

    /// Adds a field. Without a text, it waits for [`Form::fill`].
    pub fn with(
        mut self,
        what: What,
        rows: usize,
        text: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| {
            let mut field = match rows {
                1 => Field::new("", cx),
                _ => Field::with_lines("", cx),
            };
            field.put(text.unwrap_or_default());
            field
        });
        cx.subscribe(&field, |this, _, _: &Changed, cx| {
            (this.note, this.leaves) = (None, false);
            cx.notify();
        })
        .detach();
        // The field can write the text in another way.
        let old = text.map(|_| field.read(cx).text().to_owned());
        self.parts.push(Part {
            what,
            field,
            rows,
            old,
            lost: false,
        });
        self
    }

    /// `old` is nothing for a new channel, which is private at first.
    pub fn with_visibility(mut self, old: Option<Visibility>) -> Self {
        let now = old.unwrap_or(Visibility::Private);
        self.visibility = Some((now, now));
        self
    }

    /// The user must type this name before anything happens.
    pub fn with_name(mut self, name: Arc<str>, warning: String, cx: &mut Context<Self>) -> Self {
        (self.name, self.warning) = (Some(name), Some(warning.into()));
        self.with(What::Name, 1, Some(""), cx)
    }

    /// Shows the texts of the server. What the user typed before them stays.
    pub fn fill(&mut self, texts: Texts, cx: &mut Context<Self>) {
        for part in &mut self.parts {
            let text = match part.what {
                What::Title => texts.title.as_str(),
                What::Description => texts.description.as_str(),
                What::Text => texts.text.as_deref().unwrap_or_default(),
                What::Name => continue,
            };
            let typed = part.change(cx);
            part.old = Some(part.field.update(cx, |field, cx| {
                let now = field.text().to_owned();
                field.put(text);
                let old = field.text().to_owned();
                if typed.is_some() {
                    field.put(&now);
                }
                cx.notify();
                old
            }));
        }
        if !texts.is_own {
            self.state = State::Locked;
            self.note = Some("Only its owner can change this".into());
        }
        cx.notify();
    }

    /// The server did not give the texts. The user can change the others.
    pub fn lose(&mut self, reason: &str, cx: &mut Context<Self>) {
        for part in &mut self.parts {
            part.lost = part.old.is_none();
        }
        self.note = Some(format!("Not all texts are here: {reason}").into());
        cx.notify();
    }

    /// The texts that the user did not change are `None`.
    pub fn fields(&self, cx: &App) -> Fields {
        let mut fields = Fields::default();
        for part in &self.parts {
            match part.what {
                What::Title => fields.title = part.change(cx),
                What::Description => fields.description = part.change(cx),
                What::Text => fields.text = part.change(cx),
                What::Name => {}
            }
        }
        let visibility = self.visibility.filter(|(old, now)| old != now);
        fields.visibility = visibility.map(|(_, now)| now);
        fields
    }

    pub fn visibility(&self) -> Visibility {
        self.visibility.map_or(Visibility::Private, |(_, now)| now)
    }

    /// Nothing is missing, and the server does not work on the change now.
    fn can_save(&self, cx: &App) -> bool {
        let text = |what| {
            let part = self.parts.iter().find(|part| part.what == what);
            part.filter(|part| part.old.is_some())
                .map(|part| part.field.read(cx).text())
        };
        // Only a channel has a choice of who can see it.
        let needs_title = self.visibility.is_some();
        let named = self.name.as_ref();
        matches!(self.state, State::Ready)
            && named.is_none_or(|name| same(name, text(What::Name).unwrap_or_default()))
            && !(needs_title && text(What::Title).is_some_and(|text| text.trim().is_empty()))
            && text(What::Text).is_none_or(|text| !text.trim().is_empty())
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.can_save(cx) {
            cx.emit(Answer::Save);
        }
    }

    fn save_more(&mut self, cx: &mut Context<Self>) {
        if self.has_more && self.can_save(cx) {
            cx.emit(Answer::More);
        }
    }

    pub fn wait(&mut self, cx: &mut Context<Self>) {
        (self.state, self.note) = (State::Waits, None);
        cx.notify();
    }

    /// The change did not work. The user can try again.
    pub fn fail(&mut self, note: String, cx: &mut Context<Self>) {
        (self.state, self.note) = (State::Ready, Some(note.into()));
        cx.notify();
    }

    /// The user wants to close the panel. The first time, a long text with
    /// changes stays.
    pub fn can_leave(&mut self, cx: &mut Context<Self>) -> bool {
        let mut long = self.parts.iter().filter(|part| part.rows > 1);
        let has_changes = long.any(|part| part.change(cx).is_some());
        if !has_changes || self.leaves || matches!(self.state, State::Waits) {
            return true;
        }
        self.leaves = true;
        self.note = Some("Press Esc again to close without your changes".into());
        cx.notify();
        false
    }

    fn step(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let parts = self.parts.iter().filter(|part| part.old.is_some());
        let mut stops: Vec<_> = parts.map(|part| part.field.focus_handle(cx)).collect();
        stops.extend(self.visibility.map(|_| self.choice.clone()));
        let now = stops.iter().position(|stop| stop.is_focused(window));
        let next = now.map_or(0, |now| {
            (now as isize + step).rem_euclid(stops.len() as isize) as usize
        });
        if let Some(stop) = stops.get(next) {
            window.focus(stop, cx);
        }
        cx.notify();
    }

    fn see(&mut self, visibility: Visibility, cx: &mut Context<Self>) {
        if let Some((_, now)) = &mut self.visibility {
            *now = visibility;
            cx.notify();
        }
    }

    fn part(&self, part: &Part, theme: &Theme, window: &Window, cx: &App) -> impl IntoElement {
        let focus = part.field.focus_handle(cx);
        let line = match focus.is_focused(window) {
            true => theme.line_hover,
            false => theme.line,
        };
        let id = match part.what {
            What::Title => "form-title",
            What::Description => "form-description",
            What::Text => "form-text",
            What::Name => "form-name",
        };
        // A large field is smaller in a small window.
        let space = (window.viewport_size().height.as_f32() - OTHERS) / LINE;
        let rows = part.rows.min((space as usize).max(4));
        let height = px(LINE * rows as f32);
        let body = div().h(height).w_full();
        let body = match part.old {
            Some(_) => body.child(part.field.clone()),
            None => body.text_color(theme.text_muted).child(match part.lost {
                true => "Not here",
                false => "Loading…",
            }),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label(part.label(), theme))
            .child(
                div()
                    .id(id)
                    .debug_selector(|| id.into())
                    .px_2()
                    .py(px(5.0))
                    .border_1()
                    .border_color(line)
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.focus(&focus, cx);
                    })
                    .child(body),
            )
    }

    fn choice(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (_, now) = self.visibility?;
        let this = cx.weak_entity();
        let choose = move |visibility, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.see(visibility, cx));
        };
        let text = match now {
            Visibility::Public => "Everybody can see it, and add blocks to it.",
            Visibility::Closed => {
                "Everybody can see it. Only you and its collaborators can add blocks."
            }
            Visibility::Private => "Only you and its collaborators can see it.",
        };
        let has_keys = self.choice.is_focused(window);
        let color = if has_keys {
            theme.text
        } else {
            theme.text_muted
        };
        Some(
            div()
                .key_context("Choice")
                .track_focus(&self.choice)
                .on_action(cx.listener(move |this, _: &NextVisibility, _, cx| {
                    this.see(next_visibility(now, 1), cx);
                }))
                .on_action(cx.listener(move |this, _: &PreviousVisibility, _, cx| {
                    this.see(next_visibility(now, -1), cx);
                }))
                .flex()
                .flex_col()
                .gap_1()
                .child(label("Who can see it", theme).text_color(color))
                .child(visibilities(now, theme, Rc::new(choose)))
                .child(label(text, theme)),
        )
    }
}

fn label(text: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .text_size(px(11.0))
        .text_color(theme.text_muted)
        .child(text)
}

impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let can_save = self.can_save(cx);
        let is_long = self.parts.iter().any(|part| part.rows > 1);
        let save = match is_long {
            true => key_for(&Save, cx).unwrap_or_default(),
            false => ENTER.into(),
        };
        let note = match self.state {
            State::Waits => Some("Are.na saves it now…".into()),
            State::Ready | State::Locked => self.note.clone(),
        };
        let keys = note.is_none();
        let foot = div()
            .flex()
            .items_center()
            .gap_5()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(theme.line)
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .when(keys, |foot| {
                foot.child(key(save, self.verb, &theme))
                    .child(key("Esc", "Cancel", &theme))
                    .child(div().flex_1())
            })
            .children(note.map(|note| {
                div()
                    .debug_selector(|| "form-note".into())
                    .flex_1()
                    .min_w_0()
                    .text_color(theme.text)
                    .child(note)
            }))
            .children(self.has_more.then(|| {
                button("more", "More channels…", &theme)
                    .debug_selector(|| "form-more".into())
                    .when(!can_save, |button| button.opacity(0.5).cursor_default())
                    .when_some(key_for(&SaveMore, cx), |button, key| {
                        button.tooltip(tip(format!("Add to more channels ({key})")))
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.save_more(cx)))
            }))
            .child(
                button("save", self.verb, &theme)
                    .debug_selector(|| "save".into())
                    .when(can_save, |button| button.text_color(theme.text))
                    .when(!can_save, |button| button.opacity(0.5).cursor_default())
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            );
        let warning = self.warning.clone();
        let warning = warning.map(|text| div().line_height(px(LINE)).child(text));
        let parts = self.parts.iter();
        let parts: Vec<_> = parts
            .map(|part| self.part(part, &theme, window, cx).into_any_element())
            .collect();
        let choice = self.choice(&theme, window, cx);
        let panel = board("form", &theme)
            .debug_selector(|| "form".into())
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(theme.line)
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .line_height(px(LINE))
                    .children(warning)
                    .children(parts)
                    .children(choice),
            )
            .child(foot);
        veil()
            .key_context("Palette Form")
            .on_action(cx.listener(|this, _: &Run, _, cx| this.save(cx)))
            .on_action(cx.listener(|this, _: &Save, _, cx| this.save(cx)))
            .on_action(cx.listener(|this, _: &SaveMore, _, cx| this.save_more(cx)))
            .on_action(cx.listener(|this, _: &NextField, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousField, window, cx| {
                this.step(-1, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.can_leave(cx) {
                        cx.emit(Answer::Cancel);
                    }
                }),
            )
            .child(panel)
    }
}

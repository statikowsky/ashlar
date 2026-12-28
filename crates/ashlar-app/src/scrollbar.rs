//! A scrollbar for a list: it shows how long the list is and where the
//! screen is in it. Drag the thumb, or press on the track to jump there.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    DispatchPhase, EntityId, HitboxBehavior, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ScrollHandle, Styled, UniformListScrollHandle, canvas, fill,
    point, px, size,
};

use crate::theme::Theme;

/// The strip that reacts to the mouse. The thumb is narrower.
pub const WIDTH: f32 = 14.0;
const THUMB: f32 = 6.0;
const THUMB_HOVER: f32 = 8.0;
/// A thumb must stay large enough to take, also in a very long channel.
const MIN_LENGTH: f32 = 32.0;

#[derive(Default)]
struct State {
    /// The distance from the start of the thumb to the mouse, in a drag.
    grab: Cell<Option<f32>>,
    hover: Cell<bool>,
}

#[derive(Clone, Default)]
pub struct Scrollbar(Rc<State>);

/// The lengths of one scrollbar, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Track {
    /// The visible part of the list; the track has the same length.
    view: f32,
    /// The largest scroll position.
    max: f32,
}

impl Track {
    fn thumb_length(self) -> f32 {
        let part = self.view / (self.view + self.max);
        (self.view * part).max(MIN_LENGTH).min(self.view)
    }

    /// The start of the thumb at the scroll position `scroll`.
    fn thumb_start(self, scroll: f32) -> f32 {
        (self.view - self.thumb_length()) * (scroll / self.max).clamp(0.0, 1.0)
    }

    /// The scroll position that puts the start of the thumb at `start`.
    fn scroll_at(self, start: f32) -> f32 {
        let free = self.view - self.thumb_length();
        if free <= 0.0 {
            0.0
        } else {
            self.max * (start / free).clamp(0.0, 1.0)
        }
    }
}

fn scroll_of(list: &ScrollHandle) -> f32 {
    -list.offset().y.as_f32()
}

fn set_scroll(list: &ScrollHandle, scroll: f32) {
    list.set_offset(point(list.offset().x, px(-scroll)));
}

impl Scrollbar {
    pub fn is_dragging(&self) -> bool {
        self.0.grab.get().is_some()
    }

    /// The scrollbar at the right edge of the parent, which must be
    /// `relative`. `max` is the largest scroll position, if the
    /// list does not know it, and `view` is the view to draw again after a change.
    pub fn show(
        &self,
        list: &UniformListScrollHandle,
        max: Option<f32>,
        view: EntityId,
        theme: &Theme,
    ) -> impl IntoElement + use<> {
        let list = list.0.borrow().base_handle.clone();
        let (state, theme) = (self.0.clone(), *theme);
        let place = canvas(
            |bounds, window, _| {
                window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll)
            },
            move |bounds, hitbox, window, _| {
                let track = Track {
                    view: bounds.size.height.as_f32(),
                    max: max.unwrap_or_else(|| list.max_offset().y.as_f32().abs()),
                };
                if track.max < 1.0 {
                    state.grab.set(None);
                    return;
                }
                let hover = hitbox.is_hovered(window) || state.grab.get().is_some();
                state.hover.set(hover);
                let width = if hover { THUMB_HOVER } else { THUMB };
                let left = bounds.right() - px((WIDTH + width) / 2.0);
                let start = bounds.top() + px(track.thumb_start(scroll_of(&list)));
                let thumb = gpui::Bounds::new(
                    point(left, start),
                    size(px(width), px(track.thumb_length())),
                );
                window.paint_quad(fill(
                    thumb,
                    if hover {
                        theme.scroll_hover
                    } else {
                        theme.scroll
                    },
                ));

                let top = bounds.top();
                window.on_mouse_event({
                    let (state, list, hitbox) = (state.clone(), list.clone(), hitbox.clone());
                    move |event: &MouseDownEvent, phase, window, cx| {
                        let ours = phase == DispatchPhase::Bubble && hitbox.is_hovered(window);
                        if !ours || event.button != MouseButton::Left {
                            return;
                        }
                        let mouse = (event.position.y - top).as_f32();
                        let start = track.thumb_start(scroll_of(&list));
                        let on_thumb = (start..start + track.thumb_length()).contains(&mouse);
                        let grab = if on_thumb {
                            mouse - start
                        } else {
                            track.thumb_length() / 2.0
                        };
                        state.grab.set(Some(grab));
                        set_scroll(&list, track.scroll_at(mouse - grab));
                        cx.stop_propagation();
                        cx.notify(view);
                    }
                });
                window.on_mouse_event({
                    let state = state.clone();
                    move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        match state.grab.get() {
                            Some(grab) if event.pressed_button == Some(MouseButton::Left) => {
                                let mouse = (event.position.y - top).as_f32();
                                set_scroll(&list, track.scroll_at(mouse - grab));
                                cx.stop_propagation();
                                cx.notify(view);
                            }
                            // The button went up outside the window.
                            Some(_) => {
                                state.grab.set(None);
                                cx.notify(view);
                            }
                            None if hitbox.is_hovered(window) != state.hover.get() => {
                                cx.notify(view)
                            }
                            None => {}
                        }
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && state.grab.take().is_some() {
                        cx.stop_propagation();
                        cx.notify(view);
                    }
                });
            },
        );
        place.absolute().top_0().right_0().bottom_0().w(px(WIDTH))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_shows_the_part_and_the_position() {
        // A quarter of the list is visible.
        let track = Track {
            view: 800.0,
            max: 2400.0,
        };
        assert_eq!(track.thumb_length(), 200.0);
        assert_eq!(
            (track.thumb_start(0.0), track.thumb_start(2400.0)),
            (0.0, 600.0)
        );
        assert_eq!(
            (track.scroll_at(300.0), track.scroll_at(9999.0)),
            (1200.0, 2400.0)
        );
        assert_eq!(track.scroll_at(-5.0), 0.0);
    }

    #[test]
    fn a_very_long_list_keeps_a_thumb_that_the_mouse_can_take() {
        let track = Track {
            view: 800.0,
            max: 3_000_000.0,
        };
        assert_eq!(track.thumb_length(), MIN_LENGTH);
        let scroll = track.scroll_at(track.thumb_start(1_234_567.0));
        assert!((scroll - 1_234_567.0).abs() < 10.0);
        // A window that is lower than the smallest thumb.
        assert_eq!(
            Track {
                view: 20.0,
                max: 100.0
            }
            .scroll_at(5.0),
            0.0
        );
    }
}

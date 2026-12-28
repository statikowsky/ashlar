//! The slider for the size of the blocks. Drag the thumb, or press on the
//! track to go there.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, DispatchPhase, HitboxBehavior, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Styled, canvas, fill, point, px, size,
};

use crate::theme::Theme;

pub const WIDTH: f32 = 112.0;
const HEIGHT: f32 = 28.0;
const THUMB: f32 = 12.0;

/// What the mouse does with the slider.
pub enum Slide {
    /// From 0 at the left to 1 at the right.
    To(f32),
    End,
}

/// The distance from the center of the thumb to the mouse, in a drag.
#[derive(Clone, Default)]
pub struct Slider(Rc<Cell<Option<f32>>>);

impl Slider {
    pub fn show<F: Fn(Slide, &mut App) + 'static>(
        &self,
        part: f32,
        on_slide: F,
        theme: &Theme,
    ) -> impl IntoElement + use<F> {
        let (grab, theme, on_slide) = (self.0.clone(), *theme, Rc::new(on_slide));
        let place = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let start = bounds.left() + px(THUMB / 2.0);
                let length = bounds.size.width.as_f32() - THUMB;
                let middle = bounds.top() + bounds.size.height / 2.0;
                let center = length * part;
                window.paint_quad(fill(
                    Bounds::new(point(start, middle - px(1.0)), size(px(length), px(2.0))),
                    theme.scroll,
                ));
                let hover = hitbox.is_hovered(window) || grab.get().is_some();
                let thumb = Bounds::new(
                    point(start + px(center - THUMB / 2.0), middle - px(THUMB / 2.0)),
                    size(px(THUMB), px(THUMB)),
                );
                let color = if hover {
                    theme.text
                } else {
                    theme.scroll_hover
                };
                window.paint_quad(fill(thumb, color).corner_radii(px(THUMB / 2.0)));

                window.on_mouse_event({
                    let (grab, on_slide, hitbox) = (grab.clone(), on_slide.clone(), hitbox.clone());
                    move |event: &MouseDownEvent, phase, window, cx| {
                        let ours = phase == DispatchPhase::Bubble && hitbox.is_hovered(window);
                        if !ours || event.button != MouseButton::Left {
                            return;
                        }
                        let mouse = (event.position.x - start).as_f32();
                        let on_thumb = (mouse - center).abs() <= THUMB / 2.0;
                        let offset = if on_thumb { mouse - center } else { 0.0 };
                        grab.set(Some(offset));
                        on_slide(Slide::To((mouse - offset) / length), cx);
                        cx.stop_propagation();
                    }
                });
                window.on_mouse_event({
                    let (grab, on_slide) = (grab.clone(), on_slide.clone());
                    move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        match grab.get() {
                            Some(offset) if event.pressed_button == Some(MouseButton::Left) => {
                                let mouse = (event.position.x - start).as_f32();
                                on_slide(Slide::To((mouse - offset) / length), cx);
                                cx.stop_propagation();
                            }
                            // The button went up outside the window.
                            Some(_) => {
                                grab.set(None);
                                on_slide(Slide::End, cx);
                            }
                            None if hitbox.is_hovered(window) != hover => window.refresh(),
                            None => {}
                        }
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && grab.take().is_some() {
                        on_slide(Slide::End, cx);
                        cx.stop_propagation();
                    }
                });
            },
        );
        place.w(px(WIDTH)).h(px(HEIGHT)).cursor_pointer()
    }
}

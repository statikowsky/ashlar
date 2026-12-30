//! Where the window is: the app starts at the place and with the size that the
//! user gave to it before.

use ashlar_core::WindowPlace;
use gpui::{App, Bounds, DisplayId, Pixels, Window, WindowBounds, point, px, size};

/// The size of the first window.
const WIDTH: f32 = 1280.0;
const HEIGHT: f32 = 840.0;
pub const MIN_WIDTH: f32 = 360.0;
pub const MIN_HEIGHT: f32 = 320.0;

/// This part of the title bar must be on the screen, or the user cannot move
/// the window.
const GRIP: f32 = 120.0;
const TITLE: f32 = 40.0;

/// The place of the window now. A window in full screen gives the place that
/// it has without that.
pub fn of(window: &Window, cx: &App) -> WindowPlace {
    let (bounds, is_maximized) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) | WindowBounds::Fullscreen(bounds) => (bounds, false),
        WindowBounds::Maximized(bounds) => (bounds, true),
    };
    let display = window.display(cx);
    WindowPlace {
        x: bounds.origin.x.as_f32(),
        y: bounds.origin.y.as_f32(),
        width: bounds.size.width.as_f32(),
        height: bounds.size.height.as_f32(),
        is_maximized,
        display: display.and_then(|display| Some(display.uuid().ok()?.to_string())),
    }
}

/// Where the window opens: at the saved place, if it is on a screen that is
/// there now.
pub fn start(saved: Option<&WindowPlace>, cx: &App) -> (WindowBounds, Option<DisplayId>) {
    let Some(place) = saved else {
        let normal = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
        return (WindowBounds::Windowed(normal), None);
    };
    let displays = cx.displays();
    let same = displays.iter().find(|display| {
        let id = display.uuid().ok().map(|id| id.to_string());
        id.is_some() && id == place.display
    });
    let display = same.cloned().or_else(|| cx.primary_display());
    let id = display.as_ref().map(|display| display.id());
    let screen = display.map(|display| display.visible_bounds());
    let bounds = match screen {
        Some(screen) => fit(place, screen, same.is_some()),
        None => Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx),
    };
    let bounds = match place.is_maximized {
        true => WindowBounds::Maximized(bounds),
        false => WindowBounds::Windowed(bounds),
    };
    (bounds, id)
}

/// The window on this screen. It goes to the middle when the user could not
/// reach it at its old place, or when that was on another screen.
fn fit(place: &WindowPlace, screen: Bounds<Pixels>, is_same: bool) -> Bounds<Pixels> {
    let (left, top) = (screen.origin.x.as_f32(), screen.origin.y.as_f32());
    let (wide, high) = (screen.size.width.as_f32(), screen.size.height.as_f32());
    // The screen can have another resolution now.
    let width = place.width.min(wide).max(MIN_WIDTH);
    let height = place.height.min(high).max(MIN_HEIGHT);
    let shows = place.x + width >= left + GRIP
        && place.x <= left + wide - GRIP
        // The numbers of the system are not exact.
        && place.y >= top - 1.0
        && place.y <= top + high - TITLE;
    let (x, y) = if is_same && shows {
        (place.x, place.y)
    } else {
        (left + (wide - width) / 2.0, top + (high - height) / 2.0)
    };
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fitted(place: [f32; 4], is_same: bool) -> [f32; 4] {
        let [x, y, width, height] = place;
        let place = WindowPlace {
            x,
            y,
            width,
            height,
            is_maximized: false,
            display: None,
        };
        // The menu bar is above the screen.
        let screen = Bounds::new(point(px(0.0), px(30.0)), size(px(1500.0), px(900.0)));
        let bounds = fit(&place, screen, is_same);
        let (at, size) = (bounds.origin, bounds.size);
        [at.x, at.y, size.width, size.height].map(|it| it.as_f32())
    }

    #[test]
    fn the_window_comes_back_to_its_place() {
        let place = [100.0, 50.0, 1000.0, 700.0];
        assert_eq!(fitted(place, true), place);
        // A part of it can be out of the screen.
        let place = [-800.0, 400.0, 1000.0, 700.0];
        assert_eq!(fitted(place, true), place);
    }

    #[test]
    fn the_user_can_always_reach_the_window() {
        let middle = [250.0, 130.0, 1000.0, 700.0];
        // Its screen is not there now.
        assert_eq!(fitted([100.0, 50.0, 1000.0, 700.0], false), middle);
        // The title bar is out of the screen, on each side.
        for (x, y) in [(-950.0, 50.0), (1450.0, 50.0), (100.0, 0.0), (100.0, 920.0)] {
            assert_eq!(fitted([x, y, 1000.0, 700.0], true), middle);
        }
        // A smaller screen, and numbers that make no sense.
        let all = [0.0, 30.0, 1500.0, 900.0];
        assert_eq!(fitted([0.0, 30.0, 3000.0, 2000.0], true), all);
        assert_eq!(fitted([0.0, 30.0, 0.0, 0.0], true)[2..], [360.0, 320.0]);
    }
}

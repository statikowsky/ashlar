//! The place of the image in the block view, and how the user looks at it:
//! the size and the position. This file is only the math.

/// A place in the window, in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn center(self) -> (f32, f32) {
        (self.left + self.width / 2.0, self.top + self.height / 2.0)
    }

    pub fn inset(self, by: f32) -> Self {
        Self {
            left: self.left + by,
            top: self.top + by,
            width: (self.width - 2.0 * by).max(1.0),
            height: (self.height - 2.0 * by).max(1.0),
        }
    }

    /// The place between this one (0) and `other` (1).
    pub fn between(self, other: Self, part: f32) -> Self {
        Self {
            left: mix(self.left, other.left, part),
            top: mix(self.top, other.top, part),
            width: mix(self.width, other.width, part),
            height: mix(self.height, other.height, part),
        }
    }

    /// The largest place in the middle for an image of this size. A small
    /// image keeps its size.
    pub fn fit(self, (width, height): (f32, f32)) -> Self {
        let scale = (self.width / width).min(self.height / height).min(1.0);
        let (width, height) = (width * scale, height * scale);
        let (x, y) = self.center();
        Self {
            left: x - width / 2.0,
            top: y - height / 2.0,
            width,
            height,
        }
    }
}

pub fn mix(from: f32, to: f32, part: f32) -> f32 {
    from + (to - from) * part
}

/// Fast at the start and slow at the end, from 0 to 1.
pub fn ease(part: f32) -> f32 {
    1.0 - (1.0 - part.clamp(0.0, 1.0)).powi(3)
}

/// How large the image is, and how far it moved from the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// 1 is the size that fits in the window.
    pub scale: f32,
    x: f32,
    y: f32,
}

impl Look {
    pub const REST: Self = Self {
        scale: 1.0,
        x: 0.0,
        y: 0.0,
    };

    /// The place of an image that has the place `fit` at rest.
    pub fn place(self, fit: Rect) -> Rect {
        let (width, height) = (fit.width * self.scale, fit.height * self.scale);
        let (x, y) = fit.center();
        Rect {
            left: x + self.x - width / 2.0,
            top: y + self.y - height / 2.0,
            width,
            height,
        }
    }

    /// Changes the size. The point `at` of the image stays below the mouse.
    /// `actual` is the scale that shows all pixels of the image.
    pub fn zoomed(self, factor: f32, at: (f32, f32), actual: f32, area: Rect, fit: Rect) -> Self {
        let scale = (self.scale * factor).clamp(1.0, (actual * 2.0).max(4.0));
        let factor = scale / self.scale;
        let (x, y) = fit.center();
        let look = Self {
            scale,
            x: (at.0 - x) * (1.0 - factor) + self.x * factor,
            y: (at.1 - y) * (1.0 - factor) + self.y * factor,
        };
        look.moved(0.0, 0.0, area, fit)
    }

    /// Moves the image. It has no empty space at a side where it is larger
    /// than the window.
    pub fn moved(self, x: f32, y: f32, area: Rect, fit: Rect) -> Self {
        let free = |image: f32, area: f32| ((image * self.scale - area) / 2.0).max(0.0);
        // The middle of `fit` is the middle of `area`.
        let (free_x, free_y) = (free(fit.width, area.width), free(fit.height, area.height));
        Self {
            x: (self.x + x).clamp(-free_x, free_x),
            y: (self.y + y).clamp(-free_y, free_y),
            ..self
        }
    }

    /// The look after a double click: the image at rest, or all its pixels.
    pub fn toggled(self, at: (f32, f32), actual: f32, area: Rect, fit: Rect) -> Self {
        if self.scale > 1.0 {
            Self::REST
        } else {
            self.zoomed(actual.clamp(2.0, 4.0), at, actual, area, fit)
        }
    }

    pub fn between(self, other: Self, part: f32) -> Self {
        Self {
            scale: mix(self.scale, other.scale, part),
            x: mix(self.x, other.x, part),
            y: mix(self.y, other.y, part),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        left: 0.0,
        top: 48.0,
        width: 1000.0,
        height: 600.0,
    };

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn a_large_image_fits_and_a_small_one_keeps_its_size() {
        let fit = AREA.fit((4000.0, 1000.0));
        assert_eq!((fit.width, fit.height), (1000.0, 250.0));
        assert_eq!(fit.center(), AREA.center());
        let fit = AREA.fit((100.0, 50.0));
        assert_eq!((fit.width, fit.height), (100.0, 50.0));
        assert_eq!(fit.center(), AREA.center());
    }

    #[test]
    fn the_point_below_the_mouse_stays() {
        let fit = AREA.fit((4000.0, 3000.0));
        let at = (400.0, 300.0);
        let part = |place: Rect| {
            (
                (at.0 - place.left) / place.width,
                (at.1 - place.top) / place.height,
            )
        };
        let before = part(fit);
        let mut look = Look::REST;
        for _ in 0..5 {
            look = look.zoomed(1.3, at, 5.0, AREA, fit);
            let after = part(look.place(fit));
            assert!(near(before.0, after.0) && near(before.1, after.1));
        }
        assert_eq!(look.zoomed(0.01, at, 5.0, AREA, fit), Look::REST);
        assert_eq!(look.zoomed(99.0, at, 5.0, AREA, fit).scale, 10.0);
    }

    #[test]
    fn a_moved_image_covers_the_window() {
        let fit = AREA.fit((4000.0, 1000.0));
        let look = Look::REST.moved(50.0, 50.0, AREA, fit);
        assert_eq!(look, Look::REST);
        // Twice the size: 2000 × 500. It can move to the sides only.
        let look = look.zoomed(2.0, AREA.center(), 4.0, AREA, fit);
        let place = look.moved(9999.0, 9999.0, AREA, fit).place(fit);
        assert!(near(place.left, 0.0) && near(place.center().1, AREA.center().1));
        let place = look.moved(-300.0, 0.0, AREA, fit).place(fit);
        assert!(near(place.left, -800.0));
    }

    #[test]
    fn a_double_click_shows_the_pixels_and_goes_back() {
        let fit = AREA.fit((3000.0, 1800.0));
        let look = Look::REST.toggled(AREA.center(), 3.0, AREA, fit);
        assert_eq!(look.scale, 3.0);
        assert_eq!(look.toggled((1.0, 60.0), 3.0, AREA, fit), Look::REST);
        assert_eq!(Look::REST.toggled(AREA.center(), 1.0, AREA, fit).scale, 2.0);
        let half = Look::REST.between(look, 0.5);
        assert_eq!(half.scale, 2.0);
    }
}

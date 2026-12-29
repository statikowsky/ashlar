//! The math of the block grid: square cells of one size, with a caption line
//! below each. Only the visible rows cost time, at any channel size.

use std::ops::Range;

/// GPUI packs images up to this size into shared textures. A larger one costs
/// a texture of its own, so it is only for large cells.
const SHARED_THUMB_PX: u32 = 512;
/// The size of the images from the server.
const MAX_THUMB_PX: u32 = 800;
/// Thumbnail sizes are multiples of this, so that a small change of the
/// window width does not decode all images again.
const THUMB_STEP_PX: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub columns: usize,
    /// The side of a cell, in points.
    pub cell: f32,
    /// The height of the text below a cell.
    pub caption: f32,
    pub gap: f32,
}

impl Grid {
    pub fn row_height(&self) -> f32 {
        self.cell + self.caption + self.gap
    }

    pub fn rows(&self, items: usize) -> usize {
        items.div_ceil(self.columns)
    }

    pub fn row_of(&self, item: usize) -> usize {
        item / self.columns
    }

    /// The items in the rows `rows`, for a channel of `total` items.
    pub fn items(&self, rows: Range<usize>, total: usize) -> Range<usize> {
        let end = (rows.end * self.columns).min(total);
        (rows.start * self.columns).min(end)..end
    }

    /// The thumbnail size to decode for this cell, in pixels.
    pub fn thumb_px(&self, scale: f32) -> u32 {
        let side = (self.cell * scale).ceil() as u32;
        // A little too small is not visible.
        if side > SHARED_THUMB_PX / 4 * 5 {
            MAX_THUMB_PX
        } else {
            side.next_multiple_of(THUMB_STEP_PX).min(SHARED_THUMB_PX)
        }
    }
}

/// The order in which to load items: the visible ones first, then the ones
/// ahead in the scroll direction, then a few behind.
pub fn load_order(visible: Range<usize>, total: usize, down: bool) -> impl Iterator<Item = usize> {
    let screen = visible.len().max(1);
    let (ahead, behind) = if down {
        (screen * 2, screen / 2)
    } else {
        (screen / 2, screen * 2)
    };
    let below = visible.end..(visible.end + ahead).min(total);
    let above = (visible.start.saturating_sub(behind)..visible.start).rev();
    let (first, second): (
        Box<dyn Iterator<Item = usize>>,
        Box<dyn Iterator<Item = usize>>,
    ) = if down {
        (Box::new(below), Box::new(above))
    } else {
        (Box::new(above), Box::new(below))
    };
    visible.chain(first).chain(second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_items() {
        let grid = Grid {
            columns: 4,
            cell: 200.0,
            caption: 30.0,
            gap: 16.0,
        };
        assert_eq!((grid.rows(0), grid.rows(4), grid.rows(5)), (0, 1, 2));
        assert_eq!(grid.items(1..3, 10), 4..10);
        assert_eq!(grid.items(5..9, 10), 10..10);
        assert_eq!(grid.row_of(7), 1);
        assert_eq!(grid.row_height(), 246.0);
    }

    #[test]
    fn the_thumb_size_is_stepped_and_limited() {
        let grid = |cell| Grid {
            columns: 1,
            cell,
            caption: 0.0,
            gap: 0.0,
        };
        assert_eq!(grid(200.0).thumb_px(1.0), 256);
        assert_eq!(grid(200.0).thumb_px(2.0), 512);
        assert_eq!(grid(300.0).thumb_px(2.0), 512);
        assert_eq!(grid(400.0).thumb_px(2.0), 800);
    }

    #[test]
    fn the_visible_items_load_first() {
        let order: Vec<_> = load_order(4..6, 100, true).collect();
        assert_eq!(order, [4, 5, 6, 7, 8, 9, 3]);
        let order: Vec<_> = load_order(4..6, 100, false).collect();
        assert_eq!(order, [4, 5, 3, 2, 1, 0, 6]);
        assert_eq!(load_order(0..2, 2, true).count(), 2);
    }
}

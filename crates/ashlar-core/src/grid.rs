//! The math of the block grid: square cells of one size, with a caption line
//! below each. Only the visible rows cost time, at any channel size.

use std::ops::Range;

/// Thumbnails are at most this large. GPUI packs images up to 512 px into
/// shared textures; a larger one costs a texture of its own.
const MAX_THUMB_PX: u32 = 512;
/// Thumbnail sizes are multiples of this, so that a small change of the
/// window width does not decode all images again.
const THUMB_STEP_PX: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub columns: usize,
    /// The side of a cell, in points.
    pub cell: f32,
    pub gap: f32,
}

impl Grid {
    /// The grid that fills `width` with cells of at least `min_cell`.
    pub fn fit(width: f32, min_cell: f32, gap: f32) -> Self {
        let columns = (((width + gap) / (min_cell + gap)).floor() as usize).max(1);
        let cell = ((width - gap * (columns - 1) as f32) / columns as f32).max(1.0);
        Self { columns, cell, gap }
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
        ((self.cell * scale).ceil() as u32)
            .next_multiple_of(THUMB_STEP_PX)
            .min(MAX_THUMB_PX)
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
    fn the_cells_fill_the_width() {
        for width in [100.0, 640.0, 1279.0, 2560.0] {
            let grid = Grid::fit(width, 200.0, 16.0);
            let used = grid.cell * grid.columns as f32 + 16.0 * (grid.columns - 1) as f32;
            assert!((used - width).abs() < 0.01, "{width}: {used}");
            assert!(grid.cell >= 200.0 || grid.columns == 1);
        }
    }

    #[test]
    fn rows_and_items() {
        let grid = Grid {
            columns: 4,
            cell: 200.0,
            gap: 16.0,
        };
        assert_eq!((grid.rows(0), grid.rows(4), grid.rows(5)), (0, 1, 2));
        assert_eq!(grid.items(1..3, 10), 4..10);
        assert_eq!(grid.items(5..9, 10), 10..10);
        assert_eq!(grid.row_of(7), 1);
    }

    #[test]
    fn the_thumb_size_is_stepped_and_limited() {
        let grid = |cell| Grid {
            columns: 1,
            cell,
            gap: 0.0,
        };
        assert_eq!(grid(200.0).thumb_px(1.0), 256);
        assert_eq!(grid(200.0).thumb_px(2.0), 512);
        assert_eq!(grid(900.0).thumb_px(2.0), 512);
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

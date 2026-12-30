//! The math of the block grid: square cells of one size, with a caption line
//! below each. Only the visible rows cost time, at any channel size. The
//! results of a search can have groups, with a band for a title above each.

use std::ops::Range;

/// GPUI packs images up to this size into shared textures. A larger one costs
/// a texture of its own, so it is only for large cells.
const SHARED_THUMB_PX: u32 = 512;
/// The size of the images from the server.
const MAX_THUMB_PX: u32 = 800;
/// Thumbnail sizes are multiples of this, so that a small change of the
/// window width does not decode all images again.
const THUMB_STEP_PX: u32 = 128;

/// A space above the item `start`, which begins a new row. Two bands can have
/// the same start: then the first one has no items.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub start: usize,
    pub height: f32,
}

/// The bands of a list, from the top down. A channel has none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bands([Option<Band>; 3]);

impl Bands {
    pub const NONE: Self = Self([None; 3]);

    /// # Panics
    /// With more than three bands.
    pub fn push(&mut self, start: usize, height: f32) {
        let free = self.0.iter_mut().find(|band| band.is_none());
        *free.expect("a list has at most three bands") = Some(Band { start, height });
    }

    pub fn iter(&self) -> impl Iterator<Item = Band> + Clone + use<> {
        self.0.into_iter().flatten()
    }

    pub fn is_empty(&self) -> bool {
        self.0[0].is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub columns: usize,
    /// The side of a cell, in points.
    pub cell: f32,
    /// The height of the text below a cell.
    pub caption: f32,
    pub gap: f32,
    pub bands: Bands,
}

/// The rows between two bands.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    items: Range<usize>,
    /// The top edge of the first row.
    top: f32,
}

impl Grid {
    pub fn row_height(&self) -> f32 {
        self.cell + self.caption + self.gap
    }

    /// The rows of a list without bands.
    pub fn rows(&self, items: usize) -> usize {
        items.div_ceil(self.columns)
    }

    fn parts(&self, total: usize) -> impl Iterator<Item = Part> {
        let bands = self
            .bands
            .iter()
            .map(move |band| (band.start.min(total), band));
        let ends = bands.clone().map(|(start, _)| start).chain([total]);
        let starts = [(0, 0.0)].into_iter();
        let starts = starts.chain(bands.map(|(start, band)| (start, band.height)));
        let mut top = 0.0;
        starts.zip(ends).map(move |((start, height), end)| {
            top += height;
            let part = Part {
                items: start..end,
                top,
            };
            top += self.rows(end - start) as f32 * self.row_height();
            part
        })
    }

    /// The part that has the item. An item after the end is in the last part.
    fn part_of(&self, item: usize, total: usize) -> Part {
        let mut parts = self.parts(total).filter(|part| !part.items.is_empty());
        let first = parts.next().unwrap_or(Part {
            items: 0..total,
            top: 0.0,
        });
        parts
            .take_while(|part| part.items.start <= item)
            .last()
            .unwrap_or(first)
    }

    /// The top edge of the row with the item, for a list of `total` items.
    pub fn top_of(&self, item: usize, total: usize) -> f32 {
        let part = self.part_of(item, total);
        let row = item.saturating_sub(part.items.start) / self.columns;
        part.top + row as f32 * self.row_height()
    }

    pub fn column_of(&self, item: usize, total: usize) -> usize {
        item.saturating_sub(self.part_of(item, total).items.start) % self.columns
    }

    /// The items in the same row.
    pub fn row_with(&self, item: usize, total: usize) -> Range<usize> {
        let start = item - self.column_of(item, total);
        start..(start + self.columns).min(self.part_of(item, total).items.end)
    }

    /// The height of the full list.
    pub fn height(&self, total: usize) -> f32 {
        let end = |part: Part| part.top + self.rows(part.items.len()) as f32 * self.row_height();
        self.parts(total).last().map_or(0.0, end)
    }

    /// The top edge of each band.
    pub fn band_tops(&self, total: usize) -> impl Iterator<Item = f32> {
        let parts = self.parts(total).skip(1);
        let bands = self.bands.iter();
        parts.zip(bands).map(|(part, band)| part.top - band.height)
    }

    /// The first item of the row at `y`, or of the last row above it.
    pub fn row_at(&self, y: f32, total: usize) -> usize {
        let parts = self.parts(total).filter(|part| !part.items.is_empty());
        let mut first = None;
        for part in parts {
            if first.is_some() && part.top > y {
                break;
            }
            let rows = ((y - part.top).max(0.0) / self.row_height()) as usize;
            let rows = rows.min(self.rows(part.items.len()) - 1);
            first = Some(part.items.start + rows * self.columns);
        }
        first.unwrap_or(0)
    }

    /// The items in the rows that are at least in part between `top` and
    /// `bottom`.
    pub fn visible(&self, top: f32, bottom: f32, total: usize) -> Range<usize> {
        let row = self.row_height();
        let mut seen: Option<Range<usize>> = None;
        for Part { items, top: start } in self.parts(total) {
            let first = ((top - start).max(0.0) / row) as usize * self.columns;
            let last = ((bottom - start).max(0.0) / row).ceil() as usize * self.columns;
            let from = (items.start + first).min(items.end);
            let to = (items.start + last).min(items.end);
            if from < to {
                seen = Some(seen.map_or(from, |seen| seen.start)..to);
            }
        }
        seen.unwrap_or(0..0)
    }

    /// The item `rows` rows below (or above) this one. From a longer row, it
    /// can be the last item of a shorter one.
    pub fn below(&self, item: usize, rows: isize, total: usize) -> Option<usize> {
        let column = self.column_of(item, total);
        let mut item = item;
        for _ in 0..rows.unsigned_abs() {
            let row = self.row_with(item, total);
            item = match rows < 0 {
                true => row.start.checked_sub(1)?,
                false => Some(row.end).filter(|end| *end < total)?,
            };
        }
        let row = self.row_with(item, total);
        Some((row.start + column).min(row.end - 1))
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

/// The items whose images stay in the memory while the app rests: two screens
/// above and below, so also all items of [`load_order`].
pub fn near(visible: Range<usize>, total: usize) -> Range<usize> {
    let far = visible.len().max(1) * 2;
    visible.start.saturating_sub(far).min(total)..(visible.end + far).min(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRID: Grid = Grid {
        columns: 4,
        cell: 200.0,
        caption: 30.0,
        gap: 16.0,
        bands: Bands::NONE,
    };

    #[test]
    fn the_near_items_have_all_items_to_load() {
        assert_eq!(near(20..30, 100), 0..50);
        assert_eq!(near(90..100, 95), 70..95);
        assert_eq!(near(0..0, 0), 0..0);
        for (visible, down) in [(20..30, true), (20..30, false), (0..10, true)] {
            let near = near(visible.clone(), 60);
            assert!(load_order(visible, 60, down).all(|item| near.contains(&item)));
        }
    }

    #[test]
    fn rows_and_items() {
        let grid = GRID;
        assert_eq!((grid.rows(0), grid.rows(4), grid.rows(5)), (0, 1, 2));
        assert_eq!((grid.row_height(), grid.height(10)), (246.0, 738.0));
        assert_eq!((grid.top_of(7, 10), grid.column_of(7, 10)), (246.0, 3));
        assert_eq!((grid.row_at(300.0, 10), grid.row_at(9999.0, 10)), (4, 8));
        assert_eq!(grid.visible(250.0, 500.0, 10), 4..10);
        assert_eq!(grid.visible(0.0, 246.0, 10), 0..4);
        assert_eq!(grid.visible(2000.0, 3000.0, 10), 0..0);
        assert_eq!(grid.visible(0.0, 500.0, 0), 0..0);
        assert_eq!(
            (grid.below(1, 1, 10), grid.below(7, 1, 10)),
            (Some(5), Some(9))
        );
        assert_eq!((grid.below(9, 1, 10), grid.below(2, -1, 10)), (None, None));
        assert_eq!(
            (grid.below(1, 2, 10), grid.below(9, -2, 10)),
            (Some(9), Some(1))
        );
    }

    #[test]
    fn each_group_starts_on_a_new_row_below_its_band() {
        let mut grid = GRID;
        for (start, height) in [(0, 40.0), (5, 40.0), (7, 100.0)] {
            grid.bands.push(start, height);
        }
        // Rows of 4 and 1, then 2, then 3.
        let tops: Vec<_> = [0, 4, 5, 6, 7, 9].map(|item| grid.top_of(item, 10)).into();
        assert_eq!(tops, [40.0, 286.0, 572.0, 572.0, 918.0, 918.0]);
        assert_eq!(grid.band_tops(10).collect::<Vec<_>>(), [0.0, 532.0, 818.0]);
        assert_eq!(grid.height(10), 1164.0);
        let columns = [4, 5, 6, 7].map(|item| grid.column_of(item, 10));
        assert_eq!(columns, [0, 0, 1, 0]);
        assert_eq!((grid.row_with(4, 10), grid.row_with(6, 10)), (4..5, 5..7));
        // In the space of a band, it is the row above.
        let rows = [0.0, 39.0, 285.0, 286.0, 550.0, 572.0, 5000.0];
        assert_eq!(rows.map(|y| grid.row_at(y, 10)), [0, 0, 0, 4, 4, 5, 7]);
        assert_eq!(grid.visible(0.0, 200.0, 10), 0..4);
        assert_eq!(grid.visible(300.0, 600.0, 10), 4..7);
        assert_eq!(grid.visible(0.0, 5000.0, 10), 0..10);
        assert_eq!(
            (grid.below(2, 1, 10), grid.below(4, 1, 10)),
            (Some(4), Some(5))
        );
        assert_eq!(
            (grid.below(6, 1, 10), grid.below(9, -1, 10)),
            (Some(8), Some(6))
        );
        assert_eq!((grid.below(9, 1, 10), grid.below(3, -1, 10)), (None, None));
    }

    #[test]
    fn a_band_can_have_no_items() {
        let mut grid = GRID;
        for (start, height) in [(0, 30.0), (0, 40.0), (3, 50.0)] {
            grid.bands.push(start, height);
        }
        assert_eq!(grid.band_tops(3).collect::<Vec<_>>(), [0.0, 30.0, 316.0]);
        assert_eq!((grid.top_of(0, 3), grid.height(3)), (70.0, 366.0));
        assert_eq!(
            (grid.visible(0.0, 100.0, 3), grid.row_at(0.0, 3)),
            (0..3, 0)
        );
        // The old list is longer than the new one.
        assert_eq!(grid.height(0), 120.0);
        assert_eq!(
            (grid.visible(0.0, 900.0, 0), grid.row_at(50.0, 0)),
            (0..0, 0)
        );
    }

    #[test]
    fn the_thumb_size_is_stepped_and_limited() {
        let grid = |cell| Grid {
            columns: 1,
            cell,
            caption: 0.0,
            gap: 0.0,
            bands: Bands::default(),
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

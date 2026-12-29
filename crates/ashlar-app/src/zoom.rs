//! The size of the blocks, and the movement from one size to another.
//!
//! At rest, the columns fill the width. In a movement the blocks have any
//! size, and the grid takes the number of columns that fits best. When that
//! number changes, each block glides from its old place to its new one. This
//! file is only the math: it gets the time and the space, and gives places.

use std::ops::Range;
use std::time::{Duration, Instant};

use ashlar_core::grid::{Bands, Grid};

pub const GAP: f32 = 20.0;
pub const DEFAULT: f32 = 230.0;
/// The limits for the side of a block, in points.
const SMALLEST: f32 = 100.0;
const LARGEST: f32 = 600.0;
/// How long a block glides to its new place.
const GLIDE: Duration = Duration::from_millis(200);
/// The size goes to its goal by two thirds in this time.
const CHASE: f32 = 0.045;
/// Without a new event for this time, the fingers are not there.
const PINCH_PAUSE: Duration = Duration::from_secs(1);
const WHEEL_PAUSE: Duration = Duration::from_millis(150);

/// The place for the grid, without the margins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Space {
    pub width: f32,
    pub height: f32,
    /// The height of the text below a block.
    pub caption: f32,
    pub items: usize,
    /// The titles of the groups.
    pub bands: Bands,
}

impl Space {
    /// The smallest and the largest number of columns.
    fn limits(self) -> (usize, usize) {
        let least = (self.columns(LARGEST).ceil() as usize).max(1);
        (least, (self.columns(SMALLEST) as usize).max(least))
    }

    /// How many cells of this size fit in the width, with the fraction.
    fn columns(self, cell: f32) -> f32 {
        (self.width + GAP) / (cell + GAP)
    }

    fn cell(self, columns: f32) -> f32 {
        ((self.width + GAP) / columns - GAP).max(1.0)
    }

    /// The grid at rest that is nearest to this size.
    fn nearest(self, cell: f32) -> Grid {
        let (least, most) = self.limits();
        self.grid((self.columns(cell).round() as usize).clamp(least, most))
    }

    fn grid(self, columns: usize) -> Grid {
        Grid {
            columns,
            cell: self.cell(columns as f32),
            caption: self.caption,
            gap: GAP,
            bands: self.bands,
        }
    }
}

/// A grid and its place on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub grid: Grid,
    items: usize,
    left: f32,
    /// The scroll position.
    pub top: f32,
}

impl Layout {
    /// The left and top edge of a block.
    fn place(&self, item: usize) -> (f32, f32) {
        let column = self.grid.column_of(item, self.items);
        (
            self.left + column as f32 * (self.grid.cell + GAP),
            self.grid.top_of(item, self.items) - self.top,
        )
    }

    pub fn visible(&self, space: Space) -> Range<usize> {
        let top = self.top.max(0.0);
        self.grid.visible(top, top + space.height, space.items)
    }
}

/// Where the grid holds still in a movement.
#[derive(Clone, Copy, Debug)]
pub enum At {
    /// The first visible row.
    Top,
    /// The block below the mouse.
    Point(f32, f32),
}

#[derive(Clone, Copy, Debug)]
struct Anchor {
    item: usize,
    /// The place in the row of the item, where 1 is the full row.
    part: f32,
    /// The place on the screen that this point keeps.
    y: f32,
    /// The part of the width where the grid holds still.
    side: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
    /// The mouse holds the slider.
    Held,
    /// The fingers are on the trackpad, at the latest until this time.
    Until(Instant),
    /// The grid goes to its rest.
    Free,
}

#[derive(Clone, Copy, Debug)]
struct Glide {
    from: Layout,
    to: Layout,
    start: Instant,
}

impl Glide {
    /// The part of the way that is still to go.
    fn rest(&self, now: Instant) -> f32 {
        let time = now.saturating_duration_since(self.start).as_secs_f32();
        (1.0 - time / GLIDE.as_secs_f32()).clamp(0.0, 1.0).powi(3)
    }
}

#[derive(Clone, Debug)]
struct Motion {
    space: Space,
    columns: usize,
    cell: f32,
    goal: f32,
    anchor: Anchor,
    glides: Vec<Glide>,
    hold: Hold,
    last: Instant,
}

impl Motion {
    fn layout(&self) -> Layout {
        let grid = Grid {
            columns: self.columns,
            cell: self.cell,
            caption: self.space.caption,
            gap: GAP,
            bands: self.space.bands,
        };
        let items = self.space.items;
        let end = (grid.height(items) - self.space.height).max(0.0);
        let place = grid.top_of(self.anchor.item, items) + self.anchor.part * grid.row_height();
        let used = (self.cell + GAP) * self.columns as f32 - GAP;
        Layout {
            grid,
            items,
            left: (self.space.width - used) * self.anchor.side,
            top: (place - self.anchor.y).clamp(0.0, end),
        }
    }

    fn regrid(&mut self, columns: usize, smooth: bool, now: Instant) {
        if columns == self.columns {
            return;
        }
        let from = self.layout();
        self.columns = columns;
        if smooth {
            let to = self.layout();
            self.glides.push(Glide {
                from,
                to,
                start: now,
            });
        }
    }

    fn go(&mut self, grid: Grid, smooth: bool, now: Instant) {
        self.regrid(grid.columns, smooth, now);
        self.goal = grid.cell;
        self.hold = Hold::Free;
    }
}

pub struct Zoom {
    /// The size that the user wants. The grid at rest has the nearest one.
    wish: f32,
    motion: Option<Motion>,
    /// The last point that held still, and the scroll position after it. Some
    /// steps in and the same steps out must come back to the same place.
    last: Option<(Anchor, f32)>,
    /// No movement by itself, as the user set it in the system.
    pub smooth: bool,
}

impl Zoom {
    pub fn new(wish: Option<f32>) -> Self {
        let wish = wish.filter(|wish| (SMALLEST / 2.0..LARGEST * 2.0).contains(wish));
        Self {
            wish: wish.unwrap_or(DEFAULT),
            motion: None,
            last: None,
            smooth: true,
        }
    }

    pub fn wish(&self) -> f32 {
        self.wish
    }

    /// The grid now, or at the end of the movement.
    pub fn grid_at_rest(&self, space: Space) -> Grid {
        match &self.motion {
            Some(motion) => space.grid(motion.columns),
            None => space.nearest(self.wish),
        }
    }

    pub fn is_moving(&self) -> bool {
        self.motion.is_some()
    }

    /// True while the user can still change the size with the same gesture.
    pub fn is_held(&self) -> bool {
        let motion = self.motion.as_ref();
        motion.is_some_and(|motion| motion.hold != Hold::Free)
    }

    /// True when the next frame looks different without a new event.
    pub fn needs_frames(&self) -> bool {
        self.motion.as_ref().is_some_and(|motion| {
            motion.hold != Hold::Held || !motion.glides.is_empty() || motion.cell != motion.goal
        })
    }

    /// The movement for a gesture; `top` is the scroll position.
    fn start(&mut self, at: At, space: Space, top: f32, now: Instant) -> &mut Motion {
        let grid = self.grid_at_rest(space);
        let (layout, new) = match &self.motion {
            Some(motion) => (motion.layout(), motion.hold == Hold::Free),
            None => (
                Layout {
                    grid,
                    items: space.items,
                    left: 0.0,
                    top,
                },
                true,
            ),
        };
        let row = layout.grid.row_height();
        let anchor = match at {
            At::Top => match self.last {
                Some((anchor, old)) if (old - layout.top).abs() < 0.5 => anchor,
                _ => {
                    let item = layout.grid.row_at(layout.top, space.items);
                    let below = layout.top - layout.grid.top_of(item, space.items);
                    Anchor {
                        item,
                        part: below.max(0.0) / row,
                        // The top can be in the title above the first row.
                        y: (-below).max(0.0),
                        side: 0.5,
                    }
                }
            },
            At::Point(x, y) => {
                let column = ((x - layout.left) / (layout.grid.cell + GAP)).max(0.0) as usize;
                let top = (layout.top + y).max(0.0);
                let first = layout.grid.row_at(top, space.items);
                let cells = layout.grid.row_with(first, space.items);
                let item = (first + column).min(cells.end.saturating_sub(1));
                let below = top - layout.grid.top_of(item, space.items);
                Anchor {
                    item,
                    part: below.max(0.0) / row,
                    y: y + (-below).max(0.0),
                    side: (x / space.width).clamp(0.0, 1.0),
                }
            }
        };
        let motion = self.motion.get_or_insert_with(|| Motion {
            space,
            columns: grid.columns,
            cell: grid.cell,
            goal: grid.cell,
            anchor,
            glides: Vec::new(),
            hold: Hold::Free,
            last: now,
        });
        // The keys do not move the point that holds still in a movement.
        if new && matches!(at, At::Point(..)) {
            // Another side moves the grid. A glide hides that.
            let from = motion.layout();
            motion.anchor = anchor;
            let to = motion.layout();
            if from != to {
                motion.glides.push(Glide {
                    from,
                    to,
                    start: now,
                });
            }
        }
        motion
    }

    fn set_goal(motion: &mut Motion, cell: f32) {
        let (least, most) = motion.space.limits();
        let (small, large) = (
            motion.space.cell(most as f32),
            motion.space.cell(least as f32),
        );
        motion.goal = cell.clamp(small, large);
    }

    /// Two fingers on the trackpad.
    pub fn pinch(&mut self, factor: f32, at: At, space: Space, top: f32, now: Instant) {
        let motion = self.start(at, space, top, now);
        Self::set_goal(motion, motion.goal * factor.max(0.1));
        motion.cell = motion.goal;
        motion.hold = Hold::Until(now + PINCH_PAUSE);
    }

    /// The mouse wheel with a key. Its steps are large, so the size follows.
    pub fn wheel(&mut self, factor: f32, at: At, space: Space, top: f32, now: Instant) {
        let motion = self.start(at, space, top, now);
        Self::set_goal(motion, motion.goal * factor);
        motion.hold = Hold::Until(now + WHEEL_PAUSE);
    }

    /// The slider is at `part`, from 0 for the smallest blocks to 1.
    pub fn slide(&mut self, part: f32, space: Space, top: f32, now: Instant) {
        let (least, most) = space.limits();
        let columns = most as f32 - part.clamp(0.0, 1.0) * (most - least) as f32;
        let motion = self.start(At::Top, space, top, now);
        Self::set_goal(motion, space.cell(columns));
        motion.hold = Hold::Held;
    }

    /// The place of the slider, or nothing when there is only one size.
    pub fn part(&self, space: Space) -> Option<f32> {
        let (least, most) = space.limits();
        let cell = match &self.motion {
            Some(motion) if motion.hold == Hold::Free => motion.cell,
            Some(motion) => motion.goal,
            None => space.nearest(self.wish).cell,
        };
        let part = (most as f32 - space.columns(cell)) / (most - least) as f32;
        (most > least).then_some(part.clamp(0.0, 1.0))
    }

    /// The end of a gesture.
    pub fn release(&mut self, now: Instant) {
        let smooth = self.smooth;
        if let Some(motion) = self.motion.as_mut().filter(|m| m.hold != Hold::Free) {
            motion.go(motion.space.nearest(motion.goal), smooth, now);
        }
    }

    /// One column more (-1) or less (1).
    pub fn step(&mut self, step: isize, space: Space, top: f32, now: Instant) {
        let (least, most) = space.limits();
        let columns = self.grid_at_rest(space).columns;
        let columns = columns.saturating_add_signed(-step).clamp(least, most);
        let smooth = self.smooth;
        let motion = self.start(At::Top, space, top, now);
        motion.go(space.grid(columns), smooth, now);
    }

    pub fn reset(&mut self, space: Space, top: f32, now: Instant) {
        let smooth = self.smooth;
        let motion = self.start(At::Top, space, top, now);
        motion.go(space.nearest(DEFAULT), smooth, now);
    }

    /// A scroll in a movement.
    pub fn pan(&mut self, distance: f32) {
        if let Some(motion) = &mut self.motion {
            let before = motion.layout().top;
            motion.anchor.y += distance;
            let after = motion.layout().top;
            // The end of the channel stops the scroll.
            motion.anchor.y += before - after - distance;
        }
    }

    /// Goes to the end of the movement now.
    pub fn stop(&mut self) -> Option<Layout> {
        let mut motion = self.motion.take()?;
        if motion.hold != Hold::Free {
            motion.columns = motion.space.nearest(motion.goal).columns;
        }
        let grid = motion.space.grid(motion.columns);
        motion.cell = grid.cell;
        let layout = motion.layout();
        self.last = Some((motion.anchor, layout.top));
        self.wish = grid.cell;
        Some(layout)
    }

    /// The layout of this frame, in a movement. After the last frame of a
    /// movement, [`Zoom::is_moving`] gives false.
    pub fn frame(&mut self, space: Space, now: Instant) -> Option<Layout> {
        if self.motion.as_ref()?.space != space {
            return self.stop();
        }
        if matches!(self.motion.as_ref()?.hold, Hold::Until(end) if end <= now) {
            self.release(now);
        }
        let smooth = self.smooth;
        let motion = self.motion.as_mut()?;
        let time = now.saturating_duration_since(motion.last).as_secs_f32();
        motion.last = now;
        motion.cell = motion.goal + (motion.cell - motion.goal) * (-time / CHASE).exp();
        if (motion.cell - motion.goal).abs() < 0.2 {
            motion.cell = motion.goal;
        }
        if motion.hold != Hold::Free {
            let nearest = motion.space.nearest(match smooth {
                true => motion.cell,
                false => motion.goal,
            });
            motion.regrid(nearest.columns, smooth, now);
            if !smooth {
                motion.cell = nearest.cell;
            }
        } else if !smooth {
            motion.cell = motion.goal;
        }
        motion.glides.retain(|glide| glide.rest(now) > 0.0);
        if motion.hold == Hold::Free && motion.glides.is_empty() && motion.cell == motion.goal {
            return self.stop();
        }
        Some(motion.layout())
    }

    /// The blocks on the screen in a movement, with their left and top edges.
    /// The last one is on top of the others.
    pub fn blocks(&self, now: Instant) -> Vec<(usize, f32, f32)> {
        let Some(motion) = &self.motion else {
            return Vec::new();
        };
        let (layout, space) = (motion.layout(), motion.space);
        let row = layout.grid.row_height();
        let layouts = motion
            .glides
            .iter()
            .flat_map(|glide| [glide.from, glide.to]);
        let visible = layouts.fold(layout.visible(space), |all, layout| {
            let more = layout.visible(space);
            all.start.min(more.start)..all.end.max(more.end)
        });
        let glides: Vec<_> = motion.glides.iter().map(|g| (g, g.rest(now))).collect();
        let place = |item: usize| {
            let (mut x, mut y) = layout.place(item);
            for (glide, rest) in &glides {
                let (from, to) = (glide.from.place(item), glide.to.place(item));
                x += (from.0 - to.0) * rest;
                y += (from.1 - to.1) * rest;
            }
            (item, x, y)
        };
        let mut blocks: Vec<_> = visible
            .map(place)
            .filter(|(_, _, y)| y + row > 0.0 && *y < space.height)
            .collect();
        // The block that holds still is on top.
        blocks.sort_by_key(|(item, _, _)| *item == motion.anchor.item);
        blocks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACE: Space = Space {
        width: 984.0,
        height: 792.0,
        caption: 32.0,
        items: 500,
        bands: Bands::NONE,
    };
    const FRAME: Duration = Duration::from_millis(8);

    fn columns(zoom: &Zoom) -> usize {
        zoom.grid_at_rest(SPACE).columns
    }

    /// Runs the movement to its end. Gives the number of frames, the last
    /// layout, and the longest way of a block from one frame to the next.
    fn run(zoom: &mut Zoom, now: &mut Instant) -> (usize, Layout, f32) {
        let mut old: Vec<(usize, f32, f32)> = zoom.blocks(*now);
        let (mut frames, mut jump) = (0, 0.0_f32);
        loop {
            *now += FRAME;
            frames += 1;
            let layout = zoom.frame(SPACE, *now).unwrap();
            let blocks = match zoom.is_moving() {
                true => zoom.blocks(*now),
                false => {
                    let place = |item| (item, layout.place(item).0, layout.place(item).1);
                    layout.visible(SPACE).map(place).collect()
                }
            };
            for (item, x, y) in &blocks {
                if let Some(old) = old.iter().find(|old| old.0 == *item) {
                    jump = jump.max((x - old.1).hypot(y - old.2));
                }
            }
            old = blocks;
            if !zoom.is_moving() {
                return (frames, layout, jump);
            }
            assert!(frames < 200, "the movement does not end");
        }
    }

    #[test]
    fn the_size_is_nearest_to_the_wish_and_in_the_limits() {
        for width in [40.0, 300.0, 984.0, 1232.0, 2500.0] {
            let space = Space { width, ..SPACE };
            for wish in [1.0, 110.0, 230.0, 5000.0] {
                let grid = space.nearest(wish);
                let used = (grid.cell + GAP) * grid.columns as f32 - GAP;
                assert!((used - width).abs() < 0.1, "{width} {wish}: {used}");
                assert!(grid.cell <= LARGEST && (grid.cell >= SMALLEST || grid.columns == 1));
            }
        }
        assert_eq!(SPACE.limits(), (2, 8));
        assert_eq!(columns(&Zoom::new(None)), 4);
        assert_eq!(columns(&Zoom::new(Some(f32::NAN))), 4);
    }

    #[test]
    fn a_step_moves_smoothly_to_one_column_more_or_less() {
        for (step, after) in [(1, 3), (-1, 5)] {
            let (mut zoom, mut now) = (Zoom::new(None), Instant::now());
            zoom.step(step, SPACE, 3000.0, now);
            // The first picture is the old one: nothing jumps.
            let old = Layout {
                grid: SPACE.grid(4),
                items: SPACE.items,
                left: 0.0,
                top: 3000.0,
            };
            for (item, x, y) in zoom.blocks(now) {
                let place = old.place(item);
                assert!((x - place.0).hypot(y - place.1) < 0.1, "{item}");
            }
            let (frames, layout, jump) = run(&mut zoom, &mut now);
            assert_eq!(layout.grid, SPACE.grid(after));
            assert!((20..60).contains(&frames), "{frames} frames");
            assert!(jump < 160.0, "a block jumps {jump} points");
        }
    }

    #[test]
    fn steps_in_and_out_come_back_to_the_same_place() {
        let (mut zoom, mut now) = (Zoom::new(None), Instant::now());
        let mut top = 3000.0;
        for step in [1, 1, -1, -1, -1, 1] {
            zoom.step(step, SPACE, top, now);
            top = run(&mut zoom, &mut now).1.top;
        }
        assert_eq!(columns(&zoom), 4);
        assert!((top - 3000.0).abs() < 1.0, "{top}");
    }

    #[test]
    fn a_pinch_keeps_the_row_below_the_mouse() {
        let (mut zoom, mut now) = (Zoom::new(None), Instant::now());
        let at = At::Point(500.0, 400.0);
        let mut old = None;
        for _ in 0..40 {
            zoom.pinch(1.015, at, SPACE, 3000.0, now);
            now += FRAME;
            let layout = zoom.frame(SPACE, now).unwrap();
            let anchor = zoom.motion.as_ref().unwrap().anchor;
            let y = layout.place(anchor.item).1 + anchor.part * layout.grid.row_height();
            assert!((y - 400.0).abs() < 0.1, "{y}");
            // The size changes in each frame, and not in steps.
            assert!(old.is_none_or(|old| layout.grid.cell > old));
            old = Some(layout.grid.cell);
        }
        assert!(zoom.is_held());
        zoom.release(now);
        let (_, layout, _) = run(&mut zoom, &mut now);
        assert_eq!(layout.grid, SPACE.grid(2));
        assert_eq!(zoom.wish(), SPACE.grid(2).cell);
    }

    #[test]
    fn a_gesture_without_an_end_still_ends() {
        let (mut zoom, mut now) = (Zoom::new(None), Instant::now());
        zoom.pinch(1.1, At::Point(0.0, 0.0), SPACE, 0.0, now);
        let (frames, _, _) = run(&mut zoom, &mut now);
        assert!(FRAME * frames as u32 >= PINCH_PAUSE);
    }

    #[test]
    fn the_slider_covers_all_sizes_and_follows_the_mouse() {
        let (mut zoom, mut now) = (Zoom::new(None), Instant::now());
        assert!((zoom.part(SPACE).unwrap() - 4.0 / 6.0).abs() < 0.001);
        for (part, after) in [(0.0, 8), (1.0, 2), (0.5, 5), (0.45, 5)] {
            zoom.slide(part, SPACE, 0.0, now);
            assert!((zoom.part(SPACE).unwrap() - part).abs() < 0.001);
            for _ in 0..100 {
                now += FRAME;
                zoom.frame(SPACE, now);
            }
            // The mouse still holds it, so nothing needs a frame.
            assert!(zoom.is_held() && !zoom.needs_frames());
            zoom.release(now);
            run(&mut zoom, &mut now);
            assert_eq!(columns(&zoom), after);
        }
        let narrow = Space {
            width: 60.0,
            ..SPACE
        };
        assert_eq!(zoom.part(narrow), None);
    }

    #[test]
    fn many_fast_steps_stay_smooth() {
        let (mut zoom, mut now) = (Zoom::new(None), Instant::now());
        for step in [-1, -1, -1, 1, 1, 1, 1] {
            zoom.step(step, SPACE, 2000.0, now);
            now += FRAME * 5;
            zoom.frame(SPACE, now);
        }
        let (_, layout, jump) = run(&mut zoom, &mut now);
        assert_eq!(layout.grid.columns, 3);
        assert!(jump < 200.0, "a block jumps {jump} points");
    }

    #[test]
    fn a_scroll_in_a_movement_stops_at_the_ends() {
        let (mut zoom, now) = (Zoom::new(None), Instant::now());
        zoom.step(1, SPACE, 100.0, now);
        let top = |zoom: &Zoom| zoom.motion.as_ref().unwrap().layout().top;
        let start = top(&zoom);
        zoom.pan(-50.0);
        assert!((top(&zoom) - start - 50.0).abs() < 0.1);
        zoom.pan(9000.0);
        assert_eq!(top(&zoom), 0.0);
        // The way back starts at once.
        zoom.pan(-30.0);
        assert!((top(&zoom) - 30.0).abs() < 0.1);
    }

    #[test]
    fn without_motion_the_grid_is_always_at_rest() {
        let (mut zoom, mut now) = (Zoom::new(None), Instant::now());
        zoom.smooth = false;
        zoom.step(1, SPACE, 0.0, now);
        assert_eq!(zoom.frame(SPACE, now).unwrap().grid, SPACE.grid(3));
        assert!(!zoom.is_moving());
        for _ in 0..20 {
            zoom.pinch(0.97, At::Point(0.0, 0.0), SPACE, 0.0, now);
            now += FRAME;
            let grid = zoom.frame(SPACE, now).unwrap().grid;
            assert_eq!(grid, SPACE.grid(grid.columns));
            assert!(zoom.motion.as_ref().unwrap().glides.is_empty());
        }
    }

    #[test]
    fn an_empty_channel_and_a_new_width_are_no_problem() {
        let (mut zoom, now) = (Zoom::new(None), Instant::now());
        let empty = Space { items: 0, ..SPACE };
        zoom.pinch(1.2, At::Point(50.0, 50.0), empty, 0.0, now);
        assert!(zoom.frame(empty, now).is_some() && zoom.blocks(now).is_empty());
        let wide = Space {
            width: 1500.0,
            ..SPACE
        };
        zoom.frame(wide, now);
        assert!(!zoom.is_moving());
    }
}

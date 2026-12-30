//! The state of the open channel. The total count is known from the first
//! answer, so the grid has its full height at once, and the pages fill it in
//! any order.

use std::ops::Range;
use std::sync::Arc;

use crate::PER_PAGE;
use crate::model::{ChannelInfo, Item, Key};
use crate::page;

/// The page number that stands for the channel's own data.
pub const INFO_PAGE: u32 = 0;
const MAX_FAILURES: u8 = 3;

#[derive(Clone, Copy, Default)]
struct Page {
    /// The server confirmed it since the channel was opened.
    fresh: bool,
    failures: u8,
}

impl Page {
    fn wanted(&self) -> bool {
        !self.fresh && self.failures < MAX_FAILURES
    }
}

/// Where an item goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Where {
    Top,
    Bottom,
    /// Directly after the first one of these that is here: the ones that were
    /// above it, the nearest one first. `all` is true when there were no
    /// others. Then the item goes to the top if none of them is here.
    Below {
        above: Vec<Key>,
        all: bool,
    },
}

/// The place of an item needs this number of the ones above it, because the
/// user can remove them too.
const ABOVE: usize = 32;

/// A change that the user sees, and that the server does not have now.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Remove(Key),
    Put(Arc<Item>, Where),
    Move(Key, Where),
}

/// A place in the grid.
#[derive(Clone)]
struct Slot {
    item: Option<Arc<Item>>,
    /// The place on the server. A new item has none.
    place: Option<usize>,
}

fn find(slots: &[Slot], key: Key) -> Option<usize> {
    let is = |slot: &Slot| slot.item.as_ref().is_some_and(|item| item.key() == key);
    slots.iter().position(is)
}

impl Where {
    /// There is no place if the items next to it are on a page that is not
    /// here.
    fn index(&self, slots: &[Slot]) -> Option<usize> {
        match self {
            Self::Top => Some(0),
            Self::Bottom => Some(slots.len()),
            Self::Below { above, all } => {
                let above = above.iter().find_map(|key| find(slots, *key));
                above.map(|index| index + 1).or(all.then_some(0))
            }
        }
    }
}

impl Edit {
    fn apply(&self, slots: &mut Vec<Slot>) {
        match self {
            Self::Remove(key) => {
                if let Some(index) = find(slots, *key) {
                    slots.remove(index);
                }
            }
            Self::Put(item, to) => {
                // The server can have it already.
                if find(slots, item.key()).is_some() {
                    return;
                }
                if let Some(index) = to.index(slots) {
                    let item = Some(item.clone());
                    slots.insert(index, Slot { item, place: None });
                }
            }
            Self::Move(key, to) => {
                if let Some(old) = find(slots, *key) {
                    let slot = slots.remove(old);
                    let index = to.index(slots).unwrap_or(old);
                    slots.insert(index, slot);
                }
            }
        }
    }
}

#[derive(Default)]
pub struct ChannelState {
    pub info: Option<ChannelInfo>,
    /// The items as the server has them.
    items: Vec<Option<Arc<Item>>>,
    edits: Vec<Edit>,
    /// The items with the edits. Usually there are no edits, and then this is
    /// nothing.
    shown: Option<Vec<Slot>>,
    /// Index 0 is [`INFO_PAGE`]; the content pages start at 1.
    pages: Vec<Page>,
}

impl ChannelState {
    /// Items that are not a channel, for example the results of a search.
    pub fn of(items: Vec<Arc<Item>>) -> Self {
        Self {
            items: items.into_iter().map(Some).collect(),
            ..Self::default()
        }
    }

    /// The same channel without its blocks, because they get another order.
    pub fn emptied(&self) -> Self {
        Self {
            info: self.info.clone(),
            items: vec![None; self.items.len()],
            pages: self.pages.first().copied().into_iter().collect(),
            ..Self::default()
        }
    }

    /// Shows the items with these changes.
    pub fn set_edits(&mut self, edits: Vec<Edit>) {
        if self.edits != edits {
            self.edits = edits;
            self.edit();
        }
    }

    /// The server has this change now, so all pages can be different there.
    pub fn commit(&mut self, edit: &Edit) {
        let mut slots = self.slots();
        edit.apply(&mut slots);
        self.items = slots.into_iter().map(|slot| slot.item).collect();
        self.mark_stale();
        self.edit();
    }

    fn slots(&self) -> Vec<Slot> {
        let items = self.items.iter().cloned().enumerate();
        let slots = items.map(|(place, item)| Slot {
            item,
            place: Some(place),
        });
        slots.collect()
    }

    fn edit(&mut self) {
        self.shown = (!self.edits.is_empty()).then(|| {
            let mut slots = self.slots();
            self.edits.iter().for_each(|edit| edit.apply(&mut slots));
            slots
        });
    }

    pub fn len(&self) -> usize {
        self.shown.as_ref().map_or(self.items.len(), Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn item(&self, index: usize) -> Option<&Arc<Item>> {
        match &self.shown {
            Some(slots) => slots.get(index)?.item.as_ref(),
            None => self.items.get(index)?.as_ref(),
        }
    }

    /// Where the item is, if it is here.
    pub fn find(&self, key: Key) -> Option<usize> {
        (0..self.len()).find(|&index| self.item(index).is_some_and(|item| item.key() == key))
    }

    /// The place of an item for the case that it goes away and comes back.
    pub fn place_of(&self, key: Key) -> Option<Where> {
        let is = |item: &&Arc<Item>| item.key() == key;
        // The server has also the ones that go away in this moment.
        let on_server = self
            .items
            .iter()
            .position(|item| item.iter().any(|item| is(&item)));
        let above: Vec<_> = match on_server {
            Some(index) => self.items[..index].iter().map(Option::as_ref).collect(),
            None => (0..self.find(key)?).map(|index| self.item(index)).collect(),
        };
        let count = above.len();
        let near = above.into_iter().rev().take(ABOVE);
        let above: Vec<_> = near.map_while(|item| Some(item?.key())).collect();
        let all = above.len() == count;
        Some(Where::Below { above, all })
    }

    /// The place before the item at `index`, as the user sees it, for `item`,
    /// which moves away from its own place.
    pub fn gap(&self, index: usize, item: Key) -> Where {
        self.gap_without(index, |key| key == item)
    }

    /// The same, without the items that move away.
    pub fn gap_without(&self, index: usize, moves: impl Fn(Key) -> bool) -> Where {
        let above = (0..index).rev().map(|index| Some(self.item(index)?.key()));
        let (mut near, mut all) = (Vec::new(), true);
        for key in above.filter(|key| key.is_none_or(|key| !moves(key))) {
            match key {
                Some(key) if near.len() < ABOVE => near.push(key),
                _ => {
                    all = false;
                    break;
                }
            }
        }
        Where::Below { above: near, all }
    }

    /// Where the block is now, if it is not at `index`.
    pub fn moved(&self, id: u64, index: usize) -> Option<usize> {
        let key = Key::block(id);
        if self.item(index).is_some_and(|item| item.key() == key) {
            return None;
        }
        self.find(key)
    }

    /// The place on the server. A new item has the place of the one before it.
    fn place(&self, index: usize) -> usize {
        let slots = self.shown.as_ref().and_then(|slots| slots.get(..=index));
        let place = slots.and_then(|slots| slots.iter().rev().find_map(|slot| slot.place));
        place.unwrap_or(match self.shown {
            Some(_) => index.min(self.items.len().saturating_sub(1)),
            None => index,
        })
    }

    /// The number of the page that has the item.
    pub fn page_of(&self, index: usize) -> u32 {
        (self.place(index) / PER_PAGE) as u32 + 1
    }

    /// True after the server or the cache gave the first content.
    pub fn is_loaded(&self) -> bool {
        self.info.is_some() || !self.items.is_empty()
    }

    /// True after the server gave this page.
    pub fn is_fresh(&self, page: u32) -> bool {
        let page = self.pages.get(page as usize);
        page.is_some_and(|page| page.fresh)
    }

    /// Shows a notification as read, or all of them.
    pub fn read_news(&mut self, id: Option<u64>) {
        for item in self.items.iter_mut().flatten() {
            let news = item.news.as_ref();
            if news.is_some_and(|news| news.unread && id.is_none_or(|id| id == news.id))
                && let Some(news) = &mut Arc::make_mut(item).news
            {
                Arc::make_mut(news).unread = false;
            }
        }
        self.edit();
    }

    fn page(&mut self, page: u32) -> &mut Page {
        let index = page as usize;
        if self.pages.len() <= index {
            self.pages.resize(index + 1, Page::default());
        }
        &mut self.pages[index]
    }

    pub fn put_info(&mut self, info: ChannelInfo, fresh: bool) {
        // The page answers are newer than cached channel data. The number of
        // the channels of a person has the private ones too.
        let is_channel = !page::is_page(&info.slug);
        if fresh && is_channel || self.items.is_empty() {
            self.items.resize(info.total, None);
        }
        self.info = Some(info);
        self.page(INFO_PAGE).fresh |= fresh;
        self.edit();
    }

    /// `page` starts at 1.
    pub fn put_page(&mut self, page: u32, items: Vec<Item>, total: usize, fresh: bool) {
        if !fresh && self.pages.get(page as usize).is_some_and(|page| page.fresh) {
            return;
        }
        self.items.resize(total, None);
        let start = (page.max(1) as usize - 1) * PER_PAGE;
        for (slot, item) in self.items.iter_mut().skip(start).zip(items) {
            *slot = Some(Arc::new(item));
        }
        self.page(page).fresh |= fresh;
        self.edit();
    }

    /// Shows the new state of an item, and of the channel itself.
    pub fn revise(&mut self, new: &Arc<Item>) {
        let key = new.key();
        for item in self.items.iter_mut().flatten() {
            if item.key() == key {
                *item = new.clone();
            }
        }
        if let Some(info) = self.info.as_mut().filter(|info| info.id == key.id)
            && let Some(title) = new.title.clone().filter(|_| key.is_channel)
        {
            info.title = title;
        }
        self.edit();
    }

    pub fn mark_fresh(&mut self, page: u32) {
        self.page(page).fresh = true;
    }

    /// A page has a few tries, but only one when the error is final. After
    /// [`Self::mark_stale`] it has all of them again.
    pub fn mark_failed(&mut self, page: u32, is_final: bool) {
        let page = self.page(page);
        page.failures = match is_final {
            true => MAX_FAILURES,
            false => page.failures.saturating_add(1),
        };
    }

    /// Asks the server for each page again, when it is visible.
    pub fn mark_stale(&mut self) {
        self.pages.clear();
    }

    /// The pages to ask the server for, the most important one first.
    pub fn wanted_pages(&self, visible: Range<usize>) -> Vec<u32> {
        let page = |index: usize| self.place(index) / PER_PAGE + 1;
        let first = page(visible.start);
        let last = page(visible.end.saturating_sub(1).max(visible.start));
        let count = self.items.len().div_ceil(PER_PAGE).max(1);
        (first..=last)
            .chain([INFO_PAGE as usize, last + 1])
            .filter(|&page| page <= count)
            .filter(|&page| self.pages.get(page).is_none_or(Page::wanted))
            .map(|page| page as u32)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    fn items(ids: Range<u64>) -> Vec<Item> {
        ids.map(|id| Item {
            id,
            kind: Kind::Other,
            title: None,
            text: None,
            thumb: None,
            slug: None,
            owner: None,
            count: 0,
            visibility: Default::default(),
            updated: None,
            author: None,
            news: None,
        })
        .collect()
    }

    #[test]
    fn a_new_channel_wants_its_first_page_and_its_data() {
        assert_eq!(ChannelState::default().wanted_pages(0..0), [1, INFO_PAGE]);
    }

    #[test]
    fn pages_fill_the_grid_in_any_order() {
        let mut channel = ChannelState::default();
        channel.put_page(3, items(100..128), 128, true);
        assert_eq!(channel.len(), 128);
        assert!(channel.item(0).is_none());
        assert_eq!(channel.item(127).unwrap().id, 127);
        assert_eq!(channel.wanted_pages(90..120), [2, INFO_PAGE]);
        assert_eq!(channel.wanted_pages(0..10), [1, INFO_PAGE, 2]);
    }

    #[test]
    fn a_late_cached_page_does_not_replace_a_fresh_one() {
        let mut channel = ChannelState::default();
        channel.put_page(1, items(10..12), 2, true);
        channel.put_page(1, items(0..2), 2, false);
        assert_eq!(channel.item(0).unwrap().id, 10);
    }

    #[test]
    fn a_page_that_fails_is_not_asked_for_without_end() {
        let mut channel = ChannelState::default();
        channel.mark_fresh(INFO_PAGE);
        for _ in 0..MAX_FAILURES {
            assert_eq!(channel.wanted_pages(0..0), [1]);
            channel.mark_failed(1, false);
        }
        assert!(channel.wanted_pages(0..0).is_empty());
        channel.mark_stale();
        assert_eq!(channel.wanted_pages(0..0), [1, INFO_PAGE]);
        // A channel that does not exist does not come with a second try.
        channel.mark_failed(1, true);
        assert_eq!(channel.wanted_pages(0..0), [INFO_PAGE]);
        channel.mark_failed(1, true);
        channel.mark_stale();
        assert_eq!(channel.wanted_pages(0..0), [1, INFO_PAGE]);
    }

    #[test]
    fn a_block_can_move() {
        let mut channel = ChannelState::default();
        channel.put_page(1, items(0..50), 128, true);
        assert_eq!(channel.moved(3, 3), None);
        assert_eq!(channel.moved(3, 7), Some(3));
        assert_eq!(channel.moved(99, 3), None);
    }

    fn ids(channel: &ChannelState) -> Vec<Option<u64>> {
        let items = (0..channel.len()).map(|index| channel.item(index));
        items.map(|item| item.map(|item| item.id)).collect()
    }

    #[test]
    fn the_user_sees_a_change_before_the_server() {
        let mut channel = ChannelState::default();
        channel.put_page(1, items(0..50), 51, true);
        channel.put_page(2, items(50..51), 51, true);
        let old = ids(&channel);
        let item = channel.item(49).unwrap().clone();
        let remove = Edit::Remove(Key::block(49));
        channel.set_edits(vec![remove.clone()]);
        assert_eq!((channel.len(), channel.find(Key::block(49))), (50, None));
        // The last block is on the second page of the server.
        assert_eq!((channel.item(49).unwrap().id, channel.page_of(49)), (50, 2));
        assert_eq!((channel.page_of(48), channel.moved(50, 50)), (1, Some(49)));
        // A page from before the change does not bring it back.
        channel.put_page(1, items(0..50), 51, true);
        assert_eq!(channel.len(), 50);

        // The user takes it back, or the server refuses it.
        let back = Edit::Put(item, channel.place_of(Key::block(49)).unwrap());
        channel.set_edits(vec![remove.clone(), back.clone()]);
        assert_eq!(ids(&channel), old);
        assert_eq!(channel.page_of(49), 1);
        channel.set_edits(Vec::new());
        assert_eq!(ids(&channel), old);

        // The server has the first change, and then the second one.
        channel.set_edits(vec![remove.clone(), back.clone()]);
        channel.commit(&remove);
        channel.set_edits(vec![back.clone()]);
        assert_eq!(ids(&channel), old);
        assert_eq!(channel.wanted_pages(0..51), [1, 0]);
        channel.commit(&back);
        channel.set_edits(Vec::new());
        assert_eq!(ids(&channel), old);
        assert_eq!(channel.wanted_pages(0..51), [1, 2, 0]);
    }

    #[test]
    fn a_new_item_has_a_place() {
        let mut channel = ChannelState::default();
        let item = |id: u64| Arc::new(items(id..id + 1).remove(0));
        // An empty channel.
        channel.set_edits(vec![Edit::Put(item(9), Where::Top)]);
        assert_eq!((channel.len(), channel.page_of(0)), (1, 1));
        assert_eq!(channel.wanted_pages(0..1), [1, 0]);
        channel.put_page(1, items(0..2), 2, true);
        assert_eq!(ids(&channel), [Some(9), Some(0), Some(1)]);
        let below = |ids: &[u64], all| Where::Below {
            above: ids.iter().copied().map(Key::block).collect(),
            all,
        };
        channel.set_edits(vec![
            Edit::Put(item(8), Where::Bottom),
            Edit::Put(item(7), below(&[99, 0], true)),
            // It is not here, or it is here already.
            Edit::Put(item(6), below(&[99], false)),
            Edit::Put(item(1), Where::Top),
            Edit::Remove(Key::block(99)),
            // A channel with the number of a block.
            Edit::Remove(Key {
                id: 0,
                is_channel: true,
            }),
        ]);
        assert_eq!(ids(&channel), [0, 7, 1, 8].map(Some));
    }

    #[test]
    fn items_come_back_next_to_each_other() {
        let mut channel = ChannelState::default();
        channel.put_page(1, items(0..5), 5, true);
        let keys = [0, 1, 2].map(Key::block);
        let places = keys.map(|key| channel.place_of(key).unwrap());
        let edits = [2, 0, 1].map(|index| {
            let item = channel.item(index).unwrap().clone();
            Edit::Put(item, places[index].clone())
        });
        keys.iter()
            .for_each(|key| channel.commit(&Edit::Remove(*key)));
        assert_eq!(ids(&channel), [3, 4].map(Some));
        for count in 1..=3 {
            channel.set_edits(edits[..count].to_vec());
            let mut wanted: Vec<_> = [2, 0, 1][..count].iter().map(|id| Some(*id)).collect();
            wanted.sort_unstable();
            wanted.extend([Some(3), Some(4)]);
            assert_eq!(ids(&channel), wanted);
        }
        // A page above it is not here.
        channel.set_edits(Vec::new());
        channel.put_page(2, items(50..52), 52, true);
        let place = channel.place_of(Key::block(51)).unwrap();
        let above = vec![Key::block(50)];
        assert_eq!(place, Where::Below { above, all: false });
        assert_eq!(channel.place_of(Key::block(99)), None);
    }

    #[test]
    fn an_item_moves_to_a_gap() {
        let mut channel = ChannelState::default();
        channel.put_page(1, items(0..6), 6, true);
        let key = Key::block;
        // The user sees each gap, and the item is then there.
        for (item, gap, wanted) in [
            (4, 1, [0, 4, 1, 2, 3, 5]),
            (1, 4, [0, 2, 3, 1, 4, 5]),
            (3, 0, [3, 0, 1, 2, 4, 5]),
            (0, 6, [1, 2, 3, 4, 5, 0]),
            (2, 2, [0, 1, 2, 3, 4, 5]),
            (2, 3, [0, 1, 2, 3, 4, 5]),
        ] {
            let (old, to) = (
                channel.gap(item, key(item as u64)),
                channel.gap(gap, key(item as u64)),
            );
            channel.set_edits(vec![Edit::Move(key(item as u64), to)]);
            assert_eq!(ids(&channel), wanted.map(Some), "{item} to {gap}");
            // The page of the block is still the one of the server.
            let there = channel.find(key(item as u64)).unwrap();
            assert_eq!(channel.page_of(there), 1);
            channel.set_edits(vec![Edit::Move(key(item as u64), old)]);
            assert_eq!(ids(&channel), (0..6).map(Some).collect::<Vec<_>>());
            channel.set_edits(Vec::new());
        }
        channel.commit(&Edit::Move(key(5), Where::Top));
        channel.commit(&Edit::Move(key(0), Where::Bottom));
        assert_eq!(ids(&channel), [5, 1, 2, 3, 4, 0].map(Some));
        // The neighbors are not here.
        let below = Where::Below {
            above: vec![key(99)],
            all: false,
        };
        channel.commit(&Edit::Move(key(1), below));
        assert_eq!(ids(&channel), [5, 1, 2, 3, 4, 0].map(Some));
    }

    #[test]
    fn a_channel_with_another_order_keeps_its_data() {
        let mut channel = ChannelState::default();
        channel.put_page(1, items(0..50), 128, true);
        channel.mark_fresh(INFO_PAGE);
        let channel = channel.emptied();
        assert_eq!((channel.len(), channel.item(0)), (128, None));
        assert_eq!(channel.wanted_pages(0..10), [1, 2]);
    }

    #[test]
    fn a_smaller_total_removes_the_end() {
        let mut channel = ChannelState::default();
        channel.put_page(1, items(0..50), 128, false);
        channel.put_page(1, items(0..10), 10, true);
        assert_eq!(channel.len(), 10);
    }
}

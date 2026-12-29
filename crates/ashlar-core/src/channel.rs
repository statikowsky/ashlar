//! The state of the open channel. The total count is known from the first
//! answer, so the grid has its full height at once, and the pages fill it in
//! any order.

use std::ops::Range;
use std::sync::Arc;

use crate::PER_PAGE;
use crate::model::{ChannelInfo, Item, Kind};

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

#[derive(Default)]
pub struct ChannelState {
    pub info: Option<ChannelInfo>,
    items: Vec<Option<Arc<Item>>>,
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
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn item(&self, index: usize) -> Option<&Arc<Item>> {
        self.items.get(index)?.as_ref()
    }

    /// Where the block is now, if it is not at `index`.
    pub fn moved(&self, id: u64, index: usize) -> Option<usize> {
        let is = |item: &Option<Arc<Item>>| {
            let item = item.as_ref();
            item.is_some_and(|item| item.id == id && item.kind != Kind::Channel)
        };
        if self.items.get(index).is_some_and(is) {
            return None;
        }
        self.items.iter().position(is)
    }

    /// True after the server or the cache gave the first content.
    pub fn is_loaded(&self) -> bool {
        self.info.is_some() || !self.items.is_empty()
    }

    fn page(&mut self, page: u32) -> &mut Page {
        let index = page as usize;
        if self.pages.len() <= index {
            self.pages.resize(index + 1, Page::default());
        }
        &mut self.pages[index]
    }

    pub fn put_info(&mut self, info: ChannelInfo, fresh: bool) {
        // The page answers are newer than cached channel data.
        if fresh || self.items.is_empty() {
            self.items.resize(info.total, None);
        }
        self.info = Some(info);
        self.page(INFO_PAGE).fresh |= fresh;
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
    }

    pub fn mark_fresh(&mut self, page: u32) {
        self.page(page).fresh = true;
    }

    pub fn mark_failed(&mut self, page: u32) {
        let page = self.page(page);
        page.failures = page.failures.saturating_add(1);
    }

    /// Asks the server for each page again, when it is visible.
    pub fn mark_stale(&mut self) {
        self.pages.clear();
    }

    /// The pages to ask the server for, the most important one first.
    pub fn wanted_pages(&self, visible: Range<usize>) -> Vec<u32> {
        let first = visible.start / PER_PAGE + 1;
        let last = visible.end.saturating_sub(1).max(visible.start) / PER_PAGE + 1;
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
            channel.mark_failed(1);
        }
        assert!(channel.wanted_pages(0..0).is_empty());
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

//! The channels that have a block, as far as the user looked at them. This is
//! only the list: the requests are in `view.rs`.

use std::collections::HashSet;
use std::sync::Arc;

use crate::model::Item;
use crate::order::ConnectionOrder;

/// The number of channels of one request, the most that the server gives.
pub(crate) const PER: usize = 100;
/// The orders of [`ConnectionOrder::needs_all`] are not for a longer list:
/// they need too many requests.
const MAX_SORTED: usize = 500;
/// The next channels come when the user is so near to the last ones.
const AHEAD: usize = 30;

#[derive(Clone, Debug)]
pub struct Also {
    /// In the order `from`, without gaps.
    channels: Vec<Item>,
    /// The order of the server: the newest or the oldest connection first.
    from: ConnectionOrder,
    /// The number of pages that are here.
    pages: u32,
    /// No other channels are on the server.
    complete: bool,
    /// The number of all channels, as the server says.
    total: usize,
    order: ConnectionOrder,
    /// The user selected this order, and not all channels are here.
    wanted: Option<ConnectionOrder>,
    /// The channel in which the user looks at the block. It is not in the
    /// list.
    here: Option<Arc<str>>,
    /// The places of the visible channels, in the order `order`.
    places: Vec<usize>,
}

impl Also {
    /// The list with its first page, the newest connection first.
    pub fn new(channels: Vec<Item>, total: usize) -> Self {
        let mut list = Self {
            channels: Vec::new(),
            from: ConnectionOrder::Newest,
            pages: 0,
            complete: false,
            total,
            order: ConnectionOrder::Newest,
            wanted: None,
            here: None,
            places: Vec::new(),
        };
        list.add(ConnectionOrder::Newest, 1, channels, total);
        list
    }

    /// The user looks at the block in this channel.
    pub fn set_here(&mut self, slug: Option<Arc<str>>) {
        if self.here != slug {
            self.here = slug;
            self.arrange();
        }
    }

    /// Puts a page of the server into the list. A page that does not fit
    /// changes nothing.
    pub fn add(
        &mut self,
        order: ConnectionOrder,
        page: u32,
        channels: Vec<Item>,
        total: usize,
    ) -> bool {
        if order != self.from || page != self.pages + 1 {
            return false;
        }
        self.pages = page;
        self.total = total;
        self.complete = channels.is_empty() || page as usize * PER >= total;
        // A new connection moves an old one to the next page.
        let mut there: HashSet<u64> = self.channels.iter().map(|channel| channel.id).collect();
        let new = channels.into_iter();
        self.channels
            .extend(new.filter(|channel| there.insert(channel.id)));
        if self.complete
            && let Some(order) = self.wanted.take()
        {
            self.order = order;
        }
        self.arrange();
        true
    }

    /// The user connected the block to a channel, or took it back.
    pub fn put(&mut self, channel: &Item, there: bool) {
        let count = self.channels.len();
        self.correct(channel, there);
        // The first channel of the next page goes to the last page, so that
        // page comes again.
        if self.channels.len() < count && !self.complete {
            self.pages = self.pages.saturating_sub(1);
        }
    }

    /// Does an old change of the user again, because an answer of the server
    /// can be from before it.
    pub fn correct(&mut self, channel: &Item, there: bool) {
        let place = self.channels.iter().position(|old| old.id == channel.id);
        match (place, there) {
            // The new connection is the last one of a list that is not here.
            (None, true) if self.from == ConnectionOrder::Oldest && !self.complete => return,
            (None, true) => {
                let end = match self.from {
                    ConnectionOrder::Oldest => self.channels.len(),
                    _ => 0,
                };
                self.channels.insert(end, channel.clone());
                self.total += 1;
            }
            (Some(place), false) => {
                self.channels.remove(place);
                self.total = self.total.saturating_sub(1);
            }
            _ => return,
        }
        self.arrange();
    }

    /// Changes the order. When the channels for it are not here, the list
    /// stays, and [`Also::next`] says what is missing.
    pub fn select(&mut self, order: ConnectionOrder) {
        self.wanted = None;
        if order.needs_all() && !self.complete {
            self.wanted = Some(order);
            return;
        }
        if !order.needs_all() && !self.complete && order != self.from {
            // The other end of a long list: it starts again.
            (self.from, self.pages) = (order, 0);
            self.channels.clear();
        }
        self.order = order;
        self.arrange();
    }

    /// The order that the user selected last.
    pub fn order(&self) -> ConnectionOrder {
        self.wanted.unwrap_or(self.order)
    }

    /// The order of the channels in the list.
    pub fn shown(&self) -> ConnectionOrder {
        self.order
    }

    /// The orders that the user can select.
    pub fn orders(&self) -> impl Iterator<Item = ConnectionOrder> + use<> {
        let all = self.complete || self.total <= MAX_SORTED;
        let orders = ConnectionOrder::ALL.into_iter();
        orders.filter(move |order| all || !order.needs_all())
    }

    /// The number of the channels, also of the ones that are not here.
    pub fn len(&self) -> usize {
        if self.complete {
            return self.places.len();
        }
        let hidden = self.channels.len() - self.places.len();
        self.total.saturating_sub(hidden).max(self.places.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The channel in this row. Nothing if it is not here.
    pub fn get(&self, row: usize) -> Option<&Item> {
        self.channels.get(*self.places.get(row)?)
    }

    /// The page that the list needs next, when the user sees the rows before
    /// `end`.
    pub fn next(&self, end: usize) -> Option<(ConnectionOrder, u32)> {
        let needs = self.wanted.is_some() || end + AHEAD > self.places.len();
        (needs && !self.complete).then_some((self.from, self.pages + 1))
    }

    /// How many channels are here, while the list waits for all of them.
    pub fn progress(&self) -> Option<usize> {
        self.wanted.map(|_| self.places.len())
    }

    /// No request for the selected order: the list stays as it is.
    pub fn stop(&mut self) {
        self.wanted = None;
    }

    fn arrange(&mut self) {
        self.places = self.order.places(&self.channels);
        // A complete list has all orders, also the other one of the server.
        if !self.order.needs_all() && self.order != self.from {
            self.places.reverse();
        }
        if let Some(here) = &self.here {
            let channels = &self.channels;
            self.places
                .retain(|&place| channels[place].slug.as_ref() != Some(here));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ConnectionOrder::{Changed, Name, Newest, Oldest, Size};
    use super::*;
    use crate::model::Kind;

    fn channel(id: u64) -> Item {
        Item {
            title: Some(format!("Channel {}", id * 7 % 10).into()),
            slug: Some(format!("c{id}").into()),
            count: (id * 3 % 7) as u32,
            updated: Some(format!("2026-01-{:02}", id % 28 + 1).into()),
            ..Item::empty(id, Kind::Channel)
        }
    }

    /// The channels of a server with `total` of them. The one with the
    /// highest number is the newest one.
    fn page(order: ConnectionOrder, page: u32, total: u64) -> Vec<Item> {
        let mut ids: Vec<u64> = (1..=total).collect();
        if order == Newest {
            ids.reverse();
        }
        let start = (page as usize - 1) * PER;
        let ids = ids.into_iter().skip(start).take(PER);
        ids.map(channel).collect()
    }

    fn list(total: u64) -> Also {
        Also::new(page(Newest, 1, total), total as usize)
    }

    /// Gets all pages that the list wants for these rows.
    fn fill(list: &mut Also, end: usize, total: u64) -> usize {
        let mut requests = 0;
        while let Some((order, number)) = list.next(end) {
            let channels = page(order, number, total);
            assert!(list.add(order, number, channels, total as usize));
            requests += 1;
        }
        requests
    }

    fn ids(list: &Also, count: usize) -> Vec<u64> {
        let rows = (0..count).filter_map(|row| list.get(row));
        rows.map(|channel| channel.id).collect()
    }

    #[test]
    fn the_next_page_comes_only_near_the_end() {
        let mut list = list(302);
        assert_eq!((list.len(), list.next(60)), (302, None));
        assert!(list.get(100).is_none());
        assert_eq!(list.next(80), Some((Newest, 2)));
        assert_eq!(fill(&mut list, 80, 302), 1);
        assert_eq!(ids(&list, 200)[199], 103);
        // A late answer and one from another order change nothing.
        assert!(!list.add(Newest, 2, page(Newest, 2, 302), 302));
        assert!(!list.add(Oldest, 3, page(Oldest, 3, 302), 302));
        assert_eq!(fill(&mut list, 302, 302), 2);
        assert_eq!((list.len(), list.next(302)), (302, None));
    }

    #[test]
    fn an_order_of_all_channels_waits_for_them() {
        let mut list = list(302);
        list.select(Size);
        assert_eq!((list.order(), list.shown()), (Size, Newest));
        assert_eq!(
            (list.progress(), ids(&list, 2)),
            (Some(100), vec![302, 301])
        );
        // This needs three more requests, without a scroll.
        assert_eq!(fill(&mut list, 0, 302), 3);
        assert_eq!((list.shown(), list.progress()), (Size, None));
        let counts = |list: &Also| -> Vec<u32> {
            (0..302).map(|row| list.get(row).unwrap().count).collect()
        };
        assert!(counts(&list).is_sorted_by(|a, b| a >= b));
        // All other orders are here now.
        list.select(Oldest);
        assert_eq!((ids(&list, 2), list.next(302)), (vec![1, 2], None));
        list.select(Changed);
        assert_eq!(list.get(0).unwrap().updated.as_deref(), Some("2026-01-28"));
        list.select(Name);
        assert_eq!(list.get(0).unwrap().title.as_deref(), Some("Channel 0"));
        // Of two with the same name, the newest connection is first.
        assert_eq!(ids(&list, 2), [300, 290]);
    }

    #[test]
    fn the_oldest_channels_come_from_the_server() {
        let mut list = list(1000);
        assert_eq!(list.orders().collect::<Vec<_>>(), [Newest, Oldest]);
        list.select(Oldest);
        assert_eq!((list.len(), list.get(0)), (1000, None));
        // Also a closed list needs them.
        assert_eq!(list.next(0), Some((Oldest, 1)));
        assert_eq!(list.next(20), Some((Oldest, 1)));
        // An answer from before the change does not fit.
        assert!(!list.add(Newest, 2, page(Newest, 2, 1000), 1000));
        assert_eq!(fill(&mut list, 20, 1000), 1);
        assert_eq!(ids(&list, 3), [1, 2, 3]);
        // The user stops the wait for an order.
        let mut list = self::list(302);
        assert_eq!(list.orders().count(), 5);
        list.select(Name);
        list.stop();
        assert_eq!((list.order(), list.next(20)), (Newest, None));
    }

    #[test]
    fn the_open_channel_is_not_in_the_list() {
        let mut list = list(3);
        list.set_here(Some("c2".into()));
        assert_eq!((ids(&list, 3), list.len()), (vec![3, 1], 2));
        list.set_here(None);
        assert_eq!((ids(&list, 3), list.len()), (vec![3, 2, 1], 3));
        // In a long list, the number is correct after its page is here.
        let mut list = self::list(150);
        list.set_here(Some("c149".into()));
        assert_eq!((list.len(), ids(&list, 1)), (149, vec![150]));
    }

    #[test]
    fn the_list_shows_the_changes_of_the_user() {
        let mut list = list(302);
        list.put(&channel(900), true);
        list.put(&channel(900), true);
        assert_eq!((list.len(), ids(&list, 2)), (303, vec![900, 302]));
        list.put(&channel(900), false);
        list.put(&channel(300), false);
        assert_eq!((list.len(), ids(&list, 3)), (301, vec![302, 301, 299]));
        // The last page comes again, so that no channel is missing.
        let server: Vec<Item> = page(Newest, 1, 302)
            .into_iter()
            .chain(page(Newest, 2, 302))
            .chain(page(Newest, 3, 302))
            .chain(page(Newest, 4, 302))
            .filter(|channel| channel.id != 300)
            .collect();
        while let Some((order, number)) = list.next(301) {
            let start = (number as usize - 1) * PER;
            let channels = server.iter().skip(start).take(PER).cloned().collect();
            assert!(list.add(order, number, channels, 301));
        }
        let wanted: Vec<u64> = server.iter().map(|channel| channel.id).collect();
        assert_eq!(ids(&list, 400), wanted);
    }

    #[test]
    fn a_late_server_gets_each_page_only_one_time() {
        let mut list = list(302);
        list.put(&channel(300), false);
        assert_eq!(list.next(0), None);
        assert_eq!(list.next(90), Some((Newest, 1)));
        // The answer still has the channel.
        assert!(list.add(Newest, 1, page(Newest, 1, 302), 302));
        list.correct(&channel(300), false);
        assert_eq!((list.len(), ids(&list, 3)), (301, vec![302, 301, 299]));
        assert_eq!(list.next(90), Some((Newest, 2)));
    }
}

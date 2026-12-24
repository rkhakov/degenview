//! Walls: orders resting in a market's book that are far larger than the others near the price.
//!
//! A [`WallBook`] follows one market's book, remembers since when each level has stood and lists
//! the largest ones, each with its strength: how many times the usual large order of its side it
//! is. A size alone says little (a million is nothing on BTC and everything on a small coin), and
//! a comparison with every level says as little where a fine tick spreads orders over thousands of
//! them. Pure: `service::walls` feeds it.

#[cfg(test)]
mod tests;

use crate::depth::{BookEvent, BookSync, Delta, Levels, Price, Side, Snapshot, Verdict};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, VecDeque};
use std::ops::{Bound, RangeInclusive};

/// How far from the price a wall may stand, in percent. The usual large order is measured over the
/// same span, so whatever is larger than usual is among the levels listed.
pub const SPAN_PERCENT: u8 = 5;

/// How many levels of each side are listed, largest first.
const LISTED: usize = 25;
/// The largest levels are the walls being looked for, so they do not count as usual.
const OUTLIERS: usize = 5;
/// With fewer levels than this left to measure, a side has no usual order.
const FEWEST_USUAL: usize = 5;

/// How long changes are kept for a snapshot made before them.
const RECENT_MS: i64 = 10_000;
/// A snapshot of a finely ticked book ends long before [`SPAN_PERCENT`]; the levels past it are
/// learnt as they change. After this long the usual size is within about a third of what it
/// settles at (measured on BTC, ETH and ZEC perpetuals, 2026-12-24); in the first seconds it can
/// be a sixth of it.
const SETTLES_IN_MS: i64 = 60_000;

/// Since when an order has stood, as far as its book can tell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Since {
    /// It was placed at this time.
    Placed(i64),
    /// It already stood when it was first seen, at this time.
    Seen(i64),
}

impl Since {
    pub fn ms(self) -> i64 {
        match self {
            Self::Placed(ms) | Self::Seen(ms) => ms,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wall {
    pub side: Side,
    pub price: Price,
    /// What it is worth, in the market's quote.
    pub notional: f64,
    /// How many times the usual large order of its side.
    pub strength: f64,
    /// Its distance from the price, in percent, whichever side it is on.
    pub distance: f64,
    pub since: Since,
}

#[derive(Clone, Copy, Debug)]
struct Level {
    size: f64,
    since: Since,
}

impl Level {
    /// An order being eaten is still the same order; one that more than doubles is another, placed
    /// where the last one was.
    fn resize(&mut self, size: f64, now_ms: i64) {
        if size > 2.0 * self.size {
            self.since = Since::Placed(now_ms);
        }
        self.size = size;
    }
}

type Orders = BTreeMap<Price, Level>;

pub struct WallBook {
    sync: Box<dyn BookSync>,
    /// While the book waits for a snapshot these are what stood before, to tell which of the
    /// orders in it are old.
    bids: Orders,
    asks: Orders,
    /// The prices between which every order is known. One that appears between them is new; one
    /// beyond them may have stood unseen.
    known: RangeInclusive<Price>,
    recent: VecDeque<(i64, Delta)>,
    read_ms: i64,
}

impl WallBook {
    pub fn new(sync: Box<dyn BookSync>) -> Self {
        Self {
            sync,
            bids: Orders::new(),
            asks: Orders::new(),
            known: Price::ZERO..=Price::ZERO,
            recent: VecDeque::new(),
            read_ms: 0,
        }
    }

    /// The connection dropped: what changed since is unknown.
    pub fn disconnect(&mut self) {
        self.sync.reset();
        self.recent.clear();
    }

    pub fn needs_snapshot(&self) -> bool {
        self.sync.needs_snapshot()
    }

    /// Builds the book on `snapshot`, which was asked for with `asked` levels a side, and on the
    /// changes that came since it was made. A deeper reading of a book already followed adds to
    /// what was learnt of it.
    pub fn read(&mut self, snapshot: Snapshot, asked: usize, now_ms: i64) {
        let levels = &snapshot.levels;
        let whole = |side: &[(Price, f64)]| side.len() < asked;
        let edge = |side: &[(Price, f64)], otherwise| side.last().map_or(otherwise, |last| last.0);
        let lowest = if whole(&levels.bids) {
            Price::ZERO
        } else {
            edge(&levels.bids, Price::ZERO)
        };
        let highest = if whole(&levels.asks) {
            Price::MAX
        } else {
            edge(&levels.asks, Price::MAX)
        };
        let mut bids = taken_over(&self.bids, &levels.bids, now_ms);
        let mut asks = taken_over(&self.asks, &levels.asks, now_ms);
        if self.sync.is_synced() {
            bids.extend(self.bids.range(..lowest));
            asks.extend(
                self.asks
                    .range((Bound::Excluded(highest), Bound::Unbounded)),
            );
        } else {
            self.read_ms = now_ms;
        }
        (self.bids, self.asks) = (bids, asks);
        self.known = lowest..=highest;
        self.sync.judge(&BookEvent::Snapshot(snapshot));
        for (at_ms, delta) in std::mem::take(&mut self.recent) {
            self.change(delta, at_ms);
        }
    }

    pub fn change(&mut self, delta: Delta, now_ms: i64) {
        let event = BookEvent::Delta(delta);
        let verdict = self.sync.judge(&event);
        let BookEvent::Delta(delta) = event else {
            return;
        };
        if verdict == Verdict::Apply {
            self.place(&delta.levels, now_ms);
        }
        self.recent.push_back((now_ms, delta));
        while self
            .recent
            .front()
            .is_some_and(|(at_ms, _)| now_ms - at_ms > RECENT_MS)
        {
            self.recent.pop_front();
        }
    }

    fn place(&mut self, levels: &Levels, now_ms: i64) {
        for (orders, changed) in [
            (&mut self.bids, &levels.bids),
            (&mut self.asks, &levels.asks),
        ] {
            for &(price, size) in changed {
                match orders.entry(price) {
                    Entry::Occupied(held) if size <= 0.0 => {
                        held.remove();
                    }
                    Entry::Occupied(mut held) => held.get_mut().resize(size, now_ms),
                    Entry::Vacant(_) if size <= 0.0 => {}
                    Entry::Vacant(free) => {
                        let since = if self.known.contains(&price) {
                            Since::Placed(now_ms)
                        } else {
                            Since::Seen(now_ms)
                        };
                        free.insert(Level { size, since });
                    }
                }
            }
        }
    }

    /// Halfway between the best bid and the best ask, while the book is known.
    pub fn mid(&self) -> Option<Price> {
        if !self.sync.is_synced() {
            return None;
        }
        let (bid, ask) = (
            self.bids.last_key_value()?.0,
            self.asks.first_key_value()?.0,
        );
        Some(Price::from_units((bid.units() + ask.units()) / 2))
    }

    /// How far from the price every order is known, in percent.
    pub fn reach(&self) -> Option<f64> {
        let mid = self.mid()?.as_f64();
        let below = 1.0 - self.known.start().as_f64() / mid;
        let above = self.known.end().as_f64() / mid - 1.0;
        Some(100.0 * below.min(above))
    }

    /// Whether enough of the book is known for the strengths to be right.
    pub fn is_settled(&self, now_ms: i64) -> bool {
        self.reach().is_some_and(|reach| {
            reach >= f64::from(SPAN_PERCENT) || now_ms - self.read_ms >= SETTLES_IN_MS
        })
    }

    /// The largest orders within [`SPAN_PERCENT`] of the price, by side and then size. None while
    /// the book is not known.
    pub fn walls(&self) -> Vec<Wall> {
        let Some(mid) = self.mid() else {
            return Vec::new();
        };
        let (low, high) = around(mid, SPAN_PERCENT);
        let mut walls = largest(Side::Bid, self.bids.range(low..), mid);
        walls.extend(largest(Side::Ask, self.asks.range(..=high), mid));
        walls
    }

    /// Lets go of the orders so far from the price that it would have to move a whole
    /// [`SPAN_PERCENT`] for them to be listed.
    pub fn trim(&mut self) {
        let Some(mid) = self.mid() else {
            return;
        };
        let (low, high) = around(mid, 2 * SPAN_PERCENT);
        self.bids = self.bids.split_off(&low);
        self.asks.split_off(&high);
        self.known = low.max(*self.known.start())..=high.min(*self.known.end());
    }
}

/// The orders of a snapshot's side: those that stood before keep their time.
fn taken_over(before: &Orders, levels: &[(Price, f64)], now_ms: i64) -> Orders {
    levels
        .iter()
        .filter(|(_, size)| *size > 0.0)
        .map(|&(price, size)| {
            let level = match before.get(&price) {
                Some(held) => {
                    let mut held = *held;
                    held.resize(size, now_ms);
                    held
                }
                None => Level {
                    size,
                    since: Since::Seen(now_ms),
                },
            };
            (price, level)
        })
        .collect()
}

fn around(mid: Price, percent: u8) -> (Price, Price) {
    let span = mid.units() / 100 * i128::from(percent);
    (
        Price::from_units(mid.units() - span),
        Price::from_units(mid.units() + span),
    )
}

fn largest<'a>(
    side: Side,
    orders: impl Iterator<Item = (&'a Price, &'a Level)>,
    mid: Price,
) -> Vec<Wall> {
    let mut orders: Vec<(f64, Price, Since)> = orders
        .map(|(price, level)| (price.as_f64() * level.size, *price, level.since))
        .collect();
    let larger_first = |a: &(f64, Price, Since), b: &(f64, Price, Since)| b.0.total_cmp(&a.0);
    // Books of thousands of levels are looked through every second: only the largest are sorted.
    if orders.len() > LISTED {
        orders.select_nth_unstable_by(LISTED, larger_first);
        orders.truncate(LISTED);
    }
    orders.sort_unstable_by(larger_first);
    let usual = orders.get(OUTLIERS..).unwrap_or_default();
    if usual.len() < FEWEST_USUAL {
        return Vec::new();
    }
    let usual = usual.iter().map(|order| order.0).sum::<f64>() / usual.len() as f64;
    let mid = mid.as_f64();
    orders
        .into_iter()
        .map(|(notional, price, since)| Wall {
            side,
            price,
            notional,
            strength: notional / usual,
            distance: 100.0 * (price.as_f64() / mid - 1.0).abs(),
            since,
        })
        .collect()
}

//! Walls as they are shown: what counts as one, for a chart and for the panel alike, how a chart
//! draws them, and the rows the panel lists.

#[cfg(test)]
mod tests;

use crate::model::chart::kind::Rgba;
use degenview_market_core::depth::{Price, Side};
use degenview_market_core::exchange::Market;
use degenview_market_core::market::currency::is_dollar_quote;
use degenview_market_core::walls::{Since, Wall};
use degenview_market_core::{DataSource, InstrumentId};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashSet;

/// The market whose walls a chart of `symbol` can show, named as the feed names it. A size is
/// weighed in dollars, so only for what is quoted in them.
pub fn market_of(source: DataSource, symbol: &str) -> Option<(Market, String)> {
    let instrument = InstrumentId::new(source, symbol);
    let symbol = instrument.canonical_symbol();
    let in_dollars = source
        .quote_asset(&symbol)
        .is_some_and(|quote| is_dollar_quote(&quote));
    (source == DataSource::Binance && in_dollars).then(|| (instrument.market(), symbol))
}

/// One market's walls, as the feed last looked through its book.
#[derive(Clone, Debug, PartialEq)]
pub struct MarketWalls {
    pub symbol: String,
    pub base: String,
    /// What it traded over 24 hours; `None` for a market the feed's list does not hold.
    pub quote_volume: Option<f64>,
    /// Whether enough of its book is known for the strengths to be right.
    pub settled: bool,
    pub walls: Vec<Wall>,
}

impl MarketWalls {
    /// How many minutes of the market's usual trading `wall` is worth.
    pub fn minutes(&self, wall: &Wall) -> Option<f64> {
        let a_minute = self.quote_volume? / (24.0 * 60.0);
        (a_minute > 0.0).then(|| wall.notional / a_minute)
    }

    /// The walls `threshold` lets through. A size and a strength move with every order placed
    /// around a wall, so one near a limit would come and go all the time: one that is `shown`
    /// already stays until it is well under it. On a hundred live books this almost halved the
    /// comings and goings (2026-12-24).
    pub fn over<'a>(
        &'a self,
        threshold: &'a Threshold,
        shown: impl Fn(&Wall) -> bool + 'a,
        now_ms: i64,
    ) -> impl Iterator<Item = &'a Wall> {
        self.walls.iter().filter(move |wall| {
            self.settled
                && threshold.admits(wall, true, now_ms)
                && (threshold.admits(wall, false, now_ms) || shown(wall))
        })
    }
}

/// What an order must be to count as a wall.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Threshold {
    /// In dollars.
    pub size: f64,
    /// How many times the usual large order.
    pub strength: f64,
    /// How far from the price, in percent.
    pub within: f64,
    /// How many minutes ago it was placed. About a third of the walls of perpetuals are quotes
    /// that follow the price and stand for seconds; without them they come and go half as often
    /// (measured 2026-12-24).
    pub minutes: f64,
}

// Only finite numbers are typed or read from JSON.
impl Eq for Threshold {}

impl Threshold {
    fn admits(&self, wall: &Wall, shown: bool, now_ms: i64) -> bool {
        let (floor, reach) = if shown { (0.7, 1.1) } else { (1.0, 1.0) };
        let has_stood = match wall.since {
            // Older than can be told.
            Since::Seen(_) => true,
            Since::Placed(ms) => (now_ms - ms) as f64 >= self.minutes * 60_000.0,
        };
        has_stood
            && wall.notional >= self.size * floor
            && wall.strength >= self.strength * floor
            && wall.distance <= self.within * reach
    }
}

impl Default for Threshold {
    fn default() -> Self {
        Self {
            size: 100e3,
            strength: 3.0,
            within: 3.0,
            minutes: 1.0,
        }
    }
}

/// How a chart draws its market's walls.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WallLines {
    pub visible: bool,
    pub threshold: Threshold,
    /// Whether a line says what its order is worth.
    pub sizes: bool,
    /// `None` follows the theme.
    pub bid: Option<Rgba>,
    pub ask: Option<Rgba>,
}

impl Default for WallLines {
    fn default() -> Self {
        Self {
            visible: false,
            threshold: Threshold::default(),
            sizes: true,
            bid: None,
            ask: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Sides {
    Both,
    Bids,
    Asks,
}

impl Sides {
    fn admits(self, side: Side) -> bool {
        match self {
            Self::Both => true,
            Self::Bids => side == Side::Bid,
            Self::Asks => side == Side::Ask,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum Column {
    Symbol,
    Price,
    Distance,
    Size,
    Strength,
    Minutes,
    Age,
}

impl Column {
    pub const HIDEABLE: [Column; 6] = [
        Self::Price,
        Self::Distance,
        Self::Size,
        Self::Strength,
        Self::Minutes,
        Self::Age,
    ];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Sort {
    pub column: Column,
    pub descending: bool,
}

impl Sort {
    /// A name reads A to Z and a distance nearest first; everything else starts with its largest.
    pub fn clicked(self, column: Column) -> Self {
        let descending = if self.column == column {
            !self.descending
        } else {
            !matches!(column, Column::Symbol | Column::Distance)
        };
        Self { column, descending }
    }
}

/// What the panel lists and how, as it is saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filters {
    pub market: Market,
    pub sides: Sides,
    pub threshold: Threshold,
    /// The 24 h volume a market is looked through from, in dollars.
    pub min_volume: f64,
    pub sort: Sort,
    pub hidden: Vec<Column>,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            market: Market::Perpetual,
            sides: Sides::Both,
            threshold: Threshold::default(),
            min_volume: 20e6,
            sort: Sort {
                column: Column::Strength,
                descending: true,
            },
            hidden: Vec::new(),
        }
    }
}

/// What tells one wall from another.
pub type Key = (String, Side, Price);

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub symbol: String,
    pub base: String,
    pub wall: Wall,
    pub minutes: Option<f64>,
    /// It was pulled or eaten since: only a held row is, see [`hold`].
    pub gone: bool,
}

impl Row {
    pub fn key(&self) -> Key {
        (self.symbol.clone(), self.wall.side, self.wall.price)
    }
}

/// How many of the markets a panel scans are read, of how many.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Progress {
    pub read: usize,
    pub of: usize,
}

/// The markets at or above the floor. The feed serves charts and other panels too, so it may
/// follow more.
fn scanned(markets: &[MarketWalls], min_volume: f64) -> impl Iterator<Item = &MarketWalls> {
    markets.iter().filter(move |market| {
        market
            .quote_volume
            .is_some_and(|volume| volume >= min_volume)
    })
}

pub fn progress(markets: &[MarketWalls], filters: &Filters) -> Progress {
    scanned(markets, filters.min_volume).fold(Progress::default(), |sum, market| Progress {
        read: sum.read + usize::from(market.settled),
        of: sum.of + 1,
    })
}

/// The walls `filters` lets through, in its order; `shown` are those of the rows before.
pub fn arrange(
    markets: &[MarketWalls],
    filters: &Filters,
    shown: &HashSet<Key>,
    now_ms: i64,
) -> Vec<Row> {
    let mut rows = Vec::new();
    for market in scanned(markets, filters.min_volume) {
        let was_shown =
            |wall: &Wall| shown.contains(&(market.symbol.clone(), wall.side, wall.price));
        let walls = market
            .over(&filters.threshold, was_shown, now_ms)
            .filter(|wall| filters.sides.admits(wall.side));
        rows.extend(walls.map(|wall| Row {
            symbol: market.symbol.clone(),
            base: market.base.clone(),
            wall: *wall,
            minutes: market.minutes(wall),
            gone: false,
        }));
    }
    rows.sort_by(|a, b| {
        compare(a, b, filters.sort)
            .then_with(|| a.symbol.cmp(&b.symbol))
            .then_with(|| a.wall.price.cmp(&b.wall.price))
    });
    rows
}

fn compare(a: &Row, b: &Row, sort: Sort) -> Ordering {
    let ascending = match sort.column {
        Column::Symbol => a.symbol.cmp(&b.symbol),
        Column::Price => a.wall.price.cmp(&b.wall.price),
        Column::Distance => a.wall.distance.total_cmp(&b.wall.distance),
        Column::Size => a.wall.notional.total_cmp(&b.wall.notional),
        Column::Strength => a.wall.strength.total_cmp(&b.wall.strength),
        Column::Minutes => a
            .minutes
            .unwrap_or_default()
            .total_cmp(&b.minutes.unwrap_or_default()),
        Column::Age => b.wall.since.ms().cmp(&a.wall.since.ms()),
    };
    if sort.descending {
        ascending.reverse()
    } else {
        ascending
    }
}

/// The rows while the pointer is among them: each stays where it was, one whose wall is gone is
/// marked instead of closing the gap, and new ones go last.
pub fn hold(before: &[Row], mut rows: Vec<Row>) -> Vec<Row> {
    let mut held: Vec<Row> = before
        .iter()
        .map(|row| {
            let key = row.key();
            match rows.iter().position(|now| now.key() == key) {
                Some(at) => rows.remove(at),
                None => Row {
                    gone: true,
                    ..row.clone()
                },
            }
        })
        .collect();
    held.extend(rows);
    held
}

//! The screener's table: each pair's daily change, the volume floor and the sort orders.
//!
//! Pure logic over a snapshot of 24-hour tickers. The service fetches them and the UTC-day
//! references, the view draws what [`arrange`] returns.

use crate::model::watchlist::daily_change::DailyChange;
use degenview_market_core::screener::ScreenerTicker;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;

/// What a pair's change is measured against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Basis {
    /// The price 24 hours ago, as the ticker carries it.
    Rolling24h,
    /// The previous UTC day's close, fetched per pair as a [`Reference`].
    UtcDay,
}

impl Basis {
    pub fn from_daily_change(choice: DailyChange) -> Self {
        match choice {
            DailyChange::Rolling24h => Self::Rolling24h,
            DailyChange::PreviousClose => Self::UtcDay,
        }
    }
}

/// The basis price of one UTC day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reference {
    /// Days since the epoch, UTC, of the day this price is the basis for.
    pub day: i64,
    /// The previous UTC day's close.
    pub price: f64,
}

/// A table row: a ticker with its change under the chosen basis.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub ticker: ScreenerTicker,
    /// `None` where there is no usable basis; the view shows "—".
    pub change_percent: Option<f64>,
}

/// The change of `ticker` in percent, or `None` where it cannot be told. A reference of another
/// day is never used, so after UTC midnight a row shows "—" until its new basis arrives.
pub fn change_percent(
    ticker: &ScreenerTicker,
    basis: Basis,
    reference: Option<&Reference>,
    today: i64,
) -> Option<f64> {
    let base = match basis {
        Basis::Rolling24h => ticker.open_24h,
        Basis::UtcDay => reference.filter(|r| r.day == today)?.price,
    };
    if base.is_nan() || base <= 0.0 {
        return None;
    }
    let percent = (ticker.last / base - 1.0) * 100.0;
    percent.is_finite().then_some(percent)
}

/// How the change column orders its rows; a click on its header steps through them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChangeSort {
    /// Largest move either way first.
    MovedMost,
    /// Smallest move first.
    MovedLeast,
    /// Biggest gain first.
    RiseFirst,
    /// Biggest loss first.
    FallFirst,
}

impl ChangeSort {
    /// Every order, in the order a menu lists them (the order a click steps through).
    pub const ALL: [ChangeSort; 4] = [
        Self::MovedMost,
        Self::MovedLeast,
        Self::RiseFirst,
        Self::FallFirst,
    ];

    pub fn next(self) -> Self {
        match self {
            Self::MovedMost => Self::MovedLeast,
            Self::MovedLeast => Self::RiseFirst,
            Self::RiseFirst => Self::FallFirst,
            Self::FallFirst => Self::MovedMost,
        }
    }

    /// The mark shown beside the column title.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::MovedMost => "|↓|",
            Self::MovedLeast => "|↑|",
            Self::RiseFirst => "↓",
            Self::FallFirst => "↑",
        }
    }
}

/// A column of the table, left to right. Saved by name among the hidden ones
/// (`store::screener`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Column {
    Ticker,
    Price,
    Change,
    Trades,
    Volume,
}

impl Column {
    /// The columns that can be hidden, in the table's order: all but the ticker.
    pub const HIDEABLE: [Column; 4] = [Self::Price, Self::Change, Self::Trades, Self::Volume];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
    Change(ChangeSort),
    /// Any column but [`Column::Change`], which has its own four orders.
    Other {
        column: Column,
        descending: bool,
    },
}

impl Default for Sort {
    fn default() -> Self {
        Self::Change(ChangeSort::MovedMost)
    }
}

impl Sort {
    /// The order after a click on `column`'s header.
    pub fn clicked(self, column: Column) -> Self {
        match (self, column) {
            (Self::Change(current), Column::Change) => Self::Change(current.next()),
            (_, Column::Change) => Self::default(),
            (
                Self::Other {
                    column: current,
                    descending,
                },
                _,
            ) if current == column => Self::Other {
                column,
                descending: !descending,
            },
            // A name reads A to Z; every figure starts with its largest.
            _ => Self::Other {
                column,
                descending: column != Column::Ticker,
            },
        }
    }
}

/// The rows to show: pairs at or above `min_volume`, their change under `basis`, in `sort` order.
/// Ties break by symbol, so the order is the same on every poll; rows without a change come last
/// in every change order.
pub fn arrange(
    tickers: &[ScreenerTicker],
    basis: Basis,
    references: &HashMap<String, Reference>,
    today: i64,
    min_volume: f64,
    sort: Sort,
) -> Vec<Row> {
    let mut rows: Vec<Row> = tickers
        .iter()
        .filter(|t| t.quote_volume >= min_volume)
        .map(|t| Row {
            change_percent: change_percent(t, basis, references.get(&t.symbol), today),
            ticker: t.clone(),
        })
        .collect();
    rows.sort_by(|a, b| compare(a, b, sort).then_with(|| a.ticker.symbol.cmp(&b.ticker.symbol)));
    rows
}

fn compare(a: &Row, b: &Row, sort: Sort) -> Ordering {
    match sort {
        Sort::Change(mode) => match (a.change_percent, b.change_percent) {
            (Some(x), Some(y)) => match mode {
                ChangeSort::MovedMost => y.abs().total_cmp(&x.abs()),
                ChangeSort::MovedLeast => x.abs().total_cmp(&y.abs()),
                ChangeSort::RiseFirst => y.total_cmp(&x),
                ChangeSort::FallFirst => x.total_cmp(&y),
            },
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        Sort::Other { column, descending } => {
            let (a, b) = (&a.ticker, &b.ticker);
            let ascending = match column {
                Column::Ticker => a.symbol.cmp(&b.symbol),
                Column::Price => a.last.total_cmp(&b.last),
                Column::Trades => a.trades.cmp(&b.trades),
                // The change column never reaches here; volume is the only figure left.
                Column::Volume | Column::Change => a.quote_volume.total_cmp(&b.quote_volume),
            };
            if descending {
                ascending.reverse()
            } else {
                ascending
            }
        }
    }
}

/// `rows` in the order `previous` listed their symbols, so a table the user is reading does not
/// reshuffle on every poll. New symbols follow in their given order; vanished ones are dropped.
pub fn keep_order(previous: &[String], rows: Vec<Row>) -> Vec<Row> {
    let position: HashMap<&str, usize> = previous
        .iter()
        .enumerate()
        .map(|(i, symbol)| (symbol.as_str(), i))
        .collect();
    let (mut known, new): (Vec<Row>, Vec<Row>) = rows
        .into_iter()
        .partition(|row| position.contains_key(row.ticker.symbol.as_str()));
    known.sort_by_key(|row| position[row.ticker.symbol.as_str()]);
    known.extend(new);
    known
}

/// The volume floor typed by the user: `50M`, `1.5k`, `$2B` or a plain number. Empty means no
/// floor (`0`); a negative or unreadable entry is `None`, so the caller keeps its last good value.
pub fn parse_volume(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0.0);
    }
    let text = text.strip_prefix('$').unwrap_or(text).trim();
    let (digits, scale) = match text.chars().last()?.to_ascii_uppercase() {
        'K' => (&text[..text.len() - 1], 1e3),
        'M' => (&text[..text.len() - 1], 1e6),
        'B' => (&text[..text.len() - 1], 1e9),
        _ => (text, 1.0),
    };
    let digits = digits.trim();
    // `f64::from_str` also takes "inf", "NaN" and "+5"; only plain decimals are a volume.
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let value = digits.parse::<f64>().ok()? * scale;
    value.is_finite().then_some(value)
}

#[cfg(test)]
mod tests;

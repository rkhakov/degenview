use crate::model::watchlist::daily_change::{DailyChange, day_of, day_reference};
use degenview_market_core::Kline;
use degenview_market_core::market::bucket::Grid;
use degenview_market_core::screener::{DayCandle, ScreenerTicker};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Basis {
    Rolling24h,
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DayStats {
    pub day: i64,
    /// The previous UTC day's close, or today's open for a pair listed today.
    pub reference: f64,
    pub quote_volume: f64,
    pub trades: u64,
    pub read_at_ms: i64,
}

pub const DAY_STATS_FRESH_MS: i64 = 60_000;

impl DayStats {
    pub fn is_stale(&self, now_ms: i64) -> bool {
        now_ms - self.read_at_ms >= DAY_STATS_FRESH_MS
    }
}

pub fn day_stats(candles: &[DayCandle], now_ms: i64) -> Option<DayStats> {
    let klines: Vec<Kline> = candles.iter().map(|candle| candle.kline.clone()).collect();
    let reference = day_reference(Grid::Utc, &klines, now_ms)?;
    // `day_reference` has already checked that the newest candle is today's.
    let today = candles.last()?;
    Some(DayStats {
        day: day_of(Grid::Utc, now_ms),
        reference,
        quote_volume: today.quote_volume,
        trades: today.trades,
        read_at_ms: now_ms,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub ticker: ScreenerTicker,
    pub change_percent: Option<f64>,
    pub quote_volume: Option<f64>,
    pub trades: Option<u64>,
}

impl Row {
    /// Figures of another day are never used: after UTC midnight a row shows "—" until its new
    /// day is read.
    pub fn new(
        ticker: &ScreenerTicker,
        basis: Basis,
        stats: Option<&DayStats>,
        today: i64,
    ) -> Self {
        let stats = stats.filter(|stats| stats.day == today);
        let (base, quote_volume, trades) = match basis {
            Basis::Rolling24h => (
                Some(ticker.open_24h),
                Some(ticker.quote_volume),
                Some(ticker.trades),
            ),
            Basis::UtcDay => (
                stats.map(|stats| stats.reference),
                stats.map(|stats| stats.quote_volume),
                stats.map(|stats| stats.trades),
            ),
        };
        Self {
            ticker: ticker.clone(),
            change_percent: base.and_then(|base| change_percent(ticker.last, base)),
            quote_volume,
            trades,
        }
    }
}

fn change_percent(last: f64, base: f64) -> Option<f64> {
    if base.is_nan() || base <= 0.0 {
        return None;
    }
    let percent = (last / base - 1.0) * 100.0;
    percent.is_finite().then_some(percent)
}

pub fn stands_out(percent: f64, threshold: f64) -> bool {
    percent != 0.0 && percent.abs() >= threshold
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChangeSort {
    MovedMost,
    MovedLeast,
    RiseFirst,
    FallFirst,
}

impl ChangeSort {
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

    pub fn symbol(self) -> &'static str {
        match self {
            Self::MovedMost => "|↓|",
            Self::MovedLeast => "|↑|",
            Self::RiseFirst => "↓",
            Self::FallFirst => "↑",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Column {
    Ticker,
    Price,
    Change,
    Trades,
    Volume,
}

impl Column {
    pub const HIDEABLE: [Column; 4] = [Self::Price, Self::Change, Self::Trades, Self::Volume];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
    Change(ChangeSort),
    Other { column: Column, descending: bool },
}

impl Default for Sort {
    fn default() -> Self {
        Self::Change(ChangeSort::MovedMost)
    }
}

impl Sort {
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

/// A pair whose UTC day is not read yet is filtered by its 24 h volume, which is never less than
/// the day's. Ties break by symbol so the order is stable between polls.
pub fn arrange(
    tickers: &[ScreenerTicker],
    basis: Basis,
    days: &HashMap<String, DayStats>,
    today: i64,
    min_volume: f64,
    sort: Sort,
) -> Vec<Row> {
    let mut rows: Vec<Row> = tickers
        .iter()
        .filter(|t| t.quote_volume >= min_volume)
        .map(|t| Row::new(t, basis, days.get(&t.symbol), today))
        .filter(|row| row.quote_volume.is_none_or(|volume| volume >= min_volume))
        .collect();
    rows.sort_by(|a, b| compare(a, b, sort).then_with(|| a.ticker.symbol.cmp(&b.ticker.symbol)));
    rows
}

fn compare(a: &Row, b: &Row, sort: Sort) -> Ordering {
    match sort {
        Sort::Change(mode) => known_first(a.change_percent, b.change_percent, |x, y| match mode {
            ChangeSort::MovedMost => y.abs().total_cmp(&x.abs()),
            ChangeSort::MovedLeast => x.abs().total_cmp(&y.abs()),
            ChangeSort::RiseFirst => y.total_cmp(&x),
            ChangeSort::FallFirst => x.total_cmp(&y),
        }),
        Sort::Other { column, descending } => {
            let toward = |ascending: Ordering| {
                if descending {
                    ascending.reverse()
                } else {
                    ascending
                }
            };
            match column {
                Column::Ticker => toward(a.ticker.symbol.cmp(&b.ticker.symbol)),
                Column::Price => toward(a.ticker.last.total_cmp(&b.ticker.last)),
                Column::Trades => known_first(a.trades, b.trades, |x, y| toward(x.cmp(&y))),
                Column::Volume | Column::Change => {
                    known_first(a.quote_volume, b.quote_volume, |x, y| {
                        toward(x.total_cmp(&y))
                    })
                }
            }
        }
    }
}

fn known_first<T>(a: Option<T>, b: Option<T>, order: impl Fn(T, T) -> Ordering) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => order(x, y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Keeps a table the user is reading from reshuffling on every poll.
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

pub fn parse_threshold(text: &str) -> Option<f64> {
    let text = text.trim();
    let digits = text.strip_suffix('%').unwrap_or(text).trim();
    if digits.is_empty() {
        return Some(0.0);
    }
    if !digits.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let value = digits.parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

#[cfg(test)]
mod tests;

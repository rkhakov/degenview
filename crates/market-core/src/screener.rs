use crate::market::kline::Kline;

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenerTicker {
    pub symbol: String,
    pub base: String,
    pub last: f64,
    /// The price 24 hours ago (a rolling window, not a calendar day).
    pub open_24h: f64,
    pub quote_volume: f64,
    pub trades: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DayCandle {
    pub kline: Kline,
    pub quote_volume: f64,
    pub trades: u64,
}

/// One pair's UTC day so far, as a venue reports many pairs at once (a bulk request or a socket).
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenerDay {
    /// As the app names it.
    pub symbol: String,
    pub open_time: i64,
    pub open: f64,
    pub quote_volume: f64,
    pub trades: u64,
}

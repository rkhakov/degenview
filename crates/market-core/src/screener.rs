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

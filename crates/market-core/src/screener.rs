//! One row of a market screener: a crypto pair's 24-hour ticker.

/// A pair's 24-hour ticker, as a screener lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenerTicker {
    /// The app's name for the market: `BTCUSDT.P` on perpetuals, `BTCUSDT` on spot.
    pub symbol: String,
    /// The coin, `BTC`.
    pub base: String,
    pub last: f64,
    /// The price 24 hours ago (a rolling window, not a calendar day).
    pub open_24h: f64,
    /// Traded value over 24 hours, in the quote currency (a dollar figure).
    pub quote_volume: f64,
    /// Trades over 24 hours.
    pub trades: u64,
}

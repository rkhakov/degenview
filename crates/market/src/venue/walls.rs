//! An exchange whose books can be looked through for walls, many markets at once. The feed
//! (`service::walls`) holds a `dyn WallSource` and never knows which exchange it runs on.
//!
//! Markets are named as the app names them (`BTCUSDT.P` is a perpetual).

use crate::error::ProviderError;
use crate::venue::screener::ScreenerTicker;
use crate::venue::socket::Session;
use degenview_market_core::depth::{BookSync, Delta, Snapshot};
use degenview_market_core::exchange::Market;
use std::time::Duration;

pub trait WallSource: Send + Sync {
    /// The markets worth looking through, with what each traded over 24 hours.
    fn tickers(&self, market: Market) -> Result<Vec<ScreenerTicker>, ProviderError>;

    /// How a book of `market` can be read, the shallowest and cheapest first.
    fn readings(&self, market: Market) -> &'static [Reading];

    /// The book of `symbol`. Never retried by the venue: the feed owns backoff.
    fn read_book(&self, symbol: &str, reading: Reading) -> Result<Snapshot, ProviderError>;

    /// The rules that judge the changes of a book of `market`.
    fn book_sync(&self, market: Market) -> Box<dyn BookSync>;

    /// The one socket of `market`'s book changes. What it carries is asked for with
    /// [`Self::streams`].
    fn socket(&self, market: Market) -> Session;

    /// The messages that ask for the changes of `symbols`, or that stop them.
    fn streams(&self, symbols: &[String], wanted: bool) -> Vec<String>;

    /// The market a message is about and what changed in its book; `None` for any other message.
    fn parse_change(&self, market: Market, text: &str) -> Option<(String, Delta)>;
}

/// One way to read a book over REST.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reading {
    /// How many levels a side it asks for.
    pub levels: usize,
    /// What the exchange charges for it.
    pub weight: u16,
    /// How long after asking for it the next one may be asked for.
    pub rest: Duration,
}

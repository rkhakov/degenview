//! The screener's feed: Binance's whole 24-hour ticker of one market, polled while a panel looks,
//! and the previous UTC day's close of each pair, looked up one by one when the change is measured
//! against the UTC day.
//!
//! Two threads on one [`Stream`] share a [`State`]: the poll worker asks for the tickers every
//! [`backoff`] (5 s, longer after failures) and the reference worker fills the day's references at
//! most a few a second. Both end when the viewer's [`Lease`] lapses, so nothing is asked for while
//! every screener panel is closed. The viewer says what it wants ([`Want`]) through the state; the
//! threads read it before each request.

use crate::clock::now_ms;
use crate::model::screener::{Basis, Reference};
use crate::model::watchlist::daily_change::{day_of, day_reference, reference_candles};
use crate::service::glance_klines;
use crate::service::notify::Notify;
pub use crate::service::stream::Lease;
use crate::service::stream::{Stream, Worker};
use degenview_market::error::ProviderError;
use degenview_market_core::DataSource;
use degenview_market_core::exchange::Market;
use degenview_market_core::lock::lock;
use degenview_market_core::market::bucket::Grid;
use degenview_market_core::screener::ScreenerTicker;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The wait between two polls that went well.
const POLL_EVERY: Duration = Duration::from_secs(5);
/// The waits after one, two, three and four or more failed polls in a row.
const BACKOFF: [Duration; 4] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];
/// The wait between two reference lookups: at most five a second.
const LOOKUP_EVERY: Duration = Duration::from_millis(200);
/// How often a waiting thread looks whether the viewer changed what it wants.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// The reference worker's wait when it has nothing to look up.
const IDLE: Duration = Duration::from_secs(1);

/// What a request for one market's tickers is: Binance's in the app, a fake in tests.
pub type Fetch = Arc<dyn Fn(Market) -> Result<Vec<ScreenerTicker>, ProviderError> + Send + Sync>;

/// Binance's whole 24-hour ticker, through the app's venues.
pub fn binance() -> Fetch {
    Arc::new(|market| {
        crate::service::wiring::venues()
            .binance
            .screener_tickers(market)
    })
}

/// The wait after `failures` failed polls in a row: the poll interval when none failed.
pub fn backoff(failures: u32) -> Duration {
    match failures {
        0 => POLL_EVERY,
        n => BACKOFF[(n as usize - 1).min(BACKOFF.len() - 1)],
    }
}

/// The pairs at or above `min_volume` with no reference for `today`, busiest first.
pub fn references_due(
    tickers: &[ScreenerTicker],
    references: &HashMap<String, Reference>,
    min_volume: f64,
    today: i64,
) -> Vec<String> {
    let mut due: Vec<&ScreenerTicker> = tickers
        .iter()
        .filter(|ticker| ticker.quote_volume >= min_volume)
        .filter(|ticker| {
            references
                .get(&ticker.symbol)
                .is_none_or(|reference| reference.day != today)
        })
        .collect();
    due.sort_by(|a, b| b.quote_volume.total_cmp(&a.quote_volume));
    due.into_iter()
        .map(|ticker| ticker.symbol.clone())
        .collect()
}

/// What a panel shows: the latest tickers of one market and the day's references.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub market: Market,
    pub tickers: Arc<Vec<ScreenerTicker>>,
    /// By symbol; only those of today are used.
    pub references: Arc<HashMap<String, Reference>>,
    /// When the tickers came, in milliseconds since the epoch; `None` before the first.
    pub fetched_at_ms: Option<i64>,
    /// Why the last poll failed; the tickers before it stay.
    pub error: Option<ProviderError>,
    /// No answer yet for this market.
    pub loading: bool,
}

/// What the viewer wants the feed to fetch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Want {
    pub market: Market,
    pub basis: Basis,
    /// The volume floor: references are looked up for the pairs at or above it.
    pub min_volume: f64,
}

/// What the viewer and the feed's threads share.
pub struct State {
    want: Want,
    snapshot: Snapshot,
    /// Failed polls in a row.
    failures: u32,
}

impl State {
    pub fn new(want: Want) -> Self {
        Self {
            want,
            snapshot: Snapshot {
                market: want.market,
                tickers: Arc::default(),
                references: Arc::default(),
                fetched_at_ms: None,
                error: None,
                loading: true,
            },
            failures: 0,
        }
    }

    /// Takes what the viewer wants now. Another market drops what was shown of the last one.
    pub fn set_want(&mut self, want: Want) {
        if want.market != self.want.market {
            self.snapshot = Self::new(want).snapshot;
        }
        self.want = want;
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.clone()
    }
}

/// One poll: fetches the wanted market's tickers without holding the state, and keeps the answer
/// only if that market is still wanted. A failure keeps the rows shown and counts towards the
/// backoff. Answers the market it fetched.
pub(super) fn round(
    state: &Mutex<State>,
    fetch: impl Fn(Market) -> Result<Vec<ScreenerTicker>, ProviderError>,
) -> Market {
    let market = lock(state).want.market;
    let answer = fetch(market);
    let mut state = lock(state);
    if state.want.market != market {
        return market;
    }
    match answer {
        Ok(tickers) => {
            state.snapshot.tickers = Arc::new(tickers);
            state.snapshot.fetched_at_ms = Some(now_ms());
            state.snapshot.error = None;
            state.failures = 0;
        }
        Err(error) => {
            state.snapshot.error = Some(error);
            state.failures = state.failures.saturating_add(1);
        }
    }
    state.snapshot.loading = false;
    market
}

/// The running threads; dropping it ends them.
pub struct ScreenerFeed {
    stream: Stream,
}

impl ScreenerFeed {
    /// Starts the poll and the reference workers on `state`, while `lease` is held.
    pub fn start(state: Arc<Mutex<State>>, lease: Lease, repaint: Notify, fetch: Fetch) -> Self {
        let stream = Stream::new(lease, repaint);
        let polled = Arc::clone(&state);
        stream.spawn(move |worker| poll(worker, &polled, &*fetch));
        stream.spawn(move |worker| fill_references(worker, &state));
        Self { stream }
    }

    /// Whether both threads still run. They end once the lease lapses, and then a new feed is
    /// needed.
    pub fn is_running(&self) -> bool {
        self.stream.is_running()
    }
}

/// The poll worker: a round, then the wait [`backoff`] says, cut short when the viewer switches
/// market.
fn poll(
    worker: &Worker,
    state: &Mutex<State>,
    fetch: &(dyn Fn(Market) -> Result<Vec<ScreenerTicker>, ProviderError> + Send + Sync),
) {
    while worker.is_wanted() {
        let fetched = round(state, fetch);
        worker.wake();
        let wait = backoff(lock(state).failures);
        let mut waited = Duration::ZERO;
        while waited < wait {
            if !worker.pause(LOOK_EVERY) {
                return;
            }
            waited += LOOK_EVERY;
            if lock(state).want.market != fetched {
                break;
            }
        }
    }
}

/// The reference worker: while the change is measured against the UTC day, looks up the previous
/// day's close of each pair that lacks one for today, busiest first, one at a time.
fn fill_references(worker: &Worker, state: &Mutex<State>) {
    let mut refused = 0;
    while worker.is_wanted() {
        let today = day_of(Grid::Utc, now_ms());
        let (want, due) = {
            let mut state = lock(state);
            let references = &mut state.snapshot.references;
            if references.values().any(|reference| reference.day != today) {
                Arc::make_mut(references).retain(|_, reference| reference.day == today);
            }
            let want = state.want;
            let due = match want.basis {
                Basis::UtcDay => references_due(
                    &state.snapshot.tickers,
                    &state.snapshot.references,
                    want.min_volume,
                    today,
                ),
                Basis::Rolling24h => Vec::new(),
            };
            (want, due)
        };
        if due.is_empty() {
            if !worker.pause(IDLE) {
                return;
            }
            continue;
        }
        for symbol in due {
            if lock(state).want != want {
                break;
            }
            let now = now_ms();
            let (timeframe, count) = reference_candles(Grid::Utc, now);
            match glance_klines(DataSource::Binance, &symbol, timeframe, count as u32) {
                Ok(candles) => {
                    refused = 0;
                    if let Some(price) = day_reference(Grid::Utc, &candles, now) {
                        let mut state = lock(state);
                        if state.want.market == want.market {
                            let day = day_of(Grid::Utc, now);
                            Arc::make_mut(&mut state.snapshot.references)
                                .insert(symbol, Reference { day, price });
                            drop(state);
                            worker.wake();
                        }
                    }
                }
                Err(error) if error.is_rate_limited() => {
                    refused += 1;
                    if !worker.pause(backoff(refused)) {
                        return;
                    }
                    break;
                }
                // Stays due: tried again on the next pass.
                Err(_) => {}
            }
            if !worker.pause(LOOKUP_EVERY) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests;

//! The screener's feed: Binance's whole 24-hour ticker of one market, polled while a panel looks,
//! and the previous UTC day's close of each pair, looked up one by one when the change is measured
//! against the UTC day.
//!
//! Two threads on one [`Stream`] share a [`State`]: the poll worker asks for the tickers every
//! [`backoff`] (5 s, longer after failures, longest after a rate limit or a ban) and the reference
//! worker fills the day's references at most four a second, and backs off as the poll does when a
//! lookup fails, and rests while the poll fails. Both end when the viewer's [`Lease`] lapses, so
//! nothing is asked for while every screener panel is closed. The backoff outlives them: it is
//! kept in the `State` as the time before which nothing is asked, so a feed started again (a
//! panel reopened) waits out what is left of it. A feed serves one market; the viewer says what
//! else it wants ([`Want`]) through the state, and the threads read it before each request.

use crate::clock::now_ms;
use crate::model::screener::{Basis, Reference};
use crate::model::watchlist::daily_change::{day_of, day_reference, reference_candles};
use crate::service::glance_klines;
use crate::service::notify::Notify;
pub use crate::service::stream::Lease;
use crate::service::stream::{Stream, Worker};
use degenview_market::error::{ErrorKind, ProviderError};
use degenview_market::ports::http;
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
/// The waits after one, two, three and four or more failures in a row.
const BACKOFF: [Duration; 4] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];
/// The waits when the last failure was a rate limit or a ban ([`is_ban`]): Binance bans an
/// address that asks on through 429s for minutes, then days, so the feed stays away longer.
/// `Retry-After` is not read; this ladder stands in for it.
const BAN_BACKOFF: [Duration; 4] = [
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
];
/// The wait between two reference lookups: at most four a second, which is also all the
/// worker's pause can do, as it sleeps in 250 ms slices.
const LOOKUP_EVERY: Duration = Duration::from_millis(250);
/// The reference worker's wait when it has nothing to look up.
const IDLE: Duration = Duration::from_secs(1);
/// How long a pair whose candles gave no reference, or whose lookup failed on its own account,
/// waits before it is asked again.
const NOT_FOUND_AGAIN_AFTER: Duration = Duration::from_secs(10 * 60);
/// How long into the UTC day a pair without a reference is asked again soon: Binance's clock and
/// ours differ by a little, and the closed day's candle may not be there yet.
const DAY_TURN: Duration = Duration::from_secs(10 * 60);
/// How long such a pair waits.
const NOT_FOUND_AT_DAY_TURN_AGAIN_AFTER: Duration = Duration::from_secs(60);
/// A UTC day, in milliseconds.
const DAY_MS: i64 = 86_400_000;

/// What a request for one market's tickers is: Binance's in the app, a fake in tests.
pub type Fetch = Arc<dyn Fn(Market) -> Result<Vec<ScreenerTicker>, ProviderError> + Send + Sync>;

/// What a lookup of one pair's reference is: the previous UTC day's close of `symbol` as of
/// `now_ms`, `None` when its candles give none. Binance's candles in the app, a fake in tests.
pub type Lookup = Arc<dyn Fn(&str, i64) -> Result<Option<f64>, ProviderError> + Send + Sync>;

/// The previous UTC day's close from Binance's daily candles, through the app's venues.
pub fn binance_reference() -> Lookup {
    Arc::new(|symbol, now_ms| {
        let (timeframe, count) = reference_candles(Grid::Utc, now_ms);
        let candles = glance_klines(DataSource::Binance, symbol, timeframe, count as u32)?;
        Ok(day_reference(Grid::Utc, &candles, now_ms))
    })
}

/// Binance's whole 24-hour ticker, through the app's venues.
pub fn binance() -> Fetch {
    Arc::new(|market| {
        crate::service::wiring::venues()
            .binance
            .screener_tickers(market)
    })
}

/// The wait after `failures` failed polls in a row, on the longer ladder when the last was a
/// rate limit or a ban: the poll interval when none failed.
pub fn backoff(failures: u32, banned: bool) -> Duration {
    let ladder = if banned { &BAN_BACKOFF } else { &BACKOFF };
    match failures {
        0 => POLL_EVERY,
        n => ladder[(n as usize - 1).min(ladder.len() - 1)],
    }
}

/// Whether `error` says Binance wants fewer requests from this address: a 429, or a ban (418, or
/// 403 from its firewall). The whole ticker reads both bans as `Blocked`; the candles a reference
/// is looked up in give them no meaning, so they come as the bare status.
fn is_ban(error: &ProviderError) -> bool {
    error.is_rate_limited()
        || matches!(
            error.kind,
            ErrorKind::Blocked | ErrorKind::Transport(http::Error::Status(403 | 418))
        )
}

/// The failures in a row of one kind of request, and the time before which it is not made again.
#[derive(Debug, Default)]
struct Backoff {
    failures: u32,
    /// Nothing is asked before then (ms since the epoch); kept across restarts of the feed.
    not_before_ms: i64,
}

impl Backoff {
    /// Counts a failure at `now_ms` and answers the wait it calls for.
    fn failed(&mut self, error: &ProviderError, now_ms: i64) -> Duration {
        self.failures = self.failures.saturating_add(1);
        let wait = backoff(self.failures, is_ban(error));
        self.wait(now_ms, wait);
        wait
    }

    fn succeeded(&mut self) {
        self.failures = 0;
    }

    fn wait(&mut self, now_ms: i64, wait: Duration) {
        self.not_before_ms = now_ms + wait.as_millis() as i64;
    }

    /// What is left of the wait at `now_ms`, if any. A remainder longer than any step of the
    /// ladders can only come from a clock set back since: the wait is over, so the next round
    /// runs and sets `not_before_ms` again from the new clock.
    fn remaining(&self, now_ms: i64) -> Option<Duration> {
        let longest = BAN_BACKOFF[BAN_BACKOFF.len() - 1].max(BACKOFF[BACKOFF.len() - 1]);
        let left = Duration::from_millis(u64::try_from(self.not_before_ms - now_ms).ok()?);
        (left <= longest)
            .then_some(left)
            .filter(|left| !left.is_zero())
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

/// What the viewer and the feed's threads share. Bound to one market for good.
pub struct State {
    want: Want,
    snapshot: Snapshot,
    /// The polls' failures in a row and when the next may be made.
    poll: Backoff,
    /// The reference lookups' failures in a row and when the next may be made.
    lookups: Backoff,
    /// Pairs that gave no reference, and from when they may be asked again (ms).
    not_before: HashMap<String, i64>,
    /// The UTC day the references and `not_before` are of.
    day: i64,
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
            poll: Backoff::default(),
            lookups: Backoff::default(),
            not_before: HashMap::new(),
            day: 0,
        }
    }

    /// Takes what the viewers want now: the basis and floor, never another market.
    pub fn set_want(&mut self, want: Want) {
        debug_assert_eq!(want.market, self.want.market, "a feed serves one market");
        self.want = Want {
            market: self.want.market,
            ..want
        };
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.clone()
    }
}

/// One step of the poll worker at `now_ms`: a [`round`] unless the last one's wait is not over
/// (a feed started again inside it). Answers how long to wait before the next step.
pub(super) fn poll_step(
    state: &Mutex<State>,
    now_ms: i64,
    fetch: impl Fn(Market) -> Result<Vec<ScreenerTicker>, ProviderError>,
) -> Duration {
    if let Some(left) = lock(state).poll.remaining(now_ms) {
        return left;
    }
    round(state, now_ms, fetch)
}

/// One poll at `now_ms`: fetches the feed's market's tickers without holding the state. A failure
/// keeps the rows shown and counts towards the backoff. Answers the wait [`backoff`] says, which
/// the state keeps.
pub(super) fn round(
    state: &Mutex<State>,
    now_ms: i64,
    fetch: impl Fn(Market) -> Result<Vec<ScreenerTicker>, ProviderError>,
) -> Duration {
    let market = lock(state).want.market;
    let answer = fetch(market);
    let mut state = lock(state);
    state.snapshot.loading = false;
    match answer {
        Ok(tickers) => {
            state.snapshot.tickers = Arc::new(tickers);
            state.snapshot.fetched_at_ms = Some(now_ms);
            state.snapshot.error = None;
            state.poll.succeeded();
            state.poll.wait(now_ms, POLL_EVERY);
            POLL_EVERY
        }
        Err(error) => {
            let wait = state.poll.failed(&error, now_ms);
            state.snapshot.error = Some(error);
            wait
        }
    }
}

/// The running threads; dropping it ends them.
pub struct ScreenerFeed {
    stream: Stream,
}

impl ScreenerFeed {
    /// Starts the poll and the reference workers on `state`, while `lease` is held.
    pub fn start(
        state: Arc<Mutex<State>>,
        lease: Lease,
        repaint: Notify,
        fetch: Fetch,
        lookup: Lookup,
    ) -> Self {
        let stream = Stream::new(lease, repaint);
        let polled = Arc::clone(&state);
        stream.spawn(move |worker| poll(worker, &polled, &*fetch));
        stream.spawn(move |worker| fill_references(worker, &state, &*lookup));
        Self { stream }
    }

    /// Whether both threads still run. They end once the lease lapses, and then a new feed is
    /// needed.
    pub fn is_running(&self) -> bool {
        self.stream.is_running()
    }
}

/// The poll worker: [`poll_step`] after step, pausing what each says.
fn poll(
    worker: &Worker,
    state: &Mutex<State>,
    fetch: &(dyn Fn(Market) -> Result<Vec<ScreenerTicker>, ProviderError> + Send + Sync),
) {
    while worker.is_wanted() {
        let wait = poll_step(state, now_ms(), fetch);
        worker.wake();
        if !worker.pause(wait) {
            return;
        }
    }
}

/// The reference worker: [`reference_step`] after step, pausing what each says.
fn fill_references(worker: &Worker, state: &Mutex<State>, lookup: &LookupFn) {
    while worker.is_wanted() {
        let step = reference_step(state, lookup, now_ms());
        if step.changed {
            worker.wake();
        }
        if !worker.pause(step.wait) {
            return;
        }
    }
}

type LookupFn = dyn Fn(&str, i64) -> Result<Option<f64>, ProviderError> + Send + Sync;

/// What one reference step did: how long to wait before the next, and whether the references
/// changed.
#[derive(Debug)]
pub(super) struct Step {
    pub wait: Duration,
    pub changed: bool,
}

/// One step of the reference worker at `now_ms`: drops what belongs to another UTC day, then,
/// while the change is measured against the UTC day, the poll is not failing and the lookups'
/// backoff is over, looks up the busiest pair that lacks today's reference, holding no lock while
/// it asks. A lookup refused for the network's sake (a transport failure, a rate limit, a ban)
/// backs off on the poll's ladders. A pair that gave no reference, or whose lookup failed on its
/// own account (a malformed answer, a refusal), rests ten minutes and the next is asked; a pair
/// without one in the first minutes of the UTC day rests a minute.
pub(super) fn reference_step(
    state: &Mutex<State>,
    lookup: impl Fn(&str, i64) -> Result<Option<f64>, ProviderError>,
    now_ms: i64,
) -> Step {
    let today = day_of(Grid::Utc, now_ms);
    let (symbol, mut changed) = {
        let mut state = lock(state);
        let mut changed = false;
        if state.day != today {
            state.day = today;
            state.not_before.clear();
            let references = &mut state.snapshot.references;
            if references.values().any(|reference| reference.day != today) {
                Arc::make_mut(references).retain(|_, reference| reference.day == today);
                changed = true;
            }
        }
        state.not_before.retain(|_, until| *until > now_ms);
        if state.want.basis != Basis::UtcDay || state.poll.failures > 0 {
            return Step {
                wait: IDLE,
                changed,
            };
        }
        if let Some(left) = state.lookups.remaining(now_ms) {
            return Step {
                wait: left,
                changed,
            };
        }
        let due = references_due(
            &state.snapshot.tickers,
            &state.snapshot.references,
            state.want.min_volume,
            today,
        );
        let symbol = due
            .into_iter()
            .find(|symbol| !state.not_before.contains_key(symbol));
        let Some(symbol) = symbol else {
            return Step {
                wait: IDLE,
                changed,
            };
        };
        (symbol, changed)
    };
    let answer = lookup(&symbol, now_ms);
    let mut state = lock(state);
    let wait = match answer {
        Ok(Some(price)) => {
            state.lookups.succeeded();
            Arc::make_mut(&mut state.snapshot.references)
                .insert(symbol, Reference { day: today, price });
            changed = true;
            LOOKUP_EVERY
        }
        Ok(None) => {
            state.lookups.succeeded();
            let into_the_day = Duration::from_millis(now_ms.rem_euclid(DAY_MS) as u64);
            let rest = if into_the_day < DAY_TURN {
                NOT_FOUND_AT_DAY_TURN_AGAIN_AFTER
            } else {
                NOT_FOUND_AGAIN_AFTER
            };
            state
                .not_before
                .insert(symbol, now_ms + rest.as_millis() as i64);
            LOOKUP_EVERY
        }
        Err(error) if is_ban(&error) || matches!(error.kind, ErrorKind::Transport(_)) => {
            state.lookups.failed(&error, now_ms)
        }
        // The pair's own trouble: the others are not held up by it.
        Err(_) => {
            let until = now_ms + NOT_FOUND_AGAIN_AFTER.as_millis() as i64;
            state.not_before.insert(symbol, until);
            LOOKUP_EVERY
        }
    };
    Step { wait, changed }
}

#[cfg(test)]
mod tests;

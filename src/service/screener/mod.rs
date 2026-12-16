use crate::clock::now_ms;
use crate::model::screener::{Basis, DayStats, day_stats};
use crate::model::watchlist::daily_change::day_of;
use crate::service::notify::Notify;
pub use crate::service::stream::Lease;
use crate::service::stream::{Stream, Worker};
use degenview_market::error::{ErrorKind, ProviderError};
use degenview_market::ports::http;
use degenview_market_core::exchange::Market;
use degenview_market_core::lock::lock;
use degenview_market_core::market::bucket::Grid;
use degenview_market_core::screener::ScreenerTicker;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const POLL_EVERY: Duration = Duration::from_secs(5);
const BACKOFF: [Duration; 4] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];
/// Binance bans an address that keeps asking through 429s for minutes, then days. This ladder
/// stands in for `Retry-After`, which is not read.
const BAN_BACKOFF: [Duration; 4] = [
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
];
const LOOKUP_EVERY: Duration = Duration::from_millis(250);
const IDLE: Duration = Duration::from_secs(1);
const NOT_FOUND_AGAIN_AFTER: Duration = Duration::from_secs(10 * 60);
/// Binance may not have closed the day's candle yet by our clock, so early in the day a missing
/// day is asked again sooner.
const DAY_TURN: Duration = Duration::from_secs(10 * 60);
const NOT_FOUND_AT_DAY_TURN_AGAIN_AFTER: Duration = Duration::from_secs(60);
const DAY_MS: i64 = 86_400_000;

pub type Fetch = Arc<dyn Fn(Market) -> Result<Vec<ScreenerTicker>, ProviderError> + Send + Sync>;

pub type Lookup = Arc<LookupFn>;

type LookupFn = dyn Fn(&str, i64) -> Result<Option<DayStats>, ProviderError> + Send + Sync;

pub fn binance_day() -> Lookup {
    Arc::new(|symbol, now_ms| {
        let candles = crate::service::wiring::venues()
            .binance
            .screener_days(symbol)?;
        Ok(day_stats(&candles, now_ms))
    })
}

pub fn binance() -> Fetch {
    Arc::new(|market| {
        crate::service::wiring::venues()
            .binance
            .screener_tickers(market)
    })
}

pub fn backoff(failures: u32, banned: bool) -> Duration {
    let ladder = if banned { &BAN_BACKOFF } else { &BACKOFF };
    match failures {
        0 => POLL_EVERY,
        n => ladder[(n as usize - 1).min(ladder.len() - 1)],
    }
}

fn is_ban(error: &ProviderError) -> bool {
    error.is_rate_limited()
        || matches!(
            error.kind,
            ErrorKind::Blocked | ErrorKind::Transport(http::Error::Status(403 | 418))
        )
}

#[derive(Debug, Default)]
struct Backoff {
    failures: u32,
    not_before_ms: i64,
}

impl Backoff {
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

    /// A remainder longer than any step of the ladders can only come from a clock set back: the
    /// wait is treated as over.
    fn remaining(&self, now_ms: i64) -> Option<Duration> {
        let longest = BAN_BACKOFF[BAN_BACKOFF.len() - 1].max(BACKOFF[BACKOFF.len() - 1]);
        let left = Duration::from_millis(u64::try_from(self.not_before_ms - now_ms).ok()?);
        (left <= longest)
            .then_some(left)
            .filter(|left| !left.is_zero())
    }
}

pub fn days_due(
    tickers: &[ScreenerTicker],
    days: &HashMap<String, DayStats>,
    min_volume: f64,
    today: i64,
    now_ms: i64,
) -> Vec<String> {
    let mut missing: Vec<&ScreenerTicker> = Vec::new();
    let mut stale: Vec<(&ScreenerTicker, i64)> = Vec::new();
    for ticker in tickers
        .iter()
        .filter(|ticker| ticker.quote_volume >= min_volume)
    {
        match days.get(&ticker.symbol).filter(|stats| stats.day == today) {
            None => missing.push(ticker),
            Some(stats) if stats.is_stale(now_ms) => stale.push((ticker, stats.read_at_ms)),
            Some(_) => {}
        }
    }
    missing.sort_by(|a, b| b.quote_volume.total_cmp(&a.quote_volume));
    stale.sort_by_key(|&(_, read_at_ms)| read_at_ms);
    missing
        .into_iter()
        .chain(stale.into_iter().map(|(ticker, _)| ticker))
        .map(|ticker| ticker.symbol.clone())
        .collect()
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub market: Market,
    pub tickers: Arc<Vec<ScreenerTicker>>,
    pub days: Arc<HashMap<String, DayStats>>,
    pub fetched_at_ms: Option<i64>,
    pub error: Option<ProviderError>,
    pub loading: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Want {
    pub market: Market,
    pub basis: Basis,
    pub min_volume: f64,
}

pub struct State {
    want: Want,
    snapshot: Snapshot,
    poll: Backoff,
    lookups: Backoff,
    not_before: HashMap<String, i64>,
    day: i64,
}

impl State {
    pub fn new(want: Want) -> Self {
        Self {
            want,
            snapshot: Snapshot {
                market: want.market,
                tickers: Arc::default(),
                days: Arc::default(),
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

pub struct ScreenerFeed {
    stream: Stream,
}

impl ScreenerFeed {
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
        stream.spawn(move |worker| read_days(worker, &state, &*lookup));
        Self { stream }
    }

    pub fn is_running(&self) -> bool {
        self.stream.is_running()
    }
}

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

fn read_days(worker: &Worker, state: &Mutex<State>, lookup: &LookupFn) {
    while worker.is_wanted() {
        let step = day_step(state, lookup, now_ms());
        if step.changed {
            worker.wake();
        }
        if !worker.pause(step.wait) {
            return;
        }
    }
}

#[derive(Debug)]
pub(super) struct Step {
    pub wait: Duration,
    pub changed: bool,
}

pub(super) fn day_step(
    state: &Mutex<State>,
    lookup: impl Fn(&str, i64) -> Result<Option<DayStats>, ProviderError>,
    now_ms: i64,
) -> Step {
    let today = day_of(Grid::Utc, now_ms);
    let (symbol, mut changed) = {
        let mut state = lock(state);
        let mut changed = false;
        if state.day != today {
            state.day = today;
            state.not_before.clear();
            let days = &mut state.snapshot.days;
            if days.values().any(|stats| stats.day != today) {
                Arc::make_mut(days).retain(|_, stats| stats.day == today);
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
        let due = days_due(
            &state.snapshot.tickers,
            &state.snapshot.days,
            state.want.min_volume,
            today,
            now_ms,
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
        Ok(Some(stats)) => {
            state.lookups.succeeded();
            Arc::make_mut(&mut state.snapshot.days).insert(symbol, stats);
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

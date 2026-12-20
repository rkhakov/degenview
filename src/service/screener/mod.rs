use crate::clock::now_ms;
use crate::model::screener::{Basis, DayStats, day_stats, record, tallied};
use crate::model::watchlist::daily_change::day_of;
use crate::service::net::ws::Changes;
use crate::service::notify::Notify;
pub use crate::service::stream::Lease;
use crate::service::stream::{Stream, Worker};
use degenview_market::error::{ErrorKind, ProviderError};
use degenview_market::ports::http;
use degenview_market::venue::socket::Session;
use degenview_market_core::exchange::Market;
use degenview_market_core::lock::lock;
use degenview_market_core::market::bucket::Grid;
use degenview_market_core::screener::{ScreenerDay, ScreenerTicker};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const POLL_EVERY: Duration = Duration::from_secs(5);
const BACKOFF: [Duration; 4] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];
/// Binance bans an address that keeps asking through 429s for minutes, then days. The transport
/// sends nothing to the host while a refusal's `Retry-After` lasts; this ladder is how often the
/// feed looks again.
const BAN_BACKOFF: [Duration; 4] = [
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
];
const LOOKUP_EVERY: Duration = Duration::from_millis(250);
/// A spot round costs 4 weight a pair, 200 a hundred pairs: every pair of the market twice a
/// minute is about a quarter of the spot weight.
const TALLY_EVERY: Duration = Duration::from_secs(30);
/// How often what a day socket brought is handed to the panel.
const FLUSH_EVERY_MS: i64 = 500;
/// How often a day socket looks for pairs to add (a listing, a lower floor) or a basis that no
/// longer wants it.
const RECHECK_EVERY_MS: i64 = 5_000;
const IDLE: Duration = Duration::from_secs(1);
const NOT_FOUND_AGAIN_AFTER: Duration = Duration::from_secs(10 * 60);
/// Binance may not have closed the day's candle yet by our clock, so early in the day a missing
/// day is asked again sooner.
const DAY_TURN: Duration = Duration::from_secs(10 * 60);
const NOT_FOUND_AT_DAY_TURN_AGAIN_AFTER: Duration = Duration::from_secs(60);
const DAY_MS: i64 = 86_400_000;

pub type Fetch = Arc<dyn Fn(Market) -> Result<Vec<ScreenerTicker>, ProviderError> + Send + Sync>;

/// One pair's day read with its reference.
pub type Lookup = Arc<LookupFn>;

type LookupFn = dyn Fn(&str, i64) -> Result<Option<DayStats>, ProviderError> + Send + Sync;

/// Many spot pairs' days at once, without their references.
pub type Tally = Arc<TallyFn>;

type TallyFn = dyn Fn(&[String]) -> Result<Vec<ScreenerDay>, ProviderError> + Send + Sync;

type OpenFn = dyn Fn(Market, &[String]) -> Session + Send + Sync;
type SubscribeFn = dyn Fn(&[String]) -> Vec<String> + Send + Sync;
type ParseFn = dyn Fn(Market, &str) -> Option<ScreenerDay> + Send + Sync;

/// The socket of a market's daily candles.
#[derive(Clone)]
pub struct DaySocket {
    pub open: Arc<OpenFn>,
    pub subscribe: Arc<SubscribeFn>,
    pub parse: Arc<ParseFn>,
    pub capacity: usize,
}

/// Where a feed reads: the 24 h tickers of the whole market; each pair's reference; the day's
/// figures in bulk, by request on spot and by socket on perpetuals (the futures API has no
/// calendar-day ticker).
#[derive(Clone)]
pub struct Sources {
    pub fetch: Fetch,
    pub lookup: Lookup,
    pub tally: Tally,
    pub socket: DaySocket,
}

pub fn binance() -> Sources {
    let binance = || &crate::service::wiring::venues().binance;
    Sources {
        fetch: Arc::new(move |market| binance().screener_tickers(market)),
        lookup: Arc::new(move |symbol, now_ms| {
            let candles = binance().screener_days(symbol)?;
            Ok(day_stats(&candles, now_ms))
        }),
        tally: Arc::new(move |symbols| binance().screener_trading_days(symbols)),
        socket: DaySocket {
            open: Arc::new(move |market, symbols| binance().screener_day_socket(market, symbols)),
            subscribe: Arc::new(move |symbols| binance().screener_day_subscription(symbols)),
            parse: Arc::new(move |market, text| binance().parse_screener_day(market, text)),
            capacity: binance().screener_day_capacity(),
        },
    }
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

/// The pairs at or above the floor whose reference is not read today, busiest first. A reference
/// does not change during the day, so each is asked once.
pub fn references_due(
    tickers: &[ScreenerTicker],
    days: &HashMap<String, DayStats>,
    min_volume: f64,
    today: i64,
) -> Vec<String> {
    let mut due: Vec<&ScreenerTicker> = tickers
        .iter()
        .filter(|ticker| ticker.quote_volume >= min_volume)
        .filter(|ticker| {
            days.get(&ticker.symbol)
                .filter(|stats| stats.day == today)
                .is_none_or(|stats| stats.reference.is_none())
        })
        .collect();
    due.sort_by(|a, b| b.quote_volume.total_cmp(&a.quote_volume));
    due.into_iter()
        .map(|ticker| ticker.symbol.clone())
        .collect()
}

/// The pairs at or above the floor by their 24 h volume, busiest first.
fn busiest(tickers: &[ScreenerTicker], min_volume: f64) -> Vec<String> {
    let mut wanted: Vec<&ScreenerTicker> = tickers
        .iter()
        .filter(|ticker| ticker.quote_volume >= min_volume)
        .collect();
    wanted.sort_by(|a, b| b.quote_volume.total_cmp(&a.quote_volume));
    wanted
        .into_iter()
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
    tallies: Backoff,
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
            tallies: Backoff::default(),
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
        sources: Sources,
    ) -> Self {
        let stream = Stream::new(lease, repaint);
        let Sources {
            fetch,
            lookup,
            tally,
            socket,
        } = sources;
        let polled = Arc::clone(&state);
        stream.spawn(move |worker| poll(worker, &polled, &*fetch));
        let referenced = Arc::clone(&state);
        stream.spawn(move |worker| read_days(worker, &referenced, &*lookup));
        let market = lock(&state).want.market;
        match market {
            Market::Spot => stream.spawn(move |worker| tally_days(worker, &state, &*tally)),
            Market::Perpetual => stream.spawn(move |worker| stream_days(worker, &state, &socket)),
        }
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
        let due = references_due(
            &state.snapshot.tickers,
            &state.snapshot.days,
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
        Ok(Some(stats)) => {
            state.lookups.succeeded();
            record(Arc::make_mut(&mut state.snapshot.days), symbol, stats);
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

fn tally_days(worker: &Worker, state: &Mutex<State>, tally: &TallyFn) {
    while worker.is_wanted() {
        let step = tally_step(state, tally, now_ms());
        if step.changed {
            worker.wake();
        }
        if !worker.pause(step.wait) {
            return;
        }
    }
}

/// One spot round: the day's figures of every pair at or above the floor.
pub(super) fn tally_step(
    state: &Mutex<State>,
    tally: impl Fn(&[String]) -> Result<Vec<ScreenerDay>, ProviderError>,
    now_ms: i64,
) -> Step {
    let symbols = {
        let mut state = lock(state);
        if state.want.basis != Basis::UtcDay {
            // A round asked under the other basis is no use to a day wanted now.
            if state.tallies.failures == 0 {
                state.tallies.not_before_ms = 0;
            }
            return Step {
                wait: IDLE,
                changed: false,
            };
        }
        if state.poll.failures > 0 {
            return Step {
                wait: IDLE,
                changed: false,
            };
        }
        if let Some(left) = state.tallies.remaining(now_ms) {
            return Step {
                wait: left,
                changed: false,
            };
        }
        busiest(&state.snapshot.tickers, state.want.min_volume)
    };
    if symbols.is_empty() {
        return Step {
            wait: IDLE,
            changed: false,
        };
    }
    let answer = tally(&symbols);
    let mut state = lock(state);
    match answer {
        Ok(found) => {
            state.tallies.succeeded();
            state.tallies.wait(now_ms, TALLY_EVERY);
            let changed = take_days(&mut state, &found, now_ms);
            Step {
                wait: TALLY_EVERY,
                changed,
            }
        }
        Err(error) => Step {
            wait: state.tallies.failed(&error, now_ms),
            changed: false,
        },
    }
}

/// Takes the figures of today's days; `true` when there were any.
fn take_days(state: &mut State, found: &[ScreenerDay], now_ms: i64) -> bool {
    let today = day_of(Grid::Utc, now_ms);
    let mut todays = found
        .iter()
        .map(|day| (day.symbol.clone(), tallied(day)))
        .filter(|(_, stats)| stats.day == today)
        .peekable();
    if todays.peek().is_none() {
        return false;
    }
    let days = Arc::make_mut(&mut state.snapshot.days);
    for (symbol, stats) in todays {
        record(days, symbol, stats);
    }
    true
}

/// The pairs a day socket follows, busiest first; `None` while it is not wanted (another basis)
/// or there is nothing to follow yet.
pub(super) fn streamed(state: &Mutex<State>, capacity: usize) -> Option<Vec<String>> {
    let state = lock(state);
    if state.want.basis != Basis::UtcDay {
        return None;
    }
    let mut symbols = busiest(&state.snapshot.tickers, state.want.min_volume);
    symbols.truncate(capacity);
    (!symbols.is_empty()).then_some(symbols)
}

/// Follows the perpetuals' daily candles. Pairs join the socket as they reach the floor and stay
/// until it closes, so a pair hovering at the floor does not subscribe and unsubscribe all day.
pub(super) fn stream_days(worker: &Worker, state: &Mutex<State>, socket: &DaySocket) {
    // `run_changing` returns at once on a stopped stream, and its lease may be renewed for the
    // stream that replaced it: the loop would spin.
    while worker.is_wanted() && !worker.is_stopped() {
        let Some(symbols) = streamed(state, socket.capacity) else {
            if !worker.pause(IDLE) {
                return;
            }
            continue;
        };
        let market = lock(state).want.market;
        let session = (socket.open)(market, &symbols);
        let changes = Changes::default();
        let mut subscribed: Vec<String> = symbols;
        let mut joined: HashSet<String> = subscribed.iter().cloned().collect();
        let mut pending: Vec<ScreenerDay> = Vec::new();
        let mut flushed_at = now_ms();
        let mut checked_at = flushed_at;
        worker.run_changing(&session, &changes, |text| {
            pending.extend((socket.parse)(market, text));
            let now = now_ms();
            if now - flushed_at >= FLUSH_EVERY_MS {
                flushed_at = now;
                if take_days(&mut lock(state), &pending, now) {
                    worker.wake();
                }
                pending.clear();
            }
            if now - checked_at >= RECHECK_EVERY_MS {
                checked_at = now;
                let Some(wanted) = streamed(state, socket.capacity) else {
                    return false;
                };
                let room = socket.capacity.saturating_sub(subscribed.len());
                let added: Vec<String> = wanted
                    .into_iter()
                    .filter(|symbol| !joined.contains(symbol))
                    .take(room)
                    .collect();
                if !added.is_empty() {
                    joined.extend(added.iter().cloned());
                    subscribed.extend(added.iter().cloned());
                    changes.change((socket.subscribe)(&subscribed), (socket.subscribe)(&added));
                }
            }
            true
        });
    }
}

#[cfg(test)]
pub(crate) fn offline(fetch: Fetch) -> Sources {
    Sources {
        fetch,
        lookup: Arc::new(|_, _| Ok(None)),
        tally: Arc::new(|_| Ok(Vec::new())),
        socket: DaySocket {
            open: Arc::new(|_, _| Session {
                url: "ws://127.0.0.1:9".to_owned(),
                host: "127.0.0.1".to_owned(),
                port: 9,
                subscribe: Vec::new(),
                max_data_silence: Duration::from_secs(60),
                keepalive: degenview_market::venue::socket::Keepalive::Frame,
            }),
            subscribe: Arc::new(|_| Vec::new()),
            parse: Arc::new(|_, _| None),
            capacity: 1000,
        },
    }
}

#[cfg(test)]
mod tests;

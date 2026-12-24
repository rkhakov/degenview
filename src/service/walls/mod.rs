//! The books of many markets at once, looked through for walls while somebody is looking.
//!
//! One feed serves one kind of market, spot or perpetuals, to every viewer: the panel, which scans
//! the pairs traded most, and the charts, each with its own pair. A chart opened from the panel
//! finds its book already read, and the two never disagree about a wall. Four threads share a
//! [`Walls`] on one lease: `poll` learns what trades, `keep` chooses the books to follow and looks
//! through them, `read_books` reads each of them over REST, and `follow` takes what changes in
//! them from one socket.

#[cfg(test)]
pub(crate) mod tests;

pub use crate::service::stream::Lease;

use crate::clock::now_ms;
use crate::model::walls::MarketWalls;
use crate::service::backoff::{Backoff, is_ban};
use crate::service::net::ws::Changes;
use crate::service::stream::{Stream, Worker};
use degenview_market::error::{ErrorKind, ProviderError};
use degenview_market::venue::walls::{Reading, WallSource};
use degenview_market_core::depth::{BookSync, Delta};
use degenview_market_core::exchange::Market;
use degenview_market_core::lock::lock;
use degenview_market_core::screener::ScreenerTicker;
use degenview_market_core::walls::{SPAN_PERCENT, WallBook};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most books followed at once. Reading this many takes about three minutes.
pub const MOST_BOOKS: usize = 200;

/// How long a book is followed after its last viewer left: reading a panel's books again takes a
/// minute and a share of Binance's budget, so a look at another tab must not close them.
pub const KEPT_FOR: Duration = Duration::from_secs(120);

const LOOK_EVERY: Duration = Duration::from_secs(1);
const POLL_EVERY: Duration = Duration::from_secs(60);
const IDLE: Duration = Duration::from_millis(250);
/// A viewer that asked this recently still draws what it asked for.
const LOOKING_MS: i64 = 3_000;
/// A floor being typed is several others on its way ("5" before "50M"), each of which would open
/// every book there is: one counts after it has been asked for this long.
const HOLDS_MS: i64 = 1_000;
/// A book is read once its changes have had time to start: one read before them misses some.
const JOINS_MS: i64 = 2_000;
const REFUSED_FOR_MS: i64 = 10 * 60 * 1_000;

pub fn binance() -> &'static dyn WallSource {
    &crate::service::wiring::venues().binance
}

/// What a viewer wants looked through.
#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    /// The pairs that traded at least this much over 24 hours, in dollars.
    Scan(f64),
    /// One pair, named as the app names it.
    Pair(String),
}

struct Asked {
    want: Want,
    since_ms: i64,
    last_ms: i64,
    holds: bool,
}

#[derive(Default)]
struct Wants(Vec<Asked>);

impl Wants {
    fn ask(&mut self, want: Want, now_ms: i64) {
        let at = self.0.iter().position(|asked| asked.want == want);
        let at = at.unwrap_or_else(|| {
            self.0.push(Asked {
                holds: matches!(want, Want::Pair(_)),
                want,
                since_ms: now_ms,
                last_ms: now_ms,
            });
            self.0.len() - 1
        });
        let asked = &mut self.0[at];
        if now_ms - asked.last_ms > LOOKING_MS {
            asked.since_ms = now_ms;
        }
        asked.last_ms = now_ms;
        asked.holds |= now_ms - asked.since_ms >= HOLDS_MS;
    }

    fn is_watched(&self, now_ms: i64) -> bool {
        self.0
            .iter()
            .any(|asked| now_ms - asked.last_ms <= LOOKING_MS)
    }

    /// The pairs asked for by name, and the lowest floor to scan from.
    fn merged(&mut self, now_ms: i64) -> (Vec<String>, Option<f64>) {
        let kept_for = KEPT_FOR.as_millis() as i64;
        self.0.retain(|asked| now_ms - asked.last_ms <= kept_for);
        let mut pairs = Vec::new();
        let mut floor: Option<f64> = None;
        for asked in self.0.iter().filter(|asked| asked.holds) {
            match &asked.want {
                Want::Pair(symbol) => pairs.push(symbol.clone()),
                Want::Scan(volume) => {
                    floor = Some(floor.map_or(*volume, |lowest| lowest.min(*volume)));
                }
            }
        }
        (pairs, floor)
    }
}

/// What the feed knows, as of its last look.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The markets followed. One whose book is not read yet has no walls.
    pub markets: Vec<MarketWalls>,
    /// The volume from which every market is followed; `None` until it is known what trades.
    pub scanned: Option<f64>,
    pub error: Option<ProviderError>,
}

/// What the threads of one feed and its viewers share.
pub struct Walls {
    market: Market,
    /// Apart from the books, so that a frame never waits while they are looked through.
    viewers: Mutex<Viewers>,
    books: Mutex<Books>,
}

#[derive(Default)]
struct Viewers {
    wants: Wants,
    snapshot: Arc<Snapshot>,
}

#[derive(Default)]
struct Books {
    /// Busiest first.
    tickers: Vec<ScreenerTicker>,
    followed: HashMap<String, Followed>,
    /// What is followed, in the order it is read: the charts' pairs, then the busiest.
    order: Vec<String>,
    /// How many of `order` are charts'.
    charted: usize,
    /// The volume the others are followed from.
    floor: Option<f64>,
    linked: bool,
    poll: Backoff,
    reads: Backoff,
    poll_error: Option<ProviderError>,
    read_error: Option<ProviderError>,
}

struct Followed {
    book: WallBook,
    /// How it was read last, or will be first.
    reading: Reading,
    not_before_ms: i64,
}

impl Walls {
    /// What a feed starts with. One that takes over from `previous` waits out what is left of its
    /// waits.
    pub fn new(market: Market, previous: Option<&Walls>) -> Self {
        let mut books = Books::default();
        if let Some(previous) = previous {
            let previous = lock(&previous.books);
            books.poll = previous.poll.clone();
            books.reads = previous.reads.clone();
        }
        Self {
            market,
            viewers: Mutex::default(),
            books: Mutex::new(books),
        }
    }

    pub fn ask(&self, want: Want, now_ms: i64) -> Arc<Snapshot> {
        let mut viewers = lock(&self.viewers);
        viewers.wants.ask(want, now_ms);
        Arc::clone(&viewers.snapshot)
    }

    fn poll(&self, source: &dyn WallSource, now_ms: i64) -> Duration {
        if let Some(left) = lock(&self.books).poll.remaining(now_ms) {
            return left;
        }
        let answer = source.tickers(self.market);
        let mut books = lock(&self.books);
        match answer {
            Ok(mut tickers) => {
                tickers.sort_by(|a, b| b.quote_volume.total_cmp(&a.quote_volume));
                books.tickers = tickers;
                books.poll_error = None;
                books.poll.succeeded();
                books.poll.wait(now_ms, POLL_EVERY);
                POLL_EVERY
            }
            Err(error) => {
                let wait = books.poll.failed(&error, now_ms);
                books.poll_error = Some(error);
                wait
            }
        }
    }

    /// Follows the books wanted now and looks through them; whether anybody is looking.
    fn look(&self, source: &dyn WallSource, changes: &Changes, now_ms: i64) -> bool {
        let (pairs, floor, watched) = {
            let mut viewers = lock(&self.viewers);
            let (pairs, floor) = viewers.wants.merged(now_ms);
            (pairs, floor, viewers.wants.is_watched(now_ms))
        };
        let mut books = lock(&self.books);
        books.choose(pairs, floor);
        let first = source.readings(self.market)[0];
        let (joined, left) = books.follow(first, || source.book_sync(self.market), now_ms);
        if !(joined.is_empty() && left.is_empty()) {
            let messages = [source.streams(&left, false), source.streams(&joined, true)];
            changes.change(source.streams(&books.order, true), messages.concat());
        }
        let snapshot = books.snapshot(now_ms);
        drop(books);
        lock(&self.viewers).snapshot = Arc::new(snapshot);
        watched
    }

    /// Reads the next book that needs it; how long to wait before another.
    fn read_next(&self, source: &dyn WallSource, now_ms: i64) -> Duration {
        let next = {
            let books = lock(&self.books);
            if let Some(left) = books.reads.remaining(now_ms) {
                return left;
            }
            books.next_reading(source.readings(self.market), now_ms)
        };
        let Some((symbol, reading)) = next else {
            return IDLE;
        };
        let answer = source.read_book(&symbol, reading);
        let mut books = lock(&self.books);
        match answer {
            Ok(snapshot) => {
                books.reads.succeeded();
                books.read_error = None;
                if let Some(followed) = books.followed.get_mut(&symbol) {
                    followed.book.read(snapshot, reading.levels, now_ms);
                    followed.reading = reading;
                }
                reading.rest
            }
            Err(error) if is_ban(&error) || matches!(error.kind, ErrorKind::Transport(_)) => {
                let wait = books.reads.failed(&error, now_ms);
                books.read_error = Some(error);
                wait
            }
            Err(_) => {
                if let Some(followed) = books.followed.get_mut(&symbol) {
                    followed.not_before_ms = now_ms + REFUSED_FOR_MS;
                }
                reading.rest
            }
        }
    }

    fn link(&self, up: bool, now_ms: i64) {
        let mut books = lock(&self.books);
        books.linked = up;
        for followed in books.followed.values_mut() {
            followed.book.disconnect();
            followed.not_before_ms = now_ms + JOINS_MS;
        }
    }

    fn change(&self, symbol: &str, delta: Delta, now_ms: i64) {
        if let Some(followed) = lock(&self.books).followed.get_mut(symbol) {
            followed.book.change(delta, now_ms);
        }
    }

    fn has_books(&self) -> bool {
        !lock(&self.books).order.is_empty()
    }
}

impl Books {
    fn choose(&mut self, mut pairs: Vec<String>, floor: Option<f64>) {
        pairs.truncate(MOST_BOOKS);
        self.charted = pairs.len();
        if let Some(floor) = floor {
            let named: HashSet<String> = pairs.iter().cloned().collect();
            let scanned = self
                .tickers
                .iter()
                .take_while(|ticker| ticker.quote_volume >= floor)
                .map(|ticker| &ticker.symbol)
                .filter(|symbol| !named.contains(*symbol))
                .take(MOST_BOOKS - self.charted);
            pairs.extend(scanned.cloned());
        }
        self.order = pairs;
        self.floor = floor;
    }

    /// Opens a book for each pair of `order` that has none and drops the others: the pairs that
    /// joined and those that left.
    fn follow(
        &mut self,
        first: Reading,
        sync: impl Fn() -> Box<dyn BookSync>,
        now_ms: i64,
    ) -> (Vec<String>, Vec<String>) {
        let wanted: HashSet<&String> = self.order.iter().collect();
        let left: Vec<String> = self
            .followed
            .keys()
            .filter(|symbol| !wanted.contains(symbol))
            .cloned()
            .collect();
        for symbol in &left {
            self.followed.remove(symbol);
        }
        let mut joined = Vec::new();
        for symbol in &self.order {
            self.followed.entry(symbol.clone()).or_insert_with(|| {
                joined.push(symbol.clone());
                Followed {
                    book: WallBook::new(sync()),
                    reading: first,
                    not_before_ms: now_ms + JOINS_MS,
                }
            });
        }
        (joined, left)
    }

    /// Books not read yet come before those to be read deeper, and a chart's before any other.
    fn next_reading(&self, readings: &[Reading], now_ms: i64) -> Option<(String, Reading)> {
        if !self.linked {
            return None;
        }
        let (charts, scanned) = self.order.split_at(self.charted);
        [charts, scanned].into_iter().find_map(|symbols| {
            let due = || {
                symbols
                    .iter()
                    .filter_map(|symbol| Some((symbol, self.followed.get(symbol)?)))
                    .filter(|(_, followed)| now_ms >= followed.not_before_ms)
            };
            let unread = due().find(|(_, followed)| followed.book.needs_snapshot());
            let next = unread
                .map(|(symbol, followed)| (symbol, followed.reading))
                .or_else(|| {
                    due().find_map(|(symbol, followed)| {
                        let reach = followed.book.reach()?;
                        Some((symbol, deeper(readings, followed.reading, reach)?))
                    })
                });
            next.map(|(symbol, reading)| (symbol.clone(), reading))
        })
    }

    fn snapshot(&mut self, now_ms: i64) -> Snapshot {
        let tickers: HashMap<&str, &ScreenerTicker> = self
            .tickers
            .iter()
            .map(|ticker| (ticker.symbol.as_str(), ticker))
            .collect();
        let mut markets = Vec::with_capacity(self.order.len());
        for symbol in &self.order {
            let Some(followed) = self.followed.get_mut(symbol) else {
                continue;
            };
            followed.book.trim();
            let ticker = tickers.get(symbol.as_str());
            markets.push(MarketWalls {
                symbol: symbol.clone(),
                base: ticker.map_or_else(String::new, |ticker| ticker.base.clone()),
                quote_volume: ticker.map(|ticker| ticker.quote_volume),
                settled: followed.book.is_settled(now_ms),
                walls: followed.book.walls(),
            });
        }
        Snapshot {
            markets,
            scanned: self.floor.filter(|_| !self.tickers.is_empty()),
            error: self.poll_error.clone().or_else(|| self.read_error.clone()),
        }
    }
}

/// The reading that covers the whole span where `read` reached `reach` percent, or the deepest
/// when none does; `None` when it is no deeper.
fn deeper(readings: &[Reading], read: Reading, reach: f64) -> Option<Reading> {
    let span = f64::from(SPAN_PERCENT);
    if reach >= span {
        return None;
    }
    let needed = read.levels as f64 * span / reach.max(f64::MIN_POSITIVE);
    readings
        .iter()
        .find(|reading| reading.levels as f64 >= needed)
        .or(readings.last())
        .copied()
        .filter(|reading| reading.levels > read.levels)
}

pub struct WallsFeed {
    stream: Stream,
}

impl WallsFeed {
    pub fn start(walls: &Arc<Walls>, lease: Lease, source: &'static dyn WallSource) -> Self {
        let stream = Stream::new(lease);
        let changes = Arc::new(Changes::default());
        let spawn = |work: fn(&Worker, &Walls, &'static dyn WallSource, &Changes)| {
            let (walls, changes) = (Arc::clone(walls), Arc::clone(&changes));
            stream.spawn(move |worker| work(worker, &walls, source, &changes));
        };
        spawn(poll);
        spawn(keep);
        spawn(read_books);
        spawn(follow);
        Self { stream }
    }

    pub fn is_running(&self) -> bool {
        self.stream.is_running()
    }
}

fn poll(worker: &Worker, walls: &Walls, source: &'static dyn WallSource, _: &Changes) {
    while worker.is_wanted() && worker.pause(walls.poll(source, now_ms())) {}
}

fn keep(worker: &Worker, walls: &Walls, source: &'static dyn WallSource, changes: &Changes) {
    while worker.is_wanted() {
        if walls.look(source, changes, now_ms()) {
            worker.wake();
        }
        if !worker.pause(LOOK_EVERY) {
            return;
        }
    }
}

fn read_books(worker: &Worker, walls: &Walls, source: &'static dyn WallSource, _: &Changes) {
    while worker.is_wanted() {
        let asked = Instant::now();
        let rest = walls.read_next(source, now_ms());
        if !worker.pause(rest.saturating_sub(asked.elapsed())) {
            return;
        }
    }
}

fn follow(worker: &Worker, walls: &Walls, source: &'static dyn WallSource, changes: &Changes) {
    // Binance hangs up on a socket that asks for nothing.
    if worker
        .retry(IDLE, || walls.has_books().then_some(()))
        .is_none()
    {
        return;
    }
    worker.run_changing(
        &source.socket(walls.market),
        changes,
        |up| walls.link(up, now_ms()),
        |text| {
            if let Some((symbol, delta)) = source.parse_change(walls.market, text) {
                walls.change(&symbol, delta, now_ms());
            }
            true
        },
    );
}

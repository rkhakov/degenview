use super::*;
use crate::model::screener::DAY_STATS_FRESH_MS;
use degenview_market::error::ErrorKind;
use degenview_market::ports::http::Error;
use degenview_market_core::{DataSource, Listing};
use std::sync::atomic::{AtomicUsize, Ordering};

const TODAY: i64 = 20_000;

fn ticker(symbol: &str, volume: f64) -> ScreenerTicker {
    ScreenerTicker {
        symbol: symbol.to_owned(),
        base: symbol.trim_end_matches("USDT").to_owned(),
        last: 100.0,
        open_24h: 99.0,
        quote_volume: volume,
        trades: 1,
    }
}

fn want(market: Market) -> Want {
    Want {
        market,
        basis: Basis::Rolling24h,
        min_volume: 0.0,
    }
}

fn rate_limited() -> ProviderError {
    ProviderError::new(
        Listing::new(DataSource::Binance, Market::Perpetual),
        ErrorKind::RateLimited,
    )
}

#[test]
fn backoff_grows_and_resets() {
    let waits: Vec<u64> = (0..=5).map(|n| backoff(n, false).as_secs()).collect();
    assert_eq!(waits, [5, 30, 60, 120, 300, 300]);
}

fn blocked() -> ProviderError {
    ProviderError::new(
        Listing::new(DataSource::Binance, Market::Perpetual),
        ErrorKind::Blocked,
    )
}

fn transport(status: u16) -> ProviderError {
    ProviderError::new(
        Listing::new(DataSource::Binance, Market::Perpetual),
        ErrorKind::Transport(Error::Status(status)),
    )
}

#[test]
fn a_ban_backs_off_longer() {
    for ban in [rate_limited(), blocked(), transport(418), transport(403)] {
        let state = Mutex::new(State::new(want(Market::Perpetual)));
        let mut now = NOON;
        let mut waits = Vec::new();
        for _ in 0..5 {
            let error = ban.clone();
            let wait = poll_step(&state, now, |_| Err(error.clone()));
            waits.push(wait.as_secs());
            now += wait.as_millis() as i64;
        }
        assert_eq!(waits, [120, 300, 900, 1_800, 1_800], "{ban:?}");
        poll_step(&state, now, |_| Ok(vec![ticker("BTCUSDT.P", 1e9)]));
        assert_eq!(
            lock(&state).poll.failures,
            0,
            "a success resets the backoff"
        );
    }
    let state = Mutex::new(State::new(want(Market::Perpetual)));
    assert_eq!(
        poll_step(&state, NOON, |_| Err(transport(502))).as_secs(),
        30
    );

    let state = utc_day_state(&["BTCUSDT.P"]);
    let (banned, _) = counted(|| Err(blocked()));
    assert_eq!(
        day_step(&state, &*banned, NOON).wait,
        Duration::from_secs(120)
    );
}

#[test]
fn a_restarted_feed_waits_out_the_backoff() {
    let minute = 60_000;
    let state = Mutex::new(State::new(Want {
        basis: Basis::UtcDay,
        ..want(Market::Perpetual)
    }));
    poll_step(&state, NOON, |_| Ok(vec![ticker("BTCUSDT.P", 1e9)]));
    let (refused, _) = counted(|| Err(rate_limited()));
    assert_eq!(day_step(&state, &*refused, NOON).wait.as_secs(), 120);

    // The panel is closed and opened a minute later: the state is the same, the threads new.
    let (answering, answered) = counted(|| Ok(Some(1.0)));
    assert_eq!(
        day_step(&state, &*answering, NOON + minute).wait.as_secs(),
        60,
        "the rest of the backoff"
    );
    assert_eq!(
        answered.load(Ordering::SeqCst),
        0,
        "not asked before it is over"
    );
    day_step(&state, &*answering, NOON + 2 * minute);
    assert_eq!(answered.load(Ordering::SeqCst), 1, "asked once it is");

    let polls = AtomicUsize::new(0);
    let failing = |_| {
        polls.fetch_add(1, Ordering::SeqCst);
        Err(rate_limited())
    };
    let failed_at = NOON + 3 * minute;
    assert_eq!(poll_step(&state, failed_at, failing).as_secs(), 120);
    assert_eq!(
        poll_step(&state, failed_at + minute, failing).as_secs(),
        60,
        "the rest of the backoff"
    );
    assert_eq!(
        polls.load(Ordering::SeqCst),
        1,
        "not asked before it is over"
    );
    assert_eq!(
        poll_step(&state, failed_at + 2 * minute, failing).as_secs(),
        300
    );
    assert_eq!(polls.load(Ordering::SeqCst), 2, "asked once it is");
}

fn stats(reference: f64, now_ms: i64) -> DayStats {
    DayStats {
        day: day_of(Grid::Utc, now_ms),
        reference,
        quote_volume: 1e6,
        trades: 10,
        read_at_ms: now_ms,
    }
}

#[test]
fn days_due_are_the_missing_then_the_stale() {
    let now = TODAY * DAY_MS + DAY_MS / 2;
    let tickers = vec![
        ticker("FRESHUSDT", 300e6),
        ticker("STALEUSDT", 200e6),
        ticker("STALERUSDT", 100e6),
        ticker("YESTERDAYUSDT", 150e6),
        ticker("NEWUSDT", 400e6),
        ticker("THINUSDT", 1e6),
    ];
    let days = HashMap::from([
        ("FRESHUSDT".to_owned(), stats(1.0, now - 1_000)),
        ("STALEUSDT".to_owned(), stats(1.0, now - DAY_STATS_FRESH_MS)),
        (
            "STALERUSDT".to_owned(),
            stats(1.0, now - 2 * DAY_STATS_FRESH_MS),
        ),
        ("YESTERDAYUSDT".to_owned(), stats(1.0, now - DAY_MS)),
    ]);
    assert_eq!(
        days_due(&tickers, &days, 50e6, TODAY, now),
        ["NEWUSDT", "YESTERDAYUSDT", "STALERUSDT", "STALEUSDT"],
        "missing or of another day, busiest first, then read longest ago first; above the floor"
    );
}

#[test]
fn a_failed_round_keeps_the_last_rows() {
    let state = Mutex::new(State::new(want(Market::Perpetual)));
    let rows = vec![ticker("BTCUSDT.P", 1e9)];
    round(&state, NOON, |_| Ok(rows.clone()));
    let first = lock(&state).snapshot();
    assert_eq!(*first.tickers, rows);
    assert!(first.error.is_none() && !first.loading);
    assert!(first.fetched_at_ms.is_some());

    round(&state, NOON, |_| Err(rate_limited()));
    let failed = lock(&state).snapshot();
    assert_eq!(*failed.tickers, rows, "the last rows stay");
    assert!(
        failed
            .error
            .as_ref()
            .is_some_and(ProviderError::is_rate_limited)
    );
    assert_eq!(failed.fetched_at_ms, first.fetched_at_ms);
    assert_eq!(lock(&state).poll.failures, 1);

    round(&state, NOON, |_| Ok(rows.clone()));
    assert_eq!(
        lock(&state).poll.failures,
        0,
        "a success resets the backoff"
    );
    assert!(lock(&state).snapshot().error.is_none());
}

#[test]
fn a_feed_fetches_only_its_own_market() {
    let state = Mutex::new(State::new(want(Market::Spot)));
    round(&state, NOON, |market| {
        assert_eq!(market, Market::Spot);
        Ok(vec![ticker("BTCUSDT", 1e9)])
    });
    let snapshot = lock(&state).snapshot();
    assert_eq!(snapshot.market, Market::Spot);
    assert!(!snapshot.loading);
}

#[test]
fn a_new_basis_or_floor_keeps_the_rows() {
    let state = Mutex::new(State::new(want(Market::Perpetual)));
    round(&state, NOON, |_| Ok(vec![ticker("BTCUSDT.P", 1e9)]));
    lock(&state).set_want(Want {
        basis: Basis::UtcDay,
        min_volume: 1e6,
        ..want(Market::Perpetual)
    });
    let snapshot = lock(&state).snapshot();
    assert_eq!(snapshot.tickers.len(), 1);
    assert!(!snapshot.loading);
    assert_eq!(lock(&state).want.basis, Basis::UtcDay);
}

#[test]
fn the_feed_stops_when_the_lease_lapses() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let fetch: Fetch = Arc::new(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    });
    let lease = Lease::default();
    lease.renew(Duration::ZERO);
    let feed = ScreenerFeed::start(
        Arc::new(Mutex::new(State::new(want(Market::Perpetual)))),
        lease,
        Notify::new(|| {}),
        fetch,
        Arc::new(|_, _| Ok(None)),
    );
    crate::service::work_queue::wait_until("the feed kept running", || !feed.is_running());
    assert!(calls.load(Ordering::SeqCst) <= 1);
}

const DAY_MS: i64 = 86_400_000;
const NOON: i64 = TODAY * DAY_MS + DAY_MS / 2;

fn utc_day_state(symbols: &[&str]) -> Mutex<State> {
    let state = Mutex::new(State::new(Want {
        basis: Basis::UtcDay,
        ..want(Market::Perpetual)
    }));
    let rows: Vec<ScreenerTicker> = symbols.iter().map(|s| ticker(s, 1e9)).collect();
    round(&state, NOON, |_| Ok(rows.clone()));
    state
}

fn counted(
    answer: impl Fn() -> Result<Option<f64>, ProviderError> + Send + Sync + 'static,
) -> (Lookup, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let lookup: Lookup = Arc::new(move |_, now_ms| {
        counter.fetch_add(1, Ordering::SeqCst);
        answer().map(|found| found.map(|price| stats(price, now_ms)))
    });
    (lookup, calls)
}

#[test]
fn a_looked_up_day_is_kept_and_read_again_once_stale() {
    let state = utc_day_state(&["BTCUSDT.P"]);
    let (lookup, calls) = counted(|| Ok(Some(42.0)));
    let step = day_step(&state, &*lookup, NOON);
    assert!(step.changed);
    assert_eq!(step.wait, LOOKUP_EVERY);
    assert_eq!(
        lock(&state).snapshot().days.get("BTCUSDT.P"),
        Some(&stats(42.0, NOON))
    );
    let fresh_until = NOON + DAY_STATS_FRESH_MS;
    let step = day_step(&state, &*lookup, fresh_until - 1);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "nothing is due while fresh"
    );
    assert!(!step.changed);
    let step = day_step(&state, &*lookup, fresh_until);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(step.changed);
    assert_eq!(
        lock(&state).snapshot().days["BTCUSDT.P"].read_at_ms,
        fresh_until
    );
}

#[test]
fn a_failed_reread_keeps_what_was_read() {
    let state = utc_day_state(&["BTCUSDT.P"]);
    let (found, _) = counted(|| Ok(Some(42.0)));
    day_step(&state, &*found, NOON);
    let (failing, _) = counted(|| Err(transport(502)));
    day_step(&state, &*failing, NOON + DAY_STATS_FRESH_MS);
    assert_eq!(
        lock(&state).snapshot().days.get("BTCUSDT.P"),
        Some(&stats(42.0, NOON))
    );
}

#[test]
fn a_failed_lookup_backs_off() {
    let state = utc_day_state(&["BTCUSDT.P"]);
    let (failing, calls) = counted(|| Err(transport(502)));
    let mut now = NOON;
    for failures in 1..=3 {
        let wait = day_step(&state, &*failing, now).wait;
        assert_eq!(wait, backoff(failures, false));
        now += wait.as_millis() as i64;
    }
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let (answering, _) = counted(|| Ok(Some(1.0)));
    assert_eq!(day_step(&state, &*answering, now).wait, LOOKUP_EVERY);
    assert_eq!(
        lock(&state).lookups.failures,
        0,
        "a success resets the backoff"
    );
}

#[test]
fn a_pair_that_fails_steps_aside() {
    let state = utc_day_state(&["BUSIESTUSDT.P"]);
    round(&state, NOON, |_| {
        Ok(vec![
            ticker("BUSIESTUSDT.P", 2e9),
            ticker("NEXTUSDT.P", 1e9),
        ])
    });
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let lookup: Lookup = Arc::new(move |symbol: &str, now_ms| {
        lock(&seen).push(symbol.to_owned());
        if symbol == "BUSIESTUSDT.P" {
            Err(ProviderError::malformed(
                Listing::new(DataSource::Binance, Market::Perpetual),
                "not candles",
            ))
        } else {
            Ok(Some(stats(3.0, now_ms)))
        }
    });
    assert_eq!(day_step(&state, &*lookup, NOON).wait, LOOKUP_EVERY);
    assert_eq!(day_step(&state, &*lookup, NOON).wait, LOOKUP_EVERY);
    assert_eq!(*lock(&asked), ["BUSIESTUSDT.P", "NEXTUSDT.P"]);
    assert!(lock(&state).snapshot().days.contains_key("NEXTUSDT.P"));
    assert_eq!(lock(&state).lookups.failures, 0, "no backoff for one pair");

    let soon = NOON + NOT_FOUND_AGAIN_AFTER.as_millis() as i64 - 1;
    day_step(&state, &*lookup, soon);
    assert_eq!(lock(&asked)[2], "NEXTUSDT.P");
    day_step(&state, &*lookup, soon + 1);
    assert_eq!(
        lock(&asked)[3],
        "BUSIESTUSDT.P",
        "asked again after ten minutes"
    );
}

#[test]
fn a_miss_just_after_midnight_retries_soon() {
    let state = utc_day_state(&["BTCUSDT.P"]);
    let (lookup, calls) = counted(|| Ok(None));
    // Five minutes into the day Binance may not have the closed day's candle yet.
    let just_after = TODAY * DAY_MS + 5 * 60_000;
    day_step(&state, &*lookup, just_after);
    let minute = 60_000;
    assert_eq!(
        day_step(&state, &*lookup, just_after + minute - 1).wait,
        IDLE
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "not within the minute");
    day_step(&state, &*lookup, just_after + minute);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "asked again after it");
}

#[test]
fn a_pair_without_a_day_is_not_asked_again_soon() {
    let state = utc_day_state(&["NEWUSDT.P"]);
    let (lookup, calls) = counted(|| Ok(None));
    assert_eq!(day_step(&state, &*lookup, NOON).wait, LOOKUP_EVERY);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let soon = NOON + NOT_FOUND_AGAIN_AFTER.as_millis() as i64 - 1;
    assert_eq!(day_step(&state, &*lookup, soon).wait, IDLE);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "not asked within ten minutes"
    );

    day_step(&state, &*lookup, soon + 1);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "asked again after");
}

#[test]
fn old_days_are_dropped() {
    let state = utc_day_state(&["BTCUSDT.P", "NEWUSDT.P"]);
    let (found, _) = counted(|| Ok(Some(5.0)));
    day_step(&state, &*found, NOON);
    let (missing, _) = counted(|| Ok(None));
    day_step(&state, &*missing, NOON);
    assert_eq!(lock(&state).snapshot().days.len(), 1);
    assert_eq!(lock(&state).not_before.len(), 1);

    let (lookup, calls) = counted(|| Ok(None));
    let step = day_step(&state, &*lookup, NOON + DAY_MS / 2);
    assert!(step.changed);
    assert!(lock(&state).snapshot().days.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        lock(&state).not_before.len(),
        1,
        "only today's miss is remembered"
    );
}

#[test]
fn no_lookups_while_the_poll_is_failing() {
    let state = utc_day_state(&["BTCUSDT.P"]);
    round(&state, NOON, |_| Err(rate_limited()));
    let (lookup, calls) = counted(|| Ok(Some(1.0)));
    assert_eq!(day_step(&state, &*lookup, NOON).wait, IDLE);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    round(&state, NOON, |_| Ok(vec![ticker("BTCUSDT.P", 1e9)]));
    day_step(&state, &*lookup, NOON);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "looked up once the poll answers"
    );
}

#[test]
fn no_lookups_under_the_rolling_basis() {
    let state = Mutex::new(State::new(want(Market::Perpetual)));
    round(&state, NOON, |_| Ok(vec![ticker("BTCUSDT.P", 1e9)]));
    let (lookup, calls) = counted(|| Ok(Some(1.0)));
    assert_eq!(day_step(&state, &*lookup, NOON).wait, IDLE);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_clock_set_back_does_not_stall_the_feed() {
    let hour = 3_600_000;
    let set_back = NOON - hour;
    let state = Mutex::new(State::new(Want {
        basis: Basis::UtcDay,
        ..want(Market::Perpetual)
    }));
    assert_eq!(poll_step(&state, NOON, |_| Err(blocked())).as_secs(), 120);

    // The clock is then set back an hour: the poll goes out at once, and its wait is the usual one.
    let polls = AtomicUsize::new(0);
    let wait = poll_step(&state, set_back, |_| {
        polls.fetch_add(1, Ordering::SeqCst);
        Ok(vec![ticker("BTCUSDT.P", 1e9)])
    });
    assert_eq!(polls.load(Ordering::SeqCst), 1, "asked, not stalled");
    assert_eq!(wait, POLL_EVERY);
    assert_eq!(lock(&state).snapshot().fetched_at_ms, Some(set_back));

    let (refused, _) = counted(|| Err(rate_limited()));
    assert_eq!(day_step(&state, &*refused, set_back).wait.as_secs(), 120);
    let (answering, answered) = counted(|| Ok(Some(1.0)));
    day_step(&state, &*answering, set_back - hour);
    assert_eq!(answered.load(Ordering::SeqCst), 1, "looked up, not stalled");
}

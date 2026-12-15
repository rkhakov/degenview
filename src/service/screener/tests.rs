use super::*;
use degenview_market::error::ErrorKind;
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
    let waits: Vec<u64> = (0..=5).map(|n| backoff(n).as_secs()).collect();
    assert_eq!(waits, [5, 30, 60, 120, 300, 300]);
}

#[test]
fn references_due_are_those_missing_for_today() {
    let tickers = vec![
        ticker("FRESHUSDT", 300e6),
        ticker("STALEUSDT", 200e6),
        ticker("NEWUSDT", 400e6),
        ticker("THINUSDT", 1e6),
    ];
    let references = HashMap::from([
        (
            "FRESHUSDT".to_owned(),
            Reference {
                day: TODAY,
                price: 1.0,
            },
        ),
        (
            "STALEUSDT".to_owned(),
            Reference {
                day: TODAY - 1,
                price: 1.0,
            },
        ),
    ]);
    assert_eq!(
        references_due(&tickers, &references, 50e6, TODAY),
        ["NEWUSDT", "STALEUSDT"],
        "missing or of another day, above the floor, highest volume first"
    );
}

#[test]
fn a_failed_round_keeps_the_last_rows() {
    let state = Mutex::new(State::new(want(Market::Perpetual)));
    let rows = vec![ticker("BTCUSDT.P", 1e9)];
    round(&state, |_| Ok(rows.clone()));
    let first = lock(&state).snapshot();
    assert_eq!(*first.tickers, rows);
    assert!(first.error.is_none() && !first.loading);
    assert!(first.fetched_at_ms.is_some());

    round(&state, |_| Err(rate_limited()));
    let failed = lock(&state).snapshot();
    assert_eq!(*failed.tickers, rows, "the last rows stay");
    assert!(
        failed
            .error
            .as_ref()
            .is_some_and(ProviderError::is_rate_limited)
    );
    assert_eq!(failed.fetched_at_ms, first.fetched_at_ms);
    assert_eq!(lock(&state).failures, 1);

    round(&state, |_| Ok(rows.clone()));
    assert_eq!(lock(&state).failures, 0, "a success resets the backoff");
    assert!(lock(&state).snapshot().error.is_none());
}

#[test]
fn a_feed_fetches_only_its_own_market() {
    let state = Mutex::new(State::new(want(Market::Spot)));
    round(&state, |market| {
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
    round(&state, |_| Ok(vec![ticker("BTCUSDT.P", 1e9)]));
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
/// Noon of `TODAY`, UTC.
const NOON: i64 = TODAY * DAY_MS + DAY_MS / 2;

/// A perpetuals feed measuring against the UTC day, showing `symbols` at 1B each.
fn utc_day_state(symbols: &[&str]) -> Mutex<State> {
    let state = Mutex::new(State::new(Want {
        basis: Basis::UtcDay,
        ..want(Market::Perpetual)
    }));
    let rows: Vec<ScreenerTicker> = symbols.iter().map(|s| ticker(s, 1e9)).collect();
    round(&state, |_| Ok(rows.clone()));
    state
}

/// A lookup that answers `answer` and counts its calls.
fn counted(
    answer: impl Fn() -> Result<Option<f64>, ProviderError> + Send + Sync + 'static,
) -> (Lookup, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let lookup: Lookup = Arc::new(move |_, _| {
        counter.fetch_add(1, Ordering::SeqCst);
        answer()
    });
    (lookup, calls)
}

#[test]
fn a_looked_up_reference_is_kept_for_today() {
    let state = utc_day_state(&["BTCUSDT.P"]);
    let (lookup, calls) = counted(|| Ok(Some(42.0)));
    let step = reference_step(&state, &*lookup, NOON);
    assert!(step.changed);
    assert_eq!(step.wait, LOOKUP_EVERY);
    assert_eq!(
        lock(&state).snapshot().references.get("BTCUSDT.P"),
        Some(&Reference {
            day: TODAY,
            price: 42.0
        })
    );
    let step = reference_step(&state, &*lookup, NOON + 1_000);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "nothing is due any more");
    assert!(!step.changed);
}

#[test]
fn a_failed_lookup_backs_off() {
    let state = utc_day_state(&["BTCUSDT.P"]);
    let (failing, calls) = counted(|| {
        Err(ProviderError::new(
            Listing::new(DataSource::Binance, Market::Perpetual),
            ErrorKind::Refused(None),
        ))
    });
    // The worker pauses the step's wait before the next lookup.
    assert_eq!(reference_step(&state, &*failing, NOON).wait, backoff(1));
    assert_eq!(reference_step(&state, &*failing, NOON).wait, backoff(2));
    assert_eq!(reference_step(&state, &*failing, NOON).wait, backoff(3));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let (rate_limited, _) = counted(|| Err(rate_limited()));
    assert_eq!(
        reference_step(&state, &*rate_limited, NOON).wait,
        backoff(4)
    );

    let (answering, _) = counted(|| Ok(Some(1.0)));
    assert_eq!(reference_step(&state, &*answering, NOON).wait, LOOKUP_EVERY);
    assert_eq!(
        lock(&state).lookup_failures,
        0,
        "a success resets the backoff"
    );
}

#[test]
fn a_pair_without_a_reference_is_not_asked_again_soon() {
    let state = utc_day_state(&["NEWUSDT.P"]);
    let (lookup, calls) = counted(|| Ok(None));
    assert_eq!(reference_step(&state, &*lookup, NOON).wait, LOOKUP_EVERY);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let soon = NOON + NOT_FOUND_AGAIN_AFTER.as_millis() as i64 - 1;
    assert_eq!(reference_step(&state, &*lookup, soon).wait, IDLE);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "not asked within ten minutes"
    );

    reference_step(&state, &*lookup, soon + 1);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "asked again after");
}

#[test]
fn old_day_references_are_dropped() {
    let state = utc_day_state(&["BTCUSDT.P", "NEWUSDT.P"]);
    let (found, _) = counted(|| Ok(Some(5.0)));
    reference_step(&state, &*found, NOON);
    let (missing, _) = counted(|| Ok(None));
    reference_step(&state, &*missing, NOON);
    assert_eq!(lock(&state).snapshot().references.len(), 1);
    assert_eq!(lock(&state).not_before.len(), 1);

    // UTC midnight passes: yesterday's basis goes, and every pair may be asked again.
    let (lookup, calls) = counted(|| Ok(None));
    let step = reference_step(&state, &*lookup, NOON + DAY_MS / 2);
    assert!(step.changed);
    assert!(lock(&state).snapshot().references.is_empty());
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
    round(&state, |_| Err(rate_limited()));
    let (lookup, calls) = counted(|| Ok(Some(1.0)));
    assert_eq!(reference_step(&state, &*lookup, NOON).wait, IDLE);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    round(&state, |_| Ok(vec![ticker("BTCUSDT.P", 1e9)]));
    reference_step(&state, &*lookup, NOON);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "looked up once the poll answers"
    );
}

#[test]
fn no_lookups_under_the_rolling_basis() {
    let state = Mutex::new(State::new(want(Market::Perpetual)));
    round(&state, |_| Ok(vec![ticker("BTCUSDT.P", 1e9)]));
    let (lookup, calls) = counted(|| Ok(Some(1.0)));
    assert_eq!(reference_step(&state, &*lookup, NOON).wait, IDLE);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

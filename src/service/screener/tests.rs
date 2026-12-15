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
fn a_snapshot_of_another_market_is_not_shown() {
    let state = Mutex::new(State::new(want(Market::Perpetual)));
    // The user switches to spot while the perpetuals are being fetched.
    round(&state, |market| {
        assert_eq!(market, Market::Perpetual);
        lock(&state).set_want(want(Market::Spot));
        Ok(vec![ticker("BTCUSDT.P", 1e9)])
    });
    let snapshot = lock(&state).snapshot();
    assert_eq!(snapshot.market, Market::Spot);
    assert!(snapshot.tickers.is_empty());
    assert!(snapshot.loading);
    assert_eq!(lock(&state).failures, 0);
}

#[test]
fn a_market_change_clears_the_rows() {
    let state = Mutex::new(State::new(want(Market::Perpetual)));
    round(&state, |_| Ok(vec![ticker("BTCUSDT.P", 1e9)]));
    lock(&state).set_want(Want {
        min_volume: 1e6,
        ..want(Market::Perpetual)
    });
    assert_eq!(lock(&state).snapshot().tickers.len(), 1, "same market");
    lock(&state).set_want(want(Market::Spot));
    let snapshot = lock(&state).snapshot();
    assert!(snapshot.tickers.is_empty() && snapshot.references.is_empty());
    assert!(snapshot.loading && snapshot.fetched_at_ms.is_none());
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
    );
    crate::service::work_queue::wait_until("the feed kept running", || !feed.is_running());
    assert!(calls.load(Ordering::SeqCst) <= 1);
}

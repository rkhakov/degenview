//! The screener feeds' owner, shared by every window: one feed per market (spot, perpetuals),
//! each polling Binance while a panel showing that market is drawn and stopping when none is. Each
//! frame gets the latest [`Snapshot`] of the market its panel shows, so two panels on two markets
//! never disturb each other.

use crate::clock::now_ms;
use crate::model::screener::Basis;
use crate::service::screener::{self, Fetch, Lease, Lookup, ScreenerFeed, State};
pub use crate::service::screener::{Snapshot, Want};
use degenview_market_core::exchange::Market;
use degenview_market_core::lock::lock;
use eframe::egui;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a feed runs after a panel last asked: longer than a frame, so a frame that is late
/// does not stop it, and short enough that a tab in the background does. A panel's want counts as
/// long.
const LEASE: Duration = Duration::from_secs(3);
/// The panel shows how old its rows are, so it looks again this often even when nothing came.
const REFRESH: Duration = Duration::from_secs(1);

/// A cheap handle: clones share the feeds.
#[derive(Clone)]
pub struct ScreenerHost {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    /// What fetches a market's tickers and a pair's reference: Binance, or fakes in tests.
    fetch: Fetch,
    lookup: Lookup,
    spot: Slot,
    perpetual: Slot,
}

/// One market's feed and what its panels asked for.
#[derive(Default)]
struct Slot {
    state: Option<Arc<Mutex<State>>>,
    lease: Lease,
    feed: Option<ScreenerFeed>,
    wants: Wants,
}

/// The wants of a market's panels seen within the last lease span, merged into the widest one:
/// references while any panel measures against the UTC day, down to the lowest floor asked.
#[derive(Default)]
struct Wants {
    /// Each distinct want and when it was last asked, in milliseconds since the epoch.
    seen: Vec<(Want, i64)>,
}

impl Wants {
    /// Notes `want` as asked at `now_ms` and answers the widest want of those that still count.
    fn merge(&mut self, want: Want, now_ms: i64) -> Want {
        let span = LEASE.as_millis() as i64;
        self.seen
            .retain(|(seen, at)| *seen != want && now_ms - *at <= span);
        self.seen.push((want, now_ms));
        self.seen.iter().fold(want, |widest, (seen, _)| Want {
            market: want.market,
            basis: if seen.basis == Basis::UtcDay {
                Basis::UtcDay
            } else {
                widest.basis
            },
            min_volume: widest.min_volume.min(seen.min_volume),
        })
    }
}

impl Default for ScreenerHost {
    fn default() -> Self {
        Self::with_sources(screener::binance(), screener::binance_reference())
    }
}

impl ScreenerHost {
    fn with_sources(fetch: Fetch, lookup: Lookup) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                fetch,
                lookup,
                spot: Slot::default(),
                perpetual: Slot::default(),
            })),
        }
    }

    /// Called by a panel each frame it is drawn: keeps the feed of `want.market` running
    /// (starting it if it is not), tells it what the panels of that market want and returns what
    /// it has. The other market's feed is left alone.
    pub fn watch(&self, ctx: &egui::Context, want: Want) -> Snapshot {
        let mut inner = lock(&self.inner);
        let fetch = Arc::clone(&inner.fetch);
        let lookup = Arc::clone(&inner.lookup);
        let slot = match want.market {
            Market::Spot => &mut inner.spot,
            Market::Perpetual => &mut inner.perpetual,
        };
        slot.lease.renew(LEASE);
        let widest = slot.wants.merge(want, now_ms());
        let state = Arc::clone(
            slot.state
                .get_or_insert_with(|| Arc::new(Mutex::new(State::new(widest)))),
        );
        lock(&state).set_want(widest);
        if slot.feed.as_ref().is_none_or(|feed| !feed.is_running()) {
            let feed = ScreenerFeed::start(
                Arc::clone(&state),
                slot.lease.clone(),
                ctx.into(),
                fetch,
                lookup,
            );
            slot.feed = Some(feed);
        }
        drop(inner);
        ctx.request_repaint_after(REFRESH);
        lock(&state).snapshot()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::screener::Basis;
    use crate::service::screener::Fetch;
    use crate::service::work_queue::wait_until;
    use degenview_market_core::exchange::Market;
    use degenview_market_core::screener::ScreenerTicker;

    fn want(market: Market, basis: Basis, min_volume: f64) -> Want {
        Want {
            market,
            basis,
            min_volume,
        }
    }

    /// Answers each market with one pair named as that market names it.
    fn fake() -> Fetch {
        Arc::new(|market| {
            let symbol = match market {
                Market::Spot => "BTCUSDT",
                Market::Perpetual => "BTCUSDT.P",
            };
            Ok(vec![ScreenerTicker {
                symbol: symbol.to_owned(),
                base: "BTC".to_owned(),
                last: 100.0,
                open_24h: 99.0,
                quote_volume: 1e9,
                trades: 1,
            }])
        })
    }

    fn shows_its_own_rows(snapshot: &Snapshot, market: Market) -> bool {
        let suffix = matches!(market, Market::Perpetual);
        assert_eq!(snapshot.market, market);
        assert!(
            snapshot
                .tickers
                .iter()
                .all(|ticker| ticker.symbol.ends_with(".P") == suffix),
            "rows of another market under {market:?}"
        );
        !snapshot.loading && !snapshot.tickers.is_empty()
    }

    #[test]
    fn two_markets_are_watched_side_by_side() {
        let host = ScreenerHost::with_sources(fake(), Arc::new(|_, _| Ok(None)));
        let ctx = egui::Context::default();
        let spot = want(Market::Spot, Basis::Rolling24h, 50e6);
        let perpetual = want(Market::Perpetual, Basis::Rolling24h, 50e6);
        wait_until("a market stayed loading", || {
            let shown_spot = host.watch(&ctx, spot);
            let shown_perpetual = host.watch(&ctx, perpetual);
            // Neither clears the other: both fill.
            shows_its_own_rows(&shown_spot, Market::Spot)
                & shows_its_own_rows(&shown_perpetual, Market::Perpetual)
        });
    }

    #[test]
    fn a_snapshot_of_another_market_is_not_shown() {
        let host = ScreenerHost::with_sources(fake(), Arc::new(|_, _| Ok(None)));
        let ctx = egui::Context::default();
        let perpetual = want(Market::Perpetual, Basis::Rolling24h, 50e6);
        wait_until("perpetuals never came", || {
            shows_its_own_rows(&host.watch(&ctx, perpetual), Market::Perpetual)
        });
        // The panel switches to spot: never the perpetuals' rows under it.
        let spot = want(Market::Spot, Basis::Rolling24h, 50e6);
        let first = host.watch(&ctx, spot);
        shows_its_own_rows(&first, Market::Spot);
        wait_until("spot never came", || {
            shows_its_own_rows(&host.watch(&ctx, spot), Market::Spot)
        });
    }

    #[test]
    fn the_widest_want_of_a_market_wins() {
        let mut wants = Wants::default();
        let one = want(Market::Perpetual, Basis::UtcDay, 10e6);
        let other = want(Market::Perpetual, Basis::Rolling24h, 50e6);
        wants.merge(one, 1_000);
        let merged = wants.merge(other, 1_100);
        assert_eq!(merged, want(Market::Perpetual, Basis::UtcDay, 10e6));
        assert_eq!(wants.merge(one, 1_200), merged, "either order");

        // Once a panel stops asking for longer than the lease, its want no longer counts.
        let later = 1_200 + LEASE.as_millis() as i64 + 1;
        assert_eq!(wants.merge(other, later), other);
    }
}

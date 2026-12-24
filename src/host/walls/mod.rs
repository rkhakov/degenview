//! The walls feeds' owner, shared by every window: one feed for spot and one for perpetuals, each
//! started by the first panel or chart that asks and ended [`KEPT_FOR`] after the last.

use crate::clock::now_ms;
use crate::service::walls::{self, KEPT_FOR, Lease, Walls, WallsFeed};
pub use crate::service::walls::{Snapshot, Want};
use degenview_market::venue::walls::WallSource;
use degenview_market_core::exchange::Market;
use degenview_market_core::lock::lock;
use eframe::egui;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A wall's age is shown, so a viewer looks again this often even when nothing came.
const REFRESH: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct WallsHost {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    source: &'static dyn WallSource,
    spot: Slot,
    perpetual: Slot,
}

#[derive(Default)]
struct Slot {
    lease: Lease,
    running: Option<(Arc<Walls>, WallsFeed)>,
}

impl Default for WallsHost {
    fn default() -> Self {
        Self::with_source(walls::binance())
    }
}

impl WallsHost {
    fn with_source(source: &'static dyn WallSource) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                source,
                spot: Slot::default(),
                perpetual: Slot::default(),
            })),
        }
    }

    /// Called by each viewer every frame it draws walls of `market`.
    pub fn watch(&self, ctx: &egui::Context, market: Market, want: Want) -> Arc<Snapshot> {
        let mut inner = lock(&self.inner);
        let source = inner.source;
        let slot = match market {
            Market::Spot => &mut inner.spot,
            Market::Perpetual => &mut inner.perpetual,
        };
        slot.lease.renew(KEPT_FOR, ctx.into());
        let ended = slot.running.take_if(|(_, feed)| !feed.is_running());
        let (walls, _) = slot.running.get_or_insert_with(|| {
            let previous = ended.as_ref().map(|(walls, _)| walls.as_ref());
            let walls = Arc::new(Walls::new(market, previous));
            let feed = WallsFeed::start(&walls, slot.lease.clone(), source);
            (walls, feed)
        });
        ctx.request_repaint_after(REFRESH);
        walls.ask(want, now_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::walls::tests::Fake;
    use crate::service::work_queue::wait_until;

    #[test]
    fn the_viewers_of_a_market_share_its_feed_and_the_other_markets_is_apart() {
        let host = WallsHost::with_source(Box::leak(Box::new(Fake::new(&[]))));
        let ctx = egui::Context::default();
        let watch = |host: &WallsHost, market, symbol: &str| -> Vec<String> {
            let shown = host.watch(&ctx, market, Want::Pair(symbol.to_owned()));
            shown.markets.iter().map(|m| m.symbol.clone()).collect()
        };
        let another_window = host.clone();
        wait_until("the books were never followed", || {
            let spot = watch(&host, Market::Spot, "BTCUSDT");
            let shared = [
                watch(&host, Market::Perpetual, "BTCUSDT.P"),
                watch(&another_window, Market::Perpetual, "ETHUSDT.P"),
            ];
            spot == ["BTCUSDT"]
                && shared
                    .iter()
                    .all(|seen| *seen == ["BTCUSDT.P", "ETHUSDT.P"])
        });
    }
}

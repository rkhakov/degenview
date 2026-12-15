//! The screener feed's owner, shared by every window: it polls Binance while a panel is drawn and
//! stops when none is, and hands each frame the latest [`Snapshot`].

use crate::service::screener::{self, Lease, ScreenerFeed, State};
pub use crate::service::screener::{Snapshot, Want};
use degenview_market_core::lock::lock;
use eframe::egui;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long the feed runs after a panel last asked: longer than a frame, so a frame that is late
/// does not stop it, and short enough that a tab in the background does.
const LEASE: Duration = Duration::from_secs(3);
/// The panel shows how old its rows are, so it looks again this often even when nothing came.
const REFRESH: Duration = Duration::from_secs(1);

/// A cheap handle: clones share one feed.
#[derive(Clone)]
pub struct ScreenerHost {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    state: Option<Arc<Mutex<State>>>,
    lease: Lease,
    feed: Option<ScreenerFeed>,
}

impl Default for ScreenerHost {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                state: None,
                lease: Lease::default(),
                feed: None,
            })),
        }
    }
}

impl ScreenerHost {
    /// Called by a panel each frame it is drawn: keeps the feed running (starting it if it is
    /// not), tells it what is wanted and returns what it has.
    pub fn watch(&self, ctx: &egui::Context, want: Want) -> Snapshot {
        let mut inner = lock(&self.inner);
        inner.lease.renew(LEASE);
        let state = Arc::clone(
            inner
                .state
                .get_or_insert_with(|| Arc::new(Mutex::new(State::new(want)))),
        );
        lock(&state).set_want(want);
        if inner.feed.as_ref().is_none_or(|feed| !feed.is_running()) {
            let feed = ScreenerFeed::start(
                Arc::clone(&state),
                inner.lease.clone(),
                ctx.into(),
                screener::binance(),
            );
            inner.feed = Some(feed);
        }
        drop(inner);
        ctx.request_repaint_after(REFRESH);
        lock(&state).snapshot()
    }
}

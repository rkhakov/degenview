use super::*;
use crate::service::watchlist_quotes::{Config, QuoteProvider, SIDEBAR_LEASE_MS, Supply};
use degenview_market::error::ProviderError;
use degenview_market::venue::quotes::{Outcome, QuoteRequest};
use degenview_market_core::{DataSource, Listing};

struct NoNetwork;

impl QuoteProvider for NoNetwork {
    fn supply(&self, _: degenview_market_core::Listing) -> Supply {
        Supply::Polled
    }

    fn quotes(&self, _: Listing, _: &[QuoteRequest]) -> Result<Outcome, ProviderError> {
        Ok(Outcome::default())
    }

    fn batch_size(&self, _: Listing) -> usize {
        usize::MAX
    }

    fn resolve_chain(&self, _: DataSource, _: &str) -> Option<String> {
        None
    }
}

#[test]
fn the_window_asks_to_draw_again_well_inside_its_quote_lease() {
    let coordinator = WatchlistQuoteCoordinator::with_provider(
        WatchlistQuoteBook::default(),
        Arc::new(|| {}),
        Arc::new(NoNetwork),
        Config::default(),
    );
    let stock = InstrumentId::new(DataSource::Alpaca, "AAPL");
    let ctx = egui::Context::default();
    let frame = || {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            follow_quote(ui.ctx(), &coordinator, &stock);
        });
        output.textures_delta.clear();
        output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    };
    // The first frames of a context are repainted at once whatever is asked.
    frame();
    frame();
    let delay = frame();
    assert!(coordinator.has_subscriptions());
    assert!(
        delay < Duration::from_millis(SIDEBAR_LEASE_MS as u64 / 2),
        "{delay:?}"
    );
    coordinator.release(QUOTE_OWNER);
}

/// The frame a window is closed in is still drawn: one left empty showed the bare window for a
/// moment before it went.
#[test]
fn the_frame_the_window_closes_in_is_drawn_and_then_it_forgets_the_stock() {
    use degenview_fundamentals::Fundamentals;
    use degenview_fundamentals::testing::{
        FakeAlpaca, FakeContact, FakeTransport, ManualClock, TempDir,
    };
    let cache = TempDir::new();
    let sources = Sources {
        fundamentals: FundamentalsHost::over(Fundamentals::new(degenview_fundamentals::Config {
            cache_dir: cache.path().to_path_buf(),
            transport: Arc::new(FakeTransport::new()),
            alpaca: Arc::new(FakeAlpaca::new(true)),
            sec: Arc::new(FakeContact::new(true)),
            product: "DegenView/test".into(),
            clock: Arc::new(ManualClock::at(1_800_000_000_000)),
            on_change: Arc::new(|| {}),
        })),
        quotes: WatchlistQuoteBook::default(),
        coordinator: WatchlistQuoteCoordinator::with_provider(
            WatchlistQuoteBook::default(),
            Arc::new(|| {}),
            Arc::new(NoNetwork),
            Config::default(),
        ),
    };
    let window = FinancialsWindow::default();
    let ctx = egui::Context::default();
    window.open(&ctx, InstrumentId::new(DataSource::Alpaca, "AAPL"), None);
    let mut closing = egui::RawInput::default();
    closing.viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo {
            events: vec![egui::ViewportEvent::Close],
            ..Default::default()
        },
    );
    let mut output = ctx.run_ui(closing, |ui| window.show(ui, &sources));
    output.textures_delta.clear();
    assert!(!output.shapes.is_empty());
    assert_eq!(lock(&window.shown).instrument, None);
    sources.coordinator.release(QUOTE_OWNER);
}

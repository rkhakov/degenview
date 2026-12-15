//! One row of a market screener: a crypto pair's 24-hour ticker. The type is pure, so it lives in
//! `degenview-market-core` where the app's `model` may name it; the venues re-export it here.

pub use degenview_market_core::screener::ScreenerTicker;

use super::*;
use crate::ui::render_tests::Screen;
use degenview_market_core::InstrumentId;
use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2};

const TODAY: i64 = 20_437;

fn ticker(symbol: &str, base: &str, last: f64, open_24h: f64, quote_volume: f64) -> ScreenerTicker {
    ScreenerTicker {
        symbol: symbol.to_owned(),
        base: base.to_owned(),
        last,
        open_24h,
        quote_volume,
        trades: 1_200_000,
    }
}

/// Bitcoin moved most, so it leads the default order.
fn snapshot() -> Snapshot {
    Snapshot {
        market: Market::Perpetual,
        tickers: Arc::new(vec![
            ticker("ETHUSDT.P", "ETH", 3_030.0, 3_000.0, 1e9),
            ticker("BTCUSDT.P", "BTC", 110_000.0, 100_000.0, 2e9),
        ]),
        references: Arc::default(),
        fetched_at_ms: Some(1_765_800_000_000),
        error: None,
        loading: false,
    }
}

struct Rig {
    screen: Screen,
    state: ScreenerState,
    snapshot: Snapshot,
    lists: Vec<Watchlist>,
}

impl Rig {
    fn new() -> Self {
        Self {
            screen: Screen::new(egui::vec2(420.0, 600.0)),
            state: ScreenerState::new(Basis::Rolling24h),
            snapshot: snapshot(),
            lists: Vec::new(),
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<ScreenerAction> {
        let Self {
            screen,
            state,
            snapshot,
            lists,
        } = self;
        let mut actions = Vec::new();
        screen.run(events, |ui| {
            actions = show(ui, state, snapshot, lists, TODAY);
        });
        actions
    }

    fn click(&mut self, at: Pos2) -> Vec<ScreenerAction> {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut actions = self.frame(vec![Event::PointerMoved(at)]);
        actions.extend(self.frame(vec![button(true)]));
        actions.extend(self.frame(vec![button(false)]));
        actions
    }

    /// Replaces the volume field's text with `text`, typed.
    fn type_volume(&mut self, text: &str) {
        self.screen
            .ctx
            .memory_mut(|memory| memory.request_focus(volume_field_id()));
        self.frame(Vec::new());
        self.frame(vec![
            Event::Key {
                key: Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            },
            Event::Text(text.to_owned()),
        ]);
        self.frame(Vec::new());
    }
}

#[test]
fn a_row_click_opens_its_market() {
    let mut rig = Rig::new();
    // egui lays the first frame out to measure it, and `read_response` tells the frame before
    // the last: the third frame shows where the second put the rows.
    for _ in 0..3 {
        rig.frame(Vec::new());
    }
    let row = rig
        .screen
        .ctx
        .read_response(row_id("BTCUSDT.P"))
        .expect("the row of the market that moved most is drawn");
    let actions = rig.click(row.rect.center());
    let [ScreenerAction::Open(item)] = actions.as_slice() else {
        panic!("a click opens the row's market, and only that: {actions:?}");
    };
    assert_eq!(
        item.instrument,
        InstrumentId::new(DataSource::Binance, "BTCUSDT.P")
    );
}

#[test]
fn junk_volume_keeps_the_last_floor() {
    let mut rig = Rig::new();
    rig.frame(Vec::new());
    rig.type_volume("abc");
    assert_eq!(
        rig.state.volume_text, "abc",
        "the field shows what was typed"
    );
    assert_eq!(
        rig.state.min_volume, 50e6,
        "the filter keeps its last floor"
    );
}

#[test]
fn a_decimal_comma_sets_the_floor() {
    let mut rig = Rig::new();
    rig.frame(Vec::new());
    rig.type_volume("1,5M");
    assert_eq!(rig.state.min_volume, 1.5e6);
}

/// A busy market: forty pairs, rising and falling, one without a change.
fn busy() -> Snapshot {
    let coins = [
        "BTC", "ETH", "SOL", "1000PEPE", "WIF", "DOGE", "XRP", "BNB", "ADA", "AVAX", "LINK", "SUI",
        "TRX", "TON", "LTC", "NEAR", "APT", "ARB", "OP", "FARTCOIN",
    ];
    let mut tickers = Vec::new();
    for (index, (coin, quote)) in coins
        .iter()
        .flat_map(|coin| [(coin, "USDT"), (coin, "USDC")])
        .enumerate()
    {
        let swing = ((index * 37) % 41) as f64 - 20.0;
        let last = 0.000_012_3 * 10f64.powi((index % 11) as i32);
        tickers.push(ScreenerTicker {
            symbol: format!("{coin}{quote}.P"),
            base: (*coin).to_owned(),
            last,
            open_24h: if index == 7 {
                0.0
            } else {
                last / (1.0 + swing / 100.0)
            },
            quote_volume: 20e9 / (index + 1) as f64,
            trades: 4_000_000 / (index as u64 + 1),
        });
    }
    Snapshot {
        tickers: Arc::new(tickers),
        ..snapshot()
    }
}

fn rate_limited() -> degenview_market::error::ProviderError {
    degenview_market::error::ProviderError::new(
        DataSource::Binance,
        degenview_market::error::ErrorKind::RateLimited,
    )
}

/// [`minimum_width`] in the language in use.
fn narrowest() -> f32 {
    let mut screen = Screen::new(egui::vec2(400.0, 400.0));
    let mut width = 0.0;
    screen.run(Vec::new(), |ui| width = minimum_width(ui));
    width.ceil()
}

#[test]
#[ignore = "writes pictures"]
fn gallery_of_the_panel() {
    use crate::i18n::{self, Locale};
    use crate::ui::theme::{self, AppTheme, RestoreDefaultTheme};
    let _restore = RestoreDefaultTheme;
    let failed = Snapshot {
        error: Some(rate_limited()),
        ..busy()
    };
    let unavailable = Snapshot {
        tickers: Arc::default(),
        fetched_at_ms: None,
        error: Some(rate_limited()),
        ..snapshot()
    };
    let loading = Snapshot {
        tickers: Arc::default(),
        fetched_at_ms: None,
        loading: true,
        ..snapshot()
    };
    let cases: Vec<(&str, Snapshot, f64)> = vec![
        ("busy", busy(), 0.0),
        ("failed", failed, 0.0),
        ("unavailable", unavailable, 0.0),
        ("loading", loading, 0.0),
        ("filtered", busy(), 1e12),
    ];
    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        for (wide, locale) in [(true, Locale::ENGLISH), (false, Locale::PSEUDO)] {
            for (name, snapshot, floor) in &cases {
                i18n::with_locale(locale, || {
                    let width = if wide { 420.0 } else { narrowest() };
                    let mut screen = Screen::new(egui::vec2(width, 640.0));
                    theme::apply(&screen.ctx, app_theme);
                    let mut state = ScreenerState::new(Basis::Rolling24h);
                    state.min_volume = *floor;
                    let mut last = None;
                    for _ in 0..3 {
                        last = Some(screen.run(Vec::new(), |ui| {
                            ui.painter()
                                .rect_filled(ui.max_rect(), 0.0, theme::chrome());
                            show(ui, &mut state, snapshot, &[], TODAY);
                        }));
                    }
                    let output = last.expect("drawn");
                    eprintln!("{name} {width} cut: {:?}", Screen::truncated_text(&output));
                    screen.save(&format!("screener-{name}-{theme_name}-{width}"), output);
                });
            }
        }
    }
}

#[test]
#[ignore = "writes pictures"]
fn gallery_of_the_row_menu() {
    use crate::ui::theme::{self, AppTheme, RestoreDefaultTheme};
    let _restore = RestoreDefaultTheme;
    let mut list = Watchlist::new("Crypto");
    list.entries
        .push(crate::model::watchlist::WatchlistEntry::Instrument(
            instrument(&busy().tickers[0]),
        ));
    let lists = vec![list, Watchlist::new("Majors and memes")];
    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        let mut rig = Rig {
            snapshot: busy(),
            lists: lists.clone(),
            ..Rig::new()
        };
        theme::apply(&rig.screen.ctx, app_theme);
        for _ in 0..3 {
            rig.frame(Vec::new());
        }
        let row = rig
            .screen
            .ctx
            .read_response(row_id("BTCUSDT.P"))
            .expect("drawn")
            .rect;
        let at = row.left_center() + egui::vec2(60.0, 0.0);
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        rig.frame(vec![Event::PointerMoved(at)]);
        rig.frame(vec![button(true)]);
        rig.frame(vec![button(false)]);
        // Over the submenu's row, so the lists show too.
        let lists_row = at + egui::vec2(40.0, 12.0 + 2.0 * kit::MENU_ROW_HEIGHT + 4.0);
        rig.frame(vec![Event::PointerMoved(lists_row)]);
        let Rig {
            screen,
            state,
            snapshot,
            lists,
        } = &mut rig;
        let mut last = None;
        for _ in 0..3 {
            last = Some(screen.run(Vec::new(), |ui| {
                ui.painter()
                    .rect_filled(ui.max_rect(), 0.0, theme::chrome());
                show(ui, state, snapshot, lists, TODAY);
            }));
        }
        screen.save(&format!("screener-menu-{theme_name}"), last.expect("drawn"));
    }
}

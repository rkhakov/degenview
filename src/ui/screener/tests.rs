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

fn snapshot() -> Snapshot {
    Snapshot {
        market: Market::Perpetual,
        tickers: Arc::new(vec![
            ticker("ETHUSDT.P", "ETH", 3_030.0, 3_000.0, 1e9),
            ticker("BTCUSDT.P", "BTC", 110_000.0, 100_000.0, 2e9),
        ]),
        days: Arc::default(),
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
            state: ScreenerState::new(Filters::new(Basis::Rolling24h)),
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

    fn type_volume(&mut self, text: &str) {
        self.type_into(volume_field_id(self.state.id), text);
    }

    fn type_into(&mut self, field: Id, text: &str) {
        self.screen
            .ctx
            .memory_mut(|memory| memory.request_focus(field));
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
        .read_response(row_id(rig.state.id, "BTCUSDT.P"))
        .expect("the row of the market that moved most is drawn");
    let actions = rig.click(row.rect.center());
    let [ScreenerAction::Market(WatchlistAction::Open(item))] = actions.as_slice() else {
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
        rig.state.filters.min_volume, 50e6,
        "the filter keeps its last floor"
    );
}

#[test]
fn a_decimal_comma_sets_the_floor() {
    let mut rig = Rig::new();
    rig.frame(Vec::new());
    rig.type_volume("1,5M");
    assert_eq!(rig.state.filters.min_volume, 1.5e6);
}

#[test]
fn the_highlight_threshold_is_typed_and_junk_keeps_the_last() {
    let mut rig = Rig::new();
    rig.frame(Vec::new());
    assert_eq!(
        rig.state.filters.highlight, 5.0,
        "moves of 5% stand out at first"
    );
    let field = highlight_field_id(rig.state.id);
    rig.type_into(field, "2,5%");
    assert_eq!(rig.state.filters.highlight, 2.5);
    rig.type_into(field, "abc");
    assert_eq!(rig.state.highlight_text, "abc");
    assert_eq!(
        rig.state.filters.highlight, 2.5,
        "junk keeps the last threshold"
    );
}

#[test]
fn a_changed_filter_is_handed_out_to_be_saved_once() {
    let mut rig = Rig::new();
    for _ in 0..3 {
        rig.frame(Vec::new());
    }
    let spot = rig
        .screen
        .ctx
        .read_response(rig.state.id.with("market").with(1))
        .expect("the Spot segment")
        .rect
        .center();
    let chosen = Filters {
        market: Market::Spot,
        ..Filters::new(Basis::Rolling24h)
    };
    assert_eq!(rig.click(spot), [ScreenerAction::SetFilters(chosen)]);
    assert_eq!(rig.frame(Vec::new()), [], "nothing changed since");
}

#[test]
fn a_panel_opens_on_the_filters_it_is_given() {
    let mut rig = Rig::new();
    rig.state = ScreenerState::new(Filters {
        min_volume: 1.5e9,
        highlight: 2.5,
        ..Filters::new(Basis::UtcDay)
    });
    assert_eq!(rig.frame(Vec::new()), [], "drawing them changes nothing");
    let words = rig.words();
    for text in ["1.5B", "2.5%", "BTC"] {
        assert!(words.contains(&text.to_owned()), "{text}: {words:?}");
    }
    assert!(!words.contains(&"ETH".to_owned()), "under the floor");
}

fn drawn(rig: &Rig, symbol: &str) -> bool {
    rig.screen
        .ctx
        .read_response(row_id(rig.state.id, symbol))
        .is_some()
}

#[test]
fn the_list_is_back_at_the_top_once_the_other_market_arrives() {
    let mut rig = Rig {
        snapshot: busy(),
        ..Rig::new()
    };
    for _ in 0..3 {
        rig.frame(Vec::new());
    }
    let top = rig.state.order[0].clone();
    assert!(drawn(&rig, &top), "the list starts at its top");
    let over_rows = egui::pos2(200.0, 400.0);
    rig.frame(vec![Event::PointerMoved(over_rows)]);
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -3000.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
        source: egui::MouseWheelSource::Unknown,
    };
    for _ in 0..3 {
        rig.frame(vec![wheel.clone()]);
    }
    for _ in 0..10 {
        rig.frame(Vec::new());
    }
    assert!(!drawn(&rig, &top), "the wheel scrolled the first row away");

    let spot = rig
        .screen
        .ctx
        .read_response(rig.state.id.with("market").with(1))
        .expect("the Spot segment")
        .rect
        .center();
    rig.click(spot);
    assert_eq!(rig.state.filters.market, Market::Spot);
    // The spot rows are still on their way: the panel says so, and holds no rows.
    for _ in 0..3 {
        rig.frame(Vec::new());
    }
    rig.snapshot = Snapshot {
        market: Market::Spot,
        ..busy()
    };
    for _ in 0..3 {
        rig.frame(Vec::new());
    }
    let top = rig.state.order[0].clone();
    assert!(
        drawn(&rig, &top),
        "the other market's list opens at its top, not where the last one was scrolled"
    );
}

#[test]
fn two_panels_keep_their_own_volume_field() {
    let mut screen = Screen::new(egui::vec2(840.0, 600.0));
    let mut panels = [
        ScreenerState::new(Filters::new(Basis::Rolling24h)).with_id(Id::unique(("screener", 1))),
        ScreenerState::new(Filters::new(Basis::Rolling24h)).with_id(Id::unique(("screener", 2))),
    ];
    let shown = snapshot();
    let frame = |screen: &mut Screen, panels: &mut [ScreenerState; 2], events| {
        screen.run(events, |ui| {
            let halves = [
                Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 600.0)),
                Rect::from_min_size(egui::pos2(420.0, 0.0), egui::vec2(420.0, 600.0)),
            ];
            for (state, half) in panels.iter_mut().zip(halves) {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(half));
                show(&mut child, state, &shown, &[], TODAY);
            }
        });
    };
    frame(&mut screen, &mut panels, Vec::new());
    let first = volume_field_id(panels[0].id);
    screen.ctx.memory_mut(|memory| memory.request_focus(first));
    frame(&mut screen, &mut panels, Vec::new());
    frame(
        &mut screen,
        &mut panels,
        vec![
            Event::Key {
                key: Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            },
            Event::Text("1B".to_owned()),
        ],
    );
    frame(&mut screen, &mut panels, Vec::new());
    assert_eq!(
        panels[0].filters.min_volume, 1e9,
        "the field typed in sets its floor"
    );
    assert_eq!(
        panels[1].volume_text, "50M",
        "the other tab's field is untouched"
    );
    assert_eq!(panels[1].filters.min_volume, 50e6);
}

fn busy() -> Snapshot {
    let coins = [
        "BTC", "ETH", "SOL", "1000PEPE", "WIF", "DOGE", "XRP", "BNB", "ADA", "AVAX", "LINK", "SUI",
        "TRX", "TON", "LTC", "NEAR", "APT", "ARB", "OP", "FARTCOIN",
    ];
    let mut tickers = Vec::new();
    for (index, coin) in coins.iter().enumerate() {
        let swing = ((index * 37) % 41) as f64 - 20.0;
        let last = 0.000_012_3 * 10f64.powi((index % 11) as i32);
        tickers.push(ScreenerTicker {
            symbol: format!("{coin}USDT.P"),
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

fn narrowest() -> f32 {
    narrowest_without(&[])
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
    let utc_day = {
        let snapshot = busy();
        let days = snapshot
            .tickers
            .iter()
            .step_by(2)
            .map(|ticker| {
                let stats = crate::model::screener::DayStats {
                    day: TODAY,
                    reference: Some(ticker.last / 1.031),
                    open: ticker.last / 1.031,
                    quote_volume: ticker.quote_volume / 3.0,
                    trades: ticker.trades / 3,
                };
                (ticker.symbol.clone(), stats)
            })
            .collect();
        Snapshot {
            days: Arc::new(days),
            ..snapshot
        }
    };
    let cases: Vec<(&str, Snapshot, f64, Basis)> = vec![
        ("busy", busy(), 0.0, Basis::Rolling24h),
        ("utc-day", utc_day, 0.0, Basis::UtcDay),
        ("failed", failed, 0.0, Basis::Rolling24h),
        ("unavailable", unavailable, 0.0, Basis::Rolling24h),
        ("loading", loading, 0.0, Basis::Rolling24h),
        ("filtered", busy(), 1e12, Basis::Rolling24h),
    ];
    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        for (wide, locale) in [(true, Locale::ENGLISH), (false, Locale::PSEUDO)] {
            for (name, snapshot, floor, basis) in &cases {
                i18n::with_locale(locale, || {
                    let width = if wide { 420.0 } else { narrowest() };
                    let mut screen = Screen::new(egui::vec2(width, 640.0));
                    theme::apply(&screen.ctx, app_theme);
                    let mut state = ScreenerState::new(Filters::new(*basis));
                    state.filters.min_volume = *floor;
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
            .read_response(row_id(rig.state.id, "BTCUSDT.P"))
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

impl Rig {
    fn frame_output(&mut self) -> egui::FullOutput {
        let Self {
            screen,
            state,
            snapshot,
            lists,
        } = self;
        screen.run(Vec::new(), |ui| {
            show(ui, state, snapshot, lists, TODAY);
        })
    }

    fn words(&mut self) -> Vec<String> {
        for _ in 0..2 {
            self.frame(Vec::new());
        }
        Screen::words(&self.frame_output())
    }
}

#[test]
fn a_hidden_column_is_not_drawn_and_the_panel_narrows() {
    let trades = title(Column::Trades).to_owned();
    let mut rig = Rig::new();
    assert!(rig.words().contains(&trades), "every column shows at first");

    rig.state.hidden = vec![Column::Trades];
    let words = rig.words();
    assert!(!words.contains(&trades), "the hidden column has no title");
    assert!(
        words.contains(&title(Column::Volume).to_owned()),
        "the others keep theirs"
    );

    let mut screen = Screen::new(egui::vec2(400.0, 400.0));
    let mut widths = (0.0, 0.0);
    screen.run(Vec::new(), |ui| {
        widths = (minimum_width(ui, &[]), minimum_width(ui, &[Column::Trades]));
    });
    assert!(
        widths.1 < widths.0,
        "the panel needs less room without a column: {widths:?}"
    );
}

#[test]
fn the_gear_menu_toggles_a_column() {
    let mut rig = Rig::new();
    for _ in 0..3 {
        rig.frame(Vec::new());
    }
    let gear = rig
        .screen
        .ctx
        .read_response(market_table::columns_button_id(rig.state.id))
        .expect("the columns button is drawn");
    let menu = egui::Popup::default_response_id(&gear);
    rig.click(gear.rect.center());
    rig.frame(Vec::new());
    let row = menu_row(&mut rig, Column::Trades);
    let actions = rig.click(row);
    assert_eq!(
        actions,
        [ScreenerAction::SetHiddenColumns(vec![Column::Trades])]
    );
    assert_eq!(
        rig.state.hidden,
        [Column::Trades],
        "the panel hides it at once"
    );
    rig.frame(Vec::new());
    assert!(
        egui::Popup::is_id_open(&rig.screen.ctx, menu),
        "a toggle leaves the menu open"
    );

    let row = menu_row(&mut rig, Column::Price);
    let actions = rig.click(row);
    assert_eq!(
        actions,
        [ScreenerAction::SetHiddenColumns(vec![
            Column::Price,
            Column::Trades
        ])],
        "a second column is toggled in the same visit"
    );
    assert!(egui::Popup::is_id_open(&rig.screen.ctx, menu));
}

/// Where the open columns menu shows `column`'s row. The menu is painted over the panel, so its
/// row is the last of that title drawn.
fn menu_row(rig: &mut Rig, column: Column) -> Pos2 {
    let output = rig.frame_output();
    let shown = title(column);
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == shown => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .next_back()
        .expect("the menu lists the column")
}

#[test]
fn sorting_survives_hiding_its_column() {
    let mut rig = Rig {
        snapshot: busy(),
        ..Rig::new()
    };
    let by_volume = Sort::Other {
        column: Column::Volume,
        descending: true,
    };
    rig.state.filters.sort = by_volume;
    rig.state.filters.min_volume = 0.0;
    rig.state.hidden = vec![Column::Volume];
    for _ in 0..3 {
        rig.frame(Vec::new());
    }
    assert_eq!(
        rig.state.filters.sort, by_volume,
        "the sort stays as it was"
    );
    let volume = |symbol: &str| {
        rig.snapshot
            .tickers
            .iter()
            .find(|ticker| ticker.symbol == symbol)
            .expect("listed")
            .quote_volume
    };
    let volumes: Vec<f64> = rig
        .state
        .order
        .iter()
        .map(|symbol| volume(symbol))
        .collect();
    assert!(volumes.len() > 1);
    assert!(
        volumes.windows(2).all(|pair| pair[0] >= pair[1]),
        "rows still in volume order: {volumes:?}"
    );
}

#[test]
#[ignore = "writes pictures"]
fn gallery_of_the_columns_menu() {
    use crate::i18n::{self, Locale};
    use crate::ui::theme::{self, AppTheme, RestoreDefaultTheme};
    let _restore = RestoreDefaultTheme;
    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        for (wide, locale) in [(true, Locale::ENGLISH), (false, Locale::PSEUDO)] {
            i18n::with_locale(locale, || {
                let width = if wide {
                    420.0
                } else {
                    narrowest_without(&[Column::Trades])
                };
                let mut rig = Rig {
                    screen: Screen::new(egui::vec2(width, 640.0)),
                    snapshot: busy(),
                    ..Rig::new()
                };
                rig.state.hidden = vec![Column::Trades];
                theme::apply(&rig.screen.ctx, app_theme);
                for _ in 0..3 {
                    rig.frame(Vec::new());
                }
                let gear = rig
                    .screen
                    .ctx
                    .read_response(market_table::columns_button_id(rig.state.id))
                    .expect("drawn")
                    .rect
                    .center();
                rig.click(gear);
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
                screen.save(
                    &format!("screener-columns-{theme_name}-{width}"),
                    last.expect("drawn"),
                );
            });
        }
    }
}

fn narrowest_without(hidden: &[Column]) -> f32 {
    let mut screen = Screen::new(egui::vec2(400.0, 400.0));
    let mut width = 0.0;
    screen.run(Vec::new(), |ui| width = minimum_width(ui, hidden));
    width.ceil()
}

fn sort_row(rig: &mut Rig, sort: ChangeSort) -> Pos2 {
    let output = rig.frame_output();
    let shown = change_sort_name(sort);
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == shown => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .next_back()
        .expect("the menu lists the order")
}

#[test]
fn right_click_on_change_offers_the_four_orders() {
    let mut rig = Rig::new();
    for _ in 0..3 {
        rig.frame(Vec::new());
    }
    let header = rig
        .screen
        .ctx
        .read_response(rig.state.id.with("column").with("Change"))
        .expect("the change header is drawn");
    let at = header.rect.center();
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    rig.frame(vec![Event::PointerMoved(at)]);
    rig.frame(vec![button(true)]);
    rig.frame(vec![button(false)]);
    rig.frame(Vec::new());
    let menu = egui::Popup::default_response_id(&header);
    assert!(egui::Popup::is_id_open(&rig.screen.ctx, menu));
    for sort in ChangeSort::ALL {
        sort_row(&mut rig, sort);
    }
    let row = sort_row(&mut rig, ChangeSort::FallFirst);
    rig.click(row);
    assert_eq!(rig.state.filters.sort, Sort::Change(ChangeSort::FallFirst));
    rig.frame(Vec::new());
    assert!(
        !egui::Popup::is_id_open(&rig.screen.ctx, menu),
        "a choice closes the menu"
    );
}

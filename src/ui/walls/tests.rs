use super::*;
use crate::model::walls::MarketWalls;
use crate::ui::render_tests::Screen;
use degenview_market::error::{ErrorKind, ProviderError};
use eframe::egui::{self, Event, Key as Button, Modifiers, PointerButton, Pos2};

const NOW: i64 = 1_765_800_000_000;

fn wall(side: Side, price: &str, notional: f64, strength: f64, distance: f64) -> Wall {
    Wall {
        side,
        price: Price::parse(price).expect("a price"),
        notional,
        strength,
        distance,
        since: Since::Placed(NOW - 12 * 60_000),
    }
}

fn market(base: &str, quote_volume: f64, walls: Vec<Wall>) -> MarketWalls {
    MarketWalls {
        symbol: format!("{base}USDT.P"),
        base: base.to_owned(),
        quote_volume: Some(quote_volume),
        settled: true,
        walls,
    }
}

fn snapshot() -> Snapshot {
    Snapshot {
        markets: vec![
            market(
                "BTC",
                9e9,
                vec![wall(Side::Bid, "110000", 6.3e6, 4.2, 1.05)],
            ),
            market("ETH", 5e9, vec![wall(Side::Ask, "3150.5", 1.2e6, 7.0, 2.4)]),
        ],
        scanned: Some(20e6),
        error: None,
    }
}

struct Rig {
    screen: Screen,
    state: WallsState,
    snapshot: Snapshot,
}

impl Rig {
    fn new() -> Self {
        Self::of(snapshot())
    }

    fn of(snapshot: Snapshot) -> Self {
        Self {
            screen: Screen::new(egui::vec2(520.0, 600.0)),
            state: WallsState::new(Filters::default(), Id::unique("walls")),
            snapshot,
        }
    }

    fn run(&mut self, events: Vec<Event>) -> (Vec<WallsAction>, egui::FullOutput) {
        let Self {
            screen,
            state,
            snapshot,
        } = self;
        let mut actions = Vec::new();
        let output = screen.run(events, |ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, theme::chrome());
            actions = show(ui, state, snapshot, &[], NOW);
        });
        (actions, output)
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<WallsAction> {
        self.run(events).0
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.frame(Vec::new());
        }
    }

    fn click(&mut self, id: Id) -> Vec<WallsAction> {
        self.settle();
        let response = self.screen.ctx.read_response(id).expect("it is drawn");
        let at = response.rect.center();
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

    fn type_into(&mut self, field: Field, text: &str) -> Vec<WallsAction> {
        let id = field.id(self.state.id);
        self.screen
            .ctx
            .memory_mut(|memory| memory.request_focus(id));
        self.frame(Vec::new());
        let select_all = Event::Key {
            key: Button::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        self.frame(vec![select_all, Event::Text(text.to_owned())])
    }

    fn words(&mut self) -> Vec<String> {
        self.settle();
        Screen::words(&self.run(Vec::new()).1)
    }

    fn says(&mut self, text: &str) -> bool {
        self.words().iter().any(|words| words == text)
    }

    fn symbols(&self) -> Vec<&str> {
        let rows = self.state.rows.iter();
        rows.map(|row| row.symbol.as_str()).collect()
    }
}

#[test]
fn a_row_says_which_order_it_is_and_a_click_opens_its_market() {
    let mut rig = Rig::new();
    let words = rig.words();
    for text in [
        "110,000", "-1.05%", "$6.30M", "×4.2", "12m", "3,150.5", "+2.40%",
    ] {
        assert!(words.contains(&text.to_owned()), "{text}: {words:?}");
    }
    let key = rig.state.rows[1].key();
    let actions = rig.click(row_id(rig.state.id, &key));
    let [WallsAction::Open(item, threshold)] = actions.as_slice() else {
        panic!("a click opens the row's market, and only that: {actions:?}");
    };
    assert_eq!(item.instrument.symbol, "BTCUSDT.P");
    assert_eq!(*threshold, rig.state.filters.threshold);
}

#[test]
fn a_typed_filter_applies_at_once_and_junk_keeps_the_last() {
    let mut rig = Rig::new();
    rig.settle();
    for (field, text, value) in [
        (Field::Limit(Limit::Size), "1,5M", 1.5e6),
        (Field::Limit(Limit::Strength), "×4.5", 4.5),
        (Field::Limit(Limit::Strength), "6", 6.0),
        (Field::Limit(Limit::Within), "2%", 2.0),
        (Field::Limit(Limit::Within), "40%", 5.0),
        (Field::Limit(Limit::Age), "0", 0.0),
        (Field::Volume, "1B", 1e9),
    ] {
        let actions = rig.type_into(field, text);
        let filters = rig.state.filters.clone();
        assert_eq!(actions, [WallsAction::SetFilters(filters)], "{field:?}");
        assert_eq!(*field.of(&mut rig.state.filters), value, "{field:?} {text}");
        assert_eq!(rig.type_into(field, "junk"), [], "{field:?}");
        assert_eq!(*field.of(&mut rig.state.filters), value, "{field:?} junk");
    }
}

#[test]
fn a_panel_opens_on_the_filters_it_is_given() {
    let mut rig = Rig::new();
    let filters = Filters {
        threshold: Threshold {
            size: 1.25e6,
            strength: 6.5,
            within: 3.0,
            minutes: 2.5,
        },
        min_volume: 35e6,
        ..Filters::default()
    };
    rig.state = WallsState::new(filters, Id::unique("walls"));
    assert_eq!(rig.frame(Vec::new()), [], "drawing them changes nothing");
    let words = rig.words();
    for text in ["1.25M", "×6.5", "3%", "2.5", "35M"] {
        assert!(words.contains(&text.to_owned()), "{text}: {words:?}");
    }
}

#[test]
fn a_hidden_column_is_saved_and_not_drawn() {
    let mut rig = Rig::new();
    assert!(rig.says("×4.2"));
    let gear = market_table::columns_button_id(rig.state.id);
    assert_eq!(rig.click(gear), [], "it only opens the menu");
    rig.state.filters.hidden = vec![Column::Strength];
    assert!(!rig.says("×4.2"));
}

#[test]
fn a_panel_without_rows_says_why() {
    let error = Some(ProviderError::new(
        DataSource::Binance,
        ErrorKind::RateLimited,
    ));
    let unread = || MarketWalls {
        settled: false,
        walls: Vec::new(),
        ..market("BTC", 9e9, Vec::new())
    };
    for (snapshot, text) in [
        (Snapshot::default(), tr!("Loading…")),
        (
            Snapshot {
                scanned: Some(1e9),
                ..Snapshot::default()
            },
            // The feed has yet to follow the volume asked for.
            tr!("Loading…"),
        ),
        (
            Snapshot {
                scanned: Some(20e6),
                ..Snapshot::default()
            },
            tr!("No markets above this volume"),
        ),
        (
            Snapshot {
                markets: vec![unread()],
                ..snapshot()
            },
            tr!("Reading order books…"),
        ),
        (
            Snapshot {
                markets: vec![unread()],
                error,
                ..snapshot()
            },
            tr!("Markets unavailable"),
        ),
        (
            Snapshot {
                markets: vec![market("BTC", 9e9, Vec::new())],
                ..snapshot()
            },
            tr!("No walls right now"),
        ),
    ] {
        let mut rig = Rig::of(snapshot);
        let words = rig.words();
        assert!(words.contains(&text.to_owned()), "{text}: {words:?}");
    }
}

#[test]
fn rows_keep_their_places_under_the_pointer() {
    let mut rig = Rig::new();
    rig.settle();
    assert_eq!(rig.symbols(), ["ETHUSDT.P", "BTCUSDT.P"], "strongest first");
    let over = |rig: &mut Rig| rig.frame(vec![Event::PointerMoved(Pos2::new(200.0, 400.0))]);
    over(&mut rig);
    rig.snapshot = Snapshot {
        markets: vec![
            market("SOL", 2e9, vec![wall(Side::Bid, "150", 4e5, 20.0, 1.0)]),
            market("BTC", 9e9, vec![wall(Side::Bid, "110000", 6e6, 9.0, 1.0)]),
        ],
        ..snapshot()
    };
    over(&mut rig);
    assert_eq!(rig.symbols(), ["ETHUSDT.P", "BTCUSDT.P", "SOLUSDT.P"]);
    assert!(rig.state.rows[0].gone);
    let counted = tr_n!(2, "{count} wall", "{count} walls");
    let output = rig.run(Vec::new()).1;
    let footer = Screen::words(&output).join(" ");
    assert!(footer.contains(&counted), "one is gone: {footer}");

    rig.frame(vec![Event::PointerGone]);
    rig.settle();
    assert_eq!(rig.symbols(), ["SOLUSDT.P", "BTCUSDT.P"]);

    over(&mut rig);
    rig.snapshot = snapshot();
    rig.settle();
    assert_eq!(rig.symbols(), ["SOLUSDT.P", "BTCUSDT.P", "ETHUSDT.P"]);
    rig.screen.wait(10.0);
    rig.settle();
    let live = ["ETHUSDT.P", "BTCUSDT.P"];
    assert_eq!(rig.symbols(), live, "a pointer left there does not stop it");
}

/// A busy market: coins of every size of price, both sides, every age.
fn busy() -> Snapshot {
    let coins = [
        ("BTC", "110250", 9e9),
        ("ETH", "3150.55", 5e9),
        ("SOL", "148.2", 2e9),
        ("1000PEPE", "0.0039922", 4e8),
        ("FARTCOIN", "0.98765", 1e8),
        ("DOGE", "0.05056", 3e8),
        ("WLFI", "0.007096", 9e7),
        ("XRP", "0.7945", 8e8),
        ("TRUMP", "7.891", 6e7),
        ("ALGO", "0.11274", 5e7),
        ("UNI", "4.402", 7e7),
    ];
    let markets = coins
        .iter()
        .enumerate()
        .map(|(at, &(base, price, volume))| {
            let side = if at % 3 == 0 { Side::Ask } else { Side::Bid };
            let strength = 19.4 / (1.0 + at as f64 * 0.4);
            let mut walls = vec![wall(
                side,
                price,
                volume / (900.0 + 700.0 * at as f64),
                strength,
                0.04 + at as f64 * 0.27,
            )];
            walls[0].notional = walls[0].notional.max(101e3);
            walls[0].since = match at % 4 {
                0 => Since::Seen(NOW - 95_000 * (at as i64 + 1)),
                1 => Since::Placed(NOW - 65_000),
                2 => Since::Placed(NOW - 11_100_000),
                _ => Since::Seen(NOW - 47_000),
            };
            market(base, volume, walls)
        });
    let unread = MarketWalls {
        settled: false,
        ..market("ADA", 6e7, Vec::new())
    };
    Snapshot {
        markets: markets.chain([unread]).collect(),
        ..snapshot()
    }
}

fn narrowest() -> f32 {
    let mut screen = Screen::new(egui::vec2(400.0, 400.0));
    let mut width = 0.0;
    screen.run(Vec::new(), |ui| width = minimum_width(ui, &[]));
    width.ceil()
}

#[test]
#[ignore = "writes pictures"]
fn gallery_of_the_panel() {
    use crate::i18n::{self, Locale};
    use crate::ui::theme::{AppTheme, RestoreDefaultTheme};
    let _restore = RestoreDefaultTheme;
    let failed = Snapshot {
        error: Some(ProviderError::new(
            DataSource::Binance,
            ErrorKind::RateLimited,
        )),
        ..busy()
    };
    let unavailable = Snapshot {
        markets: Vec::new(),
        ..failed.clone()
    };
    let none = Snapshot {
        markets: vec![market("BTC", 9e9, Vec::new())],
        ..snapshot()
    };
    let cases = [
        ("busy", busy()),
        ("failed", failed),
        ("unavailable", unavailable),
        ("none", none),
        ("loading", Snapshot::default()),
    ];
    let russian = Locale::from_tag("ru").expect("a language of the app");
    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        for (locale_name, locale) in [
            ("en", Locale::ENGLISH),
            ("ru", russian),
            ("xa", Locale::PSEUDO),
        ] {
            for (name, snapshot) in &cases {
                i18n::with_locale(locale, || {
                    let width = narrowest().max(if locale_name == "en" { 520.0 } else { 0.0 });
                    let mut rig = Rig::of(snapshot.clone());
                    rig.screen = Screen::new(egui::vec2(width, 560.0));
                    theme::apply(&rig.screen.ctx, app_theme);
                    rig.settle();
                    let output = rig.run(Vec::new()).1;
                    eprintln!("{name} {width} cut: {:?}", Screen::truncated_text(&output));
                    let picture = format!("walls-{name}-{locale_name}-{theme_name}");
                    rig.screen.save(&picture, output);
                });
            }
        }
    }
}

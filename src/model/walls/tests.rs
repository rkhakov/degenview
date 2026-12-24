use super::*;

const NOW: i64 = 10_000_000;

fn wall(price: &str, notional: f64, strength: f64, distance: f64) -> Wall {
    Wall {
        side: Side::Bid,
        price: Price::parse(price).expect("a price"),
        notional,
        strength,
        distance,
        since: Since::Seen(NOW - 60_000),
    }
}

fn market(symbol: &str, quote_volume: f64, walls: Vec<Wall>) -> MarketWalls {
    MarketWalls {
        symbol: symbol.to_owned(),
        base: symbol.trim_end_matches("USDT.P").to_owned(),
        quote_volume: Some(quote_volume),
        settled: true,
        walls,
    }
}

fn symbols(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|row| row.symbol.as_str()).collect()
}

fn listed(markets: &[MarketWalls], filters: &Filters) -> Vec<Row> {
    arrange(markets, filters, &HashSet::new(), NOW)
}

#[test]
fn walls_are_offered_for_dollar_markets_of_binance_only() {
    let of = |source, symbol: &str| market_of(source, symbol);
    assert_eq!(
        of(DataSource::Binance, "btcusdt"),
        Some((Market::Spot, "BTCUSDT".to_owned()))
    );
    assert_eq!(
        of(DataSource::Binance, "BTCUSDT.P"),
        Some((Market::Perpetual, "BTCUSDT.P".to_owned()))
    );
    assert_eq!(
        of(DataSource::Binance, "ETHUSDC"),
        Some((Market::Spot, "ETHUSDC".to_owned()))
    );
    assert_eq!(of(DataSource::Binance, "ETHBTC"), None, "sized in bitcoin");
    assert_eq!(of(DataSource::Bybit, "BTCUSDT"), None, "not yet");
    assert_eq!(of(DataSource::Yahoo, "AAPL"), None);
}

#[test]
fn every_limit_leaves_out_what_is_under_it() {
    let passes = |wall: Wall| {
        let markets = [market("BTCUSDT.P", 1e9, vec![wall])];
        !listed(&markets, &Filters::default()).is_empty()
    };
    assert!(passes(wall("100", 100e3, 3.0, 3.0)));
    assert!(!passes(wall("100", 99e3, 3.0, 3.0)), "too small");
    assert!(!passes(wall("100", 100e3, 2.9, 3.0)), "too weak");
    assert!(!passes(wall("100", 100e3, 3.0, 3.1)), "too far");
}

#[test]
fn a_shown_wall_stays_until_it_is_well_under_the_limits() {
    let filters = Filters::default();
    let strong = [market("A", 1e9, vec![wall("100", 100e3, 3.0, 2.0)])];
    let shown: HashSet<Key> = listed(&strong, &filters).iter().map(Row::key).collect();
    let rows = |wall| arrange(&[market("A", 1e9, vec![wall])], &filters, &shown, NOW).len();
    assert_eq!(rows(wall("100", 75e3, 2.2, 3.2)), 1);
    assert_eq!(rows(wall("100", 69e3, 3.0, 2.0)), 0);
    assert_eq!(rows(wall("100", 100e3, 2.0, 2.0)), 0);
    assert_eq!(rows(wall("100", 100e3, 3.0, 3.4)), 0);
    assert_eq!(rows(wall("101", 75e3, 2.2, 2.0)), 0, "another wall");
}

#[test]
fn a_panel_lists_only_the_markets_it_scans() {
    let one = || vec![wall("100", 1e6, 5.0, 1.0)];
    let unread = MarketWalls {
        settled: false,
        ..market("SOLUSDT.P", 1e9, one())
    };
    let charted = MarketWalls {
        quote_volume: None,
        ..market("TSLAUSDT.P", 0.0, one())
    };
    let markets = [
        market("BTCUSDT.P", 1e9, one()),
        market("THINUSDT.P", 19e6, one()),
        unread,
        charted,
    ];
    let filters = Filters::default();
    assert_eq!(symbols(&listed(&markets, &filters)), ["BTCUSDT.P"]);
    assert_eq!(progress(&markets, &filters), Progress { read: 1, of: 2 });
}

#[test]
fn a_wall_placed_just_now_waits_for_the_age_asked_for() {
    let filters = Filters::default();
    assert_eq!(filters.threshold.minutes, 1.0);
    let rows = |since| {
        let wall = Wall {
            since,
            ..wall("100", 1e6, 5.0, 1.0)
        };
        listed(&[market("A", 1e9, vec![wall])], &filters).len()
    };
    assert_eq!(rows(Since::Placed(NOW - 59_000)), 0);
    assert_eq!(rows(Since::Placed(NOW - 60_000)), 1);
    assert_eq!(
        rows(Since::Seen(NOW - 1_000)),
        1,
        "it stood before the book was read: how long is not known"
    );
}

#[test]
fn one_side_can_be_listed_alone() {
    let ask = Wall {
        side: Side::Ask,
        ..wall("101", 1e6, 5.0, 1.0)
    };
    let markets = [market("A", 1e9, vec![wall("99", 1e6, 5.0, 1.0), ask])];
    let sides = |sides| {
        let filters = Filters {
            sides,
            ..Filters::default()
        };
        listed(&markets, &filters)
            .iter()
            .map(|row| row.wall.side)
            .collect::<Vec<_>>()
    };
    assert_eq!(sides(Sides::Bids), [Side::Bid]);
    assert_eq!(sides(Sides::Asks), [Side::Ask]);
    assert_eq!(sides(Sides::Both).len(), 2);
}

#[test]
fn each_column_sorts_by_its_own_figure() {
    let old = Wall {
        since: Since::Placed(NOW - 600_000),
        ..wall("5", 1e6, 4.0, 2.0)
    };
    // B trades ten times as much as A, so its larger wall is eaten sooner.
    let markets = [
        market("A", 1e9, vec![old]),
        market("B", 1e10, vec![wall("7", 3e6, 9.0, 1.0)]),
    ];
    let order = |column, descending| {
        let filters = Filters {
            sort: Sort { column, descending },
            ..Filters::default()
        };
        listed(&markets, &filters)
            .into_iter()
            .map(|row| row.symbol)
            .collect::<Vec<_>>()
    };
    for (column, first) in [
        (Column::Symbol, "B"),
        (Column::Price, "B"),
        (Column::Distance, "A"),
        (Column::Size, "B"),
        (Column::Strength, "B"),
        (Column::Minutes, "A"),
        (Column::Age, "A"),
    ] {
        assert_eq!(order(column, true)[0], first, "{column:?}");
        assert_eq!(order(column, false)[1], first, "{column:?} the other way");
    }
}

#[test]
fn a_header_click_starts_from_the_useful_end_and_then_flips() {
    let sort = Filters::default().sort;
    let nearest = sort.clicked(Column::Distance);
    assert!(!nearest.descending);
    assert!(nearest.clicked(Column::Distance).descending);
    assert!(nearest.clicked(Column::Size).descending);
    assert!(!sort.clicked(Column::Strength).descending, "it flips");
}

#[test]
fn a_wall_is_weighed_in_minutes_of_the_markets_trading() {
    let market = market("A", 1_440.0 * 50e3, vec![wall("100", 1e6, 5.0, 1.0)]);
    assert_eq!(market.minutes(&market.walls[0]), Some(20.0));
    let idle = MarketWalls {
        quote_volume: Some(0.0),
        ..market
    };
    assert_eq!(idle.minutes(&idle.walls[0]), None);
}

#[test]
fn held_rows_keep_their_places_and_mark_the_ones_gone() {
    let filters = Filters::default();
    let of = |markets: &[(&str, f64)]| {
        let markets: Vec<MarketWalls> = markets
            .iter()
            .map(|(symbol, strength)| market(symbol, 1e9, vec![wall("100", 1e6, *strength, 1.0)]))
            .collect();
        listed(&markets, &filters)
    };
    let before = of(&[("A", 9.0), ("B", 8.0), ("C", 7.0)]);
    let held = hold(&before, of(&[("C", 9.5), ("A", 9.0), ("D", 20.0)]));
    assert_eq!(symbols(&held), ["A", "B", "C", "D"]);
    let gone: Vec<bool> = held.iter().map(|row| row.gone).collect();
    assert_eq!(gone, [false, true, false, false]);
    assert_eq!(held[2].wall.strength, 9.5, "with the figures of now");

    let back = hold(&held, of(&[("A", 9.0), ("B", 8.0)]));
    assert!(!back[1].gone, "it came back");
}

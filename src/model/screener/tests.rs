use super::*;
use degenview_market_core::screener::ScreenerTicker;

const TODAY: i64 = 20_000;

fn ticker(symbol: &str, last: f64, open: f64, volume: f64) -> ScreenerTicker {
    ScreenerTicker {
        symbol: symbol.to_owned(),
        base: symbol.trim_end_matches("USDT").to_owned(),
        last,
        open_24h: open,
        quote_volume: volume,
        trades: 1,
    }
}

/// A ticker whose rolling-24h change is `percent`.
fn moved(symbol: &str, percent: f64) -> ScreenerTicker {
    ticker(symbol, 100.0 + percent, 100.0, 1e9)
}

fn order(tickers: &[ScreenerTicker], sort: ChangeSort) -> Vec<String> {
    arrange(
        tickers,
        Basis::Rolling24h,
        &HashMap::new(),
        TODAY,
        0.0,
        Sort::Change(sort),
    )
    .into_iter()
    .map(|row| row.ticker.symbol)
    .collect()
}

fn four() -> Vec<ScreenerTicker> {
    vec![
        moved("A", 2.0),
        moved("B", -15.0),
        moved("C", 18.0),
        moved("D", -1.0),
    ]
}

#[test]
fn moved_most_puts_both_directions_first() {
    assert_eq!(order(&four(), ChangeSort::MovedMost), ["C", "B", "A", "D"]);
}

#[test]
fn moved_least_is_its_reverse() {
    assert_eq!(order(&four(), ChangeSort::MovedLeast), ["D", "A", "B", "C"]);
}

#[test]
fn rise_first_and_fall_first_sort_by_value() {
    assert_eq!(order(&four(), ChangeSort::RiseFirst), ["C", "A", "D", "B"]);
    assert_eq!(order(&four(), ChangeSort::FallFirst), ["B", "D", "A", "C"]);
}

#[test]
fn equal_moves_order_by_symbol() {
    let tickers = [moved("BBB", 5.0), moved("AAA", -5.0)];
    assert_eq!(order(&tickers, ChangeSort::MovedMost), ["AAA", "BBB"]);
}

#[test]
fn rows_without_change_go_last_in_every_change_mode() {
    let mut tickers = four();
    tickers.insert(0, ticker("AAA", 5.0, 0.0, 1e9));
    for sort in [
        ChangeSort::MovedMost,
        ChangeSort::MovedLeast,
        ChangeSort::RiseFirst,
        ChangeSort::FallFirst,
    ] {
        assert_eq!(
            order(&tickers, sort).last().map(String::as_str),
            Some("AAA")
        );
    }
}

#[test]
fn a_reference_of_another_day_is_not_used() {
    let t = ticker("A", 110.0, 100.0, 1e9);
    let old = Reference {
        day: TODAY - 1,
        price: 100.0,
    };
    assert_eq!(change_percent(&t, Basis::UtcDay, Some(&old), TODAY), None);
    let fresh = Reference {
        day: TODAY,
        price: 100.0,
    };
    let got = change_percent(&t, Basis::UtcDay, Some(&fresh), TODAY).unwrap();
    assert!((got - 10.0).abs() < 1e-9);
    assert_eq!(change_percent(&t, Basis::UtcDay, None, TODAY), None);
}

#[test]
fn a_zero_basis_has_no_change() {
    let t = ticker("A", 5.0, 0.0, 1e9);
    assert_eq!(change_percent(&t, Basis::Rolling24h, None, TODAY), None);
    let zero = Reference {
        day: TODAY,
        price: 0.0,
    };
    assert_eq!(change_percent(&t, Basis::UtcDay, Some(&zero), TODAY), None);
}

#[test]
fn the_volume_floor_hides_thin_pairs() {
    let tickers = [
        ticker("A", 1.0, 1.0, 50_000_000.0),
        ticker("B", 1.0, 1.0, 49_999_999.0),
    ];
    let rows = arrange(
        &tickers,
        Basis::Rolling24h,
        &HashMap::new(),
        TODAY,
        50e6,
        Sort::default(),
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].ticker.symbol, "A");
}

#[test]
fn clicking_change_cycles_four_modes_and_other_columns_flip() {
    let mut sort = Sort::default();
    let mut seen = Vec::new();
    for _ in 0..4 {
        sort = sort.clicked(Column::Change);
        seen.push(sort);
    }
    assert_eq!(
        seen,
        [
            Sort::Change(ChangeSort::MovedLeast),
            Sort::Change(ChangeSort::RiseFirst),
            Sort::Change(ChangeSort::FallFirst),
            Sort::Change(ChangeSort::MovedMost),
        ]
    );
    let volume = Sort::Other {
        column: Column::Volume,
        descending: false,
    };
    assert_eq!(
        volume.clicked(Column::Change),
        Sort::Change(ChangeSort::MovedMost)
    );
    let once = Sort::default().clicked(Column::Volume);
    assert_eq!(
        once,
        Sort::Other {
            column: Column::Volume,
            descending: true
        }
    );
    assert_eq!(
        once.clicked(Column::Volume),
        Sort::Other {
            column: Column::Volume,
            descending: false
        }
    );
    assert_eq!(
        Sort::default().clicked(Column::Ticker),
        Sort::Other {
            column: Column::Ticker,
            descending: false
        }
    );
}

#[test]
fn other_columns_sort_by_value_and_break_ties_by_symbol() {
    let tickers = [
        ticker("B", 2.0, 1.0, 5.0),
        ticker("A", 2.0, 1.0, 5.0),
        ticker("C", 1.0, 1.0, 9.0),
    ];
    let by = |column, descending| {
        arrange(
            &tickers,
            Basis::Rolling24h,
            &HashMap::new(),
            TODAY,
            0.0,
            Sort::Other { column, descending },
        )
        .into_iter()
        .map(|row| row.ticker.symbol)
        .collect::<Vec<_>>()
    };
    assert_eq!(by(Column::Volume, true), ["C", "A", "B"]);
    assert_eq!(by(Column::Price, true), ["A", "B", "C"]);
    assert_eq!(by(Column::Price, false), ["C", "A", "B"]);
    assert_eq!(by(Column::Ticker, false), ["A", "B", "C"]);
}

#[test]
fn keep_order_follows_the_previous_list() {
    let rows = |symbols: &[&str]| {
        symbols
            .iter()
            .map(|s| Row {
                ticker: moved(s, 1.0),
                change_percent: Some(1.0),
            })
            .collect::<Vec<_>>()
    };
    let previous = ["B".to_owned(), "A".to_owned(), "Z".to_owned()];
    let kept: Vec<_> = keep_order(&previous, rows(&["A", "B", "C"]))
        .into_iter()
        .map(|row| row.ticker.symbol)
        .collect();
    assert_eq!(kept, ["B", "A", "C"]);
}

#[test]
fn volume_threshold_parses_suffixes_and_rejects_junk() {
    assert_eq!(parse_volume("50M"), Some(5e7));
    assert_eq!(parse_volume("1.5k"), Some(1500.0));
    assert_eq!(parse_volume("$2B"), Some(2e9));
    assert_eq!(parse_volume(" 1.5M "), Some(1.5e6));
    assert_eq!(parse_volume(""), Some(0.0));
    assert_eq!(parse_volume("0"), Some(0.0));
    for junk in ["abc", "-5", "5X", "M", "$", "inf", "NaN"] {
        assert_eq!(parse_volume(junk), None, "{junk}");
    }
}

#[test]
fn from_daily_change_maps_both_choices() {
    use crate::model::watchlist::daily_change::DailyChange;
    assert_eq!(
        Basis::from_daily_change(DailyChange::Rolling24h),
        Basis::Rolling24h
    );
    assert_eq!(
        Basis::from_daily_change(DailyChange::PreviousClose),
        Basis::UtcDay
    );
}

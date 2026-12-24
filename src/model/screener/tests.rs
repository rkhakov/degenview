use super::*;
use degenview_market_core::Kline;
use degenview_market_core::screener::{DayCandle, ScreenerDay, ScreenerTicker};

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

fn day(day: i64, reference: f64, quote_volume: f64, trades: u64) -> DayStats {
    DayStats {
        day,
        reference: Some(reference),
        open: reference,
        quote_volume,
        trades,
    }
}

#[test]
fn todays_open_stands_in_until_the_reference_is_read() {
    let t = ticker("A", 110.0, 100.0, 1e9);
    let tally = DayStats {
        reference: None,
        open: 100.0,
        ..day(TODAY, 0.0, 5e6, 10)
    };
    let row = Row::new(&t, Basis::UtcDay, Some(&tally), TODAY);
    assert!((row.change_percent.unwrap() - 10.0).abs() < 1e-9);
    let read = DayStats {
        reference: Some(110.0),
        ..tally
    };
    let row = Row::new(&t, Basis::UtcDay, Some(&read), TODAY);
    assert_eq!(row.change_percent, Some(0.0));
}

#[test]
fn a_recorded_day_keeps_its_reference_and_its_most_trades() {
    let mut days = HashMap::new();
    let tally = |trades: u64, volume: f64| DayStats {
        reference: None,
        open: 99.0,
        ..day(TODAY, 0.0, volume, trades)
    };
    record(&mut days, "A".into(), tally(10, 1e6));
    record(&mut days, "A".into(), day(TODAY, 100.0, 0.5e6, 5));
    assert_eq!(
        days["A"],
        DayStats {
            reference: Some(100.0),
            ..tally(10, 1e6)
        },
        "an older read gives its reference, not its figures"
    );
    record(&mut days, "A".into(), tally(20, 2e6));
    assert_eq!(days["A"].reference, Some(100.0), "kept");
    assert_eq!((days["A"].quote_volume, days["A"].trades), (2e6, 20));

    record(&mut days, "A".into(), day(TODAY - 1, 90.0, 9e6, 900));
    assert_eq!(days["A"].day, TODAY, "an older day is not taken");
    let tomorrow = DayStats {
        day: TODAY + 1,
        ..tally(1, 1.0)
    };
    record(&mut days, "A".into(), tomorrow);
    assert_eq!((days["A"].day, days["A"].reference), (TODAY + 1, None));
}

#[test]
fn a_tallied_day_is_dated_by_its_open() {
    const DAY_MS: i64 = 86_400_000;
    let stats = tallied(&ScreenerDay {
        symbol: "BTCUSDT".into(),
        open_time: TODAY * DAY_MS,
        open: 44_000.0,
        quote_volume: 1e9,
        trades: 7,
    });
    assert_eq!(
        stats,
        DayStats {
            day: TODAY,
            reference: None,
            open: 44_000.0,
            quote_volume: 1e9,
            trades: 7,
        }
    );
}

#[test]
fn a_day_of_another_date_is_not_used() {
    let t = ticker("A", 110.0, 100.0, 1e9);
    let old = day(TODAY - 1, 100.0, 5e6, 10);
    let row = Row::new(&t, Basis::UtcDay, Some(&old), TODAY);
    assert_eq!(
        (row.change_percent, row.quote_volume, row.trades),
        (None, None, None)
    );
    let fresh = day(TODAY, 100.0, 5e6, 10);
    let row = Row::new(&t, Basis::UtcDay, Some(&fresh), TODAY);
    assert!((row.change_percent.unwrap() - 10.0).abs() < 1e-9);
    let row = Row::new(&t, Basis::UtcDay, None, TODAY);
    assert_eq!(row.change_percent, None);
}

#[test]
fn volume_and_trades_follow_the_basis() {
    let t = ticker("A", 110.0, 100.0, 1e9);
    let today = day(TODAY, 100.0, 5e6, 10);
    let rolling = Row::new(&t, Basis::Rolling24h, Some(&today), TODAY);
    assert_eq!((rolling.quote_volume, rolling.trades), (Some(1e9), Some(1)));
    let utc = Row::new(&t, Basis::UtcDay, Some(&today), TODAY);
    assert_eq!((utc.quote_volume, utc.trades), (Some(5e6), Some(10)));
}

#[test]
fn a_zero_basis_has_no_change() {
    let t = ticker("A", 5.0, 0.0, 1e9);
    assert_eq!(
        Row::new(&t, Basis::Rolling24h, None, TODAY).change_percent,
        None
    );
    let zero = day(TODAY, 0.0, 1.0, 1);
    assert_eq!(
        Row::new(&t, Basis::UtcDay, Some(&zero), TODAY).change_percent,
        None
    );
}

#[test]
fn the_utc_day_floor_is_of_the_days_volume() {
    let tickers = [
        ticker("A", 1.0, 1.0, 90e6),
        ticker("B", 1.0, 1.0, 90e6),
        ticker("C", 1.0, 1.0, 90e6),
        ticker("D", 1.0, 1.0, 40e6),
    ];
    let days = HashMap::from([
        ("A".to_owned(), day(TODAY, 1.0, 60e6, 1)),
        ("B".to_owned(), day(TODAY, 1.0, 30e6, 1)),
    ]);
    let symbols: Vec<String> = arrange(
        &tickers,
        Basis::UtcDay,
        &days,
        TODAY,
        50e6,
        Sort::Other {
            column: Column::Volume,
            descending: true,
        },
    )
    .into_iter()
    .map(|row| row.ticker.symbol)
    .collect();
    // B traded too little today; C is not read yet and stays, after every known volume; D's
    // 24 hours, never less than its day, are already under the floor.
    assert_eq!(symbols, ["A", "C"]);
}

#[test]
fn day_stats_read_todays_candle() {
    const DAY_MS: i64 = 86_400_000;
    let candle = |index: i64, open: f64, close: f64, quote_volume: f64, trades: u64| DayCandle {
        kline: Kline {
            open_time: index * DAY_MS,
            close_time: (index + 1) * DAY_MS - 1,
            open,
            high: open.max(close),
            low: open.min(close),
            close,
            volume: 0.0,
        },
        quote_volume,
        trades,
    };
    let now = TODAY * DAY_MS + 3_600_000;
    let stats = day_stats(
        &[
            candle(TODAY - 1, 90.0, 100.0, 9e6, 900),
            candle(TODAY, 100.0, 104.0, 2e6, 150),
        ],
        now,
    );
    assert_eq!(
        stats,
        Some(DayStats {
            day: TODAY,
            reference: Some(100.0),
            open: 100.0,
            quote_volume: 2e6,
            trades: 150,
        })
    );
    let listed = day_stats(&[candle(TODAY, 50.0, 55.0, 1e6, 10)], now).unwrap();
    assert_eq!(listed.reference, Some(50.0));
    assert_eq!(
        day_stats(&[candle(TODAY - 1, 90.0, 100.0, 9e6, 900)], now),
        None
    );
}

#[test]
fn a_move_stands_out_from_the_threshold_either_way() {
    assert!(stands_out(5.0, 5.0));
    assert!(stands_out(-7.2, 5.0));
    assert!(!stands_out(4.99, 5.0));
    assert!(!stands_out(-4.99, 5.0));
    assert!(stands_out(0.01, 0.0));
    assert!(!stands_out(0.0, 0.0));
}

#[test]
fn highlight_threshold_parses_percentages_and_rejects_junk() {
    assert_eq!(parse_threshold("5"), Some(5.0));
    assert_eq!(parse_threshold(" 2.5 % "), Some(2.5));
    assert_eq!(parse_threshold(""), Some(0.0));
    assert_eq!(parse_threshold("%"), Some(0.0));
    for junk in ["-5", "+5", "abc", "inf", "NaN", "5x"] {
        assert_eq!(parse_threshold(junk), None, "{junk}");
    }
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
            .map(|s| Row::new(&moved(s, 1.0), Basis::Rolling24h, None, TODAY))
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
fn a_saved_volume_is_written_the_way_it_is_typed() {
    for text in ["0", "750", "1.5K", "50M", "999.5M", "1.5B", "2000B"] {
        let volume = parse_volume(text).expect("a volume");
        assert_eq!(volume_text(volume), text);
    }
    let odd = 1_234_567.0;
    assert_eq!(parse_volume(&volume_text(odd)), Some(odd));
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

//! The walls of a market on the drawn chart: where their lines and sizes are, and that they never
//! reach the price scale or differ in a picture.

use super::canvas_tests::{Drawn, HOUR, Harness, gather};
use super::snapshot_tests::{dumped, settled, snapshot_shapes};
use super::walls::ChartWalls;
use super::*;
use crate::model::ChartCanvas;
use crate::model::walls::MarketWalls;
use crate::service::walls::Snapshot;
use degenview_market_core::depth::{Price, Side};
use degenview_market_core::walls::{Since, Wall};

/// The harness draws 300 bars of an hour from the epoch, the last closing near 250.
const NOW: i64 = 300 * HOUR;

fn wall(side: Side, price: &str, notional: f64, bars_ago: i64) -> Wall {
    Wall {
        side,
        price: Price::parse(price).expect("a price"),
        notional,
        strength: 6.0,
        distance: 1.0,
        since: Since::Seen(NOW - bars_ago * HOUR),
    }
}

fn book(walls: Vec<Wall>) -> Snapshot {
    Snapshot {
        markets: vec![MarketWalls {
            symbol: "BTCUSDT".to_owned(),
            base: "BTC".to_owned(),
            quote_volume: Some(1_440.0 * 1e6),
            settled: true,
            walls,
        }],
        ..Snapshot::default()
    }
}

fn chart(walls: Vec<Wall>) -> Harness {
    let mut canvas = ChartCanvas::default();
    canvas.walls.visible = true;
    let mut harness = Harness::new(canvas);
    let book = book(walls);
    harness.card.set_walls(Some((&book, "BTCUSDT")), NOW);
    harness
}

fn drawn(harness: &mut Harness) -> (Drawn, Rect) {
    let (shapes, rect) = settled(harness);
    (gather(&shapes), rect)
}

/// The lines of walls, highest first, those beyond the plot too: nothing else on the chart is two
/// points thick.
fn lines(drawn: &Drawn) -> Vec<[Pos2; 2]> {
    let mut lines: Vec<[Pos2; 2]> = drawn
        .segments
        .iter()
        .filter(|(_, stroke)| stroke.width == 2.0)
        .map(|(ends, _)| *ends)
        .collect();
    lines.sort_by(|a, b| a[0].y.total_cmp(&b[0].y));
    lines
}

fn at(drawn: &Drawn, text: &str) -> Option<Pos2> {
    let mut texts = drawn.texts.iter();
    texts
        .find(|(_, said, _)| said == text)
        .map(|(at, _, _)| *at)
}

/// The labels of the price axis.
fn prices(drawn: &Drawn) -> Vec<&str> {
    let texts = drawn.texts.iter().map(|(_, text, _)| text.as_str());
    texts.filter(|text| text.parse::<f64>().is_ok()).collect()
}

#[test]
fn a_wall_is_a_line_from_when_it_was_seen_to_its_size_at_the_edge() {
    let mut harness = chart(vec![
        wall(Side::Ask, "262", 2e6, 40),
        wall(Side::Bid, "245", 1.5e6, 0),
    ]);
    let (drawn, rect) = drawn(&mut harness);
    let [older, newer] = lines(&drawn)[..] else {
        panic!("a line each: {:?}", lines(&drawn));
    };
    assert!(older[0].x < newer[0].x, "{older:?} {newer:?}");
    assert!(
        newer[1].x - newer[0].x > 30.0,
        "one of this bar is seen too: {newer:?}"
    );
    for (line, size) in [(older, "$2.00M"), (newer, "$1.50M")] {
        let size = at(&drawn, size).expect("its size");
        assert!((size.y - line[0].y).abs() < 1.0, "{size:?} {line:?}");
        assert!(line[1].x < size.x && size.x < rect.right());
    }
}

#[test]
fn walls_beyond_the_prices_on_show_leave_them_be_and_the_nearest_is_named() {
    let (plain, _) = drawn(&mut chart(Vec::new()));
    let mut harness = chart(vec![
        wall(Side::Ask, "900", 9e6, 1),
        wall(Side::Ask, "800", 2e6, 1),
        wall(Side::Bid, "20.5", 3e6, 1),
    ]);
    let (drawn, rect) = drawn(&mut harness);
    assert_eq!(prices(&drawn), prices(&plain));
    let above = at(&drawn, "↑ 800 · $2.00M").expect("the nearer one above");
    let below = at(&drawn, "↓ 20.5 · $3.00M").expect("the one below");
    assert!(above.y < rect.center().y && below.y > rect.center().y);
    assert_eq!(at(&drawn, "↑ 900 · $9.00M"), None);
}

#[test]
fn the_name_of_a_wall_beyond_the_edge_keeps_off_the_lines() {
    let named = "↑ 900 · $9.00M";
    let beyond = wall(Side::Ask, "900", 9e6, 1);
    let two = [
        wall(Side::Ask, "262", 2e6, 5),
        wall(Side::Bid, "245", 2e6, 5),
    ];
    let (before, _) = drawn(&mut chart([&[beyond], &two[..]].concat()));
    let edge = at(&before, named).expect("its name").y;
    let [_, high, low] = lines(&before)[..] else {
        panic!("a line each");
    };
    let a_point = (262.0 - 245.0) / (low[0].y - high[0].y);
    let at_the_name = format!("{:.2}", 262.0 + (high[0].y - edge) * a_point);
    let (after, _) = drawn(&mut chart(vec![
        beyond,
        wall(Side::Ask, &at_the_name, 1e6, 5),
    ]));
    let line = lines(&after)[1][0].y;
    assert!((line - edge).abs() < 2.0, "the line is where the name was");
    let name = at(&after, named).expect("its name").y;
    assert!(name - line > 8.0, "the name {name} is on the line {line}");
    assert!(
        at(&after, "$1.00M").is_some(),
        "the line keeps its own size"
    );
}

#[test]
fn of_two_sizes_that_would_overlap_the_larger_is_written_and_no_line_goes_through_it() {
    let mut harness = chart(vec![
        wall(Side::Bid, "245", 1.5e6, 5),
        wall(Side::Bid, "245.2", 4e6, 5),
    ]);
    let (drawn, _) = drawn(&mut harness);
    assert_eq!(at(&drawn, "$1.50M"), None);
    let size = at(&drawn, "$4.00M").expect("the larger");
    let [one, other] = lines(&drawn)[..] else {
        panic!("a line each: {:?}", lines(&drawn));
    };
    assert!(
        one[1].x < size.x && other[1].x < size.x,
        "{one:?} {other:?}"
    );
    // The newest bars are behind it where the margin past them is narrow.
    let mut plates = drawn.rects.iter().filter(|(rect, _)| rect.width() < 200.0);
    assert!(!plates.any(|(plate, _)| plate.contains(size)));
}

#[test]
fn a_size_leaves_the_arrow_of_an_alert_at_its_price_free() {
    let mut harness = chart(vec![
        wall(Side::Ask, "262", 2e6, 5),
        wall(Side::Bid, "245", 1.5e6, 5),
    ]);
    let (alone, rect) = drawn(&mut harness);
    harness.card.alert_lines = vec![crate::model::alert::line::AlertLine {
        id: 1,
        price: 245.0,
        paused: false,
        way: crate::model::alert::Way::Down,
        percent: false,
        editable: true,
    }];
    let (beside, _) = drawn(&mut harness);
    assert_eq!(at(&alone, "$2.00M"), at(&beside, "$2.00M"), "another price");
    let moved = at(&alone, "$1.50M").expect("a size").x - at(&beside, "$1.50M").expect("a size").x;
    assert!(moved > 0.0 && moved < rect.width() / 4.0, "{moved}");
}

#[test]
fn sizes_can_be_left_out_and_a_side_has_its_own_colour() {
    let mut harness = chart(vec![wall(Side::Bid, "245", 1.5e6, 5)]);
    let walls = &mut harness.card.appearance_mut().canvas.walls;
    walls.sizes = false;
    walls.bid = Some([1, 2, 3, 255]);
    let (drawn, _) = drawn(&mut harness);
    assert_eq!(at(&drawn, "$1.50M"), None);
    let mut strokes = drawn.segments.iter().map(|(_, stroke)| *stroke);
    let own = Stroke::new(2.0, Color32::from_rgb(1, 2, 3));
    assert!(strokes.any(|stroke| stroke == own));
}

#[test]
fn a_size_tells_the_rest_under_the_pointer() {
    let mut harness = chart(vec![wall(Side::Bid, "245", 5e6, 5)]);
    let (still, _) = drawn(&mut harness);
    harness.pointer = at(&still, "$5.00M");
    let mut said = Vec::new();
    for _ in 0..8 {
        harness.clock += 0.3;
        said = gather(&harness.frame().0).texts;
    }
    let told = |text: &str| said.iter().any(|(_, said, _)| said.contains(text));
    for text in ["245", "-1.00%", "$5.00M", "×6.0", "5m"] {
        assert!(told(&format!(" {text}")), "{text}: {said:?}");
    }
}

#[test]
fn a_picture_of_the_chart_has_its_walls() {
    let mut harness = chart(vec![
        wall(Side::Ask, "262", 2e6, 40),
        wall(Side::Bid, "20.5", 3e6, 1),
    ]);
    let (live, rect) = settled(&mut harness);
    let picture = dumped(&snapshot_shapes(&harness, rect, false));
    for size in ["$2.00M", "$3.00M"] {
        let of = |dump: &[String]| -> Vec<String> {
            let mut lines = dump.iter().filter(|line| line.contains(size));
            lines.by_ref().cloned().collect()
        };
        assert_eq!(of(&picture), of(&dumped(&live)), "{size}");
        assert_eq!(of(&picture).len(), 1, "{size}");
    }
}

#[test]
fn a_wall_on_show_stays_until_it_is_well_under_the_limits() {
    let mut card = ChartCard::default();
    let mut shown = |symbol: &str, notional| {
        let mut book = book(vec![wall(Side::Bid, "245", notional, 5)]);
        book.markets[0].symbol = symbol.to_owned();
        card.set_walls(Some((&book, symbol)), NOW);
        match card.walls() {
            ChartWalls::Read { walls, .. } => walls.len(),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(shown("BTCUSDT", 80e3), 0);
    assert_eq!(shown("BTCUSDT", 100e3), 1);
    assert_eq!(shown("BTCUSDT", 80e3), 1);
    assert_eq!(shown("ETHUSDT", 80e3), 0, "another market's order");
}

#[test]
fn a_chart_says_while_its_book_is_not_read_and_a_picture_of_it_does_not() {
    let mut harness = chart(Vec::new());
    let mut said = |book: Option<&Snapshot>| {
        let book = book.map(|book| (book, "BTCUSDT"));
        harness.card.set_walls(book, NOW);
        let (live, rect) = settled(&mut harness);
        let picture = dumped(&snapshot_shapes(&harness, rect, false));
        let read = ["Reading order books…", "Rate limited by the provider"];
        read.map(|text| {
            assert!(!picture.iter().any(|line| line.contains(text)));
            at(&gather(&live), text).is_some()
        })
    };
    let mut unread = book(vec![wall(Side::Bid, "245", 1e6, 5)]);
    unread.markets[0].settled = false;
    assert_eq!(said(Some(&unread)), [true, false]);
    unread.error = Some(ProviderError::new(
        DataSource::Binance,
        degenview_market::error::ErrorKind::RateLimited,
    ));
    assert_eq!(said(Some(&unread)), [false, true]);
    assert_eq!(said(Some(&book(Vec::new()))), [false, false]);
    assert_eq!(said(None), [false, false]);
}

/// The lines, the sizes and what is said under the pointer, in both themes. Run by hand with
/// `DEGENVIEW_GALLERY_DIR` set.
#[test]
#[ignore = "writes pictures"]
fn gallery_of_walls() {
    use crate::ui::render_tests::{Screen, gallery_dir};
    use crate::ui::theme::{AppTheme, RestoreDefaultTheme, apply, background};
    if gallery_dir().is_none() {
        return;
    }
    let _restore = RestoreDefaultTheme;
    let strong = |wall: Wall, strength| Wall { strength, ..wall };
    for (theme, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        let mut harness = chart(vec![
            strong(wall(Side::Ask, "900", 6.3e6, 9), 8.0),
            strong(wall(Side::Ask, "274", 1.2e6, 60), 3.0),
            strong(wall(Side::Ask, "262", 5.4e6, 40), 12.0),
            strong(wall(Side::Bid, "245", 2.5e6, 0), 4.0),
            strong(wall(Side::Bid, "231", 940e3, 17), 6.0),
            strong(wall(Side::Bid, "20.5", 3e6, 30), 5.0),
        ]);
        let mut screen = Screen::new(eframe::egui::vec2(900.0, 560.0));
        apply(&screen.ctx, app_theme);
        let mut draw = |events: Vec<egui::Event>| {
            let (card, candles) = (&mut harness.card, &harness.candles);
            let (indicators, source) = (&harness.indicators, harness.source);
            let output = screen.run(events, |ui| {
                let frame = egui::Frame::new().fill(background());
                frame.show(ui, |ui| {
                    let mut drawing = DrawingFrame::new(&[], crate::model::Tool::Cursor, None, 1)
                        .with_view(Timeframe::HOUR_1, false);
                    let mut replay = crate::ui::replay::overlay::ReplayChartFrame {
                        selecting: false,
                        active: false,
                        picked_ms: None,
                        picked_range: None,
                    };
                    card.body(
                        ui,
                        "BTCUSDT",
                        candles,
                        None,
                        None,
                        PriceScaleMode::Regular,
                        source,
                        indicators,
                        None,
                        1,
                        &mut drawing,
                        &mut replay,
                    );
                });
            });
            let size = Screen::rect_of(&output, "$5.40M").map(|rect| rect.center());
            (output, size)
        };
        for _ in 0..3 {
            draw(Vec::new());
        }
        let size = draw(Vec::new()).1.expect("a size");
        let mut output = draw(vec![egui::Event::PointerMoved(size)]).0;
        for _ in 0..8 {
            output = draw(Vec::new()).0;
        }
        screen.save(&format!("walls-chart-{theme}"), output);
    }
}

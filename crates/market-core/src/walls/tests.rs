use super::*;
use crate::depth::{ChainedDiffStream, DiffStream};

const NOW: i64 = 1_000_000;
const ASKED: usize = 500;

fn price(text: &str) -> Price {
    Price::parse(text).expect("a price")
}

fn at(cents: i64) -> Price {
    price("0.01").times(cents)
}

/// Thirty orders of $1,000 a side around 100, a cent apart: the usual order is $1,000.
fn even() -> Levels {
    let order = |cents: i64| (at(cents), 1_000.0 / at(cents).as_f64());
    Levels {
        bids: (1..=30).map(|step| order(10_000 - step)).collect(),
        asks: (1..=30).map(|step| order(10_000 + step)).collect(),
    }
}

fn with_bid(mut levels: Levels, cents: i64, size: f64) -> Levels {
    levels.bids.push((at(cents), size));
    levels.bids.sort_by_key(|level| std::cmp::Reverse(level.0));
    levels
}

fn snapshot(id: u64, levels: Levels) -> Snapshot {
    Snapshot { id, levels }
}

fn bid(first: u64, last: u64, cents: i64, size: f64) -> Delta {
    Delta {
        previous: None,
        first,
        last,
        levels: Levels {
            bids: vec![(at(cents), size)],
            asks: Vec::new(),
        },
    }
}

fn spot() -> WallBook {
    WallBook::new(Box::new(DiffStream::default()))
}

fn read(levels: Levels) -> WallBook {
    let mut book = spot();
    book.read(snapshot(10, levels), ASKED, NOW);
    book
}

fn wall(book: &WallBook, cents: i64) -> Option<Wall> {
    book.walls()
        .into_iter()
        .find(|wall| wall.price == at(cents))
}

#[test]
fn a_wall_is_measured_against_the_usual_large_order_of_its_side() {
    let book = read(with_bid(even(), 9_800, 100.0));
    let walls = book.walls();
    let first = walls[0];
    assert_eq!((first.side, first.price), (Side::Bid, at(9_800)));
    assert!((first.notional - 9_800.0).abs() < 1e-6);
    assert!((first.strength - 9.8).abs() < 1e-6, "{}", first.strength);
    assert!((first.distance - 2.0).abs() < 1e-6, "{}", first.distance);
    let ask = walls
        .iter()
        .find(|wall| wall.side == Side::Ask)
        .expect("the other side is listed too");
    assert!((ask.strength - 1.0).abs() < 1e-6, "none stands out there");
}

#[test]
fn an_order_far_from_the_price_is_neither_listed_nor_usual() {
    let book = read(with_bid(even(), 9_400, 1_000.0));
    assert_eq!(wall(&book, 9_400), None);
    assert!((book.walls()[0].strength - 1.0).abs() < 1e-6);
}

#[test]
fn a_side_of_a_few_orders_has_no_walls() {
    let mut levels = even();
    levels.bids.truncate(9);
    let book = read(with_bid(levels.clone(), 9_800, 1e6));
    assert!(wall(&book, 9_800).is_some(), "ten orders are enough");
    let book = read(levels);
    assert!(book.walls().iter().all(|wall| wall.side == Side::Ask));
}

#[test]
fn changes_from_before_the_snapshot_are_placed_on_it_and_older_ones_dropped() {
    let mut book = spot();
    book.change(bid(7, 9, 9_800, 5.0), NOW);
    book.change(bid(10, 12, 9_800, 100.0), NOW + 1_000);
    assert!(book.needs_snapshot());
    assert!(book.walls().is_empty(), "nothing is known yet");

    book.read(snapshot(10, even()), ASKED, NOW + 2_000);
    assert!(!book.needs_snapshot());
    let wall = wall(&book, 9_800).expect("placed by the later change");
    assert!((wall.notional - 9_800.0).abs() < 1e-6);
    assert_eq!(wall.since, Since::Placed(NOW + 1_000));
}

#[test]
fn a_snapshot_older_than_every_change_is_asked_for_again() {
    let mut book = spot();
    book.change(bid(15, 16, 9_800, 100.0), NOW);
    book.read(snapshot(10, even()), ASKED, NOW);
    assert!(book.needs_snapshot());
    book.read(snapshot(15, even()), ASKED, NOW);
    assert!(!book.needs_snapshot());
    assert!(wall(&book, 9_800).is_some());
}

#[test]
fn a_chained_stream_is_followed_by_its_own_rule() {
    let mut book = WallBook::new(Box::new(ChainedDiffStream::default()));
    let chained = |previous, first, last| Delta {
        previous: Some(previous),
        ..bid(first, last, 9_800, 100.0)
    };
    book.read(snapshot(10, even()), ASKED, NOW);
    book.change(chained(3, 8, 20), NOW);
    book.change(chained(20, 35, 40), NOW);
    assert!(!book.needs_snapshot());
    book.change(chained(41, 45, 50), NOW);
    assert!(book.needs_snapshot(), "a change was missed");
    assert!(book.walls().is_empty());
}

#[test]
fn an_order_already_there_is_at_least_as_old_as_when_it_was_seen() {
    let mut book = read(with_bid(even(), 9_800, 100.0));
    assert_eq!(
        wall(&book, 9_800).map(|wall| wall.since),
        Some(Since::Seen(NOW))
    );
    book.change(bid(11, 11, 9_900, 100.0), NOW + 5);
    assert_eq!(
        wall(&book, 9_900).map(|wall| wall.since),
        Some(Since::Placed(NOW + 5)),
        "no order was at this price"
    );

    let mut levels = even();
    levels.bids.truncate(20);
    let mut book = spot();
    book.read(snapshot(10, levels), 20, NOW);
    book.change(bid(11, 11, 9_975, 100.0), NOW + 5);
    assert_eq!(
        wall(&book, 9_975).map(|wall| wall.since),
        Some(Since::Seen(NOW + 5)),
        "the snapshot did not say what was past its last order"
    );
}

#[test]
fn an_eaten_wall_keeps_its_time_and_one_that_doubles_is_new() {
    let mut book = read(with_bid(even(), 9_800, 100.0));
    book.change(bid(11, 11, 9_800, 30.0), NOW + 1);
    assert_eq!(
        wall(&book, 9_800).map(|wall| wall.since),
        Some(Since::Seen(NOW))
    );
    book.change(bid(12, 12, 9_800, 60.0), NOW + 2);
    book.change(bid(13, 13, 9_800, 121.0), NOW + 3);
    assert_eq!(
        wall(&book, 9_800).map(|wall| wall.since),
        Some(Since::Placed(NOW + 3))
    );
    book.change(bid(14, 14, 9_800, 0.0), NOW + 4);
    assert_eq!(wall(&book, 9_800), None, "taken away");
}

#[test]
fn walls_keep_their_time_across_a_lost_connection() {
    let mut book = read(with_bid(even(), 9_800, 100.0));
    book.disconnect();
    assert!(book.walls().is_empty(), "what stands now is unknown");
    book.read(
        snapshot(90, with_bid(even(), 9_800, 95.0)),
        ASKED,
        NOW + 60_000,
    );
    assert_eq!(
        wall(&book, 9_800).map(|wall| wall.since),
        Some(Since::Seen(NOW))
    );
}

#[test]
fn a_book_read_only_near_the_price_settles_with_time() {
    let whole = read(even());
    assert!(whole.is_settled(NOW), "every order there is was read");

    let mut book = spot();
    assert!(!book.is_settled(NOW));
    book.read(snapshot(10, even()), 30, NOW);
    let reach = book.reach().expect("read");
    assert!((reach - 0.3).abs() < 1e-6, "{reach}");
    assert!(!book.is_settled(NOW + 59_000));
    assert!(book.is_settled(NOW + 60_000));
}

#[test]
fn a_deeper_reading_keeps_what_was_learnt_past_it() {
    let mut book = spot();
    book.read(snapshot(10, even()), 30, NOW);
    book.change(bid(11, 11, 9_700, 100.0), NOW + 5);
    book.read(
        snapshot(11, with_bid(even(), 9_800, 50.0)),
        31,
        NOW + 30_000,
    );
    assert_eq!(
        wall(&book, 9_700).map(|wall| wall.since),
        Some(Since::Seen(NOW + 5))
    );
    assert!(wall(&book, 9_800).is_some());
    assert!(book.is_settled(NOW + 60_000), "it settles from its first");
}

#[test]
fn orders_far_beyond_the_span_are_let_go() {
    let mut book = read(with_bid(with_bid(even(), 9_400, 1.0), 8_900, 1.0));
    book.trim();
    assert!(book.bids.contains_key(&at(9_400)), "a move away");
    assert!(!book.bids.contains_key(&at(8_900)));
    book.change(bid(11, 11, 8_900, 2.0), NOW + 5);
    assert!(
        matches!(book.bids[&at(8_900)].since, Since::Seen(_)),
        "it may have stood there since before it was let go"
    );
}

use super::*;
use degenview_market::ports::http;
use degenview_market::venue::socket::{Keepalive, Session};
use degenview_market_core::DataSource;
use degenview_market_core::depth::{DiffStream, Levels, Price, Side, Snapshot as Book};
use degenview_market_core::walls::Since;

const NOW: i64 = 1_000_000_000;

static READINGS: [Reading; 3] = [reading(10), reading(20), reading(100)];

const fn reading(levels: usize) -> Reading {
    Reading {
        levels,
        weight: 1,
        rest: Duration::from_millis(1),
    }
}

/// An exchange with a few markets, whose messages are "SYMBOL first last price size".
pub(crate) struct Fake {
    volumes: Vec<(&'static str, f64)>,
    failing: Mutex<HashMap<&'static str, ErrorKind>>,
    asked: Mutex<Vec<(String, usize)>>,
    port: u16,
}

impl Fake {
    pub(crate) fn new(volumes: &[(&'static str, f64)]) -> Self {
        Self {
            volumes: volumes.to_vec(),
            failing: Mutex::default(),
            asked: Mutex::default(),
            port: 9,
        }
    }

    fn fail(&self, symbol: &'static str, kind: ErrorKind) {
        lock(&self.failing).insert(symbol, kind);
    }

    /// The books asked for since the last time.
    fn asked(&self) -> Vec<(String, usize)> {
        std::mem::take(&mut lock(&self.asked))
    }
}

/// Sixty orders of $1,000 a side, a tenth of a percent apart, and one of $20,000 at 99.95.
fn book() -> Levels {
    let order = |tenths: i64| {
        let price = Price::parse("0.1").expect("a price").times(tenths);
        (price, 1_000.0 / price.as_f64())
    };
    let mut bids: Vec<_> = (1..=60).map(|step| order(1_000 - step)).collect();
    bids.insert(
        0,
        (Price::parse("99.95").expect("a price"), 20_000.0 / 99.95),
    );
    Levels {
        bids,
        asks: (1..=60).map(|step| order(1_000 + step)).collect(),
    }
}

impl WallSource for Fake {
    fn tickers(&self, _: Market) -> Result<Vec<ScreenerTicker>, ProviderError> {
        if let Some(kind) = lock(&self.failing).get("tickers") {
            return Err(ProviderError::new(DataSource::Binance, kind.clone()));
        }
        let ticker = |&(symbol, quote_volume): &(&str, f64)| ScreenerTicker {
            symbol: symbol.to_owned(),
            base: symbol.to_lowercase(),
            last: 100.0,
            open_24h: 100.0,
            quote_volume,
            trades: 1,
        };
        Ok(self.volumes.iter().map(ticker).collect())
    }

    fn readings(&self, _: Market) -> &'static [Reading] {
        &READINGS
    }

    fn read_book(&self, symbol: &str, reading: Reading) -> Result<Book, ProviderError> {
        lock(&self.asked).push((symbol.to_owned(), reading.levels));
        if let Some(kind) = lock(&self.failing).get(symbol) {
            return Err(ProviderError::new(DataSource::Binance, kind.clone()));
        }
        let mut levels = book();
        levels.bids.truncate(reading.levels);
        levels.asks.truncate(reading.levels);
        Ok(Book { id: 10, levels })
    }

    fn book_sync(&self, _: Market) -> Box<dyn BookSync> {
        Box::new(DiffStream::default())
    }

    fn socket(&self, _: Market) -> Session {
        Session {
            url: format!("ws://127.0.0.1:{}", self.port),
            host: "127.0.0.1".to_owned(),
            port: self.port,
            subscribe: Vec::new(),
            max_data_silence: Duration::from_secs(60),
            keepalive: Keepalive::Frame,
        }
    }

    fn streams(&self, symbols: &[String], wanted: bool) -> Vec<String> {
        let sign = if wanted { '+' } else { '-' };
        symbols
            .iter()
            .map(|symbol| format!("{sign}{symbol}"))
            .collect()
    }

    fn parse_change(&self, _: Market, text: &str) -> Option<(String, Delta)> {
        let words: Vec<&str> = text.split(' ').collect();
        let [symbol, first, last, price, size] = words[..] else {
            return None;
        };
        let levels = Levels {
            bids: vec![(Price::parse(price)?, size.parse().ok()?)],
            asks: Vec::new(),
        };
        let delta = Delta {
            previous: None,
            first: first.parse().ok()?,
            last: last.parse().ok()?,
            levels,
        };
        Some((symbol.to_owned(), delta))
    }
}

fn walls() -> Walls {
    Walls::new(Market::Perpetual, None)
}

/// A feed that knows what trades and whose socket is up, watched by `wants` for long enough.
fn watched(fake: &Fake, wants: &[Want]) -> Walls {
    let walls = walls();
    walls.poll(fake, NOW - 5_000);
    walls.link(true, NOW - 5_000);
    for at in [NOW - 3_000, NOW - 2_000] {
        for want in wants {
            walls.ask(want.clone(), at);
        }
    }
    walls.look(fake, &Changes::default(), NOW - 2_000);
    walls
}

/// Lets the feed read until it has nothing left to read; the books it asked for.
fn read_all(walls: &Walls, fake: &Fake, now_ms: i64) -> Vec<(String, usize)> {
    while walls.read_next(fake, now_ms) != IDLE {}
    fake.asked()
}

fn asked(books: &[(&str, usize)]) -> Vec<(String, usize)> {
    books
        .iter()
        .map(|(symbol, levels)| ((*symbol).to_owned(), *levels))
        .collect()
}

fn pair(symbol: &str) -> Want {
    Want::Pair(symbol.to_owned())
}

fn snapshot(walls: &Walls, fake: &Fake, now_ms: i64) -> Snapshot {
    walls.look(fake, &Changes::default(), now_ms);
    Snapshot::clone(&lock(&walls.viewers).snapshot)
}

#[test]
fn the_busiest_books_are_read_first_and_a_charts_before_them() {
    let fake = Fake::new(&[("SMALL", 30e6), ("BIG", 900e6), ("THIN", 1e6)]);
    let walls = watched(&fake, &[Want::Scan(20e6), pair("THIN")]);
    let first_round = [("THIN", 10), ("THIN", 100), ("BIG", 10), ("SMALL", 10)];
    let then_deeper = [("BIG", 100), ("SMALL", 100)];
    assert_eq!(
        read_all(&walls, &fake, NOW),
        asked(&[&first_round[..], &then_deeper[..]].concat()),
        "ten levels reach 1 %, so the third reading is needed and the second is skipped"
    );
    let shown = snapshot(&walls, &fake, NOW);
    let known: Vec<(&str, Option<f64>, bool)> = shown
        .markets
        .iter()
        .map(|market| (market.symbol.as_str(), market.quote_volume, market.settled))
        .collect();
    assert_eq!(
        known,
        [
            ("THIN", Some(1e6), true),
            ("BIG", Some(900e6), true),
            ("SMALL", Some(30e6), true)
        ]
    );
    let wall = shown.markets[1].walls[0];
    assert_eq!((wall.side, wall.price.as_f64()), (Side::Bid, 99.95));
    assert!((wall.strength - 20.0).abs() < 0.5, "{}", wall.strength);
}

#[test]
fn a_floor_being_typed_opens_no_books() {
    let fake = Fake::new(&[("BIG", 900e6), ("SMALL", 30e6)]);
    let walls = walls();
    walls.poll(&fake, NOW);
    let followed = |now_ms| {
        let shown = snapshot(&walls, &fake, now_ms);
        shown
            .markets
            .into_iter()
            .map(|m| m.symbol)
            .collect::<Vec<_>>()
    };
    for (floor, at) in [(5.0, 0), (5.0, 300), (50.0, 400), (50.0, 900)] {
        walls.ask(Want::Scan(floor), NOW + at);
        assert_eq!(followed(NOW + at), Vec::<String>::new());
    }
    for at in [1_000, 1_500, 2_000] {
        walls.ask(Want::Scan(50e6), NOW + at);
    }
    assert_eq!(followed(NOW + 2_000), ["BIG"]);
}

#[test]
fn books_are_kept_for_a_while_after_their_viewer_left() {
    let fake = Fake::new(&[("BIG", 900e6)]);
    let walls = watched(&fake, &[Want::Scan(20e6), pair("CHART")]);
    let kept = NOW - 2_000 + KEPT_FOR.as_millis() as i64;
    assert_eq!(snapshot(&walls, &fake, kept).markets.len(), 2);
    assert_eq!(snapshot(&walls, &fake, kept + 1).markets.len(), 0);
}

#[test]
fn nobody_is_woken_for_books_kept_after_the_viewer_left() {
    let fake = Fake::new(&[("BIG", 900e6)]);
    let walls = watched(&fake, &[Want::Scan(20e6)]);
    let changes = Changes::default();
    assert!(walls.look(&fake, &changes, NOW));
    assert!(!walls.look(&fake, &changes, NOW + 5_000));
}

#[test]
fn a_book_is_read_once_its_changes_have_had_time_to_start() {
    let fake = Fake::new(&[]);
    let walls = walls();
    walls.ask(pair("A"), NOW);
    walls.look(&fake, &Changes::default(), NOW);
    assert_eq!(read_all(&walls, &fake, NOW + 60_000), [], "no socket yet");
    walls.link(true, NOW + 60_000);
    assert_eq!(read_all(&walls, &fake, NOW + 61_000), []);
    assert_eq!(read_all(&walls, &fake, NOW + 62_000).len(), 2);
}

#[test]
fn a_reconnected_feed_reads_its_books_again_and_remembers_since_when_a_wall_stood() {
    let fake = Fake::new(&[]);
    let walls = watched(&fake, &[pair("A")]);
    read_all(&walls, &fake, NOW);
    walls.link(false, NOW + 1_000);
    assert_eq!(snapshot(&walls, &fake, NOW + 1_000).markets[0].walls, []);
    walls.link(true, NOW + 5_000);
    assert_eq!(read_all(&walls, &fake, NOW + 8_000), asked(&[("A", 100)]));
    let shown = snapshot(&walls, &fake, NOW + 8_000);
    assert_eq!(shown.markets[0].walls[0].since, Since::Seen(NOW));
}

#[test]
fn a_pair_the_exchange_refuses_does_not_hold_up_the_others() {
    let fake = Fake::new(&[]);
    fake.fail("GONE", ErrorKind::UnknownSymbol);
    let walls = watched(&fake, &[pair("GONE"), pair("A")]);
    let expected = asked(&[("GONE", 10), ("A", 10), ("A", 100)]);
    assert_eq!(read_all(&walls, &fake, NOW), expected);
    assert_eq!(read_all(&walls, &fake, NOW + 60_000), [], "nor asked again");
    assert_eq!(snapshot(&walls, &fake, NOW).error, None);
}

#[test]
fn a_ban_stops_every_reading_and_outlives_the_feed() {
    let fake = Fake::new(&[]);
    fake.fail("A", ErrorKind::RateLimited);
    let walls = watched(&fake, &[pair("A"), pair("B")]);
    assert_eq!(walls.read_next(&fake, NOW), Duration::from_secs(120));
    assert_eq!(
        walls.read_next(&fake, NOW + 20_000),
        Duration::from_secs(100)
    );
    assert_eq!(fake.asked(), asked(&[("A", 10)]));
    let shown = snapshot(&walls, &fake, NOW);
    assert_eq!(shown.error.map(|e| e.kind), Some(ErrorKind::RateLimited));

    let next = Walls::new(Market::Perpetual, Some(&walls));
    assert_eq!(next.read_next(&fake, NOW + 30_000), Duration::from_secs(90));
    assert_eq!(fake.asked(), []);
}

#[test]
fn a_list_that_fails_is_told_and_asked_for_again() {
    let fake = Fake::new(&[("BIG", 900e6)]);
    let offline = ErrorKind::Transport(http::Error::Network("offline".to_owned()));
    fake.fail("tickers", offline.clone());
    let walls = watched(&fake, &[Want::Scan(20e6)]);
    assert_eq!(walls.poll(&fake, NOW), Duration::from_secs(25));
    let shown = snapshot(&walls, &fake, NOW);
    assert_eq!(shown.scanned, None);
    assert_eq!(shown.error.map(|error| error.kind), Some(offline));

    lock(&fake.failing).clear();
    assert_eq!(walls.poll(&fake, NOW + 30_000), POLL_EVERY);
    let shown = snapshot(&walls, &fake, NOW + 30_000);
    assert_eq!(shown.scanned, Some(20e6));
    assert_eq!(shown.error, None);
}

#[test]
fn the_feed_follows_the_walls_of_what_is_watched_over_one_socket() {
    use crate::service::net::proxy::{AppliedProxy, ProxyConfig, ProxyMode};
    use crate::service::notify::Notify;
    use std::net::TcpListener;
    use tungstenite::Message;

    // A socket reconnects when the network settings change, which other tests do meanwhile.
    let _settled = AppliedProxy::new(ProxyConfig {
        mode: ProxyMode::Off,
        ..ProxyConfig::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fake: &'static Fake = Box::leak(Box::new(Fake {
        port: listener.local_addr().unwrap().port(),
        ..Fake::new(&[])
    }));
    let (placed, place) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let mut heard = Vec::new();
        while heard.len() < 2 {
            heard.push(socket.read().unwrap().into_text().unwrap().to_string());
        }
        place.recv().unwrap();
        let text = "B 11 11 99 500";
        socket.send(Message::Text(text.into())).unwrap();
        heard.push(socket.read().unwrap().into_text().unwrap().to_string());
        heard
    });

    let walls = Arc::new(walls());
    let lease = Lease::default();
    lease.renew(Duration::from_secs(300), Notify::new(|| {}));
    walls.ask(pair("A"), now_ms());
    let feed = WallsFeed::start(&walls, lease, fake);
    let largest = |snapshot: &Snapshot| {
        let market = snapshot
            .markets
            .iter()
            .find(|market| market.symbol == "B")?;
        market.walls.first().map(|wall| wall.price.as_f64())
    };
    crate::service::work_queue::wait_until("the book was never read", || {
        largest(&walls.ask(pair("B"), now_ms())) == Some(99.95)
    });
    placed.send(()).unwrap();
    crate::service::work_queue::wait_until("the wall placed never came", || {
        largest(&walls.ask(pair("B"), now_ms())) == Some(99.0)
    });
    assert!(feed.is_running());
    lock(&walls.viewers)
        .wants
        .0
        .retain(|asked| asked.want == pair("B"));
    assert_eq!(server.join().unwrap(), ["+A", "+B", "-A"]);
}

#[test]
fn a_stopped_feed_ends_though_its_lease_was_renewed() {
    let fake: &'static Fake = Box::leak(Box::new(Fake::new(&[])));
    for work in [poll, keep, read_books, follow] {
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let changes = Changes::default();
            work(&Worker::stopped_while_wanted(), &walls(), fake, &changes);
            let _ = done.send(());
        });
        ended
            .recv_timeout(crate::service::work_queue::JOB_DEADLINE)
            .expect("a stopped thread kept looping");
    }
}

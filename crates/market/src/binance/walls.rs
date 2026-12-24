//! Binance's books for the walls feed: each started from a REST snapshot, all kept by one combined
//! socket of depth diffs. The diffs `depth` follows for a ladder come ten times a second; those of
//! half a second (futures) and a second (spot) are soon enough for a wall.

use super::depth::{FUTURES_HOST, FUTURES_REST, HOST, REST, parse_delta, parse_snapshot, socket};
use super::{Binance, MARKET_STATUSES, pace};
use crate::error::ProviderError;
use crate::ports::http::{Request, Retry};
use crate::url::encode_component;
use crate::venue::screener::ScreenerTicker;
use crate::venue::socket::Session;
use crate::venue::walls::{Reading, WallSource};
use degenview_market_core::depth::{BookSync, ChainedDiffStream, Delta, DiffStream, Snapshot};
use degenview_market_core::exchange::Market;
use degenview_market_core::market::grammar::perpetual::{join_market, split_market};
use degenview_market_core::{DataSource, Listing};
use serde_json::Value;
use std::time::Duration;

/// Streams named in one message: futures takes 10 messages a second, spot 5.
const SUBSCRIBE_BATCH: usize = 200;

static SPOT_READINGS: [Reading; 3] = [
    reading(500, 25, SPOT_LIMIT),
    reading(1_000, 50, SPOT_LIMIT),
    reading(5_000, 250, SPOT_LIMIT),
];
static FUTURES_READINGS: [Reading; 2] = [
    reading(500, 10, FUTURES_LIMIT),
    reading(1_000, 20, FUTURES_LIMIT),
];

/// The request weight Binance lets an address spend in a minute.
const SPOT_LIMIT: u64 = 6_000;
const FUTURES_LIMIT: u64 = 2_400;

/// The rest after a reading keeps the feed at three eighths of the limit, however many books it
/// has to read: the charts, the screener and the watchlists spend from the same one.
const fn reading(levels: usize, weight: u16, limit: u64) -> Reading {
    Reading {
        levels,
        weight,
        rest: Duration::from_millis(weight as u64 * 60_000 * 8 / (3 * limit)),
    }
}

impl WallSource for Binance {
    fn tickers(&self, market: Market) -> Result<Vec<ScreenerTicker>, ProviderError> {
        self.screener_tickers(market)
    }

    fn readings(&self, market: Market) -> &'static [Reading] {
        match market {
            Market::Spot => &SPOT_READINGS,
            Market::Perpetual => &FUTURES_READINGS,
        }
    }

    fn read_book(&self, symbol: &str, reading: Reading) -> Result<Snapshot, ProviderError> {
        let (pair, market) = split_market(symbol);
        let listing = Listing::new(DataSource::Binance, market);
        let rest = match market {
            Market::Spot => REST,
            Market::Perpetual => FUTURES_REST,
        };
        let url = format!(
            "{rest}/depth?symbol={}&limit={}",
            encode_component(pair),
            reading.levels
        );
        let request = Request::get(&url)
            .statuses(MARKET_STATUSES)
            .retry(Retry::Never)
            .paced(pace(listing, reading.weight));
        let body = self.http.fetch(listing, &request)?;
        parse_snapshot(&body).map_err(|error| ProviderError::malformed(listing, error))
    }

    fn book_sync(&self, market: Market) -> Box<dyn BookSync> {
        match market {
            Market::Spot => Box::new(DiffStream::default()),
            Market::Perpetual => Box::new(ChainedDiffStream::default()),
        }
    }

    fn socket(&self, market: Market) -> Session {
        match market {
            Market::Spot => socket(HOST, "/stream".to_owned()),
            Market::Perpetual => socket(FUTURES_HOST, "/public/stream".to_owned()),
        }
    }

    fn streams(&self, symbols: &[String], wanted: bool) -> Vec<String> {
        let method = if wanted { "SUBSCRIBE" } else { "UNSUBSCRIBE" };
        symbols
            .chunks(SUBSCRIBE_BATCH)
            .enumerate()
            .map(|(id, chunk)| {
                let params: Vec<String> = chunk.iter().map(|symbol| stream(symbol)).collect();
                serde_json::json!({"method": method, "params": params, "id": id + 1}).to_string()
            })
            .collect()
    }

    fn parse_change(&self, market: Market, text: &str) -> Option<(String, Delta)> {
        let value: Value = serde_json::from_str(text).ok()?;
        let data = value.get("data")?;
        let pair = data.get("s")?.as_str()?;
        Some((join_market(pair, market), parse_delta(data)?))
    }
}

fn stream(symbol: &str) -> String {
    let (pair, market) = split_market(symbol);
    let pair = pair.to_lowercase();
    match market {
        Market::Spot => format!("{pair}@depth"),
        Market::Perpetual => format!("{pair}@depth@500ms"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use crate::ports::fakes::Rig;
    use crate::ports::http::{Error, Pace};
    use degenview_market_core::depth::Price;

    const BOOK: &str =
        r#"{"lastUpdateId":7,"bids":[["59090.00","0.5"]],"asks":[["59090.10","1"]]}"#;

    #[test]
    fn a_book_is_asked_of_its_own_market_at_its_own_weight() {
        let rig = Rig::new();
        let binance = Binance::new(&rig.context());
        for symbol in ["BTCUSDT", "BTCUSDT.P"] {
            let market = split_market(symbol).1;
            for reading in binance.readings(market) {
                rig.http.on("/depth", BOOK);
                let book = binance.read_book(symbol, *reading).expect("a book");
                assert_eq!(book.id, 7);
            }
        }
        let asked: Vec<(String, Option<Pace>)> = rig
            .http
            .sent()
            .into_iter()
            .map(|sent| (sent.url, sent.pace))
            .collect();
        let expected = [
            ("api.binance.com/api/v3", 500, false, 25),
            ("api.binance.com/api/v3", 1000, false, 50),
            ("api.binance.com/api/v3", 5000, false, 250),
            ("fapi.binance.com/fapi/v1", 500, true, 10),
            ("fapi.binance.com/fapi/v1", 1000, true, 20),
        ]
        .map(|(api, levels, futures, weight)| {
            (
                format!("https://{api}/depth?symbol=BTCUSDT&limit={levels}"),
                Some(Pace::Binance { futures, weight }),
            )
        });
        assert_eq!(asked, expected);
        assert!(
            rig.http
                .sent()
                .iter()
                .all(|sent| sent.retry == Retry::Never),
            "the feed owns backoff"
        );
    }

    #[test]
    fn readings_leave_most_of_the_minute_to_the_rest_of_the_app() {
        let binance = Binance::new(&Rig::new().context());
        for (market, limit) in [(Market::Spot, 6_000.0), (Market::Perpetual, 2_400.0)] {
            for reading in binance.readings(market) {
                let a_minute = f64::from(reading.weight) * 60.0 / reading.rest.as_secs_f64();
                assert!(a_minute <= 0.376 * limit, "{reading:?}: {a_minute}");
            }
        }
    }

    #[test]
    fn a_market_binance_does_not_list_is_told_from_a_failure() {
        let rig = Rig::new();
        rig.http.fail("fapi/v1/depth", Error::Status(400));
        rig.http.on("api/v3/depth", "nope");
        let binance = Binance::new(&rig.context());
        let kind = |symbol: &str| {
            let reading = binance.readings(Market::Spot)[0];
            binance.read_book(symbol, reading).map_err(|e| e.kind)
        };
        assert_eq!(kind("NOPEUSDT.P").err(), Some(ErrorKind::UnknownSymbol));
        assert!(matches!(
            kind("BTCUSDT").err(),
            Some(ErrorKind::Malformed(_))
        ));
    }

    #[test]
    fn the_changes_of_many_markets_share_one_socket() {
        let binance = Binance::new(&Rig::new().context());
        let futures = binance.socket(Market::Perpetual);
        assert_eq!(futures.url, "wss://fstream.binance.com/public/stream");
        let spot = binance.socket(Market::Spot);
        assert_eq!(spot.url, "wss://stream.binance.com/stream");

        let symbols = ["BTCUSDT.P".to_owned(), "ETHUSDT".to_owned()];
        assert_eq!(
            binance.streams(&symbols, true),
            [r#"{"id":1,"method":"SUBSCRIBE","params":["btcusdt@depth@500ms","ethusdt@depth"]}"#]
        );
        assert_eq!(
            binance.streams(&symbols[1..], false),
            [r#"{"id":1,"method":"UNSUBSCRIBE","params":["ethusdt@depth"]}"#]
        );
        assert_eq!(binance.streams(&[], true), Vec::<String>::new());
        let many: Vec<String> = (0..201).map(|n| format!("C{n}USDT")).collect();
        assert_eq!(binance.streams(&many, true).len(), 2);
    }

    #[test]
    fn a_change_names_its_market_as_the_app_does() {
        let binance = Binance::new(&Rig::new().context());
        let text = r#"{"stream":"btcusdt@depth@500ms","data":{"e":"depthUpdate","E":1,"s":"BTCUSDT","U":157,"u":160,"pu":150,"b":[["59090.00","0"]],"a":[]}}"#;
        let (symbol, delta) = binance
            .parse_change(Market::Perpetual, text)
            .expect("a change");
        assert_eq!(symbol, "BTCUSDT.P");
        assert_eq!(
            (delta.previous, delta.first, delta.last),
            (Some(150), 157, 160)
        );
        assert_eq!(delta.levels.bids, [(Price::parse("59090").unwrap(), 0.0)]);
        let (symbol, _) = binance.parse_change(Market::Spot, text).expect("a change");
        assert_eq!(symbol, "BTCUSDT");
        for other in [r#"{"result":null,"id":1}"#, "not json"] {
            assert!(binance.parse_change(Market::Spot, other).is_none());
        }
    }
}

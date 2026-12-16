use super::{Binance, endpoints};
use crate::error::{ErrorKind, ProviderError, Statuses};
use crate::ports::http::{Request, Retry};
use crate::url::encode_component;
use crate::venue::screener::{DayCandle, ScreenerTicker};
use crate::venue::ticker::{json, number};
use degenview_market_core::exchange::Market;
use degenview_market_core::market::currency::is_dollar_quote;
use degenview_market_core::market::grammar::perpetual::{join_market, split_market};
use degenview_market_core::{DataSource, Listing};
use serde_json::Value;
use std::time::Duration;

/// Shorter than the symbol picker's day, so a new listing shows within the hour.
const PAIRS_MAX_AGE: Duration = Duration::from_secs(3_600);

/// 418 is Binance's ban after repeated 429s, 403 its firewall's.
const TICKER_STATUSES: Statuses = &[(403, ErrorKind::Blocked), (418, ErrorKind::Blocked)];

impl Binance {
    pub fn screener_tickers(&self, market: Market) -> Result<Vec<ScreenerTicker>, ProviderError> {
        let endpoints = endpoints(market);
        let listing = Listing::new(DataSource::Binance, market);
        let pairs = self
            .catalog(market)
            .get_within(PAIRS_MAX_AGE, || self.download_pairs(endpoints))?;
        // The screener feed owns backoff, so neither request is retried here.
        let request = Request::get(endpoints.ticker_url)
            .statuses(TICKER_STATUSES)
            .retry(Retry::Never);
        let body = self.http.fetch(listing, &request)?;
        let value = json(listing, &body)?;
        let tickers = value
            .as_array()
            .ok_or_else(|| ProviderError::malformed(listing, "expected a ticker list"))?;
        let listed: std::collections::HashMap<&str, &Value> = tickers
            .iter()
            .filter_map(|ticker| Some((ticker.get("symbol")?.as_str()?, ticker)))
            .collect();
        Ok(pairs
            .iter()
            .filter(|pair| {
                pair.traditional.is_none()
                    && pair.quote == LISTED_QUOTE
                    && !is_dollar_quote(&pair.base)
            })
            .filter_map(|pair| {
                let ticker = listed.get(pair.symbol.as_str())?;
                let last = number(ticker.get("lastPrice"))
                    .filter(|last| last.is_finite() && *last > 0.0)?;
                let open_24h = number(ticker.get("openPrice")).filter(|open| open.is_finite())?;
                let quote_volume =
                    number(ticker.get("quoteVolume")).filter(|v| v.is_finite() && *v >= 0.0)?;
                let trades = ticker.get("count")?.as_u64()?;
                Some(ScreenerTicker {
                    symbol: join_market(&pair.symbol, market),
                    base: pair.base.clone(),
                    last,
                    open_24h,
                    quote_volume,
                    trades,
                })
            })
            .collect())
    }

    pub fn screener_days(&self, symbol: &str) -> Result<Vec<DayCandle>, ProviderError> {
        let (pair, market) = split_market(symbol);
        let endpoints = endpoints(market);
        let listing = Listing::new(DataSource::Binance, market);
        let url = format!(
            "{}?symbol={}&interval=1d&limit=2",
            endpoints.klines_url,
            encode_component(pair)
        );
        let request = Request::get(&url)
            .statuses(DAY_STATUSES)
            .retry(Retry::Never);
        let body = self.http.fetch(listing, &request)?;
        let value = json(listing, &body)?;
        let rows = value
            .as_array()
            .ok_or_else(|| ProviderError::malformed(listing, "expected a candle array"))?;
        rows.iter().map(|row| day_candle(listing, row)).collect()
    }
}

/// USDC perpetuals are left out: most of their coins have a USDT one, and the duplicates crowd
/// the list.
const LISTED_QUOTE: &str = "USDT";

const DAY_STATUSES: Statuses = &[
    (400, ErrorKind::UnknownSymbol),
    (403, ErrorKind::Blocked),
    (418, ErrorKind::Blocked),
];

fn day_candle(listing: Listing, row: &Value) -> Result<DayCandle, ProviderError> {
    let kline = super::klines::parse_row(listing, row)?;
    let quote_volume = row
        .get(7)
        .and_then(Value::as_str)
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|volume| volume.is_finite() && *volume >= 0.0)
        .ok_or_else(|| ProviderError::malformed(listing, "invalid field 7"))?;
    let trades = row
        .get(8)
        .and_then(Value::as_u64)
        .ok_or_else(|| ProviderError::malformed(listing, "invalid field 8"))?;
    Ok(DayCandle {
        kline,
        quote_volume,
        trades,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::fakes::Rig;
    use crate::ports::http::Error;

    const SPOT_INFO: &str = r#"{"symbols":[
        {"symbol":"BTCUSDT","status":"TRADING","baseAsset":"BTC","quoteAsset":"USDT"},
        {"symbol":"ETHBTC","status":"TRADING","baseAsset":"ETH","quoteAsset":"BTC"}]}"#;
    const SPOT_TICKER: &str = r#"[
        {"symbol":"BTCUSDT","lastPrice":"67000.5","openPrice":"66000","quoteVolume":"6700000","count":1234},
        {"symbol":"ETHBTC","lastPrice":"0.05","openPrice":"0.049","quoteVolume":"100","count":10}]"#;

    const PERP_INFO: &str = r#"{"symbols":[
        {"symbol":"BTCUSDT","status":"TRADING","contractType":"PERPETUAL","baseAsset":"BTC","quoteAsset":"USDT"},
        {"symbol":"ETHUSDC","status":"TRADING","contractType":"PERPETUAL","baseAsset":"ETH","quoteAsset":"USDC"},
        {"symbol":"TSLAUSDT","status":"TRADING","contractType":"TRADIFI_PERPETUAL","baseAsset":"TSLA","quoteAsset":"USDT"},
        {"symbol":"BTCUSDT_261226","status":"TRADING","contractType":"CURRENT_QUARTER","baseAsset":"BTC","quoteAsset":"USDT"}]}"#;
    const PERP_TICKER: &str = r#"[
        {"symbol":"BTCUSDT","lastPrice":"67000","openPrice":"66000","quoteVolume":"9000000","count":500},
        {"symbol":"ETHUSDC","lastPrice":"3000","openPrice":"3100","quoteVolume":"800000","count":50},
        {"symbol":"TSLAUSDT","lastPrice":"250","openPrice":"240","quoteVolume":"700000","count":40},
        {"symbol":"BTCUSDT_261226","lastPrice":"68000","openPrice":"67000","quoteVolume":"600000","count":30}]"#;

    fn perpetual_rig() -> Rig {
        let rig = Rig::new();
        rig.http.on("fapi/v1/exchangeInfo", PERP_INFO);
        rig.http.on("fapi/v1/ticker/24hr", PERP_TICKER);
        rig
    }

    fn spot_rig(ticker: &str) -> Rig {
        let rig = Rig::new();
        rig.http.on("api/v3/exchangeInfo", SPOT_INFO);
        rig.http.on("api/v3/ticker/24hr", ticker);
        rig
    }

    fn tickers(rig: &Rig, market: Market) -> Result<Vec<ScreenerTicker>, ProviderError> {
        Binance::new(&rig.context()).screener_tickers(market)
    }

    #[test]
    fn perpetual_tickers_are_crypto_usdt_perpetuals_only() {
        let rig = perpetual_rig();
        let mut symbols: Vec<String> = tickers(&rig, Market::Perpetual)
            .expect("tickers")
            .into_iter()
            .map(|ticker| ticker.symbol)
            .collect();
        symbols.sort();
        assert_eq!(symbols, ["BTCUSDT.P"]);
    }

    #[test]
    fn spot_tickers_are_usdt_pairs_only() {
        let rig = spot_rig(SPOT_TICKER);
        let found = tickers(&rig, Market::Spot).expect("tickers");
        assert_eq!(
            found,
            [ScreenerTicker {
                symbol: "BTCUSDT".into(),
                base: "BTC".into(),
                last: 67_000.5,
                open_24h: 66_000.0,
                quote_volume: 6_700_000.0,
                trades: 1234,
            }]
        );
    }

    #[test]
    fn the_whole_ticker_is_asked_once() {
        for (market, rig, url) in [
            (
                Market::Perpetual,
                perpetual_rig(),
                "https://fapi.binance.com/fapi/v1/ticker/24hr",
            ),
            (
                Market::Spot,
                spot_rig(SPOT_TICKER),
                "https://api.binance.com/api/v3/ticker/24hr",
            ),
        ] {
            tickers(&rig, market).expect("tickers");
            let asked: Vec<String> = rig
                .http
                .urls()
                .into_iter()
                .filter(|sent| sent.contains("ticker"))
                .collect();
            assert_eq!(asked, [url]);
        }
    }

    #[test]
    fn unpriced_and_malformed_tickers_are_skipped() {
        let rig = Rig::new();
        rig.http.on(
            "api/v3/exchangeInfo",
            r#"{"symbols":[
                {"symbol":"AUSDT","status":"TRADING","baseAsset":"A","quoteAsset":"USDT"},
                {"symbol":"BUSDT","status":"TRADING","baseAsset":"B","quoteAsset":"USDT"},
                {"symbol":"CUSDT","status":"TRADING","baseAsset":"C","quoteAsset":"USDT"},
                {"symbol":"DUSDT","status":"TRADING","baseAsset":"D","quoteAsset":"USDT"},
                {"symbol":"EUSDT","status":"TRADING","baseAsset":"E","quoteAsset":"USDT"},
                {"symbol":"FUSDT","status":"TRADING","baseAsset":"F","quoteAsset":"USDT"}]}"#,
        );
        rig.http.on(
            "api/v3/ticker/24hr",
            r#"[
                {"symbol":"AUSDT","lastPrice":"0","openPrice":"1","quoteVolume":"5","count":1},
                {"symbol":"BUSDT","lastPrice":"2","openPrice":"1","quoteVolume":"5"},
                {"symbol":"CUSDT","lastPrice":"2","openPrice":"1","quoteVolume":"abc","count":1},
                {"symbol":"DUSDT","lastPrice":"2","openPrice":"1","quoteVolume":"5","count":3},
                {"symbol":"EUSDT","lastPrice":"2","openPrice":"1","quoteVolume":"5","count":2},
                {"symbol":"FUSDT","lastPrice":"inf","openPrice":"1","quoteVolume":"5","count":2}]"#,
        );
        let mut symbols: Vec<String> = tickers(&rig, Market::Spot)
            .expect("tickers")
            .into_iter()
            .map(|ticker| ticker.symbol)
            .collect();
        symbols.sort();
        assert_eq!(symbols, ["DUSDT", "EUSDT"]);
    }

    #[test]
    fn stablecoin_bases_are_left_out() {
        let rig = Rig::new();
        rig.http.on(
            "api/v3/exchangeInfo",
            r#"{"symbols":[
                {"symbol":"USDCUSDT","status":"TRADING","baseAsset":"USDC","quoteAsset":"USDT"},
                {"symbol":"USD1USDT","status":"TRADING","baseAsset":"USD1","quoteAsset":"USDT"},
                {"symbol":"FDUSDUSDT","status":"TRADING","baseAsset":"FDUSD","quoteAsset":"USDT"},
                {"symbol":"BTCUSDT","status":"TRADING","baseAsset":"BTC","quoteAsset":"USDT"}]}"#,
        );
        rig.http.on(
            "api/v3/ticker/24hr",
            r#"[
                {"symbol":"USDCUSDT","lastPrice":"1","openPrice":"1","quoteVolume":"5","count":1},
                {"symbol":"USD1USDT","lastPrice":"1","openPrice":"1","quoteVolume":"5","count":1},
                {"symbol":"FDUSDUSDT","lastPrice":"1","openPrice":"1","quoteVolume":"5","count":1},
                {"symbol":"BTCUSDT","lastPrice":"2","openPrice":"1","quoteVolume":"5","count":1}]"#,
        );
        let symbols = |market| -> Vec<String> {
            let mut found: Vec<String> = tickers(&rig, market)
                .expect("tickers")
                .into_iter()
                .map(|ticker| ticker.symbol)
                .collect();
            found.sort();
            found
        };
        assert_eq!(symbols(Market::Spot), ["BTCUSDT"]);

        let rig = Rig::new();
        rig.http.on(
            "fapi/v1/exchangeInfo",
            r#"{"symbols":[
                {"symbol":"USDCUSDT","status":"TRADING","contractType":"PERPETUAL","baseAsset":"USDC","quoteAsset":"USDT"},
                {"symbol":"BTCUSDT","status":"TRADING","contractType":"PERPETUAL","baseAsset":"BTC","quoteAsset":"USDT"}]}"#,
        );
        rig.http.on(
            "fapi/v1/ticker/24hr",
            r#"[
                {"symbol":"USDCUSDT","lastPrice":"1","openPrice":"1","quoteVolume":"5","count":1},
                {"symbol":"BTCUSDT","lastPrice":"2","openPrice":"1","quoteVolume":"5","count":1}]"#,
        );
        let mut perpetual: Vec<String> = tickers(&rig, Market::Perpetual)
            .expect("tickers")
            .into_iter()
            .map(|ticker| ticker.symbol)
            .collect();
        perpetual.sort();
        assert_eq!(perpetual, ["BTCUSDT.P"]);
    }

    #[test]
    fn a_refused_round_is_not_retried_here() {
        let rig = Rig::new();
        rig.http.on("api/v3/exchangeInfo", SPOT_INFO);
        rig.http.on_raw("api/v3/ticker/24hr", 429, "", &[]);
        let failure = tickers(&rig, Market::Spot).expect_err("refused");
        assert!(failure.is_rate_limited(), "{failure:?}");
        let asked: Vec<_> = rig
            .http
            .sent()
            .into_iter()
            .filter(|sent| sent.url.contains("ticker"))
            .collect();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].retry, Retry::Never);
    }

    #[test]
    fn an_unreadable_answer_is_a_malformed_provider_error() {
        let rig = spot_rig("<html>");
        let failure = tickers(&rig, Market::Spot).expect_err("fails");
        assert!(
            matches!(failure.kind, ErrorKind::Malformed(_)),
            "{failure:?}"
        );
    }

    fn pair_list_downloads(rig: &Rig) -> usize {
        rig.http
            .urls()
            .into_iter()
            .filter(|sent| sent.contains("exchangeInfo"))
            .count()
    }

    #[test]
    fn a_pair_list_younger_than_an_hour_is_not_asked_again() {
        let rig = spot_rig(SPOT_TICKER);
        rig.http.on("api/v3/ticker/24hr", SPOT_TICKER);
        rig.http.on("api/v3/ticker/24hr", SPOT_TICKER);
        let binance = Binance::new(&rig.context());
        binance.screener_tickers(Market::Spot).expect("tickers");
        rig.clock.advance(Duration::from_secs(59 * 60));
        binance.screener_tickers(Market::Spot).expect("tickers");
        // A relaunch reads the list from the lookup cache, as old as it is.
        Binance::new(&rig.context())
            .screener_tickers(Market::Spot)
            .expect("tickers");
        assert_eq!(pair_list_downloads(&rig), 1);
    }

    #[test]
    fn a_pair_list_older_than_an_hour_is_asked_again() {
        let rig = spot_rig(SPOT_TICKER);
        tickers(&rig, Market::Spot).expect("tickers");
        rig.clock.advance(Duration::from_secs(61 * 60));
        rig.http.on(
            "api/v3/exchangeInfo",
            r#"{"symbols":[
                {"symbol":"BTCUSDT","status":"TRADING","baseAsset":"BTC","quoteAsset":"USDT"},
                {"symbol":"NEWUSDT","status":"TRADING","baseAsset":"NEW","quoteAsset":"USDT"}]}"#,
        );
        rig.http.on(
            "api/v3/ticker/24hr",
            r#"[
                {"symbol":"BTCUSDT","lastPrice":"2","openPrice":"1","quoteVolume":"5","count":1},
                {"symbol":"NEWUSDT","lastPrice":"2","openPrice":"1","quoteVolume":"5","count":1}]"#,
        );
        let mut symbols: Vec<String> = tickers(&rig, Market::Spot)
            .expect("tickers")
            .into_iter()
            .map(|ticker| ticker.symbol)
            .collect();
        symbols.sort();
        assert_eq!(symbols, ["BTCUSDT", "NEWUSDT"]);
        assert_eq!(pair_list_downloads(&rig), 2);
    }

    #[test]
    fn a_ban_reads_as_blocked() {
        for status in [403, 418] {
            let rig = Rig::new();
            rig.http.on("api/v3/exchangeInfo", SPOT_INFO);
            rig.http.fail("api/v3/ticker/24hr", Error::Status(status));
            let failure = tickers(&rig, Market::Spot).expect_err("banned");
            assert_eq!(failure.kind, ErrorKind::Blocked, "{status}");
        }
    }

    const DAYS: &str = r#"[
        [1765756800000,"100","110","95","105","1000",1765843199999,"104000",5000,"500","52000","0"],
        [1765843200000,"105","108","101","107","400",1765929599999,"42500",1700,"200","21000","0"]]"#;

    #[test]
    fn days_carry_their_traded_value_and_trades() {
        let rig = Rig::new();
        rig.http.on("fapi/v1/klines", DAYS);
        let days = Binance::new(&rig.context())
            .screener_days("BTCUSDT.P")
            .expect("days");
        assert_eq!(days.len(), 2);
        assert_eq!(days[1].kline.open_time, 1_765_843_200_000);
        assert_eq!(days[1].kline.close, 107.0);
        assert_eq!(days[1].quote_volume, 42_500.0);
        assert_eq!(days[1].trades, 1700);
        assert_eq!(
            rig.http.urls(),
            ["https://fapi.binance.com/fapi/v1/klines?symbol=BTCUSDT&interval=1d&limit=2"]
        );
    }

    #[test]
    fn days_are_asked_once_and_read_bans_as_the_ticker_does() {
        let rig = Rig::new();
        rig.http.on_raw("api/v3/klines", 429, "", &[]);
        let binance = Binance::new(&rig.context());
        let failure = binance.screener_days("BTCUSDT").expect_err("refused");
        assert!(failure.is_rate_limited(), "{failure:?}");
        assert_eq!(rig.http.sent().len(), 1);
        assert_eq!(rig.http.sent()[0].retry, Retry::Never);
        for status in [403, 418] {
            let rig = Rig::new();
            rig.http.fail("api/v3/klines", Error::Status(status));
            let failure = Binance::new(&rig.context())
                .screener_days("BTCUSDT")
                .expect_err("banned");
            assert_eq!(failure.kind, ErrorKind::Blocked, "{status}");
        }
    }

    #[test]
    fn a_day_without_its_traded_value_is_malformed() {
        let rig = Rig::new();
        rig.http.on(
            "api/v3/klines",
            r#"[[1765843200000,"105","108","101","107","400",1765929599999]]"#,
        );
        let failure = Binance::new(&rig.context())
            .screener_days("BTCUSDT")
            .expect_err("malformed");
        assert!(
            matches!(failure.kind, ErrorKind::Malformed(_)),
            "{failure:?}"
        );
    }
}

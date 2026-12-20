use super::quotes::ticker_weight;
use super::{Binance, endpoints, kline_weight, pace};
use crate::error::{ErrorKind, ProviderError, Statuses};
use crate::ports::http::{Request, Retry};
use crate::url::encode_component;
use crate::venue::screener::{DayCandle, ScreenerDay, ScreenerTicker};
use crate::venue::socket::{Keepalive, Session};
use crate::venue::ticker::{json, number};
use degenview_market_core::exchange::Market;
use degenview_market_core::market::currency::is_dollar_quote;
use degenview_market_core::market::grammar::perpetual::{join_market, split_market};
use degenview_market_core::{DataSource, Listing};
use serde_json::Value;
use std::time::Duration;

/// Shorter than the symbol picker's day, so a new listing shows within the hour.
const PAIRS_MAX_AGE: Duration = Duration::from_secs(3_600);

/// Spot only: the futures API has no calendar-day ticker.
const TRADING_DAY_URL: &str = "https://api.binance.com/api/v3/ticker/tradingDay";

/// How many pairs one `ticker/tradingDay` request takes. Its weight is 4 a pair, 200 at most.
const TRADING_DAY_BATCH: usize = 100;

/// How many streams one connection carries; Binance allows 1024.
const DAY_STREAMS: usize = 1000;

/// Streams named in one SUBSCRIBE message. Futures takes 10 messages a second, spot 5, so a full
/// connection subscribes within a second either way.
const SUBSCRIBE_BATCH: usize = 200;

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
            .retry(Retry::Never)
            .paced(pace(listing, ticker_weight(market, usize::MAX)));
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
            .retry(Retry::Never)
            .paced(pace(listing, kline_weight(listing, 2)));
        let body = self.http.fetch(listing, &request)?;
        let value = json(listing, &body)?;
        let rows = value
            .as_array()
            .ok_or_else(|| ProviderError::malformed(listing, "expected a candle array"))?;
        rows.iter().map(|row| day_candle(listing, row)).collect()
    }

    /// Today's UTC figures of spot `symbols`, [`TRADING_DAY_BATCH`] to a request; a pair that has
    /// not traded today is left out, as is an unreadable entry. A failure of the network or a ban
    /// ends the round.
    pub fn screener_trading_days(
        &self,
        symbols: &[String],
    ) -> Result<Vec<ScreenerDay>, ProviderError> {
        let mut days = Vec::with_capacity(symbols.len());
        for batch in symbols.chunks(TRADING_DAY_BATCH) {
            days.extend(self.screener_trading_day_without_refused(batch)?);
        }
        Ok(days)
    }

    fn screener_trading_day_without_refused(
        &self,
        symbols: &[String],
    ) -> Result<Vec<ScreenerDay>, ProviderError> {
        match self.screener_trading_day(symbols) {
            Err(error) if error.kind == ErrorKind::UnknownSymbol => self.leave_out_refused(symbols),
            answer => answer,
        }
    }

    /// Binance refuses a whole batch for one pair it no longer lists, which the hourly pair list
    /// can still hold: the refused batch is halved until that pair stands alone and is left out.
    /// When both halves are refused the cause is no one pair, and the refusal is the answer.
    fn leave_out_refused(&self, refused: &[String]) -> Result<Vec<ScreenerDay>, ProviderError> {
        if refused.len() == 1 {
            return Ok(Vec::new());
        }
        let (left, right) = refused.split_at(refused.len() / 2);
        let is_refusal = |answer: &Result<_, ProviderError>| matches!(answer, Err(error) if error.kind == ErrorKind::UnknownSymbol);
        let (first, second) = (
            self.screener_trading_day(left),
            self.screener_trading_day(right),
        );
        match (is_refusal(&first), is_refusal(&second)) {
            (true, true) => first,
            (true, false) => Ok([self.leave_out_refused(left)?, second?].concat()),
            (false, true) => Ok([first?, self.leave_out_refused(right)?].concat()),
            (false, false) => Ok([first?, second?].concat()),
        }
    }

    fn screener_trading_day(&self, symbols: &[String]) -> Result<Vec<ScreenerDay>, ProviderError> {
        let listing = Listing::new(DataSource::Binance, Market::Spot);
        let names = serde_json::to_string(symbols)
            .map_err(|_| ProviderError::malformed(listing, "unnamed symbols"))?;
        let url = format!("{TRADING_DAY_URL}?symbols={}", encode_component(&names));
        let weight = u16::try_from((4 * symbols.len()).min(200)).unwrap_or(200);
        let request = Request::get(&url)
            .statuses(DAY_STATUSES)
            .retry(Retry::Never)
            .paced(pace(listing, weight));
        let body = self.http.fetch(listing, &request)?;
        let value = json(listing, &body)?;
        let days = value
            .as_array()
            .ok_or_else(|| ProviderError::malformed(listing, "expected a ticker list"))?;
        Ok(days
            .iter()
            .filter_map(|day| {
                Some(ScreenerDay {
                    symbol: day.get("symbol")?.as_str()?.to_owned(),
                    open_time: day.get("openTime")?.as_i64()?,
                    // A pair that has not traded yet today reports an open of 0.
                    open: number(day.get("openPrice"))
                        .filter(|open| open.is_finite() && *open > 0.0)?,
                    quote_volume: number(day.get("quoteVolume"))
                        .filter(|v| v.is_finite() && *v >= 0.0)?,
                    trades: day.get("count")?.as_u64()?,
                })
            })
            .collect())
    }

    /// How many pairs one day socket follows.
    pub fn screener_day_capacity(&self) -> usize {
        DAY_STREAMS
    }

    /// The socket of `market`'s daily candles. What it carries is subscribed with
    /// [`Self::screener_day_subscription`].
    pub fn screener_day_socket(&self, market: Market, symbols: &[String]) -> Session {
        let endpoints = endpoints(market);
        Session {
            url: endpoints.kline_stream_url.to_owned(),
            host: endpoints.stream_host.to_owned(),
            port: 443,
            subscribe: self.screener_day_subscription(symbols),
            max_data_silence: Duration::from_secs(60),
            keepalive: Keepalive::Frame,
        }
    }

    /// The messages that subscribe a day socket to `symbols`, named as the app names them.
    pub fn screener_day_subscription(&self, symbols: &[String]) -> Vec<String> {
        debug_assert!(symbols.len() <= DAY_STREAMS);
        symbols
            .chunks(SUBSCRIBE_BATCH)
            .enumerate()
            .map(|(id, chunk)| {
                let params: Vec<String> = chunk
                    .iter()
                    .map(|symbol| format!("{}@kline_1d", split_market(symbol).0.to_lowercase()))
                    .collect();
                serde_json::json!({"method": "SUBSCRIBE", "params": params, "id": id + 1})
                    .to_string()
            })
            .collect()
    }

    /// `{"stream":"btcusdt@kline_1d","data":{"k":{"t","o","q","n",…}}}`; `None` for any other
    /// message (a subscription's answer).
    pub fn parse_screener_day(&self, market: Market, text: &str) -> Option<ScreenerDay> {
        let value: Value = serde_json::from_str(text).ok()?;
        let pair = value.get("stream")?.as_str()?.strip_suffix("@kline_1d")?;
        let k = value.pointer("/data/k")?;
        let parsed = |key: &str| -> Option<f64> {
            k.get(key)?
                .as_str()?
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0)
        };
        Some(ScreenerDay {
            symbol: join_market(&pair.to_uppercase(), market),
            open_time: k.get("t")?.as_i64()?,
            open: parsed("o").filter(|open| *open > 0.0)?,
            quote_volume: parsed("q")?,
            trades: k.get("n")?.as_u64()?,
        })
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
    use crate::ports::http::{Error, Pace};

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
    fn every_request_is_charged_to_binances_budget_at_its_weight() {
        let paced = |rig: &Rig, path: &str| -> Vec<Option<Pace>> {
            rig.http
                .sent()
                .into_iter()
                .filter(|sent| sent.url.contains(path))
                .map(|sent| sent.pace)
                .collect()
        };
        let spot = Pace::Binance {
            futures: false,
            weight: 80,
        };
        let rig = spot_rig(SPOT_TICKER);
        tickers(&rig, Market::Spot).expect("tickers");
        assert_eq!(paced(&rig, "ticker/24hr"), [Some(spot)]);
        let futures = Pace::Binance {
            futures: true,
            weight: 40,
        };
        let rig = perpetual_rig();
        tickers(&rig, Market::Perpetual).expect("tickers");
        assert_eq!(paced(&rig, "ticker/24hr"), [Some(futures)]);

        let rig = Rig::new();
        rig.http.on("api/v3/klines", "[]");
        rig.http.on("fapi/v1/klines", "[]");
        let binance = Binance::new(&rig.context());
        binance.screener_days("BTCUSDT").expect("spot days");
        binance.screener_days("BTCUSDT.P").expect("perpetual days");
        assert_eq!(
            paced(&rig, "klines"),
            [
                Some(Pace::Binance {
                    futures: false,
                    weight: 2
                }),
                Some(Pace::Binance {
                    futures: true,
                    weight: 1
                }),
            ]
        );

        // 4 a pair, 200 at most.
        let rig = Rig::new();
        rig.http
            .on("api/v3/ticker/tradingDay", "[]")
            .on("api/v3/ticker/tradingDay", "[]");
        let pairs: Vec<String> = (0..TRADING_DAY_BATCH + 3)
            .map(|n| format!("P{n}USDT"))
            .collect();
        Binance::new(&rig.context())
            .screener_trading_days(&pairs)
            .expect("days");
        let weights = [200, 12].map(|weight| {
            Some(Pace::Binance {
                futures: false,
                weight,
            })
        });
        assert_eq!(paced(&rig, "tradingDay"), weights);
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
    fn a_trading_day_names_its_pairs_and_skips_unreadable_entries() {
        let rig = Rig::new();
        rig.http.on(
            "api/v3/ticker/tradingDay",
            r#"[
                {"symbol":"BTCUSDT","openPrice":"44306.36","lastPrice":"43990.4","quoteVolume":"1526711102.36","openTime":1797379200000,"closeTime":1797465599999,"count":5272406},
                {"symbol":"ETHUSDT","openPrice":"abc","quoteVolume":"5","openTime":1797379200000,"count":1},
                {"symbol":"XUSDT","openPrice":"0.00","quoteVolume":"0","openTime":1797379200000,"count":0}]"#,
        );
        let symbols = ["BTCUSDT".to_owned(), "ETHUSDT".to_owned()];
        let days = Binance::new(&rig.context())
            .screener_trading_days(&symbols)
            .expect("days");
        assert_eq!(
            days,
            [ScreenerDay {
                symbol: "BTCUSDT".into(),
                open_time: 1_797_379_200_000,
                open: 44_306.36,
                quote_volume: 1_526_711_102.36,
                trades: 5_272_406,
            }]
        );
        assert_eq!(
            rig.http.urls(),
            [
                "https://api.binance.com/api/v3/ticker/tradingDay?symbols=%5B%22BTCUSDT%22%2C%22ETHUSDT%22%5D"
            ]
        );
        assert_eq!(rig.http.sent()[0].retry, Retry::Never);
    }

    #[test]
    fn a_pair_binance_no_longer_lists_is_halved_out_of_its_batch() {
        const REFUSED: &str = r#"{"code":-1121,"msg":"Invalid symbol."}"#;
        const ONE_DAY: &str = r#"[{"symbol":"OKUSDT","openPrice":"1","quoteVolume":"5","openTime":1797379200000,"count":1}]"#;
        let rig = Rig::new();
        // Binance refuses every batch that names the pair, whatever else it names.
        for _ in 0..12 {
            rig.http.on_raw("%22GONEUSDT%22", 400, REFUSED, &[]);
        }
        for _ in 0..12 {
            rig.http.on("api/v3/ticker/tradingDay", ONE_DAY);
        }
        let mut symbols: Vec<String> = (0..149).map(|i| format!("P{i}USDT")).collect();
        symbols.insert(30, "GONEUSDT".to_owned());
        let days = Binance::new(&rig.context())
            .screener_trading_days(&symbols)
            .expect("every other pair");
        let urls = rig.http.urls();
        let answered = urls.iter().filter(|url| !url.contains("GONEUSDT")).count();
        assert_eq!(days.len(), answered, "every batch without it answers");
        assert_eq!(
            urls.iter().rfind(|url| url.contains("GONEUSDT")).unwrap(),
            "https://api.binance.com/api/v3/ticker/tradingDay?symbols=%5B%22GONEUSDT%22%5D",
            "halved until it stands alone"
        );
        assert!(urls.len() <= 16, "{}", urls.len());
    }

    #[test]
    fn a_refusal_of_no_one_pair_and_a_rate_limit_end_the_round() {
        let rig = Rig::new();
        for _ in 0..3 {
            rig.http.on_raw(
                "api/v3/ticker/tradingDay",
                400,
                r#"{"code":-1100,"msg":"Illegal characters."}"#,
                &[],
            );
        }
        let symbols: Vec<String> = (0..150).map(|i| format!("P{i}USDT")).collect();
        let failure = Binance::new(&rig.context())
            .screener_trading_days(&symbols)
            .expect_err("refused");
        assert_eq!(failure.kind, ErrorKind::UnknownSymbol);
        assert_eq!(rig.http.sent().len(), 3, "the batch and its two halves");

        let rig = Rig::new();
        rig.http.on_raw("api/v3/ticker/tradingDay", 429, "", &[]);
        let failure = Binance::new(&rig.context())
            .screener_trading_days(&symbols)
            .expect_err("refused");
        assert!(failure.is_rate_limited(), "{failure:?}");
        assert_eq!(rig.http.sent().len(), 1, "the round ends");
    }

    #[test]
    fn a_day_socket_subscribes_in_batches() {
        let symbols: Vec<String> = (0..450).map(|i| format!("P{i}USDT.P")).collect();
        let session =
            Binance::new(&Rig::new().context()).screener_day_socket(Market::Perpetual, &symbols);
        assert_eq!(session.url, "wss://fstream.binance.com/market/stream");
        assert_eq!(session.subscribe.len(), 3);
        let first: Value = serde_json::from_str(&session.subscribe[0]).unwrap();
        assert_eq!(first["method"], "SUBSCRIBE");
        assert_eq!(first["params"][0], "p0usdt@kline_1d");
        assert_eq!(first["params"].as_array().unwrap().len(), SUBSCRIBE_BATCH);
        let last: Value = serde_json::from_str(&session.subscribe[2]).unwrap();
        assert_eq!(last["params"].as_array().unwrap().len(), 50);
    }

    #[test]
    fn a_day_message_carries_the_days_figures() {
        let binance = Binance::new(&Rig::new().context());
        let text = r#"{"stream":"btcusdt@kline_1d","data":{"e":"kline","s":"BTCUSDT","k":{"t":1797379200000,"T":1797465599999,"i":"1d","o":"44281.30","c":"43976.00","v":"364488.401","n":8091004,"x":false,"q":"15945288965.95960"}}}"#;
        assert_eq!(
            binance.parse_screener_day(Market::Perpetual, text),
            Some(ScreenerDay {
                symbol: "BTCUSDT.P".into(),
                open_time: 1_797_379_200_000,
                open: 44_281.3,
                quote_volume: 15_945_288_965.959_6,
                trades: 8_091_004,
            })
        );
        assert_eq!(
            binance.parse_screener_day(Market::Perpetual, r#"{"result":null,"id":1}"#),
            None
        );
        let hourly = text.replace("@kline_1d", "@kline_1h");
        assert_eq!(binance.parse_screener_day(Market::Perpetual, &hourly), None);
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

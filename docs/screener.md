# Screener

A docked panel on the right of a tab (toolbar button, next to the Market Flow and watchlist
toggles) that lists every crypto dollar pair of one Binance market, **perpetuals** or **spot**,
with its price, daily change, trades and volume over 24 hours or the UTC day so far. It asks Binance only while a
panel is drawn. A tab starts with the panel closed and with the filters chosen last (below).

- **Rows**: crypto only, quoted in USDT on both markets. Perpetuals have
  `contractType == "PERPETUAL"`; `TRADIFI_PERPETUAL` (stock and metal perpetuals) never appears
  here, though it stays in the symbol picker. USDC perpetuals are left out: most of their coins
  have a USDT perpetual too, and two rows of one coin crowded the list. A ticker with a `lastPrice` of 0, or with a missing
  or non-numeric field, is skipped. Pairs whose base is itself a dollar stablecoin (USDC, USD1,
  FDUSD, …) are left out on both markets.
- **Window** (`Basis`), the "24h / UTC day" switch: it sets the change, the trades, the volume
  and the volume floor together. The default follows Settings' daily-change choice
  (`model::watchlist::daily_change::active()`).
  - `Rolling24h`: Binance's 24 h ticker as it is: change against the price 24 hours ago.
  - `UtcDay`: change against the previous UTC day's close; trades and volume since UTC midnight
    (`DayStats`, see below). Until the previous close is read, today's open stands in for it: on
    Binance a day opens within a tick of the previous close. Until a pair's day arrives its change,
    trades and volume show "—" and it sorts after every known figure.
  - A pair with no usable basis shows "—", never a number made from zero.
- **Highlight**: "Highlight from", default 5%, typed as `5`, `2.5` or `5%`. A change of at least
  that much either way (`stands_out`) is drawn semibold in the up or down colour on a faint wash of
  it; smaller ones are grey, so the big moves read down the column. `0` colours every move; junk
  keeps the last valid threshold.
- **Sort**: a click on a header sorts by that column; the change column steps through four orders:
  moved most (`|↓|`, the default), moved least, biggest gain first, biggest loss first.
  A right click on the Chg% header opens a menu with the four orders (the current one checked);
  choosing one sets it and closes the menu.
- **Volume floor**: default $50M, typed as `50M`, `1.5k`, `$2B` or a plain number. Empty and `0`
  mean no floor; junk is shown while typed and the last valid floor stays in force. It is of the
  window's volume: under `UtcDay` a pair whose day is not read yet stays while its 24 h volume
  (never less than the day's) reaches the floor. Early in the UTC day few pairs reach it.
- **What is kept**: the market, the window, the floor, the highlight and the sort (`Filters`) are one
  app setting, `screener.filters` (`store::screener`, local to this computer), written on every
  change. A new tab, and every tab after a restart, starts with the ones chosen last in any tab; an
  open one keeps its own, so two tabs can show two lists. Before the first choice, and when the saved
  value cannot be read, the defaults above stand.
- **Columns**: the gear in the title row, beside the close button, opens a menu with a checked
  row for Price, Chg%, Trades and Volume (the ticker always shows). A hidden column is neither
  drawn nor counted in the panel's minimum width; sorting by it goes on. The set is one app
  setting, `screener.hiddenColumns` (`store::screener`, local to this computer), shared by every
  tab: the tab that changes it shows the change at once, and a panel reads it each time it opens
  (first shown, shown again, or its tab back in front). An unreadable value shows every column.
- **Click** a row to open it on the focused chart; its menu has add chart, open in a new tab,
  create alert and add to a watchlist, carried out as the watchlist's own actions.

## Where things live

| Piece | File |
| --- | --- |
| `ScreenerTicker`: one pair's 24 h ticker; `DayCandle`: a daily candle with its quote volume and trades; `ScreenerDay`: one pair's UTC day so far, as a bulk request or a socket reports it | `crates/market-core/src/screener.rs` |
| The Binance requests: `Binance::screener_tickers(market)`, crypto USDT pairs only; `Binance::screener_days(symbol)`, a pair's two newest daily candles; `Binance::screener_trading_days(symbols)`, spot's UTC day of many pairs; `screener_day_socket`, `screener_day_subscription` and `parse_screener_day`, the daily-candle socket | `crates/market/src/binance/screener.rs` |
| Rows under a `Basis` (`Row::new`), `DayStats` (`day_stats`, `tallied`, merged by `record`), what a panel lists (`Filters`), the typed floor (`parse_volume`, and `volume_text` back), the highlight (`parse_threshold`, `stands_out`), sorting (`arrange`, `keep_order`); pure | `src/model/screener/mod.rs` (tests in `tests.rs`) |
| The poll, the references, the spot rounds, the perpetuals' socket, the lease | `src/service/screener/mod.rs` (`ScreenerFeed`, `Sources`, `State`, `Snapshot`), on `service/stream` |
| How long a feed waits after a failure | `src/service/backoff.rs`, shared with the [order book walls](order-book-walls.md) |
| Owning the feeds, merging what panels want, the per-frame snapshot | `src/host/screener/mod.rs` (`ScreenerHost`, one for the app, in `WindowEnv`) |
| The panel: a pure view that returns `ScreenerAction`s | `src/ui/screener/mod.rs` (`show`, `ScreenerState`) |
| The table it is drawn with: title row, typed fields, headers, rows, their menu, footer | `src/ui/market_table/mod.rs`, shared with the walls panel |
| The saved filters and hidden columns | `src/store/screener.rs` |
| The tab's side of it, docking, mapping actions onto `WatchlistAction` | `src/workspace/screener.rs`; the button is in `src/ui/workspace/toolbar.rs` |

## How it runs

- `ScreenerHost::watch(ctx, want)` is called by every drawn panel each frame. It renews a 3 s
  `Lease`, starts the feed of that market if there is none (or if a thread ended), and returns the
  latest `Snapshot`. When every panel is closed the lease lapses and both threads end: no requests.
- **One feed per market** (`Spot`, `Perpetual`), each with its own `State`, so two panels on two
  markets never disturb each other, and a snapshot of one market never shows under the other. A
  feed is bound to its market for good. Panels of one market share the feed; the host merges what
  they want into the widest `Want` (UTC days if any panel measures against the UTC day, the lowest
  volume floor asked).
- **Poll.** One worker asks for the whole market's tickers every 5 s. The request is a single
  call that names no symbol; the venue never retries it (`Retry::Never`), because the feed owns
  backoff. A failure keeps the last rows on screen, puts the error in the footer and counts
  towards the backoff.
- **Pair list.** The tickers are matched against the market's pair list (`exchangeInfo`, the
  symbol picker's `Catalog`), which the screener downloads again once it is more than an hour old
  (`Catalog::get_within`), so a new listing shows within the hour rather than the picker's day.
- **Backoff** (`service::backoff`). After 1, 2, 3 and 4 or more failed polls in a row
  the wait is 30 s, 60 s, 120 s and 300 s (the cap). When the last failure was a rate limit or a
  ban (429; 418 or 403, read as `Blocked`) it is 2, 5, 15 and 30 minutes instead. A success resets
  it to 5 s. The time before which the next poll may be made is kept in the feed's `State`, which
  outlives the threads: a panel closed and reopened, or a tab switched back to, waits out what is
  left of it instead of asking at once.
- **UTC days.** While the basis is the UTC day, a pair's `DayStats` hold its day's figures (today's
  open, quote volume and trades) and its reference. Both cover the pairs whose 24 h volume is at or
  above the floor. The figures come in bulk:
  - **spot**: one round of `ticker/tradingDay` every 30 s, 100 pairs to a request
    (`tally_step`). Binance refuses a whole batch for one pair it no longer lists, which the
    hourly pair list can still hold: the batch is halved until that pair stands alone and is left
    out (about 15 requests). When both halves are refused, or on a failure of the network, a rate
    limit or a ban, the round ends and backs off on the poll's ladders. A round goes out at once
    when the basis turns to the UTC day, then every 30 s. A pair that has not traded yet today is
    left out;
  - **perpetuals**: the futures API has no calendar-day ticker, so one socket follows each pair's
    daily candle (`<pair>@kline_1d` on `/market/stream`, subscribed 200 streams to a message, at
    most 1,000 pairs; `stream_days`). What it brings is handed to the panel every 500 ms. Pairs
    join it as they reach the floor and stay until it closes, so a pair hovering at the floor does
    not subscribe and unsubscribe all day; it hangs up when the basis turns to 24 h. The transport
    reconnects with its own backoff;
  - figures of one day merge by trade count (`record`): the day's trades only grow, so the larger
    count wins, whichever source came last.
- **References.** A third worker reads each pair's previous UTC close, one klines request per pair
  (two daily candles, `day_stats` over `Binance::screener_days`, never retried by the transport):
  - once a day per pair: the close does not change, so a pair with today's reference is not asked
    again (`references_due`, busiest first). Its candle's figures are merged too;
  - at most one lookup per 250 ms (4 a second: the worker's pause sleeps in 250 ms slices);
  - none while the poll is failing, so a dead network is not hit twice;
  - a lookup that fails for the network's sake (a transport failure, a rate limit, a ban) backs
    off on the poll's ladders, and that backoff too is kept in the `State` across restarts;
  - a pair whose candles give no day, or whose lookup fails on its own account (a malformed
    answer, a refusal), rests 10 minutes and the next pair is asked, keeping what was read of it
    before; in the first 10 minutes of the UTC day a pair without a day rests only a minute, as
    Binance may not have closed the day yet by our clock;
  - `DayStats` carry their UTC day. At UTC midnight the days of the old day are dropped and the
    resting pairs are cleared, and a row shows "—" until its new day arrives: figures of another
    day are never used (`Row::new`).
- **Only the market shown is asked.** Each market's feed starts when a panel draws it and ends 3 s
  after none does, so spot costs nothing until a panel is switched to it.
- The 24 h basis needs no lookups.
- While the pointer is over the rows their order is kept between polls, so a table being read does
  not reshuffle (`keep_order`), until the pointer has not moved for ten seconds
  (`market_table::list_room`).

## Limits

- Binance's request weight: the all-symbols 24 h ticker costs **80** on spot and **40** on futures
  per poll. At one poll per 5 s that is 960 of the 6,000 spot weight a minute, and 480 of the
  2,400 futures weight. Under the UTC day a spot round costs 4 a pair, 200 a hundred pairs:
  every spot pair twice a minute is about 1,600 more. The perpetuals' socket costs no weight; with
  every perpetual above the floor it carries about 100 messages and 40 KB a second. Reference
  lookups (one klines request each, weight 2 on spot and up to 1 on futures) go out at up to 4 a
  second, once per pair a day. The pair list (`exchangeInfo`, weight 20 on
  spot and 1 on futures) is downloaded at most hourly while a panel is open. Every request is
  charged at its weight to the app's budget for its host (`Pace::Binance`), the one charts spend
  too; the feed's threads are not a lane, so they are counted and go instead of waiting.
- After a 429 or 418 the transport sends nothing to that Binance host, for the screener or a
  chart, for as long as its `Retry-After` asks (`rate_limit::HostPause`); a request made meanwhile
  fails at once. The feed moves to the longer ladder (2, 5, 15, 30 minutes) on a 429, 418 or 403,
  any other failure to the 30/60/120/300 s one; see Backoff above. A ban longer than 30 minutes is
  looked at every 30 minutes, and no request reaches Binance until its pause ends.
- Only Binance, only crypto USDT pairs; no USDC perpetuals, no stocks, no other exchanges.
- Binance's 24 h figures are a rolling window, not a calendar day. Under "UTC day" spot's volume
  and trades are up to 30 s old; the perpetuals' are live. The change uses today's open until the
  previous close is read, pair by pair, a tick away at most.

## Tests

`cargo test --lib screener` runs the model, the feed (with fake sources and a local socket), the
host and the view tests; `cargo test -p degenview-market screener` runs the Binance parsers. None
touches the network. `live_binance_screener_days_come_in_bulk` (ignored, in
`service::wiring::live_tests`) asks Binance for a spot round and opens the perpetuals' socket.

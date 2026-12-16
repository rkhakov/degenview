# Screener

A docked panel on the right of a tab (toolbar button, next to the Market Flow and watchlist
toggles) that lists every crypto dollar pair of one Binance market, **perpetuals** or **spot**,
with its price, daily change, trades and volume over 24 hours or the UTC day so far. It asks Binance only while a
panel is drawn. A tab starts with the panel closed and its choices at their defaults; only the
hidden columns are stored (below).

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
  - `UtcDay`: change against the previous UTC day's close; trades and volume since UTC midnight,
    from today's daily candle (`DayStats`, read per pair, see below). Until a pair's day is read
    its change, trades and volume show "—" and it sorts after every known figure.
  - A pair with no usable basis shows "—", never a number made from zero.
- **Highlight**: "Highlight from", default 5%, typed as `5`, `2.5` or `5%`. A change of at least
  that much either way (`stands_out`) is drawn semibold in the up or down colour on a faint wash of
  it; smaller ones are grey, so the big moves read down the column. `0` colours every move; junk
  keeps the last valid threshold. Not saved, like the floor.
- **Sort**: a click on a header sorts by that column; the change column steps through four orders:
  moved most (`|↓|`, the default), moved least, biggest gain first, biggest loss first.
  A right click on the Chg% header opens a menu with the four orders (the current one checked);
  choosing one sets it and closes the menu.
- **Volume floor**: default $50M, typed as `50M`, `1.5k`, `$2B` or a plain number. Empty and `0`
  mean no floor; junk is shown while typed and the last valid floor stays in force. It is of the
  window's volume: under `UtcDay` a pair whose day is not read yet stays while its 24 h volume
  (never less than the day's) reaches the floor. Early in the UTC day few pairs reach it.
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
| `ScreenerTicker`: one pair's 24 h ticker; `DayCandle`: a daily candle with its quote volume and trades | `crates/market-core/src/screener.rs` |
| The Binance requests: `Binance::screener_tickers(market)`, crypto USDT pairs only; `Binance::screener_days(symbol)`, a pair's two newest daily candles | `crates/market/src/binance/screener.rs` |
| Rows under a `Basis` (`Row::new`), `DayStats` (`day_stats`), filtering (`parse_volume`), the highlight (`parse_threshold`, `stands_out`), sorting (`arrange`, `keep_order`); pure | `src/model/screener/mod.rs` (tests in `tests.rs`) |
| The poll, the day lookups, backoff, the lease | `src/service/screener/mod.rs` (`ScreenerFeed`, `State`, `Snapshot`), on `service/stream` |
| Owning the feeds, merging what panels want, the per-frame snapshot | `src/host/screener/mod.rs` (`ScreenerHost`, one for the app, in `WindowEnv`) |
| The panel: a pure view that returns `ScreenerAction`s | `src/ui/screener/mod.rs` (`show`, `ScreenerState`) |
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
- **Backoff** (`service::screener::backoff`). After 1, 2, 3 and 4 or more failed polls in a row
  the wait is 30 s, 60 s, 120 s and 300 s (the cap). When the last failure was a rate limit or a
  ban (429; 418 or 403, read as `Blocked`) it is 2, 5, 15 and 30 minutes instead. A success resets
  it to 5 s. The time before which the next poll may be made is kept in the feed's `State`, which
  outlives the threads: a panel closed and reopened, or a tab switched back to, waits out what is
  left of it instead of asking at once.
- **UTC days.** While the basis is the UTC day, a second worker reads each pair's day, one klines
  request per pair (two daily candles, `binance_day` over `Binance::screener_days`, never retried
  by the transport). Its `DayStats` carry the reference (the previous UTC day's close through the
  watchlist's `day_reference`, or the day's open for a pair listed today) and today's candle's
  quote volume and trades.
  - at most one lookup per 250 ms (4 a second: the worker's pause sleeps in 250 ms slices), and
    only for pairs whose 24 h volume is at or above the floor (`days_due`): first those without a
    day, busiest first; then those read a minute or more ago (`DAY_STATS_FRESH_MS`), oldest read
    first, because the day's volume and trades grow. So under `UtcDay` they lag Binance by up to
    a minute (more when many pairs pass the floor), where the 24 h figures lag by 5 s;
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
- The 24 h basis needs no lookups.
- While the pointer is over the rows their order is kept between polls, so a table being read does
  not reshuffle (`keep_order`).

## Limits

- Binance's request weight: the all-symbols 24 h ticker costs **80** on spot and **40** on futures
  per poll. At one poll per 5 s that is 960 of the 6,000 spot weight a minute, and 480 of the
  2,400 futures weight. Reference lookups (one klines request each, weight 2 on spot and up to 1
  on futures for two candles) add up to 4 a second, and while every pair is read, about one per
  pair a minute. The pair list (`exchangeInfo`, weight 20 on
  spot and 1 on futures) is downloaded at most hourly while a panel is open.
- `Retry-After` is not read. A 429, 418 or 403 instead moves the feed to the longer ladder
  (2, 5, 15, 30 minutes), any other failure to the 30/60/120/300 s one; see Backoff above. A ban
  Binance makes longer than 30 minutes is asked into every 30 minutes until it ends.
- Only Binance, only crypto USDT pairs; no USDC perpetuals, no stocks, no other exchanges.
- Binance's 24 h figures are a rolling window, not a calendar day: "UTC day" is read pair by pair
  from daily candles, so it takes a while to fill after the panel opens or at midnight, and its
  volume and trades are up to a minute old.

## Tests

`cargo test --lib screener` runs the model, the feed (with fake fetch and lookup), the host and the
view tests; `cargo test -p degenview-market screener` runs the Binance parser. None touches the
network.

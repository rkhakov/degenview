# Screener

A docked panel on the right of a tab (toolbar button, next to the Market Flow and watchlist
toggles) that lists every crypto dollar pair of one Binance market, **perpetuals** or **spot**,
with its price, daily change, trades and volume of the last 24 hours. It asks Binance only while a
panel is drawn. A tab starts with the panel closed and its choices at their defaults; only the
hidden columns are stored (below).

- **Rows**: crypto only. Perpetuals have `contractType == "PERPETUAL"` and are quoted in USDT or
  USDC; `TRADIFI_PERPETUAL` (stock and metal perpetuals) never appears here, though it stays in the
  symbol picker. Spot pairs are quoted in USDT. A ticker with a `lastPrice` of 0, or with a missing
  or non-numeric field, is skipped. Pairs whose base is itself a dollar stablecoin (USDC, USD1,
  FDUSD, …) are left out on both markets.
- **Change**: against the price 24 hours ago (`Rolling24h`) or the previous UTC day's close
  (`UtcDay`). The default follows Settings' daily-change choice
  (`model::watchlist::daily_change::active()`). A pair with no usable basis shows "—", never a
  number made from zero.
- **Sort**: a click on a header sorts by that column; the change column steps through four orders:
  moved most (`|↓|`, the default), moved least, biggest gain first, biggest loss first.
  A right click on the Chg% header opens a menu with the four orders (the current one checked);
  choosing one sets it and closes the menu.
- **Volume floor**: default $50M, typed as `50M`, `1.5k`, `$2B` or a plain number. Empty and `0`
  mean no floor; junk is shown while typed and the last valid floor stays in force.
- **Columns**: the gear in the title row, beside the close button, opens a menu with a checked row for Price,
  Chg%, Trades and Volume (the ticker always shows). A hidden column is neither drawn nor counted in
  the panel's minimum width; sorting by it goes on. The set is one app setting,
  `screener.hiddenColumns` (`store::screener`, local to this computer), shared by every tab: the
  tab that changes it shows the change at once, and a panel reads it each time it opens (first
  shown, shown again, or its tab back in front). An unreadable value shows every column.
- **Click** a row to open it on the focused chart; its menu has add chart, open in a new tab,
  create alert and add to a watchlist, carried out as the watchlist's own actions.

## Where things live

| Piece | File |
| --- | --- |
| `ScreenerTicker`: one pair's 24 h ticker | `crates/market-core/src/screener.rs` |
| The Binance request: `Binance::screener_tickers(market)`, crypto dollar pairs only | `crates/market/src/binance/screener.rs` |
| Change maths, `Basis`, `Reference`, filtering (`parse_volume`), sorting (`arrange`, `keep_order`); pure | `src/model/screener/mod.rs` (tests in `tests.rs`) |
| The poll, the reference lookups, backoff, the lease | `src/service/screener/mod.rs` (`ScreenerFeed`, `State`, `Snapshot`), on `service/stream` |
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
  they want into the widest `Want` (UTC-day references if any panel measures against the UTC day,
  the lowest volume floor asked).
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
- **UTC-day references.** While the basis is the UTC day, a second worker fills each pair's
  reference, one klines request per pair (two daily candles) through the watchlist's
  `day_reference` (`binance_reference`, over `glance_klines`). The reference is the previous UTC
  day's close, or the day's open for a pair listed today.
  - at most one lookup per 250 ms (4 a second: the worker's pause sleeps in 250 ms slices), the
    busiest pair first (volume descending), and only for pairs at or above the volume floor;
  - none while the poll is failing, so a dead network is not hit twice;
  - a lookup that fails for the network's sake (a transport failure, a rate limit, a ban) backs
    off on the poll's ladders, and that backoff too is kept in the `State` across restarts;
  - a pair whose candles give no reference, or whose lookup fails on its own account (a malformed
    answer, a refusal), rests 10 minutes and the next pair is asked; in the first 10 minutes of
    the UTC day a pair without a reference rests only a minute, as Binance may not have closed
    the day yet by our clock;
  - a `Reference` carries its UTC day. At UTC midnight the references of the old day are dropped
    and the resting pairs are cleared, and a row shows "—" until its new reference arrives: a
    reference of another day is never used (`change_percent`).
- The 24 h basis needs no lookups.
- While the pointer is over the rows their order is kept between polls, so a table being read does
  not reshuffle (`keep_order`).

## Limits

- Binance's request weight: the all-symbols 24 h ticker costs **80** on spot and **40** on futures
  per poll. At one poll per 5 s that is 960 of the 6,000 spot weight a minute, and 480 of the
  2,400 futures weight. Reference lookups (one klines request each, weight 2 on spot and up to 1
  on futures for two candles) add up to 4 a second. The pair list (`exchangeInfo`, weight 20 on
  spot and 1 on futures) is downloaded at most hourly while a panel is open.
- `Retry-After` is not read. A 429, 418 or 403 instead moves the feed to the longer ladder
  (2, 5, 15, 30 minutes), any other failure to the 30/60/120/300 s one; see Backoff above. A ban
  Binance makes longer than 30 minutes is asked into every 30 minutes until it ends.
- Only Binance, only crypto dollar pairs; no stocks, no other exchanges.
- Binance's 24 h figures are a rolling window, not a calendar day: "UTC day" is the previous
  close, looked up pair by pair, so it takes a while to fill after the panel opens or at midnight.

## Tests

`cargo test --lib screener` runs the model, the feed (with fake fetch and lookup), the host and the
view tests; `cargo test -p degenview-market screener` runs the Binance parser. None touches the
network.

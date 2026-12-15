# Screener

A docked panel on the right of a tab (toolbar button, next to the Market Flow and watchlist
toggles) that lists every crypto dollar pair of one Binance market, **perpetuals** or **spot**,
with its price, daily change, trades and volume of the last 24 hours. It asks Binance only while a
panel is drawn. Nothing is stored: a tab starts with the panel closed and its choices at their
defaults.

- **Rows**: crypto only. Perpetuals have `contractType == "PERPETUAL"` and are quoted in USDT or
  USDC; `TRADIFI_PERPETUAL` (stock and metal perpetuals) never appears here, though it stays in the
  symbol picker. Spot pairs are quoted in USDT. A ticker with a `lastPrice` of 0, or with a missing
  or non-numeric field, is skipped.
- **Change**: against the price 24 hours ago (`Rolling24h`) or the previous UTC day's close
  (`UtcDay`). The default follows Settings' daily-change choice
  (`model::watchlist::daily_change::active()`). A pair with no usable basis shows "—", never a
  number made from zero.
- **Sort**: a click on a header sorts by that column; the change column steps through four orders:
  moved most (`|↓|`, the default), moved least, biggest gain first, biggest loss first.
- **Volume floor**: default $50M, typed as `50M`, `1.5k`, `$2B` or a plain number. Empty and `0`
  mean no floor; junk is shown while typed and the last valid floor stays in force.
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
- **Backoff.** After 1, 2, 3 and 4 or more failed polls in a row the wait is 30 s, 60 s, 120 s and
  300 s (the cap); a success resets it to 5 s (`service::screener::backoff`).
- **UTC-day references.** While the basis is the UTC day, a second worker fills each pair's
  previous UTC day's close, one daily-candle lookup per pair through the watchlist's
  `day_reference` (`binance_reference`, over `glance_klines`):
  - at most one lookup per 200 ms (about 5 a second), the busiest pair first (volume
    descending), and only for pairs at or above the volume floor;
  - none while the poll is failing (`failures > 0`), so a dead network is not hit twice;
  - a failed lookup backs off on the same 30/60/120/300 s ladder;
  - a pair whose candles give no reference rests 10 minutes before it is asked again;
  - a `Reference` carries its UTC day. At UTC midnight the references of the old day are dropped
    and the rest cleared, and a row shows "—" until its new reference arrives: a reference of
    another day is never used (`change_percent`).
- The 24 h basis needs no lookups.
- While the pointer is over the rows their order is kept between polls, so a table being read does
  not reshuffle (`keep_order`).

## Limits

- Binance's request weight: the all-symbols 24 h ticker costs **80** on spot and **40** on futures
  per poll. At one poll per 5 s that is 960 of the 6,000 spot weight a minute, and 480 of the
  2,400 futures weight. Reference lookups (one daily candle each) add to this. A 429 or 418 backs
  the feed off as any failure.
- Only Binance, only crypto dollar pairs; no stocks, no other exchanges.
- Binance's 24 h figures are a rolling window, not a calendar day: "UTC day" is the previous
  close, looked up pair by pair, so it takes a while to fill after the panel opens or at midnight.

## Tests

`cargo test --lib screener` runs the model, the feed (with fake fetch and lookup), the host and the
view tests; `cargo test -p degenview-market screener` runs the Binance parser. None touches the
network.

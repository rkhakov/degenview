# Order book walls

A wall is an order resting in a market's book that is far larger than the others near the price
(«плотность» in Russian). DegenView looks for them on Binance, perpetuals and spot, for pairs
quoted in dollars, and shows them in two places that share one feed and one definition:

- **the panel** (toolbar button left of the screener's): every wall of the markets that trade most,
  as a table;
- **the chart**: the walls of its own market as lines. Off by default, set chart by chart.

## What counts as a wall

A size alone says little: a million dollars is nothing on BTC and everything on a small coin.
`market_core::walls::WallBook` gives each order a **strength**: how many times the usual large order
of its side of the book it is. The usual one is the average of the 6th to the 25th largest orders
within `SPAN_PERCENT` (5%) of the price; the first five are left out, being what is looked for. A
comparison with every level would say as little as the size, as a fine tick spreads small orders over
thousands of levels.

`model::walls::Threshold` holds the four limits, typed the same way in the panel and on a chart's
settings page (`ui::walls::Limit`):

| Limit | Default | |
| --- | --- | --- |
| Min. size | $100K | `100K`, `1.5M`, `0` for all |
| Min. strength | ×3 | |
| Within | 3% | of the price; 5% at most, which is as far as a book is kept |
| Min. age | 1 min | About a third of the walls of perpetuals are quotes that follow the price and stand for seconds. Without them the list changes half as often |

- **Age.** `Since::Placed` is known exactly: the order appeared where every order was known.
  `Since::Seen` already stood when its book was first read, so it is older than can be told: its age
  reads `12m+` and passes any age limit. An order that shrinks keeps its age; one that more than
  doubles counts as a new one.
- **Holding on.** A size and a strength move with every order placed around a wall. One already
  shown stays until it is under 70% of either limit or past 110% of the distance
  (`MarketWalls::over`), which almost halves the comings and goings.
- **Eaten in** is the order's worth divided by what the market trades in a minute, averaged over
  24 hours.

What a wall is not: a promise. Orders are pulled as the price nears them, and a large one can be
split over levels or hidden (iceberg), which the public book does not tell.

## The panel

`ui/walls` is a pure view over a snapshot; `workspace/walls.rs` docks it and carries out its
actions; its table, title row and typed fields are `ui/market_table`, shared with the screener.

- Futures or Spot; All, Bids or Asks; the four limits; and the 24 h volume a market is looked
  through from (default $20M, at most 200 markets, busiest first).
- Columns: price (in the side's colour), signed distance, size, strength, eaten in, age. The gear
  hides any of them. A click on a title sorts; the strongest come first by default.
- **Under the pointer rows hold still**: each keeps its place, one whose wall is gone is dimmed
  instead of closing the gap, and new ones go last (`hold`). Ten seconds after the pointer last
  moved the table goes on without it: one left lying there would fill it with dimmed rows.
- **A click** opens the market on the focused chart as a watchlist's row does, switches that chart's
  walls on and gives it the panel's limits: with others the wall clicked could be missing there. The
  row's menu is the watchlist's (add chart, new tab, alert, add to a list).
- The footer counts the walls and the books read so far; an error of the exchange takes the count's
  place while the last rows stay.
- The filters, sort and hidden columns are one `setting`, `walls.filters` (`store::walls`), local
  to this computer. A new tab starts with the last chosen; an open one keeps its own.

## On a chart

- **Switching it**: "Order Book Walls" in the chart's right-click menu, or the Walls page of its
  settings, both offered only where `model::walls::market_of` names a book. The page also sets the
  limits, whether sizes are written, and a colour for each side (the theme's by default).
- The settings are `ChartCanvas::walls` (`WallLines`), so they are saved with the chart and travel
  with templates; a chart that never changed them writes nothing.
- **Drawing** (`ui/chart/card/walls.rs`): a line at the price, under the bars, from when the order
  was first seen, at least 50 points long. It is 1 point thick at ×3 and 4 at ×12, and ends at its
  size, which stands at the edge, in the margin past the newest bar, and left of the arrow of an
  alert at that price. Of two sizes that would overlap only the larger is written, and both lines
  end before it. A plate to break the lines with would hide the bars where that margin is narrow.
  The pointer on a size shows everything the panel's columns say.
- **The price scale never moves for a wall.** The nearest one beyond the prices on show, or so near
  the edge that it would cut the size, is named at the top or the bottom of the plot
  (`↑ 110,000 · $6.30M`).
- While the book is being read, or when it cannot be, the chart says so in the plot's top right
  corner: a book of a fine tick (BTC's) takes a minute.
- A replay draws none: the book of that time is not known. Pictures of the chart have the walls, but
  not that note.
- `workspace::walls::feed` hands each card its book every frame. A chart that shows none asks for
  none, so it costs no request.

## How the books are read

`service/walls` runs one feed per kind of market, owned by `host/walls` and started by the first
viewer. Panels say what volume to scan from, charts name their pair (`Want`); a chart opened from
the panel finds its book already read. Four threads share a lease of `KEPT_FOR` (2 minutes: reading
the books again costs a minute and a share of Binance's budget, so a look at another tab must not
close them):

1. `poll`: the 24 h tickers, every 60 s: what trades, and how much;
2. `keep`: every second, chooses the books to follow, looks through each and publishes a `Snapshot`.
   A volume floor counts only after a second, so typing `50M` does not open the books for `5`;
3. `read_books`: a snapshot of each book over REST, charts' pairs first, then the busiest. A book
   whose first reading does not reach 5% is read deeper once every book has had its first;
4. `follow`: one socket for all of them (`<pair>@depth@500ms` on perpetuals, `<pair>@depth` on spot).

- **Budget.** Reading is paced to at most 3/8 of Binance's request weight a minute, the rest is left
  to charts and the screener. Of the 63 perpetuals above $20M on 2026-12-24, 41 were read 45 s
  after the panel opened and 58 after 75 s. A transport failure backs off for 30 s to 5 minutes, a
  rate limit or a ban for 2 to 30 minutes (`service/backoff.rs`, shared with the screener), and the
  wait outlives the feed. A pair the exchange refuses rests ten minutes and holds up no other.
- **Settling.** Binance serves at most 1,000 levels a side of a perpetual, which on a finely ticked
  book ends long before 5%. The levels past it are learnt as they change, and the strengths are
  overstated until then: such a book counts as read after a minute (`WallBook::is_settled`).
- A reconnection makes every book be read again; an order that still stands keeps its age.

## Adding an exchange

1. Implement `venue::walls::WallSource` for it in `crates/market` (tickers, snapshots with their
   cost, the socket, its messages) next to `binance/walls.rs`.
2. Name its markets in `model::walls::market_of`, the one place that says which charts have walls.
3. Key the feeds of `host/walls` by exchange too, and give the panel a switch for it.

## Limits

- Dollar quotes only (USDT, USDC, FDUSD…): a size in bitcoin would not compare.
- One order per price level: a book does not tell one order of a million from ten of a hundred
  thousand at the same price.
- What stood before the app looked is not known, so a fresh feed shows walls without a true age.

## Checking it

`cargo test -p degenview-market-core walls`, `cargo test -p degenview-market walls` and
`cargo test -p degenview --lib walls`. The live books: `cargo test -p degenview --lib
service::wiring::live_tests::live_binance_walls -- --ignored`. Pictures:
`DEGENVIEW_GALLERY_DIR=<dir> cargo test -p degenview --lib walls -- --ignored gallery`.

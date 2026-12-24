//! The walls panel: the orders far larger than the others near the price, in the books of the
//! markets that trade most, as a table. Drawn from a snapshot; `host::walls` reads the books.

#[cfg(test)]
mod tests;

use crate::i18n::{tr, tr_c, tr_n};
use crate::model::chart::price_format::{PriceFormat, SmallPrices};
use crate::model::screener::{parse_threshold, parse_volume, volume_text};
use crate::model::walls::{
    Column, Filters, Key, Progress, Row, Sides, Sort, Threshold, arrange, hold, progress,
};
use crate::model::watchlist::{Watchlist, WatchlistInstrument};
use crate::service::provider_message;
use crate::service::walls::Snapshot;
use crate::ui::icons::Icon;
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, size};
use crate::ui::market_flow::usd;
use crate::ui::market_table::{self, Columns, Figures, LabelledField, paint_figure, paint_name};
use crate::ui::theme;
use crate::ui::watchlist::sidebar::WatchlistAction;
use degenview_market_core::DataSource;
use degenview_market_core::depth::{Price, Side};
use degenview_market_core::exchange::Market;
use degenview_market_core::walls::{SPAN_PERCENT, Since, Wall};
use eframe::egui::{Color32, Galley, Id, Rect, Ui, vec2};
use std::collections::HashSet;
use std::sync::Arc;

pub struct WallsState {
    pub filters: Filters,
    texts: [String; Field::ALL.len()],
    /// What was drawn last: rows keep their places under the pointer, and a wall on show stays
    /// until it is well under the limits.
    rows: Vec<Row>,
    id: Id,
    scroll_to_top: bool,
}

impl WallsState {
    pub fn new(filters: Filters, id: Id) -> Self {
        Self {
            texts: Field::ALL.map(|field| field.text(&filters)),
            filters,
            rows: Vec::new(),
            id,
            scroll_to_top: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum WallsAction {
    Close,
    /// Show this market, and on its chart the walls the panel lists.
    Open(WatchlistInstrument, Threshold),
    /// What a row's menu was asked for.
    Market(WatchlistAction),
    SetFilters(Filters),
}

pub fn show(
    ui: &mut Ui,
    state: &mut WallsState,
    snapshot: &Snapshot,
    lists: &[Watchlist],
    now_ms: i64,
) -> Vec<WallsAction> {
    let mut actions = Vec::new();
    let before = state.filters.clone();
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let closed = market_table::title_row(
        ui,
        tr!("Order Book Walls"),
        tr!("Close order book walls"),
        |ui| {
            let hidden = &mut state.filters.hidden;
            market_table::columns_button(ui, state.id, Column::HIDEABLE, title, hidden);
        },
    );
    if closed {
        actions.push(WallsAction::Close);
    }
    market_table::controls(ui, |ui| controls(ui, state));
    kit::panel_divider(ui);
    let columns = columns(ui, &state.filters.hidden);
    column_header(ui, state, &columns);
    let changed = state.filters != before;
    if changed {
        actions.push(WallsAction::SetFilters(state.filters.clone()));
        state.scroll_to_top = true;
    }

    // A new filter is applied to the letter; what the last one showed has no say in it.
    let shown: HashSet<Key> = if changed {
        HashSet::new()
    } else {
        let standing = state.rows.iter().filter(|row| !row.gone);
        standing.map(Row::key).collect()
    };
    let rows = arrange(&snapshot.markets, &state.filters, &shown, now_ms);
    let progress = progress(&snapshot.markets, &state.filters);
    let footer = footer_galley(ui, snapshot, progress, rows.len());
    let (list, holding) = market_table::list_room(ui, footer.as_ref());
    state.rows = if holding && !changed {
        hold(&state.rows, rows)
    } else {
        rows
    };

    if state.rows.is_empty() {
        nothing_to_list(ui, list, snapshot, progress, state.filters.min_volume);
    } else {
        let to_top = std::mem::take(&mut state.scroll_to_top);
        market_table::rows(ui, state.id, list, to_top, state.rows.len(), |ui, at| {
            actions.extend(table_row(ui, state, at, &columns, lists, now_ms));
        });
    }
    if let Some(galley) = footer {
        market_table::footer(ui, galley);
    }
    actions
}

/// Why there is no row, in place of them.
fn nothing_to_list(ui: &Ui, list: Rect, snapshot: &Snapshot, progress: Progress, min_volume: f64) {
    let scans = snapshot.scanned.is_some_and(|floor| floor <= min_volume);
    match &snapshot.error {
        Some(error) if progress.read == 0 => kit::empty_state(
            ui,
            list,
            Icon::XmarkOctagonFill,
            tr!("Markets unavailable"),
            &provider_message::message(error),
        ),
        _ if !scans => kit::loading::message(ui, list, tr!("Loading…")),
        _ if progress.of == 0 => kit::empty_state(
            ui,
            list,
            Icon::Filter,
            tr!("No markets above this volume"),
            tr!("Lower the minimum volume to see more."),
        ),
        _ if progress.read < progress.of => {
            kit::loading::message(ui, list, tr!("Reading order books…"));
        }
        _ => kit::empty_state(
            ui,
            list,
            Icon::Walls,
            tr!("No walls right now"),
            tr!("Lower the size or the strength, or look further from the price."),
        ),
    }
}

/// The limits of a [`Threshold`], as they are typed.
#[derive(Clone, Copy, Debug)]
pub enum Limit {
    Size,
    Strength,
    Within,
    Age,
}

impl Limit {
    pub const ALL: [Self; 4] = [Self::Size, Self::Strength, Self::Within, Self::Age];

    /// Its name, the widest it reads and what it leaves out.
    pub fn describe(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Size => (
                tr_c!("walls filter, smallest order", "Min. size"),
                "999.5K",
                tr!("Hides smaller orders, in dollars. Write 100K, 1.5M, or 0 for all."),
            ),
            Self::Strength => (
                tr_c!("walls filter, times the usual order", "Min. strength"),
                "×12.5",
                tr!(
                    "Hides orders less than this many times the usual large order of their side of the book."
                ),
            ),
            Self::Within => (
                tr_c!("walls filter, distance from the price", "Within"),
                "2.5%",
                tr!("Hides orders further than this from the price, 5% at most."),
            ),
            Self::Age => (
                tr_c!("walls filter, minutes an order has stood", "Min. age, min"),
                "88.5",
                tr!(
                    "Hides orders placed less than this many minutes ago: most of those are quotes that follow the price. Write 0 to see every order at once."
                ),
            ),
        }
    }

    pub fn of(self, threshold: &mut Threshold) -> &mut f64 {
        match self {
            Self::Size => &mut threshold.size,
            Self::Strength => &mut threshold.strength,
            Self::Within => &mut threshold.within,
            Self::Age => &mut threshold.minutes,
        }
    }

    pub fn text(self, threshold: &Threshold) -> String {
        match self {
            Self::Size => volume_text(threshold.size),
            Self::Strength => format!("×{}", threshold.strength),
            Self::Within => format!("{}%", threshold.within),
            Self::Age => threshold.minutes.to_string(),
        }
    }

    /// `None` for what is not a number, which leaves the limit as it was.
    pub fn parse(self, text: &str) -> Option<f64> {
        // A decimal comma reads as the point, so "1,5M" works where it is written so.
        let text = text.replace(',', ".");
        match self {
            Self::Size => parse_volume(&text),
            Self::Strength => parse_threshold(text.trim().trim_matches(['×', 'x', 'X'])),
            Self::Within => {
                parse_threshold(&text).map(|percent| percent.min(f64::from(SPAN_PERCENT)))
            }
            Self::Age => parse_threshold(&text),
        }
    }
}

/// The panel's filters that are typed.
#[derive(Clone, Copy, Debug)]
enum Field {
    Limit(Limit),
    Volume,
}

impl Field {
    const ALL: [Self; 5] = [
        Self::Limit(Limit::Size),
        Self::Limit(Limit::Strength),
        Self::Limit(Limit::Within),
        Self::Limit(Limit::Age),
        Self::Volume,
    ];

    fn id(self, panel: Id) -> Id {
        panel.with("field").with(format!("{self:?}"))
    }

    fn describe(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Limit(limit) => limit.describe(),
            Self::Volume => (
                tr!("Min. volume"),
                "999.5M",
                tr!(
                    "Reads the books of markets that traded at least this much over 24 hours, in dollars, up to 200 of them. A lower volume takes longer to read."
                ),
            ),
        }
    }

    fn of(self, filters: &mut Filters) -> &mut f64 {
        match self {
            Self::Limit(limit) => limit.of(&mut filters.threshold),
            Self::Volume => &mut filters.min_volume,
        }
    }

    fn text(self, filters: &Filters) -> String {
        match self {
            Self::Limit(limit) => limit.text(&filters.threshold),
            Self::Volume => volume_text(filters.min_volume),
        }
    }

    fn parse(self, text: &str) -> Option<f64> {
        match self {
            Self::Limit(limit) => limit.parse(text),
            Self::Volume => parse_volume(&text.replace(',', ".")),
        }
    }
}

fn controls(ui: &mut Ui, state: &mut WallsState) {
    let filters = &mut state.filters;
    let markets = [
        kit::Segment::new(Market::Perpetual, tr!("Futures")),
        kit::Segment::new(Market::Spot, tr!("Spot")),
    ];
    let id = state.id.with("market");
    if let Some(market) = kit::segments(ui, id, &markets, filters.market, true) {
        filters.market = market;
    }
    let sides = [
        kit::Segment::new(Sides::Both, tr_c!("walls, both sides of the book", "All")),
        kit::Segment::new(Sides::Bids, tr!("Bids")),
        kit::Segment::new(Sides::Asks, tr!("Asks")),
    ];
    let id = state.id.with("sides");
    if let Some(sides) = kit::segments(ui, id, &sides, filters.sides, true) {
        filters.sides = sides;
    }
    for (field, text) in Field::ALL.into_iter().zip(&mut state.texts) {
        let (label, sample, tooltip) = field.describe();
        let labelled = LabelledField {
            id: field.id(state.id),
            label,
            sample,
            hint: "0",
            tooltip,
        };
        if labelled.show(ui, text)
            && let Some(value) = field.parse(text)
        {
            *field.of(filters) = value;
        }
    }
}

pub fn minimum_width(ui: &Ui, hidden: &[Column]) -> f32 {
    columns(ui, hidden).minimum_width()
}

fn columns(ui: &Ui, hidden: &[Column]) -> Columns<Column> {
    let figures = |column: Column| {
        let minutes = || tr!("{minutes}m", minutes = 88);
        let (sample, weight) = match column {
            Column::Price | Column::Symbol => ("0.00000888".into(), MEDIUM),
            Column::Distance => ("+8.88%".into(), REGULAR),
            Column::Size => ("$88.88M".into(), SEMIBOLD),
            Column::Strength => ("×88.8".into(), REGULAR),
            Column::Minutes => (minutes(), REGULAR),
            Column::Age => (minutes() + "+", REGULAR),
        };
        Figures {
            title: title(column),
            mark: "↓",
            sample,
            weight,
        }
    };
    let shown = Column::HIDEABLE
        .into_iter()
        .filter(|column| !hidden.contains(column));
    Columns::measure(ui, shown.map(|column| (column, figures(column))))
}

fn title(column: Column) -> &'static str {
    match column {
        Column::Symbol => tr!("Symbol"),
        Column::Price => tr!("Price"),
        Column::Distance => tr_c!("walls column, distance from the price", "Dist."),
        Column::Size => tr_c!("walls column, worth in dollars", "Size"),
        Column::Strength => tr_c!("walls column, times the usual order", "Strength"),
        Column::Minutes => tr_c!("walls column, time to trade through it", "Eaten in"),
        Column::Age => tr_c!("walls column, how long it has stood", "Age"),
    }
}

fn explained(column: Column) -> Option<&'static str> {
    match column {
        Column::Symbol | Column::Price => None,
        Column::Distance => Some(tr!(
            "How far the order is from the price: below it for a bid, above it for an ask."
        )),
        Column::Size => Some(tr!("What the order is worth, in dollars.")),
        Column::Strength => Some(tr!(
            "How many times the usual large order of its side of the book."
        )),
        Column::Minutes => Some(tr!(
            "How long the market takes to trade as much, at its average pace of the last 24 hours."
        )),
        Column::Age => Some(tr!(
            "How long the order has stood. With a plus it already stood when its book was first read, so it is older."
        )),
    }
}

fn column_header(ui: &mut Ui, state: &mut WallsState, columns: &Columns<Column>) {
    let sort = state.filters.sort;
    let titles = market_table::column_header(ui, state.id, Column::Symbol, columns, |column| {
        (title(column), sort_mark(sort, column))
    });
    for (column, response) in titles {
        let response = match explained(column) {
            Some(text) => response.on_hover_text(text),
            None => response,
        };
        if response.clicked() {
            state.filters.sort = sort.clicked(column);
        }
    }
}

fn sort_mark(sort: Sort, column: Column) -> Option<&'static str> {
    (sort.column == column).then_some(if sort.descending { "↓" } else { "↑" })
}

fn row_id(panel: Id, key: &Key) -> Id {
    panel.with("row").with(key)
}

fn table_row(
    ui: &mut Ui,
    state: &WallsState,
    at: usize,
    columns: &Columns<Column>,
    lists: &[Watchlist],
    now_ms: i64,
) -> Option<WallsAction> {
    let row = &state.rows[at];
    let (rect, response) = market_table::row(ui, row_id(state.id, &row.key()), &row.symbol);
    if ui.is_rect_visible(rect) {
        paint_row(ui, rect, row, columns, now_ms);
    }
    let item = WatchlistInstrument::from_market(DataSource::Binance, &row.symbol, &row.symbol);
    let picked = market_table::row_menu(ui, &response, &item, lists);
    if response.clicked() {
        return Some(WallsAction::Open(item, state.filters.threshold));
    }
    picked.map(WallsAction::Market)
}

/// The colour of a side, as an order book prints its prices.
pub fn side_color(side: Side) -> Color32 {
    match side {
        Side::Bid => theme::up(),
        Side::Ask => theme::down(),
    }
}

/// A wall's price to the last digit it was placed at.
pub fn price_text(price: Price) -> String {
    PriceFormat {
        decimals: Some(price.decimals()),
        small: SmallPrices::Decimals,
        in_units: false,
    }
    .format(price.as_f64())
}

/// `45s`, `12m`, `3h` or `2d`: whole units, as an age needs no more.
fn span_text(ms: i64) -> String {
    let seconds = ms.max(0) / 1_000;
    match seconds {
        0..60 => tr!("{seconds}s", seconds = seconds),
        60..3_600 => tr!("{minutes}m", minutes = seconds / 60),
        3_600..86_400 => tr!("{hours}h", hours = seconds / 3_600),
        _ => tr!("{days}d", days = seconds / 86_400),
    }
}

/// What `column` says of a wall worth `minutes` of its market's trading.
fn figure(column: Column, wall: &Wall, minutes: Option<f64>, now_ms: i64) -> String {
    match column {
        Column::Symbol | Column::Price => price_text(wall.price),
        Column::Distance => {
            let sign = match wall.side {
                Side::Bid => '-',
                Side::Ask => '+',
            };
            format!("{sign}{:.2}%", wall.distance)
        }
        Column::Size => usd(wall.notional),
        Column::Strength => format!("×{:.1}", wall.strength),
        Column::Minutes => minutes.map_or_else(
            || "—".to_owned(),
            |minutes| span_text((minutes * 60_000.0) as i64),
        ),
        Column::Age => {
            let age = span_text(now_ms - wall.since.ms());
            match wall.since {
                Since::Placed(_) => age,
                // It stood before its book was read.
                Since::Seen(_) => format!("{age}+"),
            }
        }
    }
}

/// All the panel's columns say of a wall, a line each.
pub fn details(wall: &Wall, minutes: Option<f64>, now_ms: i64) -> String {
    Column::HIDEABLE
        .map(|column| {
            let figure = figure(column, wall, minutes, now_ms);
            format!("{} {figure}", title(column))
        })
        .join("\n")
}

fn paint_row(ui: &Ui, rect: Rect, row: &Row, columns: &Columns<Column>, now_ms: i64) {
    let painter = ui.painter_at(rect);
    let (edges, name_end) = columns.edges(rect);
    let ink = |color: Color32| {
        if row.gone {
            theme::text_tertiary()
        } else {
            color
        }
    };
    let (primary, secondary) = (theme::text_primary(), theme::text_secondary());
    for (column, width, right) in edges {
        let (color, weight) = match column {
            Column::Symbol | Column::Price => (side_color(row.wall.side), MEDIUM),
            Column::Size => (primary, SEMIBOLD),
            Column::Strength => (primary, REGULAR),
            Column::Distance | Column::Minutes | Column::Age => (secondary, REGULAR),
        };
        let text = figure(column, &row.wall, row.minutes, now_ms);
        let galley = kit::digits(ui, &text, size::BODY, weight, ink(color), width);
        paint_figure(&painter, rect, right, galley);
    }
    paint_name(ui, rect, name_end, &row.symbol, &row.base, ink(primary));
}

fn footer_galley(
    ui: &Ui,
    snapshot: &Snapshot,
    progress: Progress,
    count: usize,
) -> Option<Arc<Galley>> {
    if progress.of == 0 {
        return None;
    }
    let first = match &snapshot.error {
        Some(error) => (provider_message::message(error), kit::ORANGE),
        None => (
            tr_n!(count, "{count} wall", "{count} walls"),
            theme::text_secondary(),
        ),
    };
    let read = tr!(
        "{read} of {all} order books read",
        read = progress.read,
        all = progress.of
    );
    let faint = theme::text_tertiary();
    let parts = [first, (" · ".to_owned(), faint), (read, faint)];
    Some(market_table::footer_galley(ui, &parts))
}

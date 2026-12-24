#[cfg(test)]
mod tests;

use crate::i18n::{tr, tr_c, tr_n};
use crate::model::screener::{
    Basis, ChangeSort, Column, Filters, Row, Sort, arrange, keep_order, parse_threshold,
    parse_volume, stands_out, volume_text,
};
use crate::model::watchlist::quote::{compact_number, market_price_text};
use crate::model::watchlist::{Watchlist, WatchlistInstrument};
use crate::service::provider_message;
use crate::service::screener::Snapshot;
use crate::ui::icons::Icon;
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, size};
use crate::ui::market_table::{
    self, Columns, Figures, LabelledField, ROW_HEIGHT, paint_figure, paint_name,
};
use crate::ui::theme;
use crate::ui::watchlist::sidebar::WatchlistAction;
use degenview_market_core::DataSource;
use degenview_market_core::exchange::Market;
use degenview_market_core::screener::ScreenerTicker;
use eframe::egui::{self, Color32, Galley, Id, Rect, Ui, pos2, vec2};
use std::sync::Arc;

const PRICE_SAMPLE: &str = "888,888.88";
const CHANGE_SAMPLE: &str = "+888.88%";
const COUNT_SAMPLE: &str = "888.88M";
const VOLUME_FIELD_SAMPLE: &str = "999.5M";
const HIGHLIGHT_FIELD_SAMPLE: &str = "12.5%";

pub struct ScreenerState {
    pub filters: Filters,
    volume_text: String,
    highlight_text: String,
    pub hidden: Vec<Column>,
    order: Vec<String>,
    id: Id,
    /// Applied when the list is next drawn, which may be frames later while the other market's
    /// rows load.
    scroll_to_top: bool,
}

impl ScreenerState {
    pub fn new(filters: Filters) -> Self {
        Self {
            filters,
            volume_text: volume_text(filters.min_volume),
            highlight_text: format!("{}%", filters.highlight),
            hidden: Vec::new(),
            order: Vec::new(),
            id: Id::unique("screener"),
            scroll_to_top: false,
        }
    }

    pub fn with_id(self, id: Id) -> Self {
        Self { id, ..self }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ScreenerAction {
    Close,
    /// What a row was asked for.
    Market(WatchlistAction),
    SetHiddenColumns(Vec<Column>),
    SetFilters(Filters),
}

pub fn instrument(ticker: &ScreenerTicker) -> WatchlistInstrument {
    WatchlistInstrument::from_market(DataSource::Binance, &ticker.symbol, &ticker.symbol)
}

fn row_id(panel: Id, symbol: &str) -> Id {
    panel.with("row").with(symbol)
}

fn volume_field_id(panel: Id) -> Id {
    panel.with("min-volume")
}

fn highlight_field_id(panel: Id) -> Id {
    panel.with("highlight")
}

pub fn show(
    ui: &mut Ui,
    state: &mut ScreenerState,
    snapshot: &Snapshot,
    lists: &[Watchlist],
    today: i64,
) -> Vec<ScreenerAction> {
    let mut actions = Vec::new();
    let before = state.filters;
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let closed = market_table::title_row(ui, tr!("Screener"), tr!("Close screener"), |ui| {
        let id = state.id;
        if market_table::columns_button(ui, id, Column::HIDEABLE, title, &mut state.hidden) {
            actions.push(ScreenerAction::SetHiddenColumns(state.hidden.clone()));
        }
    });
    if closed {
        actions.push(ScreenerAction::Close);
    }
    let mut changed = market_table::controls(ui, |ui| controls(ui, state));
    kit::panel_divider(ui);

    let columns = columns(ui, &state.hidden);
    changed |= column_header(ui, state, &columns);
    state.scroll_to_top |= changed;
    if state.filters != before {
        actions.push(ScreenerAction::SetFilters(state.filters));
    }

    // Tickers of the market the panel showed before stay out until the new market's arrive.
    let current = snapshot.market == state.filters.market;
    let tickers: &[ScreenerTicker] = if current { &snapshot.tickers } else { &[] };
    let rows = arrange(
        tickers,
        state.filters.basis,
        &snapshot.days,
        today,
        state.filters.min_volume,
        state.filters.sort,
    );

    let footer = footer_galley(ui, snapshot, current, rows.len());
    let (list, holding) = market_table::list_room(ui, footer.as_ref());
    let rows = if holding && !changed {
        keep_order(&state.order, rows)
    } else {
        rows
    };
    state.order = rows.iter().map(|row| row.ticker.symbol.clone()).collect();

    if !current || (snapshot.loading && tickers.is_empty()) {
        kit::loading::message(ui, list, tr!("Loading…"));
    } else if tickers.is_empty()
        && let Some(error) = &snapshot.error
    {
        kit::empty_state(
            ui,
            list,
            Icon::XmarkOctagonFill,
            tr!("Markets unavailable"),
            &provider_message::message(error),
        );
    } else if rows.is_empty() {
        kit::empty_state(
            ui,
            list,
            Icon::Filter,
            tr!("No markets above this volume"),
            tr!("Lower the minimum volume to see more."),
        );
    } else {
        let to_top = std::mem::take(&mut state.scroll_to_top);
        market_table::rows(ui, state.id, list, to_top, rows.len(), |ui, at| {
            let action = table_row(ui, state, &rows[at], &columns, lists);
            actions.extend(action.map(ScreenerAction::Market));
        });
    }

    if let Some(galley) = footer {
        market_table::footer(ui, galley);
    }
    actions
}

fn controls(ui: &mut Ui, state: &mut ScreenerState) -> bool {
    let mut changed = false;
    let markets = [
        kit::Segment::new(Market::Perpetual, tr!("Futures")),
        kit::Segment::new(Market::Spot, tr!("Spot")),
    ];
    let id = state.id.with("market");
    let shown = state.filters.market;
    if let Some(market) = kit::segments(ui, id, &markets, shown, true) {
        changed |= market != shown;
        state.filters.market = market;
    }
    let bases = [
        kit::Segment::new(Basis::Rolling24h, tr!("24h")),
        kit::Segment::new(Basis::UtcDay, tr!("UTC day")),
    ];
    let id = state.id.with("basis");
    let shown = state.filters.basis;
    if let Some(basis) = kit::segments(ui, id, &bases, shown, true) {
        changed |= basis != shown;
        state.filters.basis = basis;
    }
    changed |= volume_floor(ui, state);
    highlight_threshold(ui, state);
    changed
}

fn volume_floor(ui: &mut Ui, state: &mut ScreenerState) -> bool {
    let hint = match state.filters.basis {
        Basis::Rolling24h => tr!(
            "Hides markets that traded less over 24 hours, in dollars. Write 50M, 1.5B, or 0 for all."
        ),
        Basis::UtcDay => tr!(
            "Hides markets that traded less since UTC midnight, in dollars. Write 50M, 1.5B, or 0 for all."
        ),
    };
    let field = LabelledField {
        id: volume_field_id(state.id),
        label: tr!("Min. volume"),
        sample: VOLUME_FIELD_SAMPLE,
        hint: "0",
        tooltip: hint,
    };
    if !field.show(ui, &mut state.volume_text) {
        return false;
    }
    // A decimal comma reads as the point, so "1,5M" works where it is written so.
    let Some(floor) = parse_volume(&state.volume_text.replace(',', ".")) else {
        return false;
    };
    let changed = floor != state.filters.min_volume;
    state.filters.min_volume = floor;
    changed
}

fn highlight_threshold(ui: &mut Ui, state: &mut ScreenerState) {
    let field = LabelledField {
        id: highlight_field_id(state.id),
        label: tr_c!("screener, colour moves of at least", "Highlight from"),
        sample: HIGHLIGHT_FIELD_SAMPLE,
        hint: "0",
        tooltip: tr!(
            "Colours moves of at least this many percent either way; smaller ones stay grey. Write 0 to colour every move."
        ),
    };
    if field.show(ui, &mut state.highlight_text)
        && let Some(threshold) = parse_threshold(&state.highlight_text.replace(',', "."))
    {
        state.filters.highlight = threshold;
    }
}

pub fn minimum_width(ui: &Ui, hidden: &[Column]) -> f32 {
    columns(ui, hidden).minimum_width()
}

fn columns(ui: &Ui, hidden: &[Column]) -> Columns<Column> {
    let figures = |column: Column| {
        let (mark, sample, weight) = match column {
            Column::Price => ("↓", PRICE_SAMPLE, MEDIUM),
            Column::Change => (ChangeSort::MovedMost.symbol(), CHANGE_SAMPLE, SEMIBOLD),
            Column::Trades | Column::Volume | Column::Ticker => ("↓", COUNT_SAMPLE, REGULAR),
        };
        Figures {
            title: title(column),
            mark,
            sample: sample.to_owned(),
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
        Column::Ticker => tr!("Symbol"),
        Column::Price => tr!("Price"),
        Column::Change => tr!("Chg%"),
        Column::Trades => tr_c!("screener column, number of trades", "Trades"),
        Column::Volume => tr!("Vol"),
    }
}

fn change_sort_name(sort: ChangeSort) -> &'static str {
    match sort {
        ChangeSort::MovedMost => tr!("Moved most"),
        ChangeSort::MovedLeast => tr!("Moved least"),
        ChangeSort::RiseFirst => tr!("Rising first"),
        ChangeSort::FallFirst => tr!("Falling first"),
    }
}

fn sort_mark(sort: Sort, column: Column) -> Option<&'static str> {
    match sort {
        Sort::Change(mode) if column == Column::Change => Some(mode.symbol()),
        Sort::Other {
            column: sorted,
            descending,
        } if sorted == column => Some(if descending { "↓" } else { "↑" }),
        _ => None,
    }
}

fn column_header(ui: &mut Ui, state: &mut ScreenerState, columns: &Columns<Column>) -> bool {
    let before = state.filters.sort;
    let mut clicked = None;
    let titles = market_table::column_header(ui, state.id, Column::Ticker, columns, |column| {
        (title(column), sort_mark(before, column))
    });
    for (column, response) in titles {
        let response = match before {
            Sort::Change(mode) if column == Column::Change => {
                response.on_hover_text(change_sort_name(mode))
            }
            _ => response,
        };
        if column == Column::Change {
            change_menu(ui, &response, state);
        }
        if response.clicked() {
            clicked = Some(column);
        }
    }
    if let Some(column) = clicked {
        state.filters.sort = before.clicked(column);
    }
    state.filters.sort != before
}

fn change_menu(ui: &Ui, response: &egui::Response, state: &mut ScreenerState) {
    let rows = ChangeSort::ALL.map(|mode| (change_sort_name(mode), None));
    kit::fitted_context_menu(ui, response, &rows, |ui| {
        for mode in ChangeSort::ALL {
            let row = kit::menu_row(
                ui,
                kit::MenuRow {
                    checked: state.filters.sort == Sort::Change(mode),
                    ..kit::MenuRow::new(change_sort_name(mode))
                },
            );
            if row.clicked() {
                state.filters.sort = Sort::Change(mode);
                ui.close();
            }
        }
    });
}

fn table_row(
    ui: &mut Ui,
    state: &ScreenerState,
    row: &Row,
    columns: &Columns<Column>,
    lists: &[Watchlist],
) -> Option<WatchlistAction> {
    let symbol = &row.ticker.symbol;
    let (rect, response) = market_table::row(ui, row_id(state.id, symbol), symbol);
    if ui.is_rect_visible(rect) {
        paint_row(ui, rect, row, columns, state.filters.highlight);
    }
    let item = instrument(&row.ticker);
    let picked = market_table::row_menu(ui, &response, &item, lists);
    if response.clicked() {
        return Some(WatchlistAction::Open(item));
    }
    picked
}

fn paint_row(ui: &Ui, rect: Rect, row: &Row, columns: &Columns<Column>, highlight: f64) {
    let painter = ui.painter_at(rect);
    let ticker = &row.ticker;
    let mid = rect.center().y;
    let (edges, name_end) = columns.edges(rect);
    let missing = || ("—".to_owned(), theme::text_tertiary(), REGULAR);
    for (column, width, right) in edges {
        let (text, color, weight) = match column {
            Column::Price => (
                market_price_text(DataSource::Binance, &ticker.symbol, ticker.last),
                theme::text_primary(),
                MEDIUM,
            ),
            Column::Change => match row.change_percent {
                Some(percent) if stands_out(percent, highlight) => {
                    let galley = kit::digits(
                        ui,
                        &format!("{percent:+.2}%"),
                        size::BODY,
                        SEMIBOLD,
                        change_color(percent),
                        width,
                    );
                    let wash = Rect::from_min_max(
                        pos2(
                            right - galley.size().x - CHANGE_WASH_PAD,
                            mid - ROW_HEIGHT / 2.0,
                        ),
                        pos2(right + CHANGE_WASH_PAD, mid + ROW_HEIGHT / 2.0),
                    )
                    .shrink2(vec2(0.0, 4.0));
                    painter.rect_filled(wash, 4.0, change_color(percent).gamma_multiply(0.14));
                    paint_figure(&painter, rect, right, galley);
                    continue;
                }
                Some(percent) => (format!("{percent:+.2}%"), theme::text_secondary(), REGULAR),
                None => missing(),
            },
            Column::Trades => row.trades.map_or_else(missing, |trades| {
                (
                    compact_number(trades as f64),
                    theme::text_secondary(),
                    REGULAR,
                )
            }),
            Column::Volume | Column::Ticker => row.quote_volume.map_or_else(missing, |volume| {
                (compact_number(volume), theme::text_secondary(), REGULAR)
            }),
        };
        let galley = kit::digits(ui, &text, size::BODY, weight, color, width);
        paint_figure(&painter, rect, right, galley);
    }
    let (symbol, base) = (&ticker.symbol, &ticker.base);
    paint_name(ui, rect, name_end, symbol, base, theme::text_primary());
}

const CHANGE_WASH_PAD: f32 = 4.0;

fn change_color(percent: f64) -> Color32 {
    if percent > 0.0 {
        theme::up()
    } else if percent < 0.0 {
        theme::down()
    } else {
        theme::text_secondary()
    }
}

fn footer_galley(ui: &Ui, snapshot: &Snapshot, current: bool, count: usize) -> Option<Arc<Galley>> {
    if !current || snapshot.tickers.is_empty() {
        return None;
    }
    let mut parts: Vec<(String, Color32)> = Vec::new();
    match &snapshot.error {
        Some(error) => parts.push((provider_message::message(error), kit::ORANGE)),
        None => parts.push((
            tr_n!(count, "{count} market", "{count} markets"),
            theme::text_secondary(),
        )),
    }
    if let Some(at) = snapshot.fetched_at_ms {
        let time = kit::time_text::clock_time_seconds(Some(at));
        parts.push((" · ".to_owned(), theme::text_tertiary()));
        parts.push((tr!("Updated {time}", time = time), theme::text_tertiary()));
    }
    Some(market_table::footer_galley(ui, &parts))
}

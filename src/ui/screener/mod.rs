#[cfg(test)]
mod tests;

use crate::i18n::{tr, tr_c, tr_n};
use crate::model::screener::{
    Basis, ChangeSort, Column, Row, Sort, arrange, keep_order, parse_threshold, parse_volume,
    stands_out,
};
use crate::model::watchlist::quote::{compact_number, market_price_text};
use crate::model::watchlist::{EntryId, Watchlist, WatchlistInstrument};
use crate::service::provider_message;
use crate::service::screener::Snapshot;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, outline, size};
use crate::ui::theme;
use crate::ui::watchlist::style::{self, SCROLL_BAR};
use degenview_market_core::DataSource;
use degenview_market_core::exchange::Market;
use degenview_market_core::screener::ScreenerTicker;
use eframe::egui::{
    self, Align, Color32, CursorIcon, FontId, Id, Layout, Rect, Sense, Stroke, Ui, pos2,
    text::LayoutJob, vec2,
};
use std::sync::Arc;

const HEADER_HEIGHT: f32 = 44.0;
const MARGIN: f32 = 12.0;
const CONTROL_GAP: f32 = 8.0;
const COLUMN_HEADER_HEIGHT: f32 = 24.0;
const COLUMN_GAP: f32 = 10.0;
const ROW_HEIGHT: f32 = style::ROW_HEIGHT_COMPACT;
const PRICE_SAMPLE: &str = "888,888.88";
const CHANGE_SAMPLE: &str = "+888.88%";
const COUNT_SAMPLE: &str = "888.88M";
const VOLUME_FIELD_SAMPLE: &str = "999.5M";
const HIGHLIGHT_FIELD_SAMPLE: &str = "12.5%";

pub struct ScreenerState {
    pub market: Market,
    pub basis: Basis,
    pub min_volume: f64,
    pub volume_text: String,
    pub highlight: f64,
    pub highlight_text: String,
    pub sort: Sort,
    pub hidden: Vec<Column>,
    order: Vec<String>,
    id: Id,
    /// Applied when the list is next drawn, which may be frames later while the other market's
    /// rows load.
    scroll_to_top: bool,
}

impl ScreenerState {
    pub fn new(basis: Basis) -> Self {
        Self {
            market: Market::Perpetual,
            basis,
            min_volume: 50e6,
            volume_text: "50M".to_owned(),
            highlight: 5.0,
            highlight_text: "5%".to_owned(),
            sort: Sort::default(),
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
    Open(WatchlistInstrument),
    AddChart(WatchlistInstrument),
    OpenInNewTab(WatchlistInstrument),
    CreateAlert(WatchlistInstrument),
    AddToList {
        list: EntryId,
        item: WatchlistInstrument,
    },
    SetHiddenColumns(Vec<Column>),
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

fn columns_button_id(panel: Id) -> Id {
    panel.with("columns")
}

pub fn show(
    ui: &mut Ui,
    state: &mut ScreenerState,
    snapshot: &Snapshot,
    lists: &[Watchlist],
    today: i64,
) -> Vec<ScreenerAction> {
    let mut actions = Vec::new();
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    title_row(ui, state, &mut actions);
    let mut changed = controls(ui, state);
    kit::panel_divider(ui);

    let columns = Columns::measure(ui, &state.hidden);
    changed |= column_header(ui, state, &columns);
    state.scroll_to_top |= changed;

    // Tickers of the market the panel showed before stay out until the new market's arrive.
    let current = snapshot.market == state.market;
    let tickers: &[ScreenerTicker] = if current { &snapshot.tickers } else { &[] };
    let rows = arrange(
        tickers,
        state.basis,
        &snapshot.days,
        today,
        state.min_volume,
        state.sort,
    );

    let footer = footer_galley(ui, snapshot, current, rows.len());
    let footer_room = footer.as_ref().map_or(0.0, |galley| galley.size().y + 17.0);
    let list_height = (ui.available_height() - footer_room).max(ROW_HEIGHT);
    let (list, _) = ui.allocate_exact_size(vec2(ui.available_width(), list_height), Sense::hover());
    // Rows hold still under the pointer or an open menu, so the row being aimed at stays put.
    let holding = ui.rect_contains_pointer(list) || egui::Popup::is_any_open(ui.ctx());
    let rows = if holding && !changed {
        keep_order(&state.order, rows)
    } else {
        rows
    };
    state.order = rows.iter().map(|row| row.ticker.symbol.clone()).collect();

    let mut list_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(list)
            .layout(Layout::top_down(Align::Min)),
    );
    if !current || (snapshot.loading && tickers.is_empty()) {
        kit::loading::message(&list_ui, list, tr!("Loading…"));
    } else if tickers.is_empty()
        && let Some(error) = &snapshot.error
    {
        kit::empty_state(
            &list_ui,
            list,
            Icon::XmarkOctagonFill,
            tr!("Markets unavailable"),
            &provider_message::message(error),
        );
    } else if rows.is_empty() {
        kit::empty_state(
            &list_ui,
            list,
            Icon::Filter,
            tr!("No markets above this volume"),
            tr!("Lower the minimum volume to see more."),
        );
    } else {
        let top = std::mem::take(&mut state.scroll_to_top);
        table(
            &mut list_ui,
            state,
            &rows,
            &columns,
            lists,
            top,
            &mut actions,
        );
    }

    if let Some(galley) = footer {
        kit::panel_divider(ui);
        ui.add_space(8.0);
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), galley.size().y), Sense::hover());
        ui.painter().galley(
            pos2(rect.left() + MARGIN, rect.top()),
            galley,
            Color32::PLACEHOLDER,
        );
        ui.add_space(8.0);
    }
    actions
}

fn title_row(ui: &mut Ui, state: &mut ScreenerState, actions: &mut Vec<ScreenerAction>) {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), HEADER_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(MARGIN);
            ui.label(kit::text(
                tr!("Screener"),
                size::HEADLINE,
                SEMIBOLD,
                theme::text_primary(),
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(MARGIN - 2.0);
                if icons::button(
                    ui,
                    Icon::Xmark,
                    26.0,
                    theme::text_secondary(),
                    tr!("Close screener"),
                )
                .clicked()
                {
                    actions.push(ScreenerAction::Close);
                }
                columns_button(ui, state, actions);
            });
        },
    );
}

fn controls(ui: &mut Ui, state: &mut ScreenerState) -> bool {
    let mut changed = false;
    egui::Frame::NONE
        .inner_margin(egui::Margin {
            left: MARGIN as i8,
            right: MARGIN as i8,
            top: 0,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(CONTROL_GAP, CONTROL_GAP);
                let markets = [
                    kit::Segment::new(Market::Perpetual, tr!("Futures")),
                    kit::Segment::new(Market::Spot, tr!("Spot")),
                ];
                let id = state.id.with("market");
                if let Some(market) = kit::segments(ui, id, &markets, state.market, true) {
                    changed |= market != state.market;
                    state.market = market;
                }
                let bases = [
                    kit::Segment::new(Basis::Rolling24h, tr!("24h")),
                    kit::Segment::new(Basis::UtcDay, tr!("UTC day")),
                ];
                let id = state.id.with("basis");
                if let Some(basis) = kit::segments(ui, id, &bases, state.basis, true) {
                    changed |= basis != state.basis;
                    state.basis = basis;
                }
                changed |= volume_floor(ui, state);
                highlight_threshold(ui, state);
            });
        });
    changed
}

fn volume_floor(ui: &mut Ui, state: &mut ScreenerState) -> bool {
    let hint = match state.basis {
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
    // A decimal comma reads as the point, so "1,5M" works where it is written so.
    let Some(floor) = field
        .show(ui, &mut state.volume_text)
        .and_then(|text| parse_volume(&text.replace(',', ".")))
    else {
        return false;
    };
    let changed = floor != state.min_volume;
    state.min_volume = floor;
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
    if let Some(threshold) = field
        .show(ui, &mut state.highlight_text)
        .and_then(|text| parse_threshold(&text.replace(',', ".")))
    {
        state.highlight = threshold;
    }
}

struct LabelledField<'a> {
    id: Id,
    label: &'a str,
    sample: &'a str,
    hint: &'a str,
    tooltip: &'a str,
}

impl LabelledField<'_> {
    fn show(self, ui: &mut Ui, text: &mut String) -> Option<String> {
        let label = kit::galley(
            ui,
            self.label,
            size::CAPTION,
            REGULAR,
            theme::text_secondary(),
            f32::INFINITY,
        );
        let text_width = kit::galley(
            ui,
            self.sample,
            size::SUBHEADLINE + 1.0,
            REGULAR,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x
        .ceil();
        let field_width = text_width + 2.0 * CONTROL_GAP;
        let width = label.size().x.ceil() + CONTROL_GAP + field_width;
        let mut edited = None;
        ui.allocate_ui_with_layout(
            vec2(width, outline::HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing = vec2(CONTROL_GAP, 0.0);
                ui.label(label);
                let (well, _) =
                    ui.allocate_exact_size(vec2(field_width, outline::HEIGHT), Sense::hover());
                let focused = ui.memory(|memory| memory.has_focus(self.id));
                let wash = if focused {
                    outline::Wash::Open
                } else if ui.rect_contains_pointer(well) {
                    outline::Wash::Hover
                } else {
                    outline::Wash::Rest
                };
                outline::paint_track(ui.painter(), well, outline::RADIUS, wash);
                let mut inner = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(well.shrink2(vec2(CONTROL_GAP, 0.0)))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                let response = kit::plain_field(
                    &mut inner,
                    self.id,
                    text,
                    self.hint,
                    size::SUBHEADLINE + 1.0,
                    REGULAR,
                    text_width,
                )
                .on_hover_text(self.tooltip);
                if response.changed() {
                    edited = Some(text.clone());
                }
            },
        );
        edited
    }
}

fn columns_button(ui: &mut Ui, state: &mut ScreenerState, actions: &mut Vec<ScreenerAction>) {
    let response = icons::button_with_id(
        ui,
        columns_button_id(state.id),
        Icon::Gear,
        26.0,
        theme::text_secondary(),
        tr_c!("screener columns", "Columns"),
    );
    let popup = kit::menu_popup(&response)
        .align(egui::RectAlign::BOTTOM_END)
        .gap(4.0);
    kit::show_popup(&response, popup, |ui| {
        kit::menu_fit(ui, &Column::HIDEABLE.map(title));
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        for column in Column::HIDEABLE {
            let shown = !state.hidden.contains(&column);
            let row = kit::menu_row(
                ui,
                kit::MenuRow {
                    checked: shown,
                    ..kit::MenuRow::new(title(column))
                },
            );
            if row.clicked() {
                state.hidden = Column::HIDEABLE
                    .into_iter()
                    .filter(|&other| {
                        if other == column {
                            shown
                        } else {
                            state.hidden.contains(&other)
                        }
                    })
                    .collect();
                actions.push(ScreenerAction::SetHiddenColumns(state.hidden.clone()));
            }
        }
    });
}

pub fn minimum_width(ui: &Ui, hidden: &[Column]) -> f32 {
    let columns = Columns::measure(ui, hidden);
    MARGIN + style::MIN_NAME_WIDTH + columns.figures_width() + MARGIN + SCROLL_BAR
}

struct Columns {
    shown: Vec<(Column, f32)>,
}

impl Columns {
    fn measure(ui: &Ui, hidden: &[Column]) -> Self {
        let width = |text: &str, size: f32, weight: f32| {
            kit::galley(ui, text, size, weight, Color32::PLACEHOLDER, f32::INFINITY)
                .size()
                .x
                .ceil()
        };
        // Figures are proportional, so the sample is measured with every digit and the widest
        // kept. Titles include their widest sort mark, so no column moves when the sort does.
        let room = |column: Column, mark: &str, sample: &str, weight: f32| {
            let figure = ('0'..='9')
                .map(|digit| width(&sample.replace('8', &digit.to_string()), size::BODY, weight))
                .fold(0.0, f32::max);
            width(&format!("{} {mark}", title(column)), size::CAPTION, MEDIUM).max(figure)
        };
        let shown = Column::HIDEABLE
            .into_iter()
            .filter(|column| !hidden.contains(column))
            .map(|column| {
                let width = match column {
                    Column::Price => room(column, "↓", PRICE_SAMPLE, MEDIUM),
                    Column::Change => room(
                        column,
                        ChangeSort::MovedMost.symbol(),
                        CHANGE_SAMPLE,
                        SEMIBOLD,
                    ),
                    Column::Trades | Column::Volume | Column::Ticker => {
                        room(column, "↓", COUNT_SAMPLE, REGULAR)
                    }
                };
                (column, width)
            })
            .collect();
        Self { shown }
    }

    fn figures_width(&self) -> f32 {
        self.shown.iter().map(|(_, width)| COLUMN_GAP + width).sum()
    }

    fn edges(&self, rect: Rect) -> (Vec<(Column, f32, f32)>, f32) {
        let mut right = rect.right() - MARGIN;
        let mut edges = Vec::with_capacity(self.shown.len());
        for &(column, width) in self.shown.iter().rev() {
            edges.push((column, width, right));
            right -= width + COLUMN_GAP;
        }
        edges.reverse();
        (edges, right)
    }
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

fn column_header(ui: &mut Ui, state: &mut ScreenerState, columns: &Columns) -> bool {
    let (mut rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), COLUMN_HEADER_HEIGHT),
        Sense::hover(),
    );
    // The rows under it give up this much to their scroll bar; the titles stay over them.
    rect.max.x -= SCROLL_BAR;
    let (edges, _) = columns.edges(rect);
    let mut titles = vec![(
        Column::Ticker,
        rect.left() + MARGIN,
        egui::Align2::LEFT_CENTER,
    )];
    titles.extend(
        edges
            .iter()
            .map(|&(column, _, right)| (column, right, egui::Align2::RIGHT_CENTER)),
    );
    let before = state.sort;
    let mut clicked = None;
    for (column, x, align) in titles {
        let response = column_title(ui, state, rect, column, x, align);
        let response = match state.sort {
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
    ui.painter().hline(
        (rect.left() + MARGIN)..=(rect.right() + SCROLL_BAR - MARGIN),
        rect.bottom() - 0.5,
        Stroke::new(1.0, theme::separator()),
    );
    if let Some(column) = clicked {
        state.sort = state.sort.clicked(column);
    }
    state.sort != before
}

fn change_menu(ui: &Ui, response: &egui::Response, state: &mut ScreenerState) {
    let rows = ChangeSort::ALL.map(|mode| (change_sort_name(mode), None));
    kit::fitted_context_menu(ui, response, &rows, |ui| {
        for mode in ChangeSort::ALL {
            let row = kit::menu_row(
                ui,
                kit::MenuRow {
                    checked: state.sort == Sort::Change(mode),
                    ..kit::MenuRow::new(change_sort_name(mode))
                },
            );
            if row.clicked() {
                state.sort = Sort::Change(mode);
                ui.close();
            }
        }
    });
}

fn column_title(
    ui: &Ui,
    state: &ScreenerState,
    rect: Rect,
    column: Column,
    x: f32,
    align: egui::Align2,
) -> egui::Response {
    let mark = sort_mark(state.sort, column);
    let color = if mark.is_some() {
        theme::text_primary()
    } else {
        theme::text_tertiary()
    };
    let text = match mark {
        Some(mark) => format!("{} {mark}", title(column)),
        None => title(column).to_owned(),
    };
    let galley = kit::galley(ui, &text, size::CAPTION, MEDIUM, color, f32::INFINITY);
    let left = match align {
        egui::Align2::RIGHT_CENTER => x - galley.size().x,
        _ => x,
    };
    let hit = Rect::from_min_size(pos2(left, rect.top()), vec2(galley.size().x, rect.height()))
        .expand2(vec2(3.0, 0.0));
    ui.painter().galley(
        pos2(left, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    let response = ui
        .interact(
            hit,
            state.id.with("column").with(format!("{column:?}")),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    crate::ui::accessibility::label(response, title(column))
}

fn table(
    ui: &mut Ui,
    state: &ScreenerState,
    rows: &[Row],
    columns: &Columns,
    lists: &[Watchlist],
    to_top: bool,
    actions: &mut Vec<ScreenerAction>,
) {
    style::scroll_bars(ui);
    let mut area = egui::ScrollArea::vertical()
        .id_salt(state.id.with("rows"))
        .auto_shrink([false, false]);
    if to_top {
        area = area.vertical_scroll_offset(0.0);
    }
    area.show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        for row in &rows[range] {
            table_row(ui, state.id, row, columns, state.highlight, lists, actions);
        }
    });
}

fn table_row(
    ui: &mut Ui,
    panel: Id,
    row: &Row,
    columns: &Columns,
    highlight: f64,
    lists: &[Watchlist],
    actions: &mut Vec<ScreenerAction>,
) {
    let ticker = &row.ticker;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let response = ui.interact(rect, row_id(panel, &ticker.symbol), Sense::click());
    let response = crate::ui::accessibility::label(response, &ticker.symbol);
    if ui.is_rect_visible(rect) {
        paint_row(ui, rect, row, columns, highlight, response.hovered());
    }
    if response.clicked() {
        actions.push(ScreenerAction::Open(instrument(ticker)));
    }
    row_menu(ui, &response, ticker, lists, actions);
}

fn paint_row(ui: &Ui, rect: Rect, row: &Row, columns: &Columns, highlight: f64, hovered: bool) {
    let painter = ui.painter_at(rect);
    if hovered {
        painter.rect_filled(rect.shrink2(vec2(2.0, 1.0)), 5.0, theme::ink(10));
    }
    let ticker = &row.ticker;
    let mid = rect.center().y;
    let (edges, name_end) = columns.edges(rect);
    let put = |galley: Arc<egui::Galley>, right: f32| {
        painter.galley(
            pos2(right - galley.size().x, mid - galley.size().y / 2.0),
            galley,
            Color32::PLACEHOLDER,
        );
    };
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
                    put(galley, right);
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
        put(
            kit::digits(ui, &text, size::BODY, weight, color, width),
            right,
        );
    }

    let left = rect.left() + MARGIN;
    let room = (name_end - left).max(20.0);
    let (coin, quote) = split_pair(ticker);
    let coin = kit::galley(ui, coin, size::BODY, MEDIUM, theme::text_primary(), room);
    let coin_width = coin.size().x;
    let coin_top = mid - coin.size().y / 2.0;
    let coin_baseline = coin_top + baseline(&coin);
    painter.galley(pos2(left, coin_top), coin, Color32::PLACEHOLDER);
    let quote_room = room - coin_width - 3.0;
    if !quote.is_empty() && quote_room > 12.0 {
        let quote = kit::galley(
            ui,
            quote,
            size::CAPTION,
            REGULAR,
            theme::text_tertiary(),
            quote_room,
        );
        painter.galley(
            pos2(left + coin_width + 3.0, coin_baseline - baseline(&quote)),
            quote,
            Color32::PLACEHOLDER,
        );
    }
}

fn baseline(galley: &egui::Galley) -> f32 {
    galley
        .rows
        .first()
        .and_then(|row| Some(row.pos.y + row.row.glyphs.first()?.pos.y))
        .unwrap_or(galley.size().y)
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

fn split_pair(ticker: &ScreenerTicker) -> (&str, &str) {
    let pair = ticker.symbol.strip_suffix(".P").unwrap_or(&ticker.symbol);
    match pair.strip_prefix(ticker.base.as_str()) {
        Some(quote) if !ticker.base.is_empty() => (&pair[..ticker.base.len()], quote),
        _ => (pair, ""),
    }
}

fn row_menu(
    ui: &Ui,
    response: &egui::Response,
    ticker: &ScreenerTicker,
    lists: &[Watchlist],
    actions: &mut Vec<ScreenerAction>,
) {
    let rows = [
        (tr!("Open in New Tab"), None),
        (tr!("Add as New Chart"), None),
        (tr!("Add to Watchlist"), None),
        (tr!("Create Price Alert…"), None),
    ];
    kit::fitted_context_menu(ui, response, &rows, |ui| {
        if kit::menu_item(
            ui,
            Icon::ArrowUpRightSquare,
            tr!("Open in New Tab"),
            true,
            false,
        ) {
            actions.push(ScreenerAction::OpenInNewTab(instrument(ticker)));
            ui.close();
        }
        if kit::menu_item(ui, Icon::Plus, tr!("Add as New Chart"), true, false) {
            actions.push(ScreenerAction::AddChart(instrument(ticker)));
            ui.close();
        }
        lists_menu(ui, ticker, lists, actions);
        if kit::menu_item(ui, Icon::Bell, tr!("Create Price Alert…"), true, false) {
            actions.push(ScreenerAction::CreateAlert(instrument(ticker)));
            ui.close();
        }
    });
}

/// Picking a list leaves the menu open, so a market can join several in one visit.
fn lists_menu(
    ui: &mut Ui,
    ticker: &ScreenerTicker,
    lists: &[Watchlist],
    actions: &mut Vec<ScreenerAction>,
) {
    let row = kit::MenuRow {
        icon: Some(Icon::Star),
        enabled: !lists.is_empty(),
        ..kit::MenuRow::new(tr!("Add to Watchlist"))
    };
    let names: Vec<(&str, Option<&str>)> = lists
        .iter()
        .map(|list| (list.name.as_str(), None))
        .collect();
    let width = kit::menu_width_for_rows(ui, &names, 0.0) - kit::MENU_FRAME_MARGIN;
    let item = instrument(ticker);
    kit::menu_submenu(ui, row, width, |ui| {
        for list in lists {
            let member = list.contains(&item.instrument);
            let pick = kit::menu_row(
                ui,
                kit::MenuRow {
                    checked: member,
                    enabled: !member,
                    ..kit::MenuRow::new(&list.name)
                },
            );
            if pick.clicked() {
                actions.push(ScreenerAction::AddToList {
                    list: list.id,
                    item: item.clone(),
                });
            }
        }
    });
}

fn footer_galley(
    ui: &Ui,
    snapshot: &Snapshot,
    current: bool,
    count: usize,
) -> Option<Arc<egui::Galley>> {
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
    let mut job = LayoutJob::default();
    for (text, color) in parts {
        job.append(
            &text,
            0.0,
            egui::TextFormat {
                font_id: FontId::proportional(size::CAPTION),
                color,
                ..Default::default()
            },
        );
    }
    job.wrap.max_width = (ui.available_width() - 2.0 * MARGIN).max(40.0);
    Some(ui.painter().layout_job(job))
}

//! The screener panel: every crypto dollar pair of one Binance market with its price, daily
//! change, trades and volume, sorted and filtered by the controls above it. Drawn from the
//! feed's [`Snapshot`]; a click or a row's menu comes back as a [`ScreenerAction`] for the
//! workspace to carry out, as the watchlist's do.

#[cfg(test)]
mod tests;

use crate::i18n::{tr, tr_c, tr_n};
use crate::model::screener::{
    Basis, ChangeSort, Column, Row, Sort, arrange, keep_order, parse_volume,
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
/// The gap between two controls of the header, and between two of their rows when they wrap.
const CONTROL_GAP: f32 = 8.0;
const COLUMN_HEADER_HEIGHT: f32 = 24.0;
/// The space between two columns.
const COLUMN_GAP: f32 = 10.0;
/// A one-line watchlist row: the screener reads as the watchlist does.
const ROW_HEIGHT: f32 = style::ROW_HEIGHT_COMPACT;
/// The widest each figure column writes: [`Columns`] keeps room for it, or for the column's
/// title where the language writes that wider.
const PRICE_SAMPLE: &str = "888,888.88";
const CHANGE_SAMPLE: &str = "+888.88%";
/// `compact_number` keeps up to two decimals: "666.67M".
const COUNT_SAMPLE: &str = "888.88M";
/// The volume field's text room: enough for "999.5M" without scrolling.
const VOLUME_FIELD_SAMPLE: &str = "999.5M";

/// What the panel remembers between frames. Nothing of it is saved: a panel opens on these
/// defaults.
pub struct ScreenerState {
    pub market: Market,
    pub basis: Basis,
    /// The volume floor in force, in dollars; `0` lists every pair.
    pub min_volume: f64,
    /// What the floor's field shows, which may be half typed or junk: the floor changes only
    /// when it reads as a volume.
    pub volume_text: String,
    pub sort: Sort,
    /// The symbols in the order last shown, kept while the pointer is over the rows.
    order: Vec<String>,
    /// What every id of the panel is made from, so the panels of two tabs keep their own
    /// field, menus and scroll.
    id: Id,
    /// A control changed the rows: the list goes back to the top when it is next drawn, which
    /// may be some frames later when the other market's rows are still loading.
    scroll_to_top: bool,
}

impl ScreenerState {
    pub fn new(basis: Basis) -> Self {
        Self {
            market: Market::Perpetual,
            basis,
            min_volume: 50e6,
            volume_text: "50M".to_owned(),
            sort: Sort::default(),
            order: Vec::new(),
            id: Id::unique("screener"),
            scroll_to_top: false,
        }
    }

    /// The panel with its ids made from `id`: each panel on screen at once needs its own.
    pub fn with_id(self, id: Id) -> Self {
        Self { id, ..self }
    }
}

/// What the panel asks of the workspace.
#[derive(Clone, Debug, PartialEq)]
pub enum ScreenerAction {
    Close,
    /// Open the market in the focused chart.
    Open(WatchlistInstrument),
    AddChart(WatchlistInstrument),
    OpenInNewTab(WatchlistInstrument),
    CreateAlert(WatchlistInstrument),
    AddToList {
        list: EntryId,
        item: WatchlistInstrument,
    },
}

/// The market a row stands for: Binance's, under the name the symbol picker gives it.
pub fn instrument(ticker: &ScreenerTicker) -> WatchlistInstrument {
    WatchlistInstrument::from_market(DataSource::Binance, &ticker.symbol, &ticker.symbol)
}

fn row_id(panel: Id, symbol: &str) -> Id {
    panel.with("row").with(symbol)
}

fn volume_field_id(panel: Id) -> Id {
    panel.with("min-volume")
}

/// Draws the panel. `today` is the UTC day (days since the epoch) the change is measured in.
pub fn show(
    ui: &mut Ui,
    state: &mut ScreenerState,
    snapshot: &Snapshot,
    lists: &[Watchlist],
    today: i64,
) -> Vec<ScreenerAction> {
    let mut actions = Vec::new();
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    title_row(ui, &mut actions);
    // A changed control reorders at once, even under the pointer.
    let mut changed = controls(ui, state);
    kit::panel_divider(ui);

    let columns = Columns::measure(ui);
    changed |= column_header(ui, state, &columns);
    state.scroll_to_top |= changed;

    // Tickers of the market the panel showed before stay out until the new market's arrive.
    let current = snapshot.market == state.market;
    let tickers: &[ScreenerTicker] = if current { &snapshot.tickers } else { &[] };
    let rows = arrange(
        tickers,
        state.basis,
        &snapshot.references,
        today,
        state.min_volume,
        state.sort,
    );

    let footer = footer_galley(ui, snapshot, current, rows.len());
    let footer_room = footer.as_ref().map_or(0.0, |galley| galley.size().y + 17.0);
    let list_height = (ui.available_height() - footer_room).max(ROW_HEIGHT);
    let (list, _) = ui.allocate_exact_size(vec2(ui.available_width(), list_height), Sense::hover());
    // Rows hold still while the person reads or points at them (or has a row's menu open), so
    // the one they aim at does not move away.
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
            state.id,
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

/// The panel's name and its close button.
fn title_row(ui: &mut Ui, actions: &mut Vec<ScreenerAction>) {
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
            });
        },
    );
}

/// The market, the change's basis and the volume floor, flowing onto a second row where the
/// panel is too narrow for them side by side. Returns whether one of them changed.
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
            });
        });
    changed
}

/// "Min. volume" and its field, kept together on one row. Returns whether the floor changed.
fn volume_floor(ui: &mut Ui, state: &mut ScreenerState) -> bool {
    let label = kit::galley(
        ui,
        tr!("Min. volume"),
        size::CAPTION,
        REGULAR,
        theme::text_secondary(),
        f32::INFINITY,
    );
    let text_width = kit::galley(
        ui,
        VOLUME_FIELD_SAMPLE,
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
    let mut changed = false;
    ui.allocate_ui_with_layout(
        vec2(width, outline::HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing = vec2(CONTROL_GAP, 0.0);
            ui.label(label);
            let (well, _) =
                ui.allocate_exact_size(vec2(field_width, outline::HEIGHT), Sense::hover());
            let field = volume_field_id(state.id);
            let focused = ui.memory(|memory| memory.has_focus(field));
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
                field,
                &mut state.volume_text,
                "0",
                size::SUBHEADLINE + 1.0,
                REGULAR,
                text_width,
            )
            .on_hover_text(tr!(
                "Hides markets that traded less over 24 hours, in dollars. Write 50M, 1.5B, or 0 for all."
            ));
            if response.changed() {
                // A decimal comma reads as the point, so "1,5M" works where it is written so.
                if let Some(floor) = parse_volume(&state.volume_text.replace(',', "."))
                    && floor != state.min_volume
                {
                    state.min_volume = floor;
                    changed = true;
                }
            }
        },
    );
    changed
}

/// The narrowest the panel can be and still show every column and a coin's name: the width to
/// dock it at, at least. Measured from the words of the language in use.
pub fn minimum_width(ui: &Ui) -> f32 {
    let columns = Columns::measure(ui);
    MARGIN
        + style::MIN_NAME_WIDTH
        + COLUMN_GAP
        + columns.price
        + COLUMN_GAP
        + columns.change
        + COLUMN_GAP
        + columns.trades
        + COLUMN_GAP
        + columns.volume
        + MARGIN
        + SCROLL_BAR
}

/// The room of the figure columns: what their widest figure needs, or their title where it is
/// wider.
struct Columns {
    price: f32,
    change: f32,
    trades: f32,
    volume: f32,
}

impl Columns {
    fn measure(ui: &Ui) -> Self {
        let width = |text: &str, size: f32, weight: f32| {
            kit::galley(ui, text, size, weight, Color32::PLACEHOLDER, f32::INFINITY)
                .size()
                .x
                .ceil()
        };
        // Each title is measured with the widest mark it can carry, so no column moves when the
        // sort does.
        let room = |column: Column, mark: &str, sample: &str, weight: f32| {
            width(&format!("{} {mark}", title(column)), size::CAPTION, MEDIUM).max(width(
                sample,
                size::BODY,
                weight,
            ))
        };
        Self {
            price: room(Column::Price, "↓", PRICE_SAMPLE, MEDIUM),
            change: room(
                Column::Change,
                ChangeSort::MovedMost.symbol(),
                CHANGE_SAMPLE,
                MEDIUM,
            ),
            trades: room(Column::Trades, "↓", COUNT_SAMPLE, REGULAR),
            volume: room(Column::Volume, "↓", COUNT_SAMPLE, REGULAR),
        }
    }

    /// The right edge of each figure column in `rect`, the price's first, and where the name
    /// must end.
    fn edges(&self, rect: Rect) -> ([(Column, f32); 4], f32) {
        let gap = COLUMN_GAP;
        let volume = rect.right() - MARGIN;
        let trades = volume - self.volume - gap;
        let change = trades - self.trades - gap;
        let price = change - self.change - gap;
        let name_end = price - self.price - gap;
        (
            [
                (Column::Price, price),
                (Column::Change, change),
                (Column::Trades, trades),
                (Column::Volume, volume),
            ],
            name_end,
        )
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

/// What each change order is called, under the pointer.
fn change_sort_name(sort: ChangeSort) -> &'static str {
    match sort {
        ChangeSort::MovedMost => tr!("Moved most"),
        ChangeSort::MovedLeast => tr!("Moved least"),
        ChangeSort::RiseFirst => tr!("Rising first"),
        ChangeSort::FallFirst => tr!("Falling first"),
    }
}

/// The mark beside the sorted column's title, if `column` is it.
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

/// The column titles; a click sorts by one. Returns whether the sort changed.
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
            .map(|&(column, right)| (column, right, egui::Align2::RIGHT_CENTER)),
    );
    let mut clicked = None;
    for (column, x, align) in titles {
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
        let response = crate::ui::accessibility::label(response, title(column));
        let response = match state.sort {
            Sort::Change(mode) if column == Column::Change => {
                response.on_hover_text(change_sort_name(mode))
            }
            _ => response,
        };
        if response.clicked() {
            clicked = Some(column);
        }
    }
    ui.painter().hline(
        (rect.left() + MARGIN)..=(rect.right() + SCROLL_BAR - MARGIN),
        rect.bottom() - 0.5,
        Stroke::new(1.0, theme::separator()),
    );
    match clicked {
        Some(column) => {
            state.sort = state.sort.clicked(column);
            true
        }
        None => false,
    }
}

/// The rows of the panel `panel`, scrolling; back at the top when `to_top` (a control changed
/// their order or market).
fn table(
    ui: &mut Ui,
    panel: Id,
    rows: &[Row],
    columns: &Columns,
    lists: &[Watchlist],
    to_top: bool,
    actions: &mut Vec<ScreenerAction>,
) {
    style::scroll_bars(ui);
    let mut area = egui::ScrollArea::vertical()
        .id_salt(panel.with("rows"))
        .auto_shrink([false, false]);
    if to_top {
        area = area.vertical_scroll_offset(0.0);
    }
    area.show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        for row in &rows[range] {
            table_row(ui, panel, row, columns, lists, actions);
        }
    });
}

fn table_row(
    ui: &mut Ui,
    panel: Id,
    row: &Row,
    columns: &Columns,
    lists: &[Watchlist],
    actions: &mut Vec<ScreenerAction>,
) {
    let ticker = &row.ticker;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let response = ui.interact(rect, row_id(panel, &ticker.symbol), Sense::click());
    let response = crate::ui::accessibility::label(response, &ticker.symbol);
    if ui.is_rect_visible(rect) {
        paint_row(ui, rect, row, columns, response.hovered());
    }
    if response.clicked() {
        actions.push(ScreenerAction::Open(instrument(ticker)));
    }
    row_menu(ui, &response, ticker, lists, actions);
}

fn paint_row(ui: &Ui, rect: Rect, row: &Row, columns: &Columns, hovered: bool) {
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
    for (column, right) in edges {
        let (text, color, weight, width) = match column {
            Column::Price => (
                market_price_text(DataSource::Binance, &ticker.symbol, ticker.last),
                theme::text_primary(),
                MEDIUM,
                columns.price,
            ),
            Column::Change => match row.change_percent {
                Some(percent) => (
                    format!("{percent:+.2}%"),
                    change_color(percent),
                    MEDIUM,
                    columns.change,
                ),
                None => (
                    "—".to_owned(),
                    theme::text_tertiary(),
                    REGULAR,
                    columns.change,
                ),
            },
            Column::Trades => (
                compact_number(ticker.trades as f64),
                theme::text_secondary(),
                REGULAR,
                columns.trades,
            ),
            Column::Volume | Column::Ticker => (
                compact_number(ticker.quote_volume),
                theme::text_secondary(),
                REGULAR,
                columns.volume,
            ),
        };
        put(
            kit::digits(ui, &text, size::BODY, weight, color, width),
            right,
        );
    }

    // The coin, then what it is quoted in, quieter: "BTC USDT".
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
            // On the coin's baseline.
            pos2(left + coin_width + 3.0, coin_baseline - baseline(&quote)),
            quote,
            Color32::PLACEHOLDER,
        );
    }
}

/// Where a one-line galley's baseline is, from its top.
fn baseline(galley: &egui::Galley) -> f32 {
    galley
        .rows
        .first()
        .and_then(|row| Some(row.pos.y + row.row.glyphs.first()?.pos.y))
        .unwrap_or(galley.size().y)
}

/// A rise in the theme's up colour, a fall in its down colour; no move stays quiet.
fn change_color(percent: f64) -> Color32 {
    if percent > 0.0 {
        theme::up()
    } else if percent < 0.0 {
        theme::down()
    } else {
        theme::text_secondary()
    }
}

/// The coin and the currency it is quoted in: `BTCUSDT.P` is `BTC` and `USDT`. A symbol that
/// does not start with its coin is shown whole.
fn split_pair(ticker: &ScreenerTicker) -> (&str, &str) {
    let pair = ticker.symbol.strip_suffix(".P").unwrap_or(&ticker.symbol);
    match pair.strip_prefix(ticker.base.as_str()) {
        Some(quote) if !ticker.base.is_empty() => (&pair[..ticker.base.len()], quote),
        _ => (pair, ""),
    }
}

/// A row's right-click menu: the watchlist's own actions for a market.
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

/// "Add to Watchlist": every list, checked where the market already is. Picking a list leaves
/// the menu open, so a market can join several in one visit.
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

/// The line under the rows: how many markets pass the floor and when they came, or why the
/// last poll failed over the rows it kept. `None` while there is nothing to say.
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
    // Every line of it: a long error wraps rather than being cut.
    job.wrap.max_width = (ui.available_width() - 2.0 * MARGIN).max(40.0);
    Some(ui.painter().layout_job(job))
}

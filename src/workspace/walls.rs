//! The walls panel of a tab, and the walls on its charts.

use super::ChartWorkspace;
use crate::host::walls::{WallsHost, Want};
use crate::model::walls::{Threshold, market_of};
use crate::model::watchlist::WatchlistInstrument;
use crate::ui::ChartCard;
use crate::ui::walls::{self, WallsAction, WallsState};
use degenview_market_core::InstrumentId;
use degenview_market_core::exchange::Market;
use degenview_market_core::lock::lock;
use eframe::egui;

#[derive(Default)]
pub(super) struct WallsPane {
    visible: bool,
    state: Option<WallsState>,
    pub(super) host: Option<WallsHost>,
}

impl WallsPane {
    pub(super) fn is_visible(&self) -> bool {
        self.visible
    }

    pub(super) fn toggle(&mut self) {
        self.visible = !self.visible;
    }
}

impl ChartWorkspace {
    pub fn set_walls(&mut self, host: &WallsHost) {
        if self.walls.host.is_none() {
            self.walls.host = Some(host.clone());
        }
    }

    pub(super) fn show_walls_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pane = &mut self.walls;
        let Some(host) = pane.host.as_ref().filter(|_| pane.visible) else {
            return;
        };
        let id = egui::Id::unique(("walls", self.id));
        // A tab starts with the filters last chosen in any tab and then keeps its own.
        let state = pane
            .state
            .get_or_insert_with(|| WallsState::new(lock(&self.store).walls_filters(), id));
        let want = Want::Scan(state.filters.min_volume);
        let snapshot = host.watch(ctx, state.filters.market, want);
        let minimum = walls::minimum_width(ui, &state.filters.hidden);
        let actions = egui::Panel::right(id)
            .resizable(true)
            .default_size(minimum.max(520.0))
            .min_size(minimum)
            .max_size(760.0)
            .frame(
                egui::Frame::new()
                    .fill(crate::ui::theme::chrome())
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| {
                let watchlist = lock(&self.watchlist);
                let now_ms = crate::clock::now_ms();
                walls::show(ui, state, &snapshot, watchlist.lists(), now_ms)
            })
            .inner;
        self.apply_walls_actions(actions, ctx);
    }

    fn apply_walls_actions(&mut self, actions: Vec<WallsAction>, ctx: &egui::Context) {
        let mut watchlist_actions = Vec::new();
        for action in actions {
            match action {
                WallsAction::Close => self.walls.visible = false,
                WallsAction::Open(item, threshold) => self.open_with_walls(&item, threshold),
                WallsAction::Market(action) => watchlist_actions.push(action),
                WallsAction::SetFilters(filters) => {
                    let _ = lock(&self.store).set_walls_filters(&filters);
                }
            }
        }
        self.apply_watchlist_actions(watchlist_actions, ctx);
    }

    /// Opens a market as a watchlist's row does, and shows on its chart the walls the panel lists:
    /// with other limits the one clicked could be missing there.
    fn open_with_walls(&mut self, item: &WatchlistInstrument, threshold: Threshold) {
        self.open_watchlist_instrument(item);
        let focused = self.resolved_focused_id();
        let shown = self
            .charts
            .iter_mut()
            .filter(|chart| {
                InstrumentId::new(chart.source, &chart.symbol).is_same_market(&item.instrument)
            })
            .max_by_key(|chart| Some(chart.id) == focused);
        if let Some(chart) = shown {
            let walls = &mut chart.chart.appearance_mut().canvas.walls;
            walls.visible = true;
            walls.threshold = threshold;
        }
    }
}

/// The book `card` draws walls of. A replay draws none: the book of that time is not known.
fn wanted(card: &ChartCard, instrument: &InstrumentId, replays: bool) -> Option<(Market, String)> {
    let shows = card.appearance().canvas.walls.visible && !replays;
    market_of(instrument.source, &instrument.symbol).filter(|_| shows)
}

/// Gives a card the walls of its market. A chart that shows none asks for none.
pub(super) fn feed(
    host: Option<&WallsHost>,
    ctx: &egui::Context,
    card: &mut ChartCard,
    instrument: &InstrumentId,
    replays: bool,
) {
    let asked = host.zip(wanted(card, instrument, replays));
    let book = asked.map(|(host, (market, symbol))| {
        let snapshot = host.watch(ctx, market, Want::Pair(symbol.clone()));
        (snapshot, symbol)
    });
    let book = book
        .as_ref()
        .map(|(snapshot, symbol)| (snapshot.as_ref(), symbol.as_str()));
    card.set_walls(book, crate::clock::now_ms());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::walls::Filters;
    use crate::workspace::test_support::empty_workspace;
    use degenview_market_core::DataSource;

    fn item(symbol: &str) -> WatchlistInstrument {
        WatchlistInstrument::from_market(DataSource::Binance, symbol, symbol)
    }

    fn walls_of(tab: &ChartWorkspace, symbol: &str) -> Vec<crate::model::walls::WallLines> {
        tab.charts
            .iter()
            .filter(|chart| chart.symbol == symbol)
            .map(|chart| chart.chart.appearance().canvas.walls)
            .collect()
    }

    #[test]
    fn a_row_opens_its_market_with_the_walls_the_panel_lists() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        let open = |tab: &mut ChartWorkspace, symbol: &str, size: f64| {
            let threshold = Threshold {
                size,
                ..Threshold::default()
            };
            tab.apply_walls_actions(vec![WallsAction::Open(item(symbol), threshold)], &ctx);
        };
        open(&mut tab, "BTCUSDT.P", 5e6);
        let [walls] = walls_of(&tab, "BTCUSDT.P")[..] else {
            panic!("one chart of the market");
        };
        assert!(walls.visible);
        assert_eq!(walls.threshold.size, 5e6);

        open(&mut tab, "ETHUSDT.P", 2e6);
        assert_eq!(tab.charts.len(), 1, "the focused chart moves to it");
        assert_eq!(walls_of(&tab, "ETHUSDT.P")[0].threshold.size, 2e6);
    }

    #[test]
    fn walls_open_on_the_focused_chart_of_two_that_show_the_market() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        for _ in 0..2 {
            tab.add_chart_with_symbol("BTCUSDT.P", DataSource::Binance);
        }
        let first = tab.charts[0].id;
        tab.focus_chart(first);
        let action = WallsAction::Open(item("BTCUSDT.P"), Threshold::default());
        tab.apply_walls_actions(vec![action], &ctx);
        let visible: Vec<bool> = walls_of(&tab, "BTCUSDT.P")
            .iter()
            .map(|walls| walls.visible)
            .collect();
        assert_eq!(visible, [true, false]);
    }

    #[test]
    fn a_chart_asks_for_a_book_only_while_it_shows_one() {
        let mut card = ChartCard::default();
        let perpetual = InstrumentId::new(DataSource::Binance, "BTCUSDT.P");
        assert_eq!(wanted(&card, &perpetual, false), None, "off by default");
        card.appearance_mut().canvas.walls.visible = true;
        assert_eq!(
            wanted(&card, &perpetual, false),
            Some((Market::Perpetual, "BTCUSDT.P".to_owned()))
        );
        assert_eq!(wanted(&card, &perpetual, true), None, "in a replay");
        let elsewhere = InstrumentId::new(DataSource::Bybit, "BTCUSDT");
        assert_eq!(wanted(&card, &elsewhere, false), None);
    }

    #[test]
    fn a_new_tab_starts_with_the_filters_last_chosen() {
        let ctx = egui::Context::default();
        let mut tab = empty_workspace(1);
        let chosen = Filters {
            min_volume: 5e6,
            ..Filters::default()
        };
        tab.apply_walls_actions(vec![WallsAction::SetFilters(chosen.clone())], &ctx);
        assert_eq!(lock(&tab.store).walls_filters(), chosen);
    }
}

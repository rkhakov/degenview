//! Linked symbols (`ChartSyncSettings::symbol`): the market one chart is given is given to the
//! others. Only a change made to a chart is carried over, at the places that make one: the symbol
//! picker, a watchlist, Tab Linking and the switch itself. A chart added keeps the market it was
//! added with. Cards and CoinMarketCap's gauges neither lead nor follow.

use super::{Chart, MarketState};
use crate::model::IndicatorConfig;
use crate::workspace::ChartWorkspace;
use crate::workspace::undo::Snapshot;
use degenview_market_core::{DataSource, InstrumentId};

impl Chart {
    /// Whether the chart takes part in linked symbols.
    pub(in crate::workspace) fn shares_symbol(&self) -> bool {
        self.is_market() && self.source != DataSource::CoinMarketCap
    }

    /// Whether the chart shows `market`, with the same choices of a prediction market.
    pub(in crate::workspace) fn shows(&self, market: &MarketState) -> bool {
        self.source == market.source
            && InstrumentId::new(self.source, &self.symbol)
                .is_same_market(&InstrumentId::new(market.source, &market.symbol))
            && self.pm_series == market.pm_series
    }

    /// Gives the chart another chart's market, as `replace_market` gives it a picked one: a market
    /// that takes no indicators leaves it without the ones it had. The caller reloads the candles.
    fn take_market(&mut self, market: MarketState) {
        self.swap_market(market);
        if !self.source.takes_indicators() {
            self.indicators = IndicatorConfig::default();
            self.chart.set_pine_instances(Vec::new());
        }
    }
}

impl ChartWorkspace {
    /// With symbols linked, puts the market of `leader` on every other chart that takes part, and
    /// starts them loading. The focus stays where it is. Returns what each chart that changed held
    /// before, for an undo step.
    pub(in crate::workspace) fn follow_symbol(&mut self, leader: u64) -> Vec<(u64, Snapshot)> {
        if !self.sync.symbol {
            return Vec::new();
        }
        let Some(market) = self
            .charts
            .iter()
            .find(|chart| chart.id == leader && chart.shares_symbol())
            .map(Chart::market_state)
        else {
            return Vec::new();
        };
        let mut before = Vec::new();
        for chart in &mut self.charts {
            if chart.id == leader || !chart.shares_symbol() || chart.shows(&market) {
                continue;
            }
            before.push((chart.id, Snapshot::market_of(chart)));
            chart.take_market(market.clone());
        }
        for (chart_id, _) in &before {
            self.reload_market(*chart_id);
        }
        before
    }

    /// The chart a change of the linked symbol is made on: the focused one if it takes part,
    /// else the first that does. Never a card or a gauge, which keep what they show.
    pub(in crate::workspace) fn symbol_leader(&self) -> Option<u64> {
        self.focused_market_chart()
            .filter(|chart| chart.shares_symbol())
            .or_else(|| self.charts.iter().find(|chart| chart.shares_symbol()))
            .map(|chart| chart.id)
    }

    /// The chart a market arriving from outside the grid (a watchlist row, Tab Linking) goes to
    /// when it changes the linked symbol. `None` when symbols are not linked, or `source` is a
    /// gauge's, which the charts do not share.
    pub(in crate::workspace) fn linked_target(&self, source: DataSource) -> Option<u64> {
        (self.sync.symbol && source != DataSource::CoinMarketCap)
            .then(|| self.symbol_leader())
            .flatten()
    }

    /// Linking the symbols puts every chart on the focused one's market at once, so that the
    /// switch never says something the charts do not show: one undo step.
    pub(in crate::workspace) fn link_symbols(&mut self) {
        let Some(leader) = self.symbol_leader() else {
            return;
        };
        let followed = self.follow_symbol(leader);
        self.history.record_change(leader, followed);
    }
}

#[cfg(test)]
mod tests {
    use crate::model::ChartSyncSettings;
    use crate::model::portfolio::card::{CardKind, PortfolioCard};
    use crate::model::tab::link::{LinkColor, LinkSignal};
    use crate::model::watchlist::WatchlistInstrument;
    use crate::workspace::ChartWorkspace;
    use crate::workspace::test_support::{chart_with_drawings, drawing_ids, empty_workspace};
    use degenview_market::error::ProviderError;
    use degenview_market_core::DataSource;
    use eframe::egui;

    fn row(symbol: &str) -> WatchlistInstrument {
        WatchlistInstrument::from_market(DataSource::Binance, symbol, symbol)
    }

    fn symbols(workspace: &ChartWorkspace) -> Vec<&str> {
        workspace
            .charts
            .iter()
            .filter(|chart| chart.is_market())
            .map(|chart| chart.symbol.as_str())
            .collect()
    }

    fn link(workspace: &mut ChartWorkspace) {
        let linked = ChartSyncSettings {
            symbol: true,
            ..workspace.sync
        };
        workspace.set_sync(linked);
    }

    /// Three market charts and the ids of their first two, the second focused.
    fn tab() -> (ChartWorkspace, u64, u64) {
        let mut workspace = empty_workspace(1);
        let first = chart_with_drawings(&mut workspace, "BTCUSDT", &[1]);
        let second = chart_with_drawings(&mut workspace, "ETHUSDT", &[]);
        chart_with_drawings(&mut workspace, "SOLUSDT", &[]);
        workspace.focused = Some(second);
        (workspace, first, second)
    }

    #[test]
    fn linking_symbols_puts_every_chart_on_the_focused_market_in_one_step() {
        let (mut workspace, first, second) = tab();
        workspace.add_card(PortfolioCard::new(CardKind::Value, None));
        workspace.focused = Some(second);
        link(&mut workspace);

        assert_eq!(symbols(&workspace), ["ETHUSDT"; 3]);
        assert_eq!(workspace.focused, Some(second));
        assert!(
            workspace
                .charts
                .last()
                .is_some_and(|chart| chart.card.is_some())
        );

        workspace.undo();
        assert_eq!(symbols(&workspace), ["BTCUSDT", "ETHUSDT", "SOLUSDT"]);
        assert_eq!(drawing_ids(&workspace, first), [1]);
        assert_eq!(workspace.focused, Some(second), "a follower takes no focus");
        assert!(!workspace.history.can_undo());
    }

    #[test]
    fn a_pick_on_one_chart_is_followed_and_taken_back_together() {
        let (mut workspace, first, _) = tab();
        link(&mut workspace);
        let steps = workspace.history.steps();

        assert!(workspace.replace_chart_market(first, &row("XRPUSDT"), None));
        assert_eq!(symbols(&workspace), ["XRPUSDT"; 3]);
        assert_eq!(workspace.history.steps(), steps + 1);

        workspace.undo();
        assert_eq!(symbols(&workspace), ["ETHUSDT"; 3]);
        workspace.redo();
        assert_eq!(symbols(&workspace), ["XRPUSDT"; 3]);
    }

    #[test]
    fn removing_a_chart_leaves_the_others_their_step() {
        let (mut workspace, first, second) = tab();
        link(&mut workspace);
        workspace.replace_chart_market(second, &row("XRPUSDT"), None);
        workspace.remove_chart(second);
        workspace.undo();

        assert_eq!(symbols(&workspace), ["ETHUSDT"; 2]);
        assert_eq!(workspace.charts[0].id, first);
    }

    #[test]
    fn a_chart_added_keeps_the_market_it_was_added_with() {
        let (mut workspace, ..) = tab();
        link(&mut workspace);
        chart_with_drawings(&mut workspace, "XRPUSDT", &[]);

        assert_eq!(
            symbols(&workspace),
            ["ETHUSDT", "ETHUSDT", "ETHUSDT", "XRPUSDT"]
        );
    }

    #[test]
    fn a_gauge_neither_leads_nor_follows() {
        let (mut workspace, first, _) = tab();
        workspace.charts[0].source = DataSource::CoinMarketCap;
        workspace.focused = Some(first);
        link(&mut workspace);

        assert_eq!(symbols(&workspace), ["BTCUSDT", "ETHUSDT", "ETHUSDT"]);
    }

    #[test]
    fn a_watchlist_row_moves_the_whole_tab_even_where_one_chart_shows_it() {
        let (mut workspace, ..) = tab();
        link(&mut workspace);
        chart_with_drawings(&mut workspace, "XRPUSDT", &[]);
        workspace.focused = Some(workspace.charts[0].id);
        workspace.open_watchlist_instrument(&row("XRPUSDT"));

        assert_eq!(symbols(&workspace), ["XRPUSDT"; 4]);
    }

    #[test]
    fn a_watchlist_row_never_overwrites_a_focused_gauge() {
        let (mut workspace, first, _) = tab();
        workspace.charts[0].source = DataSource::CoinMarketCap;
        link(&mut workspace);
        workspace.focused = Some(first);
        workspace.open_watchlist_instrument(&row("ETHUSDT"));
        workspace.open_watchlist_instrument(&row("XRPUSDT"));

        assert_eq!(workspace.charts[0].source, DataSource::CoinMarketCap);
        assert_eq!(symbols(&workspace), ["BTCUSDT", "XRPUSDT", "XRPUSDT"]);
    }

    #[test]
    fn a_gauges_own_row_leaves_the_linked_charts_alone() {
        let (mut workspace, first, _) = tab();
        workspace.charts[0].source = DataSource::CoinMarketCap;
        link(&mut workspace);
        let gauge = workspace.favorite_item(&workspace.charts[0]);
        workspace.focused = Some(first);
        workspace.open_watchlist_instrument(&gauge);

        assert_eq!(symbols(&workspace), ["BTCUSDT", "ETHUSDT", "ETHUSDT"]);
        assert_eq!(workspace.focused, Some(first));
    }

    #[test]
    fn a_delivery_goes_past_a_focused_gauge_to_the_linked_charts() {
        let ctx = egui::Context::default();
        let (mut workspace, first, _) = tab();
        workspace.charts[0].source = DataSource::CoinMarketCap;
        link(&mut workspace);
        workspace.focused = Some(first);
        workspace.set_link(Some(LinkColor::Orange));
        let signal = LinkSignal::Market(Box::new(row("XRPUSDT")));
        assert!(workspace.apply_link(1, &signal, &ctx));

        assert_eq!(workspace.charts[0].source, DataSource::CoinMarketCap);
        assert_eq!(symbols(&workspace), ["BTCUSDT", "XRPUSDT", "XRPUSDT"]);
        assert_eq!(workspace.focused, Some(first));
    }

    #[test]
    fn a_failed_delivery_keeps_what_was_done_to_the_indicators_meanwhile() {
        let ctx = egui::Context::default();
        let (mut workspace, _, second) = tab();
        workspace.set_link(Some(LinkColor::Orange));
        let signal = LinkSignal::Market(Box::new(row("NOPEUSDT")));
        assert!(workspace.apply_link(1, &signal, &ctx));
        let index = workspace.chart_index(second).unwrap();
        workspace.charts[index]
            .chart
            .add_pine_instance(None, "Added while loading", "plot(close)");
        refuse(&mut workspace, second);
        workspace.tick_link_probation();

        let index = workspace.chart_index(second).unwrap();
        assert_eq!(workspace.charts[index].symbol, "ETHUSDT");
        assert_eq!(workspace.charts[index].chart.pine_instances().len(), 1);
    }

    #[test]
    fn a_failed_delivery_leaves_no_indicator_on_a_chart_that_takes_none() {
        let ctx = egui::Context::default();
        let (mut workspace, _, second) = tab();
        let index = workspace.chart_index(second).unwrap();
        workspace.charts[index].source = DataSource::Polymarket;
        workspace.set_link(Some(LinkColor::Orange));
        let signal = LinkSignal::Market(Box::new(row("NOPEUSDT")));
        assert!(workspace.apply_link(1, &signal, &ctx));
        let index = workspace.chart_index(second).unwrap();
        workspace.charts[index]
            .chart
            .add_pine_instance(None, "Added while loading", "plot(close)");
        refuse(&mut workspace, second);
        workspace.tick_link_probation();

        let index = workspace.chart_index(second).unwrap();
        assert_eq!(workspace.charts[index].source, DataSource::Polymarket);
        assert!(workspace.charts[index].chart.pine_instances().is_empty());
    }

    #[test]
    fn a_delivery_of_the_market_shown_brings_the_linked_charts_along() {
        let ctx = egui::Context::default();
        let (mut workspace, ..) = tab();
        link(&mut workspace);
        chart_with_drawings(&mut workspace, "XRPUSDT", &[]);
        workspace.focused = Some(workspace.charts[0].id);
        workspace.set_link(Some(LinkColor::Orange));
        let signal = LinkSignal::Market(Box::new(row("ETHUSDT")));
        assert!(workspace.apply_link(1, &signal, &ctx));

        assert_eq!(symbols(&workspace), ["ETHUSDT"; 4]);
        assert!(workspace.link_state.probation.is_none());
    }

    #[test]
    fn a_watchlist_row_never_overwrites_a_focused_card() {
        let mut workspace = empty_workspace(1);
        chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        let card = PortfolioCard::new(CardKind::Value, None);
        let card_id = workspace.add_card(card).chart_id;
        workspace.open_watchlist_instrument(&row("ETHUSDT"));

        let kept = workspace.charts.iter().find(|chart| chart.id == card_id);
        assert_eq!(kept.map(|chart| chart.symbol.clone()), Some(card.key()));
        assert_eq!(symbols(&workspace), ["BTCUSDT", "ETHUSDT"]);
    }

    fn refuse(workspace: &mut ChartWorkspace, chart: u64) {
        let index = workspace.chart_index(chart).unwrap();
        workspace.charts[index].inbox = None;
        workspace.charts[index].loading = false;
        workspace.charts[index].error = Some(ProviderError::refused(
            DataSource::Binance,
            "Unknown symbol",
        ));
    }

    #[test]
    fn removing_the_led_chart_does_not_strand_the_others_on_a_dead_market() {
        let ctx = egui::Context::default();
        let (mut workspace, first, second) = tab();
        workspace.sync.symbol = true;
        workspace.set_link(Some(LinkColor::Orange));
        let signal = LinkSignal::Market(Box::new(row("NOPEUSDT")));
        assert!(workspace.apply_link(1, &signal, &ctx));
        workspace.remove_chart(second);
        refuse(&mut workspace, first);
        workspace.tick_link_probation();

        assert_eq!(symbols(&workspace), ["BTCUSDT", "SOLUSDT"]);
    }

    #[test]
    fn a_linked_symbol_that_will_not_load_gives_every_chart_its_own_back() {
        let ctx = egui::Context::default();
        let (mut workspace, first, second) = tab();
        link(&mut workspace);
        // Apart again, so each chart has a market of its own to get back.
        workspace.undo();
        workspace.set_link(Some(LinkColor::Orange));
        let signal = LinkSignal::Market(Box::new(row("NOPEUSDT")));
        assert!(workspace.apply_link(1, &signal, &ctx));
        assert_eq!(symbols(&workspace), ["NOPEUSDT"; 3]);

        refuse(&mut workspace, second);
        workspace.tick_link_probation();

        assert_eq!(symbols(&workspace), ["BTCUSDT", "ETHUSDT", "SOLUSDT"]);
        assert_eq!(drawing_ids(&workspace, first), [1]);
    }
}

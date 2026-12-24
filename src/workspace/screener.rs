use super::ChartWorkspace;
use crate::host::screener::ScreenerHost;
use crate::model::screener::{Basis, Filters};
use crate::model::watchlist::daily_change::{self, day_of};
use crate::service::screener::Want;
use crate::ui::screener::{self, ScreenerAction, ScreenerState};
use degenview_market_core::lock::lock;
use degenview_market_core::market::bucket::Grid;
use eframe::egui;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct ScreenerPane {
    visible: bool,
    state: Option<ScreenerState>,
    host: Option<ScreenerHost>,
    drawn_in: Option<u64>,
}

impl ScreenerPane {
    pub(super) fn is_visible(&self) -> bool {
        self.visible
    }

    pub(super) fn toggle(&mut self) {
        self.visible = !self.visible;
    }
}

impl ChartWorkspace {
    pub fn set_screener(&mut self, host: &ScreenerHost) {
        if self.screener.host.is_none() {
            self.screener.host = Some(host.clone());
        }
    }

    pub(super) fn show_screener_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.screener.visible || self.screener.host.is_none() {
            return;
        }
        let id = egui::Id::unique(("screener", self.id));
        self.prepare_screener(id, ctx.cumulative_frame_nr());
        let watchlist = Arc::clone(&self.watchlist);
        let pane = &mut self.screener;
        let (Some(host), Some(state)) = (pane.host.as_ref(), pane.state.as_mut()) else {
            return;
        };
        let snapshot = host.watch(
            ctx,
            Want {
                market: state.filters.market,
                basis: state.filters.basis,
                min_volume: state.filters.min_volume,
            },
        );
        let today = day_of(Grid::Utc, crate::clock::now_ms());
        let minimum = screener::minimum_width(ui, &state.hidden);
        let mut actions = Vec::new();
        egui::Panel::right(id)
            .resizable(true)
            .default_size(minimum.max(420.0))
            .min_size(minimum)
            .max_size(640.0)
            .frame(
                egui::Frame::new()
                    .fill(crate::ui::theme::chrome())
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| {
                let store = lock(&watchlist);
                actions = screener::show(ui, state, &snapshot, store.lists(), today);
            });
        self.apply_screener_actions(actions, ctx);
    }

    /// A tab starts with the filters last chosen in any tab and then keeps its own, so two tabs can
    /// show two lists. The hidden columns are read again whenever the panel opens: another tab may
    /// have changed them since.
    fn prepare_screener(&mut self, id: egui::Id, frame: u64) {
        let pane = &mut self.screener;
        let state = pane.state.get_or_insert_with(|| {
            let filters = lock(&self.store)
                .screener_filters()
                .unwrap_or_else(|| Filters::new(Basis::from_daily_change(daily_change::active())));
            ScreenerState::new(filters).with_id(id)
        });
        if opens(pane.drawn_in, frame) {
            state.hidden = lock(&self.store).screener_hidden_columns();
        }
        pane.drawn_in = Some(frame);
    }

    fn apply_screener_actions(&mut self, actions: Vec<ScreenerAction>, ctx: &egui::Context) {
        let mut watchlist_actions = Vec::new();
        for action in actions {
            match action {
                ScreenerAction::Close => self.screener.visible = false,
                ScreenerAction::Market(action) => watchlist_actions.push(action),
                ScreenerAction::SetHiddenColumns(hidden) => {
                    let _ = lock(&self.store).set_screener_hidden_columns(&hidden);
                }
                ScreenerAction::SetFilters(filters) => {
                    let _ = lock(&self.store).set_screener_filters(&filters);
                }
            }
        }
        self.apply_watchlist_actions(watchlist_actions, ctx);
    }
}

fn opens(drawn_in: Option<u64>, frame: u64) -> bool {
    drawn_in.is_none_or(|last| last + 1 < frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::screener::Column;
    use crate::workspace::test_support::empty_workspace;
    use degenview_market_core::exchange::Market;

    fn hidden(tab: &ChartWorkspace) -> &[Column] {
        &tab.screener.state.as_ref().expect("shown").hidden
    }

    #[test]
    fn hidden_columns_are_saved_and_reach_a_tab_when_its_panel_opens() {
        let ctx = egui::Context::default();
        let mut first = empty_workspace(1);
        let mut second = empty_workspace(2);
        second.store = first.store.clone();
        first.prepare_screener(egui::Id::unique("first"), 10);
        second.prepare_screener(egui::Id::unique("second"), 10);
        assert!(hidden(&second).is_empty(), "every column at first");

        first.apply_screener_actions(
            vec![ScreenerAction::SetHiddenColumns(vec![Column::Trades])],
            &ctx,
        );
        assert_eq!(
            lock(&first.store).screener_hidden_columns(),
            [Column::Trades],
            "the choice is saved"
        );

        second.prepare_screener(egui::Id::unique("second"), 11);
        assert!(
            hidden(&second).is_empty(),
            "a panel on screen keeps its columns until it opens again"
        );
        second.prepare_screener(egui::Id::unique("second"), 20);
        assert_eq!(
            hidden(&second),
            [Column::Trades],
            "a panel that opens again reads the saved set"
        );
    }

    #[test]
    fn a_new_tab_starts_with_the_filters_last_chosen_and_an_open_one_keeps_its_own() {
        let ctx = egui::Context::default();
        let filters = |tab: &ChartWorkspace| tab.screener.state.as_ref().expect("shown").filters;
        let mut first = empty_workspace(1);
        let mut second = empty_workspace(2);
        let mut third = empty_workspace(3);
        second.store = first.store.clone();
        third.store = first.store.clone();
        first.prepare_screener(egui::Id::unique("first"), 10);
        second.prepare_screener(egui::Id::unique("second"), 10);
        let untouched = filters(&second);

        let chosen = Filters {
            market: Market::Spot,
            min_volume: 1e6,
            ..untouched
        };
        first.apply_screener_actions(vec![ScreenerAction::SetFilters(chosen)], &ctx);
        second.prepare_screener(egui::Id::unique("second"), 20);
        assert_eq!(filters(&second), untouched, "its panel opened again");
        third.prepare_screener(egui::Id::unique("third"), 20);
        assert_eq!(filters(&third), chosen);
    }

    #[test]
    fn a_panel_opens_when_it_was_not_drawn_the_frame_before() {
        assert!(opens(None, 7), "first shown");
        assert!(opens(Some(3), 7), "shown again, or its tab back in front");
        assert!(!opens(Some(6), 7), "drawn every frame");
        assert!(!opens(Some(7), 7), "drawn twice in one frame");
    }
}

//! The screener panel of a tab: whether it shows, its controls, and drawing it at the right of
//! the window. The feed is the app's (`host::screener`), shared by every tab; a panel that is not
//! drawn stops renewing its lease, so a closed one costs no requests. What it asks for is carried
//! out as the watchlist's own actions.

use super::ChartWorkspace;
use crate::host::screener::ScreenerHost;
use crate::model::screener::Basis;
use crate::model::watchlist::daily_change::{self, day_of};
use crate::service::screener::Want;
use crate::ui::screener::{self, ScreenerAction, ScreenerState};
use crate::ui::watchlist::sidebar::WatchlistAction;
use degenview_market_core::lock::lock;
use degenview_market_core::market::bucket::Grid;
use eframe::egui;
use std::sync::Arc;

/// What a tab holds of the panel. A tab always starts with it closed, and nothing of it is saved
/// but the hidden columns, an app setting every tab shares.
#[derive(Default)]
pub(super) struct ScreenerPane {
    visible: bool,
    /// Made when the panel first shows, on the daily change chosen in Settings.
    state: Option<ScreenerState>,
    host: Option<ScreenerHost>,
    /// The frame of its window the panel was last drawn in (`Context::cumulative_frame_nr`).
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
    /// Gives the tab the feed every window shares. Cheap to call every frame.
    pub fn set_screener(&mut self, host: &ScreenerHost) {
        if self.screener.host.is_none() {
            self.screener.host = Some(host.clone());
        }
    }

    /// The panel at the right while it is shown.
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
                market: state.market,
                basis: state.basis,
                min_volume: state.min_volume,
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

    /// Makes the panel's state the first time it shows, on the daily change chosen in Settings,
    /// and gives it the saved hidden columns whenever it opens (first shown, shown again, or its
    /// tab back in front): another tab may have hidden or shown some since. `frame` is its
    /// window's frame (`Context::cumulative_frame_nr`).
    fn prepare_screener(&mut self, id: egui::Id, frame: u64) {
        let pane = &mut self.screener;
        let state = pane.state.get_or_insert_with(|| {
            ScreenerState::new(Basis::from_daily_change(daily_change::active())).with_id(id)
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
                ScreenerAction::Open(item) => watchlist_actions.push(WatchlistAction::Open(item)),
                ScreenerAction::AddChart(item) => {
                    watchlist_actions.push(WatchlistAction::AddChart(item));
                }
                ScreenerAction::OpenInNewTab(item) => {
                    watchlist_actions.push(WatchlistAction::OpenInNewTab(item));
                }
                ScreenerAction::CreateAlert(item) => {
                    watchlist_actions.push(WatchlistAction::CreateAlert(item));
                }
                ScreenerAction::AddToList { list, item } => {
                    watchlist_actions.push(WatchlistAction::AddToList { list, item });
                }
                // The panel already shows the new set; the other tabs read it when theirs opens.
                ScreenerAction::SetHiddenColumns(hidden) => {
                    let _ = lock(&self.store).set_screener_hidden_columns(&hidden);
                }
            }
        }
        self.apply_watchlist_actions(watchlist_actions, ctx);
    }
}

/// Whether a panel drawn now, in its window's frame `frame`, was not on screen in the frame before
/// (or ever, when `drawn_in` is `None`).
fn opens(drawn_in: Option<u64>, frame: u64) -> bool {
    drawn_in.is_none_or(|last| last + 1 < frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::screener::Column;
    use crate::workspace::test_support::empty_workspace;

    /// The hidden columns of `tab`'s panel.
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
    fn a_panel_opens_when_it_was_not_drawn_the_frame_before() {
        assert!(opens(None, 7), "first shown");
        assert!(opens(Some(3), 7), "shown again, or its tab back in front");
        assert!(!opens(Some(6), 7), "drawn every frame");
        assert!(!opens(Some(7), 7), "drawn twice in one frame");
    }
}

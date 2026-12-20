//! A card being dragged over the grid: what is under it, the cue for that, and the move on release.

use super::ChartCommand;
use crate::ui::workspace::grid::drop::{self, DropTarget};
use crate::workspace::ChartWorkspace;
use eframe::egui;
use std::time::Instant;

impl ChartWorkspace {
    /// While a chart is dragged: finds what is under the pointer, draws its cue (an insert
    /// line, or the new line's strip and its preview) and, on release, queues the move.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn drive_grid_drag(
        &mut self,
        ctx: &egui::Context,
        dragged: Option<u64>,
        grid_rect: egui::Rect,
        mut zones: drop::Zones,
        can_add_line: bool,
        previewed: Option<u64>,
        commands: &mut Vec<ChartCommand>,
    ) {
        let Some(dragged) = dragged else {
            return;
        };
        // The press is spent on the drag: nothing else answers it.
        if crate::ui::kit::focus::take_escape(ctx) {
            egui::DragAndDrop::clear_payload(ctx);
            self.grid_drag.reset();
            return;
        }
        if can_add_line && zones.new_line.is_none() {
            zones.new_line = Some(drop::new_line_zone(grid_rect, zones.split));
        }
        let target = ctx
            .pointer_latest_pos()
            .and_then(|pos| zones.target_at(pos));
        if let Some(wait) = self.grid_drag.hover(dragged, target, Instant::now()) {
            ctx.request_repaint_after(wait);
        }

        // Cues sit above the cards, on the grid's own layer.
        let painter_ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::unique("grid-drop-cues"),
            egui::UiBuilder::new()
                .layer_id(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::unique("grid-drop-cues-layer"),
                ))
                .max_rect(grid_rect),
        );
        if can_add_line
            && previewed.is_none()
            && let Some(strip) = zones.new_line
        {
            let active = target == Some(DropTarget::NewLine);
            drop::new_line_strip(&painter_ui, strip, zones.split, active);
        }
        // No mark before the card in hand: dropping it there leaves it where it is.
        let over_itself =
            matches!(target, Some(DropTarget::Before { chart, .. }) if chart == dragged);
        if !over_itself && let Some(mark) = target.and_then(|target| zones.insert_mark(target)) {
            drop::insert_line(&painter_ui, mark);
        }
        if let Some(chart) = self.charts.iter().find(|chart| chart.id == dragged) {
            drop::drag_label(ctx, &chart.display_title());
        }
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);

        if ctx.input(|input| input.pointer.any_released()) {
            match target {
                Some(DropTarget::Before { line, chart }) if chart != dragged => {
                    commands.push(ChartCommand::Move {
                        chart_id: dragged,
                        to_line: line,
                        before: Some(chart),
                    });
                }
                Some(DropTarget::Append { line }) => commands.push(ChartCommand::Move {
                    chart_id: dragged,
                    to_line: line,
                    before: None,
                }),
                Some(DropTarget::NewLine) => commands.push(ChartCommand::NewLine(dragged)),
                _ => {}
            }
            self.grid_drag.reset();
        }
    }
}

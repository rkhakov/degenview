//! The edges between the grid's lines, and between the cards of one line: a drag on one moves
//! room between the two it separates, a double click evens them out. Nothing is changed while the
//! drag lasts: the grid is drawn from a preview and the new sizes are handed over on release, so
//! autosave never sees a half-made drag.

use crate::i18n::tr;
use crate::ui::theme;
use crate::ui::workspace::grid::{length, part};
use degenview_chart_core::grid::{self, ChartGrid, ChartLine, Split};
use eframe::egui::{self, CursorIcon, Id, Rect, Response, Role, Sense, Ui, Vec2, WidgetInfo};

/// How far either side of an edge the pointer still grabs it.
const GRAB: f32 = 3.0;

/// New sizes for the lines, or for the cards of one line.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Resize {
    /// The line whose cards are sized; `None` sizes the lines.
    line: Option<u64>,
    shares: Vec<u32>,
}

impl Resize {
    pub fn apply(&self, grid: &mut ChartGrid) {
        match self.line {
            Some(line) => grid.set_card_shares(line, &self.shares),
            None => grid.set_line_shares(&self.shares),
        }
    }
}

/// One edge: after the card or line at `index`, in the line `line` for a card.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Edge {
    line: Option<u64>,
    index: usize,
}

impl Edge {
    /// The shares of what the edge separates, as `grid` has them.
    fn shares(self, grid: &ChartGrid) -> Vec<u32> {
        match self.line {
            Some(id) => grid
                .lines
                .iter()
                .find(|line| line.id == id)
                .map(ChartLine::card_shares)
                .unwrap_or_default(),
            None => grid.line_shares(),
        }
    }

    /// Which way what the edge separates lies.
    fn split(self, grid: &ChartGrid) -> Split {
        match self.line {
            Some(_) => grid.split.inside(),
            None => grid.split,
        }
    }
}

/// A drag in progress, and the grid as it found it. Every frame is measured from there, so
/// rounding never builds up over a slow drag.
#[derive(Clone, Debug)]
pub struct EdgeDrag {
    /// The edge's widget, which egui holds for as long as the drag lasts.
    id: Id,
    edge: Edge,
    size: Vec2,
    grid: ChartGrid,
    preview: Resize,
}

impl EdgeDrag {
    /// The sizes to draw while the edge is held.
    pub fn preview(&self) -> &Resize {
        &self.preview
    }
}

/// Ends a drag that should be over before the grid is drawn from it.
///
/// Esc gives it up, and the press is spent on that: ask before the cards are drawn, or a chart
/// takes the key first. And a drag egui no longer holds is dropped: its release came while this
/// grid was not on screen (another tab turned to by keyboard), so no edge ever heard it.
pub fn settle(ctx: &egui::Context, drag: &mut Option<EdgeDrag>) {
    let Some(held) = drag else {
        return;
    };
    let id = held.id;
    if crate::ui::kit::focus::take_escape(ctx) {
        *drag = None;
        ctx.stop_dragging();
    } else if !ctx.is_being_dragged(id) && ctx.drag_stopped_id() != Some(id) {
        *drag = None;
    }
}

/// Lets the pointer take the edges of `grid` laid out in `area`; call after the cards, so an
/// edge wins over the plot under it. Returns the sizes to keep, once.
///
/// `enabled` is off while something else owns the pointer over the charts (a card being dragged,
/// a pick of bars, Select portion): then there are no edges at all.
pub fn show(
    ui: &Ui,
    area: Rect,
    grid: &ChartGrid,
    drag: &mut Option<EdgeDrag>,
    enabled: bool,
) -> Option<Resize> {
    // Charts added or removed, or a window resized, leave a drag's start saying nothing.
    if !enabled
        || drag
            .as_ref()
            .is_some_and(|held| held.grid != *grid || held.size != area.size())
    {
        *drag = None;
    }
    if !enabled {
        return None;
    }
    let mut shown = grid.clone();
    if let Some(held) = drag {
        held.preview.apply(&mut shown);
    }
    let lines = grid::spans(length(area.size(), shown.split), &shown.line_shares());
    let mut kept = None;
    let mut take = |edge: Edge, id: Id, within: Rect, at: f32| {
        let split = edge.split(grid);
        let seam = part(within, split, (at, at));
        let (grab, cursor) = match split {
            Split::Columns => (egui::vec2(GRAB, 0.0), CursorIcon::ResizeColumn),
            Split::Rows => (egui::vec2(0.0, GRAB), CursorIcon::ResizeRow),
        };
        let name = match (edge.line, split) {
            (Some(_), _) => tr!("Resize charts"),
            (None, Split::Columns) => tr!("Resize columns"),
            (None, Split::Rows) => tr!("Resize rows"),
        };
        let response = ui.interact(seam.expand2(grab), id, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(Role::Splitter, true, name));
        kept = kept
            .take()
            .or(follow(ui, &response, edge, area, grid, drag));
        paint(ui, &response, seam, cursor);
    };
    // The cards' edges first: where one meets a line's edge, the line's wins.
    for (line, &span) in shown.lines.iter().zip(&lines) {
        let within = part(area, shown.split, span);
        let inside = shown.split.inside();
        let cards = grid::spans(length(area.size(), inside), &line.card_shares());
        for (index, (_, end)) in cards.iter().enumerate().take(cards.len() - 1) {
            let edge = Edge {
                line: Some(line.id),
                index,
            };
            let id = Id::unique(("grid-card-edge", line.chart_ids()[index]));
            take(edge, id, within, *end);
        }
    }
    for (index, (_, end)) in lines.iter().enumerate().take(lines.len().saturating_sub(1)) {
        let id = Id::unique(("grid-line-edge", shown.lines[index].id));
        take(Edge { line: None, index }, id, area, *end);
    }
    kept
}

/// Carries one edge's pointer into `drag`, and returns the sizes once they are meant.
fn follow(
    ui: &Ui,
    response: &Response,
    edge: Edge,
    area: Rect,
    grid: &ChartGrid,
    drag: &mut Option<EdgeDrag>,
) -> Option<Resize> {
    if response.double_clicked() {
        *drag = None;
        let count = edge.shares(grid).len();
        return Some(Resize {
            line: edge.line,
            shares: vec![1; count],
        });
    }
    if response.drag_started() {
        *drag = Some(EdgeDrag {
            id: response.id,
            edge,
            size: area.size(),
            grid: grid.clone(),
            preview: Resize {
                line: edge.line,
                shares: edge.shares(grid),
            },
        });
    }
    let held = drag.as_mut().filter(|held| held.edge == edge)?;
    if response.dragged()
        && let Some(origin) = ui.input(|input| input.pointer.press_origin())
        && let Some(now) = response.interact_pointer_pos()
    {
        let split = edge.split(grid);
        let shares = grid::drag_edge(
            &edge.shares(grid),
            edge.index,
            length(now - origin, split),
            length(area.size(), split),
            split.min_length(),
        );
        if shares != held.preview.shares {
            held.preview.shares = shares;
            ui.ctx().request_repaint();
        }
    }
    if !response.drag_stopped() {
        return None;
    }
    let held = drag.take()?;
    ui.ctx().request_repaint();
    (held.preview.shares != edge.shares(grid)).then_some(held.preview)
}

/// An edge shows itself only under the pointer: at rest the seam between the cards is all there is.
fn paint(ui: &Ui, response: &Response, line: Rect, cursor: CursorIcon) {
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(cursor);
        let line = line.expand(0.5);
        ui.painter().rect_filled(line, 0.0, theme::text_tertiary());
    }
}

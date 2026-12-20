//! The chart cards of the grid: square, flat panes that fill it edge to edge, told apart only
//! by hairline seams.

use crate::ui::theme;
use eframe::egui::{self, Color32, Margin, Rect, Stroke, StrokeKind, Ui, pos2};

/// Space between a card's edge and its text and controls. A plot takes none of it: it runs to
/// the card's edges, and what is drawn over it keeps this distance itself.
pub const PADDING: i8 = 7;

/// How strongly an outline's colour shows: enough to find the card, not to compete with it.
const OUTLINE_STRENGTH: f32 = 0.45;

/// Draws one card of the grid that fills `grid` over the whole of `ui`, with `contents` inside it.
/// `outline` marks the card out (focus, replay).
pub fn show<R>(
    ui: &mut Ui,
    grid: Rect,
    outline: Option<Color32>,
    contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let card = ui.max_rect();
    ui.painter().rect_filled(card, 0.0, theme::surface());
    let inner = contents(ui);
    let painter = ui.painter();
    // Each card draws the seam to its right and below it, so none is drawn twice and none lies on
    // the grid's own edge.
    let seam = |from, to| painter.rect_filled(Rect::from_min_max(from, to), 0.0, theme::border());
    if card.right() < grid.right() - 0.5 {
        seam(pos2(card.right() - 1.0, card.top()), card.right_bottom());
    }
    if card.bottom() < grid.bottom() - 0.5 {
        seam(pos2(card.left(), card.bottom() - 1.0), card.right_bottom());
    }
    if let Some(color) = outline {
        let stroke = Stroke::new(1.0, color.gamma_multiply(OUTLINE_STRENGTH));
        painter.rect_stroke(card, 0.0, stroke, StrokeKind::Inside);
    }
    inner
}

/// Keeps a card's text and controls [`PADDING`] away from its edges.
pub fn padded<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(Margin::same(PADDING))
        .show(ui, contents)
        .inner
}

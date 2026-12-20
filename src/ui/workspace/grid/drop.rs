//! Drag-and-drop affordances for the chart grid, as the Swift app draws them. Nothing shows
//! until a chart is being dragged; then the cards' halves and the grid's last edge become drop
//! targets, each with its own cue: an accent line where the chart would land, and a strip (on the
//! right for columns, at the foot for rows) that, held over for a moment, previews the new line.

use crate::i18n::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, SEMIBOLD, size};
use crate::ui::theme;
use crate::ui::workspace::grid::{length, part};
use degenview_chart_core::grid::{self, Split};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Shape, Stroke, Ui, pos2, vec2};
use std::time::{Duration, Instant};

/// How deep the new line's strip is while a chart is dragged (Swift `gridNewColumnDropWidth`).
const NEW_LINE_STRIP: f32 = 56.0;
/// How long the pointer must rest on the strip before the new line is previewed.
pub const PREVIEW_DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DropTarget {
    /// Insert before `chart` in `line`.
    Before {
        line: u64,
        chart: u64,
    },
    /// Append to the end of `line`.
    Append {
        line: u64,
    },
    NewLine,
}

/// One line as it was drawn: where it is and where its cards are, in order.
pub struct LineZone {
    pub id: u64,
    pub rect: Rect,
    pub cards: Vec<(u64, Rect)>,
}

/// Where a drop would land for each place the pointer can be.
#[derive(Default)]
pub struct Zones {
    pub split: Split,
    pub lines: Vec<LineZone>,
    /// The strip at the last edge (or, while previewed, the placeholder line).
    pub new_line: Option<Rect>,
}

/// The strip at the last edge of `grid` that takes a card into a new line.
pub fn new_line_zone(grid: Rect, split: Split) -> Rect {
    let end = length(grid.size(), split);
    part(grid, split, (end - NEW_LINE_STRIP, end))
}

impl Zones {
    /// Where `card` begins and ends along its line.
    fn span(&self, card: Rect) -> (f32, f32) {
        match self.split.inside() {
            Split::Columns => (card.left(), card.right()),
            Split::Rows => (card.top(), card.bottom()),
        }
    }

    /// The strip wins over the grid beneath it. Within a line the first half of a card inserts
    /// before it and the second half after it.
    pub fn target_at(&self, pos: Pos2) -> Option<DropTarget> {
        if self.new_line.is_some_and(|rect| rect.contains(pos)) {
            return Some(DropTarget::NewLine);
        }
        let line = self.lines.iter().find(|zone| zone.rect.contains(pos))?;
        let spans: Vec<(f32, f32)> = line
            .cards
            .iter()
            .map(|(_, card)| self.span(*card))
            .collect();
        let (at, _) = self.span(Rect::from_min_max(pos, pos));
        Some(match line.cards.get(grid::drop_place(&spans, at)) {
            Some((chart, _)) => DropTarget::Before {
                line: line.id,
                chart: *chart,
            },
            None => DropTarget::Append { line: line.id },
        })
    }

    /// Where the insert line for `target` goes: 3pt thick along the boundary, inset 8pt from the
    /// sides of the grid's line and kept inside it.
    pub fn insert_mark(&self, target: DropTarget) -> Option<Rect> {
        let (DropTarget::Before { line, .. } | DropTarget::Append { line }) = target else {
            return None;
        };
        let zone = self.lines.iter().find(|zone| zone.id == line)?;
        let (start, end) = self.span(zone.rect);
        let at = match target {
            DropTarget::Before { chart, .. } => {
                let (_, card) = zone.cards.iter().find(|(id, _)| *id == chart)?;
                self.span(*card).0
            }
            _ => end,
        };
        let at = at.clamp(start + 1.5, end - 2.5) - start;
        let mark = part(zone.rect, self.split.inside(), (at - 1.5, at + 1.5));
        Some(match self.split {
            Split::Columns => mark.shrink2(vec2(8.0, 0.0)),
            Split::Rows => mark.shrink2(vec2(0.0, 8.0)),
        })
    }
}

/// What the grid remembers across frames of one drag.
#[derive(Default)]
pub struct GridDrag {
    target: Option<DropTarget>,
    since: Option<Instant>,
    /// The chart whose new line is being previewed: the pointer has rested on the strip.
    previewed: Option<u64>,
}

impl GridDrag {
    pub fn previewed(&self) -> Option<u64> {
        self.previewed
    }

    /// Moves the hover to `target`. Resting on the new line's strip for [`PREVIEW_DELAY`]
    /// previews the line; leaving it ends the preview. Returns how long until the preview
    /// is due, to schedule a repaint.
    pub fn hover(
        &mut self,
        dragged: u64,
        target: Option<DropTarget>,
        now: Instant,
    ) -> Option<Duration> {
        if self.target != target {
            self.target = target;
            self.since = Some(now);
            if target != Some(DropTarget::NewLine) {
                self.previewed = None;
            }
        }
        if target != Some(DropTarget::NewLine) {
            return None;
        }
        let waited = self
            .since
            .map_or(Duration::ZERO, |since| now.duration_since(since));
        if waited >= PREVIEW_DELAY {
            self.previewed = Some(dragged);
            None
        } else {
            Some(PREVIEW_DELAY - waited)
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The accent line that marks where the chart would be inserted.
pub fn insert_line(ui: &Ui, mark: Rect) {
    ui.painter()
        .rect_filled(mark, CornerRadius::same(2), kit::ACCENT);
}

/// The new line's strip: a faint accent wash with a leading rule, a plus and the columns glyph. It
/// deepens and its rule thickens while the pointer is over it.
pub fn new_line_strip(ui: &Ui, rect: Rect, split: Split, active: bool) {
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        0.0,
        theme::with_alpha(kit::ACCENT, if active { 0.16 } else { 0.07 }),
    );
    let rule = if active { 3.0 } else { 1.0 };
    painter.rect_filled(
        part(rect, split, (0.0, rule)),
        0.0,
        theme::with_alpha(kit::ACCENT, 0.75),
    );
    let (plus, glyph) = match split {
        Split::Columns => (vec2(0.0, -16.0), vec2(0.0, 8.0)),
        Split::Rows => (vec2(-16.0, 0.0), vec2(8.0, 0.0)),
    };
    icons::paint(
        painter,
        Rect::from_center_size(rect.center() + plus, vec2(13.0, 13.0)),
        Icon::Plus,
        kit::ACCENT,
    );
    icons::paint(
        painter,
        Rect::from_center_size(rect.center() + glyph, vec2(18.0, 18.0)),
        line_icon(split),
        kit::ACCENT,
    );
}

fn line_icon(split: Split) -> Icon {
    match split {
        Split::Columns => Icon::SplitColumns,
        Split::Rows => Icon::SplitRows,
    }
}

/// The new line's placeholder: a dashed accent card with "New column" or "New row" in it.
pub fn new_line_placeholder(ui: &Ui, rect: Rect, split: Split) {
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, theme::with_alpha(kit::ACCENT, 0.08));
    let stroke = Stroke::new(2.0, kit::ACCENT);
    let edge = rect.shrink(1.0);
    painter.extend(Shape::dashed_line(
        &[
            edge.left_top(),
            edge.right_top(),
            edge.right_bottom(),
            edge.left_bottom(),
            edge.left_top(),
        ],
        stroke,
        7.0,
        5.0,
    ));
    // The line that stands for the card's header.
    painter.extend(Shape::dashed_line(
        &[
            pos2(rect.left() + 10.0, rect.top() + 5.0),
            pos2(
                (rect.right() - 10.0).max(rect.left() + 10.0),
                rect.top() + 5.0,
            ),
        ],
        stroke,
        7.0,
        5.0,
    ));
    let centre = rect.center();
    icons::paint(
        painter,
        Rect::from_center_size(pos2(centre.x, centre.y - 14.0), vec2(26.0, 26.0)),
        line_icon(split),
        kit::ACCENT,
    );
    let label = kit::galley(
        ui,
        match split {
            Split::Columns => tr!("New column"),
            Split::Rows => tr!("New row"),
        },
        size::HEADLINE,
        SEMIBOLD,
        kit::ACCENT,
        rect.width(),
    );
    painter.galley(
        pos2(centre.x - label.size().x / 2.0, centre.y + 12.0),
        label,
        kit::ACCENT,
    );
}

/// A small label that follows the pointer while a chart is dragged, so it is clear what is
/// being moved.
pub fn drag_label(ctx: &egui::Context, label: &str) {
    let Some(pos) = ctx.pointer_latest_pos() else {
        return;
    };
    egui::Area::new(egui::Id::unique("chart-drag-label"))
        .order(egui::Order::Tooltip)
        .fixed_pos(pos + vec2(14.0, 14.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(
                    kit::ACCENT.r(),
                    kit::ACCENT.g(),
                    kit::ACCENT.b(),
                    235,
                ))
                .corner_radius(10.0)
                .inner_margin(egui::Margin::symmetric(10, 4))
                .shadow(egui::Shadow {
                    offset: [0, 3],
                    blur: 10,
                    spread: 0,
                    color: Color32::from_black_alpha(80),
                })
                .show(ui, |ui| {
                    ui.label(kit::text(
                        label,
                        size::SUBHEADLINE + 1.0,
                        SEMIBOLD,
                        Color32::WHITE,
                    ));
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One line of two cards, 400 long and 100 across.
    fn zones(split: Split) -> Zones {
        let rect = match split {
            Split::Columns => Rect::from_min_size(Pos2::ZERO, vec2(100.0, 400.0)),
            Split::Rows => Rect::from_min_size(Pos2::ZERO, vec2(400.0, 100.0)),
        };
        let card = |span| part(rect, split.inside(), span);
        Zones {
            split,
            lines: vec![LineZone {
                id: 1,
                rect,
                cards: vec![(10, card((0.0, 200.0))), (11, card((200.0, 400.0)))],
            }],
            new_line: Some(part(rect, split, (300.0, 356.0))),
        }
    }

    fn before(chart: u64) -> Option<DropTarget> {
        Some(DropTarget::Before { line: 1, chart })
    }

    #[test]
    fn a_cards_first_half_inserts_before_it_and_its_second_half_after() {
        for split in [Split::Columns, Split::Rows] {
            let zones = zones(split);
            let at = |along: f32, across: f32| {
                zones.target_at(match split {
                    Split::Columns => pos2(across, along),
                    Split::Rows => pos2(along, across),
                })
            };
            assert_eq!(at(50.0, 50.0), before(10));
            assert_eq!(at(150.0, 50.0), before(11));
            assert_eq!(at(250.0, 50.0), before(11));
            assert_eq!(at(350.0, 50.0), Some(DropTarget::Append { line: 1 }));
            assert_eq!(at(50.0, 200.0), None);
        }
    }

    #[test]
    fn the_strip_wins_over_the_grid_beneath_it() {
        let mut zones = zones(Split::Columns);
        zones.lines[0].rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 400.0));
        assert_eq!(
            zones.target_at(pos2(320.0, 100.0)),
            Some(DropTarget::NewLine)
        );
        zones.new_line = None;
        assert_eq!(zones.target_at(pos2(320.0, 50.0)), before(10));
    }

    #[test]
    fn resting_on_the_strip_previews_the_new_line_and_leaving_ends_it() {
        let mut drag = GridDrag::default();
        let start = Instant::now();
        assert_eq!(
            drag.hover(7, Some(DropTarget::NewLine), start),
            Some(PREVIEW_DELAY)
        );
        assert_eq!(drag.previewed(), None);
        let later = start + Duration::from_millis(120);
        assert_eq!(
            drag.hover(7, Some(DropTarget::NewLine), later),
            Some(PREVIEW_DELAY - Duration::from_millis(120))
        );
        assert_eq!(
            drag.hover(7, Some(DropTarget::NewLine), start + PREVIEW_DELAY),
            None
        );
        assert_eq!(drag.previewed(), Some(7));
        // Moving to a card ends it, and coming back starts the wait over.
        drag.hover(
            7,
            Some(DropTarget::Append { line: 1 }),
            start + PREVIEW_DELAY,
        );
        assert_eq!(drag.previewed(), None);
        assert_eq!(
            drag.hover(7, Some(DropTarget::NewLine), start + PREVIEW_DELAY),
            Some(PREVIEW_DELAY)
        );
        drag.reset();
        assert_eq!(drag.previewed(), None);
    }
}

//! What the chart grid draws around its cards: the cards' own frame, the cues of a card being
//! dragged and the edges that resize. Where everything lies is `degenview_chart_core::grid`'s; the
//! helpers here turn its spans into rectangles.

pub mod card;
pub mod drop;
pub mod menu;
pub mod splitter;

use degenview_chart_core::grid::Split;
use eframe::egui::{Rect, Vec2};

/// How much of `size` the parts of a `split` share.
pub fn length(size: Vec2, split: Split) -> f32 {
    match split {
        Split::Columns => size.x,
        Split::Rows => size.y,
    }
}

/// The part of `area` a `split` gives to `from..to` points of its length.
pub fn part(area: Rect, split: Split, (from, to): (f32, f32)) -> Rect {
    match split {
        Split::Columns => {
            Rect::from_x_y_ranges(area.left() + from..=area.left() + to, area.y_range())
        }
        Split::Rows => Rect::from_x_y_ranges(area.x_range(), area.top() + from..=area.top() + to),
    }
}

/// Part `index` of `count` even ones of `area`, `gap` apart.
pub fn even_part(area: Rect, split: Split, count: usize, index: usize, gap: f32) -> Rect {
    let each = (length(area.size(), split) - gap * (count as f32 - 1.0)) / count as f32;
    let from = index as f32 * (each + gap);
    part(area, split, (from, from + each))
}

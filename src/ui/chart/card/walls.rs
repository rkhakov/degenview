//! The walls of a chart's market on its plot: a line at the price of each, from when it was first
//! seen to the edge the price is at, where it says what it is worth. They never stretch the price
//! scale; the nearest one beyond the prices on show is named at the top or the bottom.

use super::frame::FrameLayout;
use super::view::View;
use super::*;
use crate::i18n::tr;
use crate::service::walls::Snapshot;
use crate::ui::chart::canvas::{self, LineStyle};
use crate::ui::market_flow::usd;
use crate::ui::walls::{details, price_text, side_color};
use degenview_market::error::ProviderError;
use degenview_market_core::depth::Side;
use degenview_market_core::walls::Wall;

/// The shortest a line is: one placed while the newest bar forms would have no length.
const SHORTEST: f32 = 50.0;
/// What a size leaves free at the edge: it stands in the margin past the newest bar.
const EDGE: f32 = 4.0;
const PAD: f32 = 5.0;

/// What a chart knows of its market's walls.
#[derive(Clone, Debug, Default)]
pub enum ChartWalls {
    /// It shows none.
    #[default]
    Off,
    /// The market's book is yet to be read.
    Reading,
    Failed(ProviderError),
    /// Each with the minutes of the market's trading it is worth.
    Read {
        symbol: String,
        walls: Vec<(Wall, Option<f64>)>,
    },
}

/// The colour of a side's lines where a chart has none of its own.
pub fn wall_color(side: Side) -> Color32 {
    theme::with_alpha(side_color(side), 0.6)
}

/// A wall where the chart draws it.
pub(super) struct PlacedWall<'a> {
    wall: &'a Wall,
    minutes: Option<f64>,
    y: f32,
    /// Its line, which ends before any size at its height: a plate to break it with would hide the
    /// newest bars where the margin past them is narrow.
    from: f32,
    to: f32,
    /// What it is worth.
    size: Option<(Rect, Arc<egui::Galley>)>,
}

/// The heights at which a size is not cut by the edge of the plot. A wall past them is named.
fn sight(layout: &FrameLayout) -> egui::Rangef {
    let half = layout.style.tag_half_height();
    layout.plot.y_range().shrink(half)
}

impl ChartCard {
    pub fn walls(&self) -> &ChartWalls {
        &self.walls
    }

    /// Takes in what the books say of the market called `symbol` there. `None` where the chart
    /// shows no walls.
    pub fn set_walls(&mut self, book: Option<(&Snapshot, &str)>, now_ms: i64) {
        let Some((snapshot, symbol)) = book else {
            self.walls = ChartWalls::Off;
            return;
        };
        let read = snapshot
            .markets
            .iter()
            .find(|market| market.settled && market.symbol == symbol);
        let Some(market) = read else {
            self.walls = match &snapshot.error {
                Some(error) => ChartWalls::Failed(error.clone()),
                None => ChartWalls::Reading,
            };
            return;
        };
        let before = match &self.walls {
            ChartWalls::Read {
                symbol: held,
                walls,
            } if held == symbol => walls.as_slice(),
            _ => &[],
        };
        let shown = |wall: &Wall| {
            let mut before = before.iter();
            before.any(|(held, _)| (held.side, held.price) == (wall.side, wall.price))
        };
        let threshold = self.appearance.canvas.walls.threshold;
        let walls = market
            .over(&threshold, shown, now_ms)
            .map(|wall| (*wall, market.minutes(wall)))
            .collect();
        self.walls = ChartWalls::Read {
            symbol: symbol.to_owned(),
            walls,
        };
    }

    /// The walls, the largest first: of two sizes that would overlap it is the larger's that is
    /// written.
    pub(super) fn placed_walls(
        &self,
        painter: &egui::Painter,
        bars: &[Kline],
        view: &View,
        layout: &FrameLayout,
    ) -> Vec<PlacedWall<'_>> {
        let ChartWalls::Read { walls, .. } = &self.walls else {
            return Vec::new();
        };
        let plot = layout.plot;
        let sight = sight(layout);
        let mut walls: Vec<&(Wall, Option<f64>)> = walls.iter().collect();
        walls.sort_by(|(a, _), (b, _)| b.notional.total_cmp(&a.notional));
        let mut taken: Vec<Rect> = Vec::new();
        let mut placed = Vec::with_capacity(walls.len());
        for (wall, minutes) in walls {
            let y = view.scale.y(wall.price.as_f64());
            let sized = self.appearance.canvas.walls.sizes && sight.contains(y);
            let size = sized
                .then(|| {
                    let text = self.wall_text(painter, usd(wall.notional), wall, layout);
                    (self.wall_text_rect(&text, y, &view.scale, layout), text)
                })
                .filter(|(rect, _)| !taken.iter().any(|other| other.intersects(*rect)));
            taken.extend(size.as_ref().map(|(rect, _)| *rect));
            placed.push(PlacedWall {
                wall,
                minutes: *minutes,
                y,
                from: plot.left(),
                to: plot.right(),
                size,
            });
        }
        let slots = view.slots(plot);
        for wall in &mut placed {
            let crossed = taken.iter().filter(|size| size.y_range().contains(wall.y));
            wall.to = crossed.map(|size| size.left()).fold(wall.to, f32::min);
            // The bar that was forming at the time.
            let bar = bars.partition_point(|bar| bar.open_time <= wall.wall.since.ms());
            let seen = slots.centre(bar.saturating_sub(1) as f64);
            wall.from = seen.min(wall.to - SHORTEST).max(wall.from);
        }
        placed
    }

    fn wall_text(
        &self,
        painter: &egui::Painter,
        text: String,
        wall: &Wall,
        layout: &FrameLayout,
    ) -> Arc<egui::Galley> {
        let ink = self.wall_color(wall.side).to_opaque();
        painter.layout_no_wrap(text, layout.style.price_font(), ink)
    }

    /// Where `text` stands at the height `y`: at the edge, left of the arrow of an alert there.
    fn wall_text_rect(
        &self,
        text: &egui::Galley,
        y: f32,
        scale: &PriceScale,
        layout: &FrameLayout,
    ) -> Rect {
        let height = 2.0 * layout.style.tag_half_height();
        let size = Vec2::new(text.size().x + 2.0 * PAD, height);
        let mut alerts = self.alert_lines.iter().map(|line| scale.y(line.price));
        let edge = if alerts.any(|alert| (alert - y).abs() < height) {
            lines::HANDLE_ROOM
        } else {
            EDGE
        };
        let centre = Pos2::new(layout.plot.right() - edge - size.x / 2.0, y);
        Rect::from_center_size(centre, size)
    }

    fn wall_color(&self, side: Side) -> Color32 {
        let walls = &self.appearance.canvas.walls;
        let chosen = match side {
            Side::Bid => walls.bid,
            Side::Ask => walls.ask,
        };
        chosen.map_or_else(|| wall_color(side), canvas::rgba)
    }

    /// The lines, as thick as their orders are strong: a point at three times the usual order,
    /// four at twelve times.
    pub(super) fn paint_wall_lines(&self, painter: &egui::Painter, walls: &[PlacedWall]) {
        for placed in walls {
            let width = (placed.wall.strength as f32 / 3.0).clamp(1.0, 4.0);
            let line = LineStyle {
                stroke: Stroke::new(width, self.wall_color(placed.wall.side)),
                ..canvas::solid(Color32::PLACEHOLDER)
            };
            canvas::horizontal(painter, (placed.from, placed.to), placed.y, line);
        }
    }

    /// Why the chart draws no walls though it is to show them: a book takes seconds to read, one of
    /// a fine tick a minute, and may not be served at all.
    pub(super) fn paint_wall_status(&self, painter: &egui::Painter, layout: &FrameLayout) {
        let text = match &self.walls {
            ChartWalls::Reading => tr!("Reading order books…").to_owned(),
            ChartWalls::Failed(error) => provider_message::message(error),
            ChartWalls::Off | ChartWalls::Read { .. } => return,
        };
        let room = self.below_header(layout.plot).shrink(8.0);
        let ink = theme::text_tertiary();
        let font = layout.style.price_font();
        let mut job = egui::text::LayoutJob::simple(text, font, ink, room.width() / 2.0);
        job.halign = egui::Align::RIGHT;
        painter.galley(room.right_top(), painter.layout_job(job), ink);
    }

    /// What the orders are worth, and the nearest wall beyond the prices on show at the edge of
    /// `room`, the part of the plot no header or marker covers. Returns what to say where the
    /// pointer is on either.
    pub(super) fn paint_wall_sizes(
        &self,
        painter: &egui::Painter,
        walls: &[PlacedWall],
        layout: &FrameLayout,
        scale: &PriceScale,
        room: egui::Rangef,
    ) -> Vec<HoverTarget> {
        let sight = sight(layout);
        let now_ms = crate::clock::now_ms();
        let mut targets: Vec<HoverTarget> = Vec::new();
        if !self.appearance.canvas.walls.sizes {
            return targets;
        }
        let write = |rect: Rect, text: &Arc<egui::Galley>, placed: &PlacedWall| {
            let at = rect.center() - text.size() / 2.0;
            painter.galley(at, text.clone(), Color32::PLACEHOLDER);
            let text = details(placed.wall, placed.minutes, now_ms);
            HoverTarget { rect, text }
        };
        for placed in walls {
            if let Some((rect, text)) = &placed.size {
                targets.push(write(*rect, text, placed));
            }
        }

        let above = walls.iter().filter(|placed| placed.y < sight.min);
        let below = walls.iter().filter(|placed| placed.y > sight.max);
        let half = layout.style.tag_half_height();
        let nearest = [
            (
                "↑",
                above.max_by(|a, b| a.y.total_cmp(&b.y)),
                room.min + half + 2.0,
                half,
            ),
            (
                "↓",
                below.min_by(|a, b| a.y.total_cmp(&b.y)),
                room.max - half - 2.0,
                -half,
            ),
        ];
        for (arrow, placed, edge, step) in nearest {
            let Some(placed) = placed else { continue };
            let (price, size) = (price_text(placed.wall.price), usd(placed.wall.notional));
            let name = format!("{arrow} {price} · {size}");
            let text = self.wall_text(painter, name, placed.wall, layout);
            // On a line it would read as that line's.
            let free = (0..)
                .map(|steps| edge + steps as f32 * step)
                .take_while(|y| room.contains(*y))
                .map(|y| self.wall_text_rect(&text, y, scale, layout))
                .find(|rect| {
                    let mut lines = walls.iter().map(|wall| wall.y);
                    let mut taken = targets.iter().map(|other| other.rect);
                    !lines.any(|y| rect.y_range().contains(y))
                        && !taken.any(|other| other.intersects(*rect))
                });
            if let Some(rect) = free {
                targets.push(write(rect, &text, placed));
            }
        }
        targets
    }
}

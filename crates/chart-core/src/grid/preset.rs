//! The grid shapes offered by name, TradingView's, and what it takes to bring a grid into one.

use super::line::{ChartGrid, ChartLine, Split};

/// A grid shape: how it is cut into lines, and how many cards each line holds. Every split is even.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Preset {
    split: Split,
    cards: &'static [usize],
}

const fn columns(cards: &'static [usize]) -> Preset {
    Preset {
        split: Split::Columns,
        cards,
    }
}

const fn rows(cards: &'static [usize]) -> Preset {
    Preset {
        split: Split::Rows,
        cards,
    }
}

/// The presets in the order they are offered, those of one number of charts together. A shape that
/// columns can make is one of columns, so a build from before rows shows it right too.
pub const PRESETS: &[Preset] = &[
    columns(&[1]),
    // 2
    columns(&[1, 1]),
    columns(&[2]),
    // 3
    columns(&[1, 1, 1]),
    columns(&[3]),
    columns(&[1, 2]),
    columns(&[2, 1]),
    rows(&[2, 1]),
    rows(&[1, 2]),
    // 4
    columns(&[2, 2]),
    columns(&[4]),
    columns(&[1, 1, 1, 1]),
    columns(&[1, 3]),
    columns(&[3, 1]),
    rows(&[1, 3]),
    rows(&[3, 1]),
    columns(&[1, 1, 2]),
    columns(&[2, 1, 1]),
    rows(&[2, 1, 1]),
    // 5
    rows(&[1, 4]),
    columns(&[1, 1, 1, 1, 1]),
    columns(&[5]),
    columns(&[1, 4]),
    columns(&[4, 1]),
    rows(&[2, 3]),
    rows(&[3, 2]),
    rows(&[4, 1]),
    columns(&[1, 1, 3]),
    columns(&[3, 1, 1]),
    // 6
    columns(&[2, 2, 2]),
    columns(&[1, 1, 1, 1, 1, 1]),
    columns(&[6]),
    columns(&[3, 3]),
    rows(&[2, 4]),
    rows(&[4, 2]),
    // 7
    rows(&[4, 3]),
    columns(&[1, 1, 1, 1, 1, 1, 1]),
    columns(&[1, 6]),
    // 8
    columns(&[2, 2, 2, 2]),
    columns(&[4, 4]),
    columns(&[1, 1, 1, 1, 1, 1, 1, 1]),
    columns(&[8]),
    // 9
    columns(&[3, 3, 3]),
    rows(&[5, 4]),
    columns(&[1, 1, 1, 1, 1, 1, 1, 1, 1]),
    columns(&[9]),
    // 10
    columns(&[2, 2, 2, 2, 2]),
    columns(&[1, 1, 1, 1, 1, 1, 1, 1, 1, 1]),
    columns(&[10]),
    // 12
    columns(&[2, 2, 2, 2, 2, 2]),
    columns(&[4, 4, 4]),
    columns(&[1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1]),
    // 14
    columns(&[2, 2, 2, 2, 2, 2, 2]),
    // 16
    columns(&[2, 2, 2, 2, 2, 2, 2, 2]),
    columns(&[4, 4, 4, 4]),
];

/// What bringing a grid into a preset does to its charts.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Plan {
    /// The charts that stay, the one for the largest place first.
    pub keep: Vec<u64>,
    /// The charts there is no place for.
    pub close: Vec<u64>,
    /// How many places no chart is there to take.
    pub missing: usize,
}

/// How many cards lie across and down, where every line holds as many: the same table whichever way
/// it is cut.
fn table(split: Split, cards: &[usize]) -> Option<(usize, usize)> {
    let &each = cards.first()?;
    cards
        .iter()
        .all(|&count| count == each)
        .then_some(match split {
            Split::Columns => (cards.len(), each),
            Split::Rows => (each, cards.len()),
        })
}

impl Preset {
    pub fn split(self) -> Split {
        self.split
    }

    /// How many cards each line holds.
    pub fn cards(self) -> &'static [usize] {
        self.cards
    }

    pub fn charts(self) -> usize {
        self.cards.iter().sum()
    }

    /// How many cards lie across and down in an even table; `None` for any other shape.
    pub fn table(self) -> Option<(usize, usize)> {
        table(self.split, self.cards)
    }

    /// Whether `grid` already looks like this, with nothing resized.
    pub fn matches(self, grid: &ChartGrid) -> bool {
        let cards: Vec<usize> = grid.lines.iter().map(|line| line.chart_ids.len()).collect();
        let alike = match self.table() {
            Some(shape) => table(grid.split, &cards) == Some(shape),
            None => self.split == grid.split && self.cards == cards,
        };
        alike && grid.sizes().is_empty()
    }

    /// The place of the card that stands out, in reading order: the first one alone in its line,
    /// or simply the first.
    fn largest(self) -> usize {
        self.cards
            .iter()
            .position(|&count| count == 1)
            .map_or(0, |line| self.cards[..line].iter().sum())
    }

    /// Which charts of `grid` stay: `first` before all, for it takes the largest place, and the
    /// others in reading order.
    pub fn plan(self, grid: &ChartGrid, first: Option<u64>) -> Plan {
        let mut keep: Vec<u64> = grid.charts().collect();
        if let Some(position) = keep.iter().position(|&chart| Some(chart) == first) {
            let chart = keep.remove(position);
            keep.insert(0, chart);
        }
        let close = keep.split_off(keep.len().min(self.charts()));
        Plan {
            missing: self.charts() - keep.len(),
            keep,
            close,
        }
    }

    /// This shape holding `charts`: the first in the largest place, the others along each line and
    /// then to the next. Charts short of the shape leave its last places out.
    pub fn arrange(self, charts: &[u64], next_id: &mut u64) -> ChartGrid {
        let mut charts = charts.to_vec();
        if let Some(end) = charts.len().checked_sub(1) {
            charts[..=self.largest().min(end)].rotate_left(1);
        }
        let mut rest = &charts[..];
        let mut lines = Vec::new();
        for &count in self.cards {
            let (here, after) = rest.split_at(count.min(rest.len()));
            rest = after;
            if here.is_empty() {
                break;
            }
            lines.push(ChartLine::new(*next_id, here.to_vec()));
            *next_id += 1;
        }
        let mut grid = ChartGrid {
            lines,
            split: self.split,
        };
        grid.normalize();
        grid
    }
}

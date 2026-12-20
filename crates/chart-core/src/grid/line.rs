//! The lines of the grid, and every way their cards come and go. Membership changes only through
//! here, so a card's share of its line can never drift from its card.

use super::sizes::{average_share, widen_narrow};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Which way a grid is cut into lines.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Split {
    /// Columns side by side.
    #[default]
    Columns,
    /// Rows one above the other.
    Rows,
}

impl Split {
    /// How a line is itself cut into its cards: a column's lie as rows, a row's as columns.
    pub fn inside(self) -> Self {
        match self {
            Self::Columns => Self::Rows,
            Self::Rows => Self::Columns,
        }
    }

    fn is_columns(&self) -> bool {
        *self == Self::Columns
    }
}

/// One line of the chart grid, a column or a row. Chart membership is keyed by the stable chart
/// id, not by a symbol.
///
/// Sizes are written only once the user has given them: an even grid is saved exactly as it was
/// before columns had sizes. The saved names are from when every line was a column.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChartLine {
    pub id: u64,
    pub(super) chart_ids: Vec<u64>,
    /// This line's share of the grid. `None` in every line: an even split.
    #[serde(default, rename = "width", skip_serializing_if = "Option::is_none")]
    pub(super) share: Option<u32>,
    /// Each card's share of the line, in the order of `chart_ids`. Empty: even.
    #[serde(default, rename = "heights", skip_serializing_if = "Vec::is_empty")]
    pub(super) card_shares: Vec<u32>,
}

impl ChartLine {
    pub fn new(id: u64, chart_ids: Vec<u64>) -> Self {
        Self {
            id,
            chart_ids,
            share: None,
            card_shares: Vec::new(),
        }
    }

    /// The charts, top to bottom in a column and left to right in a row.
    pub fn chart_ids(&self) -> &[u64] {
        &self.chart_ids
    }

    /// Each card's share of the line, one per card.
    pub fn card_shares(&self) -> Vec<u32> {
        if self.card_shares.len() == self.chart_ids.len() {
            self.card_shares.clone()
        } else {
            vec![1; self.chart_ids.len()]
        }
    }

    /// Puts `chart` at `place`. A line the user has sized gives the newcomer the average share.
    fn insert(&mut self, place: usize, chart: u64) {
        let place = place.min(self.chart_ids.len());
        if !self.card_shares.is_empty() {
            let share = average_share(&self.card_shares);
            self.card_shares.insert(place, share);
        }
        self.chart_ids.insert(place, chart);
    }

    /// Takes the card at `place` out, with its share.
    fn take(&mut self, place: usize) -> (u64, Option<u32>) {
        let share = (!self.card_shares.is_empty()).then(|| self.card_shares.remove(place));
        (self.chart_ids.remove(place), share)
    }

    fn place_of(&self, chart: u64) -> Option<usize> {
        self.chart_ids.iter().position(|id| *id == chart)
    }
}

/// A tab's charts in their places.
///
/// Saved as a list of `columns`, and `split` only for rows: a build from before rows shows those
/// as columns and keeps every chart.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChartGrid {
    #[serde(rename = "columns")]
    pub lines: Vec<ChartLine>,
    #[serde(default, skip_serializing_if = "Split::is_columns")]
    pub split: Split,
}

fn fresh(next_id: &mut u64) -> u64 {
    let id = *next_id;
    *next_id += 1;
    id
}

impl ChartGrid {
    pub fn columns(lines: Vec<ChartLine>) -> Self {
        Self {
            lines,
            split: Split::Columns,
        }
    }

    /// Every chart, along each line and then to the next: the order a preset fills in.
    pub fn charts(&self) -> impl Iterator<Item = u64> + '_ {
        self.lines
            .iter()
            .flat_map(|line| line.chart_ids.iter().copied())
    }

    /// The line `chart` is in, and its place there.
    fn find(&self, chart: u64) -> Option<(usize, usize)> {
        self.lines
            .iter()
            .enumerate()
            .find_map(|(index, line)| line.place_of(chart).map(|place| (index, place)))
    }

    /// The chart to turn to when `chart` goes: the one after it in its line, else the one before,
    /// else the first of the rest. Ask while `chart` is still in the grid.
    pub fn neighbour(&self, chart: u64) -> Option<u64> {
        let (line, place) = self.find(chart)?;
        let beside = &self.lines[line].chart_ids;
        beside
            .get(place + 1)
            .or_else(|| place.checked_sub(1).and_then(|before| beside.get(before)))
            .copied()
            .or_else(|| self.charts().find(|&other| other != chart))
    }

    /// Adds a line at the end. In a grid the user has sized it takes the average share.
    fn push_line(&mut self, id: u64, chart: u64) {
        let shares: Vec<u32> = self.lines.iter().filter_map(|line| line.share).collect();
        let mut line = ChartLine::new(id, vec![chart]);
        line.share = (!shares.is_empty()).then(|| average_share(&shares));
        self.lines.push(line);
    }

    /// Where a new chart goes: the first two get a line each, the rest fill the shortest line.
    pub fn place(&mut self, chart: u64, next_id: &mut u64) {
        let shortest = self
            .lines
            .iter()
            .enumerate()
            .min_by_key(|(index, line)| (line.chart_ids.len(), *index))
            .map(|(index, _)| index);
        match shortest {
            Some(index) if self.lines.len() >= 2 => {
                let end = self.lines[index].chart_ids.len();
                self.lines[index].insert(end, chart);
            }
            _ => self.push_line(fresh(next_id), chart),
        }
        self.normalize();
    }

    /// Moves `chart` into the line with id `to_line`, before `before` or at its end. A move that
    /// would leave the card where it is changes nothing.
    pub fn move_chart(&mut self, chart: u64, to_line: u64, before: Option<u64>) {
        let Some((from, place)) = self.find(chart) else {
            return;
        };
        let Some(to) = self.lines.iter().position(|line| line.id == to_line) else {
            return;
        };
        let target = before
            .and_then(|before| self.lines[to].place_of(before))
            .unwrap_or(self.lines[to].chart_ids.len());
        if from == to {
            // Before itself or before the card after it is where it already is.
            if target == place || target == place + 1 {
                return;
            }
            // Within a line a card keeps the share it has.
            let line = &mut self.lines[from];
            let (chart, share) = line.take(place);
            let target = if target > place { target - 1 } else { target };
            line.chart_ids.insert(target, chart);
            if let Some(share) = share {
                line.card_shares.insert(target, share);
            }
        } else {
            self.lines[from].take(place);
            self.lines[to].insert(target, chart);
            self.lines.retain(|line| !line.chart_ids.is_empty());
        }
        self.normalize();
    }

    /// Moves `chart` into a line of its own at the end of a grid whose lines share `total` points.
    /// A card alone in its line takes the line, and its share, with it.
    pub fn move_to_new_line(&mut self, chart: u64, next_id: &mut u64, total: f32) {
        let Some((from, place)) = self.find(chart) else {
            return;
        };
        if self.lines[from].chart_ids.len() == 1 {
            let line = self.lines.remove(from);
            self.lines.push(line);
            return;
        }
        self.lines[from].take(place);
        self.push_line(fresh(next_id), chart);
        self.normalize();
        let shares = widen_narrow(total, &self.line_shares(), self.split.min_length());
        self.set_line_shares(&shares);
    }

    /// Takes `chart` out of the grid, and its line with it if that was the last card there.
    pub fn remove(&mut self, chart: u64) {
        if let Some((line, place)) = self.find(chart) {
            self.lines[line].take(place);
            self.lines.retain(|line| !line.chart_ids.is_empty());
            self.normalize();
        }
    }

    /// The saved grid against the charts that actually exist. With none saved, lays the charts out
    /// as a two-column row-major grid. Stale membership is repaired without dropping charts.
    ///
    /// `next_id` mints ids for the lines created here, and is raised past every line id kept, so a
    /// line made later cannot take the id of one that is already there.
    pub fn resolved(saved: Option<&Self>, chart_ids: &[u64], next_id: &mut u64) -> Self {
        if chart_ids.is_empty() {
            return Self::default();
        }
        let Some(saved) = saved.filter(|saved| !saved.lines.is_empty()) else {
            let count = chart_ids.len().min(2);
            let mut columns: Vec<ChartLine> = (0..count)
                .map(|_| ChartLine::new(fresh(next_id), Vec::new()))
                .collect();
            for (index, chart) in chart_ids.iter().enumerate() {
                columns[index % count].chart_ids.push(*chart);
            }
            return Self::columns(columns);
        };
        if let Some(highest) = saved.lines.iter().map(|line| line.id).max() {
            *next_id = (*next_id).max(highest.saturating_add(1));
        }

        let mut grid = Self {
            lines: Vec::new(),
            split: saved.split,
        };
        let valid: HashSet<u64> = chart_ids.iter().copied().collect();
        let mut placed = HashSet::new();
        let mut line_ids = HashSet::new();
        for saved in &saved.lines {
            let sized = saved.card_shares.len() == saved.chart_ids.len();
            let mut line = ChartLine::new(saved.id, Vec::new());
            line.share = saved.share;
            for (place, &chart) in saved.chart_ids.iter().enumerate() {
                if valid.contains(&chart) && placed.insert(chart) {
                    line.chart_ids.push(chart);
                    if sized {
                        line.card_shares.push(saved.card_shares[place]);
                    }
                }
            }
            if line.chart_ids.is_empty() {
                continue;
            }
            if !line_ids.insert(line.id) {
                line.id = fresh(next_id);
            }
            grid.lines.push(line);
        }

        for &chart in chart_ids.iter().filter(|chart| !placed.contains(chart)) {
            if grid.lines.len() < chart_ids.len().min(2) {
                grid.push_line(fresh(next_id), chart);
            } else {
                grid.place(chart, next_id);
            }
        }
        grid.normalize();
        grid
    }
}

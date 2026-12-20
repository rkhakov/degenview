//! How the grid is shared among its lines and a line among its cards.
//!
//! A share is relative to its neighbours'. Nothing is stored while a split is even, so one way of
//! writing "even" exists and an untouched grid never looks changed.

use super::line::{ChartGrid, Split};
use serde::{Deserialize, Serialize};

impl Split {
    /// The least room a drag leaves what lies this way, and the least a new line may start with: a
    /// width for columns, a height for rows.
    pub fn min_length(self) -> f32 {
        match self {
            Self::Columns => 280.0,
            Self::Rows => 120.0,
        }
    }
}

/// The sum the shares of a dragged split are written against: fine enough that a point on the
/// largest screen is many units.
const WHOLE: u64 = 1_000_000;

/// The sizes of one line, apart from what is in it: what makes two arrangements of the same
/// charts differ. The saved names are from when every line was a column.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct LineSizes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heights: Vec<u32>,
}

/// The share a newcomer takes among `shares`.
pub fn average_share(shares: &[u32]) -> u32 {
    let sum: u64 = shares.iter().map(|&share| u64::from(share)).sum();
    let average = sum / shares.len().max(1) as u64;
    u32::try_from(average).unwrap_or(u32::MAX).max(1)
}

impl ChartGrid {
    /// The sizes the user has given, line by line; nothing at all for an even grid.
    pub fn sizes(&self) -> Vec<LineSizes> {
        if self
            .lines
            .iter()
            .all(|line| line.share.is_none() && line.card_shares.is_empty())
        {
            return Vec::new();
        }
        self.lines
            .iter()
            .map(|line| LineSizes {
                width: line.share,
                heights: line.card_shares.clone(),
            })
            .collect()
    }

    /// Each line's share of the grid, one per line.
    pub fn line_shares(&self) -> Vec<u32> {
        self.lines
            .iter()
            .map(|line| line.share.unwrap_or(1))
            .collect()
    }

    /// Brings the grid back to the one form each arrangement has: shares in every line or in none,
    /// for every card of a line or for none, nothing stored for an even split, and a chart on its
    /// own in a column, so the next one opens beside it.
    pub(super) fn normalize(&mut self) {
        let shares: Vec<u32> = self
            .lines
            .iter()
            .filter_map(|line| line.share)
            .filter(|&share| share > 0)
            .collect();
        let average = (!shares.is_empty()).then(|| average_share(&shares));
        for line in &mut self.lines {
            line.share = line.share.filter(|&share| share > 0).or(average);
        }
        if self
            .lines
            .windows(2)
            .all(|pair| pair[0].share == pair[1].share)
        {
            for line in &mut self.lines {
                line.share = None;
            }
        }
        for line in &mut self.lines {
            let usable = line.card_shares.len() == line.chart_ids.len()
                && line.card_shares.iter().all(|&share| share > 0);
            if !usable || line.card_shares.windows(2).all(|pair| pair[0] == pair[1]) {
                line.card_shares.clear();
            }
        }
        if self.charts().nth(1).is_none() {
            self.split = Split::Columns;
        }
    }

    /// Gives the lines the shares `shares`, one per line.
    pub fn set_line_shares(&mut self, shares: &[u32]) {
        if shares.len() != self.lines.len() {
            return;
        }
        for (line, &share) in self.lines.iter_mut().zip(shares) {
            line.share = Some(share);
        }
        self.normalize();
    }

    /// Gives the cards of the line with id `line` the shares `shares`, one per card.
    pub fn set_card_shares(&mut self, line: u64, shares: &[u32]) {
        if let Some(found) = self.lines.iter_mut().find(|found| found.id == line)
            && found.chart_ids.len() == shares.len()
        {
            found.card_shares = shares.to_vec();
            self.normalize();
        }
    }

    /// Whether `total` points have room for one more line, however the lines are sized now.
    pub fn can_add_line(&self, total: f32) -> bool {
        total / (self.lines.len() + 1) as f32 >= self.split.min_length()
    }
}

/// `shares` with every line given `min` of `total` points, the room for it taken from the larger
/// ones in proportion. Left as they are where all are large enough already, or where `total` cannot
/// hold them all at the minimum.
pub fn widen_narrow(total: f32, shares: &[u32], min: f32) -> Vec<u32> {
    let narrow = |(from, to): &(f32, f32)| to - from < min - 0.01;
    if total < min * shares.len() as f32 || !spans(total, shares).iter().any(narrow) {
        return shares.to_vec();
    }
    // Giving one line the minimum leaves less for the rest, which can put another under it.
    let mut held = vec![false; shares.len()];
    loop {
        let room = total - min * held.iter().filter(|&&held| held).count() as f32;
        let sum: u64 = shares
            .iter()
            .zip(&held)
            .filter(|(_, held)| !**held)
            .map(|(&share, _)| u64::from(share))
            .sum();
        let length = |share: u32| room * share as f32 / sum.max(1) as f32;
        let mut more = false;
        for (&share, held) in shares.iter().zip(&mut held) {
            if !*held && length(share) < min {
                *held = true;
                more = true;
            }
        }
        if !more {
            return shares
                .iter()
                .zip(&held)
                .map(|(&share, &held)| {
                    let length = if held { min } else { length(share) };
                    (f64::from(length / total) * WHOLE as f64).round().max(1.0) as u32
                })
                .collect();
        }
    }
}

/// Where each share begins and ends along `total` points. Every edge comes from the running sum,
/// so neighbours meet exactly and the last ends at `total`.
pub fn spans(total: f32, shares: &[u32]) -> Vec<(f32, f32)> {
    let sum: u64 = shares.iter().map(|&share| u64::from(share)).sum();
    if sum == 0 {
        return vec![(0.0, 0.0); shares.len()];
    }
    let at = |before: u64| (f64::from(total.max(0.0)) * before as f64 / sum as f64) as f32;
    let mut before = 0;
    shares
        .iter()
        .map(|&share| {
            let from = at(before);
            before += u64::from(share);
            (from, at(before))
        })
        .collect()
}

/// The shares after dragging the edge between `edge` and the one after it by `delta` points
/// (towards the end when positive), measured from the split `start` the drag began on. The two
/// beside the edge trade room and the rest keep theirs. Neither goes under `min` points, and one
/// already under it does not jump up to it. A drag that moves nothing returns `start` itself.
pub fn drag_edge(start: &[u32], edge: usize, delta: f32, total: f32, min: f32) -> Vec<u32> {
    let sum: u64 = start.iter().map(|&share| u64::from(share)).sum();
    if edge + 1 >= start.len() || sum == 0 || !delta.is_finite() || total.is_nan() || total <= 0.0 {
        return start.to_vec();
    }
    let length = |share: u32| total * share as f32 / sum as f32;
    let grow = (length(start[edge + 1]) - min).max(0.0);
    let shrink = (length(start[edge]) - min).max(0.0);
    let moved = delta.clamp(-shrink, grow);
    if moved == 0.0 {
        return start.to_vec();
    }
    let mut shares: Vec<u32> = start
        .iter()
        .map(|&share| (u64::from(share) * WHOLE / sum).max(1) as u32)
        .collect();
    let pair = shares[edge] + shares[edge + 1];
    let wanted = i64::from(shares[edge]) + (f64::from(moved / total) * WHOLE as f64) as i64;
    shares[edge] = wanted.clamp(1, i64::from(pair) - 1) as u32;
    shares[edge + 1] = pair - shares[edge];
    shares
}

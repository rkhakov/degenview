//! TradingView's chart grids, as DegenView's lines of charts. A layout names its arrangement with a code
//! (`s`, `2h`, `3s`…); the table here is the web app's own: `h(…)` puts its parts side by side,
//! `v(…)` one above the other, and a number is the chart at that place in the layout's list.

use degenview_chart_core::grid::Split;

/// The arrangement of every code.
const ARRANGEMENTS: &[(&str, &str)] = &[
    ("s", "0"),
    ("2h", "h(0 1)"),
    ("2v", "v(0 1)"),
    ("2-1", "v(h(0 2) 1)"),
    ("1-2", "v(0 h(1 2))"),
    ("3h", "h(0 1 2)"),
    ("3v", "v(0 1 2)"),
    ("3s", "h(0 v(1 2))"),
    ("3r", "h(v(0 1) 2)"),
    ("4", "v(h(0 2) h(1 3))"),
    ("4h", "h(0 1 2 3)"),
    ("4v", "v(0 1 2 3)"),
    ("4s", "h(0 v(1 2 3))"),
    ("4s-l", "h(v(1 2 3) 0)"),
    ("1-3", "v(0 h(1 2 3))"),
    ("3-1", "v(h(0 1 2) 3)"),
    ("2-2-l", "h(0 1 v(2 3))"),
    ("2-2-r", "h(v(0 1) 2 3)"),
    ("2-2", "v(h(0 1) v(2 3))"),
    ("1-4", "v(0 h(1 2 3 4))"),
    ("5h", "h(0 1 2 3 4)"),
    ("5v", "v(0 1 2 3 4)"),
    ("5s", "h(0 v(1 2 3 4))"),
    ("5s-l", "h(v(1 2 3 4) 0)"),
    ("2-3", "v(h(0 1) h(2 3 4))"),
    ("3-2", "v(h(0 1 2) h(3 4))"),
    ("4-1", "v(h(0 1 2 3) 4)"),
    ("2-3-l", "h(0 1 v(2 3 4))"),
    ("2-3-r", "h(v(0 1 2) 3 4)"),
    ("6", "v(h(0 2 4) h(1 3 5))"),
    ("6h", "h(0 1 2 3 4 5)"),
    ("6v", "v(0 1 2 3 4 5)"),
    ("6c", "v(h(0 1) h(2 3) h(4 5))"),
    ("2-4", "v(h(0 1) h(2 3 4 5))"),
    ("4-2", "v(h(0 1 2 3) h(4 5))"),
    ("4-3", "v(h(0 1 2 3) h(4 5 6))"),
    ("7h", "h(0 1 2 3 4 5 6)"),
    ("7s", "h(0 v(1 2 3 4 5 6))"),
    ("8", "v(h(0 2 4 6) h(1 3 5 7))"),
    ("8c", "v(h(0 1) h(2 3) h(4 5) h(6 7))"),
    ("8h", "h(0 1 2 3 4 5 6 7)"),
    ("8v", "v(0 1 2 3 4 5 6 7)"),
    ("9s", "v(h(0 1 2) h(3 4 5) h(6 7 8))"),
    ("5-4", "v(h(0 1 2 3 4) h(5 6 7 8))"),
    ("9h", "h(0 1 2 3 4 5 6 7 8)"),
    ("9v", "v(0 1 2 3 4 5 6 7 8)"),
    ("10c5", "v(h(0 2 4 6 8) h(1 3 5 7 9))"),
    ("10h", "h(0 1 2 3 4 5 6 7 8 9)"),
    ("10v", "v(0 1 2 3 4 5 6 7 8 9)"),
    ("12c6", "v(h(0 2 4 6 8 10) h(1 3 5 7 9 11))"),
    ("12c4", "v(h(0 4 8) h(1 5 9) h(2 6 10) h(3 7 11))"),
    ("12h", "h(0 1 2 3 4 5 6 7 8 9 10 11)"),
    ("14c7", "v(h(0 2 4 6 8 10 12) h(1 3 5 7 9 11 13))"),
    ("16c8", "v(h(0 2 4 6 8 10 12 14) h(1 3 5 7 9 11 13 15))"),
    (
        "16c4",
        "v(h(0 4 8 12) h(1 5 9 13) h(2 6 10 14) h(3 7 11 15))",
    ),
];

/// The lines of a grid, each holding chart places in order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Grid {
    pub split: Split,
    pub lines: Vec<Vec<usize>>,
}

impl Grid {
    /// The arrangement `code` names. A code not in the table is laid out as a near-square grid
    /// of `stored` charts.
    pub fn of(code: &str, stored: usize) -> Self {
        ARRANGEMENTS
            .iter()
            .find(|(name, _)| *name == code)
            .map_or_else(
                || Self::square(stored),
                |(_, arrangement)| arranged(arrangement),
            )
    }

    /// `count` charts filled row by row.
    pub fn square(count: usize) -> Self {
        let width = (count as f64).sqrt().ceil().max(1.0) as usize;
        let mut lines = vec![Vec::new(); width.min(count)];
        for place in 0..count {
            lines[place % width].push(place);
        }
        Self {
            split: Split::Columns,
            lines,
        }
    }

    /// Whether the grid has a place for the chart at `place` in the layout's list.
    pub fn shows(&self, place: usize) -> bool {
        self.lines.iter().any(|line| line.contains(&place))
    }
}

/// The lines of one arrangement of the table. Rows that all hold as many charts are a table, which
/// is given as columns: DegenView's own way of cutting one, which every build can show.
fn arranged(arrangement: &str) -> Grid {
    let (outer, parts) = arrangement.split_once('(').unwrap_or(("h", arrangement));
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut rest = parts.strip_suffix(')').unwrap_or(parts);
    while !rest.is_empty() {
        let end = match rest.starts_with(['h', 'v']) {
            true => rest.find(')').map(|at| at + 1),
            false => rest.find(' '),
        };
        let (part, after) = rest.split_at(end.unwrap_or(rest.len()));
        let places = part
            .split(|letter: char| !letter.is_ascii_digit())
            .filter_map(|number| number.parse().ok());
        if part.starts_with(outer) {
            // Cut the same way as what holds it: lines of their own.
            lines.extend(places.map(|place| vec![place]));
        } else {
            lines.push(places.collect());
        }
        rest = after.trim_start();
    }
    let even = lines.windows(2).all(|pair| pair[0].len() == pair[1].len());
    match outer {
        "v" if even => Grid {
            split: Split::Columns,
            lines: (0..lines[0].len())
                .map(|column| lines.iter().map(|row| row[column]).collect())
                .collect(),
        },
        "v" => Grid {
            split: Split::Rows,
            lines,
        },
        _ => Grid {
            split: Split::Columns,
            lines,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_chart_core::grid::PRESETS;

    fn of(code: &str) -> (Split, Vec<Vec<usize>>) {
        let grid = Grid::of(code, 16);
        (grid.split, grid.lines)
    }

    #[test]
    fn h_is_side_by_side_and_v_is_stacked() {
        use Split::{Columns, Rows};
        assert_eq!(of("s"), (Columns, vec![vec![0]]));
        assert_eq!(of("2h"), (Columns, vec![vec![0], vec![1]]));
        assert_eq!(of("2v"), (Columns, vec![vec![0, 1]]));
        assert_eq!(of("3s"), (Columns, vec![vec![0], vec![1, 2]]));
        assert_eq!(of("4"), (Columns, vec![vec![0, 1], vec![2, 3]]));
        assert_eq!(of("2-1"), (Rows, vec![vec![0, 2], vec![1]]));
        assert_eq!(of("2-2"), (Rows, vec![vec![0, 1], vec![2], vec![3]]));
        assert_eq!(of("2-2-l"), (Columns, vec![vec![0], vec![1], vec![2, 3]]));
    }

    #[test]
    fn the_menu_offers_every_shape_tradingview_has() {
        let mut offered: Vec<(Split, Vec<usize>)> = PRESETS
            .iter()
            .map(|preset| (preset.split(), preset.cards().to_vec()))
            .collect();
        for (code, _) in ARRANGEMENTS {
            let grid = Grid::of(code, 0);
            let shape = (grid.split, grid.lines.iter().map(Vec::len).collect());
            let found = offered.iter().position(|preset| *preset == shape);
            offered.remove(found.unwrap_or_else(|| panic!("{code}: {shape:?}")));
        }
        assert_eq!(offered, [], "and no other");
    }

    #[test]
    fn every_arrangement_places_each_chart_once() {
        for (code, arrangement) in ARRANGEMENTS {
            let mut places = Grid::of(code, 0).lines.concat();
            places.sort_unstable();
            assert_eq!(places, (0..places.len()).collect::<Vec<_>>(), "{code}");
            let numbers = arrangement
                .split(|c: char| !c.is_ascii_digit())
                .filter(|part| !part.is_empty())
                .count();
            assert_eq!(places.len(), numbers, "{code}");
        }
    }

    #[test]
    fn an_unknown_code_is_a_square_of_what_is_stored() {
        assert_eq!(Grid::of("99z", 3).lines, [vec![0, 2], vec![1]]);
        assert_eq!(Grid::of("99z", 1).lines, [[0]]);
    }
}

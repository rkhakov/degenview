//! How a tab's charts are arranged: lines of cards, either columns side by side or rows one above
//! the other, and how the room is shared among them. The lines fill the grid, the cards fill their
//! line, and every share is relative, so the same numbers lay out a window of any size.
//!
//! Charts are named by number only. Nothing here knows what a chart shows.

mod drop;
mod line;
mod preset;
mod sizes;

pub use drop::drop_place;
pub use line::{ChartGrid, ChartLine, Split};
pub use preset::{PRESETS, Plan, Preset};
pub use sizes::{LineSizes, average_share, drag_edge, spans, widen_narrow};

#[cfg(test)]
mod tests;

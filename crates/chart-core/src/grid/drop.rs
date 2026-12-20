//! Where a card dragged over a line would land.

/// The place a card dropped at `at` takes among cards spanning `cards` along their line: before the
/// card whose first half is under the pointer, after it for the second half. `cards.len()` is the
/// end of the line.
pub fn drop_place(cards: &[(f32, f32)], at: f32) -> usize {
    cards
        .iter()
        .position(|(from, to)| at < (from + to) / 2.0)
        .unwrap_or(cards.len())
}

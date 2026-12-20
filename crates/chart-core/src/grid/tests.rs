use super::*;
use std::collections::HashSet;

fn ids(grid: &ChartGrid) -> Vec<Vec<u64>> {
    grid.lines
        .iter()
        .map(|line| line.chart_ids().to_vec())
        .collect()
}

fn grid(lines: &[&[u64]]) -> ChartGrid {
    ChartGrid::columns(
        lines
            .iter()
            .enumerate()
            .map(|(index, charts)| ChartLine::new(100 + index as u64, charts.to_vec()))
            .collect(),
    )
}

fn rows(lines: &[&[u64]]) -> ChartGrid {
    ChartGrid {
        split: Split::Rows,
        ..grid(lines)
    }
}

/// The preset of `cards` cut by `split`.
fn preset(split: Split, cards: &[usize]) -> Preset {
    PRESETS
        .iter()
        .copied()
        .find(|preset| preset.split() == split && preset.cards() == cards)
        .expect("a preset")
}

#[test]
fn nothing_saved_gives_two_column_row_major_grid() {
    let grid = ChartGrid::resolved(None, &[1, 2, 3, 4, 5], &mut 10);
    assert_eq!(ids(&grid), vec![vec![1, 3, 5], vec![2, 4]]);
    assert_eq!(grid.split, Split::Columns);
}

#[test]
fn resolution_removes_stale_duplicate_and_empty_membership() {
    let charts = [1, 2, 3, 4];
    let saved = grid(&[&[1, 2, 99], &[2], &[3]]);
    let grid = ChartGrid::resolved(Some(&saved), &charts, &mut 10);
    let flat: Vec<u64> = grid.charts().collect();
    assert_eq!(flat.len(), charts.len());
    assert_eq!(
        flat.into_iter().collect::<HashSet<_>>(),
        HashSet::from(charts)
    );
    assert!(grid.lines.iter().all(|line| !line.chart_ids().is_empty()));
}

#[test]
fn a_line_made_after_loading_never_takes_a_kept_lines_id() {
    // Charts 1 to 4 with columns 5 and 6, as an imported layout numbers them: the highest chart
    // id alone says nothing about the columns.
    let saved = ChartGrid::columns(vec![
        ChartLine::new(5, vec![1, 2]),
        ChartLine::new(6, vec![3, 4]),
    ]);
    let mut next_id = 5;
    let mut grid = ChartGrid::resolved(Some(&saved), &[1, 2, 3, 4], &mut next_id);
    grid.move_to_new_line(2, &mut next_id, 2000.0);
    let line_ids: HashSet<u64> = grid.lines.iter().map(|line| line.id).collect();
    assert_eq!(line_ids.len(), grid.lines.len());
}

#[test]
fn lines_saved_with_one_id_are_given_their_own() {
    let saved = ChartGrid::columns(vec![ChartLine::new(5, vec![1]), ChartLine::new(5, vec![2])]);
    let grid = ChartGrid::resolved(Some(&saved), &[1, 2], &mut 3);
    assert_ne!(grid.lines[0].id, grid.lines[1].id);
}

#[test]
fn new_charts_get_two_columns_and_then_fill_the_shortest() {
    let (mut grid, mut next_id) = (ChartGrid::default(), 10);
    for chart in 1..=5 {
        grid.place(chart, &mut next_id);
    }
    assert_eq!(ids(&grid), vec![vec![1, 3, 5], vec![2, 4]]);
}

#[test]
fn an_unsized_grid_of_columns_is_written_as_it_always_was() {
    let mut grid = grid(&[&[1, 2], &[3]]);
    grid.set_line_shares(&[7, 7]);
    grid.set_card_shares(100, &[3, 3]);
    assert_eq!(
        serde_json::to_string(&grid).unwrap(),
        r#"{"columns":[{"id":100,"chart_ids":[1,2]},{"id":101,"chart_ids":[3]}]}"#
    );
    assert!(grid.sizes().is_empty());
}

#[test]
fn rows_and_sizes_survive_a_round_trip() {
    for mut grid in [grid(&[&[1, 2], &[3]]), rows(&[&[1, 2], &[3]])] {
        grid.set_line_shares(&[3, 1]);
        grid.set_card_shares(100, &[1, 4]);
        let json = serde_json::to_string(&grid).unwrap();
        assert_eq!(serde_json::from_str::<ChartGrid>(&json).unwrap(), grid);
        assert_eq!(
            ChartGrid::resolved(Some(&grid), &[1, 2, 3], &mut 1),
            grid,
            "{json}"
        );
    }
}

#[test]
fn shares_stay_with_their_cards() {
    let mut grid = grid(&[&[1, 2, 3], &[4]]);
    grid.set_card_shares(100, &[10, 20, 30]);

    grid.move_chart(3, 100, Some(1));
    assert_eq!(grid.lines[0].chart_ids(), [3, 1, 2]);
    assert_eq!(grid.lines[0].card_shares(), [30, 10, 20]);

    grid.remove(1);
    assert_eq!(grid.lines[0].card_shares(), [30, 20]);

    // A card arriving takes the average of those there.
    grid.move_chart(4, 100, None);
    assert_eq!(grid.lines[0].card_shares(), [30, 20, 25]);
}

#[test]
fn a_move_that_goes_nowhere_keeps_the_sizes() {
    let mut grid = grid(&[&[1, 2], &[3]]);
    grid.set_line_shares(&[3, 1]);
    grid.set_card_shares(100, &[1, 4]);
    let before = grid.clone();
    for (chart, line, above) in [(1, 100, Some(1)), (1, 100, Some(2)), (2, 100, None)] {
        grid.move_chart(chart, line, above);
        assert_eq!(grid, before);
    }
    grid.move_to_new_line(3, &mut 200, 2000.0);
    assert_eq!(grid, before);
}

#[test]
fn a_new_line_in_a_sized_grid_takes_the_average_share() {
    let mut grid = grid(&[&[1, 2], &[3]]);
    grid.set_line_shares(&[30, 10]);
    grid.move_to_new_line(2, &mut 200, 2000.0);
    assert_eq!(grid.line_shares(), [30, 10, 20]);
}

#[test]
fn a_lone_card_takes_its_share_to_the_end() {
    let mut grid = grid(&[&[1], &[2]]);
    grid.set_line_shares(&[7, 3]);
    grid.move_to_new_line(1, &mut 200, 2000.0);
    assert_eq!(ids(&grid), [vec![2], vec![1]]);
    assert_eq!(grid.line_shares(), [3, 7]);
}

fn lengths_on(total: f32, grid: &ChartGrid) -> Vec<f32> {
    spans(total, &grid.line_shares())
        .iter()
        .map(|(from, to)| (to - from).round())
        .collect()
}

#[test]
fn a_new_line_leaves_a_narrowed_one_usable() {
    for (mut grid, total, sizes) in [
        (grid(&[&[1, 2], &[3]]), 1920.0, [1520, 400]),
        (rows(&[&[1, 2], &[3]]), 900.0, [750, 150]),
    ] {
        grid.set_line_shares(&sizes);
        assert!(grid.can_add_line(total));
        grid.move_to_new_line(2, &mut 200, total);
        let lengths = lengths_on(total, &grid);
        assert_eq!(lengths[1], grid.split.min_length());
        assert!((lengths.iter().sum::<f32>() - total).abs() <= 1.0);
        assert!(lengths[0] > lengths[2], "{lengths:?}");
    }
}

#[test]
fn losing_every_difference_leaves_an_even_grid() {
    let mut grid = grid(&[&[1], &[2]]);
    grid.set_line_shares(&[3, 1]);
    grid.remove(2);
    assert!(grid.sizes().is_empty());
}

#[test]
fn the_last_chart_of_a_grid_of_rows_gets_the_next_one_beside_it() {
    let mut grid = rows(&[&[1, 2], &[3]]);
    grid.remove(1);
    assert_eq!(grid.split, Split::Rows);
    grid.remove(3);
    grid.place(4, &mut 10);
    assert_eq!(grid.split, Split::Columns);
    assert_eq!(ids(&grid), [[2], [4]]);
}

#[test]
fn spans_meet_and_fill_the_whole() {
    let spans = spans(1000.0, &[1, 1, 1]);
    assert_eq!(spans[0].0, 0.0);
    assert_eq!(spans[2].1, 1000.0);
    assert_eq!(spans[0].1, spans[1].0);
    assert_eq!(spans[1].1, spans[2].0);
}

#[test]
fn a_drag_trades_room_between_two_neighbours() {
    let after = drag_edge(&[1, 1, 2], 0, 100.0, 1000.0, 50.0);
    let widths: Vec<f32> = spans(1000.0, &after)
        .iter()
        .map(|(from, to)| (to - from).round())
        .collect();
    assert_eq!(widths, [350.0, 150.0, 500.0]);
}

#[test]
fn a_drag_stops_at_the_minimum() {
    let after = drag_edge(&[1, 1], 0, 10_000.0, 1000.0, 280.0);
    let right = spans(1000.0, &after)[1];
    assert!((right.1 - right.0 - 280.0).abs() < 0.5);
}

#[test]
fn a_drag_that_cannot_move_changes_nothing() {
    // No movement, no edge, no room, and a side already under the minimum.
    assert_eq!(drag_edge(&[1, 1], 0, 0.0, 1000.0, 50.0), [1, 1]);
    assert_eq!(drag_edge(&[1, 1], 1, 10.0, 1000.0, 50.0), [1, 1]);
    assert_eq!(drag_edge(&[1, 1], 0, 10.0, 0.0, 50.0), [1, 1]);
    assert_eq!(drag_edge(&[1, 1], 0, 10.0, 400.0, 280.0), [1, 1]);
}

#[test]
fn another_column_needs_room_for_every_column() {
    let mut grid = grid(&[&[1], &[2]]);
    assert!(grid.can_add_line(900.0));
    assert!(!grid.can_add_line(839.0));
    // A column dragged narrow is widened when the new one arrives, not a reason to refuse it.
    grid.set_line_shares(&[3, 1]);
    assert!(grid.can_add_line(900.0));
}

#[test]
fn shares_are_left_alone_where_nothing_can_or_need_be_widened() {
    assert_eq!(widen_narrow(1200.0, &[2, 1, 1], 280.0), [2, 1, 1]);
    assert_eq!(widen_narrow(500.0, &[3, 1], 280.0), [3, 1]);
}

#[test]
fn a_drop_lands_before_the_first_half_and_after_the_second() {
    let cards = [(0.0, 100.0), (100.0, 300.0)];
    assert_eq!(drop_place(&cards, 10.0), 0);
    assert_eq!(drop_place(&cards, 60.0), 1);
    assert_eq!(drop_place(&cards, 150.0), 1);
    assert_eq!(drop_place(&cards, 250.0), 2);
}

#[test]
fn the_presets_are_grouped_by_count_and_no_two_look_alike() {
    assert!(PRESETS.is_sorted_by_key(|preset| preset.charts()));
    for &preset in PRESETS {
        let charts: Vec<u64> = (1..=preset.charts() as u64).collect();
        let grid = preset.arrange(&charts, &mut 100);
        let alike: Vec<Preset> = PRESETS
            .iter()
            .copied()
            .filter(|other| other.matches(&grid))
            .collect();
        assert_eq!(alike, [preset]);
    }
}

#[test]
fn a_preset_gives_the_first_chart_the_card_that_stands_out() {
    for (split, cards, places) in [
        (Split::Columns, &[1, 2][..], vec![vec![1], vec![2, 3]]),
        (Split::Columns, &[2, 1], vec![vec![2, 3], vec![1]]),
        (Split::Rows, &[2, 1], vec![vec![2, 3], vec![1]]),
        (Split::Rows, &[3, 2], vec![vec![1, 2, 3], vec![4, 5]]),
        (Split::Columns, &[2, 2], vec![vec![1, 2], vec![3, 4]]),
    ] {
        let charts: Vec<u64> = (1..=cards.iter().sum::<usize>() as u64).collect();
        let grid = preset(split, cards).arrange(&charts, &mut 10);
        assert_eq!(ids(&grid), places, "{split:?} {cards:?}");
        assert_eq!(grid.split, split);
    }
}

#[test]
fn a_preset_keeps_the_first_place_for_the_chart_in_hand() {
    let grid = grid(&[&[1, 2], &[3, 4]]);
    assert_eq!(
        preset(Split::Columns, &[1, 2]).plan(&grid, Some(4)),
        Plan {
            keep: vec![4, 1, 2],
            close: vec![3],
            missing: 0,
        }
    );
    assert_eq!(
        preset(Split::Columns, &[2, 2, 2]).plan(&grid, None),
        Plan {
            keep: vec![1, 2, 3, 4],
            close: vec![],
            missing: 2,
        }
    );
}

#[test]
fn a_grid_is_a_preset_until_it_is_resized() {
    let shape = preset(Split::Rows, &[2, 1]);
    let mut grid = shape.arrange(&[1, 2, 3], &mut 10);
    assert!(shape.matches(&grid));
    assert!(!preset(Split::Columns, &[2, 1]).matches(&grid));
    grid.set_line_shares(&[2, 1]);
    assert!(!shape.matches(&grid));
}

#[test]
fn a_table_is_one_preset_whichever_way_it_is_cut() {
    let shape = preset(Split::Columns, &[3, 3]);
    assert!(shape.matches(&rows(&[&[1, 2], &[3, 4], &[5, 6]])));
    assert!(!shape.matches(&rows(&[&[1, 2, 3], &[4, 5, 6]])));
}

#[test]
fn the_chart_after_a_removed_one_is_beside_it() {
    let columns = grid(&[&[1, 2, 3], &[4]]);
    assert_eq!(columns.neighbour(2), Some(3));
    assert_eq!(columns.neighbour(3), Some(2));
    assert_eq!(columns.neighbour(4), Some(1));
    assert_eq!(grid(&[&[1]]).neighbour(1), None);
}

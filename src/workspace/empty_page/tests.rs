use super::*;
use crate::model::SavedView;
use crate::workspace::test_support::empty_workspace;
use degenview_market_core::Timeframe;

fn pass(ctx: &egui::Context, window: egui::ViewportId, body: impl FnMut(&mut egui::Ui)) {
    let input = egui::RawInput {
        viewport_id: window,
        viewports: std::iter::once((window, egui::ViewportInfo::default())).collect(),
        ..Default::default()
    };
    ctx.run_ui(input, body).textures_delta.clear();
}

fn layouts_shown(workspace: &ChartWorkspace) -> usize {
    workspace
        .empty_page
        .data
        .as_ref()
        .map_or(0, |page| page.layouts.len())
}

/// The page reads the saved layouts when it is brought to the front, and not again while it stays
/// there, however long it then goes without a frame: a window draws only when something changes.
#[test]
fn the_page_reads_the_layouts_when_brought_back_never_while_it_stays_up() {
    let ctx = egui::Context::default();
    let window = egui::ViewportId::from_hash_of("tab window");
    let mut workspace = empty_workspace(1);
    pass(&ctx, window, |ui| workspace.show_empty_state(ui));
    assert_eq!(layouts_shown(&workspace), 0);

    // Another tab saves a layout.
    workspace
        .store
        .lock()
        .unwrap()
        .replace_saved_views(&[SavedView {
            id: 7,
            name: "Majors".into(),
            timeframe: Timeframe::HOUR_1,
            created_at_ms: 1_000,
            charts: Vec::new(),
            grid: None,
            candle_count: 0,
            last_opened_at_ms: None,
            autosave: None,
            sync: Default::default(),
        }])
        .unwrap();
    // The page sits a second without a frame; then something draws the window again.
    std::thread::sleep(std::time::Duration::from_secs(1));
    pass(&ctx, window, |ui| workspace.show_empty_state(ui));
    assert_eq!(layouts_shown(&workspace), 0, "the page stayed up");

    // The window draws another tab, then this one again.
    pass(&ctx, window, |_| {});
    pass(&ctx, window, |ui| workspace.show_empty_state(ui));
    assert_eq!(layouts_shown(&workspace), 1, "brought back");
}

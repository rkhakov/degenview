use super::session::PersistedSession;
use super::window::set_window_title;
use super::*;
use crate::workspace::PersistedChart;
use crate::workspace::PersistedWorkspace;
use degenview_chart_core::grid::{ChartGrid, ChartLine, Split};
use degenview_market_core::DataSource;

fn title_commands(ctx: &egui::Context, title: &str) -> usize {
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        set_window_title(ui.ctx(), title.to_owned());
    });
    output.textures_delta.clear();
    output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(0, |viewport| {
            viewport
                .commands
                .iter()
                .filter(|command| matches!(command, egui::ViewportCommand::Title(_)))
                .count()
        })
}

#[test]
fn a_window_is_titled_only_when_its_title_changes() {
    let ctx = egui::Context::default();
    assert_eq!(title_commands(&ctx, "BTCUSDT"), 1);
    // A viewport command asks egui for another frame, so repeating it never lets the app idle.
    assert_eq!(title_commands(&ctx, "BTCUSDT"), 0);
    assert_eq!(title_commands(&ctx, "BTCUSDT"), 0);
    assert_eq!(title_commands(&ctx, "ETHUSDT"), 1);
    assert_eq!(title_commands(&ctx, "ETHUSDT"), 0);
}

/// The theme is chosen in Settings, and a portfolio card's valuation ends on its feed's thread:
/// neither draws a chart window, which shows both.
#[test]
fn the_tab_windows_draw_again_for_a_new_theme_and_a_new_valuation() {
    let store = crate::store::Store::open_in_memory().unwrap();
    let store: crate::store::SharedStore = Arc::new(Mutex::new(store));
    let book = WatchlistQuoteBook::default();
    let coordinator = WatchlistQuoteCoordinator::new(book.clone(), Arc::new(|| {}));
    let rates = FxRateService::live(None);
    let feed = PortfolioQuoteFeed::new(
        book.clone(),
        coordinator.clone(),
        Arc::new(rates),
        Arc::new(|| {}),
    );
    let tab = TabSlot::new(TabContent::Portfolio(Box::new(PortfolioTab::new(1, feed))));
    let mut tabs = TabState::restore(
        vec![tab],
        2,
        Default::default(),
        crate::host::tab::title::TabTitleHost::load(store.clone()),
        crate::host::tab::link::TabLinkHost::load(store),
    );
    let window = tabs.windows().snapshot()[0].0.id;
    let window = crate::host::tab::window::TabWindowHost::viewport_id(window);

    let mut asks = |theme: egui::Theme, app: AppRevisions| {
        let ctx = egui::Context::default();
        ctx.set_theme(theme);
        tabs.tick_quotes(&ctx, &book, &coordinator, app);
        ctx.has_requested_repaint_for(&window)
    };
    let valued = AppRevisions {
        valuations: 1,
        ..Default::default()
    };
    asks(egui::Theme::Dark, Default::default());
    assert!(!asks(egui::Theme::Dark, Default::default()), "no news");
    assert!(asks(egui::Theme::Light, Default::default()));
    assert!(asks(egui::Theme::Light, valued));
    assert!(!asks(egui::Theme::Light, valued));
}

#[test]
fn persisted_session_round_trips() {
    let session = PersistedSession {
        next_id: 3,
        tabs: vec![PersistedTab::Chart(Box::new(PersistedWorkspace {
            id: 2,
            timeframe: Timeframe::HOUR_1,
            watchlist_visible: true,
            watchlist_shows_detail: true,
            watchlist_selected_list: Some(17),
            charts: vec![PersistedChart {
                session: Default::default(),
                timeframe: None,
                id: 1,
                symbol: "ETHUSDT".into(),
                source: DataSource::Binance,
                log_scale: false,
                scale_mode: None,
                scale_inverted: false,
                y_zoom: 1.0,
                indicators: crate::model::IndicatorConfig::default(),
                appearance: crate::model::ChartAppearance::default(),
                drawings: Default::default(),
                pine_instances: Vec::new(),
                candle_count: 0,
                viewport: Default::default(),
                title: None,
                pm_series: Vec::new(),
                image_url: None,
                card: None,
                overlays: Default::default(),
                legend_collapsed: false,
            }],
            grid: ChartGrid::columns(vec![ChartLine::new(10, vec![1])]),
            focused: Some(1),
            next_id: 3,
            sync: Default::default(),
            active_view: Some(9),
            custom_title: None,
            link: None,
            unsaved: None,
            shared: Vec::new(),
            start_blank: false,
        }))],
    };
    let encoded = serde_json::to_string(&session).expect("serialize session");
    let decoded: PersistedSession = serde_json::from_str(&encoded).expect("deserialize session");
    assert_eq!(decoded, session);
}

#[test]
fn a_tab_row_with_a_resized_grid_decodes_as_a_chart_tab() {
    // The row is untagged: a grid field it cannot read would make the whole tab fail.
    let mut grid = ChartGrid {
        lines: vec![ChartLine::new(10, vec![1, 2]), ChartLine::new(11, vec![3])],
        split: Split::Rows,
    };
    grid.set_line_shares(&[3, 1]);
    grid.set_card_shares(10, &[1, 4]);
    let saved = serde_json::to_value(&grid).expect("serialize");
    let row = serde_json::json!({
        "id": 2,
        "timeframe": "Hour",
        "watchlist_visible": false,
        "charts": [],
        "columns": saved["columns"],
        "split": saved["split"],
        "focused": null
    });

    let PersistedTab::Chart(tab) = serde_json::from_value(row).expect("resized tab") else {
        panic!("a chart tab");
    };
    assert_eq!(tab.grid, grid);
}

#[test]
fn old_chart_tab_shape_and_portfolio_tab_both_decode() {
    let old_chart = serde_json::json!({
        "id": 2,
        "timeframe": "Hour",
        "watchlist_visible": true,
        "charts": [],
        "columns": [],
        "focused": null
    });
    let portfolio = serde_json::json!({ "id": 9, "kind": "portfolio" });

    let chart: PersistedTab = serde_json::from_value(old_chart).expect("old chart tab");
    let special: PersistedTab = serde_json::from_value(portfolio).expect("portfolio tab");
    assert!(matches!(chart, PersistedTab::Chart(_)));
    assert_eq!(
        special,
        PersistedTab::Special(PersistedSpecialTab {
            id: 9,
            kind: PersistedSpecialTabKind::Portfolio,
        })
    );
}

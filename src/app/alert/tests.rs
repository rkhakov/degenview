use super::*;
use crate::host::pine::subscription::PineSubscriptionHost;
use crate::model::alert::AlertServiceState;
use degenview_market_core::{DataSource, InstrumentId};
use std::sync::atomic::Ordering;
use std::sync::mpsc;

#[derive(Default)]
struct CountingNotifier(std::sync::atomic::AtomicUsize);

impl Notifier for CountingNotifier {
    fn deliver(
        &self,
        _: &crate::model::alert::notification::NotificationContent,
    ) -> Result<(), String> {
        Ok(())
    }

    fn request_authorization(
        &self,
    ) -> Result<crate::model::alert::AlertNotificationPermission, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(crate::model::alert::AlertNotificationPermission::Unknown)
    }
}

#[test]
fn an_alert_whose_save_never_reached_the_queue_is_an_error_with_no_side_effects() {
    let store = crate::store::Store::open_in_memory().unwrap();
    store.break_alert_queue();
    let counting = Arc::new(CountingNotifier::default());
    let notifier: Arc<dyn Notifier> = counting.clone();
    let registration = AlertRegistration::new(
        notifier,
        BackgroundAlertService::default(),
        AlertRuntimeControl::new(AlertServiceState::Disabled, 0),
    );
    let alert = Box::new(crate::model::alert::PriceAlert::new(
        crate::model::alert::AlertAsset::new(
            degenview_market_core::InstrumentId::new(DataSource::Binance, "BTCUSDT"),
            "BTC",
            "Bitcoin",
        ),
        crate::model::alert::AlertCondition::CrossesAbove { target: 1.0 },
        1,
    ));
    let result = registration.commit_checked(&store, alert, None, None, 1);
    assert!(result.is_err());
    // Give a wrongly spawned authorization thread the chance to show itself.
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(
        counting.0.load(Ordering::SeqCst),
        0,
        "no authorization is requested for an alert that does not exist"
    );
    assert_eq!(
        registration.service_state(),
        AlertServiceState::Disabled,
        "no service setup either"
    );
}

/// The Alerts window open over `store` and `host`, as the app keeps it.
fn open_window(store: crate::store::Store, host: AlertHost) -> AlertsWindowEnv {
    let window = AlertsWindow::default();
    window.open(&egui::Context::default());
    let quote_book = WatchlistQuoteBook::default();
    AlertsWindowEnv {
        window,
        alert_host: Arc::new(Mutex::new(host)),
        registration: AlertRegistration::new(
            Arc::new(CountingNotifier::default()),
            BackgroundAlertService::default(),
            AlertRuntimeControl::new(AlertServiceState::Disabled, 0),
        ),
        fx: SharedFxRates::default(),
        quote_coordinator: WatchlistQuoteCoordinator::new(quote_book.clone(), Arc::new(|| {})),
        quote_book,
        settings_host: Default::default(),
        pine_host: Arc::new(Mutex::new(PineSubscriptionHost::load(&store))),
        store: Arc::new(Mutex::new(store)),
        app_actions: Default::default(),
        market: None,
    }
}

/// Whether a root's turn asks the window for a frame.
fn asks_for_a_frame(env: &AlertsWindowEnv) -> bool {
    let ctx = egui::Context::default();
    super::window::follow(&ctx, env);
    ctx.has_requested_repaint_for(&super::window::alerts_viewport_id())
}

/// What the user saw: an alert deleted in the Alerts window stayed in its list, and in "1 active",
/// until the pointer moved over the window. The window's frame only queues the delete; the runtime
/// applies it on the root's alert turn, after that frame, and nothing asked the window to draw
/// again.
#[test]
fn the_alerts_window_draws_its_list_again_once_the_runtime_has_applied_a_delete() {
    use crate::model::alert::{
        AlertRuntimeCommand, AlertRuntimeCommandPayload, AlertRuntimeHealth, AlertRuntimeOwner,
    };

    let heartbeat = |at: i64| AlertRuntimeHealth {
        owner: AlertRuntimeOwner::App,
        heartbeat_ms: Some(at),
        ..AlertRuntimeHealth::default()
    };
    let store = crate::store::Store::open_in_memory().unwrap();
    let btc = InstrumentId::new(DataSource::Binance, "BTCUSDT");
    let mut host = host_with_alert(&store, &btc, 1.0);
    host.update_health(heartbeat(1_000));
    host.save_if_dirty(&store);
    let id = host.snapshot().alerts[0].id;
    let env = open_window(store, host);
    // The root's alert turn at `at`, which applies what was queued.
    let turn = |at: i64| {
        let store = lock(&env.store);
        let mut host = lock(&env.alert_host);
        host.drain_commands(&store, at);
        host.update_health(heartbeat(at));
        host.save_if_dirty(&store);
    };
    // Its first frame lists the alert.
    asks_for_a_frame(&env);

    turn(2_000);
    assert!(
        !asks_for_a_frame(&env),
        "a turn that only moves the heartbeat leaves the window asleep"
    );

    // Delete… in the alert's row: the window's frame queues the command and ends.
    lock(&env.store)
        .enqueue_alert_command(&AlertRuntimeCommand::new(
            AlertRuntimeCommandPayload::Delete(id),
            2_500,
        ))
        .unwrap();
    turn(3_000);
    assert!(lock(&env.alert_host).snapshot().alerts.is_empty());
    assert!(
        asks_for_a_frame(&env),
        "the window draws its list again, without the deleted alert"
    );
}

/// An active price alert on `instrument`, saved and applied as the root's alert turn does.
fn host_with_alert(
    store: &crate::store::Store,
    instrument: &InstrumentId,
    target: f64,
) -> AlertHost {
    use crate::model::alert::{
        AlertAsset, AlertCondition, AlertRuntimeCommand, AlertRuntimeCommandPayload, PriceAlert,
    };
    let alert = PriceAlert::new(
        AlertAsset::new(instrument.clone(), "BTC", "Bitcoin"),
        AlertCondition::CrossesAbove { target },
        1,
    );
    store
        .enqueue_alert_command(&AlertRuntimeCommand::new(
            AlertRuntimeCommandPayload::Save {
                alert: Box::new(alert),
                baseline: Some(target - 1.0),
            },
            1,
        ))
        .unwrap();
    let mut host = AlertHost::load(store, 1);
    host.drain_commands(store, 1_000);
    host.save_if_dirty(store);
    host
}

/// `price` as the latest quote of `instrument`, as the quote feed writes it.
fn quote(
    book: &WatchlistQuoteBook,
    instrument: &InstrumentId,
    price: f64,
    freshness: crate::model::watchlist::quote::Freshness,
) {
    book.apply(HashMap::from([(
        instrument.key(),
        crate::model::watchlist::quote::WatchlistQuote {
            last: Some(price),
            timestamp_ms: Some(1_500),
            freshness,
            ..Default::default()
        },
    )]));
}

/// What the user saw: an alert's "5.0% away", and the price-alert sheet's current price, stayed as
/// they were when the window last drew until the pointer moved over it. Quotes arrive on the
/// feed's thread and the root's turns, and nothing asked the window to draw again. It draws when
/// what it shows of a market moved, not for every quote of every market.
#[test]
fn the_alerts_window_draws_again_when_a_price_it_shows_moves() {
    use crate::model::alert::{
        AlertAsset, AlertCondition, AlertCurrency, AlertRuntimeCommand, AlertRuntimeCommandPayload,
        PriceAlert, PriceUnit,
    };
    use crate::model::watchlist::quote::Freshness::{Live, Stale};
    use crate::ui::alert::editor::PriceAlertEditorState;

    let store = crate::store::Store::open_in_memory().unwrap();
    let btc = InstrumentId::new(DataSource::Binance, "BTCUSDT");
    let eth = InstrumentId::new(DataSource::Binance, "ETHUSDT");
    let host = host_with_alert(&store, &btc, 105.0);
    let env = open_window(store, host);
    let book = env.quote_book.clone();
    quote(&book, &btc, 100.0, Live);
    // Its first frame lists the alert, 5.0% away.
    asks_for_a_frame(&env);

    quote(&book, &eth, 2_000.0, Live);
    assert!(!asks_for_a_frame(&env), "a market the window does not list");
    quote(&book, &btc, 100.001, Live);
    assert!(!asks_for_a_frame(&env), "still 5.0% away");
    quote(&book, &btc, 101.0, Live);
    assert!(asks_for_a_frame(&env), "now 4.0% away");
    assert!(!asks_for_a_frame(&env), "drawn already");
    quote(&book, &btc, 101.0, Stale);
    assert!(asks_for_a_frame(&env), "waiting for data");

    // An alert priced in euros shows no distance, but its badge says whether ETH's price is live.
    let mut euros = PriceAlert::new(
        AlertAsset::new(eth.clone(), "ETH", "Ethereum"),
        AlertCondition::CrossesAbove { target: 3_000.0 },
        2,
    );
    euros.unit = PriceUnit::Converted(AlertCurrency::Eur);
    lock(&env.store)
        .enqueue_alert_command(&AlertRuntimeCommand::new(
            AlertRuntimeCommandPayload::Save {
                alert: Box::new(euros),
                baseline: None,
            },
            2,
        ))
        .unwrap();
    lock(&env.alert_host).drain_commands(&lock(&env.store), 2_000);
    assert!(asks_for_a_frame(&env), "the window lists it");
    quote(&book, &eth, 2_000.0, Stale);
    assert!(asks_for_a_frame(&env), "its badge waits for data");
    quote(&book, &eth, 2_000.0, Live);
    assert!(asks_for_a_frame(&env), "and is active again");

    // Edit… on an ETH alert: the sheet the window shows has drawn its current price.
    let mut editor =
        PriceAlertEditorState::new(AlertAsset::new(eth.clone(), "ETH", "Ethereum"), None);
    editor.feed_from_book(&book, &HashMap::new());
    env.window.edit(editor);
    assert!(!asks_for_a_frame(&env), "the sheet shows ETH's price");
    quote(&book, &eth, 2_001.0, Live);
    assert!(asks_for_a_frame(&env), "ETH moved");
}

/// What the user saw: a trigger's "Webhooks 0/1 delivered" stayed so in the History tab after the
/// post landed, until the pointer moved over the window. The attempt ends on a thread of its own,
/// or in the background agent, which writes the result to the database and wakes nobody.
#[test]
fn the_alerts_window_draws_again_when_a_webhook_it_lists_is_delivered() {
    use crate::model::watchlist::quote::Freshness::Live;
    use crate::model::webhook::{WebhookDeliveryResult, WebhookDeliverySource};
    use crate::ui::alert::center::AlertTab;

    let store = crate::store::Store::open_in_memory().unwrap();
    let btc = InstrumentId::new(DataSource::Binance, "BTCUSDT");
    let host = host_with_alert(&store, &btc, 105.0);
    let env = open_window(store, host);
    // The alert fires.
    quote(&env.quote_book, &btc, 106.0, Live);
    let events = lock(&env.alert_host).evaluate_from_book_with_rates(
        &env.quote_book,
        &HashMap::new(),
        2_000,
    );
    let event = events.first().expect("the alert fired").id;
    env.window.show_tab(AlertTab::History);
    // The same turn claims the post; the window lists the trigger, "Webhooks 0/1 delivered".
    let delivery = lock(&env.store)
        .claim_webhook_delivery(1, WebhookDeliverySource::Price, event, 2_000)
        .expect("claimed");
    asks_for_a_frame(&env);
    assert!(!asks_for_a_frame(&env), "drawn already");

    // The post lands, on its own thread.
    lock(&env.store).finish_webhook_delivery(
        delivery,
        &WebhookDeliveryResult {
            endpoint_id: 1,
            timestamp_ms: 2_500,
            duration_secs: 0.2,
            status_code: Some(200),
            error: None,
        },
    );
    assert!(asks_for_a_frame(&env), "Webhooks 1/1 delivered");
    assert!(!asks_for_a_frame(&env), "drawn already");
}

/// A script alert made on a chart or stopped by another window, while the Alerts window was open,
/// reached the list only when the pointer moved over the window.
#[test]
fn the_alerts_window_draws_its_script_alerts_again_when_they_change_elsewhere() {
    use crate::model::alert::pine::{PineAlertSnapshot, PineAlertState, PineAlertSubscription};

    let store = crate::store::Store::open_in_memory().unwrap();
    let host = AlertHost::load(&store, 1);
    let env = open_window(store, host);
    asks_for_a_frame(&env);
    assert!(!asks_for_a_frame(&env), "no script alerts yet");

    // Create Alert on the chart's indicator: the root's command queue writes it.
    let source = "//@version=6\nindicator(\"S\")\nplot(close)";
    let alert = PineAlertSubscription {
        id: 7,
        workspace_id: Some(1),
        chart_id: 1,
        instance_id: Some(10),
        script_id: None,
        script_name: "S".into(),
        source: source.into(),
        inputs: Default::default(),
        symbol_key: "binance:BTCUSDT".into(),
        timeframe: "1h".into(),
        source_hash: crate::store::scripts::hash_source(source),
        note: String::new(),
        state: PineAlertState::Active,
        created_at_ms: 0,
        webhook_endpoint_ids: Vec::new(),
        snapshot: Some(PineAlertSnapshot::default()),
    };
    lock(&env.store).insert_pine_alert(&alert).unwrap();
    assert!(asks_for_a_frame(&env), "the new alert is listed");
    assert!(
        !asks_for_a_frame(&env),
        "a turn that changes nothing leaves the window asleep"
    );

    let mut alert = lock(&env.store).pine_alert(7).unwrap().expect("saved");
    alert.state = PineAlertState::Paused;
    let revision = alert.snapshot.as_ref().expect("snapshot").revision;
    let paused = lock(&env.store).update_pine_alert(&alert, revision);
    assert!(paused.unwrap());
    assert!(asks_for_a_frame(&env), "it reads Paused");
}

#[test]
fn service_status_answer_replaces_the_state_once_it_arrives() {
    let mut control = AlertRuntimeControl::new(AlertServiceState::Disabled, 0);
    let (sender, receiver) = mpsc::channel();
    control.status_probe = Some(receiver);

    control.poll_service_status();
    assert_eq!(control.service_state, AlertServiceState::Disabled);
    assert!(control.status_probe.is_some());

    sender.send(AlertServiceState::Enabled).unwrap();
    control.poll_service_status();
    assert_eq!(control.service_state, AlertServiceState::Enabled);
    assert!(control.status_probe.is_none());
}

#[test]
fn a_registration_drops_the_status_query_started_before_it() {
    let mut control = AlertRuntimeControl::new(AlertServiceState::Disabled, 0);
    let (sender, receiver) = mpsc::channel();
    control.status_probe = Some(receiver);

    control.retrying(AlertServiceState::Enabled, 10);
    let _ = sender.send(AlertServiceState::Disabled);
    control.poll_service_status();
    assert_eq!(control.service_state, AlertServiceState::Enabled);
}

fn agent_health(build: &str, heartbeat_ms: i64) -> crate::model::alert::AlertRuntimeHealth {
    crate::model::alert::AlertRuntimeHealth {
        owner: crate::model::alert::AlertRuntimeOwner::Agent,
        heartbeat_ms: Some(heartbeat_ms),
        build: build.to_owned(),
        ..Default::default()
    }
}

#[test]
fn an_agent_from_another_build_is_restarted_once_per_run() {
    let mut control = AlertRuntimeControl::new(AlertServiceState::Enabled, 0);
    let now = 20_000;
    assert!(
        !control.takes_restart_of_stale_agent(&agent_health("abc", now), now, "abc"),
        "the agent of this build stays"
    );
    assert!(control.takes_restart_of_stale_agent(&agent_health("old", now), now, "abc"));
    assert!(
        !control.takes_restart_of_stale_agent(&agent_health("old", now), now, "abc"),
        "an agent that stayed up through the restart is left to Settings' Retry"
    );
}

#[test]
fn an_agent_that_reports_no_build_is_from_before_the_field_and_restarted() {
    let mut control = AlertRuntimeControl::new(AlertServiceState::Enabled, 0);
    assert!(control.takes_restart_of_stale_agent(&agent_health("", 1_000), 1_000, "abc"));
}

#[test]
fn the_login_item_is_left_alone_unless_it_is_enabled_and_running() {
    let now = 20_000;
    // The user turned it off, or the system has not approved it: nothing to restart or override.
    for state in [
        AlertServiceState::Disabled,
        AlertServiceState::RequiresApproval,
        AlertServiceState::Failed,
    ] {
        let mut control = AlertRuntimeControl::new(state, 0);
        assert!(!control.takes_restart_of_stale_agent(&agent_health("old", now), now, "abc"));
    }
    // An agent that stopped beating is not running to be replaced.
    let mut control = AlertRuntimeControl::new(AlertServiceState::Enabled, 0);
    let silent = agent_health(
        "old",
        now - crate::host::alert::runtime::HEARTBEAT_FRESH_MS - 1,
    );
    assert!(!control.takes_restart_of_stale_agent(&silent, now, "abc"));
    // This app's own health (it runs the alerts itself) names no agent.
    let mut app = agent_health("old", now);
    app.owner = crate::model::alert::AlertRuntimeOwner::App;
    assert!(!control.takes_restart_of_stale_agent(&app, now, "abc"));
}

#[test]
fn a_finished_restart_is_a_registration_that_gives_the_new_agent_time() {
    let registration = AlertRegistration::new(
        Arc::new(CountingNotifier::default()),
        BackgroundAlertService::default(),
        AlertRuntimeControl::new(AlertServiceState::Enabled, 0),
    );
    let now = 20_000;
    let health = agent_health("old", now);
    let turn = registration.decide_for_build(&health, now, "abc");
    assert_eq!(turn.decision, GuiRuntimeDecision::Agent);
    // This platform has no login item, so the restart answers Unavailable; what matters is that
    // the outcome is taken as a registration and does not start another restart.
    for _ in 0..200 {
        registration.decide_for_build(&health, now, "abc");
        if lock(&registration.runtime_control).restart.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let control = lock(&registration.runtime_control);
    assert!(control.restart.is_none());
    assert!(control.agent_restarted);
}

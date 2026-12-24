pub mod alert;
pub mod app_theme;
pub mod broker;
pub mod calendar;
pub mod custom;
pub mod depth;
pub mod doji;
pub mod editor_theme;
pub mod fundamentals;
pub mod language;
pub mod lease_map;
pub mod liquidation;
pub mod mcp;
pub mod memo;
pub mod paper;
pub mod pine;
pub mod portfolio;
pub mod screener;
pub mod settings;
pub mod setup;
pub mod snapshot;
pub mod sync;
pub mod tab;
pub mod taker_flow;
pub mod trading;
pub mod tradingview;
pub mod update;
pub mod walls;

use crate::service::notify::Notify;
use degenview_market_core::lock::lock;
use eframe::egui;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The least delay egui takes as one frame asked for rather than two: it answers a request with no
/// delay with a second pass, to settle what the first changed.
const ONE_PASS: Duration = Duration::from_millis(1);

/// Asks `viewport` for its next frame, and only one. For what asks every window whenever something
/// they show changes elsewhere (a quote, a linked chart), which would otherwise draw each twice.
pub fn repaint_once(ctx: &egui::Context, viewport: egui::ViewportId) {
    ctx.request_repaint_after_for(ONE_PASS, viewport);
}

/// What a feed or a job calls when it has something to show: asks for a frame of the window `ctx`
/// is drawing as this is made, the one whose view or host started the work, and only one. Never
/// `ctx.request_repaint()` from the job: on another thread that wakes whichever window is being
/// drawn at that moment, usually the hidden root, and leaves the one that wanted the frame asleep.
/// A chart's scripts answer every live candle, so a second pass per answer was a frame in three.
impl From<&egui::Context> for Notify {
    fn from(ctx: &egui::Context) -> Self {
        let ctx = ctx.clone();
        let viewport = ctx.viewport_id();
        Notify::for_window(viewport.0.value(), move |delay| {
            ctx.request_repaint_after_for(delay.max(ONE_PASS), viewport);
        })
    }
}

/// The wake of a tab's own background work (its charts' candles, sockets, older pages and
/// compared markets), which outlives the frame that started it. It wakes the window that drew the
/// tab last, wherever the tab has moved since. A [`Notify::from`] keeps the window it was made in:
/// for work started from the root (a restored session, a linked tab, MCP) that is the root, and for
/// a tab dragged to another window the one it left.
#[derive(Clone, Default)]
pub struct TabWake(Arc<Mutex<TabWakeTarget>>);

#[derive(Clone, Default)]
struct TabWakeTarget {
    ctx: Option<egui::Context>,
    window: Option<egui::ViewportId>,
}

impl TabWake {
    /// The tab is being drawn in `ctx`'s window: its work wakes that one from now on.
    pub fn shown_in(&self, ctx: &egui::Context) {
        let window = ctx.viewport_id();
        let mut target = lock(&self.0);
        if target.window != Some(window) || target.ctx.is_none() {
            target.window = Some(window);
            target.ctx = Some(ctx.clone());
        }
    }

    /// The wake to give work started now. Until the tab is drawn it wakes nobody: what arrives
    /// waits for the frame that first draws the tab.
    pub fn notify(&self) -> Notify {
        let target = Arc::clone(&self.0);
        Notify::within(move |delay| {
            if let TabWakeTarget {
                ctx: Some(ctx),
                window: Some(window),
            } = lock(&target).clone()
            {
                ctx.request_repaint_after_for(delay.max(ONE_PASS), window);
            }
        })
    }
}

/// The moments a frame's parts fall due by themselves (a refresh, a retry, a lease to keep), and
/// the soonest of them, at which the window must draw again: nothing else wakes it for them.
/// Moments already past are left out: what is due and was not done waits on something else (an
/// answer, the user), which wakes the window itself.
pub struct Deadlines {
    now: Instant,
    soonest: Option<Instant>,
}

impl Deadlines {
    pub fn new(now: Instant) -> Self {
        Self { now, soonest: None }
    }

    /// The moment it was made at.
    pub fn now(&self) -> Instant {
        self.now
    }

    pub fn add(&mut self, at: Option<Instant>) {
        if let Some(at) = at.filter(|at| *at > self.now) {
            self.soonest = Some(self.soonest.map_or(at, |soonest| soonest.min(at)));
        }
    }

    /// [`Self::add`] for a moment by the wall clock, `now_ms` being this one.
    pub fn add_ms(&mut self, at_ms: Option<i64>, now_ms: i64) {
        let ahead = at_ms.and_then(|at| u64::try_from(at.saturating_sub(now_ms)).ok());
        self.add(ahead.map(|ms| self.now + Duration::from_millis(ms)));
    }

    #[cfg(test)]
    pub fn soonest(&self) -> Option<Instant> {
        self.soonest
    }

    /// Asks the window `ctx` is drawing for its frame at the soonest.
    pub fn ask(&self, ctx: &egui::Context) {
        if let Some(at) = self.soonest {
            ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
        }
    }
}

/// [`Notify::from`] for a service that takes a bare callback.
pub fn waker(ctx: &egui::Context) -> Arc<dyn Fn() + Send + Sync> {
    let notify = Notify::from(ctx);
    Arc::new(move || notify.notify())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A frame's input as a backend gives it for `viewport`.
    fn input_of(viewport: egui::ViewportId) -> egui::RawInput {
        egui::RawInput {
            viewport_id: viewport,
            viewports: std::iter::once((viewport, egui::ViewportInfo::default())).collect(),
            ..Default::default()
        }
    }

    fn pass(ctx: &egui::Context, viewport: egui::ViewportId) {
        pass_with(ctx, viewport, |_| {});
    }

    fn pass_with(ctx: &egui::Context, viewport: egui::ViewportId, ui: impl FnMut(&mut egui::Ui)) {
        ctx.run_ui(input_of(viewport), ui).textures_delta.clear();
    }

    /// Draws `viewport` until it asks for no other frame, as a new window's first frames do.
    fn settle(ctx: &egui::Context, viewport: egui::ViewportId) {
        for _ in 0..10 {
            pass(ctx, viewport);
            if !ctx.has_requested_repaint_for(&viewport) {
                return;
            }
        }
        panic!("the window keeps asking for frames");
    }

    /// Asked by the root for its next frame, or by a job it started that has ended, a window draws
    /// that frame and no second one.
    #[test]
    fn a_window_asked_once_draws_one_frame() {
        let ctx = egui::Context::default();
        let window = egui::ViewportId::from_hash_of("tab window");
        let mut made = None;
        pass_with(&ctx, window, |ui| made = Some(Notify::from(ui.ctx())));
        let notify = made.expect("made in the window's frame");
        settle(&ctx, window);

        repaint_once(&ctx, window);
        assert!(ctx.has_requested_repaint_for(&window));
        pass(&ctx, window);
        assert!(
            !ctx.has_requested_repaint_for(&window),
            "the frame asked for wants no other"
        );

        std::thread::spawn(move || notify.notify())
            .join()
            .expect("the job ends");
        assert!(ctx.has_requested_repaint_for(&window));
        pass(&ctx, window);
        assert!(
            !ctx.has_requested_repaint_for(&window),
            "the job's frame wants no other"
        );
    }

    /// Work a tab started keeps waking the tab: from the window that drew it last, wherever it was
    /// started (the root restored it) and wherever the tab went since (dragged to another window).
    #[test]
    fn a_tabs_work_wakes_the_window_showing_it() {
        let ctx = egui::Context::default();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&asked);
        ctx.set_request_repaint_callback(move |info| lock(&heard).push(info.viewport_id));
        let (first, second) = (
            egui::ViewportId::from_hash_of("first window"),
            egui::ViewportId::from_hash_of("second window"),
        );
        let wake = TabWake::default();
        let started_from_the_root = wake.notify();
        started_from_the_root.notify();
        assert!(lock(&asked).is_empty(), "not drawn yet: nobody to wake");

        pass_with(&ctx, first, |ui| wake.shown_in(ui.ctx()));
        settle(&ctx, first);
        lock(&asked).clear();
        started_from_the_root.notify();
        assert_eq!(*lock(&asked), [first]);

        pass_with(&ctx, second, |ui| wake.shown_in(ui.ctx()));
        settle(&ctx, second);
        lock(&asked).clear();
        started_from_the_root.notify();
        assert_eq!(*lock(&asked), [second], "the tab moved");
    }

    #[test]
    fn a_notify_built_from_a_context_asks_it_for_a_frame_from_a_job_thread() {
        let ctx = egui::Context::default();
        let repaints = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&repaints);
        ctx.set_request_repaint_callback(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let notify = Notify::from(&ctx);
        assert_eq!(repaints.load(Ordering::SeqCst), 0);
        std::thread::spawn(move || notify.notify())
            .join()
            .expect("the job ends");
        assert_eq!(repaints.load(Ordering::SeqCst), 1);
    }

    /// A job started while a tab window drew wakes that window when it ends, however long after
    /// that window's frame, and as late as it was told it may.
    #[test]
    fn a_notify_wakes_the_window_that_made_it_from_a_job_thread() {
        let ctx = egui::Context::default();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&asked);
        ctx.set_request_repaint_callback(move |info| {
            degenview_market_core::lock::lock(&heard).push((info.viewport_id, info.delay));
        });
        let window = egui::ViewportId::from_hash_of("tab window");
        let mut made = None;
        pass_with(&ctx, window, |ui| made = Some(Notify::from(ui.ctx())));
        let notify = made.expect("made in the window's frame");
        settle(&ctx, window);
        degenview_market_core::lock::lock(&asked).clear();

        std::thread::spawn(move || {
            notify.notify_within(Duration::from_millis(250));
            notify.notify();
        })
        .join()
        .expect("the job ends");
        let asked = degenview_market_core::lock::lock(&asked);
        assert_eq!(
            *asked,
            [(window, Duration::from_millis(250)), (window, ONE_PASS)]
        );
    }
}

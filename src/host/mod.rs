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

use crate::service::notify::Notify;
use eframe::egui;
use std::sync::Arc;
use std::time::Duration;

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
        Notify::within(move |delay| ctx.request_repaint_after_for(delay.max(ONE_PASS), viewport))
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
    use std::sync::Mutex;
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

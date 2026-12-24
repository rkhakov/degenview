//! What a socket feed that lives on a viewer's lease is made of, shared by the liquidation and the
//! taker-flow feeds.
//!
//! A [`Stream`] runs one thread per `Session` (each reconnects with backoff). Each viewer renews the
//! [`Lease`] each frame it draws, and news wakes the viewers that hold it. A watchdog watches the
//! lease: when it lapses (the panel closed, a tab in the background) it shuts every thread down
//! together, whether it is reading, waiting to reconnect or still looking something up, so nothing
//! keeps retrying for a viewer that left. Dropping the stream closes them at once.

use crate::clock::now_ms;
use crate::service::net::ws;
use crate::service::notify::Notify;
use degenview_market::venue::socket::{Frame, Session};
use degenview_market_core::lock::lock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long what a message brought may wait to be drawn: however fast messages come, the window
/// draws them once per this.
pub(in crate::service) const REPAINT_WITHIN: Duration = Duration::from_millis(250);
/// How often the watchdog looks at the lease.
const WATCH_EVERY: Duration = Duration::from_millis(250);

/// The windows that want the feed, and until when.
#[derive(Clone)]
pub struct Lease {
    viewers: Arc<Mutex<Vec<Viewer>>>,
    /// Tells the time, in the same milliseconds; a test brings its own.
    clock: fn() -> i64,
}

struct Viewer {
    wake: Notify,
    /// In milliseconds since the epoch.
    until: i64,
}

impl Default for Lease {
    fn default() -> Self {
        Self::with_clock(now_ms)
    }
}

impl Lease {
    fn with_clock(clock: fn() -> i64) -> Self {
        Self {
            viewers: Arc::default(),
            clock,
        }
    }

    /// Wanted for `span` from now by the window `wake` wakes.
    pub fn renew(&self, span: Duration, wake: Notify) {
        let now = (self.clock)();
        let mut viewers = lock(&self.viewers);
        viewers.retain(|viewer| viewer.until > now && !viewer.wake.wakes_the_window_of(&wake));
        viewers.push(Viewer {
            wake,
            until: now + span.as_millis() as i64,
        });
    }

    fn is_held(&self) -> bool {
        let now = (self.clock)();
        lock(&self.viewers).iter().any(|viewer| viewer.until > now)
    }

    fn wake(&self) {
        let now = (self.clock)();
        for viewer in lock(&self.viewers).iter() {
            if viewer.until > now {
                viewer.wake.notify_within(REPAINT_WITHIN);
            }
        }
    }
}

/// What the threads of one stream share.
pub struct Worker {
    lease: Lease,
    shutdown: AtomicBool,
    /// How many threads were started, and how many still run.
    started: AtomicUsize,
    running: AtomicUsize,
}

impl Worker {
    /// Connects `session` and hands each text message to `on_text` until the stream is dropped or
    /// the lease lapses. `on_text` answers whether to keep reading.
    pub fn run(&self, session: &Session, mut on_text: impl FnMut(&str) -> bool) {
        ws::run(session, &self.shutdown, |text| {
            self.is_wanted() && on_text(text)
        });
    }

    /// Like [`Self::run`], for a socket whose subscriptions `changes` adds to while it is open;
    /// see [`ws::run_changing`].
    pub fn run_changing(
        &self,
        session: &Session,
        changes: &ws::Changes,
        on_link: impl FnMut(bool),
        mut on_text: impl FnMut(&str) -> bool,
    ) {
        ws::run_changing(session, changes, &self.shutdown, on_link, |text| {
            self.is_wanted() && on_text(text)
        });
    }

    /// Like [`Self::run`], and `on_link` hears when the socket is up or down; see
    /// [`ws::run_linked`].
    pub fn run_linked(
        &self,
        session: &Session,
        on_link: impl FnMut(bool),
        mut on_text: impl FnMut(&str) -> bool,
    ) {
        ws::run_linked(session, &self.shutdown, on_link, |frame| match frame {
            Frame::Text(text) => self.is_wanted() && on_text(text),
            Frame::Binary(_) => true,
        });
    }

    /// Calls `attempt` until it answers, waiting `every` between tries; `None` when the stream was
    /// shut down first. For the lookups a feed needs before it can start (a market list, a tick
    /// size), which fail when the network does.
    pub fn retry<T>(&self, every: Duration, attempt: impl FnMut() -> Option<T>) -> Option<T> {
        until_shutdown(&self.shutdown, every, attempt)
    }

    /// Waits `span`, in slices so a shut-down stream ends the wait early; `false` when it was shut
    /// down. For a feed that polls: the wait between two requests.
    pub fn pause(&self, span: Duration) -> bool {
        sleep_unless_stopped(&self.shutdown, span)
    }

    /// A worker on no stream that was shut down while its lease is still held.
    #[cfg(test)]
    pub fn stopped_while_wanted() -> Self {
        let worker = Self::detached(true);
        worker
            .lease
            .renew(Duration::from_secs(60), Notify::new(|| {}));
        worker
    }

    /// A worker on no stream, shut down already or not, for tests of what runs on one.
    #[cfg(test)]
    pub fn detached(stopped: bool) -> Self {
        Self {
            lease: Lease::default(),
            shutdown: AtomicBool::new(stopped),
            started: AtomicUsize::new(0),
            running: AtomicUsize::new(0),
        }
    }

    /// Whether anybody still wants the feed.
    pub fn is_wanted(&self) -> bool {
        self.lease.is_held()
    }

    /// Whether the stream was shut down. A lease renewed afterwards does not bring it back: the
    /// viewer has started another stream by then.
    pub fn is_stopped(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }

    /// Asks each viewer for a frame within [`REPAINT_WITHIN`]. Not at once: a frame asked for now
    /// would be one per message, and the window keeps the soonest it was asked for, so one frame
    /// shows a whole burst, its last message included.
    pub fn wake(&self) {
        self.lease.wake();
    }
}

/// The running threads of one feed; dropping it closes their sockets.
pub struct Stream {
    worker: Arc<Worker>,
}

impl Stream {
    /// A stream with no threads yet. The lease must be held (renewed) first, or the watchdog ends
    /// it at once.
    pub fn new(lease: Lease) -> Self {
        let worker = Arc::new(Worker {
            lease,
            shutdown: AtomicBool::new(false),
            started: AtomicUsize::new(0),
            running: AtomicUsize::new(0),
        });
        let watched = Arc::clone(&worker);
        std::thread::spawn(move || {
            while !watched.shutdown.load(Ordering::Acquire) {
                if !watched.lease.is_held() {
                    watched.shutdown.store(true, Ordering::Release);
                    return;
                }
                std::thread::sleep(WATCH_EVERY);
            }
        });
        Self { worker }
    }

    /// Runs `work` on a thread of its own.
    pub fn spawn(&self, work: impl FnOnce(&Worker) + Send + 'static) {
        self.worker.started.fetch_add(1, Ordering::AcqRel);
        self.worker.running.fetch_add(1, Ordering::AcqRel);
        let worker = Arc::clone(&self.worker);
        std::thread::spawn(move || {
            work(&worker);
            worker.running.fetch_sub(1, Ordering::AcqRel);
        });
    }

    /// Whether every thread started still runs and none was told to stop. One that ended (it gave
    /// up) leaves the stream short of an exchange, and one told to stop (the lease lapsed) serves
    /// nothing more however long closing its socket takes: either way a new stream is needed, never
    /// one that serves some of the feeds it was made for.
    pub fn is_running(&self) -> bool {
        let started = self.worker.started.load(Ordering::Acquire);
        !self.worker.shutdown.load(Ordering::Acquire)
            && started > 0
            && self.worker.running.load(Ordering::Acquire) == started
    }
}

/// How often a wait looks at the shutdown flag.
const WAIT_SLICE: Duration = Duration::from_millis(250);

/// Waits `span` in slices; `false` when `shutdown` was set meanwhile.
fn sleep_unless_stopped(shutdown: &AtomicBool, span: Duration) -> bool {
    let mut left = span;
    while !left.is_zero() {
        if shutdown.load(Ordering::Acquire) {
            return false;
        }
        let slice = left.min(WAIT_SLICE);
        std::thread::sleep(slice);
        left -= slice;
    }
    !shutdown.load(Ordering::Acquire)
}

/// Calls `attempt` until it answers, waiting `every` between tries; `None` when `shutdown` came
/// first.
fn until_shutdown<T>(
    shutdown: &AtomicBool,
    every: Duration,
    mut attempt: impl FnMut() -> Option<T>,
) -> Option<T> {
    loop {
        if shutdown.load(Ordering::Acquire) {
            return None;
        }
        if let Some(answer) = attempt() {
            return Some(answer);
        }
        if !sleep_unless_stopped(shutdown, every) {
            return None;
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.worker.shutdown.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI64;

    /// The wake of the one window the tests' feeds have.
    fn window() -> Notify {
        Notify::for_window(1, |_| {})
    }

    #[test]
    fn a_wait_ends_early_when_the_stream_is_stopped() {
        let stopped = AtomicBool::new(true);
        assert!(!sleep_unless_stopped(&stopped, Duration::from_secs(60)));
        let running = AtomicBool::new(false);
        assert!(sleep_unless_stopped(&running, Duration::from_millis(10)));
    }

    #[test]
    fn a_lookup_is_tried_again_until_it_answers() {
        let worker = Worker::detached(false);
        let mut calls = 0;
        let answer = worker.retry(Duration::from_millis(10), || {
            calls += 1;
            (calls == 3).then_some("done")
        });
        assert_eq!(answer, Some("done"));
        assert_eq!(calls, 3);
    }

    #[test]
    fn a_lookup_gives_up_when_the_stream_is_stopped() {
        let stopped = Worker::detached(true);
        let mut calls = 0;
        let answer: Option<()> = stopped.retry(Duration::from_millis(10), || {
            calls += 1;
            None
        });
        assert_eq!(answer, None);
        assert_eq!(calls, 0);

        let running = Worker::detached(false);
        let answer: Option<()> = running.retry(Duration::from_millis(10), || {
            running.shutdown.store(true, Ordering::Release);
            None
        });
        assert_eq!(answer, None, "stopped while it waited");
    }

    #[test]
    fn a_feed_is_wanted_only_while_its_lease_is_held() {
        // On no stream: a watchdog would end one whose lease is not held yet.
        let worker = Worker::detached(false);
        assert!(!worker.is_wanted(), "no lease yet");
        worker.lease.renew(Duration::from_secs(60), window());
        assert!(worker.is_wanted());
        worker.lease.renew(Duration::ZERO, window());
        assert!(!worker.is_wanted());
    }

    /// Each message asks for the same frame at the end of the pace, which the window draws once;
    /// none asks for one at once, which would be a frame per message.
    #[test]
    fn a_burst_asks_for_frames_within_the_pace_never_at_once() {
        let worker = Worker::detached(false);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&asked);
        worker.lease.renew(
            Duration::from_secs(60),
            Notify::within(move |delay| lock(&heard).push(delay)),
        );
        for _ in 0..50 {
            worker.wake();
        }
        let asked = lock(&asked);
        assert_eq!(asked.len(), 50);
        assert!(asked.iter().all(|delay| *delay == REPAINT_WITHIN));
    }

    /// Two windows can show one feed, and the one that opened it can close first: news wakes every
    /// window that still draws it, once each however many of its frames asked, and no other.
    #[test]
    fn news_wakes_every_window_that_draws_the_feed() {
        static NOW: AtomicI64 = AtomicI64::new(0);
        let woken = Arc::new(Mutex::new(Vec::new()));
        let wake = |window: u64| {
            let woken = Arc::clone(&woken);
            Notify::for_window(window, move |_| lock(&woken).push(window))
        };
        let worker = Worker {
            lease: Lease::with_clock(|| NOW.load(Ordering::SeqCst)),
            ..Worker::detached(false)
        };
        let span = Duration::from_secs(3);
        worker.lease.renew(span, wake(1));
        worker.lease.renew(span, wake(2));
        worker.lease.renew(span, wake(2));
        worker.wake();
        assert_eq!(*lock(&woken), [1, 2]);

        lock(&woken).clear();
        NOW.store(2_000, Ordering::SeqCst);
        worker.lease.renew(span, wake(2));
        NOW.store(3_500, Ordering::SeqCst);
        worker.wake();
        assert_eq!(*lock(&woken), [2], "the first window stopped drawing it");
        assert!(worker.is_wanted());
    }

    #[test]
    fn dropping_the_stream_shuts_its_threads_down() {
        let lease = Lease::default();
        lease.renew(Duration::from_secs(60), window());
        let stream = Stream::new(lease);
        let worker = Arc::clone(&stream.worker);
        assert!(!worker.shutdown.load(Ordering::Acquire));
        drop(stream);
        assert!(worker.shutdown.load(Ordering::Acquire));
    }

    #[test]
    fn a_lapsed_lease_shuts_every_thread_down_without_a_message() {
        let lease = Lease::default();
        lease.renew(Duration::from_millis(100), window());
        let stream = Stream::new(lease);
        // A thread that takes its time to end, as one closing its socket does.
        let (release, wait) = std::sync::mpsc::channel::<()>();
        stream.spawn(move |_| {
            let _ = wait.recv();
        });
        crate::service::work_queue::wait_until("the watchdog never fired", || {
            stream.worker.shutdown.load(Ordering::Acquire)
        });
        assert!(!stream.is_running(), "told to stop, it serves nothing more");
        drop(release);
    }

    #[test]
    fn a_renewed_lease_keeps_the_threads() {
        // Time moves only when the test says so: a loaded machine cannot let the lease lapse
        // between two renewals.
        static NOW: AtomicI64 = AtomicI64::new(0);
        static READS: AtomicUsize = AtomicUsize::new(0);
        let lease = Lease::with_clock(|| {
            READS.fetch_add(1, Ordering::SeqCst);
            NOW.load(Ordering::SeqCst)
        });
        let span = Duration::from_millis(400);
        lease.renew(span, window());
        let stream = Stream::new(lease.clone());
        let shut_down = || stream.worker.shutdown.load(Ordering::Acquire);
        // Once the renewals are done only the watchdog reads the clock. The second read after
        // `seen` shows that it kept the stream at the first.
        let watch_twice = || {
            let seen = READS.load(Ordering::SeqCst);
            crate::service::work_queue::wait_until("the watchdog stopped looking", || {
                shut_down() || READS.load(Ordering::SeqCst) >= seen + 2
            });
            assert!(!shut_down());
        };
        watch_twice();
        for _ in 0..6 {
            NOW.fetch_add(300, Ordering::SeqCst);
            lease.renew(span, window());
        }
        // Long past the first span by now.
        watch_twice();
    }

    #[test]
    fn a_stream_whose_one_thread_ended_is_not_running() {
        let lease = Lease::default();
        lease.renew(Duration::from_secs(60), window());
        let stream = Stream::new(lease);
        assert!(!stream.is_running(), "nothing started");
        let (release_one, wait_one) = std::sync::mpsc::channel::<()>();
        let (release_two, wait_two) = std::sync::mpsc::channel::<()>();
        let (started, running) = std::sync::mpsc::channel::<()>();
        for wait in [wait_one, wait_two] {
            let started = started.clone();
            stream.spawn(move |_| {
                started.send(()).unwrap();
                let _ = wait.recv();
            });
        }
        running.recv().unwrap();
        running.recv().unwrap();
        assert!(stream.is_running());
        release_one.send(()).unwrap();
        crate::service::work_queue::wait_until("the first thread never ended", || {
            !stream.is_running()
        });
        // The other thread still runs, and the stream is still not to be trusted.
        assert!(stream.worker.running.load(Ordering::Acquire) == 1);
        assert!(!stream.is_running());
        release_two.send(()).unwrap();
    }
}

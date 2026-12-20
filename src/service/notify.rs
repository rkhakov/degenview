//! How a background job tells the frame loop that it has something to draw.
//!
//! The service layer draws nothing and knows no windowing toolkit: a job that ends, or a socket
//! that receives, calls the [`Notify`] it was given, which the host made to ask egui for a frame.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

/// A call that wakes the frame loop, from any thread. Cheap to clone.
#[derive(Clone)]
pub struct Notify {
    wake: Arc<dyn Fn(Duration) + Send + Sync>,
    /// The window it wakes, where it wakes one window: see [`Waiters`].
    window: Option<u64>,
}

impl Notify {
    /// A wake that cannot wait: [`Self::notify_within`] calls it at once too. One that asks a
    /// window for a frame comes from that window (`impl From<&egui::Context>`).
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::within(move |_| wake())
    }

    /// A wake told how long the frame it asks for may wait.
    pub fn within(wake: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        Self {
            wake: Arc::new(wake),
            window: None,
        }
    }

    /// A wake of one window, `window` naming it, told how long the frame it asks for may wait. Two
    /// wakes of one window are one to [`Waiters`], however many frames of it made them.
    pub fn for_window(window: u64, wake: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        Self {
            wake: Arc::new(wake),
            window: Some(window),
        }
    }

    /// Asks for a frame now.
    pub fn notify(&self) {
        (self.wake)(Duration::ZERO);
    }

    /// Asks for a frame no later than `delay` from now. The frame loop keeps the soonest it was
    /// asked for, so a socket that calls this for every message gets one frame per `delay` however
    /// fast they come, and the last message is drawn all the same.
    pub fn notify_within(&self, delay: Duration) {
        (self.wake)(delay);
    }

    /// Asks for a frame at `at` if `still_wanted`, asked then, says it is: for a frame that only
    /// some outcomes need. A frame asked of egui ahead is never taken back, so a chart that asked
    /// for one at the moment a slow script would show as busy drew it however quickly the script
    /// answered.
    pub fn notify_at_if(&self, at: Instant, still_wanted: impl FnOnce() -> bool + Send + 'static) {
        let wake = self.clone();
        let alarm = Alarm {
            at,
            ring: Box::new(move || {
                if still_wanted() {
                    wake.notify();
                }
            }),
        };
        // The thread outlives every caller; a send fails only once the process is going.
        let _ = ALARMS.send(alarm);
    }

    /// Whether both name one window, and the same.
    pub fn wakes_the_window_of(&self, other: &Self) -> bool {
        self.window.is_some() && self.window == other.window
    }
}

/// The windows waiting for one answer that several may ask for (a picture, a logo): each window
/// is woken once when it comes, however many of its frames asked while it was on its way.
#[derive(Default)]
pub struct Waiters(Vec<Notify>);

impl Waiters {
    /// Adds the window `wake` wakes, unless it is waiting already.
    pub fn add(&mut self, wake: Notify) {
        if !self.0.iter().any(|held| held.wakes_the_window_of(&wake)) {
            self.0.push(wake);
        }
    }

    /// Wakes every window that waited.
    pub fn notify(self) {
        for wake in self.0 {
            wake.notify();
        }
    }
}

struct Alarm {
    at: Instant,
    ring: Box<dyn FnOnce() + Send>,
}

/// One thread rings every [`Notify::notify_at_if`], each when it is due.
static ALARMS: LazyLock<mpsc::Sender<Alarm>> = LazyLock::new(|| {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("notify-alarms".into())
        .spawn(move || ring_alarms(&receiver))
        .expect("spawn the alarm thread");
    sender
});

fn ring_alarms(receiver: &mpsc::Receiver<Alarm>) {
    let mut set: Vec<Alarm> = Vec::new();
    loop {
        let now = Instant::now();
        let (due, later): (Vec<_>, Vec<_>) = set.into_iter().partition(|alarm| alarm.at <= now);
        set = later;
        for alarm in due {
            (alarm.ring)();
        }
        let next = match set.iter().map(|alarm| alarm.at).min() {
            Some(at) => receiver.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(alarm) => set.push(alarm),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
pub(crate) mod counting {
    use super::Notify;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A [`Notify`] and the number of times it has been called.
    pub(crate) fn counter() -> (Notify, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let notify = Notify::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        (notify, calls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn counted(window: Option<u64>) -> (Notify, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let wake = move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        };
        let notify = match window {
            Some(window) => Notify::for_window(window, wake),
            None => Notify::within(wake),
        };
        (notify, calls)
    }

    #[test]
    fn each_waiting_window_is_woken_once_however_often_it_asked() {
        let (first, first_calls) = counted(Some(1));
        let (again, again_calls) = counted(Some(1));
        let (other, other_calls) = counted(Some(2));
        let mut waiters = Waiters::default();
        waiters.add(first);
        waiters.add(again);
        waiters.add(other);
        waiters.notify();
        assert_eq!(
            first_calls.load(Ordering::SeqCst) + again_calls.load(Ordering::SeqCst),
            1
        );
        assert_eq!(other_calls.load(Ordering::SeqCst), 1);
    }

    /// A frame asked for at a moment comes then only if it is still wanted then.
    #[test]
    fn an_alarm_wakes_only_if_its_frame_is_still_wanted_when_due() {
        use std::sync::atomic::AtomicBool;
        let (wanted, wanted_calls) = counted(Some(1));
        let (dropped, dropped_calls) = counted(Some(2));
        let asked = Arc::new(AtomicBool::new(false));
        let at = Instant::now() + Duration::from_millis(30);
        let heard = Arc::clone(&asked);
        dropped.notify_at_if(at, move || {
            heard.store(true, Ordering::SeqCst);
            false
        });
        wanted.notify_at_if(at, || true);
        crate::service::work_queue::wait_until("the alarms never rang", || {
            wanted_calls.load(Ordering::SeqCst) == 1 && asked.load(Ordering::SeqCst)
        });
        assert!(Instant::now() >= at, "not before it is due");
        assert_eq!(dropped_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_wake_that_names_no_window_is_never_taken_for_another() {
        let (one, one_calls) = counted(None);
        let (two, two_calls) = counted(None);
        let mut waiters = Waiters::default();
        waiters.add(one);
        waiters.add(two);
        waiters.notify();
        assert_eq!(one_calls.load(Ordering::SeqCst), 1);
        assert_eq!(two_calls.load(Ordering::SeqCst), 1);
    }
}

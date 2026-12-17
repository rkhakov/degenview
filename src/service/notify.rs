//! How a background job tells the frame loop that it has something to draw.
//!
//! The service layer draws nothing and knows no windowing toolkit: a job that ends, or a socket
//! that receives, calls the [`Notify`] it was given, which the host made to ask egui for a frame.

use std::sync::Arc;
use std::time::Duration;

/// A call that wakes the frame loop, from any thread. Cheap to clone.
#[derive(Clone)]
pub struct Notify(Arc<dyn Fn(Duration) + Send + Sync>);

impl Notify {
    /// A wake that cannot wait: [`Self::notify_within`] calls it at once too. One that asks a
    /// window for a frame comes from that window (`impl From<&egui::Context>`).
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(move |_| wake()))
    }

    /// A wake told how long the frame it asks for may wait.
    pub fn within(wake: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        Self(Arc::new(wake))
    }

    /// Asks for a frame now.
    pub fn notify(&self) {
        (self.0)(Duration::ZERO);
    }

    /// Asks for a frame no later than `delay` from now. The frame loop keeps the soonest it was
    /// asked for, so a socket that calls this for every message gets one frame per `delay` however
    /// fast they come, and the last message is drawn all the same.
    pub fn notify_within(&self, delay: Duration) {
        (self.0)(delay);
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

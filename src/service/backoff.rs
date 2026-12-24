//! How long a feed that asks Binance by itself, over and over, waits after a request failed.

use degenview_market::error::{ErrorKind, ProviderError};
use degenview_market::ports::http;
use std::time::Duration;

const LADDER: [Duration; 4] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];
/// Binance bans an address that keeps asking through 429s for minutes, then days. The transport
/// sends nothing to the host while a refusal's `Retry-After` lasts; this ladder is how often the
/// feed looks again.
const BAN_LADDER: [Duration; 4] = [
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
];

pub fn is_ban(error: &ProviderError) -> bool {
    error.is_rate_limited()
        || matches!(
            error.kind,
            ErrorKind::Blocked | ErrorKind::Transport(http::Error::Status(403 | 418))
        )
}

#[derive(Clone, Debug, Default)]
pub struct Backoff {
    pub failures: u32,
    pub not_before_ms: i64,
}

impl Backoff {
    pub fn failed(&mut self, error: &ProviderError, now_ms: i64) -> Duration {
        let ladder = if is_ban(error) { &BAN_LADDER } else { &LADDER };
        let wait = ladder[(self.failures as usize).min(ladder.len() - 1)];
        self.failures = self.failures.saturating_add(1);
        self.wait(now_ms, wait);
        wait
    }

    pub fn succeeded(&mut self) {
        self.failures = 0;
    }

    pub fn wait(&mut self, now_ms: i64, wait: Duration) {
        self.not_before_ms = now_ms + wait.as_millis() as i64;
    }

    /// A remainder longer than any step of the ladders can only come from a clock set back: the
    /// wait is treated as over.
    pub fn remaining(&self, now_ms: i64) -> Option<Duration> {
        let longest = BAN_LADDER[BAN_LADDER.len() - 1];
        let left = Duration::from_millis(u64::try_from(self.not_before_ms - now_ms).ok()?);
        (left <= longest)
            .then_some(left)
            .filter(|left| !left.is_zero())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_market_core::DataSource;

    #[test]
    fn the_wait_grows_with_each_failure_and_starts_over_after_a_success() {
        let failure = |status| {
            let kind = ErrorKind::Transport(http::Error::Status(status));
            ProviderError::new(DataSource::Binance, kind)
        };
        for (status, ladder) in [
            (502, [30, 60, 120, 300, 300]),
            (418, [120, 300, 900, 1_800, 1_800]),
        ] {
            let mut backoff = Backoff::default();
            let waits = ladder.map(|_| backoff.failed(&failure(status), 0).as_secs());
            assert_eq!(waits, ladder, "HTTP {status}");
            backoff.succeeded();
            assert_eq!(backoff.failed(&failure(status), 0).as_secs(), ladder[0]);
        }
    }
}

//! Dates and times as the interface writes them: "Oct 9, 2026", "14:03", "5 min. ago".
//!
//! Pure functions of a timestamp (and the viewer's UTC offset where a zone applies), shared by every
//! screen that prints one.

use crate::i18n::datetime;
use crate::i18n::{tr, tr_n};
use crate::service::system::timezone::local_utc_offset_secs;
use degenview_market_core::calendar::civil_from_days;

fn split_utc(epoch_ms: i64) -> (i64, i64, i64, i64, i64, i64) {
    let seconds = epoch_ms.div_euclid(1_000);
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    let rest = seconds.rem_euclid(86_400);
    (year, month, day, rest / 3_600, rest % 3_600 / 60, rest % 60)
}

/// "Oct 9, 2026"
pub fn date_text(epoch_ms: i64) -> String {
    let (year, month, day, ..) = split_utc(epoch_ms);
    datetime::date(year, month, day)
}

/// "14:03:07"
pub fn time_text(epoch_ms: i64) -> String {
    let (_, _, _, hour, minute, second) = split_utc(epoch_ms);
    format!("{hour:02}:{minute:02}:{second:02}")
}

/// "Oct 9, 14:03"
pub fn compact_text(epoch_ms: i64) -> String {
    let local_ms = epoch_ms + local_utc_offset_secs(epoch_ms) * 1_000;
    let (year, month, day, hour, minute, _) = split_utc(local_ms);
    datetime::month_day_time((year, month, day), (hour, minute, 0), false)
}

/// Abbreviated relative time: "now", "5 min. ago", "3 hr. ago", "2 days ago".
pub fn relative_time(now_ms: i64, then_ms: i64) -> String {
    let secs = (now_ms - then_ms) / 1_000;
    if secs < 0 {
        return tr!("in the future").to_owned();
    }
    match secs {
        0..=4 => tr!("now").to_owned(),
        5..=59 => tr_n!(secs, "{count} sec. ago", "{count} sec. ago"),
        60..=3_599 => tr_n!(secs / 60, "{count} min. ago", "{count} min. ago"),
        3_600..=86_399 => tr_n!(secs / 3_600, "{count} hr. ago", "{count} hr. ago"),
        86_400..=604_799 => tr_n!(secs / 86_400, "{count} day ago", "{count} days ago"),
        604_800..=2_591_999 => tr_n!(secs / 604_800, "{count} wk. ago", "{count} wk. ago"),
        2_592_000..=31_535_999 => tr_n!(secs / 2_592_000, "{count} mo. ago", "{count} mo. ago"),
        _ => tr_n!(secs / 31_536_000, "{count} yr. ago", "{count} yr. ago"),
    }
}

/// When [`relative_time`] next reads differently, after `now_ms`: a window that shows one has to
/// draw again then, and nothing else wakes it.
pub fn relative_time_changes_at(now_ms: i64, then_ms: i64) -> i64 {
    let secs = (now_ms - then_ms) / 1_000;
    if secs < 0 {
        // "in the future" until less than a second is left.
        return then_ms - 999;
    }
    // How far apart the counts are in the range `secs` is in, and where the next range starts.
    let (step, next_range) = match secs {
        0..=4 => (5, 5),
        5..=59 => (1, 60),
        60..=3_599 => (60, 3_600),
        3_600..=86_399 => (3_600, 86_400),
        86_400..=604_799 => (86_400, 604_800),
        604_800..=2_591_999 => (604_800, 2_592_000),
        2_592_000..=31_535_999 => (2_592_000, 31_536_000),
        _ => (31_536_000, i64::MAX),
    };
    then_ms + ((secs / step + 1) * step).min(next_range) * 1_000
}

/// "14:03" in the viewer's time zone.
pub fn clock_time(ms: i64, utc_offset_secs: i64) -> String {
    let seconds = (ms.div_euclid(1_000) + utc_offset_secs).rem_euclid(86_400);
    format!("{:02}:{:02}", seconds / 3_600, seconds % 3_600 / 60)
}

/// "14:03:07" in the viewer's time zone, or "—" when there is no time: a table's time cell.
pub fn clock_time_seconds(ms: Option<i64>) -> String {
    ms.map_or_else(
        || "—".to_owned(),
        |ms| clock_seconds_at(ms, local_utc_offset_secs(ms)),
    )
}

fn clock_seconds_at(ms: i64, utc_offset_secs: i64) -> String {
    let seconds = (ms.div_euclid(1_000) + utc_offset_secs).rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3_600,
        seconds % 3_600 / 60,
        seconds % 60
    )
}

/// "Oct 9, 2026 14:03" in the viewer's time zone.
pub fn date_time_text(ms: i64, utc_offset_secs: i64) -> String {
    format!(
        "{} {}",
        date_text(ms + utc_offset_secs * 1_000),
        clock_time(ms, utc_offset_secs)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_date_and_time_text() {
        // 2023-11-14 22:13:20 UTC
        let ms = 1_700_000_000_000;
        assert_eq!(date_text(ms), "Nov 14, 2023");
        assert_eq!(time_text(ms), "22:13:20");
        assert_eq!(compact_text(ms), "Nov 14, 22:13");
        assert_eq!(date_text(0), "Jan 1, 1970");
    }

    #[test]
    fn relative_times_are_abbreviated() {
        let now = 100_000_000_000;
        for (ago_secs, expected) in [
            (0, "now"),
            (4, "now"),
            (30, "30 sec. ago"),
            (120, "2 min. ago"),
            (3 * 3_600, "3 hr. ago"),
            (86_400, "1 day ago"),
            (3 * 86_400, "3 days ago"),
            (14 * 86_400, "2 wk. ago"),
            (90 * 86_400, "3 mo. ago"),
            (800 * 86_400, "2 yr. ago"),
        ] {
            assert_eq!(
                relative_time(now, now - ago_secs * 1_000),
                expected,
                "{ago_secs}"
            );
        }
        assert_eq!(relative_time(now, now + 5_000), "in the future");
    }

    /// A shown "5 min. ago" is drawn again when it turns into "6 min. ago", and not before.
    #[test]
    fn a_relative_time_reads_the_same_until_the_moment_it_changes() {
        let now = 100_000_000_000;
        for ago_ms in [
            -5_000,
            -1_000,
            0,
            2_500,
            4_999,
            5_000,
            30_250,
            59_999,
            60_000,
            90_000,
            3_599_999,
            3_600_000,
            5 * 3_600_000 + 7,
            86_400_000,
            3 * 86_400_000,
            7 * 86_400_000 - 1,
            8 * 86_400_000,
            29 * 86_400_000 + 1,
            31 * 86_400_000,
            200 * 86_400_000,
            364 * 86_400_000,
            366 * 86_400_000,
            800 * 86_400_000,
        ] {
            let then = now - ago_ms;
            let shown = relative_time(now, then);
            let at = relative_time_changes_at(now, then);
            assert!(at > now, "{ago_ms}: a moment still to come");
            assert_eq!(relative_time(at - 1, then), shown, "{ago_ms}: not before");
            assert_ne!(relative_time(at, then), shown, "{ago_ms}: at the moment");
        }
    }

    #[test]
    fn clock_times_follow_the_viewers_zone() {
        // 2024-01-15 15:00 UTC.
        assert_eq!(clock_time(1_705_330_800_000, 0), "15:00");
        assert_eq!(clock_time(1_705_330_800_000, 2 * 3_600), "17:00");
        assert_eq!(clock_time(1_705_330_800_000, -8 * 3_600), "07:00");
        assert_eq!(clock_time(1_705_330_800_000 + 90_000, 0), "15:01");
    }

    #[test]
    fn table_times_keep_their_seconds_and_dash_a_missing_one() {
        assert_eq!(clock_seconds_at(1_705_330_807_000, 0), "15:00:07");
        assert_eq!(clock_seconds_at(1_705_330_807_000, -8 * 3_600), "07:00:07");
        assert_eq!(clock_time_seconds(None), "—");
    }

    #[test]
    fn dates_read_in_the_viewers_zone() {
        // 2024-01-15 23:30 UTC is already the 16th in UTC+2.
        let ms = 1_705_361_400_000;
        assert_eq!(date_time_text(ms, 0), "Jan 15, 2024 23:30");
        assert_eq!(date_time_text(ms, 2 * 3_600), "Jan 16, 2024 01:30");
    }
}

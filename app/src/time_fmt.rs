//! Human-friendly timestamp formatting for chat rows and transcripts.
//!
//! Real Signal timestamps are Unix epoch milliseconds (`>= 1_000_000_000_000`).
//! Demo fixtures use small synthetic offsets (`1_000`, `2_060`, …); those are
//! mapped relative to today so `--demo` shows realistic times instead of 1970.

use chrono::{DateTime, Datelike, Duration, Local, TimeZone};

/// Minimum value treated as a real Unix-epoch millisecond timestamp (Sep 2001).
const EPOCH_MS_THRESHOLD: u64 = 1_000_000_000_000;

/// Demo fixtures use small integers (`1_000`, `1_060`, …). Twenty raw units
/// are one minute, so the fixture step of 60 is a 3-minute gap and still
/// falls inside the 5-minute bubble-grouping window. A divisor of 10 mapped
/// that same step to 6 minutes, so Note to Self never grouped in `--demo`.
const DEMO_UNITS_PER_MINUTE: i64 = 20;

/// Resolve a Signal `sent_at` timestamp (or small demo offset) to a local time.
pub fn resolve_local_time(sent_at: u64, now: DateTime<Local>) -> Option<DateTime<Local>> {
    if sent_at == 0 {
        return None;
    }
    if sent_at >= EPOCH_MS_THRESHOLD {
        let millis = i64::try_from(sent_at).ok()?;
        return Local.timestamp_millis_opt(millis).single();
    }
    // Small synthetic demo timestamps (e.g., 1000..2090): map near `now` so
    // each demo chat displays distinct, recent, realistic times.
    let minutes_ago =
        (3_000_i64.saturating_sub(sent_at as i64)).clamp(1, 3_000) / DEMO_UNITS_PER_MINUTE;
    Some(now - Duration::minutes(minutes_ago))
}

/// Tolerance for minor peer clock skew across midnight so a message stamped a
/// few minutes ahead of local time still labels as Today / time-of-day.
const FUTURE_SKEW_TOLERANCE_SECS: i64 = 15 * 60;

fn is_today_or_minor_skew(ts: DateTime<Local>, now: DateTime<Local>) -> bool {
    let days_ago = now
        .date_naive()
        .signed_duration_since(ts.date_naive())
        .num_days();
    days_ago == 0 || (days_ago < 0 && (ts - now).num_seconds() <= FUTURE_SKEW_TOLERANCE_SECS)
}

/// Compact timestamp for a chat list row (`7:16 PM`, `Yesterday`, `Monday`,
/// `Dec 7`, or `Dec 7, 2025`).
pub fn format_chat_timestamp(sent_at: u64, now: DateTime<Local>) -> String {
    let Some(ts) = resolve_local_time(sent_at, now) else {
        return String::new();
    };
    let today = now.date_naive();
    let date = ts.date_naive();
    let days_ago = today.signed_duration_since(date).num_days();

    if is_today_or_minor_skew(ts, now) {
        ts.format("%-I:%M %p").to_string()
    } else if days_ago == 1 {
        "Yesterday".to_string()
    } else if (2..7).contains(&days_ago) {
        ts.format("%A").to_string()
    } else if date.year() == today.year() {
        ts.format("%b %-d").to_string()
    } else {
        ts.format("%b %-d, %Y").to_string()
    }
}

/// Compact time-of-day string for a single message bubble (`7:16 PM`).
pub fn format_message_time(sent_at: u64, now: DateTime<Local>) -> String {
    let Some(ts) = resolve_local_time(sent_at, now) else {
        return String::new();
    };
    ts.format("%-I:%M %p").to_string()
}

/// Label for a centered transcript date divider (`Today`, `Yesterday`,
/// `Wednesday`, `Dec 7`, or `Dec 7, 2025`).
pub fn date_divider_label(sent_at: u64, now: DateTime<Local>) -> Option<String> {
    let ts = resolve_local_time(sent_at, now)?;
    let today = now.date_naive();
    let date = ts.date_naive();
    let days_ago = today.signed_duration_since(date).num_days();

    let label = if is_today_or_minor_skew(ts, now) {
        "Today".to_string()
    } else if days_ago == 1 {
        "Yesterday".to_string()
    } else if (2..7).contains(&days_ago) {
        ts.format("%A").to_string()
    } else if date.year() == today.year() {
        ts.format("%b %-d").to_string()
    } else {
        ts.format("%b %-d, %Y").to_string()
    };
    Some(label)
}

/// Whether two timestamps fall on the same local calendar day.
pub fn same_calendar_day(a: u64, b: u64, now: DateTime<Local>) -> bool {
    match (resolve_local_time(a, now), resolve_local_time(b, now)) {
        (Some(ta), Some(tb)) => ta.date_naive() == tb.date_naive(),
        (None, None) => true,
        _ => false,
    }
}

/// Whether two timestamps are close enough to visually group consecutive
/// messages from the same sender (within 5 minutes).
pub fn within_grouping_window(prev: u64, curr: u64, now: DateTime<Local>) -> bool {
    match (resolve_local_time(prev, now), resolve_local_time(curr, now)) {
        (Some(a), Some(b)) => (b - a).num_seconds().abs() <= 5 * 60,
        // Missing timestamps must not glue unrelated bubbles together.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed_now() -> DateTime<Local> {
        // Wednesday, Dec 17, 2026 at 19:30 local time.
        Local
            .with_ymd_and_hms(2026, 12, 17, 19, 30, 0)
            .single()
            .expect("valid local datetime")
    }

    #[test]
    fn formats_today_yesterday_weekday_and_older_dates() {
        let now = fixed_now();

        let earlier_today = (now - Duration::minutes(14)).timestamp_millis() as u64;
        assert_eq!(format_chat_timestamp(earlier_today, now), "7:16 PM");

        let yesterday = (now - Duration::days(1)).timestamp_millis() as u64;
        assert_eq!(format_chat_timestamp(yesterday, now), "Yesterday");

        let three_days_ago = (now - Duration::days(3)).timestamp_millis() as u64;
        let expected_weekday = (now - Duration::days(3)).format("%A").to_string();
        assert_eq!(format_chat_timestamp(three_days_ago, now), expected_weekday);

        let same_year = (now - Duration::days(30)).timestamp_millis() as u64;
        let expected_md = (now - Duration::days(30)).format("%b %-d").to_string();
        assert_eq!(format_chat_timestamp(same_year, now), expected_md);

        let last_year = Local
            .with_ymd_and_hms(2025, 11, 5, 10, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis() as u64;
        assert_eq!(format_chat_timestamp(last_year, now), "Nov 5, 2025");
    }

    #[test]
    fn zero_timestamp_is_blank_and_demo_offsets_render_as_recent_times() {
        let now = fixed_now();
        assert_eq!(format_chat_timestamp(0, now), "");

        let demo_ts = format_chat_timestamp(2_060, now);
        assert!(
            demo_ts.ends_with("AM") || demo_ts.ends_with("PM"),
            "expected recent time of day, got {demo_ts:?}"
        );
    }

    #[test]
    fn date_dividers_and_calendar_day_checks_work() {
        let now = fixed_now();
        let today_a = (now - Duration::minutes(20)).timestamp_millis() as u64;
        let today_b = (now - Duration::minutes(17)).timestamp_millis() as u64;
        let yesterday = (now - Duration::days(1)).timestamp_millis() as u64;

        assert_eq!(date_divider_label(today_a, now).as_deref(), Some("Today"));
        assert_eq!(
            date_divider_label(yesterday, now).as_deref(),
            Some("Yesterday")
        );
        assert!(same_calendar_day(today_a, today_b, now));
        assert!(!same_calendar_day(today_a, yesterday, now));
        assert!(within_grouping_window(today_a, today_b, now));
        assert!(!within_grouping_window(yesterday, today_a, now));
        assert_eq!(format_message_time(today_a, now), "7:10 PM");
        assert!(!within_grouping_window(0, today_a, now));
        assert!(!within_grouping_window(0, 0, now));
    }

    #[test]
    fn demo_offset_steps_stay_inside_the_five_minute_group() {
        let now = fixed_now();
        assert!(
            within_grouping_window(1_000, 1_060, now),
            "a 60-unit demo step is 3 minutes, not 6"
        );
        assert!(
            !within_grouping_window(1_000, 1_120, now),
            "two steps is 6 minutes and must not group directly"
        );
        assert!(same_calendar_day(1_000, 2_090, now));
    }

    #[test]
    fn slight_clock_skew_across_midnight_formats_as_today() {
        let just_before_midnight = Local
            .with_ymd_and_hms(2026, 12, 17, 23, 59, 0)
            .single()
            .expect("valid local datetime");
        let two_min_ahead = (just_before_midnight + Duration::minutes(2)).timestamp_millis() as u64;
        assert_eq!(
            date_divider_label(two_min_ahead, just_before_midnight).as_deref(),
            Some("Today")
        );
        assert_eq!(
            format_chat_timestamp(two_min_ahead, just_before_midnight),
            "12:01 AM"
        );
    }
}

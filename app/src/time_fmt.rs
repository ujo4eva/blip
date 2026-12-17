//! Human-friendly timestamp formatting for chat rows and transcripts.
//!
//! Real Signal timestamps are Unix epoch milliseconds (`>= 1_000_000_000_000`).
//! Demo fixtures use small synthetic offsets (`1_000`, `2_060`, …); those are
//! mapped relative to today so `--demo` shows realistic times instead of 1970.

use chrono::{DateTime, Datelike, Duration, Local, TimeZone};

/// Minimum value treated as a real Unix-epoch millisecond timestamp (Sep 2001).
const EPOCH_MS_THRESHOLD: u64 = 1_000_000_000_000;

/// Resolve a Signal `sent_at` timestamp (or small demo offset) to a local time.
pub fn resolve_local_time(sent_at: u64, now: DateTime<Local>) -> Option<DateTime<Local>> {
    if sent_at == 0 {
        return None;
    }
    if sent_at >= EPOCH_MS_THRESHOLD {
        let millis = i64::try_from(sent_at).ok()?;
        return Local.timestamp_millis_opt(millis).single();
    }
    // Small synthetic demo timestamps (e.g., 1000..2060): map near `now` so
    // each demo chat displays distinct, recent, realistic times.
    let minutes_ago = (3_000_i64.saturating_sub(sent_at as i64)).clamp(1, 3_000) / 10;
    Some(now - Duration::minutes(minutes_ago))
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

    if days_ago == 0 {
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
}

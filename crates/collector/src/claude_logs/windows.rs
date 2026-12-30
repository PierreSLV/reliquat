// SPDX-License-Identifier: GPL-3.0-or-later

//! Grouping of usage events into 5-hour windows.

use chrono::{DateTime, Timelike, Utc};

use super::{UsageEvent, WINDOW};
use crate::model::{ClaudeUsage, ClaudeUsageWindow, TokenCounts};

/// Summarizes deduplicated events: the active 5-hour window, if any, and the
/// tokens used since `today_start`.
///
/// Events may come in any order. Events later than `now` are ignored.
#[cfg(test)]
pub(crate) fn summarize(
    events: &[UsageEvent],
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
) -> ClaudeUsage {
    summarize_session(events, now, today_start, None)
}

/// Same summary, aligned on the real session of the account when its reset
/// time `session_end` is known: the window is then exactly the 5 hours
/// before it. Without it, or when it is not a running session (already
/// past, or more than 5 hours away), the window is estimated from the
/// events and marked as such.
pub(crate) fn summarize_session(
    events: &[UsageEvent],
    now: DateTime<Utc>,
    today_start: DateTime<Utc>,
    session_end: Option<DateTime<Utc>>,
) -> ClaudeUsage {
    let mut sorted: Vec<&UsageEvent> = events.iter().filter(|e| e.timestamp <= now).collect();
    sorted.sort_by_key(|e| e.timestamp);

    let mut today = TokenCounts::default();
    for event in sorted.iter().filter(|e| e.timestamp >= today_start) {
        today += event.tokens;
    }

    ClaudeUsage {
        current: match running_session(session_end, now) {
            Some((start, end)) => session_window(&sorted, start, end),
            None => last_window(&sorted).filter(|w| now < w.end),
        },
        today,
    }
}

/// Bounds of the real session when `session_end` is one that is running.
fn running_session(
    session_end: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let end = session_end?;
    let start = end.checked_sub_signed(WINDOW)?;
    (start <= now && now < end).then_some((start, end))
}

/// Builds the window of a real session from the events it contains. `None`
/// when the logs have no event in it.
fn session_window(
    sorted: &[&UsageEvent],
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Option<ClaudeUsageWindow> {
    let mut window: Option<ClaudeUsageWindow> = None;
    for event in sorted
        .iter()
        .filter(|e| start <= e.timestamp && e.timestamp < end)
    {
        let w = window.get_or_insert_with(|| ClaudeUsageWindow {
            start,
            end,
            is_active: true,
            estimated: false,
            tokens: TokenCounts::default(),
            by_model: Default::default(),
            message_count: 0,
            last_activity: event.timestamp,
        });
        add_event(w, event);
    }
    window
}

/// Builds the last window of events sorted by timestamp, if there are any.
fn last_window(sorted: &[&UsageEvent]) -> Option<ClaudeUsageWindow> {
    let mut window: Option<ClaudeUsageWindow> = None;
    for event in sorted {
        match window.as_mut() {
            Some(w) if event.timestamp < w.end => add_event(w, event),
            _ => {
                let mut fresh = open_window(event.timestamp);
                add_event(&mut fresh, event);
                window = Some(fresh);
            }
        }
    }
    window
}

/// Creates an empty window opened by an event at `first`.
fn open_window(first: DateTime<Utc>) -> ClaudeUsageWindow {
    let start = floor_to_hour(first);
    ClaudeUsageWindow {
        start,
        end: start
            .checked_add_signed(WINDOW)
            .unwrap_or(DateTime::<Utc>::MAX_UTC),
        is_active: true,
        estimated: true,
        tokens: TokenCounts::default(),
        by_model: Default::default(),
        message_count: 0,
        last_activity: first,
    }
}

/// Adds one event to a window. Events must be fed in timestamp order.
fn add_event(window: &mut ClaudeUsageWindow, event: &UsageEvent) {
    window.tokens += event.tokens;
    *window.by_model.entry(event.model.clone()).or_default() += event.tokens;
    window.message_count = window.message_count.saturating_add(1);
    window.last_activity = window.last_activity.max(event.timestamp);
}

/// Rounds down to the start of the UTC hour.
fn floor_to_hour(t: DateTime<Utc>) -> DateTime<Utc> {
    t.with_minute(0)
        .and_then(|t| t.with_second(0))
        .and_then(|t| t.with_nanosecond(0))
        .unwrap_or(t)
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn at(h: u32, m: u32, s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2025, 3, 10, h, m, s).unwrap()
    }

    fn tokens(n: u64) -> TokenCounts {
        TokenCounts {
            input: n,
            output: 2 * n,
            cache_creation: 0,
            cache_read: 0,
        }
    }

    fn event(ts: DateTime<Utc>, model: &str, n: u64) -> UsageEvent {
        UsageEvent {
            timestamp: ts,
            key: None,
            model: model.into(),
            tokens: tokens(n),
        }
    }

    fn sample() -> Vec<UsageEvent> {
        vec![
            event(at(8, 10, 0), "a", 1),
            event(at(8, 45, 0), "a", 2),
            event(at(9, 30, 0), "a", 3),
            event(at(14, 5, 0), "a", 4),
        ]
    }

    fn day_start() -> DateTime<Utc> {
        at(0, 0, 0)
    }

    #[test]
    fn real_session_sets_the_window() {
        // Session 07:30-12:30: the local estimate would say 08:00-13:00.
        let usage = summarize_session(&sample(), at(10, 0, 0), day_start(), Some(at(12, 30, 0)));
        let w = usage.current.unwrap();
        assert_eq!((w.start, w.end), (at(7, 30, 0), at(12, 30, 0)));
        assert!(!w.estimated);
        assert!(w.is_active);
        assert_eq!(w.message_count, 3);
        assert_eq!(w.tokens, tokens(6));
        assert_eq!(w.last_activity, at(9, 30, 0));
        let sum: u64 = w.by_model.values().map(TokenCounts::total).sum();
        assert_eq!(sum, w.tokens.total());
    }

    #[test]
    fn real_session_leaves_out_earlier_events() {
        // Session 09:00-14:00: the events of 08:10 and 08:45 belong to the
        // previous session, although the estimate would keep them.
        let usage = summarize_session(&sample(), at(10, 0, 0), day_start(), Some(at(14, 0, 0)));
        let w = usage.current.unwrap();
        assert_eq!(w.start, at(9, 0, 0));
        assert_eq!(w.message_count, 1);
        assert_eq!(w.tokens, tokens(3));
        // The total of the day is not affected.
        assert_eq!(usage.today, tokens(6));
    }

    #[test]
    fn real_session_without_event_has_no_window() {
        let usage = summarize_session(&sample(), at(21, 0, 0), day_start(), Some(at(23, 0, 0)));
        assert_eq!(usage.current, None);
    }

    #[test]
    fn unusable_session_end_falls_back_to_the_estimate() {
        let estimate = summarize(&sample(), at(10, 0, 0), day_start());
        assert!(estimate.current.as_ref().unwrap().estimated);
        // None, already past, exactly now, more than 5 hours away.
        for end in [
            None,
            Some(at(9, 0, 0)),
            Some(at(10, 0, 0)),
            Some(at(15, 0, 1)),
        ] {
            assert_eq!(
                summarize_session(&sample(), at(10, 0, 0), day_start(), end),
                estimate
            );
        }
    }

    #[test]
    fn two_windows_now_in_second() {
        let usage = summarize(&sample(), at(14, 30, 0), day_start());
        let w = usage.current.unwrap();
        assert_eq!((w.start, w.end), (at(14, 0, 0), at(19, 0, 0)));
        assert!(w.is_active);
        assert_eq!(w.message_count, 1);
        assert_eq!(w.last_activity, at(14, 5, 0));
        assert_eq!(w.tokens, tokens(4));
    }

    #[test]
    fn future_event_is_ignored() {
        let usage = summarize(&sample(), at(12, 0, 0), day_start());
        let w = usage.current.unwrap();
        assert_eq!((w.start, w.end), (at(8, 0, 0), at(13, 0, 0)));
        assert_eq!(w.message_count, 3);
        assert_eq!(w.last_activity, at(9, 30, 0));
        assert_eq!(usage.today, tokens(6));
    }

    #[test]
    fn expired_window_gives_none() {
        let events = &sample()[..3];
        assert_eq!(summarize(events, at(13, 30, 0), day_start()).current, None);
    }

    #[test]
    fn end_bound_is_exclusive() {
        assert_eq!(
            summarize(&sample(), at(19, 0, 0), day_start()).current,
            None
        );
    }

    #[test]
    fn empty_input() {
        let usage = summarize(&[], at(12, 0, 0), day_start());
        assert_eq!(usage.current, None);
        assert_eq!(usage.today, TokenCounts::default());
    }

    #[test]
    fn order_does_not_matter() {
        let sorted = sample();
        let mut shuffled = vec![
            sorted[2].clone(),
            sorted[3].clone(),
            sorted[0].clone(),
            sorted[1].clone(),
        ];
        for now in [at(12, 0, 0), at(14, 30, 0), at(19, 0, 0)] {
            assert_eq!(
                summarize(&sorted, now, day_start()),
                summarize(&shuffled, now, day_start())
            );
        }
        shuffled.reverse();
        assert_eq!(
            summarize(&sorted, at(14, 30, 0), day_start()),
            summarize(&shuffled, at(14, 30, 0), day_start())
        );
    }

    #[test]
    fn event_at_end_opens_new_window() {
        let events = vec![event(at(8, 10, 0), "a", 1), event(at(13, 0, 0), "a", 2)];
        let w = summarize(&events, at(13, 10, 0), day_start())
            .current
            .unwrap();
        assert_eq!((w.start, w.end), (at(13, 0, 0), at(18, 0, 0)));
        assert_eq!(w.message_count, 1);
        assert_eq!(w.tokens, tokens(2));
    }

    #[test]
    fn start_is_floored_to_hour() {
        let ts = at(8, 59, 59) + chrono::Duration::milliseconds(999);
        let events = vec![event(ts, "a", 1)];
        let w = summarize(&events, at(9, 0, 0), day_start())
            .current
            .unwrap();
        assert_eq!(w.start, at(8, 0, 0));
        assert_eq!(w.end, at(13, 0, 0));
        assert_eq!(w.last_activity, ts);
    }

    #[test]
    fn by_model_splits_and_sums_to_total() {
        let events = vec![
            event(at(8, 10, 0), "a", 1),
            event(at(8, 20, 0), "b", 10),
            event(at(8, 30, 0), "a", 100),
        ];
        let w = summarize(&events, at(9, 0, 0), day_start())
            .current
            .unwrap();
        assert_eq!(w.by_model.len(), 2);
        assert_eq!(w.by_model["a"], tokens(101));
        assert_eq!(w.by_model["b"], tokens(10));
        let mut sum = TokenCounts::default();
        for t in w.by_model.values() {
            sum += *t;
        }
        assert_eq!(sum, w.tokens);
    }

    #[test]
    fn today_bounds() {
        let today_start = at(6, 0, 0);
        let events = vec![
            event(at(5, 59, 59), "a", 1),   // before today: excluded
            event(at(6, 0, 0), "a", 10),    // exactly today_start: included
            event(at(7, 0, 0), "a", 100),   // before current window: included
            event(at(20, 0, 0), "a", 1000), // current window
        ];
        let usage = summarize(&events, at(20, 30, 0), today_start);
        assert_eq!(usage.today, tokens(1110));
        assert_eq!(usage.current.unwrap().tokens, tokens(1000));
    }

    #[test]
    fn chain_of_three_windows_returns_last() {
        let events = vec![
            event(at(0, 30, 0), "a", 1),
            event(at(5, 30, 0), "a", 2),
            event(at(10, 30, 0), "a", 4),
        ];
        let w = summarize(&events, at(11, 0, 0), day_start())
            .current
            .unwrap();
        assert_eq!((w.start, w.end), (at(10, 0, 0), at(15, 0, 0)));
        assert_eq!(w.message_count, 1);
        assert_eq!(w.tokens, tokens(4));
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later

//! Parsing of one log line into a usage event.

use std::borrow::Cow;

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::UsageEvent;
use crate::model::TokenCounts;

/// Model name written by Claude Code for responses it generated itself.
const SYNTHETIC_MODEL: &str = "<synthetic>";

/// The only fields of a log line that matter. Everything else is skipped by
/// serde without being materialized.
#[derive(Deserialize)]
struct RawLine<'a> {
    #[serde(rename = "type", borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    uuid: Option<Cow<'a, str>>,
    #[serde(borrow)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(rename = "requestId", borrow)]
    request_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    message: Option<RawMessage<'a>>,
}

#[derive(Deserialize)]
struct RawMessage<'a> {
    #[serde(borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    usage: Option<RawUsage>,
}

/// Top-level counters only: `iterations[]` and the `cache_creation` object
/// repeat the same numbers and must not be added again.
#[derive(Deserialize)]
struct RawUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
}

impl RawUsage {
    fn into_counts(self) -> TokenCounts {
        TokenCounts {
            input: self.input_tokens.unwrap_or(0),
            output: self.output_tokens.unwrap_or(0),
            cache_creation: self.cache_creation_input_tokens.unwrap_or(0),
            cache_read: self.cache_read_input_tokens.unwrap_or(0),
        }
    }
}

/// Extracts the usage of an assistant response from one log line.
///
/// Returns `None` for every line that carries no countable usage.
pub(crate) fn parse_line(line: &str) -> Option<UsageEvent> {
    let line = line.trim();
    // Cheap rejection: most lines carry no usage and can be huge.
    if !line.contains("\"usage\"") {
        return None;
    }
    let raw: RawLine = serde_json::from_str(line).ok()?;
    if raw.kind.as_deref() != Some("assistant") {
        return None;
    }
    let timestamp = DateTime::parse_from_rfc3339(raw.timestamp.as_deref()?)
        .ok()?
        .with_timezone(&Utc);
    let message = raw.message?;
    let model = message.model?;
    if model == SYNTHETIC_MODEL {
        return None;
    }
    let tokens = message.usage?.into_counts();
    if tokens.total() == 0 {
        return None;
    }
    let key = match (&message.id, &raw.uuid) {
        (Some(id), _) => Some(format!("{id}:{}", raw.request_id.as_deref().unwrap_or(""))),
        (None, Some(uuid)) => Some(format!("uuid:{uuid}")),
        (None, None) => None,
    };
    Some(UsageEvent {
        timestamp,
        key,
        model: model.into_owned(),
        tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    const UUID: &str = "00000000-0000-4000-8000-000000000001";

    fn line(kind: &str, ts: &str, ids: &str, usage: &str) -> String {
        format!(
            r#"{{"type":"{kind}","timestamp":"{ts}",{ids}"message":{{{}"model":"claude-sonnet-5-5","content":[],"usage":{usage}}}}}"#,
            r#""id":"msg_test_0001","#
        )
    }

    fn nominal() -> String {
        format!(
            r#"{{"type":"assistant","uuid":"{UUID}","timestamp":"2026-01-15T08:10:00.000Z","requestId":"req_test_0001","message":{{"id":"msg_test_0001","model":"claude-sonnet-5-5","content":[],"usage":{{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":1000,"cache_read_input_tokens":5000}}}}}}"#
        )
    }

    /// Builds a line from raw top-level fields and a raw `message` object.
    fn raw(top: &str, message: &str) -> String {
        format!(r#"{{{top}"message":{message}}}"#)
    }

    const USAGE: &str = r#""usage":{"input_tokens":1,"output_tokens":2}"#;

    #[test]
    fn nominal_line() {
        let ev = parse_line(&nominal()).expect("event");
        assert_eq!(
            ev.timestamp,
            Utc.with_ymd_and_hms(2026, 1, 15, 8, 10, 0).unwrap()
        );
        assert_eq!(ev.key.as_deref(), Some("msg_test_0001:req_test_0001"));
        assert_eq!(ev.model, "claude-sonnet-5-5");
        assert_eq!(
            ev.tokens,
            TokenCounts {
                input: 100,
                output: 50,
                cache_creation: 1000,
                cache_read: 5000
            }
        );
    }

    #[test]
    fn no_double_counting() {
        let usage = r#"{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":1000,"cache_read_input_tokens":5000,"cache_creation":{"ephemeral_5m_input_tokens":1000,"ephemeral_1h_input_tokens":0},"iterations":[{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":1000,"cache_read_input_tokens":5000}]}"#;
        let l = line(
            "assistant",
            "2026-01-15T08:10:00Z",
            r#""requestId":"req_test_0001","#,
            usage,
        );
        assert_eq!(parse_line(&l).expect("event").tokens.total(), 6150);
    }

    #[test]
    fn absent_and_null_counters_are_zero() {
        let usage = r#"{"input_tokens":7,"output_tokens":null,"cache_read_input_tokens":3}"#;
        let l = line("assistant", "2026-01-15T08:10:00Z", "", usage);
        let t = parse_line(&l).expect("event").tokens;
        assert_eq!(
            t,
            TokenCounts {
                input: 7,
                output: 0,
                cache_creation: 0,
                cache_read: 3
            }
        );
    }

    #[test]
    fn other_types_are_ignored() {
        for kind in ["user", "system"] {
            let l = line(kind, "2026-01-15T08:10:00Z", "", r#"{"input_tokens":5}"#);
            assert_eq!(parse_line(&l), None, "{kind}");
        }
        let cost = r#"{"type":"cost-state","timestamp":"2026-01-15T08:10:00Z","modelUsage":{"claude-sonnet-5-5":{"input_tokens":5,"output_tokens":5}}}"#;
        assert_eq!(parse_line(cost), None);
    }

    #[test]
    fn top_level_usage_is_ignored() {
        let l = r#"{"type":"api-request","timestamp":"2026-01-15T08:10:00Z","usage":{"input_tokens":5,"output_tokens":5}}"#;
        assert_eq!(parse_line(l), None);
        let l = r#"{"type":"assistant","timestamp":"2026-01-15T08:10:00Z","usage":{"input_tokens":5},"message":{"model":"m"}}"#;
        assert_eq!(parse_line(l), None);
    }

    #[test]
    fn synthetic_model_is_ignored() {
        let l = nominal().replace("claude-sonnet-5-5", "<synthetic>");
        assert_eq!(parse_line(&l), None);
    }

    #[test]
    fn missing_model_is_ignored() {
        let l = raw(
            r#""type":"assistant","timestamp":"2026-01-15T08:10:00Z","#,
            &format!("{{{USAGE}}}"),
        );
        assert_eq!(parse_line(&l), None);
    }

    #[test]
    fn zero_total_is_ignored() {
        let usage = r#"{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":null}"#;
        let l = line("assistant", "2026-01-15T08:10:00Z", "", usage);
        assert_eq!(parse_line(&l), None);
    }

    #[test]
    fn bad_timestamp_is_ignored() {
        let missing = raw(
            r#""type":"assistant","#,
            &format!(r#"{{"model":"m",{USAGE}}}"#),
        );
        assert_eq!(parse_line(&missing), None);
        let l = line("assistant", "yesterday", "", r#"{"input_tokens":5}"#);
        assert_eq!(parse_line(&l), None);
    }

    #[test]
    fn offset_timestamp_is_converted_to_utc() {
        let l = line(
            "assistant",
            "2026-01-15T10:10:00+02:00",
            "",
            r#"{"input_tokens":5}"#,
        );
        assert_eq!(
            parse_line(&l).expect("event").timestamp,
            Utc.with_ymd_and_hms(2026, 1, 15, 8, 10, 0).unwrap()
        );
    }

    #[test]
    fn key_fallbacks() {
        let top =
            format!(r#""type":"assistant","uuid":"{UUID}","timestamp":"2026-01-15T08:10:00Z","#);
        let msg = format!(r#"{{"model":"m",{USAGE}}}"#);
        let ev = parse_line(&raw(&top, &msg)).expect("event");
        assert_eq!(ev.key, Some(format!("uuid:{UUID}")));

        let top = r#""type":"assistant","timestamp":"2026-01-15T08:10:00Z","#;
        let ev = parse_line(&raw(top, &msg)).expect("event");
        assert_eq!(ev.key, None);

        let msg = format!(r#"{{"id":"msg_test_0001","model":"m",{USAGE}}}"#);
        let ev = parse_line(&raw(top, &msg)).expect("event");
        assert_eq!(ev.key.as_deref(), Some("msg_test_0001:"));
    }

    #[test]
    fn garbage_is_ignored() {
        let full = nominal();
        let cut = full.find("\"cache_creation_input_tokens\"").unwrap() + 10;
        for l in [
            "",
            "   ",
            "hello world",
            "not json \"usage\"",
            "{\"usage\":",
            &full[..cut],
            r#"{"type":"assistant","message":{"usage":{"input_tokens":"5"}}}"#,
            r#"{"type":"assistant","message":{"usage":{"input_tokens":-5}}}"#,
        ] {
            assert_eq!(parse_line(l), None, "{l}");
        }
    }

    #[test]
    fn crlf_is_accepted() {
        let l = format!("{}\r\n", nominal());
        assert!(parse_line(&l).is_some());
    }
}

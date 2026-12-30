// SPDX-License-Identifier: GPL-3.0-or-later

//! Loaded models reported by a local Ollama server.

use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::Deserialize;

use crate::model::{Error, InstalledModel, OllamaModel, OllamaStatus};

/// Default base URL of a local Ollama server.
pub const DEFAULT_BASE_URL: &str = "http://localhost:11434";

const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(1);
/// Loading a model into memory can take minutes.
const LOAD_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const UNLOAD_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest error body kept when the server does not send a JSON `error`.
const MAX_ERROR_CHARS: usize = 200;
/// Expiry dates further than this are treated as "never" (infinite keep-alive).
const MAX_EXPIRY_YEARS: i64 = 10;

/// Wire shape of `GET /api/ps`.
#[derive(Deserialize)]
struct WirePs {
    models: Option<Vec<WireModel>>,
}

#[derive(Deserialize)]
struct WireModel {
    name: Option<String>,
    model: Option<String>,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    size_vram: u64,
    #[serde(default)]
    context_length: u32,
    details: Option<WireDetails>,
    expires_at: Option<String>,
}

#[derive(Deserialize)]
struct WireDetails {
    parameter_size: Option<String>,
    quantization_level: Option<String>,
}

#[derive(Deserialize)]
struct WireVersion {
    version: Option<String>,
}

/// Parses the body of `GET /api/ps`.
pub fn parse_ps(json: &str) -> Result<Vec<OllamaModel>, Error> {
    parse_ps_at(json, Utc::now())
}

/// Parses the body of `GET /api/version`. `None` if unusable.
pub fn parse_version(json: &str) -> Option<String> {
    let wire: WireVersion = serde_json::from_str(json).ok()?;
    non_empty(wire.version)
}

fn parse_ps_at(json: &str, now: DateTime<Utc>) -> Result<Vec<OllamaModel>, Error> {
    let wire: WirePs = serde_json::from_str(json)?;
    Ok(wire
        .models
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| convert(m, now))
        .collect())
}

/// Converts a wire model; a model with neither `name` nor `model` is dropped.
fn convert(m: WireModel, now: DateTime<Utc>) -> Option<OllamaModel> {
    let name = m.name.or(m.model)?;
    let (parameter_size, quantization) = match m.details {
        Some(d) => (non_empty(d.parameter_size), non_empty(d.quantization_level)),
        None => (None, None),
    };
    Some(OllamaModel {
        name,
        size_bytes: m.size,
        size_vram_bytes: m.size_vram,
        context_length: (m.context_length > 0).then_some(m.context_length),
        parameter_size,
        quantization,
        expires_at: m.expires_at.as_deref().and_then(|s| parse_expiry(s, now)),
    })
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|s| !s.is_empty())
}

/// Parses an RFC 3339 date to UTC; `None` if unreadable or over 10 years away.
fn parse_expiry(s: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let date = DateTime::parse_from_rfc3339(s).ok()?.with_timezone(&Utc);
    let limit = now.checked_add_signed(ChronoDuration::days(365 * MAX_EXPIRY_YEARS))?;
    (date <= limit).then_some(date)
}

/// Queries a local Ollama server. Never fails: any problem yields `Unreachable`.
pub fn fetch(base_url: &str) -> OllamaStatus {
    let Ok(base) = checked_base(base_url) else {
        return OllamaStatus::Unreachable;
    };
    let agent = build_agent();
    let Some(models) =
        get_text(&agent, &format!("{base}/api/ps")).and_then(|body| parse_ps(&body).ok())
    else {
        return OllamaStatus::Unreachable;
    };
    let version =
        get_text(&agent, &format!("{base}/api/version")).and_then(|body| parse_version(&body));
    OllamaStatus::Running { version, models }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteError {
    Address,
    Connection,
    Http(u16),
    Response,
}

/// Accept a bare HTTP(S) origin. Reject credentials, paths and query strings.
pub fn remote_origin(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.contains('#') {
        return None;
    }
    let uri: ureq::http::Uri = raw.parse().ok()?;
    let scheme = uri.scheme_str()?;
    let authority = uri.authority()?.as_str();
    if !matches!(scheme, "http" | "https")
        || uri.host().is_none_or(str::is_empty)
        || authority.contains('@')
        || authority != uri.host()? && uri.port_u16().is_none_or(|port| port == 0)
        || !matches!(uri.path_and_query().map(|p| p.as_str()), None | Some("/"))
    {
        return None;
    }
    Some(format!("{scheme}://{authority}"))
}

/// Read running models once from the configured server. Command endpoints
/// continue to use checked_base and always require loopback.
pub fn remote_models(raw: &str) -> Result<Vec<OllamaModel>, RemoteError> {
    let base = remote_origin(raw).ok_or(RemoteError::Address)?;
    let agent = build_agent_with(Duration::from_secs(3), false);
    let mut response = agent
        .get(format!("{base}/api/ps"))
        .call()
        .map_err(|_| RemoteError::Connection)?;
    let status = response.status();
    if !status.is_success() {
        return Err(RemoteError::Http(status.as_u16()));
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(512 * 1024)
        .read_to_string()
        .map_err(|_| RemoteError::Response)?;
    let wire: WirePs = serde_json::from_str(&body).map_err(|_| RemoteError::Response)?;
    let now = Utc::now();
    Ok(wire
        .models
        .ok_or(RemoteError::Response)?
        .into_iter()
        .filter_map(|m| convert(m, now))
        .collect())
}

fn build_agent() -> ureq::Agent {
    build_agent_with(REQUEST_TIMEOUT, true)
}

/// Same agent with another total timeout. With `status_as_error` false a
/// non-2xx answer is returned as a response instead of an error.
fn build_agent_with(total: Duration, status_as_error: bool) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_global(Some(total))
        .http_status_as_error(status_as_error)
        // Connect directly to the configured endpoint.
        .proxy(None)
        // Keep the request on the configured endpoint.
        .max_redirects(0)
        .build();
    ureq::Agent::new_with_config(config)
}

/// GET a URL and return the body as text; `None` on any failure (non-2xx included).
fn get_text(agent: &ureq::Agent, url: &str) -> Option<String> {
    let mut response = agent.get(url).call().ok()?;
    response.body_mut().read_to_string().ok()
}

/// Wire shape of `GET /api/tags`.
#[derive(Deserialize)]
struct WireTags {
    models: Option<Vec<WireInstalled>>,
}

#[derive(Deserialize)]
struct WireInstalled {
    name: Option<String>,
    model: Option<String>,
    #[serde(default)]
    size: u64,
    details: Option<WireDetails>,
    modified_at: Option<String>,
}

/// Parses the body of `GET /api/tags`. The result is sorted by name.
pub fn parse_tags(json: &str) -> Result<Vec<InstalledModel>, Error> {
    let wire: WireTags = serde_json::from_str(json)?;
    let mut models: Vec<InstalledModel> = wire
        .models
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| {
            let name = m.name.or(m.model)?;
            let (parameter_size, quantization) = match m.details {
                Some(d) => (non_empty(d.parameter_size), non_empty(d.quantization_level)),
                None => (None, None),
            };
            Some(InstalledModel {
                name,
                size_bytes: m.size,
                parameter_size,
                quantization,
                modified_at: m
                    .modified_at
                    .as_deref()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.with_timezone(&Utc)),
            })
        })
        .collect();
    models.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(models)
}

/// True only for `http://localhost`, `127.0.0.1` or `[::1]`, with an optional
/// numeric port and at most one trailing `/`. Anything else is refused.
pub fn is_local_url(base_url: &str) -> bool {
    let Some(rest) = base_url.strip_prefix("http://") else {
        return false;
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let host = ["localhost", "127.0.0.1", "[::1]"]
        .into_iter()
        .find(|h| rest.starts_with(h));
    let Some(host) = host else {
        return false;
    };
    match rest[host.len()..].strip_prefix(':') {
        None => rest.len() == host.len(),
        Some(port) => !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()),
    }
}

/// Lists the models installed in a local Ollama store.
pub fn list_installed(base_url: &str) -> Result<Vec<InstalledModel>, Error> {
    let base = checked_base(base_url)?;
    let agent = build_agent_with(REQUEST_TIMEOUT, false);
    let body = send_checked(agent.get(format!("{base}/api/tags")).call())?;
    parse_tags(&body)
}

/// Only retain numeric architecture fields and capabilities. The full show
/// reply can also contain a template or system prompt.
#[derive(Clone, Copy, Debug, Default)]
pub struct Architecture {
    pub max_context: Option<u32>,
    pub kv_bytes: Option<u64>,
    pub embedding_only: bool,
    pub remote: bool,
}

pub fn architecture(base_url: &str, name: &str) -> Result<Architecture, Error> {
    let base = checked_base(base_url)?;
    let body = send_checked(
        build_agent_with(REQUEST_TIMEOUT, false)
            .post(format!("{base}/api/show"))
            .header("Content-Type", "application/json")
            .send(serde_json::json!({"model":name}).to_string()),
    )?;
    let data: serde_json::Value = serde_json::from_str(&body)?;
    let info = &data["model_info"];
    let arch = info["general.architecture"].as_str().unwrap_or_default();
    let get = |key: &str| info[format!("{arch}.{key}")].as_u64().filter(|v| *v > 0);
    let kv_bytes = (|| {
        let heads = get("attention.head_count_kv")?;
        let key = get("attention.key_length")
            .or_else(|| get("embedding_length")?.checked_div(get("attention.head_count")?))?;
        let val = get("attention.value_length").unwrap_or(key);
        key.checked_add(val)?
            .checked_mul(2)?
            .checked_mul(heads)?
            .checked_mul(get("block_count")?)
    })();
    let supports = |cap: &str| {
        data["capabilities"]
            .as_array()
            .is_some_and(|a| a.iter().any(|c| c == cap))
    };
    Ok(Architecture {
        max_context: get("context_length").and_then(|v| u32::try_from(v).ok()),
        kv_bytes,
        embedding_only: supports("embedding") && !supports("completion"),
        remote: ["remote_model", "remote_host"]
            .iter()
            .any(|&field| data[field].as_str().is_some_and(|v| !v.is_empty())),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Retention {
    #[default]
    Server,
    Five,
    Thirty,
    Always,
}

pub fn preload(
    base_url: &str,
    name: &str,
    context: Option<u32>,
    keep: Retention,
) -> Result<(), Error> {
    let meta = architecture(base_url, name)?;
    if meta.remote || name.ends_with(":cloud") || name.ends_with("-cloud") {
        return Err(Error::NotLocal("remote model".into()));
    }
    let mut body = serde_json::json!({"model":name});
    let route = if meta.embedding_only {
        body["input"] = serde_json::json!([]);
        "embed"
    } else {
        body["stream"] = false.into();
        "generate"
    };
    if let Some(ctx) = context {
        body["options"] = serde_json::json!({"num_ctx":ctx});
    }
    match keep {
        Retention::Server => (),
        Retention::Five => body["keep_alive"] = "5m".into(),
        Retention::Thirty => body["keep_alive"] = "30m".into(),
        Retention::Always => body["keep_alive"] = (-1).into(),
    }
    post_model(base_url, route, &body, LOAD_TIMEOUT)
}

/// Loads a model into memory (empty generate request).
pub fn load(base_url: &str, model: &str) -> Result<(), Error> {
    let body = serde_json::json!({ "model": model, "stream": false });
    post_model(base_url, "generate", &body, LOAD_TIMEOUT)
}

/// Unloads a model from memory (`keep_alive: 0`).
pub fn unload(base_url: &str, model: &str) -> Result<(), Error> {
    let body = serde_json::json!({ "model": model, "keep_alive": 0, "stream": false });
    post_model(base_url, "generate", &body, UNLOAD_TIMEOUT)
}

fn checked_base(base_url: &str) -> Result<&str, Error> {
    if is_local_url(base_url) {
        Ok(base_url.trim_end_matches('/'))
    } else {
        Err(Error::NotLocal(base_url.to_string()))
    }
}

fn post_model(
    base_url: &str,
    route: &str,
    body: &serde_json::Value,
    total: Duration,
) -> Result<(), Error> {
    let base = checked_base(base_url)?;
    let agent = build_agent_with(total, false);
    let result = agent
        .post(format!("{base}/api/{route}"))
        .header("Content-Type", "application/json")
        .send(body.to_string());
    send_checked(result).map(|_| ())
}

/// Turns a response into its body, or a non-2xx status / transport failure
/// into the matching error.
fn send_checked(
    result: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<String, Error> {
    let mut response = result.map_err(map_transport_error)?;
    let status = response.status();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(map_transport_error);
    if status.is_success() {
        body
    } else {
        Err(Error::OllamaHttp {
            status: status.as_u16(),
            message: error_message(&body.unwrap_or_default()),
        })
    }
}

fn map_transport_error(e: ureq::Error) -> Error {
    match e {
        ureq::Error::Timeout(_) => Error::OllamaTimeout,
        ureq::Error::Io(ref io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            Error::OllamaTimeout
        }
        _ => Error::OllamaUnreachable,
    }
}

/// The `error` field of an Ollama error body, else the body cut to 200 characters.
fn error_message(body: &str) -> String {
    #[derive(Deserialize)]
    struct WireError {
        error: Option<String>,
    }
    match serde_json::from_str::<WireError>(body) {
        Ok(WireError { error: Some(e) }) => e,
        _ => body.chars().take(MAX_ERROR_CHARS).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn expiry_far_in_future_is_none() {
        let now = at("2026-06-01T00:00:00Z");
        assert_eq!(parse_expiry("2318-04-11T23:47:16.854775807Z", now), None);
        assert_eq!(parse_expiry("2036-07-01T00:00:00Z", now), None);
    }

    #[test]
    fn expiry_within_ten_years_is_kept() {
        let now = at("2026-06-01T00:00:00Z");
        assert_eq!(
            parse_expiry("2030-01-01T01:00:00+01:00", now),
            Some(at("2030-01-01T00:00:00Z"))
        );
        // Past dates are kept too.
        assert_eq!(
            parse_expiry("2020-01-01T00:00:00Z", now),
            Some(at("2020-01-01T00:00:00Z"))
        );
    }

    #[test]
    fn unreadable_expiry_does_not_fail_parsing() {
        let now = at("2026-06-01T00:00:00Z");
        let json = r#"{"models":[{"name":"a","expires_at":"garbage"}]}"#;
        let models = parse_ps_at(json, now).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].expires_at, None);
    }

    #[test]
    fn name_falls_back_to_model_and_defaults_apply() {
        let now = at("2026-06-01T00:00:00Z");
        let json = r#"{"models":[{"model":"m:1"},{"name":"n","details":{"parameter_size":""}}]}"#;
        let models = parse_ps_at(json, now).unwrap();
        assert_eq!(models[0].name, "m:1");
        assert_eq!(models[0].size_bytes, 0);
        assert_eq!(models[0].context_length, None);
        assert_eq!(models[1].parameter_size, None);
    }

    #[test]
    fn null_models_is_empty() {
        let now = at("2026-06-01T00:00:00Z");
        assert!(parse_ps_at(r#"{"models":null}"#, now).unwrap().is_empty());
    }
}

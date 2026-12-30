// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;

use chrono::{DateTime, Utc};
use collector::Error;
use collector::ollama::{is_local_url, list_installed, load, parse_tags, unload};
use serde_json::{Value, json};

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/ollama/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

fn utc(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

#[test]
fn local_urls() {
    for url in [
        "http://localhost:11434",
        "http://127.0.0.1:1",
        "http://[::1]:11434/",
        "http://localhost",
        "http://localhost/",
    ] {
        assert!(is_local_url(url), "{url}");
    }
    for url in [
        "https://localhost:11434",
        "http://localhost.evil.example",
        "http://localhost@evil.example",
        "http://evil.example:11434",
        "http://localhost:11434/api",
        "http://localhost:abc",
        "http://localhost:",
        "http://localhost:11434//",
        "http://localhost?x=1",
        "http://localhost#a",
        "http://127.0.0.1.evil.example",
        "http://[::1]x",
        "localhost:11434",
        "",
    ] {
        assert!(!is_local_url(url), "{url}");
    }
}

#[test]
fn tags_empty_null_and_invalid() {
    assert!(parse_tags(&fixture("tags_empty.json")).unwrap().is_empty());
    assert!(parse_tags(r#"{"models":null}"#).unwrap().is_empty());
    assert!(parse_tags("{}").unwrap().is_empty());
    assert!(matches!(parse_tags("nope"), Err(Error::OllamaParse(_))));
}

#[test]
fn tags_two_models_sorted_and_utc() {
    let models = parse_tags(&fixture("tags_two_models.json")).unwrap();
    let names: Vec<_> = models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["gemma4:latest", "qwen4:0.5b"]);
    assert_eq!(models[0].size_bytes, 5_000_000_000);
    assert_eq!(models[0].parameter_size.as_deref(), Some("8.0B"));
    assert_eq!(models[0].quantization.as_deref(), Some("Q4_K_M"));
    assert_eq!(models[0].modified_at, Some(utc("2026-01-05T08:00:00Z")));
    assert_eq!(
        models[1].modified_at,
        Some(utc("2026-01-10T12:30:00.123456789Z"))
    );
}

#[test]
fn tags_unknown_fields() {
    let models = parse_tags(&fixture("tags_unknown_fields.json")).unwrap();
    let names: Vec<_> = models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["alpha:latest", "zeta:1b"]);
    assert_eq!(models[0].parameter_size.as_deref(), Some("3B"));
    assert_eq!(models[1].name, "zeta:1b");
    assert_eq!(models[1].parameter_size, None);
    assert_eq!(models[1].quantization, None);
    assert_eq!(models[1].modified_at, None);
    assert_eq!(models[1].size_bytes, 100);
}

struct Seen {
    request_line: String,
    content_type: Option<String>,
    body: Vec<u8>,
}

/// Serves `connections` requests with the same canned response and reports
/// what it saw through the channel.
fn serve(
    response: String,
    connections: usize,
) -> (u16, mpsc::Receiver<Seen>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let response = response.replace("{port}", &port.to_string());
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        for _ in 0..connections {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            let mut content_type = None;
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    match k.to_ascii_lowercase().as_str() {
                        "content-type" => content_type = Some(v.trim().to_string()),
                        "content-length" => length = v.trim().parse().unwrap(),
                        _ => {}
                    }
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
            let _ = tx.send(Seen {
                request_line,
                content_type,
                body,
            });
        }
    });
    (port, rx, handle)
}

fn http(status: &str, extra: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

#[test]
fn load_sends_expected_request() {
    let (port, rx, handle) = serve(http("200 OK", "", r#"{"done":true}"#), 1);
    load(&url(port), "gemma4:latest").unwrap();
    handle.join().unwrap();
    let seen = rx.recv().unwrap();
    assert!(seen.request_line.starts_with("POST /api/generate "));
    assert_eq!(seen.content_type.as_deref(), Some("application/json"));
    let body: Value = serde_json::from_slice(&seen.body).unwrap();
    assert_eq!(body, json!({"model": "gemma4:latest", "stream": false}));
}

#[test]
fn unload_sends_keep_alive_zero() {
    let (port, rx, handle) = serve(http("200 OK", "", "{}"), 1);
    unload(&format!("{}/", url(port)), "a\"b").unwrap();
    handle.join().unwrap();
    let seen = rx.recv().unwrap();
    assert!(seen.request_line.starts_with("POST /api/generate "));
    let body: Value = serde_json::from_slice(&seen.body).unwrap();
    assert_eq!(
        body,
        json!({"model": "a\"b", "keep_alive": 0, "stream": false})
    );
}

#[test]
fn http_error_uses_error_field() {
    let (port, _rx, handle) = serve(
        http("404 Not Found", "", r#"{"error":"model 'x' not found"}"#),
        1,
    );
    let err = load(&url(port), "x").unwrap_err();
    handle.join().unwrap();
    match err {
        Error::OllamaHttp { status, message } => {
            assert_eq!(status, 404);
            assert_eq!(message, "model 'x' not found");
        }
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn http_error_raw_body_is_truncated_on_char_boundary() {
    let body = "é".repeat(300);
    let (port, _rx, handle) = serve(http("500 Internal Server Error", "", &body), 1);
    let err = unload(&url(port), "x").unwrap_err();
    handle.join().unwrap();
    match err {
        Error::OllamaHttp { status, message } => {
            assert_eq!(status, 500);
            assert_eq!(message, "é".repeat(200));
        }
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn redirect_is_not_followed() {
    // `{port}` in the response is replaced by the server's own port, so a
    // followed redirect would come back to this server as a second request.
    let (port, rx, handle) = serve(
        http(
            "302 Found",
            "Location: http://127.0.0.1:{port}/elsewhere\r\n",
            "",
        ),
        2,
    );
    let err = load(&url(port), "x").unwrap_err();
    assert!(
        matches!(err, Error::OllamaHttp { status: 302, .. }),
        "{err:?}"
    );
    // Unblock the second accept with a dummy connection (empty request line).
    let _ = std::net::TcpStream::connect(("127.0.0.1", port));
    handle.join().unwrap();
    let lines: Vec<String> = rx.try_iter().map(|s| s.request_line).collect();
    assert_eq!(
        lines.iter().filter(|l| !l.is_empty()).count(),
        1,
        "{lines:?}"
    );
    assert!(lines[0].starts_with("POST /api/generate "));
}

#[test]
fn closed_port_is_unreachable() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    assert!(matches!(
        load(&url(port), "x"),
        Err(Error::OllamaUnreachable)
    ));
    assert!(matches!(
        list_installed(&url(port)),
        Err(Error::OllamaUnreachable)
    ));
}

#[test]
fn list_installed_nominal() {
    let (port, rx, handle) = serve(http("200 OK", "", &fixture("tags_two_models.json")), 1);
    let models = list_installed(&url(port)).unwrap();
    handle.join().unwrap();
    assert!(
        rx.recv()
            .unwrap()
            .request_line
            .starts_with("GET /api/tags ")
    );
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].name, "gemma4:latest");
}

#[test]
fn list_installed_invalid_body_is_parse_error() {
    let (port, _rx, handle) = serve(http("200 OK", "", "not json"), 1);
    let err = list_installed(&url(port)).unwrap_err();
    handle.join().unwrap();
    assert!(matches!(err, Error::OllamaParse(_)));
}

#[test]
fn non_local_url_is_refused_without_connecting() {
    let bad = "http://example.invalid:11434";
    assert!(matches!(list_installed(bad), Err(Error::NotLocal(u)) if u == bad));
    assert!(matches!(load(bad, "x"), Err(Error::NotLocal(_))));
    assert!(matches!(unload(bad, "x"), Err(Error::NotLocal(_))));
}

#[test]
fn metadata_and_context_are_local_and_explicit() {
    use collector::ollama::{Retention, architecture, preload};
    let text = r#"{"capabilities":["completion"],"model_info":{"general.architecture":"arch","arch.context_length":32768,"arch.block_count":40,"arch.attention.head_count_kv":8,"arch.attention.key_length":128}}"#;
    let (port, rx, h) = serve(http("200 OK", "", text), 3);
    let meta = architecture(&url(port), "atlas").unwrap();
    assert_eq!(meta.kv_bytes, Some(163840));
    assert_eq!(meta.max_context, Some(32768));
    preload(&url(port), "atlas", Some(8192), Retention::Thirty).unwrap();
    h.join().unwrap();
    for _ in 0..2 {
        assert!(
            rx.recv()
                .unwrap()
                .request_line
                .starts_with("POST /api/show ")
        );
    }
    let seen = rx.recv().unwrap();
    assert!(seen.request_line.starts_with("POST /api/generate "));
    assert_eq!(
        serde_json::from_slice::<Value>(&seen.body).unwrap(),
        json!({"model":"atlas","stream":false,"options":{"num_ctx":8192},"keep_alive":"30m"})
    );
}
#[test]
fn embedding_uses_empty_input_and_remote_is_blocked() {
    use collector::ollama::{Retention, preload};
    let (port, rx, h) = serve(http("200 OK", "", r#"{"capabilities":["embedding"]}"#), 2);
    preload(&url(port), "vectors", None, Retention::Always).unwrap();
    h.join().unwrap();
    let _ = rx.recv().unwrap();
    let seen = rx.recv().unwrap();
    assert!(seen.request_line.starts_with("POST /api/embed "));
    assert_eq!(
        serde_json::from_slice::<Value>(&seen.body).unwrap(),
        json!({"model":"vectors","input":[],"keep_alive":-1})
    );
    let (port, _, h) = serve(http("200 OK", "", r#"{"remote_model":"remote"}"#), 1);
    assert!(matches!(
        preload(&url(port), "remote", None, Retention::Five),
        Err(Error::NotLocal(_))
    ));
    h.join().unwrap();
    assert!(matches!(
        preload("https://example.invalid", "abc", None, Retention::Server),
        Err(Error::NotLocal(_))
    ));
}

#[test]
fn remote_address_is_a_plain_http_origin() {
    use collector::ollama::remote_origin;
    assert_eq!(
        remote_origin(" https://ollama.example:443/ ").as_deref(),
        Some("https://ollama.example:443")
    );
    assert_eq!(
        remote_origin("http://[fd00::1]:11434").as_deref(),
        Some("http://[fd00::1]:11434")
    );
    for raw in [
        "",
        "ollama.example:11434",
        "ftp://ollama.example",
        "http://token@ollama.example",
        "http://ollama.example:abc",
        "http://ollama.example:99999",
        "http://ollama.example/api",
        "http://ollama.example?token=redacted",
        "https://ollama.example#secret",
    ] {
        assert_eq!(remote_origin(raw), None, "{raw}");
    }
}

#[test]
fn remote_poll_reads_running_models_only() {
    use collector::ollama::{RemoteError, remote_models};

    let payload =
        r#"{"models":[{"name":"test:7b","size":300,"size_vram":200,"context_length":4096}]}"#;
    let (port, seen, server) = serve(http("200 OK", "", payload), 1);
    let models = remote_models(&url(port)).unwrap();
    server.join().unwrap();
    let request = seen.recv().unwrap();
    assert!(request.request_line.starts_with("GET /api/ps "));
    assert!(request.body.is_empty());
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].size_vram_bytes, 200);
    assert_eq!(models[0].context_length, Some(4096));

    for (status, body, expected) in [
        ("403 Forbidden", "{}", RemoteError::Http(403)),
        ("200 OK", "{}", RemoteError::Response),
    ] {
        let (port, _seen, server) = serve(http(status, "", body), 1);
        assert_eq!(remote_models(&url(port)), Err(expected));
        server.join().unwrap();
    }
}

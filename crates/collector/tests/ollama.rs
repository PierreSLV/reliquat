// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;

use chrono::{DateTime, Utc};
use collector::OllamaStatus;
use collector::ollama::{fetch, parse_ps, parse_version};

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
fn empty_and_missing_models() {
    assert!(parse_ps(&fixture("ps_empty.json")).unwrap().is_empty());
    assert!(
        parse_ps(&fixture("ps_missing_models.json"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn full_gpu() {
    let models = parse_ps(&fixture("ps_full_gpu.json")).unwrap();
    assert_eq!(models.len(), 1);
    let m = &models[0];
    assert_eq!(m.name, "gemma4:latest");
    assert_eq!(m.size_bytes, 6_000_000_000);
    assert_eq!(m.size_vram_bytes, 6_000_000_000);
    assert_eq!(m.context_length, Some(4096));
    assert_eq!(m.parameter_size.as_deref(), Some("8.0B"));
    assert_eq!(m.quantization.as_deref(), Some("Q4_K_M"));
    assert_eq!(m.gpu_fraction(), Some(1.0));
    assert_eq!(m.expires_at, Some(utc("2026-01-15T09:35:00.123456Z")));
}

#[test]
fn partial_offload() {
    let models = parse_ps(&fixture("ps_partial_offload.json")).unwrap();
    assert_eq!(models[0].gpu_fraction(), Some(0.25));
    assert_eq!(models[0].expires_at, Some(utc("2026-01-15T09:35:00Z")));
}

#[test]
fn cpu_only_negative_offset() {
    let models = parse_ps(&fixture("ps_cpu_only.json")).unwrap();
    assert_eq!(models[0].gpu_fraction(), Some(0.0));
    assert_eq!(models[0].expires_at, Some(utc("2026-01-15T16:35:00.5Z")));
}

#[test]
fn keep_alive_forever_is_none() {
    let models = parse_ps(&fixture("ps_keep_alive_forever.json")).unwrap();
    assert_eq!(models[0].expires_at, None);
}

#[test]
fn two_models_keep_order() {
    let models = parse_ps(&fixture("ps_two_models.json")).unwrap();
    let names: Vec<_> = models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["gemma4:latest", "qwen4:0.5b"]);
}

#[test]
fn unknown_fields_are_ignored() {
    let models = parse_ps(&fixture("ps_unknown_fields.json")).unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].context_length, None);
    assert_eq!(models[0].parameter_size, None);
    assert_eq!(models[0].quantization, None);
}

#[test]
fn malformed_is_error() {
    assert!(parse_ps(&fixture("ps_malformed.json")).is_err());
}

#[test]
fn version_parsing() {
    assert_eq!(
        parse_version(r#"{"version":"0.5.1"}"#).as_deref(),
        Some("0.5.1")
    );
    assert_eq!(parse_version("{}"), None);
    assert_eq!(parse_version("not json"), None);
}

#[test]
fn fetch_closed_port_is_unreachable() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    assert_eq!(
        fetch(&format!("http://127.0.0.1:{port}")),
        OllamaStatus::Unreachable
    );
}

/// Serves two connections; `ps_status` is the HTTP status for `/api/ps`.
fn fake_server(ps_status: &str, ps_body: String) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let ps_status = ps_status.to_string();
    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            // Drain headers.
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let (status, body) = if request_line.contains("/api/ps") {
                (ps_status.as_str(), ps_body.as_str())
            } else {
                ("200 OK", r#"{"version":"0.5.1"}"#)
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    (port, handle)
}

#[test]
fn fetch_against_fake_server() {
    let (port, handle) = fake_server("200 OK", fixture("ps_full_gpu.json"));
    let status = fetch(&format!("http://127.0.0.1:{port}/"));
    handle.join().unwrap();
    match status {
        OllamaStatus::Running { version, models } => {
            assert_eq!(version.as_deref(), Some("0.5.1"));
            assert_eq!(models.len(), 1);
            assert_eq!(models[0].name, "gemma4:latest");
        }
        other => panic!("unexpected status: {other:?}"),
    }
}

#[test]
fn fetch_server_error_is_unreachable() {
    let (port, _handle) = fake_server("500 Internal Server Error", "oops".to_string());
    let status = fetch(&format!("http://127.0.0.1:{port}"));
    assert_eq!(status, OllamaStatus::Unreachable);
}

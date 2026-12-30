// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;

use collector::config::{load, parse};
use collector::{Config, ProviderId, ProvidersConfig};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/config")
        .join(name)
}

#[test]
fn defaults_enable_everything() {
    let config = Config::default();
    assert_eq!(config.providers, ProvidersConfig::default());
    for id in ProviderId::ALL {
        assert!(config.providers.is_enabled(id));
    }
    assert_eq!(parse("").unwrap(), config);
    assert_eq!(parse("[providers]\n").unwrap(), config);
}

#[test]
fn missing_file_is_default() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        load(&dir.path().join("nope.toml")).unwrap(),
        Config::default()
    );
}

#[test]
fn provider_can_be_disabled() {
    let config = load(&fixture("codex_off.toml")).unwrap();
    assert!(config.providers.is_enabled(ProviderId::Claude));
    assert!(!config.providers.is_enabled(ProviderId::Codex));
}

#[test]
fn unknown_keys_and_sections_are_ignored() {
    let config = load(&fixture("unknown_keys.toml")).unwrap();
    assert_eq!(config, Config::default());
}

#[test]
fn invalid_toml_is_an_error() {
    let err = load(&fixture("invalid.toml")).unwrap_err();
    assert!(matches!(err, collector::Error::Config(_)));
}

#[test]
fn wrong_type_is_an_error() {
    let err = load(&fixture("wrong_type.toml")).unwrap_err();
    assert!(matches!(err, collector::Error::Config(_)));
}

#[test]
fn legacy_provider_keys_still_control_collection() {
    let c = parse("[providers]\nclaude = false\ncodex = true\n[codex]\napp_server_usage = true")
        .unwrap();
    assert!(!c.providers.is_enabled(ProviderId::Claude));
    assert!(c.online(ProviderId::Codex));
}

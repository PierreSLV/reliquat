// SPDX-License-Identifier: GPL-3.0-or-later

//! User configuration: which providers are enabled.
//!
//! Only explicit user edits persist the source switches.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::model::Error;
use crate::provider::ProviderId;

/// Whole configuration file. Unknown keys and sections are ignored so that
/// files written for a newer version keep working.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub providers: ProvidersConfig,
    pub local: LocalConfig,
    pub codex: CodexConfig,
    pub ollama_remote: RemoteOllama,
    pub extra: ExtraConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ExtraConfig {
    pub copilot: bool,
    pub antigravity: bool,
    pub lm_studio: bool,
    pub openrouter: bool,
    pub antigravity_group: String,
    pub lm_studio_port: u16,
    pub hidden: [bool; 4],
}

impl Default for ExtraConfig {
    fn default() -> Self {
        Self {
            copilot: false,
            antigravity: false,
            lm_studio: false,
            openrouter: false,
            antigravity_group: String::new(),
            lm_studio_port: 1234,
            hidden: [false; 4],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct RemoteOllama {
    pub enabled: bool,
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LocalConfig {
    pub ollama: bool,
    pub gpu: bool,
    pub read_only: bool,
    pub all_gpus: bool,
    pub card: String,
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            ollama: true,
            gpu: true,
            read_only: false,
            all_gpus: false,
            card: String::new(),
        }
    }
}

impl Config {
    pub fn suspended() -> Self {
        Self {
            providers: ProvidersConfig {
                claude: false,
                codex: false,
            },
            local: LocalConfig {
                ollama: false,
                gpu: false,
                ..Default::default()
            },
            ..Default::default()
        }
    }
    pub fn online(&self, id: ProviderId) -> bool {
        self.providers.is_enabled(id)
            && match id {
                ProviderId::Claude => false,
                ProviderId::Codex => self.codex.app_server_usage,
            }
    }
    pub fn control(&self) -> bool {
        self.local.ollama && !self.local.read_only
    }
    pub fn profile(&mut self, online: bool, local: bool) {
        self.providers = ProvidersConfig {
            claude: online,
            codex: online,
        };
        self.local.ollama = local;
        self.local.gpu = local;
        if !online {
            self.extra.copilot = false;
            self.extra.antigravity = false;
            self.extra.openrouter = false;
        }
        if !local {
            self.extra.lm_studio = false;
        }
        if !local {
            self.ollama_remote.enabled = false;
        }
    }
    pub fn read_default() -> Result<Self, Error> {
        default_config_file().map_or_else(|| Ok(Self::default()), |p| load(&p))
    }
    /// Only edit the switches exposed by the UI. Reject concurrent configuration changes.
    pub fn save(&self, path: &Path, previous: &Self) -> std::io::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        use std::{fs, io};
        use toml_edit::{DocumentMut, value};
        // Serialize the entire read/compare/rename sequence across panels.
        // Lock a stable sibling because rename replaces the config inode.
        let dir = path
            .parent()
            .ok_or_else(|| io::Error::other("missing parent"))?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let guard = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path.with_added_extension("lock"))?;
        guard.try_lock().map_err(io::Error::from)?;
        let _guard = crate::poll_gate::Held(guard);
        if path.is_symlink() {
            return Err(io::Error::other("symlink"));
        }
        let old = match fs::read_to_string(path) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        if parse(&old).ok().as_ref() != Some(previous) {
            return Err(io::Error::other("configuration changed"));
        }
        let mut doc = old.parse::<DocumentMut>().map_err(io::Error::other)?;
        for (group, key, v) in [
            ("providers", "claude", self.providers.claude),
            ("providers", "codex", self.providers.codex),
            ("local", "gpu", self.local.gpu),
            ("local", "ollama", self.local.ollama),
            ("local", "read_only", self.local.read_only),
            ("local", "all_gpus", self.local.all_gpus),
        ] {
            doc[group][key] = value(v);
        }
        doc["local"]["card"] = value(&self.local.card);
        if self.codex != previous.codex {
            doc["codex"]["app_server_usage"] = value(self.codex.app_server_usage);
        }
        if self.ollama_remote != previous.ollama_remote {
            doc["ollama_remote"]["enabled"] = value(self.ollama_remote.enabled);
            doc["ollama_remote"]["name"] = value(&self.ollama_remote.name);
            doc["ollama_remote"]["url"] = value(&self.ollama_remote.url);
        }
        if self.extra != previous.extra {
            for id in crate::extra::Source::ALL {
                doc["extra"][id.key()] = value(id.enabled(&self.extra));
            }
            doc["extra"]["antigravity_group"] = value(&self.extra.antigravity_group);
            doc["extra"]["lm_studio_port"] = value(i64::from(self.extra.lm_studio_port));
            let hidden: toml_edit::Array = self.extra.hidden.into_iter().collect();
            doc["extra"]["hidden"] = value(hidden);
        }
        let text = doc.to_string();
        if parse(&text).ok().as_ref() != Some(self) {
            return Err(io::Error::other("invalid edit"));
        }
        crate::poll_gate::write_private(path, text.as_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct CodexConfig {
    /// Opt-in (default `false`): ask the local `codex app-server` for the
    /// subscription quotas. Codex authenticates itself; the applet never
    /// reads its credentials.
    pub app_server_usage: bool,
}

/// The `[providers]` section: one switch per provider, all on by default.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ProvidersConfig {
    pub claude: bool,
    pub codex: bool,
}

impl Default for ProvidersConfig {
    fn default() -> Self {
        Self {
            claude: true,
            codex: true,
        }
    }
}

impl ProvidersConfig {
    /// Whether the provider is turned on.
    pub fn is_enabled(&self, id: ProviderId) -> bool {
        match id {
            ProviderId::Claude => self.claude,
            ProviderId::Codex => self.codex,
        }
    }
}

/// `$XDG_CONFIG_HOME/reliquat/config.toml`, or the same under
/// `$HOME/.config`. `None` when neither variable is set.
pub fn default_config_file() -> Option<PathBuf> {
    let non_empty = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let config_dir = match non_empty("XDG_CONFIG_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(non_empty("HOME")?).join(".config"),
    };
    Some(config_dir.join("reliquat").join("config.toml"))
}

/// Parses the content of a configuration file.
pub fn parse(text: &str) -> Result<Config, Error> {
    toml::from_str(text).map_err(|e| {
        Error::Config(e.line_col().map_or_else(
            || "TOML".into(),
            |(l, c)| format!("TOML {}:{}", l + 1, c + 1),
        ))
    })
}

/// Reads a configuration file. A missing file is the default configuration.
pub fn load(file: &Path) -> Result<Config, Error> {
    match std::fs::read_to_string(file) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(Error::Config(format!("{}: {e}", file.display()))),
    }
}

pub fn save_private(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    crate::poll_gate::write_private(file, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrations_round_trip_and_follow_explicit_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let previous = Config::default();
        let mut next = previous.clone();
        next.extra.copilot = true;
        next.extra.antigravity = true;
        next.extra.lm_studio = true;
        next.extra.openrouter = true;
        next.extra.antigravity_group = "Gemini".into();
        next.extra.lm_studio_port = 4321;
        next.extra.hidden[1] = true;
        next.codex.app_server_usage = true;
        next.save(&path, &previous).unwrap();
        assert_eq!(next, load(&path).unwrap());
        next.profile(false, true);
        assert!(next.extra.lm_studio);
        assert!(!next.extra.copilot && !next.extra.antigravity && !next.extra.openrouter);
        next.profile(true, false);
        assert!(!next.extra.lm_studio);
        assert_eq!(next.extra.lm_studio_port, 4321);
    }

    #[test]
    fn remote_setup_persists_without_enabling_local_control() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let previous = Config::default();
        let mut next = previous.clone();
        next.local.ollama = false;
        next.ollama_remote = RemoteOllama {
            enabled: true,
            name: "Atelier".into(),
            url: "http://ollama.lan:11434".into(),
        };
        next.save(&path, &previous).unwrap();
        assert_eq!(next, load(&path).unwrap());
        assert!(!next.control());
        next.profile(true, false);
        assert!(!next.ollama_remote.enabled);
        assert_eq!(next.ollama_remote.url, "http://ollama.lan:11434");
    }

    #[test]
    fn legacy_oauth_setting_is_ignored() {
        let config = parse("[claude]\noauth_usage = true\n[other]\nx = 2").unwrap();
        assert!(config.providers.claude);
        assert!(!config.online(ProviderId::Claude));
    }

    #[test]
    fn app_server_usage_is_off_by_default_and_can_be_enabled() {
        assert!(!Config::default().codex.app_server_usage);
        assert!(!parse("[codex]\n").unwrap().codex.app_server_usage);
        assert!(
            parse("[codex]\napp_server_usage = true\n")
                .unwrap()
                .codex
                .app_server_usage
        );
        assert!(parse("[codex]\napp_server_usage = 1\n").is_err());
    }
}

#[cfg(test)]
mod profiles {
    use super::*;
    #[test]
    fn consent_requires_both_flags() {
        for online in [false, true] {
            for consent in [false, true] {
                let mut c = Config::default();
                c.profile(online, !online);
                c.codex.app_server_usage = consent;
                assert_eq!(c.online(ProviderId::Codex), online && consent);
                assert!(!c.online(ProviderId::Claude));
                assert_eq!(c.control(), !online);
                c.local.read_only = true;
                assert!(!c.control());
            }
        }
    }
    #[test]
    fn saving_preserves_other_options_and_rejects_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("reliquat/config.toml");
        let mut old = load(&p).unwrap();
        old.save(&p, &old).unwrap();
        std::fs::write(
            &p,
            "local = { read_only = false }\n[other]\nkey = 13\n[claude]\noauth_usage = true",
        )
        .unwrap();
        old = load(&p).unwrap();
        assert!(!old.local.read_only);
        let mut new = old.clone();
        new.profile(false, true);
        let other = std::fs::File::open(p.with_added_extension("lock")).unwrap();
        other.try_lock().unwrap();
        assert_eq!(
            new.save(&p, &old).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert_eq!(load(&p).unwrap(), old);
        drop(other);
        new.save(&p, &old).unwrap();
        assert_eq!(new, load(&p).unwrap());
        assert!(
            std::fs::read_to_string(&p)
                .unwrap()
                .contains("oauth_usage = true")
        );
        assert!(std::fs::read_to_string(&p).unwrap().contains("key = 13"));
        assert!(old.save(&p, &old).is_err());
        std::fs::write(&p, "[private").unwrap();
        assert!(new.save(&p, &new).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "[private");
    }
}

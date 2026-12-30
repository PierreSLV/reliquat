// SPDX-License-Identifier: GPL-3.0-or-later
//! Passive installation hints. This module inspects local paths only.
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use crate::host::Files;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryLocation {
    Path,
    UserDirectory,
    SystemDirectory,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Tool {
    pub binary: Option<BinaryLocation>,
    pub launcher: bool,
    pub appimage: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub claude: Tool,
    pub claude_projects: bool,
    pub claude_cache: bool,
    pub codex: Tool,
    pub codex_sessions: bool,
    pub ollama: Tool,
    pub ollama_unit: bool,
    pub copilot: Tool,
    pub copilot_editor: bool,
    pub antigravity: Tool,
    pub lm_studio: Tool,
    pub openrouter_key: bool,
}

struct Locations<'a> {
    files: &'a Files,
    home: Option<PathBuf>,
    path: Vec<PathBuf>,
    system_bins: Vec<PathBuf>,
    application_dirs: Vec<PathBuf>,
}

fn absolute_var(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

impl<'a> Locations<'a> {
    fn new(files: &'a Files) -> Self {
        let home = absolute_var("HOME");
        // In a Flatpak these variables point inside the sandbox.
        let native = !crate::host::sandboxed();
        let data = native
            .then(|| absolute_var("XDG_DATA_HOME"))
            .flatten()
            .or_else(|| home.as_ref().map(|p| p.join(".local/share")));
        let mut application_dirs = Vec::new();
        if let Some(data) = data {
            application_dirs.push(data.join("applications"));
            application_dirs.push(data.join("flatpak/exports/share/applications"));
        }
        let shared = env::var_os("XDG_DATA_DIRS")
            .filter(|v| native && !v.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        application_dirs.extend(
            env::split_paths(&shared)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("applications")),
        );
        application_dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
        let path = crate::host::path_var()
            .map(|p| {
                env::split_paths(&p)
                    .filter(|dir| dir.is_absolute())
                    .collect()
            })
            .unwrap_or_default();
        let system_bins = [
            "/usr/local/bin",
            "/usr/bin",
            "/snap/bin",
            "/home/linuxbrew/.linuxbrew/bin",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        Self {
            files,
            home,
            path,
            system_bins,
            application_dirs,
        }
    }

    fn binary(&self, name: &str) -> Option<(PathBuf, BinaryLocation)> {
        let candidates = self
            .path
            .iter()
            .map(|dir| (dir.join(name), BinaryLocation::Path));
        let user = [
            ".local/bin",
            "bin",
            ".local/share/pnpm",
            ".npm-global/bin",
            ".volta/bin",
            ".nvm/current/bin",
            ".linuxbrew/bin",
        ];
        let fallback = self.home.iter().flat_map(|home| {
            user.into_iter()
                .map(move |dir| (home.join(dir).join(name), BinaryLocation::UserDirectory))
        });
        let system = self
            .system_bins
            .iter()
            .map(|dir| (dir.join(name), BinaryLocation::SystemDirectory));
        candidates
            .chain(fallback)
            .chain(system)
            .find(|(path, _)| self.files.executable(path))
    }

    fn launcher(&self, ids: &[&str]) -> bool {
        self.application_dirs
            .iter()
            .any(|dir| ids.iter().any(|id| self.files.is_file(&dir.join(id))))
    }

    fn has_appimage(&self, prefix: &[&str]) -> bool {
        let Some(home) = &self.home else { return false };
        ["Applications", "Downloads"]
            .into_iter()
            .flat_map(|dir| self.files.children(&home.join(dir)))
            .any(|(name, package)| {
                let name = name.to_ascii_lowercase();
                !package
                    && name.ends_with(".appimage")
                    && prefix.iter().any(|p| name.starts_with(p))
            })
    }

    fn tool(&self, command: &str, ids: &[&str], appimages: &[&str]) -> Tool {
        Tool {
            binary: self.binary(command).map(|(_, location)| location),
            launcher: self.launcher(ids),
            appimage: !appimages.is_empty() && self.has_appimage(appimages),
        }
    }
}

fn copilot_extension(files: &Files, home: &Path) -> bool {
    [
        ".vscode/extensions",
        ".vscode-insiders/extensions",
        ".vscode-oss/extensions",
    ]
    .into_iter()
    .flat_map(|dir| files.children(&home.join(dir)))
    .any(|(name, package)| package && name.to_ascii_lowercase().starts_with("github.copilot-"))
}

/// The same resolver backs the scan and the CLI integrations.
pub(crate) fn find_binary(name: &str) -> Option<PathBuf> {
    Files::with(|files| Locations::new(files).binary(name).map(|(path, _)| path))
}

pub fn scan() -> Report {
    Files::with(scan_files)
}

fn scan_files(files: &Files) -> Report {
    let locations = Locations::new(files);
    let mut lm_studio = locations.tool(
        "lms",
        &[
            "lm-studio.desktop",
            "lmstudio.desktop",
            "LM_Studio.desktop",
            "com.lmstudio.LMStudio.desktop",
        ],
        &["lm-studio", "lmstudio", "lm studio", "lm_studio"],
    );
    if lm_studio.binary.is_none()
        && locations
            .home
            .as_ref()
            .is_some_and(|p| files.executable(&p.join(".lmstudio/bin/lms")))
    {
        lm_studio.binary = Some(BinaryLocation::UserDirectory);
    }
    let claude_cache = [
        crate::rate_limits::default_cache_file(),
        crate::rate_limits::default_api_file(),
    ]
    .into_iter()
    .flatten()
    .any(|p| p.is_file());
    Report {
        claude: locations.tool(
            "claude",
            &["com.anthropic.Claude.desktop", "claude.desktop"],
            &[],
        ),
        claude_projects: crate::claude_logs::default_projects_dir().is_some_and(|p| p.is_dir()),
        claude_cache,
        codex: locations.tool("codex", &["codex.desktop", "com.openai.Codex.desktop"], &[]),
        codex_sessions: crate::codex::default_home().is_some_and(|p| p.join("sessions").is_dir()),
        ollama: locations.tool(
            "ollama",
            &["ollama.desktop", "com.ollama.Ollama.desktop"],
            &[],
        ),
        ollama_unit: [
            "/etc/systemd/system",
            "/usr/lib/systemd/system",
            "/usr/local/lib/systemd/system",
        ]
        .iter()
        .any(|dir| files.is_file(&Path::new(dir).join("ollama.service")))
            || (!crate::host::sandboxed())
                .then(|| absolute_var("XDG_CONFIG_HOME"))
                .flatten()
                .or_else(|| locations.home.as_ref().map(|p| p.join(".config")))
                .is_some_and(|dir| files.is_file(&dir.join("systemd/user/ollama.service"))),
        copilot: locations.tool(
            "copilot",
            &["github-copilot.desktop", "com.github.Copilot.desktop"],
            &["github-copilot"],
        ),
        copilot_editor: locations
            .home
            .as_deref()
            .is_some_and(|home| copilot_extension(files, home)),
        antigravity: locations.tool(
            "agy",
            &["antigravity.desktop", "com.google.Antigravity.desktop"],
            &["antigravity"],
        ),
        lm_studio,
        openrouter_key: env::var_os("OPENROUTER_API_KEY").is_some_and(|v| !v.is_empty())
            || crate::config::default_config_file().is_some_and(|path| {
                fs::metadata(path.with_file_name("openrouter.key")).is_ok_and(|m| {
                    m.is_file()
                        && (1..=4096).contains(&m.len())
                        && m.permissions().mode() & 0o077 == 0
                })
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fallback_does_not_confuse_a_launcher_or_non_executable_with_the_cli() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("applications");
        let user_bin = home.path().join(".local/bin");
        let panel_path = home.path().join("system/bin");
        for dir in [&data, &user_bin, &panel_path] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(data.join("github-copilot.desktop"), "").unwrap();
        fs::write(panel_path.join("copilot"), "").unwrap();
        let search = Locations {
            files: &Files::Local,
            home: Some(home.path().to_path_buf()),
            application_dirs: vec![data],
            path: vec![panel_path],
            system_bins: vec![],
        };
        let app = search.tool("copilot", &["github-copilot.desktop"], &[]);
        assert!(app.launcher);
        assert!(app.binary.is_none());
        let extension = home.path().join(".vscode/extensions/github.copilot-1.0");
        fs::create_dir_all(&extension).unwrap();
        fs::write(extension.join("package.json"), "{}").unwrap();
        assert!(copilot_extension(&Files::Local, home.path()));
        assert!(search.binary("copilot").is_none());
        let target = user_bin.join("copilot");
        fs::write(&target, "").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            search.binary("copilot"),
            Some((target, BinaryLocation::UserDirectory))
        );
    }
}

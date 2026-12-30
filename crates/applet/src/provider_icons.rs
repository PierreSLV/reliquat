// SPDX-License-Identifier: GPL-3.0-or-later

//! Icons of the providers and integrations shown in the popup.
//!
//! Search order, for each section that can have an icon:
//! 1. the user's file `$XDG_DATA_HOME/reliquat/icons/<id>.svg`
//!    (default `~/.local/share/reliquat/icons/`), where `<id>` is
//!    `claude`, `codex`, `ollama`, `copilot`, `antigravity`, `lm_studio` or
//!    `openrouter`;
//! 2. the icon compiled into the binary from `assets/providers/` (see
//!    `NOTICE` at the root of the repository), if there is one;
//! 3. the neutral symbolic icon of the icon theme ([`NEUTRAL_ICON`]);
//! 4. if the theme does not have it, an empty slot of the same width, so
//!    that the titles stay aligned.
//!
//! A missing or unusable file never gives an error. Nothing is downloaded.

use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use collector::ProviderId;
use collector::extra::Source;

include!(concat!(env!("OUT_DIR"), "/embedded_icons.rs"));

/// A section of the popup that can have an icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconId {
    Claude,
    Codex,
    Ollama,
    Copilot,
    Antigravity,
    LmStudio,
    OpenRouter,
}

impl IconId {
    pub const ALL: [IconId; 7] = [
        IconId::Claude,
        IconId::Codex,
        IconId::Ollama,
        IconId::Copilot,
        IconId::Antigravity,
        IconId::LmStudio,
        IconId::OpenRouter,
    ];

    /// Name of the user's file, without extension.
    pub fn user_name(self) -> &'static str {
        match self {
            IconId::Claude => ProviderId::Claude.key(),
            IconId::Codex => ProviderId::Codex.key(),
            IconId::Ollama => "ollama",
            IconId::Copilot => Source::Copilot.key(),
            IconId::Antigravity => Source::Antigravity.key(),
            IconId::LmStudio => Source::LmStudio.key(),
            IconId::OpenRouter => Source::OpenRouter.key(),
        }
    }

    /// Name of the embedded file, without extension: the slug of the icon in
    /// Simple Icons, or our own for the files that come from their publisher.
    /// Codex uses the icon of its publisher.
    pub fn embedded_slug(self) -> &'static str {
        match self {
            IconId::Claude => "claude",
            IconId::Codex => "openai",
            IconId::Ollama => "ollama",
            IconId::Copilot => "githubcopilot",
            IconId::Antigravity => "antigravity",
            IconId::LmStudio => "lmstudio",
            IconId::OpenRouter => "openrouter",
        }
    }
}

impl From<ProviderId> for IconId {
    fn from(id: ProviderId) -> Self {
        match id {
            ProviderId::Claude => IconId::Claude,
            ProviderId::Codex => IconId::Codex,
        }
    }
}

impl From<Source> for IconId {
    fn from(source: Source) -> Self {
        match source {
            Source::Copilot => IconId::Copilot,
            Source::Antigravity => IconId::Antigravity,
            Source::LmStudio => IconId::LmStudio,
            Source::OpenRouter => IconId::OpenRouter,
        }
    }
}

/// Icon of a section: the user's file when it is usable, otherwise the
/// embedded one, otherwise none. `dir` is the user's directory, `embedded`
/// the compiled-in icons (always [`EMBEDDED`] outside the tests).
pub fn resolve(dir: Option<&Path>, id: IconId, embedded: &[(&str, &[u8])]) -> Option<ProviderIcon> {
    dir.and_then(|dir| load(dir, id)).or_else(|| {
        let slug = id.embedded_slug();
        let (_, bytes) = embedded.iter().find(|(name, _)| *name == slug)?;
        Some(ProviderIcon {
            bytes: bytes.to_vec(),
            // The embedded icons are single-color: always tinted with the
            // theme text color.
            symbolic: true,
        })
    })
}

/// Theme icon of a section that has neither a user's file nor an embedded
/// icon. Symbolic: it takes the theme text color.
pub const NEUTRAL_ICON: &str = "utilities-terminal-symbolic";

/// Where the icon of a section comes from. There is always one: the last
/// step is a theme icon name, and a name missing from the theme is drawn as
/// an empty slot of the same size by the view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IconSource {
    /// The user's file or the embedded icon.
    Svg(ProviderIcon),
    /// Name of a symbolic icon of the icon theme.
    Theme(&'static str),
}

/// Complete search order: user's file, embedded icon, neutral theme icon.
pub fn source(dir: Option<&Path>, id: IconId, embedded: &[(&str, &[u8])]) -> IconSource {
    resolve(dir, id, embedded).map_or(IconSource::Theme(NEUTRAL_ICON), IconSource::Svg)
}

/// Files larger than this are ignored: an icon is a few kilobytes.
pub const MAX_ICON_BYTES: u64 = 256 * 1024;

/// One icon read from the user's directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIcon {
    pub bytes: Vec<u8>,
    /// Single-color drawing: it is tinted with the theme text color.
    pub symbolic: bool,
}

/// Directory of the user's icons, from the current environment.
pub fn icons_dir() -> Option<PathBuf> {
    icons_dir_from(std::env::var_os("XDG_DATA_HOME"), std::env::var_os("HOME"))
}

/// `$XDG_DATA_HOME/reliquat/icons`, or
/// `$HOME/.local/share/reliquat/icons` when `XDG_DATA_HOME` is unset,
/// empty or relative (the XDG specification says to ignore a relative
/// path). `None` when neither gives an absolute directory.
pub fn icons_dir_from(xdg_data_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let absolute = |value: Option<OsString>| {
        value
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let data = absolute(xdg_data_home).or_else(|| Some(absolute(home)?.join(".local/share")))?;
    Some(data.join("reliquat").join("icons"))
}

/// File expected from the user: `<dir>/<id>.svg`.
pub fn icon_file(dir: &Path, id: IconId) -> PathBuf {
    dir.join(format!("{}.svg", id.user_name()))
}

/// Reads the icon of a provider. `None`, without any message, when the file
/// is missing, unreadable, too large or not an SVG.
pub fn load(dir: &Path, id: IconId) -> Option<ProviderIcon> {
    let file = fs::File::open(icon_file(dir, id)).ok()?;
    let mut bytes = Vec::new();
    // One byte more than the limit, to tell a file that is too large.
    file.take(MAX_ICON_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_ICON_BYTES {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    if !text.contains("<svg") {
        return None;
    }
    let symbolic = is_monochrome(text);
    Some(ProviderIcon { bytes, symbolic })
}

/// Whether an SVG draws with a single color, so that it can take the theme
/// color like a symbolic icon. A drawing with a gradient, a pattern, an
/// embedded image or two different colors is shown as it is.
///
/// This reads the `fill`, `stroke`, `color` and `stop-color` values found in
/// attributes and inline styles; it is a heuristic, not an SVG renderer.
pub fn is_monochrome(svg: &str) -> bool {
    let lower = svg.to_ascii_lowercase();
    if ["<lineargradient", "<radialgradient", "<pattern", "<image"]
        .iter()
        .any(|tag| lower.contains(tag))
    {
        return false;
    }
    let mut colors: Vec<String> = Vec::new();
    for property in ["fill", "stroke", "stop-color", "color"] {
        let mut rest = lower.as_str();
        while let Some(at) = rest.find(property) {
            let before = rest[..at].chars().next_back();
            let after = &rest[at + property.len()..];
            rest = after;
            // A whole property name: not `fill-opacity`, not `stop-color`
            // matched as `color`.
            if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-') {
                continue;
            }
            let value = after.trim_start();
            let Some(value) = value.strip_prefix('=').or_else(|| value.strip_prefix(':')) else {
                continue;
            };
            let value = value.trim_start().trim_start_matches(['"', '\'']);
            let end = value
                .find(['"', '\'', ';', '>', '}'])
                .unwrap_or(value.len());
            let value: String = value[..end].split_whitespace().collect();
            if matches!(
                value.as_str(),
                "" | "none" | "currentcolor" | "transparent" | "inherit"
            ) {
                continue;
            }
            if !colors.contains(&value) {
                colors.push(value);
            }
        }
    }
    colors.len() <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Generic test drawings: no brand logo anywhere in the repository.
    const ONE_COLOR: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="#000000"/><path d="M4 8h8" stroke="#000000" fill="none"/></svg>"##;
    const NO_COLOR: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="2" y="2" width="12" height="12"/></svg>"#;
    const CURRENT_COLOR: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16" fill="currentColor" fill-opacity="0.5"/></svg>"#;
    const TWO_COLORS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="8" fill="#ff0000"/><rect y="8" width="16" height="8" style="fill: #00ff00"/></svg>"##;
    const GRADIENT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><defs><linearGradient id="g"><stop offset="0" stop-color="#000"/></linearGradient></defs><rect width="16" height="16" fill="url(#g)"/></svg>"##;

    fn os(s: &str) -> Option<OsString> {
        Some(OsString::from(s))
    }

    #[test]
    fn directory_follows_xdg_data_home() {
        assert_eq!(
            icons_dir_from(os("/data"), os("/home/user")),
            Some(PathBuf::from("/data/reliquat/icons"))
        );
    }

    #[test]
    fn directory_falls_back_on_home() {
        let expected = Some(PathBuf::from("/home/user/.local/share/reliquat/icons"));
        assert_eq!(icons_dir_from(None, os("/home/user")), expected);
        // Empty or relative `XDG_DATA_HOME` is ignored.
        assert_eq!(icons_dir_from(os(""), os("/home/user")), expected);
        assert_eq!(
            icons_dir_from(os("relative/data"), os("/home/user")),
            expected
        );
    }

    #[test]
    fn no_directory_without_usable_variable() {
        assert_eq!(icons_dir_from(None, None), None);
        assert_eq!(icons_dir_from(os(""), os("")), None);
        assert_eq!(icons_dir_from(None, os("relative/home")), None);
    }

    #[test]
    fn file_is_named_after_the_provider_key() {
        let dir = Path::new("/data/reliquat/icons");
        assert_eq!(icon_file(dir, IconId::Claude), dir.join("claude.svg"));
        assert_eq!(icon_file(dir, IconId::Codex), dir.join("codex.svg"));
        assert_eq!(icon_file(dir, IconId::Ollama), dir.join("ollama.svg"));
        // The providers keep their configuration key as file name.
        assert_eq!(IconId::from(ProviderId::Claude), IconId::Claude);
        assert_eq!(IconId::from(ProviderId::Codex), IconId::Codex);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("reliquat-icons-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loads_the_icon_of_each_provider_separately() {
        let dir = temp_dir("load");
        fs::write(dir.join("claude.svg"), ONE_COLOR).unwrap();
        let icon = load(&dir, IconId::Claude).expect("icon");
        assert_eq!(icon.bytes, ONE_COLOR.as_bytes());
        assert!(icon.symbolic);
        // No file for the other provider: no icon, no error.
        assert_eq!(load(&dir, IconId::Codex), None);
        fs::write(dir.join("codex.svg"), TWO_COLORS).unwrap();
        assert!(!load(&dir, IconId::Codex).expect("icon").symbolic);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_or_unusable_file_gives_no_icon() {
        // Missing directory.
        let missing = std::env::temp_dir().join("reliquat-icons-does-not-exist");
        assert_eq!(load(&missing, IconId::Claude), None);

        let dir = temp_dir("fallback");
        // A directory where the file is expected: unreadable as a file.
        fs::create_dir_all(dir.join("claude.svg")).unwrap();
        assert_eq!(load(&dir, IconId::Claude), None);
        // Not UTF-8, then text that is not an SVG, then an empty file.
        fs::write(dir.join("codex.svg"), [0xff, 0xfe, 0x00, 0x3c]).unwrap();
        assert_eq!(load(&dir, IconId::Codex), None);
        fs::write(dir.join("codex.svg"), "not an icon").unwrap();
        assert_eq!(load(&dir, IconId::Codex), None);
        fs::write(dir.join("codex.svg"), "").unwrap();
        assert_eq!(load(&dir, IconId::Codex), None);
        // Too large.
        let mut big = String::from(NO_COLOR);
        big.push_str(&" ".repeat(MAX_ICON_BYTES as usize));
        fs::write(dir.join("codex.svg"), big).unwrap();
        assert_eq!(load(&dir, IconId::Codex), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Stand-in for a compiled-in icon: generic drawing, not a logo.
    const BUILT_IN: &[u8] =
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M0 0h16v16z\"/></svg>";

    #[test]
    fn user_file_comes_before_the_embedded_icon() {
        let dir = temp_dir("priority");
        fs::write(dir.join("claude.svg"), TWO_COLORS).unwrap();
        let embedded: &[(&str, &[u8])] = &[("claude", BUILT_IN), ("openai", BUILT_IN)];
        let icon = resolve(Some(&dir), IconId::Claude, embedded).expect("icon");
        assert_eq!(icon.bytes, TWO_COLORS.as_bytes());
        // The user's file keeps its own colors.
        assert!(!icon.symbolic);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn embedded_icon_is_the_fallback() {
        let embedded: &[(&str, &[u8])] = &[("claude", BUILT_IN), ("openai", BUILT_IN)];
        // No user directory at all, a missing one, then an unusable file.
        let none = resolve(None, IconId::Claude, embedded).expect("icon");
        assert_eq!(none.bytes, BUILT_IN);
        assert!(none.symbolic);
        let missing = std::env::temp_dir().join("reliquat-icons-does-not-exist");
        assert_eq!(
            resolve(Some(&missing), IconId::Claude, embedded),
            Some(none.clone())
        );
        let dir = temp_dir("fallback-embedded");
        fs::write(dir.join("claude.svg"), "not an icon").unwrap();
        assert_eq!(resolve(Some(&dir), IconId::Claude, embedded), Some(none));
        // Codex uses the embedded file of its publisher.
        assert!(resolve(Some(&dir), IconId::Codex, embedded).is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_icon_without_user_file_nor_embedded_one() {
        let dir = temp_dir("nothing");
        assert_eq!(resolve(Some(&dir), IconId::Claude, &[]), None);
        assert_eq!(resolve(None, IconId::Codex, &[]), None);
        // An embedded icon of one provider is not used for another.
        let only_claude: &[(&str, &[u8])] = &[("claude", BUILT_IN)];
        assert_eq!(resolve(Some(&dir), IconId::Codex, only_claude), None);
        assert!(resolve(Some(&dir), IconId::Claude, only_claude).is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ollama_follows_the_same_order() {
        let embedded: &[(&str, &[u8])] = &[("claude", BUILT_IN), ("ollama", BUILT_IN)];
        let dir = temp_dir("ollama");
        // 1. Nothing from the user: the embedded icon, tinted.
        let built_in = resolve(Some(&dir), IconId::Ollama, embedded).expect("icon");
        assert_eq!(built_in.bytes, BUILT_IN);
        assert!(built_in.symbolic);
        // 2. The user's `ollama.svg` comes first and keeps its colors.
        fs::write(dir.join("ollama.svg"), TWO_COLORS).unwrap();
        let own = resolve(Some(&dir), IconId::Ollama, embedded).expect("icon");
        assert_eq!(own.bytes, TWO_COLORS.as_bytes());
        assert!(!own.symbolic);
        // The file of another section is not taken for Ollama.
        fs::remove_file(dir.join("ollama.svg")).unwrap();
        fs::write(dir.join("claude.svg"), TWO_COLORS).unwrap();
        assert_eq!(
            resolve(Some(&dir), IconId::Ollama, embedded),
            Some(built_in)
        );
        // 3. An unusable file falls back on the embedded icon, and without
        // embedded icon there is none.
        fs::write(dir.join("ollama.svg"), "not an icon").unwrap();
        assert!(resolve(Some(&dir), IconId::Ollama, embedded).is_some());
        assert_eq!(
            resolve(Some(&dir), IconId::Ollama, &[("claude", BUILT_IN)]),
            None
        );
        assert_eq!(resolve(None, IconId::Ollama, &[]), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn complete_order_ends_on_the_neutral_theme_icon() {
        let embedded: &[(&str, &[u8])] = &[("claude", BUILT_IN)];
        let dir = temp_dir("order");
        fs::write(dir.join("claude.svg"), TWO_COLORS).unwrap();
        // 1. The user's file.
        let IconSource::Svg(own) = source(Some(&dir), IconId::Claude, embedded) else {
            panic!("user's file expected");
        };
        assert_eq!(own.bytes, TWO_COLORS.as_bytes());
        // 2. The embedded icon, when the user's file is missing or unusable.
        fs::write(dir.join("claude.svg"), "not an icon").unwrap();
        let IconSource::Svg(built_in) = source(Some(&dir), IconId::Claude, embedded) else {
            panic!("embedded icon expected");
        };
        assert_eq!(built_in.bytes, BUILT_IN);
        assert!(built_in.symbolic);
        // 3. Neither: the neutral icon of the theme (Codex today).
        let neutral = IconSource::Theme("utilities-terminal-symbolic");
        assert_eq!(source(Some(&dir), IconId::Codex, embedded), neutral);
        assert_eq!(source(None, IconId::Codex, embedded), neutral);
        // A user's file still comes before the neutral icon.
        fs::write(dir.join("codex.svg"), ONE_COLOR).unwrap();
        assert!(matches!(
            source(Some(&dir), IconId::Codex, embedded),
            IconSource::Svg(_)
        ));
        // 4. Every section always has a source, so a slot is always
        // reserved before its title, even without any file at all.
        for id in IconId::ALL {
            assert_eq!(source(None, id, &[]), neutral);
        }
        assert!(NEUTRAL_ICON.ends_with("-symbolic"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn embedded_files_match_the_assets_directory() {
        // The build embeds exactly the SVG files of `assets/providers/`,
        // and still succeeds when the directory is removed.
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/providers");
        let mut on_disk: Vec<String> = fs::read_dir(&assets)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|ext| ext == "svg"))
                    .filter_map(|p| Some(p.file_stem()?.to_str()?.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        on_disk.sort();
        let embedded: Vec<&str> = EMBEDDED.iter().map(|(slug, _)| *slug).collect();
        assert_eq!(embedded, on_disk);
        for (slug, bytes) in EMBEDDED {
            let text = std::str::from_utf8(bytes).expect("UTF-8");
            assert!(text.contains("<svg"), "{slug}");
            // Tinted with the theme color: it must be a single-color drawing.
            assert!(is_monochrome(text), "{slug}");
            assert!(bytes.len() as u64 <= MAX_ICON_BYTES, "{slug}");
        }
    }

    #[test]
    fn integrations_map_to_their_icon_and_user_file() {
        let expected = [
            (Source::Copilot, IconId::Copilot, "copilot"),
            (Source::Antigravity, IconId::Antigravity, "antigravity"),
            (Source::LmStudio, IconId::LmStudio, "lm_studio"),
            (Source::OpenRouter, IconId::OpenRouter, "openrouter"),
        ];
        assert_eq!(expected.map(|(source, ..)| source), Source::ALL);
        for (source, id, name) in expected {
            assert_eq!(IconId::from(source), id);
            assert_eq!(id.user_name(), name);
            assert!(IconId::ALL.contains(&id));
        }
    }

    #[test]
    fn every_icon_is_embedded_and_monochrome() {
        for id in IconId::ALL {
            let IconSource::Svg(icon) = source(None, id, EMBEDDED) else {
                panic!("embedded icon expected for {id:?}");
            };
            assert!(icon.symbolic, "{id:?}");
            let text = std::str::from_utf8(&icon.bytes).expect("UTF-8");
            assert!(is_monochrome(text), "{id:?}");
        }
    }

    #[test]
    fn single_color_drawings_are_symbolic() {
        assert!(is_monochrome(ONE_COLOR));
        assert!(is_monochrome(NO_COLOR));
        assert!(is_monochrome(CURRENT_COLOR));
        // Same color written with another case and spacing.
        assert!(is_monochrome(
            r##"<svg><path fill="#ABCDEF"/><path style="stroke : #abcdef"/></svg>"##
        ));
    }

    #[test]
    fn colored_drawings_are_shown_as_they_are() {
        assert!(!is_monochrome(TWO_COLORS));
        assert!(!is_monochrome(GRADIENT));
        assert!(!is_monochrome(
            r#"<svg><image href="data:image/png;base64,AAAA"/></svg>"#
        ));
        assert!(!is_monochrome(
            r##"<svg><path fill="#000" stroke="#fff"/></svg>"##
        ));
    }
}

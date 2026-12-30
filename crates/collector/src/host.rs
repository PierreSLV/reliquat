// SPDX-License-Identifier: GPL-3.0-or-later
//! Access to the host system, directly or from inside a Flatpak.
//!
//! In a native install every function here is a plain local call. In a
//! Flatpak, commands and lookups go through `flatpak-spawn --host`, since the
//! sandbox sees neither the user's programs nor most of the home folder.
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{OnceLock, mpsc},
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(5);
/// Upper bound for any host file or listing read through a command.
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;

/// True when running inside a Flatpak.
pub fn sandboxed() -> bool {
    static SANDBOXED: OnceLock<bool> = OnceLock::new();
    *SANDBOXED.get_or_init(|| Path::new("/.flatpak-info").is_file())
}

/// Command running `program` on the host, without the applet's API keys.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    wrap(program.as_ref(), sandboxed())
}

fn wrap(program: &OsStr, sandboxed: bool) -> Command {
    let mut cmd;
    if sandboxed {
        cmd = Command::new("/usr/bin/flatpak-spawn");
        // --watch-bus stops the host process when this one is stopped.
        cmd.args(["--host", "--watch-bus", "--directory=/", "env"])
            .args(["-u", "OPENROUTER_API_KEY", "-u", "LM_API_TOKEN"])
            .arg(program);
    } else {
        cmd = Command::new(program);
        cmd.env_remove("OPENROUTER_API_KEY")
            .env_remove("LM_API_TOKEN");
    }
    cmd
}

fn output(mut cmd: Command) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let read = stdout.take(MAX_OUTPUT + 1).read_to_end(&mut out);
        let _ = send.send(read.ok().map(|_| out));
    });
    let out = receive.recv_timeout(TIMEOUT).ok().flatten();
    if out.is_none() {
        let _ = child.kill();
    }
    let success = child.wait().is_ok_and(|status| status.success());
    out.filter(|out| success && out.len() as u64 <= MAX_OUTPUT)
}

/// Reads a system database, from the host when the runtime lacks it.
pub(crate) fn read_system(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().or_else(|| {
        if !sandboxed() {
            return None;
        }
        let mut cmd = command("cat");
        cmd.args(["--", path]);
        String::from_utf8(output(cmd)?).ok()
    })
}

/// Directory of the user's own cache, not the one private to a Flatpak.
pub(crate) fn cache_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    if !sandboxed() {
        return crate::rate_limits::cache_dir();
    }
    var("HOST_XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(var("HOME")?).join(".cache")))
}

/// Status line command to register in Claude Code. A Flatpak exposes its
/// files on the host, at a path which stays valid across updates.
pub fn statusline_command() -> String {
    const NAME: &str = "reliquat-statusline";
    sandboxed()
        .then(|| fs::read_to_string("/.flatpak-info").ok())
        .flatten()
        .and_then(|info| exported_file(&info, NAME))
        .unwrap_or_else(|| NAME.to_owned())
}

fn exported_file(info: &str, name: &str) -> Option<String> {
    let files = info.lines().find_map(|l| l.strip_prefix("app-path="))?;
    // <installation>/app/<id>/<arch>/<branch>/<commit>/files
    let app = Path::new(files).ancestors().nth(4)?;
    (app.parent()?.file_name()? == "app")
        .then(|| format!("{}/current/active/files/bin/{name}", app.display()))
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Entry {
    file: bool,
    executable: bool,
    /// Names of the directory entries: regular files, or folders holding a
    /// `package.json`.
    children: Vec<(String, bool)>,
}

/// Read-only view of some host paths. In a Flatpak, a first pass over the
/// caller records every path it asks for, a single host command then answers
/// them all, and a second pass reads the answers.
pub(crate) enum Files {
    Local,
    Record(RefCell<BTreeSet<(PathBuf, bool)>>),
    Known(BTreeMap<PathBuf, Entry>),
}

/// Fixed script: paths only ever arrive as arguments, never as code.
const PROBE: &str = r#"for p do
case $p in
f:*) p=${p#f:}; [ -f "$p" ] && { [ -x "$p" ] && echo "x$p" || echo "f$p"; } ;;
d:*) p=${p#d:}; [ -d "$p" ] && { echo "d$p"; for e in "$p"/*; do
if [ -f "$e" ]; then echo "e${e##*/}"; elif [ -f "$e/package.json" ]; then echo "p${e##*/}"; fi; done; } ;;
esac
done
exit 0"#;

impl Files {
    /// Runs `lookup` against the host files.
    pub(crate) fn with<T>(lookup: impl Fn(&Files) -> T) -> T {
        if !sandboxed() {
            return lookup(&Files::Local);
        }
        Self::through(lookup, command("sh"))
    }

    fn through<T>(lookup: impl Fn(&Files) -> T, mut shell: Command) -> T {
        let record = Files::Record(RefCell::default());
        lookup(&record);
        let Files::Record(asked) = record else {
            unreachable!()
        };
        shell.args(["-c", PROBE, "sh"]);
        for (path, dir) in asked.into_inner() {
            let mut arg = std::ffi::OsString::from(if dir { "d:" } else { "f:" });
            arg.push(path);
            shell.arg(arg);
        }
        lookup(&Files::Known(parse(&output(shell).unwrap_or_default())))
    }

    pub(crate) fn is_file(&self, path: &Path) -> bool {
        match self {
            Files::Local => path.is_file(),
            Files::Record(asked) => {
                asked.borrow_mut().insert((path.to_owned(), false));
                false
            }
            Files::Known(known) => known.get(path).is_some_and(|e| e.file),
        }
    }

    pub(crate) fn executable(&self, path: &Path) -> bool {
        match self {
            Files::Local => {
                fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            }
            Files::Record(_) => self.is_file(path),
            Files::Known(known) => known.get(path).is_some_and(|e| e.executable),
        }
    }

    /// Regular files (`false`) and folders with a `package.json` (`true`).
    pub(crate) fn children(&self, path: &Path) -> Vec<(String, bool)> {
        match self {
            Files::Local => fs::read_dir(path)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| {
                    let path = entry.path();
                    let package = path.join("package.json").is_file();
                    (package || path.is_file())
                        .then(|| (entry.file_name().to_string_lossy().into_owned(), package))
                })
                .collect(),
            Files::Record(asked) => {
                asked.borrow_mut().insert((path.to_owned(), true));
                Vec::new()
            }
            Files::Known(known) => known
                .get(path)
                .map(|e| e.children.clone())
                .unwrap_or_default(),
        }
    }
}

fn parse(out: &[u8]) -> BTreeMap<PathBuf, Entry> {
    let mut known = BTreeMap::new();
    let mut dir = None;
    for line in out.split(|b| *b == b'\n') {
        let Some((kind, value)) = line.split_first() else {
            continue;
        };
        let path = || PathBuf::from(OsStr::from_bytes(value));
        match kind {
            b'x' | b'f' => {
                let entry = Entry {
                    file: true,
                    executable: *kind == b'x',
                    ..Default::default()
                };
                known.insert(path(), entry);
            }
            b'd' => {
                known.insert(path(), Entry::default());
                dir = Some(path());
            }
            b'e' | b'p' => {
                if let Some(entry) = dir.as_ref().and_then(|d| known.get_mut(d)) {
                    let name = String::from_utf8_lossy(value).into_owned();
                    entry.children.push((name, *kind == b'p'));
                }
            }
            _ => {}
        }
    }
    known
}

/// Host value of `PATH`, which differs from the one set in a Flatpak.
pub(crate) fn path_var() -> Option<std::ffi::OsString> {
    static HOST: OnceLock<std::ffi::OsString> = OnceLock::new();
    if !sandboxed() {
        return std::env::var_os("PATH");
    }
    if let Some(path) = HOST.get() {
        return Some(path.clone());
    }
    let mut cmd = command("printenv");
    cmd.arg("PATH");
    let out = output(cmd)?;
    let path = OsStr::from_bytes(out.trim_ascii_end()).to_owned();
    Some(HOST.get_or_init(|| path).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sandboxed_command_runs_on_the_host_without_api_keys() {
        let cmd = wrap("/home/me/.local/bin/codex".as_ref(), true);
        assert_eq!(cmd.get_program(), "/usr/bin/flatpak-spawn");
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            args.join(" "),
            "--host --watch-bus --directory=/ env -u OPENROUTER_API_KEY -u LM_API_TOKEN \
             /home/me/.local/bin/codex"
        );
        let cmd = wrap("codex".as_ref(), false);
        assert_eq!(cmd.get_program(), "codex");
        assert_eq!(cmd.get_args().count(), 0);
        assert_eq!(cmd.get_envs().filter(|(_, v)| v.is_none()).count(), 2);
    }

    #[test]
    fn the_host_probe_answers_like_local_files() {
        let root = tempfile::tempdir().unwrap();
        // A hostile name must stay data.
        let odd = root.path().join("a $(touch pwned) 'b\"");
        fs::create_dir_all(odd.join("ext-1")).unwrap();
        fs::create_dir_all(odd.join("empty")).unwrap();
        fs::write(odd.join("ext-1/package.json"), "{}").unwrap();
        fs::write(odd.join("App.AppImage"), "").unwrap();
        let tool = odd.join("tool");
        fs::write(&tool, "").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();

        let lookup = |files: &Files| {
            let mut children = files.children(&odd);
            children.sort();
            (
                files.executable(&tool),
                files.executable(&odd.join("App.AppImage")),
                files.is_file(&odd.join("App.AppImage")),
                files.is_file(&odd.join("missing")),
                files.is_file(&odd),
                children,
            )
        };
        let mut shell = Command::new("sh");
        shell.current_dir(root.path());
        let probed = Files::through(lookup, shell);
        assert_eq!(probed, lookup(&Files::Local));
        assert_eq!((probed.0, probed.1, probed.2), (true, false, true));
        assert_eq!(probed.5.len(), 3);
        assert!(!root.path().join("pwned").exists());
    }

    #[test]
    fn a_failing_host_command_finds_nothing() {
        let found = Files::through(
            |f| f.executable("/bin/sh".as_ref()),
            Command::new("/nonexistent"),
        );
        assert!(!found);
    }

    #[test]
    fn the_status_line_path_survives_updates() {
        let info = "[Instance]\ninstance-id=1\napp-path=/home/me/.local/share/flatpak/app/\
                    io.github.PierreSLV.Reliquat/x86_64/master/0123abc/files\n";
        assert_eq!(
            exported_file(info, "tool").unwrap(),
            "/home/me/.local/share/flatpak/app/io.github.PierreSLV.Reliquat/current/active/files/bin/tool"
        );
        assert_eq!(exported_file("app-path=/files\n", "tool"), None);
        assert_eq!(exported_file("", "tool"), None);
    }
}

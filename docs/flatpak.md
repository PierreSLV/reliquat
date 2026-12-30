# Flatpak

The manifest is `flatpak/io.github.PierreSLV.Reliquat.json`. Applets are
distributed through [pop-os/cosmic-flatpak](https://github.com/pop-os/cosmic-flatpak),
not Flathub.

## Build and try

`just flatpak` needs `flatpak` and `flatpak-builder`. The build has no network
access: every dependency is pinned in `flatpak/cargo-sources.json`.
`just flatpak-run` opens the result in a window, next to an applet installed
with `just install`. The Flatpak keeps its own settings and history under
`~/.var/app/io.github.PierreSLV.Reliquat`.

## Permissions

| Permission | Use |
| --- | --- |
| `--socket=wayland`, `--share=ipc` | Display |
| `xdg-config/cosmic:rw`, `CosmicSettingsDaemon` | Theme and applet settings |
| `--share=network` | Ollama and LM Studio on this PC, remote Ollama and OpenRouter when turned on |
| `~/.claude/projects:ro` | Claude Code logs, for token counts |
| `~/.codex/sessions:ro` | Codex logs, for quotas and token counts |
| `xdg-cache/reliquat:create` | Claude quotas saved by the status line script |
| `xdg-download/Reliquat:create` | Exports |
| `org.freedesktop.Flatpak` | Commands on the host, see below |

The parent folders `~/.claude` and `~/.codex` hold credentials and stay out of
reach. `CLAUDE_CONFIG_DIR` and `CODEX_HOME` are not supported in the Flatpak.
Neither is the optional `claude-usage-api.json` file.

`org.freedesktop.Flatpak` lets the applet run commands outside the sandbox, so
the sandbox is not a security boundary for it. It runs only `codex app-server`,
the Copilot and Antigravity commands when they are turned on, `notify-send`,
`xdg-user-dir`, `printenv PATH`, `cat` on the PCI and AMD name databases, and
one fixed `sh` script which tests whether known programs exist.

## Status line

The script is reachable on the host through the `current/active` link of the
installation. Diagnostics shows the full command. It needs `jq` on the host.

## After a change to Cargo.lock

If only crates.io packages changed, `python3 scripts/flatpak-sources.py --complete`
is enough. If a git dependency changed, run [flatpak-cargo-generator](https://github.com/flatpak/flatpak-builder-tools/tree/master/cargo),
then complete and check its output:

```
flatpak-cargo-generator.py Cargo.lock -o flatpak/cargo-sources.json
python3 scripts/flatpak-sources.py --complete
```

The second command adds the libcosmic entry the generator leaves out: the lock
file refers to that repository by revision and by default branch.

## Publication

Copy the manifest and `cargo-sources.json` to `app/io.github.PierreSLV.Reliquat/`
in a fork of cosmic-flatpak, and replace the `dir` source with the `git`
repository, tag and commit of the release. The pull request description must be
written by a person: the repository accepts generated code and manifests, not
generated descriptions.

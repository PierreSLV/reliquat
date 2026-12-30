# Contributing

Thank you for considering a contribution. Read [ARCHITECTURE.md](ARCHITECTURE.md) first: it explains the three crates and where each source is read.

## Build and test

```sh
cargo build                     # collector and aictl only
cargo test                      # same, fast
cargo build --workspace         # adds the applet (libcosmic, several minutes the first time)
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
cargo run -p aictl -- --json
```

`just check` runs the format check, clippy, the tests and the tests of the status line script. See [the guide](docs/guide.md) for the system packages the applet needs and for `just build`, `just run` and `just install`. Running the applet needs a COSMIC session.

## Rules

- Local first. A network call other than loopback needs an explicit switch, off by default. No update check, no telemetry. Commands for the host go through `collector::host`.
- `~/.claude` and `~/.codex` are read-only. Never write there, and never modify `~/.claude/settings.json`.
- Incremental parsing. Keep an offset per file and read only what is new. Do not reread whole files at each tick.
- No real data in the repository: no real log, no secret, no user name, no personal path, no host name. Fixtures are anonymised or synthetic and say so. A file imitating documentation that was not observed on a real machine is named `synthetic_from_docs_unobserved_*`. Never present a synthetic case as verified.
- Never show a missing figure as 0. An absent value is absent.
- Do not promise a tokens-per-second figure for Ollama: it does not expose one outside the response of a request.
- libcosmic: check every API you use in the revision pinned in `crates/applet/Cargo.toml`. Do not write it from memory.
- `Cargo.lock` is versioned and must not be regenerated or deleted: it pins the git dependencies of libcosmic. To move to a newer libcosmic, start from the `Cargo.lock` of the matching cosmic-applets tag.
- Every source file starts with an SPDX header (`SPDX-License-Identifier: GPL-3.0-or-later`).
- i18n: the applet strings are in `crates/applet/i18n/en/` and `crates/applet/i18n/fr/`. A key added to one must be added to the other.
- Keep a change within its scope: no refactoring unrelated to the change.

## Before you propose a change

Run `just check`. Before a publication, also run `just publish-check`, which adds `cargo audit`, `cargo deny` and `gitleaks` (install them first).

State in the description what you checked on a real system and what you did not.

## License

By contributing, you agree that your contribution is licensed under GPL-3.0-or-later, like the rest of the project.

## Security

To report a vulnerability, see [SECURITY.md](SECURITY.md). Do not describe it in a public issue.

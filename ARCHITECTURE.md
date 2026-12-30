# Architecture

## Crates

The project is a Cargo workspace with three crates.

| Crate | Role |
|---|---|
| `crates/collector` | Library. Reads every source and returns one `Snapshot`. No dependency on COSMIC, iced or an async runtime. Tested on fixtures. |
| `crates/aictl` | Command-line tool (`aictl`, `aictl --json`). Runs the collector on any desktop. Arguments are parsed by hand. |
| `crates/applet` | The libcosmic applet: panel button and popup. Modules: `app`, `summary` (pure display rules), `fmt`, `hold` (unload gesture), `ollama_control`, `arrangement` (home order), `provider_icons`, `config`, `alerts`, `history`, `i18n`. |

The collector has no desktop dependency so that it can be developed, tested and used (through `aictl`) without a COSMIC session, and so that the code that decides what is true stays separate from the code that draws it. The display rules that need no widget live in `crates/applet/src/summary.rs` and are unit tested.

`Cargo.toml` lists `default-members = ["crates/collector", "crates/aictl"]`. The applet pulls in libcosmic, which is slow to build and needs system libraries, so a plain `cargo build` or `cargo test` leaves it out. `--workspace` or `-p reliquat` includes it. libcosmic is pinned by `rev` in `crates/applet/Cargo.toml`, and the versioned `Cargo.lock` pins its git dependencies.

## Principles

- Local first. Claude Code quotas come from its status line cache or an optional local file. Ollama commands use loopback. With explicit opt-ins, remote Ollama reads the configured HTTP(S) origin, LM Studio reads its loopback endpoint, and OpenRouter reads the key budget endpoint. The Codex, Copilot and Antigravity CLIs handle their own remote authentication.
- Privacy. Log parsing extracts usage metadata. The applet sends no prompts or telemetry. History is opt-in. Model name storage is a separate choice. Turning that off hides previously stored names and excludes them from exports. Confirmed name removal preserves aggregate data.
- Tolerance. A missing field is never shown as 0: an absent window is absent from the output. Unknown fields and unknown line types are ignored. A source that fails (Ollama stopped, no GPU, no Codex) is a normal state in the types, not an error that breaks the snapshot.
- Incremental reading. Log readers keep one offset per file and read only the new complete lines at each tick. They never reread a whole file. Codex quotas are read backwards in bounded blocks.
- The five-second cycle dispatches blocking work outside the UI. The applet uses `snapshot_without_ollama()` plus a separate Ollama task. Each remote provider has a shared polling lock and retry schedule across panel processes. The applet computes a rolling five-hour comparison. The CLI keeps the session window when available.

## Formats read

"Observed" means checked against real data on the development machine. "Documented" means implemented from public documentation and tested on synthetic fixtures only.

| Source | Location | Fields used | Module | Status |
|---|---|---|---|---|
| Ollama running models | `GET /api/ps` | `name` or `model`, `size`, `size_vram`, `context_length`, `expires_at`, `details.parameter_size`, `details.quantization_level` | `ollama` (`parse_ps`, `fetch`) | Observed (Ollama 0.34.4) |
| Ollama version | `GET /api/version` | `version` | `ollama` (`parse_version`, called by `fetch`) | Observed |
| Ollama installed models | `GET /api/tags` | `name`, `size`, `modified_at`, `details` | `ollama` (`parse_tags`, `list_installed`) | Observed |
| Ollama metadata | POST `/api/show` | Numeric architecture fields, capabilities and remote flags | `ollama::architecture` | Observed locally |
| Ollama preload and unload | POST `/api/generate` or `/api/embed` | Optional num_ctx and keep_alive, empty input for embeddings | `ollama` | Mock server tests |
| GPU sensors | `card*/device/hwmon/*` | Edge temperature, average or current power | `gpu::sensors` | AMD sysfs and fixtures |
| GPU memory | `/sys/class/drm/card*/device/mem_info_vram_{used,total}`, `gpu_busy_percent`, `uevent` (`DRIVER`, `PCI_ID`) | the values listed | `gpu` (`read_gpus`) | Observed (`amdgpu`) |
| Claude Code logs | `~/.claude/projects/**/*.jsonl`, or `$CLAUDE_CONFIG_DIR/projects` | on `assistant` lines: `message.usage` (four top-level counters), `message.model`, `message.id`, `requestId`, `timestamp` | `claude_logs` (`parse`, `tracker`, `windows`) | Observed |
| Claude quota cache | `~/.cache/reliquat/rate_limits.json`, written by `scripts/reliquat-statusline` from the status line JSON (`rate_limits.five_hour`, `rate_limits.seven_day`) | `used_percentage`, `resets_at`, `captured_at` | `rate_limits` (`ClaudeProvider`) | Observed with a subscription account; absence of `rate_limits` is documented only |
| Codex quotas | `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl` (default `~/.codex`), `rate_limits` of `token_count` events | `primary` and `secondary` (`used_percent`, `window_minutes`, `resets_at`), `plan_type` | `codex` (`CodexProvider`) | Observed on a free account (one monthly window); paid plans and API key documented only |
| Codex tokens | same files: `token_count` events (`payload.info.last_token_usage`) and `turn_context` (`payload.model`) | `input_tokens`, `cached_input_tokens`, `cache_write_input_tokens`, `output_tokens`, `timestamp` | `codex_tokens` (`CodexTokenTracker`) | Observed on a thin sample (two files, three turns); meaning of the counters deduced |
| Configuration | `$XDG_CONFIG_HOME/reliquat/config.toml` | `[providers]` `claude`, `codex` | `config` | Tested on fixtures |
| User icons | `$XDG_DATA_HOME/reliquat/icons/{claude,codex,ollama,copilot,antigravity,lm_studio,openrouter}.svg` | the SVG bytes | `crates/applet/src/provider_icons.rs` | Tested on generic drawings |

Display preferences and notification rules live in display.json and windows.json next to config.toml. The applet takes a separate advisory lock per file when committing changes. The TOML editor rechecks the previous configuration while locked and rejects stale updates. display.json also holds the home layout: `order` is a list of source names (an unknown name is skipped, a missing one appended) and `folded` marks the sources reduced to one line. A pinned integration is stored in `integration`, apart from `pin`, whose closed list of names 0.9.1 still reads. An unknown pinned source reads as automatic. Layout changes do not pause alerts. The expansion state of the History "By model" section uses cosmic-config.

The optional SQLite history lives in `$XDG_DATA_HOME/reliquat/history/usage.sqlite3`. Both panels serialize writes in immediate transactions. History persists minute counters, quota observations and optional model details. Confirmed exports write CSV or JSON to the downloads directory. A named export rechecks the stored recording period in a read transaction.

## Optional integrations

`collector::extra` models account quotas, LM Studio inventory and USD amounts
separately. Copilot and Antigravity use their installed CLIs. OpenRouter reads
key metadata over HTTPS. LM Studio reads its native model inventory on loopback.
Cloud panels share the polling lock and a normalized on-disk snapshot. The
raw CLI output and token values are discarded. The AppModel renders these
observations on the home page and on one detail page per integration. LM Studio
is part of the Local AI group.

## Data flow

- CLI calls `Collector::snapshot()` and formats the result as text or JSON.
- Panel processes combine the collector, local Ollama status and optional provider caches. The same snapshot feeds the live UI and notification rules.
- With history enabled, the applet batches samples each minute. This existing cycle supplies the in-memory forecasts to every panel. The UI can carry a forecast forward to a more recent reading for three minutes, within the same quota period and while consumption has increased or stayed the same below 100%. The home caption and predictive notifications require 24 elapsed hours for a weekly limit, 72 for a monthly limit, or at least 50% consumed. The History view computes its existing pace estimate separately. Predictive notifications still require the exact capture and consumption. Only the scheduled refresh and the notification leader can deliver alert events. The history view supplies the selected data to the export task.
- The applet presents subscription quotas as Claude and ChatGPT. Collector provider IDs, configuration, stored history and the aictl JSON contract retain their existing field names.
- The home view renders subscriptions, integrations and the Local AI group in the stored order. `app/arrange.rs` is the Edit home page and `app/drag_list.rs` its widget, a vertical list dragged by a handle. Official usage links, on the subscription detail pages, dispatch a browser action only when selected. The History view displays a rolling token list directly from local logs, independently of SQLite recording. The four settings tabs each own a view-only Advanced section.

Each module separates the I/O from the parsing: a pure function takes text and returns types (for example `ollama::parse_ps`, `rate_limits::parse`, `config::parse`), and a thin function reads the file or the socket. `Collector::snapshot()` polls the providers first, so that the real Claude session end is known before the logs are summed over it, then reads Claude logs, Codex tokens, Ollama and the GPUs. The public types are in `crates/collector/src/model.rs` and `crates/collector/src/provider.rs`.

## Tests

- Fixtures are in `crates/collector/tests/fixtures/`. Each one is synthetic or anonymised: values were invented, and no user name, personal path or real log line is kept. `crates/collector/tests/fixtures/README.md` describes them.
- A synthetic file that imitates a structure taken from public documentation, never seen on a real machine, is named `synthetic_from_docs_unobserved_*` and says so in a `_comment` key or first line. A green test on such a file proves that the code handles the assumed structure, not that the real one matches.
- A synthetic file built from a small real sample is named `synthetic_from_thin_real_sample_*`. The structure comes from real data, the values are invented, and the cases it covers (model switch, duplicates) were not observed.
- The status line script has its own sandbox tests, `scripts/test-statusline.sh`, run by `just check`.
- Applet tests cover the pure modules (`summary`, `fmt`, `hold`, `ollama_control`, `arrangement`, `provider_icons`, `config`). Run `just visual` for the headless COSMIC gallery and interaction checks. Absolute popup placement depends on the compositor and needs a desktop check.

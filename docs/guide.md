# Reliquat guide

Detailed reference. Start with the [README](../README.md).

## Home and panel

The home page is one list of sources, in the order you choose. Claude, ChatGPT, GitHub Copilot, Antigravity and OpenRouter can each be reduced to one line with the chevron on the right. Claude and ChatGPT start open and the integrations start folded. Select a source name to open its details.

- **Claude** shows the five-hour session and the weekly limit supplied by the [Claude Code status line](#claude-code-status-line-setup) or the [optional local quota file](#optional-quota-file-from-another-script). Its details show local Claude Code activity when available.
- **ChatGPT** shows the limits reported for the subscription, including a monthly limit when that is all the account reports. The applet reads quota fields from Codex logs and can optionally use the local [Codex CLI](#codex-quotas-from-the-app-server).
- Each reported limit has a percentage, a full-width gauge and a reset time. Warning and critical readings also have distinct symbols beside the percentage. Readings older than 30 minutes are labelled “Needs a refresh”. An expired or unknown quota displays a dash. The details of a subscription give the reading time of each limit and the official usage link. The browser opens when you select the link.
- With History recording, a high-risk estimate for a weekly or monthly limit can replace the normal reset caption. It appears after 24 hours of a weekly period or 72 hours of a monthly period, or earlier when consumption reaches 50%. The caption gives a range alongside the time to reset. Ranges whose upper bound exceeds 24 hours use whole days. This guidance is independent of notification settings.
- **Local AI** groups GPU memory, Ollama, remote Ollama and LM Studio, one block per client. It expands when a model is loaded, LM Studio included, or the selected card reaches 90% VRAM. When collapsed, each client keeps its own line with its state. A manual collapse lasts until you close the popup. Expand it for cards, sensors, model details and controls. Ollama reports model allocations separately from the GPU counters. LM Studio is read only: loaded instances with their context, then the other available models in a list you can unfold.
- An open Copilot or Antigravity entry shows the limits of one model group, and OpenRouter shows its key budget. Folded, Copilot and Antigravity summarize the most consumed current limit.

**History** shows tokens by model for the last five hours from local Claude Code and Codex logs, including when SQLite recording is off. Codex input excludes cached input. Coverage depends on the local logs. The estimates for historical quotas and the rolling token list use different sources.

The popup uses a single 360 × 660 logical surface with a compact background that follows the content. Escape cancels a pending confirmation, goes back or closes the home popup. The applet reuses successful Ollama inventory requests for 60 seconds when the list is collapsed and 15 seconds when expanded.

In Automatic mode, the panel shows the logo of the source with the highest consumption, its gauges and the current figure. The tooltip gives its name. In Preferences, **Panel** selects the session, the week or both (the default), and **Content** keeps everything, hides the text or leaves only the bars. A source without a gauge keeps its logo and figure. A source without the chosen limit shows the one it has. You can instead pin one source on the Edit home page: Claude, ChatGPT, GPU, local Ollama, GitHub Copilot, Antigravity, LM Studio or OpenRouter. A pinned source that is turned off, or a pinned subscription or integration without a usable reading, falls back to the automatic choice. The horizontal panel can also show the associated weekly bar for a focused session. The vertical panel shows one bar with a short period label for known windows. Hover to see the quota and reset. The panel can also show live quota readings from Copilot and Antigravity or the budget or local inventory status from OpenRouter and LM Studio. The local fallback uses free VRAM or the loaded model count.

## Edit home

The pencil in the popup header opens **Edit home**, which lists the sources that are turned on.

- Drag the two lines on the left of a row to move it. With the keyboard, activate that handle, move the row with the up and down arrows, then press Escape. Local AI moves as one group.
- The eye hides a source from the home page. Readings and alerts continue.
- The pin chooses the source shown in the panel. **Panel: most used source** restores the automatic choice.

The order, the folded sources and the panel source are saved in `display.json`.

## Settings

The gear opens **Preferences**: one switch per source, in the order of the home
page, then the display options and a link to Edit home. The name of an active
source opens its details.
**Alerts** holds subscription and local notification preferences.
**Diagnostics** lists the same sources with their state. Expand one for its
readings and dates. The refresh button is in the title bar.
The tabs stay visible during scrolling. Each tab groups its less common
options under **Advanced**. This includes local and remote Ollama settings,
panel presentation, alert periods and rules, and local detection.

## Source switches and alerts

Each source has its own switch. Optional remote access requires explicit consent. Disabling every source pauses monitoring. A malformed file suspends collection and blocks edits until repaired. Source status reports capture origins, file modification times for Claude, and optional poll results for this run. Retry respects the provider delay. Data over 30 minutes old stays available in Diagnostics and leaves the panel.

Select a preferred source, remaining or used quota, countdown or local time, compact mode and a combined horizontal display. The initial alert thresholds are 75 and 90 percent consumed. Notifications default to off. Choose providers, periods and individual limits. A renewal requires a new capture after the previous deadline. It only announces a new period. A change of known plan resets the alert baseline. A threshold crossed during suspension is sent after resume while the reading is still fresh and the window is active. A switch between accounts on the same plan may be undetectable because account identifiers are discarded.

Local alerts cover sustained VRAM usage (30 seconds at or above 90 percent, rearmed after 60 seconds below 85 percent) and loss of a previously available Ollama server for two minutes. No automatic unloading occurs. Pause for an hour and adjust by 15 minutes. A single panel instance sends native notifications via /usr/bin/notify-send. The applet stores display settings, per-limit rules and the latest notification state in display.json, windows.json and notification-state.json beside config.toml. The lock file coordinates multiple panels. History is opt-in and separate from notifications.

The popup compares models over the last five rolling hours for both providers, independently of Claude session resets. The CLI keeps its original JSON format and Claude-aligned model window when available. Each provider has a shared polling lock and retry schedule across panels. The panels merge independent display and alert edits under a lock.

## Local history and pace

Open the graph icon beside Settings. Recording is off by default. Enabling it starts a private SQLite database in `$XDG_DATA_HOME/reliquat/history/usage.sqlite3` (normally under `~/.local/share`). This uses bundled SQLite. No server, credentials or new network calls are required. The file is private to the user (0600 in a 0700 directory) and is not encrypted by the applet.

Select Claude or ChatGPT, then 24 hours, 7 days or 30 days. The charts show the last observed quota in each interval and the sum of input and output tokens excluding cache. A faint dash marks an interval without samples. Cache reads and writes are counted separately from input/output. Historical quotas always show consumption. The panel preference for remaining quota still applies to the live view.

Select Local AI to see average VRAM use per interval, the overall sample mean and peak for each monitored GPU, and the maximum simultaneous Ollama model count. This uses the existing five-second polls. Both panels share minute summaries. The most complete sample set determines each minute’s mean, and either panel can contribute a peak. Missing intervals stay blank.

Observed residency counts overlapping time once for any loaded model. A separate duration for each model is available when model names are enabled. Only consecutive successful observations up to ten seconds apart contribute. This measures presence in memory and says nothing about generation time. After a successful manual unload the applet compares recent VRAM readings on the same GPU. This change includes other applications. Closing the applet before the next write can lose the last minute.

Open the gear inside History to opt into model names, change retention (7, 30 or 90 days), pause or clear. Model totals only cover intervals with that option enabled. Turning it off hides existing names in history and exports. Turning it back on reveals stored names until expiry. The separate confirmed delete action stops name collection and removes individual token and Ollama records, keeping aggregate measurements and existing export files. Identifiers containing slashes or other unsupported characters only contribute to aggregate measurements. Export previews state whether names are included. A named export rechecks the recording preference before writing. Reducing retention purges older measurements immediately. Pausing writes buffered observations from the current panel and keeps existing measurements until expiry. Clearing removes all recorded measurements and stops recording. It leaves an empty database with default preferences. No prompt, response body, account identifier, log path or session id is retained. The app does not add the database to backups.

While the applet runs it checks history once a minute and when opened. Existing collectors deduplicate recent events. Both panels upsert the same per-minute counters in transactions. The first activation excludes pre-existing usage. Quota series are separated by provider, limit and duration. Within a second and for the same reset, the latest capture wins, including a lower percentage. Exact timestamp ties use the larger percentage. Older records have whole-second precision. No missing quota value is inferred. Token coverage depends on the available log files and on when recording was enabled.

Pace compares the share consumed to elapsed time for weekly or monthly windows with a known duration and stable reset. A positive gap means faster use. No projection is made for rolling sessions. A risk estimate needs three or more distinct captures over at least 30 minutes. Calculations use at most six hours of contiguous readings. A reset, a decrease, stale readings or a gap over 30 minutes interrupts the estimate. Reset times less than one minute apart count as the same period for alerts, forecasts and previous-period comparisons. The two halves of this interval give two recent rates. If both would reach the limit before reset, the UI shows high risk and an approximate range in hours. Disagreeing rates yield uncertainty. The recent rate is the observed change in percentage points per hour over this run. Estimates assume usage continues at a similar rate.

For 7-day and 30-day quotas, History shows a rolling 24-hour budget in percentage points of total quota. It divides the remaining allowance evenly over the time to reset. With less than one day left, it shows the remaining allowance. A fresh observation and a known reset are required. The budget is advisory and never changes the provider limit.

The period comparison uses the latest observation at or up to 30 minutes before the same stage of the preceding period for that provider, limit, duration and reset. It looks beyond the chart filter within the recorded retention window. A positive value means more quota consumed than last period. N/A means no matching record. For comparisons across 30-day periods, choose 90-day retention before collecting the data.

In Settings → Alerts, enable a provider and the corresponding period (Week or Other periods), then enable Risk of running out. This option defaults to off and requires active local history. A desktop forecast requires both projections to reach the limit before reset, a matching fresh observation and consumption below the first warning threshold. It uses the same 24-hour, 72-hour or 50% eligibility rule and range format as the home caption. The notification leader records delivery intent once per limit and reset. Per-limit threshold rules, notification pause, first sample after startup and wake-up suppression apply. The estimates use quota readings without model data.

### Export a history selection

Select Claude Code, Codex or Local AI and a period. For online token counts, select a single model or all models combined. Use the download icon beside the gear in History, review the selection and press CSV or JSON. Export uses the displayed snapshot and runs in the background. The icon only appears when data is available. Model selection applies to token totals. Quotas always cover the selected provider.

Each export creates a new file under the XDG download directory in `Reliquat` (fallback `~/Downloads/Reliquat`). The directory must be private. The app creates it with mode 0700 and creates files with mode 0600. A completed file is published via a hard link, without overwriting existing files. Exported files remain until you delete them, even if you clear the applet history. They can contain the selected model name, GPU names, timestamps and usage counts. No prompt, response body or account information is exported.

CSV is UTF-8 with a header and comma separators. JSON is an array of the same records. The interval starts at `start_utc` inclusive and ends at `end_utc` exclusive in UTC. Empty intervals are omitted. Each row has a `source` (claude, codex or local), `metric`, optional `item` (limit, GPU or model), optional `window_minutes`, numeric `value` and `unit`. CSV text at risk of spreadsheet evaluation is prefixed with an apostrophe.

- `quota_used` is the latest observed percentage in each chart interval. `input` and `output` add up to the displayed token count. Cache is the sum of `cache_read` and `cache_creation`. All models exports just the combined count to avoid duplication.
- `vram_interval_mean` corresponds to each VRAM bar. `vram_mean`, `vram_peak` and `vram_capacity` describe the selected period in bytes. The mean is weighted by observed samples.
- `loaded_peak` counts simultaneous Ollama models. `residency` in seconds with an empty item counts time with any loaded model. Additional model rows require model details enabled. They may overlap. `last_unload_before` and `last_unload_after` show the last observed whole-card change, including other applications.

A busy or full database can interrupt history while the live readings continue. Use Retry after the lock is released or space becomes available. The applet cannot reconstruct missing observations.

## Ollama control

Select a model name to inspect its local details. The play icon still requests a quick load using server defaults. Hold the unload icon for about 0.8 seconds or confirm twice with Enter. Read-only mode allows inspection and estimates while disabling commands. No model is loaded just by opening a page.

- Open GPU memory to see activity, edge temperature and power when the driver exposes them. These readings describe the whole device and may include games or desktop applications. The applet skips missing sensors.
- Running models show the GPU share, VRAM and remaining system memory attributed to that model using Ollama’s size and size_vram counters. This split may span several devices. The countdown follows the server expiry. An unspecified expiry may indicate an indefinite duration or absent data.
- Before loading, choose Auto or a supported context from 4k to 32k. Auto uses the server context and the existing file size plus 30% estimate. An explicit context uses the actual quantized file size, an assumed 12.5% runtime margin and an FP16 key/value cache for one sequence. The estimate uses the model's layer count, KV head count and key/value dimensions. Sliding attention, parallel requests, cache quantization and runtime buffers can change actual requirements. The suggested smaller context is advisory.
- Select 5 minutes, 30 minutes or Always to request a keep-alive duration. The choice applies to this request. Another client, memory pressure or a server restart may change it. Changing a running model’s duration makes a new preload request with the reported context, which may reload the model.
- The applet reads `/api/tags`, `/api/ps` and `/api/show` locally. Loading uses an empty `/api/generate` request or an empty input list at `/api/embed` for embedding-only models. Unloading sends `keep_alive: 0` to `/api/generate`. No model download or deletion is requested.
- Local Ollama requests go to `http://localhost:11434`. Ollama requests connect directly and do not follow redirects.
- Loading does not block the popup: the line shows "Loading…" until Ollama answers (up to five minutes for a large model).
- A warning appears under a model whose estimated memory need exceeds the free VRAM of the selected GPU. The estimate is the size on disk plus 30 %, because a loaded model takes more room than its file (for example 8.6 GiB on disk and 11.0 GiB loaded). It is only a hint: the real figure grows with the context size, and Ollama falls back to the CPU for what does not fit. A model without a warning may therefore still be partly offloaded.
- The buttons are disabled while Ollama is unreachable.

The same actions exist in the CLI: `aictl --models`, `aictl --load <model>` and `aictl --unload <model>`.

## Remote Ollama

Open Settings → Preferences → Advanced → Remote Ollama, enter the server origin (for example
`http://ollama.lan:11434`), enable monitoring and save. An optional display name
identifies the server on the home screen. The applet requests `GET /api/ps`
every 30 seconds from each running panel instance. Select the server to see
its loaded models, reported VRAM, context and expiration.

Use a server reachable from your machine over a trusted network or HTTPS.
This version supports one origin without a URL path or credentials. Polling is
optional and independent of local Ollama. Remote results stay separate from
the local model inventory and history.

The settings are stored under `[ollama_remote]` in `config.toml`, using
`enabled`, `name` and `url`. Turning the server off keeps the configured address.

## Local detection

Open **Settings → Diagnostics** and expand **Advanced** to see the
**Software on this PC** list. **Installed** means that the applet can start the
program, wherever it is. **Running** means that its server answered recently. The scan inspects paths and file metadata. It starts no provider,
makes no network requests and changes no source settings.

| Source | Linux installation clues |
|---|---|
| Claude Code | The `claude` executable, local project directory or quota file. The native installer uses `~/.local/bin`. [Claude Code setup](https://code.claude.com/docs/en/setup) |
| Codex | The `codex` executable or the session directory under `CODEX_HOME`. Native, npm and Homebrew installs can supply the CLI. [Codex CLI](https://learn.chatgpt.com/docs/codex/cli) |
| GitHub Copilot | The `copilot` executable. Desktop launchers and a VS Code extension in its usual Linux directories are shown separately because the integration uses the CLI. [CLI installation](https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli) · [VS Code extensions](https://code.visualstudio.com/docs/configure/extensions/extension-marketplace) |
| Antigravity | The `agy` executable or a desktop launcher. The official CLI installer defaults to `~/.local/bin/agy`. [Antigravity CLI troubleshooting](https://antigravity.google/docs/cli/troubleshooting/) |
| Ollama | The `ollama` executable or a local systemd unit. An enabled source shows server reachability after a successful reading. [Ollama for Linux](https://docs.ollama.com/linux) |
| LM Studio | An `lms` executable, recognized desktop launcher or AppImage. The headless installation can provide `~/.lmstudio/bin/lms`. [Linux downloads](https://lmstudio.ai/download?os=linux) · [Headless setup](https://lmstudio.ai/docs/developer/core/headless_llmster) |
| OpenRouter | The presence of a session key variable or a private key file with valid permissions. |

The binary search uses the running panel's absolute PATH entries, followed by
common user binary directories and standard system locations including Linuxbrew.
Desktop launchers are recognized by known identifiers in the XDG application
directories and in Flatpak exports. The AppImage search checks Applications
and Downloads under your home directory. A missing clue can also indicate a
custom installation outside those paths. The actual usage read verifies the
server response or account access. [XDG data directories](https://specifications.freedesktop.org/basedir/latest/) · [Flatpak exports](https://docs.flatpak.org/en/latest/conventions.html) · [Linuxbrew](https://docs.brew.sh/Homebrew-on-Linux)

## Optional integrations

Enable GitHub Copilot, Antigravity and OpenRouter in **Settings → Preferences**,
and LM Studio in the **Local AI** group of the same page. Arrange and hide them on the [Edit home](#edit-home) page. Select
their name on the home page for details. Select an Antigravity model group there
to control the home view. The online
integrations share their last successful reading and most recent failure
across panel instances. Retry a failed source from its details or refresh
Diagnostics. The integration detail shows the earliest manual retry. A
regular failure or a failed LM Studio reading delays retry for 15 seconds.
An HTTP 429 or an unreadable error record follows the shared retry
schedule. The shared lock still serializes online readings. LM Studio instances disappear from the
live views when its server stops responding.

| Source | Setup and measurements |
|---|---|
| GitHub Copilot | Install and sign in to a recent Copilot CLI. The applet requests the account quota over the Copilot SDK's headless JSON-RPC transport. |
| Antigravity | Install and sign in to a version of agy with `agy usage --json`. The applet reads the model groups and reset times returned for your account. |
| LM Studio | Start the local server with its native REST API on loopback. The applet shows inventory, loaded instances and reported context. If authentication is enabled, set `LM_API_TOKEN` in the session or put the token in a private `lm-studio.token` file next to `config.toml`. |
| OpenRouter | Set `OPENROUTER_API_KEY` in the session or put the key in a private `openrouter.key` file next to `config.toml`. The applet shows the key's spending cap and usage in USD. |

Use mode 0600 for token files. Keep them out of source control. The integrations
are disabled by default. The two CLIs handle their own sign-in. OpenRouter uses
only `GET https://openrouter.ai/api/v1/key`. The LM Studio port defaults to 1234
and can be changed through `lm_studio_port` under `[extra]` in `config.toml`.
Both panels share a private cache and cooldown for the three cloud sources,
with a minimum interval of five minutes per source. LM Studio refreshes every
30 seconds. These integrations cover the live view and details. They have no
alerts.

## Installation and updates

From a local checkout, run `just install`. Then add **Reliquat** in COSMIC
Settings → Desktop → Panel → Configure panel applets. The default installation
belongs to the current user. Building from source needs Python 3.11+, Rust
with edition 2024, and the COSMIC development libraries. On Fedora the
following packages cover the build.

```sh
sudo dnf install just cmake clang pkgconf-pkg-config libxkbcommon-devel wayland-devel fontconfig-devel freetype-devel libinput-devel systemd-devel mesa-libEGL-devel
```

| Command | Action |
|---|---|
| `just update` | Build this checkout with Cargo.lock and relaunch the running applet instances one by one. |
| `~/.local/bin/reliquat-manager update` | Update from the recorded checkout from any directory. |
| `reliquat-manager update --pull` | Fast-forward a clean checkout from its configured Git upstream before building. Run without this flag to use local sources. |
| `reliquat-manager update --package FILE` | Update from a local bundle without compiling. Add `--no-restart` to defer the panel restart. |
| `just rollback` | Swap to the previous installed build and its launcher. |
| `just install-status` | Show the version, source, running panel instances and rollback availability. |

Use `~/.local/bin/reliquat-manager` if the short command is outside
your PATH. Updates and rollback preserve configuration, quotas and history.
They replace the binary, desktop entry and application-managed scripts.
Running applet instances are restarted without closing the COSMIC session.
After a deferred restart, rerun `update` with the same source or bundle to
relaunch those instances. If the panel does not respawn, `status` can still
be used to verify the installed files.

### Local prebuilt bundle

Build an archive on a Linux system compatible with the intended target.

```sh
just package reliquat-linux.tar.gz
python3 scripts/manage-install.py install --package reliquat-linux.tar.gz
```

Use a bundle you built or obtained from a trusted source. The installer
checks the target architecture and the manifest's checksums. The binary
still needs the shared libraries from a compatible Linux system with COSMIC.
For installation on a second machine without the source tree, extract the
manager from your trusted bundle and pass the same archive to it.

```sh
tar -xOf reliquat-linux.tar.gz reliquat-manager > install-reliquat.py
python3 install-reliquat.py install --package reliquat-linux.tar.gz
```

`just build` builds locally and `just run` starts a standalone window.
`just prefix=/absolute/path install` installs under a custom prefix. Remove
the applet from the panel before running `just uninstall`. This removes the
managed files and the installer rollback copy. Your configuration and data
remain available. The optional Claude Code status line uses `jq`.

### Flatpak

`just flatpak` builds the Flatpak from the checkout and installs it for the current user, `just flatpak-run` opens it in a window. Permissions and release steps are in [flatpak.md](flatpak.md). The applet is not in the COSMIC Store yet.

## Claude Code status line setup

Claude Code passes its rate-limit state (`rate_limits.five_hour` and `rate_limits.seven_day`: `used_percentage` and `resets_at`) to the command configured as its status line. The `reliquat-statusline` script reads that JSON on stdin and saves the two windows to `~/.cache/reliquat/rate_limits.json` (or under `$XDG_CACHE_HOME`), which the collector reads. The file is written atomically with mode 600. The script operates on local data and needs `jq`.

What this can and cannot show:

- There is no daily limit: Claude Code reports a rolling 5-hour window and a weekly window, nothing else.
- The weekly limit per model is not exposed by Claude Code. Only the overall weekly figure is available.
- The figures exist only for claude.ai subscribers, and only after the first response of a session.
- They are updated only while a Claude Code session is running. Source status shows the individual capture times. A window whose reset time has passed shows a dash until a session reports the next one.
- With several sessions open, the script keeps the last valid reading: a window is replaced by any later valid reading, whatever its percentage or reset time, and it is kept when an update does not carry a valid one. A reading is valid when it has a percentage and a numeric reset time.

Neither `just install` nor the script modifies `~/.claude/settings.json`. You add the block yourself. `just statusline-setup` (which runs `reliquat-statusline --setup`) reads the file, never writes it, and prints the block to add, with the absolute path of the installed script. Under `~/.local/bin` it looks like this, with `<home>` standing for your home directory:

```json
"statusLine": {"type": "command", "command": "<home>/.local/bin/reliquat-statusline"}
```

Put it at the top level of the JSON object in `settings.json`. Without a status line command, the script prints a short line of its own: the model name and the context usage.

### Optional chaining

If you already have a status line command, you keep it. `just statusline-setup` finds it in `settings.json` and saves it to `~/.config/reliquat/statusline-chain` (or under `$XDG_CONFIG_HOME`), unless that file already holds a different command, in which case it is left alone and the recipe says so. After each capture, the script runs the command from that file with the same input on stdin and prints its output. The recipe then shows the one change to make by hand in `settings.json`: the value of `statusLine.command`, to be replaced by the path of the script.

The file holds one command. The first line that is not empty and does not start with `#` is used, and it is run with `bash -c`. For example:

```
# status line that was configured before reliquat
~/bin/my-statusline --compact
```

A command that contains the name `reliquat-statusline` is ignored, so the script cannot call itself.

To undo: put the previous command back in `statusLine.command` of `settings.json`, then delete `~/.config/reliquat/statusline-chain` and the directory `~/.cache/reliquat`.

### Optional: quota file from another script

The applet can also read Claude Code quotas from `~/.cache/claude-usage-api.json` (or under `$XDG_CACHE_HOME`). This optional file complements the status line. Your script refreshes it and determines which usage it covers.

- The file is an object with `five_hour` and `seven_day`. Each is `{"utilization": <number from 0 to 100>, "resets_at": "<ISO 8601 date, or null>"}`. Other keys are ignored.
- The applet never writes this file and never fetches it from the network. The file must be written by a script of your own, for example one that already feeds another dashboard.
- Each window (5 hours, 7 days) uses the newest capture from the status line or the optional local file. The status line wins ties. Its per-window capture time, or the optional file's modification time, determines the age.

Minimal example, with invented values:

```json
{
  "five_hour": { "utilization": 42.0, "resets_at": "2026-03-10T17:00:00Z" },
  "seven_day": { "utilization": 18.0, "resets_at": null }
}
```

## Providers

| Provider | Source read | What is shown | Checked on real data |
|---|---|---|---|
| Claude Code | Quotas from the status line cache `~/.cache/reliquat/rate_limits.json` or the optional local `~/.cache/claude-usage-api.json`. Tokens from `~/.claude/projects/**/*.jsonl` (honours `$CLAUDE_CONFIG_DIR`). | 5-hour and weekly quotas, current-window and daily tokens per model. | Observed on a subscription account. |
| Codex | Quotas, from two sources, each window taken from the one that captured it last: `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl` (default `~/.codex`), and, when `[codex] app_server_usage` is on, `~/.cache/reliquat/codex_usage.json`, written by the applet from the local `codex app-server` (an experimental request, see "Configuration"). Tokens: the session files only. | Quota windows and plan; tokens per model. | Partly: see below. |
| Ollama | `http://localhost:11434` (`/api/ps`, `/api/tags`, `/api/version`) | Loaded models, VRAM, expiry; installed models. | Yes, on Ollama 0.34.4 (reading, loading, unloading). |

Codex session files: verified on a free ChatGPT account (Codex CLI 0.169.0, one monthly window). Paid plans (two windows) and API-key use (no quota) are implemented from the public documentation and covered by synthetic fixtures, not observed. The `codex app-server` source was checked on 2026-11-17 on a free ChatGPT account, where it returned one 30-day window; no other plan has been checked with it. A Claude Code installation that reports no `rate_limits` is also handled from documentation only.

Codex tokens per model: the meaning of the counters was deduced from a small real sample (two files, three turns). The input counted is `input_tokens` minus `cached_input_tokens`, the output is `output_tokens`, and the model of a turn is the last `turn_context` before it in the same file. Model switches inside a session, resumed sessions, compaction and sub-agents were never observed; they are covered by synthetic fixtures only. Compressed `.jsonl.zst` files are not used for tokens, and were not checked on real data for quotas.

Window kinds for Codex are decided by the length of the window alone: 300 minutes is a session, 10 080 a week, 43 200 a month. Any other length is `other`. The position of a window in Codex's data (primary or secondary) is never used for its label.

## Configuration

Each subscription provider (Claude Code, Codex) can be turned off in `$XDG_CONFIG_HOME/reliquat/config.toml` (default `~/.config/reliquat/config.toml`). All providers are on when the file is missing; unknown keys are ignored. A disabled provider is not read at all. `aictl --config <path>` uses another file.

```toml
[providers]
claude = true
codex = false

[local]
gpu = true
ollama = true
read_only = false
all_gpus = false
card = ""
```

An empty card selects the GPU with the most VRAM. A fixed card uses its DRM name, for example `card1`. Existing COSMIC keys `show_all_gpus` and `ollama_read_only` supply missing values until you save the source settings. Read-only mode blocks both load and unload actions in the applet and CLI.

Claude quotas use the [Claude Code status line](https://code.claude.com/docs/en/statusline) or the optional local quota file. The status line receives fresh quota values during Claude Code sessions.

Enable **Get quotas via the Codex CLI** under **Settings → Preferences**, directly under **ChatGPT**, or set `app_server_usage` under `[codex]`. It is off by default, and it is described under "Codex quotas from the app-server":

```toml
[codex]
app_server_usage = true
```

Codex quotas (windows and plan) are read locally from the Codex session files under `$CODEX_HOME` (default `~/.codex`); only quota fields are extracted. A window is named after its length: 5 hours is the session, 7 days the week, 30 days the month.

Feedback is welcome, especially if Codex quotas do not show up on your machine.

### Codex quotas from the app-server

**Warning: this request is experimental.** `codex app-server` is marked `[experimental]` in the Codex CLI, and the `account/rateLimits/read` request it answers is not a documented public API. It may change or disappear with a Codex update. When it does, the session files keep working.

The CLI must be installed and signed in. When `app_server_usage = true`, the applet and `aictl` run the local `codex app-server` at most once every 5 minutes. The program is looked up in `PATH`, then in `~/.local/bin`. The applet sends it a short JSON-RPC exchange (an `initialize` handshake, then `account/rateLimits/read`), keeps the reply, and stops the process. The whole exchange is limited to 20 s. A restart within 5 minutes of the last capture sends no request.

- Authentication: the applet never reads `~/.codex/auth.json` nor any Codex token. Codex authenticates itself and renews its own token, and it is the `codex` process that contacts OpenAI's servers. The applet opens no connection of its own for this.
- The cache keeps plan and window data per limit identifier. The account identifier, error messages and every other field of the reply are dropped at once.
- Failures back off: a run that times out, gets an error reply or an unexpected reply pushes the next attempt back by 5, 10, 20, 40, then 60 minutes. A missing `codex` program is not a failure: the applet looks again in 5 minutes.
- Result: the plan, the capture time and the limits are cached in `~/.cache/reliquat/codex_usage.json` (or under `$XDG_CACHE_HOME`), with mode 600. The last good reading is kept when a later run fails.
- A successful reading of this cache hides every session-file window captured before it, whatever its length: a reply with no window is a valid answer and shows "No limit reported". A session-file window captured after the reading (a Codex session active since) still wins for its length; on a tie, the cache wins. A failed request leaves the cache untouched, so it hides nothing. The session files remain the fallback when the option is off or the cache is missing.
- A window is named after its length, not its position. A window that the reply leaves null is neither shown nor counted as 0 %. A reply with no window at all shows "No limit reported".

## Provider icons

The popup can show an icon for Claude Code, Codex, Ollama and for the GitHub Copilot, Antigravity, LM Studio and OpenRouter integrations. For each of them, the applet looks for:

1. your own file in the icons directory (see the table);
2. otherwise the icon compiled into the applet from `assets/providers/`, when there is one;
3. otherwise the neutral symbolic icon of your icon theme, `utilities-terminal-symbolic`;
4. if the theme does not have it, an empty slot of the same width, so that the titles stay aligned.

| Section | Your file | Embedded icon |
|---|---|---|
| Claude Code | `~/.local/share/reliquat/icons/claude.svg` | `assets/providers/claude.svg` |
| Codex | `~/.local/share/reliquat/icons/codex.svg` | `assets/providers/openai.svg` (OpenAI Blossom) |
| Ollama | `~/.local/share/reliquat/icons/ollama.svg` | `assets/providers/ollama.svg` |
| GitHub Copilot | `~/.local/share/reliquat/icons/copilot.svg` | `assets/providers/githubcopilot.svg` |
| Antigravity | `~/.local/share/reliquat/icons/antigravity.svg` | `assets/providers/antigravity.svg` |
| LM Studio | `~/.local/share/reliquat/icons/lm_studio.svg` | `assets/providers/lmstudio.svg` |
| OpenRouter | `~/.local/share/reliquat/icons/openrouter.svg` | `assets/providers/openrouter.svg` |

In the Flatpak, this directory is `~/.var/app/io.github.PierreSLV.Reliquat/data/reliquat/icons`. `$XDG_DATA_HOME` is honoured: the directory is `$XDG_DATA_HOME/reliquat/icons` when the variable is set to an absolute path. The directory is not created by the applet.

- The icon is drawn at 16 px, left of the title.
- The embedded icons are single-color and take the theme text color. For your own files, a single-color SVG is tinted the same way; an SVG with several colors, a gradient, a pattern or an embedded image is shown as it is.
- A missing, unreadable, non-SVG or oversized file (more than 256 KiB) is ignored without any error message, and the next source is tried.
- Your files are read when the applet starts and each time the popup opens. Nothing is downloaded at run time.

The Claude, Ollama, GitHub Copilot, LM Studio and OpenRouter icons come unmodified from [Simple Icons](https://simpleicons.org) 16.38.0. The project is released under CC0-1.0, but an icon can have its own license: the GitHub Copilot one is declared MIT. The Antigravity symbol comes unmodified from the [Google Antigravity press page](https://antigravity.google/press). The Codex section uses the OpenAI Blossom from [OpenAI](https://openai.com/favicon.svg), rendered as a symbolic icon. See `NOTICE` for attribution.

The logos are trademarks of their respective owners, used only to identify the services, without affiliation or sponsorship. They can be removed by deleting `assets/providers/`.

(In English: the logos (Claude, OpenAI, Ollama, GitHub Copilot, LM Studio, OpenRouter) are trademarks of their respective owners, used only to identify the services, without affiliation or endorsement; they can be removed by deleting `assets/providers/`. The applet builds without that directory.)

## aictl and its JSON output

`aictl` is a small command-line tool that runs the collector on any desktop:

```sh
cargo run -p aictl              # text
cargo run -p aictl -- --json    # JSON snapshot
```

Other options: `--all-gpus`, `--config <path>`, `--models [--json]`, `--load <model>`, `--unload <model>`, `--help`, `--version`.

**The JSON format is not stable.** It is version 0.3.0 and it changed during development; expect more changes before a first release. For example:

- In 0.3, `ollama.status` can be `disabled`. A disabled GPU returns an empty array. Each quota window has an `origin` (statusline, external, session or app-server) and a `limit_id` (empty for Claude). For legacy compatibility, ignore the numeric placeholder of an expired window. Check `expired` first.
- The first version had a Claude-specific field, `rate_limits`, with `five_hour` and `seven_day` objects (`used_percent`, `resets_at`, `captured_at`). A generic `providers` array was added next to it, and `rate_limits` was removed from the output once the applet read `providers`.
- `providers` first described windows as session or weekly. A `monthly` kind was added for the free Codex window, and the kind is now decided by the window length alone.
- The `no_quota` state, `estimated` and `model_window` / `codex_models` were added later.

What the output contains today:

- `providers`: an array with one object per provider (`claude`, `codex`), in that order. Each has `id`, `name`, `source` (`local`) and `state`, one of:
  - `disabled`: turned off in `config.toml`;
  - `absent`: nothing found;
  - `no_quota`: in use but reporting no window, with `plan` (`"api"` or `null`);
  - `available`: with `plan` (a string or `null`) and `windows`, an array of objects with `kind` (`session`, `weekly`, `monthly` or `other`), `label`, `window_minutes` (or `null`), `used_percent`, `resets_at` (or `null`), `expired` and `captured_at`.
- A missing figure is never reported as 0 %. A window that was never captured is absent from `windows`, and a provider without quota has `state: "no_quota"` and no window at all. A window whose reset time has passed is still reported, with `expired: true`, `used_percent: 0.0` and `resets_at: null`.
- `estimated` appears on `claude.current` and on `model_window`. `false` means the window is the real session of the account (the five hours before the reset time reported by Claude Code); `true` means a local estimate computed from the logs.
- `model_window` is the window over which `claude.current.by_model` and `codex_models` are summed. `codex_models` maps a Codex model name to its token counters; it is empty when there is nothing in the window.

Complete example. Every value is invented.

```json
{
  "taken_at": "2026-03-10T14:00:00Z",
  "ollama": {
    "status": "running",
    "version": "0.0.0",
    "models": [
      {
        "name": "example-model:7b",
        "size_bytes": 5000000000,
        "size_vram_bytes": 5000000000,
        "context_length": 4096,
        "parameter_size": "7B",
        "quantization": "Q4_0",
        "expires_at": "2026-03-10T14:05:00Z"
      }
    ]
  },
  "gpus": [
    {
      "card": "card0",
      "driver": "amdgpu",
      "pci_id": "1002:1234",
      "vram_used_bytes": 4294967296,
      "vram_total_bytes": 17179869184,
      "busy_percent": 12
    }
  ],
  "claude": {
    "current": {
      "start": "2026-03-10T12:00:00Z",
      "end": "2026-03-10T17:00:00Z",
      "is_active": true,
      "estimated": false,
      "tokens": {
        "input": 12000,
        "output": 3000,
        "cache_creation": 40000,
        "cache_read": 600000
      },
      "by_model": {
        "claude-example-1": {
          "input": 9000,
          "output": 2200,
          "cache_creation": 30000,
          "cache_read": 450000
        },
        "claude-example-2": {
          "input": 3000,
          "output": 800,
          "cache_creation": 10000,
          "cache_read": 150000
        }
      },
      "message_count": 12,
      "last_activity": "2026-03-10T13:58:30Z"
    },
    "today": {
      "input": 20000,
      "output": 5000,
      "cache_creation": 60000,
      "cache_read": 900000
    }
  },
  "providers": [
    {
      "id": "claude",
      "name": "Claude Code",
      "source": "local",
      "state": "available",
      "plan": null,
      "windows": [
        {
          "kind": "session",
          "label": "5 h",
          "window_minutes": 300,
          "used_percent": 42.0,
          "resets_at": "2026-03-10T17:00:00Z",
          "expired": false,
          "captured_at": "2026-03-10T13:59:58Z"
        },
        {
          "kind": "weekly",
          "label": "7 d",
          "window_minutes": 10080,
          "used_percent": 18.0,
          "resets_at": "2026-03-14T09:00:00Z",
          "expired": false,
          "captured_at": "2026-03-10T13:59:58Z"
        }
      ]
    },
    {
      "id": "codex",
      "name": "Codex",
      "source": "local",
      "state": "no_quota",
      "plan": "api"
    }
  ],
  "model_window": {
    "start": "2026-03-10T12:00:00Z",
    "end": "2026-03-10T17:00:00Z",
    "estimated": false
  },
  "codex_models": {
    "gpt-example-1": {
      "input": 1500,
      "output": 400,
      "cache_creation": 0,
      "cache_read": 9000
    }
  }
}
```

In the real output, timestamps with a fractional part keep it (for example `2026-03-10T13:59:58.380Z`). `ollama` is `{"status": "unreachable"}` when Ollama does not answer. `version`, `context_length`, `parameter_size`, `quantization` and `expires_at` are `null` when unknown, and `expires_at` is `null` for a model that never unloads. `pci_id`, `driver` and `busy_percent` are `null` when sysfs does not give them.

## Limitations

- Ollama does not expose a streaming tokens-per-second figure. Its token and duration counters only exist in the response of an individual request, so the applet does not display a generation rate.
- VRAM reporting only supports drivers that expose `mem_info_vram_used` and `mem_info_vram_total` in sysfs (the `amdgpu` driver).
- Ollama does not say which GPU a model is loaded on. The applet keeps device and model measurements separate.
- Codex quotas and tokens are read from the 10 most recent day directories of the Codex sessions only.
- The 5-hour window used for tokens is estimated from the logs when Claude Code reports no reset time.

<img src="crates/applet/resources/io.github.PierreSLV.Reliquat.svg" width="96" alt="">

# Reliquat

**Your AI quotas and local models, in the COSMIC panel.** Reliquat is French for what is left over.

Reliquat is a panel applet for the COSMIC desktop. It shows how much of your Claude and ChatGPT subscriptions you have used and when each limit resets, next to what Ollama, LM Studio and your graphics card are doing.

![Reliquat in the panel](docs/screenshots/panel.png)

| Home | History | Local AI |
|---|---|---|
| ![Claude and ChatGPT limits](docs/screenshots/popup.png) | ![Quota and token history](docs/screenshots/history.png) | ![Graphics memory and loaded model](docs/screenshots/local-ai.png) |

The figures in these pictures are invented.

## Not affiliated

**Reliquat is an independent project. It is not affiliated with, endorsed or sponsored by Anthropic, OpenAI, GitHub, Google, Ollama, LM Studio, OpenRouter or System76.**

Claude, ChatGPT, Codex, GitHub Copilot, Antigravity, Ollama, LM Studio, OpenRouter, COSMIC and their logos are trademarks of their respective owners. They appear only to identify the service each figure comes from. If you own one of these marks and want it removed, please [open an issue](https://github.com/PierreSLV/reliquat/issues).

## What it shows

- **Claude**: the five-hour session and the weekly limit of your subscription.
- **ChatGPT**: the limits reported for your subscription.
- **GitHub Copilot, Antigravity, OpenRouter**: off by default, each with its own switch.
- **Local AI**: graphics memory, Ollama models with load and unload, LM Studio inventory.
- **History**, if you turn it on: quotas, tokens per model and an estimate of the risk of running out.
- **Alerts**, if you turn them on.

You choose the order, what stays visible, and what the panel displays: logo, bars and figures, or the bars alone. The interface is in English and French.

## Requirements

| Source | Needs |
|---|---|
| Claude | [Claude Code](https://code.claude.com/docs/en/setup), signed in to a subscription, and `jq` |
| ChatGPT | [Codex CLI](https://learn.chatgpt.com/docs/codex/cli), signed in to your account |
| Graphics memory | A card using the `amdgpu` driver |
| Ollama, LM Studio | Their local server running |

Claude limits are only updated when Claude Code answers a request. A reading older than 30 minutes is marked, and an expired one shows a dash rather than a guess.

## Install

Reliquat is not in the COSMIC Store yet. From a checkout, with `just`, `flatpak` and `flatpak-builder` installed:

```sh
just flatpak
```

Then add **Reliquat** in COSMIC Settings → Desktop → Panel → Configure panel applets. The [guide](docs/guide.md#installation-and-updates) also covers an installation without Flatpak.

## Set up the Claude limits

Claude Code passes your limits to its status line. Reliquat includes a small script which saves them.

1. Open Reliquat → Settings → Diagnostics → Claude, and run the command shown there in a terminal.
2. Add the block it prints to `~/.claude/settings.json`. The script never edits that file, and it keeps an existing status line working.
3. Send a request in Claude Code.

For ChatGPT, turn on **Get quotas via the Codex CLI** in Preferences for regular updates. Otherwise the limits come from the logs of your last Codex session.

## Privacy

- No telemetry, no account, no server of ours.
- Reliquat never reads the credentials of Claude Code or Codex. The Codex, Copilot and Antigravity commands sign in by themselves.
- It connects to Ollama and LM Studio on this PC and, only if you turn them on, to a remote Ollama server and to OpenRouter with the key you provide.
- From the logs it extracts counters, dates, plan names and model names. Conversations are not used, stored or displayed.
- The Flatpak can run commands outside its sandbox, which it needs to query those programs. [Every permission is explained](docs/flatpak.md#permissions).

## More

- [Guide](docs/guide.md): every page, setting, file and limitation
- [Architecture](ARCHITECTURE.md) and [contributing](CONTRIBUTING.md)
- [Reporting a security problem](SECURITY.md)

## License

GPL-3.0-or-later. See [LICENSE](LICENSE). Third-party files are listed in [NOTICE](NOTICE).

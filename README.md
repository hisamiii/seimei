<p align="center"><img src="docs/banner.png" alt="seimei" width="100%"></p>

<p align="center">A self-hosted remote and orchestrator for local agents, with web, Android, and Wear OS clients.</p>

<p align="center">
  <a href="#install">Install</a> | <a href="docs/config.md">Configuration</a> | <a href="docs/architecture.md">Architecture</a> | <a href="docs/security.md">Security</a>
</p>

## About

One persistent dispatcher session runs on your Linux machine and answers from your phone, watch, or browser.
When a task needs real work, it spawns background worker sessions (`shikigami`) in their own git worktrees and tracks them on a shared task board.

You do not have to leave your terminal behind.
seimei watches the agent sessions you already have open on the machine so you can read their output, send messages into them, adopt a session into the board, or hand a worker back to a terminal window.

Quick tangents can branch off into read-only side threads so they stay out of your main context until you want a summary pulled back.

Everything runs locally as your Linux user, using the agent CLIs and logins you already have installed.

## Features

- Single Rust server binary with an embedded plain JS/CSS web UI (no Node or frontend build step)
- Native Kotlin apps for Android (`android/app`) and Wear OS (`android/wear`)
- Multi-harness support for Claude Code, Antigravity CLI (`agy`), Codex, Mistral Vibe, and `dsh`
- Tap-to-approve permission cards with push notifications
- [Secret cards](docs/security.md) that write keys straight to mode-600 files without putting values into chat or model context
- Sandboxed HTML and SVG artifact cards, mounted only when opened
- [Dictation](docs/asr.md) and hands-free [voice calls](docs/voice.md)
- Per-harness usage, spend, and prompt-cache telemetry
- In-app server config editor and custom `[theme]` palettes (including OLED and Material You)
- Opt-in [MCP plugins](docs/plugins.md):
  - Linux desktop control (niri, KDE Plasma, GNOME, Hyprland)
  - Firefox and Chromium tab control
  - Media player control, GPU/NPU turn-taking, and Wear OS adb relay

## Harnesses

`seimei setup` detects installed harnesses and writes the matching config.

| Harness | Setup | Watch / message | Adopt / handoff | `deny_paths` |
|---|---|---|---|---|
| Claude Code (`claude`) | Built-in default | Transcripts, kitty, peer socket, daemon | Yes | Read/Edit only (not shell) |
| Antigravity CLI (`agy`) | Auto-detected (ACP) | Transcripts, kitty, peer socket | Yes | No |
| Codex (`codex app-server`) | Auto-detected | Dispatcher and workers only | No | No |
| Mistral Vibe (`vibe-acp`) | Auto-detected (ACP) | Session store, kitty, peer socket | No | No |
| `dsh` | Auto-detected (ACP) | `dsh web` API, peer socket | No | No |

`deny_paths` only guards Claude Code's file tools against seimei's own secret files and does not block shell commands.
Every tool call is logged to `audit.jsonl`; read [docs/security.md](docs/security.md) before enabling `bypassPermissions`.

## Install

Requires Linux x86_64, Rust 1.86+ with a C compiler, at least one logged-in agent CLI, and HTTPS in front of `127.0.0.1:8417` ([docs/reach.md](docs/reach.md)).

```sh
cargo build --release -p seimei
install -m755 target/release/seimei ~/.local/bin/seimei
seimei setup
```

`seimei setup` writes `~/.config/seimei/config.toml` ([config.example.toml](config.example.toml)), sets your login password, and installs the systemd or OpenRC user service.

Build Android and Wear OS from `android/` ([docs/install.md](docs/install.md)) and pair with `seimei pair`.
`contrib/release.sh` builds a static `musl` binary signed with `minisign` (`contrib/minisign.pub`), which updates in place with `seimei update`.

State lives in `~/.local/share/seimei/` (mode 700). Run `seimei --help` for server commands.

## Docs

- [docs/install.md](docs/install.md) - installs, Android and Wear OS builds, removal
- [docs/reach.md](docs/reach.md) - Tailscale Serve, Cloudflare Tunnel, or reverse proxy
- [docs/config.md](docs/config.md) - `config.toml` keys, permission modes, CLI commands
- [docs/security.md](docs/security.md) - auth, `deny_paths`, approval and secret cards, audit log
- [docs/dispatcher-harness.md](docs/dispatcher-harness.md) - Claude Code, ACP, and Codex details
- [docs/plugins.md](docs/plugins.md) - built-in and custom MCP plugins
- [docs/architecture.md](docs/architecture.md) - processes, events, themes, telemetry, code map
- [docs/asr.md](docs/asr.md), [docs/voice.md](docs/voice.md), [docs/voice-direct.md](docs/voice-direct.md) - dictation and voice calls
- [docs/watch-adb.md](docs/watch-adb.md) - Wear OS adb relay
- [docs/troubleshooting.md](docs/troubleshooting.md) - logs, login, push notifications, recovery

## License

MIT ([LICENSE](LICENSE)).

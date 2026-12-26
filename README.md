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

Everything runs locally as your Linux user (Windows x86_64 works too, see [docs/windows.md](docs/windows.md)), using the agent CLIs and logins you already have installed.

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
  - Symmetric HMAC-signed `peers` messaging between seimei servers

## Screenshots

<p align="center">
  <img src="docs/screenshots/desktop.png" alt="Desktop web view with sidebar and shared task board" width="100%">
</p>

<table>
  <tr>
    <td align="center" width="33%"><img src="docs/screenshots/chat.png" alt="Mobile chat with side thread and approval card" width="100%"></td>
    <td align="center" width="33%"><img src="docs/screenshots/agents.png" alt="Mobile agents list with shikigami and watched sessions" width="100%"></td>
    <td align="center" width="33%"><img src="docs/screenshots/usage.png" alt="Mobile usage, API-equivalent spend, and prompt-cache telemetry" width="100%"></td>
  </tr>
  <tr>
    <td align="center">Chat and approval cards</td>
    <td align="center">Agents and watched sessions</td>
    <td align="center">Spend and prompt-cache telemetry</td>
  </tr>
</table>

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

Requires Linux x86_64, at least one logged-in agent CLI, and HTTPS in front of `127.0.0.1:8417` ([docs/reach.md](docs/reach.md)).

Download `seimei-x86_64-linux` and `seimei-x86_64-linux.minisig` from the [latest release](https://github.com/hisamiii/seimei/releases/latest), verify the signature against [`contrib/minisign.pub`](contrib/minisign.pub), and run setup:

```sh
minisign -V -p contrib/minisign.pub -m seimei-x86_64-linux
install -m755 seimei-x86_64-linux ~/.local/bin/seimei
seimei setup
```

`seimei setup` detects installed harnesses, writes `~/.config/seimei/config.toml` ([config.example.toml](config.example.toml)), sets your login password, and installs the systemd or OpenRC user service.
Signed releases update in place with `seimei update`.

The [Releases](https://github.com/hisamiii/seimei/releases/latest) page also ships `seimei.apk` (Android FOSS), `seimei-wear.apk` (Wear OS), and `seimei.xpi` (Firefox browser-plugin extension).
Pair phone and watch clients with `seimei pair`.

To build from source instead (requires Rust 1.86+ and a C compiler):

```sh
cargo build --release -p seimei
install -m755 target/release/seimei ~/.local/bin/seimei
seimei setup
```

State lives in `~/.local/share/seimei/` (mode 700). Run `seimei --help` for server commands, or see [docs/install.md](docs/install.md) for custom Firebase/FCM Android builds and removal.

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
- [docs/windows.md](docs/windows.md) - building and running on Windows, what stays Unix-only

## License

MIT ([LICENSE](LICENSE)).

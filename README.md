<p align="center">
  <img src="docs/banner.png" alt="seimei" width="100%">
</p>

# seimei

Self-hosted remote and orchestrator for agents (phone, watch, web).

One permanent session, the dispatcher, takes messages from your phone or browser, starts worker sessions (shikigami) for real jobs, keeps a task board, and raises cards when something needs your decision. Work runs locally on your machine; Claude Code is the default harness, and ACP agents and Codex work alongside it.

## Features

- **Dispatcher, shikigami, and side threads:** one permanent dispatcher session, worker sessions with optional isolated git worktrees, and read-only side threads for quick tangents.
- **Multi-harness:** supports Claude Code, ACP agents (such as Antigravity CLI, Mistral Vibe, and dsh), and Codex app-server for both the dispatcher and shikigami. Also inspects, messages, and adopts your own running terminal sessions.
- **Approval and secret cards:** harness permission prompts, session handoffs, and sensitive plugin actions become cards on your phone. Secret cards write tokens straight to mode-600 files without exposing values in chat or model context.
- **Web, Android, and Wear OS clients:** embedded plain JS/CSS web UI, an Android phone app (`android/app`), and a Wear OS watch app (`android/wear`). Supports built-in presets (Catppuccin, Rose Pine, Gruvbox, Nord, Material You, and OLED), configurable `[theme]` custom palettes, and `[server] name` branding.
- **Usage and prompt-cache telemetry:** tracks token spend, rate-limit windows, and prompt-cache hit and invalidation rates per harness.
- **Dictation and voice calls:** context-biased dictation through OpenRouter (`[asr]`), plus hands-free voice calls through Phonic or direct dispatcher voice mode (`[voice]`).
- **Optional plugins:** off by default; built-in crates cover the Linux desktop (`desktop`), Firefox and Chromium tabs (`browser`), media players (`music`), GPU and NPU turn-taking (`queue`), and Wear OS control over adb (`watch`), plus custom MCP plugins (`plugins/template`).
- **Small footprint:** single Rust server binary with embedded plain JS/CSS (no frontend build step) and native Kotlin Android and Wear OS apps. About 34k lines of core Rust (`crates/`, plus 8k in built-in `plugins/`), 13.5k lines of web JS/CSS/HTML, and 20k lines of Kotlin across phone and watch, running at around 71 MiB RSS.

## Requirements

- Linux on x86_64 with systemd or OpenRC (or run `seimei serve` directly).
- Claude Code 2.1+ logged in as your user, or an ACP/Codex agent configured under `[agents]`.
- HTTPS in front of `127.0.0.1:8417` for phone access, passkeys, and push notifications (Tailscale Serve, Cloudflare Tunnel, or a reverse proxy).

## Quickstart

Download the signed release binary (`seimei-x86_64-linux` and `.minisig`, verified against `contrib/minisign.pub`) or build from source with Rust 1.86+:

```sh
cargo build --release -p seimei
```

Run interactive setup to write `~/.config/seimei/config.toml`, set the login password, and install the user service:

```sh
seimei setup
```

Put HTTPS in front of the server ([docs/reach.md](docs/reach.md)), then open the configured origin in a browser to log in, add a passkey, and enable notifications. For Android, install `seimei.apk` from the release page and pair it with `seimei pair`.

Release installs update in place with `seimei update` after verifying the minisign signature.

## Server commands

```sh
seimei                         # run the server (same as `seimei serve`)
seimei setup                   # write config, set password, install user service
seimei update [--check]        # install the latest signed release
seimei passwd                  # set a new password (ends active sessions)
seimei pair                    # print a pairing code for the phone or watch app
seimei devices [--revoke ID]   # list or unpair devices
seimei passkeys [--clear]      # list or remove browser passkeys
seimei logout-all              # end every active session
seimei lockdown                # end sessions, clear passkeys, unpair all devices
seimei --dev [--no-login]      # local test server on port + 1 with separate state
```

State lives in `~/.local/share/seimei/` (mode 700), and config lives in `~/.config/seimei/config.toml` (template in [config.example.toml](config.example.toml)).

## Safety

Agents run as your Linux user under their harness's permission mode (`default` asks on cards). Claude Code sessions are denied seimei's secret files via `deny_paths`, and every tool call is logged to `audit.jsonl`. Read [docs/security.md](docs/security.md) before enabling bypass mode.

## Docs

- [docs/install.md](docs/install.md): requirements, release and source installs, phone app, removal.
- [docs/reach.md](docs/reach.md): HTTPS in front of seimei with Tailscale, Cloudflare Tunnel, or a reverse proxy.
- [docs/config.md](docs/config.md): every `config.toml` key, permission modes, CLI commands, environment variables.
- [docs/security.md](docs/security.md): access control, denied paths, approval and secret cards, audit log, bypass caveats.
- [docs/plugins.md](docs/plugins.md): built-in plugins, agent display and browser, external MCP servers, writing plugins.
- [docs/architecture.md](docs/architecture.md): processes, sessions, events, themes, telemetry, code map, tests.
- [docs/asr.md](docs/asr.md): dictation, context word list, privacy.
- [docs/voice.md](docs/voice.md) and [docs/voice-direct.md](docs/voice-direct.md): Phonic and direct voice modes.
- [docs/watch-adb.md](docs/watch-adb.md): adb relay to the Wear OS watch app.
- [docs/troubleshooting.md](docs/troubleshooting.md): logs, login issues, notifications, recovery.

## License

MIT ([LICENSE](LICENSE)).

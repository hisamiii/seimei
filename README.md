<p align="center"><img src="docs/banner.png" alt="seimei" width="100%"></p>

# seimei

Tailscale, SSH, and tmux work fine until you are juggling three coding agents from a phone screen. seimei keeps one persistent dispatcher session on your Linux machine, delegates longer jobs to background worker sessions (`shikigami`) on isolated git worktrees, and turns permission prompts and secret inputs into tap-to-approve cards with push alerts. You can also watch, message, and adopt live terminal sessions from a phone, watch, or browser.

## What it does

- **Dispatcher, shikigami, and side threads**: one permanent chat session coordinates work on a shared task board, summons background worker sessions (`shikigami`) with optional git worktrees, and opens read-only side threads for quick tangents.
- **Approval, secret, and artifact cards**: harness permission prompts become tap-to-approve cards with push notifications. Secret cards write tokens directly to mode-600 files without putting values into chat or model context. Interactive HTML and SVG outputs open inside sandboxed viewers.
- **Live terminal sessions**: follow transcripts of your own running sessions, send messages into them from phone or web, adopt supported sessions as shikigami, or hand a shikigami back to a terminal on the machine.
- **Single binary and native clients**: one Rust binary with an embedded plain JS and CSS web UI (no frontend build step), paired with native Kotlin Android (`android/app`) and Wear OS (`android/wear`) apps.
- **Config, themes, and telemetry**: edit server config in-app, pick built-in or custom `[theme]` palettes (including OLED and Material You), and inspect per-harness quota, spend, and prompt-cache hit rates.
- **Voice and opt-in plugins**: context-biased dictation and voice calls, plus opt-in plugins for the Linux desktop, Firefox or Chromium tabs, media players, GPU turn-taking, and Wear OS adb control.

## Harness support

seimei drives your installed agent CLIs using their own logins. Both the dispatcher and shikigami run on Claude Code, Codex app-server, or agents speaking ACP (Agent Client Protocol) such as Antigravity CLI (`agy`), Mistral Vibe (`vibe-acp`), and `dsh` (an ACP coding CLI with a web server). `seimei setup` detects installed harnesses and writes the matching config.

| Harness | Setup | Watch and message | Adopt and handoff | `deny_paths` |
|---|---|---|---|---|
| Claude Code | Built-in default (`claude`) | Transcripts, kitty typing, peer socket, daemon relay | Yes (interactive and background) | Yes (Read/Edit only, not shell) |
| Antigravity CLI (`agy`) | Auto-detected (`[agents.agy]`, ACP) | Transcripts, kitty typing, peer socket | Yes (with `[agents]` entry) | No (harness permissions) |
| Codex | Auto-detected (`[agents.codex]`, `codex app-server`) | Dispatcher and shikigami only | No | No (Codex sandbox/config) |
| Mistral Vibe (`vibe-acp`) | Auto-detected (`[agents.vibe]`, ACP) | Session store, kitty typing, peer socket | No | No (harness permissions) |
| `dsh` | Auto-detected (`[agents.dsh]`, ACP + `contrib/dsh/`) | `dsh web` HTTP API, peer socket | No | No (harness permissions) |

## Security

Agents run as your Linux user under their harness's permission mode (`default` asks on cards; bypass mode skips permission prompts). `deny_paths` applies only to Claude Code's file tools (Read and Edit) and does not block shell commands; other harnesses enforce their own permission settings. Every tool call is written to `audit.jsonl`. Read [docs/security.md](docs/security.md) before enabling bypass mode (`bypassPermissions`).

## Install

You need Linux on x86_64 (systemd, OpenRC, or running `seimei serve` directly), at least one logged-in agent harness (Claude Code 2.1+, Antigravity CLI, Codex, Mistral Vibe, or `dsh`), and HTTPS in front of `127.0.0.1:8417` for phone access, passkeys, and push notifications ([docs/reach.md](docs/reach.md)).

Build from source with Rust 1.86+ and a C compiler:

```sh
cargo build --release -p seimei
install -m755 target/release/seimei ~/.local/bin/seimei
seimei setup
```

`seimei setup` detects your installed harnesses, writes `~/.config/seimei/config.toml` (see [config.example.toml](config.example.toml)), sets your login password, and installs the user service. Open your configured HTTPS origin in a browser to log in, add a passkey, and turn on notifications.

`contrib/release.sh` builds the static `musl` Linux release binary and signs it with `minisign` against `contrib/minisign.pub`. Signed release binaries update in place with `seimei update`.

For Android or Wear OS, build the apps from `android/` (`android/publish.sh` for the phone app and `android/wear` for the watch app; see [docs/install.md](docs/install.md)) or install from GitHub releases once published, then pair with `seimei pair`.

## Commands

```sh
seimei [serve] [--model NAME]      # run the server (optional one-run dispatcher model)
seimei setup                       # write config, set password, install user service
seimei update [--check]            # install the latest signed release
seimei version                     # print the version
seimei passwd [--keep-sessions]    # set a new password (ends active sessions unless --keep-sessions)
seimei pair                        # print a pairing code for the phone or watch app
seimei devices [--revoke ID]       # list or unpair devices
seimei passkeys [--clear]          # list or remove browser passkeys
seimei logout-all                  # end every active session
seimei lockdown                    # end sessions, clear passkeys, unpair all devices
seimei screen-password [--clear]   # set or clear the screen lock password for the desktop plugin
seimei mcp                         # stdio MCP server for your own terminal sessions
seimei --dev [--no-login]          # local test server on port + 1 with separate state
```

State lives in `~/.local/share/seimei/` (mode 700), and config lives in `~/.config/seimei/config.toml`.

## Docs

- [docs/install.md](docs/install.md): requirements, release and source installs, phone app, removal.
- [docs/reach.md](docs/reach.md): HTTPS in front of seimei with Tailscale, Cloudflare Tunnel, or a reverse proxy.
- [docs/config.md](docs/config.md): every `config.toml` key, permission modes, CLI commands, environment variables.
- [docs/security.md](docs/security.md): access control, denied paths, approval and secret cards, audit log, bypass caveats.
- [docs/dispatcher-harness.md](docs/dispatcher-harness.md): running the dispatcher on Claude Code, ACP agents, or Codex.
- [docs/plugins.md](docs/plugins.md): built-in plugins, agent display and browser, external MCP servers, writing plugins.
- [docs/architecture.md](docs/architecture.md): processes, sessions, events, themes, telemetry, code map, tests.
- [docs/asr.md](docs/asr.md): dictation, context word list, privacy.
- [docs/voice.md](docs/voice.md) and [docs/voice-direct.md](docs/voice-direct.md): Phonic and direct voice modes.
- [docs/watch-adb.md](docs/watch-adb.md): adb relay to the Wear OS watch app.
- [docs/troubleshooting.md](docs/troubleshooting.md): logs, login issues, notifications, recovery.

## License

MIT ([LICENSE](LICENSE)).

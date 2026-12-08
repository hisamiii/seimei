<p align="center">
  <img src="docs/banner.png" alt="seimei" width="100%">
</p>

# seimei

Self-hosted remote and orchestrator for agents (phone, watch, web).

One persistent dispatcher session sits on your Linux machine and takes messages from your phone, watch, or browser. It delegates longer work to worker agents (`shikigami`) with optional isolated git worktrees, tracks tasks on a shared board, and opens read-only side threads for quick tangents. Harness permission prompts become approval cards, secret cards write tokens directly to mode-600 files without putting values into chat or model context, and interactive HTML or SVG outputs render inside sandboxed artifact cards.

Both the dispatcher and its shikigami have first-class support for Antigravity CLI (`agy`) and Claude Code, alongside Codex app-server, Mistral Vibe, and `dsh`. seimei also watches your own running terminal sessions so you can read their transcripts, send messages into them, adopt them as shikigami, or hand a shikigami back to a terminal on the machine.

The server compiles to a single fully static Linux binary (`musl`, single-arena `jemalloc` with immediate page decay and active purging, vendored OpenSSL) that runs around 30 MiB RSS live. The web UI is plain JS and CSS embedded in the binary with no frontend build step, paired with native Kotlin Android (`android/app`) and Wear OS (`android/wear`) apps. It includes an in-app server config editor, custom `[theme]` palettes (including OLED and Material You), per-harness usage and prompt-cache telemetry, context-biased dictation and voice calls, and opt-in plugins for the Linux desktop, Firefox/Chromium tabs, media players, GPU turn-taking, and Wear OS adb control.

Agents run as your Linux user under their harness's permission mode (`default` asks on cards). Claude Code sessions are denied seimei's secret files through `deny_paths`, and every tool call goes to `audit.jsonl`. Read [docs/security.md](docs/security.md) before enabling bypass mode.

## Install

You need Linux on x86_64 (systemd, OpenRC, or running `seimei serve` directly), at least one logged-in agent harness (Claude Code 2.1+, Antigravity CLI, Codex, or another ACP agent), and HTTPS in front of `127.0.0.1:8417` for phone access, passkeys, and push notifications ([docs/reach.md](docs/reach.md)).

Grab the signed release binary (`seimei-x86_64-linux` and `.minisig`, verified against `contrib/minisign.pub`) or build from source with Rust 1.86+:

```sh
cargo build --release -p seimei
seimei setup
```

`seimei setup` writes `~/.config/seimei/config.toml` (see [config.example.toml](config.example.toml)), sets your login password, and installs the user service. Open your configured HTTPS origin in a browser to log in, add a passkey, and turn on notifications. For Android or Wear OS, install `seimei.apk` from the release page and pair it with `seimei pair`. Release binaries update in place with `seimei update` after verifying the minisign signature.

## Commands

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

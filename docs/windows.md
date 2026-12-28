# Windows

seimei builds and runs on Windows x86_64. The server, the web page, the Android/Wear clients and the dispatcher/worker harnesses work; Linux-only features stay off.

## Build

Build on Windows with Rust 1.86 or later and a C compiler for your toolchain (`x86_64-pc-windows-gnu` with MinGW-w64, or MSVC).

```
cargo build --release -p seimei
target\release\seimei.exe
```

To cross-compile from Linux with the GNU target (needs `x86_64-w64-mingw32-gcc`):

```
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu -p seimei
target/x86_64-pc-windows-gnu/release/seimei.exe
```

openssl is vendored, so the C toolchain has to be on PATH. `x86_64-pc-windows-msvc` is not tested here.

## Setup

Put `seimei.exe` somewhere permanent, run `seimei.exe setup`, and answer the prompts as on Linux. State lives under `%USERPROFILE%\.local\share\seimei` and config at `%USERPROFILE%\.config\seimei\config.toml`.

The home lookup uses `HOME` when set, else `USERPROFILE`, and `XDG_*` variables still win when set. Files have no Unix mode bits on Windows; NTFS profile ACLs restrict them to your account and Administrators.

`seimei setup` does not install a service on Windows. Start `seimei.exe serve` at logon yourself via Task Scheduler ("At log on" -> Start a program -> `seimei.exe`, argument `serve`) or a Startup shortcut. `seimei update` cannot replace a running exe on Windows; rebuild and copy the binary in while no `seimei serve` is running.

HTTPS in front of `127.0.0.1:8417` works the same way as on Linux. Use Tailscale serve, a Cloudflare tunnel, or a local reverse proxy that passes the Host header unchanged; see [reach.md](reach.md).

## What works

Core server features, agent harnesses, HTTP MCP and three built-in plugins run natively on Windows.

- The server and the web page on `127.0.0.1:8417`: password login, passkeys, the event log, board, tasks, threads, secrets, artifacts, uploads, usage/cost and watches.
- The dispatcher and shikigami on Claude Code, an ACP agent (`[agents.<name>]`, such as `agy acp`) or Codex app-server. Child processes talk over piped stdin/stdout as on Unix.
- Built-in MCP tools (`seimei`, `shikigami`, and built-in plugins) over localhost HTTP at `http://127.0.0.1:<port>/_mcp/<plugin>` with per-session bearer tokens.
- Built-in plugins: browser (server side), watch and peers. The desktop, music and queue plugins are not built on Windows because they drive Linux window managers, MPRIS and the queue shim.
- The local dictation socket (`<state>/asr.sock`) binds a loopback TCP port and writes the port number to `asr.sock`. Because TCP has no file mode bits, seimei writes a per-boot bearer token to `<state>/asr.token` and requires `Authorization: Bearer <token>` on `/asr`, `/edit`, `/context` and `/status`.

## Security model on Windows

Local secrets (`asr.token`, MCP configs, and state files) rely on Windows profile ACLs instead of Unix `0600`/`0700` mode bits. Any process running as your Windows user or an Administrator can read them and call local endpoints; other non-admin accounts cannot.

## What is off on Windows

Features that rely on Unix domain sockets, peer credentials, POSIX signals, `/proc` or `libsqlite3.so` stay disabled on Windows.

- The local plugin socket (`plugins.sock`) is disabled on Windows because Windows lacks Unix `SO_PEERCRED` and `/proc` process trees for socket grant checks. Built-in MCP uses `/_mcp/<plugin>` over HTTP instead; stdio plugin fallback (`seimei plugin`), `seimei mcp` in external sessions and external linked plugin cards are unavailable.
- `seimei browser-host` (the browser extension's native-messaging host) is a stub; the extension's link is Unix-only for now.
- The kitty bridge, "Open on server" terminal takeover, adopting the user's own sessions and `/proc` lookups stay dormant. Sending messages to an external session by its pid is unavailable.
- `SIGUSR1`/`SIGUSR2` do not exist: the stop key and deploy handoff have no Windows equivalent. Stopping seimei ends it like a normal shutdown.
- Dynamic SQLite loading (`libsqlite3.so`) is off on Windows, so the Antigravity CLI WAL reader and `memory.db` FTS5 recall index stay unavailable. JSONL transcripts still work.
- Unix-only integration tests are `cfg(unix)`. Unit tests and the remaining crates compile for Windows via `cargo test --workspace --no-run --target x86_64-pc-windows-gnu`.

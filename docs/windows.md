# Windows

seimei builds and runs on Windows x86_64. The server, the web page, the Android/Wear clients and the dispatcher/worker harnesses work; a few extras that are tied to Linux stay off (below).

## Build

On Windows with Rust 1.86 or later and a C compiler for your toolchain (`x86_64-pc-windows-gnu` with MinGW-w64, or MSVC):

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

Put `seimei.exe` somewhere permanent, run `seimei.exe setup`, and answer the questions as on Linux. State lives under `%USERPROFILE%\.local\share\seimei` and the config at `%USERPROFILE%\.config\seimei\config.toml` — the same layout as Unix, rooted at the home folder (`HOME` when set, else `USERPROFILE`; `XDG_*` variables still win when set). Files have no mode bits on Windows; they live under the user's profile.

`seimei setup` does not install a service on Windows. Start `seimei.exe serve` at login yourself, for example with a Task Scheduler task at logon ("At log on" → Start a program → `seimei.exe`, argument `serve`) or a shortcut in the Startup folder. `seimei update` cannot replace a running exe on Windows; rebuild and copy the new binary in when no `seimei serve` is running.

HTTPS in front of `127.0.0.1:8417` works the same way as on Linux: use a Tailscale serve, a Cloudflare tunnel, or a reverse proxy on the same machine (it has to pass the Host header unchanged). See [reach.md](reach.md).

## What works

- The server and the web page on `127.0.0.1:8417`; password login, passkeys, the event log, board, tasks, threads, secrets, artifacts, uploads, usage/cost and watches.
- The dispatcher and shikigami on Claude Code, an ACP agent (`[agents.<name>]`, such as `agy acp`) or Codex app-server. Child processes talk over piped stdin/stdout as on Unix.
- Plugins: browser (server side), watch and peers. The desktop, music and queue plugins are not built on Windows: they drive Linux window managers, MPRIS and the claude-queue shim.
- Local sockets (the plugin socket, the session inbox sockets and the dictation socket) are loopback TCP listeners on Windows; the port is written to the socket path file, so anything that reads that file and connects to `127.0.0.1` reaches seimei. Unix socket clients do not.

## What is off on Windows

- `seimei browser-host` (the browser extension's native-messaging host) is a stub; the extension's link is Unix-only for now.
- The kitty bridge, "Open on server" terminal takeover, adopting the user's own Claude Code sessions and the `[sessions]`/`/proc` lookups stay dormant: Windows has no `/proc` or Unix session sockets. Sending messages to a session by its pid is unavailable.
- `SIGUSR1`/`SIGUSR2` do not exist: the stop key and the deploy handoff have no Windows equivalent. Stopping seimei ends it like a normal shutdown.
- The Antigravity CLI transcript database is read through `libsqlite3.so` on Unix; that reader is off on Windows, so only the JSONL transcripts are read.
- File mode checks (`0600`/`0700`) are Unix-only; on Windows they are skipped.

The Unix-only integration tests (`crates/seimei/tests/it`, `crates/core/tests/it/adopt.rs` and `voice.rs`, the plugin fixture tests) are `cfg(unix)`; unit tests and the rest of the workspace compile and run on Windows (`cargo test --workspace --no-run --target x86_64-pc-windows-gnu`).

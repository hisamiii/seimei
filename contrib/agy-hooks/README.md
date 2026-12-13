# Staged agy lifecycle hooks

This folder stages four fail-open lifecycle hooks for `agy` without touching `~/.gemini/config/hooks.json`. Every hook activates only when `SEIMEI_WORKER=1`, exits `0` with `{}` on error or outside worker sessions, adds zero tokens on clean edits, and never truncates `read_file`.

## Hooks included

The `hooks.json` file registers one hook group named `seimei-lifecycle` covering four events.

| Event | Matcher | Behavior |
|---|---|---|
| `SessionStart` | none | Injects repo root, dirty count, top-level dirs (max 30), and generic toolchain presence. |
| `PostToolUse` | `*` | Runs inline syntax checks (`py_compile`, `ruff E9,F63,F7,F82`, `node --check`, strict `json`, `toml`) and tracks edits, foreground verification attempts, and inspection streaks across all tools. |
| `PreInvocation` | none | Injects queued diagnostics once, edit doom-loop guards (6 and 12), and sequential inspection hints (4 and 8). |
| `Stop` | none | Blocks worker exit at most once if code files were edited after the last foreground verification attempt. |

## State storage

Per-conversation hook state is stored in `<artifactDirectoryPath>/scratch/.hook_state.json`. When `artifactDirectoryPath` is absent, hooks fall back to `~/.cache/agy-hooks/` with mode `0700`.

## Install and uninstall

Run `./install.sh` to copy the scripts beside `~/.gemini/config/hooks.json` and merge the `seimei-lifecycle` entry. Pass `--target PATH` to stage into a custom file instead.

Run `./uninstall.sh` to remove `seimei-lifecycle` and its copied scripts while leaving other hooks intact.

## Tests

Run `python3 -B contrib/agy-hooks/test_hooks.py` to execute unit, latency, worker-scoping, fail-open, and installer tests in a temporary directory.

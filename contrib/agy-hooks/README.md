# Staged agy lifecycle hooks

This folder stages five fail-open lifecycle hooks for `agy` without touching `~/.gemini/config/hooks.json`. Every hook exits `0` with `{}` on error, adds zero tokens on clean edits or normal turns, and stays silent on read-only or simple tasks.

## Hooks included

The `hooks.json` file registers one hook group named `seimei-lifecycle` covering five events.

| Event | Matcher | Behavior |
|---|---|---|
| `SessionStart` | none | Injects repo root, dirty count, top-level dirs (max 30), and toolchain presence. |
| `PreToolUse` | `read_file` | Caps range-less reads of code files over 350 lines or 12 KB to L1-L150 and queues an outline. |
| `PostToolUse` | `edit_file\|write_file`, `run_command\|read_file` | Runs inline syntax checks (`py_compile`, `ruff`, `node --check`, `json`, `toml`) and updates state. |
| `PreInvocation` | none | Injects queued diagnostics or outlines once, edit doom-loop guards (6 and 12), and batching hints (4 and 8). |
| `Stop` | none | Blocks exit at most once if code files were edited after the last passing check command. |

## Install and uninstall

Run `./install.sh` to copy the scripts beside `~/.gemini/config/hooks.json` and merge the `seimei-lifecycle` entry. Pass `--target PATH` to stage into a custom file instead.

Run `./uninstall.sh` to remove `seimei-lifecycle` and its copied scripts while leaving other hooks intact.

## Tests

Run `python3 contrib/agy-hooks/test_hooks.py` to execute unit, latency, end-to-end, fail-open, and installer tests in a temporary directory.

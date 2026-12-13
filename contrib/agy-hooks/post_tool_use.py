#!/usr/bin/env -S python3 -BS
"""PostToolUse hook: inline syntax/lint oracle and edit/verification state tracking."""

import json
import os
import re
import shutil
import subprocess
import sys
import tomllib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import common  # noqa: E402

RUFF_SELECT = "E9,F63,F7,F82"
CMD_TIMEOUT_S = 3.0
BACKGROUND_WAIT_MS_MAX = 500

INSPECT_TOOLS = frozenset({
    "read_file",
    "view_file",
    "grep_search",
    "find_by_name",
    "list_dir",
})

# Match common test, lint, syntax, and build verification invocations.
VERIFY_CMD_RE = re.compile(
    r"(?:^|[;&|]\s*|\s)("
    r"cargo\s+(?:test|check|clippy|build|nextest)\b"
    r"|pytest\b"
    r"|python3?\b"
    r"|bash\s+-n\b|sh\s+-n\b"
    r"|ruff\s+check\b"
    r"|mypy\b"
    r"|flake8\b"
    r"|node\s+(?:--test|--check)\b"
    r"|(?:npm|pnpm|yarn)\s+(?:test|run\s+(?:test|check|lint|build))\b"
    r"|vitest\b|jest\b|tsc\b"
    r"|go\s+(?:test|vet|build)\b"
    r"|make\b"
    r"|cmake\s+--build\b"
    r"|zig\b"
    r"|javac\b"
    r"|ctest\b|meson\s+test\b|ninja\s+test\b"
    r"|(?:\./)?gradlew?\s+(?:test|check|build)\b"
    r"|mvn\s+test\b"
    r"|(?:\./)?tests/live\.sh\b"
    r"|shellcheck\b"
    r"|lint\b"
    r")",
    re.IGNORECASE,
)


def is_jsonc_file(path):
    """Return True for JSONC files that allow comments or trailing commas."""
    base = os.path.basename(path).lower()
    if base.endswith(".jsonc"):
        return True
    if base in ("tsconfig.json", "jsconfig.json"):
        return True
    if base.endswith(".json") and (base.startswith("tsconfig.") or base.startswith("jsconfig.")):
        return True
    return False


def check_python(path, rel_path):
    """Run in-process Python syntax compilation plus ruff hard-error checks if available."""
    errors = []
    try:
        with open(path, "rb") as fh:
            source = fh.read()
        compile(source, rel_path, "exec")
    except SyntaxError as exc:
        line_no = exc.lineno or 1
        col_no = exc.offset or 1
        errors.append(f"{rel_path}:{line_no}:{col_no}: SyntaxError: {exc.msg}")
        return "\n".join(errors)
    except Exception:
        return None

    ruff = shutil.which("ruff")
    if ruff:
        try:
            proc = subprocess.run(
                [ruff, "check", "--select", RUFF_SELECT, "--output-format", "concise", "--no-fix", path],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                timeout=CMD_TIMEOUT_S,
                check=False,
            )
            if proc.returncode != 0:
                out = (proc.stdout or proc.stderr or "").strip()
                if out:
                    errors.append(out)
        except Exception:
            pass
    return "\n".join(errors) if errors else None


def check_js(path):
    """Run node --check on JavaScript files when node is installed."""
    node = shutil.which("node")
    if not node:
        return None
    try:
        proc = subprocess.run(
            [node, "--check", path],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            timeout=CMD_TIMEOUT_S,
            check=False,
        )
        if proc.returncode != 0:
            out = (proc.stderr or proc.stdout or "").strip()
            return out or f"node --check failed for {os.path.basename(path)}"
    except Exception:
        pass
    return None


def check_json(path, rel_path):
    """Validate strict JSON syntax in-process, skipping JSONC files."""
    if is_jsonc_file(path):
        return None
    try:
        with open(path, "r", encoding="utf-8") as fh:
            json.load(fh)
        return None
    except json.JSONDecodeError as exc:
        return f"{rel_path}:{exc.lineno}:{exc.colno}: JSONDecodeError: {exc.msg}"
    except Exception:
        return None


def check_toml(path, rel_path):
    """Validate TOML syntax in-process."""
    try:
        with open(path, "rb") as fh:
            tomllib.load(fh)
        return None
    except tomllib.TOMLDecodeError as exc:
        return f"{rel_path}: TOMLDecodeError: {exc}"
    except Exception:
        return None


def run_oracle(path, rel_path):
    """Run fast syntax/lint checks by file extension, returning concise diagnostics or None."""
    if not os.path.isfile(path):
        return None
    _, ext = os.path.splitext(path)
    ext = ext.lower()
    if ext == ".py":
        return check_python(path, rel_path)
    if ext in (".js", ".mjs", ".cjs"):
        return check_js(path)
    if ext == ".json":
        return check_json(path, rel_path)
    if ext == ".toml":
        return check_toml(path, rel_path)
    return None


def extract_command(args):
    """Extract the shell command string from run_command arguments."""
    if not isinstance(args, dict):
        return ""
    for key in ("CommandLine", "commandLine", "command", "cmd"):
        val = args.get(key)
        if isinstance(val, str) and val.strip():
            return val.strip()
    return ""


def is_background_command(args):
    """Return True when run_command starts a daemon or backgrounded process."""
    if not isinstance(args, dict):
        return False
    if args.get("IsDaemon") is True or args.get("isDaemon") is True:
        return True
    for key in ("WaitMsBeforeAsync", "waitMsBeforeAsync"):
        val = args.get(key)
        if isinstance(val, (int, float)) and not isinstance(val, bool) and val <= BACKGROUND_WAIT_MS_MAX:
            return True
    return False


def is_verify_command(cmd):
    """Return True when a shell command runs tests, builds, or lint checks."""
    return bool(cmd and VERIFY_CMD_RE.search(cmd))


def handle_edit(payload, args, had_error):
    """Update edit counts, verification flag, and syntax diagnostics after file edits."""
    raw_path = common.extract_tool_path(args)
    if not raw_path:
        return
    cwd = common.resolve_cwd(payload)
    path = common.resolve_path(raw_path, cwd)
    if not path:
        return
    rel_path = os.path.relpath(path, cwd) if cwd else os.path.basename(path)

    diagnostic = None
    if not had_error:
        raw_diag = run_oracle(path, rel_path)
        if raw_diag:
            diagnostic = common.truncate_lines(raw_diag)

    code_file = common.is_code_file(path)

    def _mutate(state):
        counts = state["editCounts"]
        counts[path] = int(counts.get(path, 0)) + 1
        state["turnHadEdit"] = True
        state["turnResetInspect"] = True
        state["inspectStreak"] = 0
        state["inspectWarned"] = []
        if code_file and not had_error:
            state["needsVerification"] = True
            edited = state["editedCodeFiles"]
            if path not in edited:
                edited.append(path)
        pending = [item for item in state["pendingDiagnostics"] if item.get("path") != path]
        if diagnostic:
            pending.append({"path": path, "relPath": rel_path, "summary": diagnostic})
        state["pendingDiagnostics"] = pending[-5:]

    common.update_state(payload, _mutate)


def handle_command(payload, args):
    """Track inspection commands and clear verification flag on foreground check attempts."""
    cmd = extract_command(args)
    verify = is_verify_command(cmd)
    background = is_background_command(args)

    def _mutate(state):
        state["turnToolCount"] = int(state.get("turnToolCount", 0)) + 1
        if verify:
            state["turnResetInspect"] = True
            state["inspectStreak"] = 0
            state["inspectWarned"] = []
            # Clear on attempted foreground verification (even if failing) so blocked reports are not trapped.
            if not background:
                state["needsVerification"] = False
                state["lastCheckCommand"] = cmd[:120]
        else:
            state["turnInspectTools"] = int(state.get("turnInspectTools", 0)) + 1

    common.update_state(payload, _mutate)


def handle_inspect_tool(payload):
    """Record a read or search tool call for sequential inspection streak tracking."""
    def _mutate(state):
        state["turnToolCount"] = int(state.get("turnToolCount", 0)) + 1
        state["turnInspectTools"] = int(state.get("turnInspectTools", 0)) + 1

    common.update_state(payload, _mutate)


def handle_other_tool(payload):
    """Reset inspection streaks when non-inspection tools run."""
    def _mutate(state):
        state["turnToolCount"] = int(state.get("turnToolCount", 0)) + 1
        state["turnResetInspect"] = True
        state["inspectStreak"] = 0
        state["inspectWarned"] = []

    common.update_state(payload, _mutate)


def main():
    if not common.is_worker():
        common.fail_open()

    payload = common.read_payload()
    if not payload:
        common.fail_open()

    tool_call = payload.get("toolCall")
    if not isinstance(tool_call, dict):
        common.fail_open()

    name = tool_call.get("name") or ""
    args = tool_call.get("args") or {}
    had_error = bool(payload.get("error"))

    if name in ("edit_file", "write_file"):
        handle_edit(payload, args, had_error)
    elif name == "run_command":
        handle_command(payload, args)
    elif name in INSPECT_TOOLS:
        handle_inspect_tool(payload)
    elif name:
        handle_other_tool(payload)

    # Always emit {} so PostToolUse never overwrites tool output or adds tokens on clean edits.
    common.emit({})


if __name__ == "__main__":
    try:
        main()
    except Exception:
        common.fail_open()

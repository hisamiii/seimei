"""Shared fail-open I/O and state helpers for staged agy lifecycle hooks."""

import fcntl
import json
import os
import re
import sys

CODE_EXTENSIONS = frozenset({
    ".rs",
    ".py",
    ".c",
    ".h",
    ".cc",
    ".cpp",
    ".hpp",
    ".kt",
    ".kts",
    ".java",
    ".js",
    ".mjs",
    ".cjs",
    ".ts",
    ".tsx",
    ".jsx",
    ".go",
    ".sh",
    ".bash",
    ".zsh",
    ".zig",
    ".loom",
})

MAX_DIAGNOSTIC_LINES = 9
MAX_DIAGNOSTIC_CHARS = 1200


def is_worker():
    """Return True only inside a seimei worker environment."""
    return os.environ.get("SEIMEI_WORKER") == "1"


def read_payload():
    """Read a JSON object from stdin, returning None on malformed input."""
    try:
        raw = sys.stdin.read()
        if not raw or not raw.strip():
            return None
        data = json.loads(raw)
        return data if isinstance(data, dict) else None
    except Exception:
        return None


def emit(obj):
    """Write a compact JSON object to stdout."""
    try:
        sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
        sys.stdout.flush()
    except Exception:
        pass


def fail_open():
    """Emit an empty JSON object and exit cleanly."""
    emit({})
    sys.exit(0)


def resolve_cwd(payload):
    """Return the agent working directory from a hook payload."""
    cwd = payload.get("cwd")
    if isinstance(cwd, str) and cwd and os.path.isdir(cwd):
        return cwd
    paths = payload.get("workspacePaths")
    if isinstance(paths, list):
        for entry in paths:
            if isinstance(entry, str) and entry and os.path.isdir(entry):
                return entry
    return None


def resolve_path(path_value, cwd):
    """Resolve a tool path argument against cwd."""
    if not isinstance(path_value, str) or not path_value.strip():
        return None
    expanded = os.path.expanduser(path_value.strip())
    if os.path.isabs(expanded):
        return os.path.normpath(expanded)
    if cwd:
        return os.path.normpath(os.path.join(cwd, expanded))
    return os.path.normpath(expanded)


def is_code_file(path):
    """Return True when path has a recognized source code extension."""
    _, ext = os.path.splitext(path)
    return ext.lower() in CODE_EXTENSIONS


def extract_tool_path(args):
    """Extract the target file path from tool call arguments."""
    if not isinstance(args, dict):
        return None
    for key in ("Path", "path", "TargetFile", "file_path", "filePath"):
        val = args.get(key)
        if isinstance(val, str) and val.strip():
            return val.strip()
    return None


def state_file_path(payload):
    """Return the scratch or user-private cache state file path."""
    artifact_dir = payload.get("artifactDirectoryPath")
    if isinstance(artifact_dir, str) and artifact_dir.strip():
        scratch_dir = os.path.join(artifact_dir.strip(), "scratch")
        return os.path.join(scratch_dir, ".hook_state.json"), False
    conv_id = str(payload.get("conversationId") or "default")
    safe_id = re.sub(r"[^A-Za-z0-9_.-]+", "_", conv_id)[:64] or "default"
    cache_dir = os.path.join(os.path.expanduser("~"), ".cache", "agy-hooks")
    return os.path.join(cache_dir, f"state-{safe_id}.json"), True


def default_conv_state():
    """Return a fresh per-conversation state dictionary."""
    return {
        "editCounts": {},
        "doomWarned": {},
        "pendingDiagnostics": [],
        "editedCodeFiles": [],
        "needsVerification": False,
        "lastCheckCommand": "",
        "inspectStreak": 0,
        "inspectWarned": [],
        "turnHadEdit": False,
        "turnResetInspect": False,
        "turnToolCount": 0,
        "turnInspectTools": 0,
    }


def _normalize_conv_state(raw):
    state = default_conv_state()
    if isinstance(raw, dict):
        for key in state:
            if key in raw and type(raw[key]) is type(state[key]):
                state[key] = raw[key]
    return state


def _ensure_parent_dir(parent, private_dir):
    if private_dir:
        os.makedirs(parent, mode=0o700, exist_ok=True)
        os.chmod(parent, 0o700)
    else:
        os.makedirs(parent, exist_ok=True)


def update_state(payload, mutator):
    """Atomically load, mutate, and persist per-conversation hook state."""
    path, private_dir = state_file_path(payload)
    conv_id = str(payload.get("conversationId") or "default")
    parent = os.path.dirname(path)
    _ensure_parent_dir(parent, private_dir)
    lock_path = path + ".lock"
    with open(lock_path, "a+", encoding="utf-8") as lock_fh:
        fcntl.flock(lock_fh.fileno(), fcntl.LOCK_EX)
        try:
            root = {}
            if os.path.isfile(path):
                try:
                    with open(path, "r", encoding="utf-8") as fh:
                        loaded = json.load(fh)
                    if isinstance(loaded, dict):
                        root = loaded
                except Exception:
                    root = {}
            conv_state = _normalize_conv_state(root.get(conv_id))
            result = mutator(conv_state)
            root[conv_id] = conv_state
            tmp_path = f"{path}.{os.getpid()}.tmp"
            with open(tmp_path, "w", encoding="utf-8") as fh:
                json.dump(root, fh, separators=(",", ":"))
            if private_dir:
                os.chmod(tmp_path, 0o600)
            os.replace(tmp_path, path)
            return result
        finally:
            fcntl.flock(lock_fh.fileno(), fcntl.LOCK_UN)


def load_state(payload):
    """Read per-conversation hook state without modifying disk."""
    path, _ = state_file_path(payload)
    conv_id = str(payload.get("conversationId") or "default")
    if not os.path.isfile(path):
        return default_conv_state()
    try:
        with open(path, "r", encoding="utf-8") as fh:
            root = json.load(fh)
        if isinstance(root, dict):
            return _normalize_conv_state(root.get(conv_id))
    except Exception:
        pass
    return default_conv_state()


def truncate_lines(text, max_lines=MAX_DIAGNOSTIC_LINES, max_chars=MAX_DIAGNOSTIC_CHARS):
    """Clamp diagnostic text to a bounded number of lines and characters."""
    lines = [line.rstrip() for line in text.splitlines() if line.strip()]
    if len(lines) > max_lines:
        omitted = len(lines) - (max_lines - 1)
        lines = lines[: max_lines - 1] + [f"... ({omitted} more lines)"]
    joined = "\n".join(lines)
    if len(joined) > max_chars:
        joined = joined[: max_chars - 3].rstrip() + "..."
    return joined

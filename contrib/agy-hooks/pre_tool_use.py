#!/usr/bin/env -S python3 -BS
"""PreToolUse hook on read_file: guard range-less reads of large code files."""

import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import common  # noqa: E402

LINE_THRESHOLD = 350
BYTE_THRESHOLD = 12 * 1024
DEFAULT_END_LINE = 150
MAX_OUTLINE_SYMBOLS = 40

# Match top-level or lightly indented declarations across common source languages.
SYMBOL_RE = re.compile(
    r"^(?:[ \t]{0,4})("
    r"(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?(?:const\s+)?(?:fn|struct|enum|trait|impl|mod|type)\s+[A-Za-z_][A-Za-z0-9_<>:]*"
    r"|(?:async\s+)?(?:def|class)\s+[A-Za-z_][A-Za-z0-9_]*"
    r"|(?:export\s+)?(?:default\s+)?(?:async\s+)?(?:function|class|interface|type)\s+[A-Za-z_][A-Za-z0-9_]*"
    r"|func\s+(?:\([^)]*\)\s+)?[A-Za-z_][A-Za-z0-9_]*"
    r"|(?:public|private|protected|internal|open|abstract|sealed|data|final|static|\s)*(?:class|interface|enum|object|fun|record)\s+[A-Za-z_][A-Za-z0-9_]*"
    r")"
)


def has_range_arg(args):
    """Return True when the caller supplied any line or byte window."""
    if not isinstance(args, dict):
        return False
    for key in ("StartLine", "EndLine", "startLine", "endLine", "ByteOffset", "byteOffset"):
        val = args.get(key)
        if val is not None and val != "" and val != 0:
            return True
    return False


def build_outline(lines, rel_path, total_lines, size_bytes):
    """Extract a compact symbol list with 1-based line numbers."""
    symbols = []
    for idx, line in enumerate(lines, start=1):
        match = SYMBOL_RE.match(line)
        if match:
            snippet = match.group(1).strip()
            snippet = re.sub(r"\s+", " ", snippet)
            if len(snippet) > 72:
                snippet = snippet[:69] + "..."
            symbols.append(f"L{idx}: {snippet}")
            if len(symbols) >= MAX_OUTLINE_SYMBOLS:
                break
    kb = size_bytes / 1024.0
    header = f"Code outline for {rel_path} ({total_lines} lines, {kb:.1f} KB; range-less read capped to L1-L{DEFAULT_END_LINE}):"
    if not symbols:
        return header + "\n(no top-level symbols detected; pass StartLine/EndLine to read later ranges)"
    return header + "\n" + "\n".join(symbols)


def main():
    payload = common.read_payload()
    if not payload:
        common.fail_open()

    tool_call = payload.get("toolCall")
    if not isinstance(tool_call, dict) or tool_call.get("name") != "read_file":
        common.fail_open()

    args = tool_call.get("args")
    if has_range_arg(args):
        common.fail_open()

    raw_path = common.extract_tool_path(args)
    if not raw_path:
        common.fail_open()

    cwd = common.resolve_cwd(payload)
    path = common.resolve_path(raw_path, cwd)
    if not path or not os.path.isfile(path):
        common.fail_open()

    if not common.is_code_file(path):
        common.fail_open()

    try:
        size_bytes = os.path.getsize(path)
        with open(path, "r", encoding="utf-8", errors="replace") as fh:
            lines = fh.readlines()
    except Exception:
        common.fail_open()

    total_lines = len(lines)
    if total_lines <= LINE_THRESHOLD and size_bytes <= BYTE_THRESHOLD:
        common.fail_open()

    rel_path = os.path.relpath(path, cwd) if cwd else os.path.basename(path)
    outline = build_outline(lines, rel_path, total_lines, size_bytes)

    def _queue_outline(state):
        pending = [item for item in state["pendingOutlines"] if item.get("path") != path]
        pending.append({"path": path, "outline": outline})
        state["pendingOutlines"] = pending[-3:]

    try:
        common.update_state(payload, _queue_outline)
    except Exception:
        pass

    common.emit({
        "decision": "allow",
        "overwrite": {"StartLine": 1, "EndLine": DEFAULT_END_LINE},
        "reason": f"Capped range-less read of {rel_path} ({total_lines} lines, {size_bytes / 1024.0:.1f} KB) to L1-L{DEFAULT_END_LINE}.",
    })


if __name__ == "__main__":
    try:
        main()
    except Exception:
        common.fail_open()

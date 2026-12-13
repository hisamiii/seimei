#!/usr/bin/env sh
# Install staged agy lifecycle hooks into hooks.json (default: ~/.gemini/config/hooks.json).
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
TARGET="${AGY_HOOKS_TARGET:-$HOME/.gemini/config/hooks.json}"

while [ "$#" -gt 0 ]; do
    case "$1" in
        --target)
            shift
            if [ "$#" -eq 0 ]; then
                echo "error: --target requires a path" >&2
                exit 2
            fi
            TARGET="$1"
            ;;
        -h|--help)
            echo "usage: $0 [--target PATH]"
            exit 0
            ;;
        *)
            echo "error: unknown option: $1" >&2
            exit 2
            ;;
    esac
    shift
done

TARGET_DIR=$(dirname -- "$TARGET")
DEST_SCRIPTS="$TARGET_DIR/agy-hooks"
mkdir -p -- "$DEST_SCRIPTS"

for f in common.py session_start.py pre_tool_use.py post_tool_use.py pre_invocation.py stop.py; do
    cp -f -- "$SCRIPT_DIR/$f" "$DEST_SCRIPTS/$f"
done
chmod 755 -- "$DEST_SCRIPTS/session_start.py" "$DEST_SCRIPTS/pre_tool_use.py" \
    "$DEST_SCRIPTS/post_tool_use.py" "$DEST_SCRIPTS/pre_invocation.py" "$DEST_SCRIPTS/stop.py"

python3 -S - "$SCRIPT_DIR/hooks.json" "$TARGET" <<'PY'
import json
import os
import sys

src_path, dst_path = sys.argv[1], sys.argv[2]

with open(src_path, "r", encoding="utf-8") as fh:
    staged = json.load(fh)


def rewrite_commands(node):
    if isinstance(node, dict):
        out = {}
        for k, v in node.items():
            if k == "command" and isinstance(v, str):
                out[k] = v.replace(" ./", " ./agy-hooks/")
            else:
                out[k] = rewrite_commands(v)
        return out
    if isinstance(node, list):
        return [rewrite_commands(item) for item in node]
    return node


merged = {}
if os.path.isfile(dst_path):
    with open(dst_path, "r", encoding="utf-8") as fh:
        existing = json.load(fh)
    if not isinstance(existing, dict):
        raise SystemExit(f"error: existing {dst_path} is not a JSON object")
    merged.update(existing)

merged.update(rewrite_commands(staged))

tmp_path = f"{dst_path}.{os.getpid()}.tmp"
with open(tmp_path, "w", encoding="utf-8") as fh:
    json.dump(merged, fh, indent=2)
    fh.write("\n")
os.replace(tmp_path, dst_path)
PY

echo "installed seimei-lifecycle hooks into $TARGET"

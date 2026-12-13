#!/usr/bin/env sh
# Remove seimei-lifecycle hooks from hooks.json while preserving any other hooks.
set -eu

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

if [ -f "$TARGET" ]; then
    python3 -S - "$TARGET" <<'PY'
import json
import os
import sys

dst_path = sys.argv[1]
with open(dst_path, "r", encoding="utf-8") as fh:
    data = json.load(fh)

if not isinstance(data, dict):
    raise SystemExit(f"error: existing {dst_path} is not a JSON object")

data.pop("seimei-lifecycle", None)
if not data:
    os.remove(dst_path)
else:
    tmp_path = f"{dst_path}.{os.getpid()}.tmp"
    with open(tmp_path, "w", encoding="utf-8") as fh:
        json.dump(data, fh, indent=2)
        fh.write("\n")
    os.replace(tmp_path, dst_path)
PY
fi

if [ -d "$DEST_SCRIPTS" ]; then
    rm -rf -- "$DEST_SCRIPTS"
fi

echo "removed seimei-lifecycle hooks from $TARGET"

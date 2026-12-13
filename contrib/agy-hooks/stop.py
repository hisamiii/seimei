#!/usr/bin/env -S python3 -BS
"""Stop hook: block worker exit at most once if code files were edited after the last check."""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import common  # noqa: E402


def main():
    if not common.is_worker():
        common.fail_open()

    payload = common.read_payload()
    if not payload:
        common.fail_open()

    # Never loop: continuationActive is true once Stop has already asked for a continuation this turn.
    if payload.get("continuationActive"):
        common.fail_open()

    # Only gate normal turn completions where no background task is still running.
    if payload.get("terminationReason") != "NO_TOOL_CALL":
        common.fail_open()
    if payload.get("fullyIdle") is False:
        common.fail_open()

    state = common.load_state(payload)
    edited_files = state.get("editedCodeFiles") or []
    if not state.get("needsVerification") or not edited_files:
        common.fail_open()

    names = [os.path.basename(p) for p in edited_files[-5:]]
    file_list = ", ".join(names)
    common.emit({
        "decision": "continue",
        "reason": (
            f"Code was edited after your last check command ({file_list}). "
            "Run the repo verification command and include a 'not exercised:' line before stopping."
        ),
    })


if __name__ == "__main__":
    try:
        main()
    except Exception:
        common.fail_open()

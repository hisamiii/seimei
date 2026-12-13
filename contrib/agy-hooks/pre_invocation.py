#!/usr/bin/env -S python3 -BS
"""PreInvocation hook: inject stored diagnostics, edit doom-loop guard, and batching hint."""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import common  # noqa: E402

DOOM_THRESHOLDS = (6, 12)
INSPECT_THRESHOLDS = (4, 8)


def main():
    payload = common.read_payload()
    if not payload:
        common.fail_open()

    inv_num = payload.get("invocationNum")
    if not isinstance(inv_num, int):
        inv_num = 0

    messages = []

    def _mutate(state):
        if inv_num == 0:
            state["inspectStreak"] = 0
            state["inspectWarned"] = []
            state["turnHadEdit"] = False
            state["turnToolCount"] = 0
            state["turnInspectTools"] = 0
        else:
            had_edit = bool(state.get("turnHadEdit"))
            tool_count = int(state.get("turnToolCount", 0))
            inspect_tools = int(state.get("turnInspectTools", 0))
            if had_edit or tool_count > 2:
                state["inspectStreak"] = 0
                state["inspectWarned"] = []
            elif inspect_tools > 0:
                state["inspectStreak"] = int(state.get("inspectStreak", 0)) + 1
            state["turnHadEdit"] = False
            state["turnToolCount"] = 0
            state["turnInspectTools"] = 0

        # Pop stored post-edit diagnostics once.
        diagnostics = state.get("pendingDiagnostics") or []
        if diagnostics:
            for item in diagnostics:
                rel_path = item.get("relPath") or os.path.basename(item.get("path", ""))
                summary = item.get("summary") or ""
                if summary:
                    messages.append(f"Post-edit check failed for {rel_path}:\n{summary}")
            state["pendingDiagnostics"] = []

        # Pop stored large-file outlines once.
        outlines = state.get("pendingOutlines") or []
        if outlines:
            for item in outlines:
                outline = item.get("outline") or ""
                if outline:
                    messages.append(outline)
            state["pendingOutlines"] = []

        # Fire same-file edit doom-loop guard once per threshold (6, 12).
        edit_counts = state.get("editCounts") or {}
        doom_warned = state.get("doomWarned") or {}
        for path, count in sorted(edit_counts.items()):
            warned = set(doom_warned.get(path) or [])
            triggered = None
            for threshold in DOOM_THRESHOLDS:
                if count >= threshold and threshold not in warned:
                    triggered = threshold
            if triggered is not None:
                for threshold in DOOM_THRESHOLDS:
                    if threshold <= triggered:
                        warned.add(threshold)
                doom_warned[path] = sorted(warned)
                label = os.path.basename(path)
                messages.append(
                    f"Loop guard: you edited {label} {count} times this session. "
                    "Stop incremental patching; state the failing invariant, inspect root cause from scratch, or report blocked."
                )
        state["doomWarned"] = doom_warned

        # Fire sequential inspection batching hint once per threshold (4, 8).
        streak = int(state.get("inspectStreak", 0))
        warned_streaks = set(state.get("inspectWarned") or [])
        triggered_streak = None
        for threshold in INSPECT_THRESHOLDS:
            if streak >= threshold and threshold not in warned_streaks:
                triggered_streak = threshold
        if triggered_streak is not None:
            for threshold in INSPECT_THRESHOLDS:
                if threshold <= triggered_streak:
                    warned_streaks.add(threshold)
            state["inspectWarned"] = sorted(warned_streaks)
            messages.append(
                f"{streak} sequential inspection turns: batch remaining multi-file or log queries into one "
                "python3 heredoc script and print only the distilled summary."
            )

    common.update_state(payload, _mutate)

    if not messages:
        common.emit({})
        return

    steps = [{"systemMessage": {"systemMessage": msg}} for msg in messages]
    common.emit({"injectSteps": steps})


if __name__ == "__main__":
    try:
        main()
    except Exception:
        common.fail_open()

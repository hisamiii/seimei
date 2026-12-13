#!/usr/bin/env -S python3 -BS
"""SessionStart hook: emit a compact workspace, git, and toolchain snapshot for workers."""

import os
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import common  # noqa: E402

MAX_TOP_ENTRIES = 30
TOOLCHAIN_BINS = ("cargo", "pytest", "ruff", "node")
GIT_TIMEOUT_S = 0.25


def find_git_root(start_dir):
    """Walk upward from start_dir for a .git directory or worktree pointer file."""
    cur = os.path.abspath(start_dir)
    while True:
        if os.path.exists(os.path.join(cur, ".git")):
            return cur
        parent = os.path.dirname(cur)
        if parent == cur:
            return None
        cur = parent


def find_bins(names):
    """Check PATH for executable binaries without importing shutil."""
    dirs = [d for d in os.environ.get("PATH", "").split(os.pathsep) if d]
    present = []
    missing = []
    for name in names:
        found = False
        for directory in dirs:
            candidate = os.path.join(directory, name)
            if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
                found = True
                break
        if found:
            present.append(name)
        else:
            missing.append(name)
    return present, missing


def count_git_dirty(repo_root):
    """Return the number of dirty entries from git status --porcelain, or None."""
    try:
        proc = subprocess.run(
            ["git", "status", "--porcelain"],
            cwd=repo_root,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=GIT_TIMEOUT_S,
            check=False,
        )
        if proc.returncode == 0:
            return sum(1 for line in proc.stdout.splitlines() if line.strip())
    except Exception:
        pass
    return None


def list_top_entries(root):
    """List up to MAX_TOP_ENTRIES top-level entries, directories first."""
    dirs = []
    files = []
    try:
        with os.scandir(root) as it:
            for entry in it:
                name = entry.name
                if name == ".git":
                    continue
                if entry.is_dir(follow_symlinks=False):
                    dirs.append(name + "/")
                else:
                    files.append(name)
    except Exception:
        return []
    dirs.sort()
    files.sort()
    combined = dirs + files
    if len(combined) > MAX_TOP_ENTRIES:
        extra = len(combined) - MAX_TOP_ENTRIES
        return combined[:MAX_TOP_ENTRIES] + [f"(+{extra} more)"]
    return combined


def main():
    if not common.is_worker():
        common.fail_open()

    payload = common.read_payload()
    if not payload:
        common.fail_open()

    cwd = common.resolve_cwd(payload)
    if not cwd:
        common.fail_open()

    git_root = find_git_root(cwd)
    repo_root = git_root or cwd

    if git_root:
        dirty = count_git_dirty(repo_root)
        git_part = f"git: dirty={'unknown' if dirty is None else dirty}"
    else:
        git_part = "git: none"

    entries = list_top_entries(repo_root)
    top_str = ", ".join(entries) if entries else "(empty)"

    present, missing = find_bins(TOOLCHAIN_BINS)
    tools_part = "tools: " + (", ".join(present) if present else "none")
    if missing:
        tools_part += " | missing: " + ", ".join(missing)

    snapshot = f"Workspace snapshot | root: {repo_root} | {git_part} | {tools_part} | top: {top_str}"
    common.emit({"injectSteps": [{"systemMessage": {"systemMessage": snapshot}}]})


if __name__ == "__main__":
    try:
        main()
    except Exception:
        common.fail_open()

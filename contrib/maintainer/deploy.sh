#!/bin/sh
# deploy.sh [rev]: move the production checkout to a commit (default main) and restart seimei once it is idle.
# Production never runs from the working tree, so half-finished edits cannot reach the phone. Tests set SEIMEI_APP, SEIMEI_STATE, SEIMEI_SERVICE and SEIMEI_DEPLOY_TEST (no installs).
# It runs detached (a transient unit under systemd, its own session under OpenRC), so its restart cannot cut it off, even when a shikigami started it.
# The caller follows it; the result also stays in $state/deploy/last.json, which seimei hands to whoever it resumes.
set -eu
# The detached half gets its unit's name as an argument: an environment variable would be inherited by whatever the restart starts.
inner=
if [ "${1:-}" = --unit ]; then
    inner=$2
    shift 2
fi
rev=${1:-main}
# This script's folder (contrib/maintainer); the checkout it belongs to is its git root.
here=$(dirname "$(readlink -f "$0")")
state=${SEIMEI_STATE:-$HOME/.local/share/seimei}
dir="$state/deploy"
mkdir -p "$dir"
systemd=
[ "$(cat /proc/1/comm 2>/dev/null)" = systemd ] && systemd=1

if [ -z "$inner" ]; then
    unit="seimei-deploy-$(date +%s)"
    set -- --setenv=PATH="$PATH"
    for v in SEIMEI_APP SEIMEI_STATE SEIMEI_SERVICE SEIMEI_DEPLOY_TEST SEIMEI_ALLOW_ROLLBACK; do
        eval "val=\${$v:-}"
        [ -n "$val" ] && set -- "$@" --setenv="$v=$val"
    done
    if [ -n "$systemd" ]; then
        env -u LD_PRELOAD systemd-run --user --collect --quiet --unit "$unit" "$@" "$here/deploy.sh" --unit "$unit" "$rev"
    else
        # No subreaper above it: it goes to init, out of reach of seimei's stop and the caller's process group.
        env -u LD_PRELOAD setsid -f "$here/deploy.sh" --unit "$unit" "$rev" </dev/null >/dev/null 2>&1
    fi
    echo "deploying $rev in $unit (log: $dir/$unit.log)"
    # Follow it: the log as it grows, then its result. If the restart ends this caller, the deploy goes on.
    exec python3 - "$dir" "$unit" <<'PY'
import json, sys, time
from pathlib import Path
d, unit = Path(sys.argv[1]), sys.argv[2]
log, at = d / f"{unit}.log", 0

def show():
    global at
    if log.exists():
        with open(log, "rb") as f:
            f.seek(at)
            chunk = f.read()
            at += len(chunk)
        sys.stdout.write(chunk.decode(errors="replace"))
        sys.stdout.flush()

while True:
    time.sleep(1)
    show()
    try:
        last = json.loads((d / "last.json").read_text())
    except (OSError, ValueError):
        continue
    if last.get("unit") == unit and last.get("state") != "running":
        show()
        if last["state"] == "failed":
            print(f"deploy failed at {last.get('step')}: {last.get('result', '')} (log: {log})")
            sys.exit(1)
        sys.exit(0)
PY
fi

# From here on: inside the deploy's own unit.
exec >>"$dir/$inner.log" 2>&1
status() {
    python3 - "$dir" "$inner" "$rev" "$@" <<'PY'
import json, os, sys, time
d, unit, rev, state, step = sys.argv[1:6]
result = sys.argv[6] if len(sys.argv) > 6 else ""
path = os.path.join(d, "last.json")
try:
    cur = json.load(open(path))
except (OSError, ValueError):
    cur = {}
if cur.get("unit") != unit:
    cur = {"unit": unit, "rev": rev, "started": time.time(), "log": os.path.join(d, unit + ".log")}
cur.update(state=state, step=step, updated=time.time())
if result:
    cur["result"] = result
if state != "running":
    cur["finished"] = time.time()
with open(path + ".tmp", "w") as f:
    json.dump(cur, f)
os.replace(path + ".tmp", path)
if state != "running":
    with open(os.path.join(d, "history.jsonl"), "a") as f:
        f.write(json.dumps(cur) + "\n")
    logs = sorted((n for n in os.listdir(d) if n.startswith("seimei-deploy-") and n.endswith(".log")),
                  key=lambda n: os.path.getmtime(os.path.join(d, n)))
    for n in logs[:-20]:
        os.unlink(os.path.join(d, n))
PY
}
step=checkout
trap 'rc=$?; [ "$rc" -eq 0 ] || status failed "$step" "exit $rc"' EXIT
status running checkout

app=${SEIMEI_APP:-$HOME/.local/share/seimei-app}
service=${SEIMEI_SERVICE:-seimei}
if [ -d "$app" ]; then
    # Refuse to drop commits currently running in production unless SEIMEI_ALLOW_ROLLBACK is set.
    if old=$(git -C "$app" rev-parse --short --verify HEAD 2>/dev/null) \
        && [ -z "${SEIMEI_ALLOW_ROLLBACK:-}" ] \
        && git -C "$app" rev-parse --verify -q "${rev}^{commit}" >/dev/null 2>&1 \
        && ! git -C "$app" merge-base --is-ancestor "$old" "$rev"; then
        msg="refusing to roll back $old to $rev; set SEIMEI_ALLOW_ROLLBACK=1 to override"
        echo "deploy: $msg" >&2
        trap - EXIT
        status failed checkout "$msg"
        exit 1
    fi
else
    git -C "$(git -C "$here" rev-parse --show-toplevel)" worktree add --detach "$app" "$rev"
fi
git -C "$app" checkout -q --detach "$rev"

if [ -z "${SEIMEI_DEPLOY_TEST:-}" ]; then
    step=build
    status running build
    # Its own target dir, so a build in the working tree never races this one.
    (cd "$app" && nice -n 19 cargo build -q --release --locked -p seimei)
    mkdir -p "$app/bin"
    cp "$app/target/release/seimei" "$app/bin/seimei.new"
    step=install
    status running install
    # Under OpenRC the user services live in /etc/user/init.d, outside this checkout.
    if [ -n "$systemd" ]; then
        units="$HOME/.config/systemd/user"
        cp --remove-destination "$app/contrib/maintainer/seimei.service" "$units/seimei.service"
        cp --remove-destination "$app/contrib/maintainer/seimei-tunnel.service" "$units/seimei-tunnel.service"
        systemctl --user daemon-reload
    fi
    # The browser's native-messaging host runs from the production checkout, listed where Firefox looks (~/.mozilla, or ~/.config/mozilla with XDG paths).
    # The user installs the extension once, from about:addons.
    cfg=${XDG_CONFIG_HOME:-$HOME/.config}
    python3 "$app/plugins/browser/extension/install.py" "$app/plugins/browser/extension" "$HOME/.local/share/seimei/seimei.xpi" \
        "$cfg/seimei/config.toml" "$HOME/.mozilla/native-messaging-hosts" "$cfg/mozilla/native-messaging-hosts" >/dev/null
    # The old name, for one release, until an installed copy that points at it is gone.
    ln -sfn seimei.xpi "$HOME/.local/share/seimei/seimei-waterfox.xpi"
    [ -z "$systemd" ] || systemctl --user reenable seimei.service seimei-tunnel.service 2>/dev/null
fi

# Wait up to 5 minutes for 20 quiet seconds, no open Approve/Deny card and no handoff being written, so no turn or held call is cut off.
# USR2 first: a dispatcher session its harness cannot resume writes a handoff for the next one.
step=wait
status running wait
python3 - "$state/events.jsonl" "${XDG_CONFIG_HOME:-$HOME/.config}/seimei/config.toml" <<'PY'
import json, os, re, signal, subprocess, sys, time, tomllib
log, cfg = sys.argv[1:3]
try:
    port = int(tomllib.load(open(cfg, "rb")).get("server", {}).get("port", 8417))
except (OSError, ValueError):
    port = 8417
held = re.search(r"pid=(\d+)", subprocess.run(["ss", "-ltnpH", f"sport = :{port}"], capture_output=True, text=True).stdout)
try:
    pid = int(held[1]) if held else 0
    caught = re.search(r"^SigCgt:\s*([0-9a-f]+)", open(f"/proc/{pid}/status").read(), re.M) if pid else None
    # Only a server that catches USR2: an older one would die of it.
    if caught and int(caught[1], 16) >> (signal.SIGUSR2 - 1) & 1:
        os.kill(pid, signal.SIGUSR2)
        time.sleep(2)
except OSError:
    pass
# The whole log, read on as it grows: a card asked long ago is still open, and a line half written stays for the next round.
pos, rest, last_t, cards, writing = 0, b"", None, set(), False
for _ in range(60):
    try:
        with open(log, "rb") as f:
            f.seek(pos)
            lines = (rest + f.read()).split(b"\n")
            pos = f.tell()
    except OSError:
        break
    rest = lines.pop()
    for i, line in enumerate(lines):
        if i < len(lines) - 1 and b'"approval' not in line and b'"handoff"' not in line:
            continue
        try:
            e = json.loads(line)
        except ValueError:
            continue
        last_t = e.get("t", last_t)
        if e.get("type") == "approval":
            cards.add(e.get("aid"))
        elif e.get("type") == "approval_done":
            cards.discard(e.get("aid"))
        if e.get("handoff"):
            writing = e["handoff"] == "start"
    if (last_t is None or time.time() - last_t > 20) and not cards and not writing:
        break
    time.sleep(5)
PY
step=restart
status running restart
if [ -e "$app/bin/seimei.new" ]; then
    mv -f "$app/bin/seimei.new" "$app/bin/seimei"
fi
if [ -n "$systemd" ]; then
    systemctl --user restart "$service"
else
    # Leave the shikigami's claude-queue cgroup first (setsid does not): a supervise-daemon started in there freezes with it during every bench.
    # The init script puts the server in a cgroup of its own; this covers an older script.
    cg=$(sed -n 's/^0:://p' /proc/$$/cgroup)
    top=
    while [ -n "$cg" ] && [ -O "/sys/fs/cgroup$cg" ]; do
        top=$cg
        cg=${cg%/*}
    done
    if [ -n "$top" ] && [ -z "${SEIMEI_DEPLOY_TEST:-}" ]; then
        { mkdir -p "/sys/fs/cgroup$top/seimei-ctl" && echo $$ >"/sys/fs/cgroup$top/seimei-ctl/cgroup.procs"; } 2>/dev/null ||
            echo "deploy: still in $(sed -n 's/^0:://p' /proc/$$/cgroup)"
    fi
    # rc-service hands its environment to the service, and this one may be a shikigami's shell: restart from the desktop session's, or a minimal one.
    # niri sets WAYLAND_DISPLAY and NIRI_SOCKET for what it starts, not in its own environment.
    # The oldest: the compositor itself, not a "niri msg" that just ended and is not reaped yet.
    niri=$(pgrep -o -u "$(id -u)" -x niri)
    if [ -n "$niri" ] && [ -r "/proc/$niri/environ" ]; then
        xargs -0 -a "/proc/$niri/environ" sh -c 'exec env -i "$@" ${WAYLAND_DISPLAY:+WAYLAND_DISPLAY=$WAYLAND_DISPLAY} \
            ${NIRI_SOCKET:+NIRI_SOCKET=$NIRI_SOCKET} rc-service --user "$0" restart' "$service"
    else
        env -i HOME="$HOME" USER="$USER" LOGNAME="$USER" PATH="$PATH" LANG="${LANG:-C.UTF-8}" \
            XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-}" \
            rc-service --user "$service" restart
    fi
fi
if [ -z "${SEIMEI_DEPLOY_TEST:-}" ]; then
    step=verify
    status running verify
    # Done only when the new server answers on its port as the service's own process, outside any claude-queue slice.
    # No server, or one started by hand, fails the deploy.
    if ! why=$(python3 - "$service" "$systemd" "${XDG_CONFIG_HOME:-$HOME/.config}/seimei/config.toml" <<'PY'
import os, re, subprocess, sys, time, tomllib, urllib.error, urllib.request
service, systemd, cfg = sys.argv[1:4]
try:
    port = int(tomllib.load(open(cfg, "rb")).get("server", {}).get("port", 8417))
except (OSError, ValueError):
    port = 8417

def run(*argv):
    return subprocess.run(argv, capture_output=True, text=True).stdout.strip()

def service_pid():
    if systemd:
        return int(run("systemctl", "--user", "show", "-p", "MainPID", "--value", service) or 0)
    sup = re.search(rf"^(\d+) supervise-daemon {re.escape(service)} ", run("pgrep", "-af", "supervise-daemon"), re.M)
    if not sup:
        return 0
    kids = open(f"/proc/{sup[1]}/task/{sup[1]}/children").read().split()
    return int(kids[0]) if kids else 0

def listener():
    m = re.search(r"pid=(\d+)", run("ss", "-ltnpH", f"sport = :{port}"))
    return int(m[1]) if m else 0

def answers():
    try:
        urllib.request.urlopen(f"http://127.0.0.1:{port}/", timeout=3).close()
    except urllib.error.HTTPError:
        pass
    except OSError:
        return False
    return True

def cgroup(pid):
    try:
        return open(f"/proc/{pid}/cgroup").read().strip().removeprefix("0::")
    except OSError:
        return "?"

for _ in range(60):
    pid, held = service_pid(), listener()
    if pid and held == pid and answers():
        if "/queue.slice/" in cgroup(pid):
            print(f"seimei (pid {pid}) runs in a claude-queue slice ({cgroup(pid)}) and freezes with it")
            sys.exit(1)
        print(f"seimei is up: pid {pid}, port {port}, cgroup {cgroup(pid)}")
        sys.exit(0)
    time.sleep(1)
who = run("ps", "-o", "pid=,ppid=,args=", "-p", str(held)) if held else "nothing"
print(f"no seimei of the service after 60 s: the service's process is {pid or 'missing'}, port {port} is held by {who}")
sys.exit(1)
PY
    ); then
        echo "deploy: FAILED: $why" >&2
        trap - EXIT
        status failed verify "$why"
        exit 1
    fi
    echo "$why"
fi
line="deployed $(git -C "$app" log --oneline -1)"
echo "$line"
status done restart "$line"

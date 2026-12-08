//! Linux `/proc` inspection and process-tree management.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

const PROC: &str = "/proc";

/// Parsed fields from `/proc/<pid>/stat` after the command name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub state: char,
    pub ppid: i64,
    pub start: u64,
}

/// Parent pid, state letter and start-time tick from `<root>/<pid>/stat`.
pub fn stat_in(root: &Path, pid: i64) -> Option<Stat> {
    let raw = std::fs::read_to_string(root.join(pid.to_string()).join("stat")).ok()?;
    // The command name inside parentheses may hold spaces or parentheses itself.
    let rest = raw.rsplit_once(')')?.1;
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let ppid = fields.next()?.parse::<i64>().ok()?;
    let start = fields.nth(17)?.parse::<u64>().ok()?;
    Some(Stat { state, ppid, start })
}

pub fn stat(pid: i64) -> Option<Stat> {
    stat_in(Path::new(PROC), pid)
}

/// Whether `pid` is still running (neither gone nor a zombie).
pub fn alive(pid: i64) -> bool {
    stat(pid).is_some_and(|s| s.state != 'Z' && s.state != 'X')
}

/// Whether `pid` is still the same living (non-zombie) process recorded with `start`.
pub fn alive_with_start_in(root: &Path, pid: i64, start: u64) -> bool {
    stat_in(root, pid).is_some_and(|s| s.start == start && s.state != 'Z' && s.state != 'X')
}

pub fn alive_with_start(pid: i64, start: u64) -> bool {
    alive_with_start_in(Path::new(PROC), pid, start)
}

/// Process short name from `/proc/<pid>/comm`.
pub fn comm(pid: i64) -> String {
    std::fs::read_to_string(format!("{PROC}/{pid}/comm")).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// NUL-separated arguments from `<root>/<pid>/cmdline`.
pub fn cmdline_in(root: &Path, pid: i64) -> Vec<String> {
    let raw = std::fs::read(root.join(pid.to_string()).join("cmdline")).unwrap_or_default();
    if raw.is_empty() {
        return vec![];
    }
    raw.split(|&b| b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

pub fn cmdline(pid: i64) -> Vec<String> {
    cmdline_in(Path::new(PROC), pid)
}

/// Arguments from `<root>/<pid>/cmdline` joined by spaces and trimmed.
pub fn cmdline_text_in(root: &Path, pid: i64) -> String {
    let raw = std::fs::read(root.join(pid.to_string()).join("cmdline")).unwrap_or_default();
    String::from_utf8_lossy(&raw).replace('\0', " ").trim().to_string()
}

pub fn cmdline_text(pid: i64) -> String {
    cmdline_text_in(Path::new(PROC), pid)
}

/// Environment map from `<root>/<pid>/environ`; None when the process cannot be read.
pub fn environ_in(root: &Path, pid: i64) -> Option<HashMap<String, String>> {
    let raw = std::fs::read(root.join(pid.to_string()).join("environ")).ok()?;
    let map = raw
        .split(|&b| b == 0)
        .filter_map(|kv| {
            let i = kv.iter().position(|&b| b == b'=')?;
            Some((String::from_utf8_lossy(&kv[..i]).into_owned(), String::from_utf8_lossy(&kv[i + 1..]).into_owned()))
        })
        .collect();
    Some(map)
}

pub fn environ(pid: i64) -> Option<HashMap<String, String>> {
    environ_in(Path::new(PROC), pid)
}

/// Value of one environment variable from `<root>/<pid>/environ`.
pub fn env_var_in(root: &Path, pid: i64, key: &str) -> Option<String> {
    let raw = std::fs::read(root.join(pid.to_string()).join("environ")).ok()?;
    let prefix = key.as_bytes();
    raw.split(|&b| b == 0).find_map(|kv| {
        let rest = kv.strip_prefix(prefix)?.strip_prefix(b"=")?;
        Some(String::from_utf8_lossy(rest).into_owned())
    })
}

pub fn env_var(pid: i64, key: &str) -> Option<String> {
    env_var_in(Path::new(PROC), pid, key)
}

/// Whether `<root>/<pid>/environ` contains an exact `KEY=VAL` entry.
pub fn env_has_in(root: &Path, pid: i64, entry: &[u8]) -> bool {
    std::fs::read(root.join(pid.to_string()).join("environ"))
        .is_ok_and(|raw| raw.split(|&b| b == 0).any(|v| v == entry))
}

/// Numeric pids currently present in `root`.
pub fn pids_in(root: &Path) -> Vec<i64> {
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i64>().ok())
        .collect()
}

pub fn pids() -> Vec<i64> {
    pids_in(Path::new(PROC))
}

/// Direct child pids of `pid`, read from each thread's `children` file.
pub fn children(pid: i64) -> Vec<i64> {
    let Ok(tasks) = std::fs::read_dir(format!("{PROC}/{pid}/task")) else { return vec![] };
    (tasks.flatten())
        .filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok())
        .flat_map(|c| c.split_whitespace().filter_map(|k| k.parse().ok()).collect::<Vec<i64>>())
        .collect()
}

/// Whether `pid` is `root` or runs under it (walking parent pids up to 64 hops).
pub fn descends_from(pid: i64, root: i64) -> bool {
    let mut p = pid;
    for _ in 0..64 {
        if p == root {
            return true;
        }
        match stat(p) {
            Some(s) if s.ppid > 1 => p = s.ppid,
            _ => return false,
        }
    }
    false
}

/// Expand `roots` with all of their living descendants in `proc_root`, returning `(pid, start)` pairs.
pub fn descendants_in(proc_root: &Path, roots: &[i64]) -> Vec<(i64, u64)> {
    let self_pid = i64::from(std::process::id());
    let mut kids_by_parent: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut starts: HashMap<i64, u64> = HashMap::new();
    for pid in pids_in(proc_root) {
        if pid <= 1 || pid == self_pid {
            continue;
        }
        if let Some(st) = stat_in(proc_root, pid)
            && st.state != 'Z'
            && st.state != 'X'
        {
            starts.insert(pid, st.start);
            kids_by_parent.entry(st.ppid).or_default().push(pid);
        }
    }
    let mut seen = HashSet::new();
    let mut stack: Vec<i64> = roots.iter().copied().filter(|&p| p > 1 && p != self_pid).collect();
    let mut out = vec![];
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        if let Some(&start) = starts.get(&pid) {
            out.push((pid, start));
            if let Some(kids) = kids_by_parent.get(&pid) {
                stack.extend(kids.iter().copied());
            }
        }
    }
    out
}

pub fn descendants(roots: &[i64]) -> Vec<(i64, u64)> {
    descendants_in(Path::new(PROC), roots)
}

/// Send signal `sig` to `pid`.
pub fn kill_pid(pid: i64, sig: i32) {
    // SAFETY: kill only delivers a signal to the given process id.
    unsafe {
        libc::kill(pid as i32, sig);
    }
}

/// Send SIGTERM to living tracked processes, wait up to `term_grace` (calling `rescan` to catch new children), then SIGKILL survivors.
pub fn terminate_tree_in(
    proc_root: &Path,
    initial: &[(i64, u64)],
    rescan: impl Fn() -> Vec<(i64, u64)>,
    term_grace: Duration,
    kill_wait: Duration,
) {
    let mut tracked: HashMap<i64, u64> = initial.iter().copied().collect();
    tracked.extend(rescan());
    let living = |map: &HashMap<i64, u64>| -> Vec<(i64, u64)> {
        map.iter().filter(|&(&p, &s)| alive_with_start_in(proc_root, p, s)).map(|(&p, &s)| (p, s)).collect()
    };
    let alive_now = living(&tracked);
    if alive_now.is_empty() {
        return;
    }
    for (pid, _) in &alive_now {
        kill_pid(*pid, libc::SIGTERM);
    }
    let deadline = Instant::now() + term_grace;
    while Instant::now() < deadline {
        tracked.extend(rescan());
        if living(&tracked).is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    tracked.extend(rescan());
    let stubborn = living(&tracked);
    if stubborn.is_empty() {
        return;
    }
    for (pid, _) in &stubborn {
        kill_pid(*pid, libc::SIGKILL);
    }
    let kill_deadline = Instant::now() + kill_wait;
    while Instant::now() < kill_deadline {
        if living(&tracked).is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn terminate_tree(
    initial: &[(i64, u64)],
    rescan: impl Fn() -> Vec<(i64, u64)>,
    term_grace: Duration,
    kill_wait: Duration,
) {
    terminate_tree_in(Path::new(PROC), initial, rescan, term_grace, kill_wait);
}

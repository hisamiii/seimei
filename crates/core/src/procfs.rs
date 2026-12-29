//! Linux `/proc` inspection and process-tree termination.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

const PROC: &str = "/proc";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub state: char,
    pub ppid: i64,
    pub start: u64,
}

pub fn stat_in(root: &Path, pid: i64) -> Option<Stat> {
    let raw = std::fs::read_to_string(root.join(pid.to_string()).join("stat")).ok()?;
    let mut f = raw.rsplit_once(')')?.1.split_whitespace();
    Some(Stat { state: f.next()?.chars().next()?, ppid: f.next()?.parse().ok()?, start: f.nth(17)?.parse().ok()? })
}

pub fn stat(pid: i64) -> Option<Stat> {
    stat_in(Path::new(PROC), pid)
}

pub fn alive(pid: i64) -> bool {
    stat(pid).is_some_and(|s| s.state != 'Z' && s.state != 'X')
}

pub fn alive_with_start_in(root: &Path, pid: i64, start: u64) -> bool {
    stat_in(root, pid).is_some_and(|s| s.start == start && s.state != 'Z' && s.state != 'X')
}

pub fn alive_with_start(pid: i64, start: u64) -> bool {
    alive_with_start_in(Path::new(PROC), pid, start)
}

pub fn comm(pid: i64) -> String {
    std::fs::read_to_string(format!("{PROC}/{pid}/comm")).map(|s| s.trim().into()).unwrap_or_default()
}

pub fn cmdline_in(root: &Path, pid: i64) -> Vec<String> {
    std::fs::read(root.join(pid.to_string()).join("cmdline"))
        .unwrap_or_default()
        .split(|&b| b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect()
}

pub fn cmdline(pid: i64) -> Vec<String> {
    cmdline_in(Path::new(PROC), pid)
}

pub fn cmdline_text_in(root: &Path, pid: i64) -> String {
    String::from_utf8_lossy(&std::fs::read(root.join(pid.to_string()).join("cmdline")).unwrap_or_default())
        .replace('\0', " ")
        .trim()
        .into()
}

pub fn cmdline_text(pid: i64) -> String {
    cmdline_text_in(Path::new(PROC), pid)
}

pub fn environ_in(root: &Path, pid: i64) -> Option<HashMap<String, String>> {
    let raw = std::fs::read(root.join(pid.to_string()).join("environ")).ok()?;
    Some(
        raw.split(|&b| b == 0)
            .filter_map(|kv| {
                let i = kv.iter().position(|&b| b == b'=')?;
                Some((
                    String::from_utf8_lossy(&kv[..i]).into_owned(),
                    String::from_utf8_lossy(&kv[i + 1..]).into_owned(),
                ))
            })
            .collect(),
    )
}

pub fn environ(pid: i64) -> Option<HashMap<String, String>> {
    environ_in(Path::new(PROC), pid)
}

pub fn env_var_in(root: &Path, pid: i64, key: &str) -> Option<String> {
    let raw = std::fs::read(root.join(pid.to_string()).join("environ")).ok()?;
    raw.split(|&b| b == 0)
        .find_map(|kv| Some(String::from_utf8_lossy(kv.strip_prefix(key.as_bytes())?.strip_prefix(b"=")?).into_owned()))
}

pub fn env_var(pid: i64, key: &str) -> Option<String> {
    env_var_in(Path::new(PROC), pid, key)
}

pub fn env_has_in(root: &Path, pid: i64, entry: &[u8]) -> bool {
    std::fs::read(root.join(pid.to_string()).join("environ"))
        .is_ok_and(|raw| raw.split(|&b| b == 0).any(|v| v == entry))
}

pub fn pids_in(root: &Path) -> Vec<i64> {
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect()
}

pub fn pids() -> Vec<i64> {
    pids_in(Path::new(PROC))
}

pub fn children(pid: i64) -> Vec<i64> {
    std::fs::read_dir(format!("{PROC}/{pid}/task"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok())
        .flat_map(|c| c.split_whitespace().filter_map(|k| k.parse().ok()).collect::<Vec<i64>>())
        .collect()
}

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

pub fn descendants_in(proc_root: &Path, roots: &[i64]) -> Vec<(i64, u64)> {
    let self_pid = i64::from(std::process::id());
    let (mut kids_by_parent, mut starts): (HashMap<i64, Vec<i64>>, HashMap<i64, u64>) = Default::default();
    for pid in pids_in(proc_root) {
        if pid > 1
            && pid != self_pid
            && let Some(st) = stat_in(proc_root, pid)
            && st.state != 'Z'
            && st.state != 'X'
        {
            starts.insert(pid, st.start);
            kids_by_parent.entry(st.ppid).or_default().push(pid);
        }
    }
    let (mut seen, mut stack, mut out) =
        (HashSet::new(), roots.iter().copied().filter(|&p| p > 1 && p != self_pid).collect::<Vec<_>>(), vec![]);
    while let Some(pid) = stack.pop() {
        if seen.insert(pid)
            && let Some(&start) = starts.get(&pid)
        {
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

pub fn kill_pid(pid: i64, sig: i32) {
    // SAFETY: kill only delivers a signal to the given pid.
    unsafe {
        libc::kill(pid as i32, sig);
    }
}

pub fn terminate_tree_in(
    proc_root: &Path,
    initial: &[(i64, u64)],
    rescan: impl Fn() -> Vec<(i64, u64)>,
    term_grace: Duration,
    kill_wait: Duration,
) {
    let mut tracked: HashMap<i64, u64> = initial.iter().copied().collect();
    tracked.extend(rescan());
    let living = |m: &HashMap<i64, u64>| -> Vec<(i64, u64)> {
        m.iter().filter(|&(&p, &s)| alive_with_start_in(proc_root, p, s)).map(|(&p, &s)| (p, s)).collect()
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
    while Instant::now() < kill_deadline && !living(&tracked).is_empty() {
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

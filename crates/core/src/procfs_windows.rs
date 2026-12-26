//! Windows process inspection: the parts of the `/proc` module the rest of seimei asks for.
//!
//! Windows has no `/proc` and no process trees to walk without Toolhelp APIs. Liveness and ending
//! a process are implemented through the Win32 process API; the tree inspection helpers
//! (cmdline, environ, children) return empty, so the features built on them — Claude Code session
//! discovery, adoption and session grants — stay dormant on Windows.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

#[cfg(windows)]
mod win {
    pub type Handle = *mut core::ffi::c_void;
    pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    pub const STILL_ACTIVE: u32 = 259;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        pub fn GetExitCodeProcess(h: Handle, code: *mut u32) -> i32;
        pub fn CloseHandle(h: Handle) -> i32;
    }

    /// Whether `pid` is a live process.
    pub fn alive(pid: i64) -> bool {
        if pid <= 0 || pid > u32::MAX as i64 {
            return false;
        }
        // SAFETY: plain Win32 calls on a handle we close right away.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
            if h.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == STILL_ACTIVE
        }
    }
}

/// Parsed fields from `/proc/<pid>/stat` after the command name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub state: char,
    pub ppid: i64,
    pub start: u64,
}

pub fn stat_in(_root: &Path, pid: i64) -> Option<Stat> {
    win::alive(pid).then_some(Stat { state: 'R', ppid: 0, start: 0 })
}

pub fn stat(pid: i64) -> Option<Stat> {
    stat_in(Path::new(""), pid)
}

/// Whether `pid` is still running.
pub fn alive(pid: i64) -> bool {
    win::alive(pid)
}

/// Whether `pid` is still the same living process recorded with `start`. Windows has no start
/// tick here, so any living process with that pid counts.
pub fn alive_with_start_in(root: &Path, pid: i64, _start: u64) -> bool {
    stat_in(root, pid).is_some()
}

pub fn alive_with_start(pid: i64, start: u64) -> bool {
    alive_with_start_in(Path::new(""), pid, start)
}

pub fn comm(_pid: i64) -> String {
    String::new()
}

pub fn cmdline_in(_root: &Path, _pid: i64) -> Vec<String> {
    vec![]
}

pub fn cmdline(pid: i64) -> Vec<String> {
    cmdline_in(Path::new(""), pid)
}

pub fn cmdline_text_in(_root: &Path, _pid: i64) -> String {
    String::new()
}

pub fn cmdline_text(pid: i64) -> String {
    cmdline_text_in(Path::new(""), pid)
}

pub fn environ_in(_root: &Path, _pid: i64) -> Option<HashMap<String, String>> {
    None
}

pub fn environ(pid: i64) -> Option<HashMap<String, String>> {
    environ_in(Path::new(""), pid)
}

pub fn env_var_in(root: &Path, pid: i64, _key: &str) -> Option<String> {
    environ_in(root, pid).map(|_| String::new())
}

pub fn env_var(pid: i64, key: &str) -> Option<String> {
    env_var_in(Path::new(""), pid, key)
}

pub fn env_has_in(_root: &Path, _pid: i64, _entry: &[u8]) -> bool {
    false
}

pub fn pids_in(_root: &Path) -> Vec<i64> {
    vec![]
}

pub fn pids() -> Vec<i64> {
    vec![]
}

pub fn children(_pid: i64) -> Vec<i64> {
    vec![]
}

pub fn descends_from(_pid: i64, _root: i64) -> bool {
    false
}

pub fn descendants_in(_proc_root: &Path, _roots: &[i64]) -> Vec<(i64, u64)> {
    vec![]
}

pub fn descendants(_roots: &[i64]) -> Vec<(i64, u64)> {
    vec![]
}

/// End `pid`; Windows has no signals, so every signal ends the process tree.
pub fn kill_pid(pid: i64, sig: i32) {
    crate::sys::kill(pid, sig);
}

/// End the tracked processes: Windows has no graceful signal, so each one is killed and waited on.
pub fn terminate_tree_in(
    _proc_root: &Path,
    initial: &[(i64, u64)],
    rescan: impl Fn() -> Vec<(i64, u64)>,
    _term_grace: Duration,
    kill_wait: Duration,
) {
    let mut tracked: HashMap<i64, u64> = initial.iter().copied().collect();
    tracked.extend(rescan());
    for (&pid, _) in tracked.iter() {
        crate::sys::kill(pid, crate::sys::SIGKILL);
    }
    let deadline = Instant::now() + kill_wait;
    while Instant::now() < deadline {
        tracked.extend(rescan());
        if tracked.keys().all(|&p| !alive(p)) {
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
    terminate_tree_in(Path::new(""), initial, rescan, term_grace, kill_wait);
}

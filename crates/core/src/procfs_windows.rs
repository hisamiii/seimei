//! Windows process inspection stub matching the Linux `/proc` interface.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

#[cfg(windows)]
mod win {
    pub type Handle = *mut core::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        pub fn GetExitCodeProcess(h: Handle, code: *mut u32) -> i32;
        pub fn CloseHandle(h: Handle) -> i32;
    }
    pub fn alive(pid: i64) -> bool {
        if pid <= 0 || pid > u32::MAX as i64 {
            return false;
        }
        // SAFETY: Win32 query on a handle closed immediately.
        unsafe {
            let h = OpenProcess(0x1000, 0, pid as u32);
            if h.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == 259
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub state: char,
    pub ppid: i64,
    pub start: u64,
}

pub fn stat_in(_: &Path, pid: i64) -> Option<Stat> {
    win::alive(pid).then_some(Stat { state: 'R', ppid: 0, start: 0 })
}
pub fn stat(pid: i64) -> Option<Stat> {
    stat_in(Path::new(""), pid)
}
pub fn alive(pid: i64) -> bool {
    win::alive(pid)
}
pub fn alive_with_start_in(root: &Path, pid: i64, _: u64) -> bool {
    stat_in(root, pid).is_some()
}
pub fn alive_with_start(pid: i64, start: u64) -> bool {
    alive_with_start_in(Path::new(""), pid, start)
}
pub fn comm(_: i64) -> String {
    String::new()
}
pub fn cmdline_in(_: &Path, _: i64) -> Vec<String> {
    vec![]
}
pub fn cmdline(_: i64) -> Vec<String> {
    vec![]
}
pub fn cmdline_text_in(_: &Path, _: i64) -> String {
    String::new()
}
pub fn cmdline_text(_: i64) -> String {
    String::new()
}
pub fn environ_in(_: &Path, _: i64) -> Option<HashMap<String, String>> {
    None
}
pub fn environ(_: i64) -> Option<HashMap<String, String>> {
    None
}
pub fn env_var_in(_: &Path, _: i64, _: &str) -> Option<String> {
    None
}
pub fn env_var(_: i64, _: &str) -> Option<String> {
    None
}
pub fn env_has_in(_: &Path, _: i64, _: &[u8]) -> bool {
    false
}
pub fn pids_in(_: &Path) -> Vec<i64> {
    vec![]
}
pub fn pids() -> Vec<i64> {
    vec![]
}
pub fn children(_: i64) -> Vec<i64> {
    vec![]
}
pub fn descends_from(_: i64, _: i64) -> bool {
    false
}
pub fn descendants_in(_: &Path, _: &[i64]) -> Vec<(i64, u64)> {
    vec![]
}
pub fn descendants(_: &[i64]) -> Vec<(i64, u64)> {
    vec![]
}
pub fn kill_pid(pid: i64, sig: i32) {
    crate::sys::kill(pid, sig);
}

pub fn terminate_tree_in(
    _: &Path,
    initial: &[(i64, u64)],
    rescan: impl Fn() -> Vec<(i64, u64)>,
    _: Duration,
    kill_wait: Duration,
) {
    let mut tracked: HashMap<i64, u64> = initial.iter().copied().collect();
    tracked.extend(rescan());
    for &pid in tracked.keys() {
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

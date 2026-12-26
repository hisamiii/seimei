//! Small OS shims: the numeric user id, signal names and ending a process.
//!
//! Unix sends real POSIX signals. Windows has no signals or process groups: every signal ends
//! the process (and its children) through `taskkill`.

#[cfg(unix)]
pub use libc::{SIGHUP, SIGINT, SIGKILL, SIGTERM};

#[cfg(not(unix))]
pub const SIGHUP: i32 = 1;
#[cfg(not(unix))]
pub const SIGINT: i32 = 2;
#[cfg(not(unix))]
pub const SIGKILL: i32 = 9;
#[cfg(not(unix))]
pub const SIGTERM: i32 = 15;

/// The user's numeric id; 0 on Windows, where there is no uid.
pub fn uid() -> u32 {
    #[cfg(unix)]
    {
        unsafe { libc::getuid() }
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Deliver `sig` to `pid`.
#[cfg(unix)]
pub fn kill(pid: i64, sig: i32) {
    // SAFETY: kill only delivers a signal to the given process id.
    unsafe {
        libc::kill(pid as i32, sig);
    }
}

/// Deliver `sig` to `pid`. Windows has no signals: the process tree ends instead.
#[cfg(not(unix))]
pub fn kill(pid: i64, _sig: i32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Kill the whole process group `pgid` on Unix (a negative pid); on Windows the group id is a pid.
pub fn kill_group(pgid: i64, sig: i32) {
    #[cfg(unix)]
    {
        // SAFETY: kill with a negative pid signals the process group.
        unsafe {
            libc::kill(-(pgid as i32), sig);
        }
    }
    #[cfg(not(unix))]
    {
        kill(pgid, sig);
    }
}

/// Spawn flags for a child that must outlive seimei in a session of its own.
/// No-op on Unix (the caller uses `setsid` in `pre_exec`); Windows detaches the console.
#[cfg(windows)]
pub fn detach_command(c: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
}

#[cfg(unix)]
pub fn detach_command(_c: &mut std::process::Command) {}

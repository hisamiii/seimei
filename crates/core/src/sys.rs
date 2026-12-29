#![allow(unsafe_code)]
//! Audited OS boundary: safe `rustix` wrappers plus the minimal unavoidable FFI (`pre_exec`, `uinput` ioctl, allocator trim/conf, Win32 process check).

#[cfg(unix)]
pub use libc::{O_NONBLOCK, SIGHUP, SIGINT, SIGKILL, SIGTERM};

#[cfg(not(unix))]
pub const SIGHUP: i32 = 1;
#[cfg(not(unix))]
pub const SIGINT: i32 = 2;
#[cfg(not(unix))]
pub const SIGKILL: i32 = 9;
#[cfg(not(unix))]
pub const SIGTERM: i32 = 15;

#[cfg(unix)]
fn signal(sig: i32) -> Option<rustix::process::Signal> {
    rustix::process::Signal::from_named_raw(sig)
}

/// The user's numeric id; 0 on Windows, where there is no uid.
pub fn uid() -> u32 {
    #[cfg(unix)]
    {
        rustix::process::getuid().as_raw()
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Deliver `sig` to `pid`.
#[cfg(unix)]
pub fn kill(pid: i64, sig: i32) {
    let _ = try_kill(pid, sig);
}

/// Deliver `sig` to `pid`, reporting `Ok(false)` when the process already exited (`ESRCH`).
#[cfg(unix)]
pub fn try_kill(pid: i64, sig: i32) -> Result<bool, std::io::Error> {
    let Some(p) = i32::try_from(pid).ok().and_then(rustix::process::Pid::from_raw) else {
        return Ok(false);
    };
    let Some(s) = signal(sig) else {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    };
    match rustix::process::kill_process(p, s) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::SRCH) => Ok(false),
        Err(e) => Err(e.into()),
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

/// Kill the whole process group `pgid` on Unix; on Windows the group id is a pid.
pub fn kill_group(pgid: i64, sig: i32) {
    #[cfg(unix)]
    if let (Some(p), Some(s)) = (i32::try_from(pgid).ok().and_then(rustix::process::Pid::from_raw), signal(sig)) {
        let _ = rustix::process::kill_process_group(p, s);
    }
    #[cfg(not(unix))]
    {
        kill(pgid, sig);
    }
}

/// Create a close-on-exec OS pipe.
#[cfg(unix)]
pub fn cloexec_pipe() -> std::io::Result<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)> {
    rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).map_err(Into::into)
}

/// Create a close-on-exec anonymous in-memory file (Linux `memfd_create`).
#[cfg(target_os = "linux")]
pub fn memfd_create(name: &std::ffi::CStr) -> std::io::Result<std::os::fd::OwnedFd> {
    rustix::fs::memfd_create(name, rustix::fs::MemfdFlags::CLOEXEC).map_err(Into::into)
}

/// Send `data` along with `fds` (`SCM_RIGHTS`) over a Unix stream socket in a single `sendmsg`.
#[cfg(unix)]
pub fn send_fds(
    sock: &std::os::unix::net::UnixStream,
    data: &[u8],
    fds: &[std::os::fd::BorrowedFd<'_>],
) -> std::io::Result<()> {
    let iov = [std::io::IoSlice::new(data)];
    let mut space = vec![std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(fds.len()))];
    let mut buf = rustix::net::SendAncillaryBuffer::new(&mut space);
    if !buf.push(rustix::net::SendAncillaryMessage::ScmRights(fds)) {
        return Err(std::io::Error::other("ancillary buffer too small"));
    }
    let n = rustix::net::sendmsg(sock, &iov, &mut buf, rustix::net::SendFlags::empty())?;
    if n == data.len() { Ok(()) } else { Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "short sendmsg")) }
}

/// Return `(CLOCK_BOOTTIME, CLOCK_MONOTONIC)` in seconds.
#[cfg(unix)]
pub fn boot_and_mono_clocks() -> (f64, f64) {
    let get = |id| {
        let t = rustix::time::clock_gettime(id);
        t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
    };
    (get(rustix::time::ClockId::Boottime), get(rustix::time::ClockId::Monotonic))
}

/// Read one line from stdin with terminal echo disabled when stdin is a TTY.
pub fn read_secret_line() -> String {
    let mut line = String::new();
    #[cfg(unix)]
    let restore = {
        let stdin = std::io::stdin();
        rustix::termios::tcgetattr(&stdin).ok().inspect(|term| {
            let mut quiet = term.clone();
            quiet.local_modes.remove(rustix::termios::LocalModes::ECHO);
            let _ = rustix::termios::tcsetattr(&stdin, rustix::termios::OptionalActions::Now, &quiet);
        })
    };
    let _ = std::io::stdin().read_line(&mut line);
    #[cfg(unix)]
    if let Some(term) = restore {
        let _ = rustix::termios::tcsetattr(std::io::stdin(), rustix::termios::OptionalActions::Now, &term);
        eprintln!();
    }
    line.trim_end_matches(['\n', '\r']).to_string()
}

/// Spawn flags for a child that must outlive seimei in a session of its own.
#[cfg(unix)]
pub fn detach_command(c: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `setsid` is async-signal-safe and detaches the child between fork and exec.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

/// Detach a child into its own session and lower its scheduling priority.
#[cfg(unix)]
pub fn detach_nice_command(c: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `setsid` and `nice` run between fork and exec on the detached child only.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            libc::nice(19);
            Ok(())
        });
    }
}

/// Spawn flags for a child that must outlive seimei in a session of its own.
#[cfg(windows)]
pub fn detach_command(c: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
}

#[cfg(windows)]
pub fn detach_nice_command(c: &mut std::process::Command) {
    detach_command(c);
}

/// Issue an integer-argument `uinput` ioctl on an open `/dev/uinput` descriptor.
#[cfg(unix)]
pub fn uinput_ioctl_int(f: &std::fs::File, req: u64, arg: u64) -> std::io::Result<()> {
    uinput_ioctl_raw(f, req, arg as libc::c_ulong)
}

/// Issue a buffer-pointer `uinput` ioctl on an open `/dev/uinput` descriptor.
#[cfg(unix)]
pub fn uinput_ioctl_buf(f: &std::fs::File, req: u64, buf: &[u8]) -> std::io::Result<()> {
    uinput_ioctl_raw(f, req, buf.as_ptr() as libc::c_ulong)
}

#[cfg(unix)]
fn uinput_ioctl_raw(f: &std::fs::File, req: u64, arg: libc::c_ulong) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: caller supplies a valid `/dev/uinput` file descriptor and request argument that outlives the ioctl.
    if unsafe { libc::ioctl(f.as_raw_fd(), req as _, arg) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Return unused glibc heap pages to the OS when running on Linux glibc.
pub fn malloc_trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: `malloc_trim` is provided by glibc on `target_env = "gnu"`.
        unsafe extern "C" {
            fn malloc_trim(pad: libc::size_t) -> libc::c_int;
        }
        // SAFETY: `malloc_trim(0)` is thread-safe in glibc and releases free top-of-heap pages.
        unsafe {
            malloc_trim(0);
        }
    }
}

#[cfg(all(target_os = "linux", feature = "jemalloc"))]
#[repr(transparent)]
struct MallocConf(*const std::ffi::c_char);

// SAFETY: `MALLOC_CONF` points to a `'static` NUL-terminated string literal.
#[cfg(all(target_os = "linux", feature = "jemalloc"))]
unsafe impl Sync for MallocConf {}

// SAFETY: exports jemalloc's configuration symbol read once during allocator initialization.
#[cfg(all(target_os = "linux", feature = "jemalloc"))]
#[used]
#[unsafe(export_name = "_rjem_malloc_conf")]
static MALLOC_CONF: MallocConf =
    MallocConf(c"narenas:1,dirty_decay_ms:0,muzzy_decay_ms:0,tcache:false,thp:never,background_thread:false".as_ptr());

/// Purge unused jemalloc dirty pages across all arenas.
#[cfg(all(target_os = "linux", feature = "jemalloc"))]
pub fn purge_jemalloc() {
    // SAFETY: `_rjem_mallctl` is linked via `tikv-jemallocator` when the `jemalloc` feature is enabled.
    unsafe extern "C" {
        fn _rjem_mallctl(
            name: *const std::ffi::c_char,
            oldp: *mut std::ffi::c_void,
            oldlenp: *mut libc::size_t,
            newp: *mut std::ffi::c_void,
            newlen: libc::size_t,
        ) -> libc::c_int;
    }
    // SAFETY: `arena.4096.purge` takes null old/new pointers and zero length per jemalloc's mallctl spec.
    unsafe {
        _rjem_mallctl(
            c"arena.4096.purge".as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        );
    }
}

/// Check whether `pid` is still running on Windows via `OpenProcess` + `GetExitCodeProcess`.
#[cfg(windows)]
pub fn win_alive(pid: i64) -> bool {
    type Handle = *mut core::ffi::c_void;
    // SAFETY: kernel32 process query functions have standard Win32 ABI.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn GetExitCodeProcess(h: Handle, code: *mut u32) -> i32;
        fn CloseHandle(h: Handle) -> i32;
    }
    if pid <= 0 || pid > u32::MAX as i64 {
        return false;
    }
    // SAFETY: handle is checked for null and closed before returning.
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

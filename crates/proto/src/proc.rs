//! The child process a client drives: spawn, the writer task that owns its stdin, shutdown.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Notify, mpsc};

/// After stdin closes, the process gets this long to finish before SIGTERM, and again before SIGKILL.
const GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sig {
    Term,
    Kill,
}

/// One child process in a process group of its own. Dropping it kills the group.
pub(crate) struct Proc {
    child: Option<Child>,
    pid: Option<u32>,
    /// Notified on close: the writer drops stdin, which tells the process to finish.
    stop: Arc<Notify>,
}

impl Proc {
    /// Start cmd with stdin and stdout piped; each line sent to the returned sender goes to its stdin.
    pub(crate) fn spawn(cmd: &mut Command) -> std::io::Result<(Proc, mpsc::UnboundedSender<String>, ChildStdout)> {
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).kill_on_drop(true);
        // Its own process group so stop signals reach child commands it spawned.
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (out, out_rx) = mpsc::unbounded_channel();
        let stop = Arc::new(Notify::new());
        tokio::spawn(write(stdin, out_rx, stop.clone()));
        Ok((Proc { pid: child.id(), child: Some(child), stop }, out, stdout))
    }

    /// Build and spawn a command with optional cwd, env removals, and env overrides.
    pub(crate) fn spawn_cmd(
        program: &Path,
        args: &[String],
        cwd: Option<&Path>,
        env_remove: &[String],
        env: &[(String, String)],
        extra_remove: &[&str],
        extra_env: &[(&str, &str)],
    ) -> std::io::Result<(Proc, mpsc::UnboundedSender<String>, ChildStdout)> {
        let mut cmd = Command::new(program);
        cmd.args(args);
        for k in env_remove {
            cmd.env_remove(k);
        }
        for k in extra_remove {
            cmd.env_remove(k);
        }
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        if let Some(dir) = cwd {
            cmd.current_dir(dir).env("PWD", dir);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        Self::spawn(&mut cmd)
    }

    pub(crate) fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Close stdin and give the process time to finish, then SIGTERM its process group, then SIGKILL.
    pub(crate) async fn close(&mut self) -> Option<ExitStatus> {
        self.stop.notify_one();
        // Keep child in self.child until reaped so a cancelled close still kills the group on Drop.
        let child = self.child.as_mut()?;
        let mut status = tokio::time::timeout(GRACE, child.wait()).await.ok().and_then(Result::ok);
        signal(self.pid, Sig::Term);
        if status.is_none() {
            status = tokio::time::timeout(GRACE, child.wait()).await.ok().and_then(Result::ok);
        }
        if status.is_none() {
            signal(self.pid, Sig::Kill);
            status = child.wait().await.ok();
        } else {
            #[cfg(unix)]
            if let Some(pid) = self.pid {
                // Leader exited on stdin EOF; escalate to SIGKILL if a group member trapped SIGTERM.
                for _ in 0..20 {
                    // SAFETY: signal 0 only probes whether the child's process group still has live members.
                    if unsafe { libc::killpg(pid as i32, 0) } != 0 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                if unsafe { libc::killpg(pid as i32, 0) } == 0 {
                    signal(self.pid, Sig::Kill);
                }
            }
        }
        self.child = None;
        status
    }
}

#[cfg(unix)]
fn signal(pid: Option<u32>, sig: Sig) {
    if let Some(pid) = pid {
        let s = match sig {
            Sig::Term => libc::SIGTERM,
            Sig::Kill => libc::SIGKILL,
        };
        // SAFETY: killpg only sends a signal to the child's own process group (process_group(0)).
        unsafe {
            libc::killpg(pid as i32, s);
        }
    }
}

#[cfg(windows)]
fn signal(pid: Option<u32>, sig: Sig) {
    if sig == Sig::Kill
        && let Some(pid) = pid
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.stop.notify_one();
        if self.child.is_some() {
            signal(self.pid, Sig::Kill);
        }
    }
}

async fn write(mut stdin: ChildStdin, mut rx: mpsc::UnboundedReceiver<String>, stop: Arc<Notify>) {
    let mut buf = Vec::with_capacity(4096);
    loop {
        let line = tokio::select! {
            _ = stop.notified() => break,
            line = rx.recv() => match line { Some(l) => l, None => break },
        };
        buf.clear();
        buf.extend_from_slice(line.as_bytes());
        buf.push(b'\n');
        while let Ok(more) = rx.try_recv() {
            buf.extend_from_slice(more.as_bytes());
            buf.push(b'\n');
            if buf.len() >= 64 * 1024 {
                break;
            }
        }
        if stdin.write_all(&buf).await.is_err() || stdin.flush().await.is_err() {
            break;
        }
        if buf.capacity() > 256 * 1024 {
            buf = Vec::with_capacity(4096);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Whether any process of the group is left, waiting up to 3 s for it to go.
    async fn group_alive(pid: u32) -> bool {
        for _ in 0..60 {
            // SAFETY: signal 0 only checks that the group exists.
            if unsafe { libc::killpg(pid as i32, 0) } != 0 {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        true
    }

    #[tokio::test]
    async fn a_clean_exit_ends_its_background_commands() {
        let (mut p, _tx, _out) = Proc::spawn(Command::new("sh").args(["-c", "sleep 30 & exec cat"])).unwrap();
        let pid = p.pid().unwrap();
        assert!(p.close().await.is_some_and(|s| s.success()));
        assert!(!group_alive(pid).await);
    }

    #[tokio::test]
    async fn a_clean_exit_kills_sigterm_ignoring_background_commands() {
        let (mut p, _tx, _out) =
            Proc::spawn(Command::new("sh").args(["-c", "(trap '' TERM; sleep 30) & exec cat"])).unwrap();
        let pid = p.pid().unwrap();
        assert!(p.close().await.is_some_and(|s| s.success()));
        assert!(!group_alive(pid).await);
    }

    #[tokio::test]
    async fn a_close_cut_short_still_kills_the_group() {
        let (mut p, _tx, _out) = Proc::spawn(Command::new("sh").args(["-c", "sleep 30 & sleep 30"])).unwrap();
        let pid = p.pid().unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(200), p.close()).await.is_err());
        drop(p);
        assert!(!group_alive(pid).await);
    }
}

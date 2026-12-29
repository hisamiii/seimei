//! Child process management in an isolated process group, with graceful stdin EOF -> SIGTERM -> SIGKILL reaping.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Notify, mpsc};

const GRACE: Duration = Duration::from_secs(5);

pub(crate) struct Proc {
    child: Option<Child>,
    pid: Option<u32>,
    stop: Arc<Notify>,
}

impl Proc {
    pub(crate) fn spawn(cmd: &mut Command) -> std::io::Result<(Self, mpsc::UnboundedSender<String>, ChildStdout)> {
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (out, rx) = mpsc::unbounded_channel();
        let stop = Arc::new(Notify::new());
        tokio::spawn(write_loop(stdin, rx, stop.clone()));
        Ok((Self { pid: child.id(), child: Some(child), stop }, out, stdout))
    }

    pub(crate) fn spawn_cmd(
        program: &Path,
        args: &[String],
        cwd: Option<&Path>,
        env_remove: &[String],
        env: &[(String, String)],
        extra_remove: &[&str],
        extra_env: &[(&str, &str)],
    ) -> std::io::Result<(Self, mpsc::UnboundedSender<String>, ChildStdout)> {
        let mut cmd = Command::new(program);
        cmd.args(args);
        for k in env_remove.iter().map(String::as_str).chain(extra_remove.iter().copied()) {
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

    pub(crate) async fn close(&mut self) -> Option<ExitStatus> {
        self.stop.notify_one();
        let child = self.child.as_mut()?;
        let mut status = tokio::time::timeout(GRACE, child.wait()).await.ok().and_then(Result::ok);
        signal(self.pid, false);
        if status.is_none() {
            status = tokio::time::timeout(GRACE, child.wait()).await.ok().and_then(Result::ok);
        }
        if status.is_none() {
            signal(self.pid, true);
            status = child.wait().await.ok();
        } else {
            #[cfg(unix)]
            if let Some(pid) = self.pid.and_then(|p| rustix::process::Pid::from_raw(p as i32)) {
                // Escalate to SIGKILL if a group member trapped SIGTERM after leader exited on EOF.
                for _ in 0..20 {
                    if rustix::process::test_kill_process_group(pid).is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                if rustix::process::test_kill_process_group(pid).is_ok() {
                    signal(self.pid, true);
                }
            }
        }
        self.child = None;
        status
    }
}

#[cfg(unix)]
fn signal(pid: Option<u32>, kill: bool) {
    if let Some(pid) = pid.and_then(|p| rustix::process::Pid::from_raw(p as i32)) {
        let sig = if kill { rustix::process::Signal::KILL } else { rustix::process::Signal::TERM };
        let _ = rustix::process::kill_process_group(pid, sig);
    }
}

#[cfg(windows)]
fn signal(pid: Option<u32>, kill: bool) {
    if kill && let Some(pid) = pid {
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
            signal(self.pid, true);
        }
    }
}

async fn write_loop(mut stdin: ChildStdin, mut rx: mpsc::UnboundedReceiver<String>, stop: Arc<Notify>) {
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

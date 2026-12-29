//! Shared JSON-line IPC and process helpers for plugins.
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}
impl Output {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
    pub fn err(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
    pub fn ok(self, what: &str) -> Result<Output, String> {
        if self.code == 0 {
            return Ok(self);
        }
        let e = self.err();
        Err(if e.trim().is_empty() { format!("{what} failed") } else { e.trim().to_string() })
    }
}
pub fn line(v: &Value) -> String {
    format!("{v}\n")
}
pub fn reply(line: &str) -> Option<(u64, Result<Value, String>)> {
    let msg: Value = serde_json::from_str(line).ok()?;
    let id = msg["id"].as_u64()?;
    let r = if msg["ok"] == true {
        Ok(msg.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(msg
            .get("error")
            .filter(|e| !e.is_null())
            .map_or("failed".into(), |e| e.as_str().map_or(e.to_string(), String::from)))
    };
    Some((id, r))
}
pub async fn request(path: &Path, req: &Value, timeout: Option<Duration>) -> Result<Value, String> {
    let fut = async {
        let (rd, mut wr) =
            crate::local::LocalStream::connect(path).await.map_err(|e| format!("connect: {e}"))?.into_split();
        wr.write_all(line(req).as_bytes()).await.map_err(|e| format!("write: {e}"))?;
        let mut rd = tokio::io::BufReader::new(rd);
        let mut out = String::new();
        rd.read_line(&mut out).await.map_err(|e| format!("read: {e}"))?;
        serde_json::from_str(&out).map_err(|e| format!("parse: {e}"))
    };
    match timeout {
        Some(d) => tokio::time::timeout(d, fut).await.map_err(|_| "timeout".to_string())?,
        None => fut.await,
    }
}
#[cfg(unix)]
pub fn request_blocking(path: &Path, req: &Value, timeout: Duration) -> Result<Value, String> {
    use std::io::{BufRead, BufReader, Write};
    let mut sock = std::os::unix::net::UnixStream::connect(path).map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(timeout)).ok();
    sock.write_all(line(req).as_bytes()).map_err(|e| e.to_string())?;
    let mut out = String::new();
    BufReader::new(sock).read_line(&mut out).map_err(|e| e.to_string())?;
    serde_json::from_str(&out).map_err(|e| e.to_string())
}
#[cfg(not(unix))]
pub fn request_blocking(_path: &Path, _req: &Value, _timeout: Duration) -> Result<Value, String> {
    Err("local sockets are not supported on Windows".into())
}
pub async fn request_tcp(addr: &str, req: &Value, timeout: Duration) -> Result<Value, String> {
    let fut = async {
        let conn = tokio::net::TcpStream::connect(addr).await.map_err(|e| format!("connect: {e}"))?;
        let (rd, mut wr) = conn.into_split();
        wr.write_all(line(req).as_bytes()).await.map_err(|e| format!("write: {e}"))?;
        let mut rd = tokio::io::BufReader::new(rd);
        let mut out = String::new();
        rd.read_line(&mut out).await.map_err(|e| format!("read: {e}"))?;
        if out.trim().is_empty() {
            return Err("empty".into());
        }
        serde_json::from_str(&out).map_err(|e| format!("parse: {e}"))
    };
    tokio::time::timeout(timeout, fut).await.map_err(|_| "timeout".to_string())?
}
#[cfg(unix)]
pub fn request_raw(path: &Path, bytes: &[u8], timeout: Duration) -> Result<Vec<u8>, String> {
    use std::io::{Read, Write};
    let mut s = std::os::unix::net::UnixStream::connect(path).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(timeout)).ok();
    s.write_all(bytes).map_err(|e| e.to_string())?;
    let mut buf = vec![];
    s.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}
#[cfg(not(unix))]
pub fn request_raw(_path: &Path, _bytes: &[u8], _timeout: Duration) -> Result<Vec<u8>, String> {
    Err("local sockets are not supported on Windows".into())
}
pub async fn run(argv: &[String], timeout: Duration) -> Result<Output, String> {
    let child = tokio::process::Command::new(&argv[0]).args(&argv[1..]).kill_on_drop(true).output();
    match tokio::time::timeout(timeout, child).await {
        Ok(Ok(o)) => Ok(Output { code: o.status.code().unwrap_or(-1), stdout: o.stdout, stderr: o.stderr }),
        Ok(Err(e)) => Err(format!("{}: {e}", argv[0])),
        Err(_) => Err(format!("{} timed out", argv[0])),
    }
}
pub fn exec(argv: &[&str], env: &[(String, String)], input: Option<&[u8]>, timeout: f64) -> Result<Output, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::Instant;
    let mut c = Command::new(argv[0]);
    c.args(&argv[1..]).envs(env.iter().map(|(k, v)| (k, v))).stdout(Stdio::piped()).stderr(Stdio::piped());
    c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = c.spawn().map_err(|e| format!("{}: {e}", argv[0]))?;
    if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
        let data = data.to_vec();
        std::thread::spawn(move || std::io::Write::write_all(&mut stdin, &data));
    }
    let pipe = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = vec![];
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = pipe(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err = pipe(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let end = Instant::now() + Duration::from_secs_f64(timeout);
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{} timed out", argv[0]));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    Ok(Output {
        code: status.code().unwrap_or(-1),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}
pub fn run_sync(
    argv: &[&str],
    env: &[(String, String)],
    input: Option<&[u8]>,
    timeout: f64,
) -> Result<Vec<u8>, String> {
    Ok(exec(argv, env, input, timeout)?.ok(argv[0])?.stdout)
}
pub fn spawn_detached(argv: &[String]) {
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        let argv = argv.to_vec();
        rt.spawn(async move {
            let _ = run(&argv, Duration::from_secs(20)).await;
        });
    } else {
        let _ = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}
pub fn runtime_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return d.into();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
        format!("/run/user/{uid}").into()
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir()
    }
}
#[cfg(unix)]
pub fn connect_retry(path: &Path, delay: Duration) -> std::os::unix::net::UnixStream {
    loop {
        if let Ok(s) = std::os::unix::net::UnixStream::connect(path) {
            return s;
        }
        std::thread::sleep(delay);
    }
}

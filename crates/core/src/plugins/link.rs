//! A unix socket that one local connector (the browser extension's host) connects to.
//!
//! Mode 600 in a 700 folder under the user's runtime dir; nothing of it is reachable through the tunnel.
//! Requests and answers are JSON lines: {"id", "op", "args"} out, {"id", "ok", "result" | "error"} back.
use super::ipc;
use seimei_proto::local::OwnedWriteHalf;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::oneshot;
type Pending = HashMap<u64, oneshot::Sender<Result<Value, String>>>;
pub fn runtime_path(name: &str, dev: bool) -> PathBuf {
    let run = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| {
        #[cfg(unix)]
        {
            ipc::runtime_dir()
        }
        #[cfg(not(unix))]
        {
            crate::util::data_dir().join("run")
        }
    });
    run.join("seimei").join(if dev { format!("{name}-dev.sock") } else { format!("{name}.sock") })
}
pub struct Link {
    name: &'static str,
    missing: &'static str,
    writer: tokio::sync::Mutex<Option<(u64, OwnedWriteHalf)>>,
    pending: Mutex<Pending>,
    conns: AtomicU64,
    ids: AtomicU64,
}
impl Link {
    pub fn new(name: &'static str, missing: &'static str) -> Link {
        Link {
            name,
            missing,
            writer: Default::default(),
            pending: Mutex::default(),
            conns: AtomicU64::new(0),
            ids: AtomicU64::new(0),
        }
    }
    pub async fn run(self: std::sync::Arc<Self>, path: PathBuf) {
        if let Err(e) = self.listen(&path).await {
            eprintln!("seimei: {} link {}: {e}", self.name, path.display());
        }
    }
    async fn listen(self: &std::sync::Arc<Self>, path: &Path) -> std::io::Result<()> {
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        crate::util::set_mode(dir, 0o700)?;
        let _ = std::fs::remove_file(path);
        let listener = seimei_proto::local::LocalListener::bind(path)?;
        crate::util::set_mode(path, 0o600)?;
        loop {
            let (sock, _) = listener.accept().await?;
            let conn = self.conns.fetch_add(1, Ordering::Relaxed);
            let (rd, wr) = sock.into_split();
            *self.writer.lock().await = Some((conn, wr));
            eprintln!("seimei: {} connected", self.name);
            let me = self.clone();
            tokio::spawn(async move { me.read(conn, rd).await });
        }
    }
    async fn read<R: tokio::io::AsyncRead + Unpin>(&self, conn: u64, rd: R) {
        let mut lines = tokio::io::BufReader::new(rd).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Some((id, r)) = ipc::reply(&line) else { continue };
            if let Some(tx) = self.pending.lock().unwrap().remove(&id) {
                let _ = tx.send(r);
            }
        }
        let mut w = self.writer.lock().await;
        if w.as_ref().is_some_and(|(c, _)| *c == conn) {
            *w = None;
            self.pending.lock().unwrap().clear();
        }
        eprintln!("seimei: {} disconnected", self.name);
    }
    pub fn connection(&self) -> u64 {
        self.conns.load(Ordering::Relaxed)
    }
    pub async fn connected(&self) -> bool {
        self.writer.lock().await.is_some()
    }
    pub async fn call(&self, op: &str, timeout: u64, args: Value) -> Result<Value, String> {
        let id = self.ids.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        {
            let mut w = self.writer.lock().await;
            let Some((_, wr)) = w.as_mut() else { return Err(self.missing.into()) };
            self.pending.lock().unwrap().insert(id, tx);
            if wr.write_all(ipc::line(&json!({"id": id, "op": op, "args": args})).as_bytes()).await.is_err() {
                self.pending.lock().unwrap().remove(&id);
                return Err(format!("{} went away", self.name));
            }
        }
        let got = tokio::time::timeout(Duration::from_secs(timeout), rx).await;
        self.pending.lock().unwrap().remove(&id);
        match got {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(format!("{} went away", self.name)),
            Err(_) => Err(format!("{} did not answer in time", self.name)),
        }
    }
}

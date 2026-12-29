//! The GPU turn: claude-queue's shim asks here before it opens a GPU or NPU device and waits for "grant".
use seimei_core::util::now;
use serde_json::{Value as V, json as j};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream, unix::OwnedWriteHalf},
    sync::Mutex as TM,
};
type S = String;
const LING: f64 = 3.0;
const KA: f64 = 30.0;
const DESK: [&str; 10] =
    ["firefox", "librewolf", "chrome", "chromium", "electron", "Xwayland", "kitty", "foot", "alacritty", "wezterm"];
pub fn runtime_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CLAUDE_QUEUE_DIR").filter(|d| !d.is_empty()) {
        return d.into();
    }
    let b = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    b.unwrap_or_else(|| format!("/tmp/claude-queue-{}", seimei_core::sys::uid()).into()).join("claude-queue")
}
pub fn sock() -> PathBuf {
    runtime_dir().join("cqd.sock")
}
pub fn proc_cgroup(pid: i32) -> S {
    let t = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    t.split_once("0::").map(|(_, r)| r.lines().next().unwrap_or("").to_string()).unwrap_or_default()
}
pub fn agent_of(cg: &str) -> S {
    let s = cg.split("/queue.slice/queue-").nth(1).unwrap_or("");
    let a: S = s.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    if a.is_empty() { "?".into() } else { a }
}
#[derive(Clone)]
pub struct Job {
    pub scope: S,
    pub agent: S,
    pub pid: i32,
    pub cmd: S,
    pub device: S,
    pub since: f64,
}
pub struct Holder {
    pub id: S,
    pub job: Job,
    c: HashSet<u64>,
    i: Option<f64>,
}
#[derive(Default)]
pub struct State {
    pub holder: Option<Holder>,
    pub waiters: VecDeque<(u64, Job)>,
    n: u64,
    o: Vec<(u64, S)>,
    k: f64,
}
impl State {
    pub fn acquire(&mut self, conn: u64, job: Job, at: f64) {
        if let Some(h) = self.holder.as_mut().filter(|h| h.job.scope == job.scope) {
            h.c.insert(conn);
            h.i = None;
            self.o.push((conn, format!("grant id={} class=batch", h.id)));
            return;
        }
        self.waiters.push_back((conn, job));
        self.o.push((conn, "hello".into()));
        self.a(at);
    }
    pub fn left(&mut self, conn: u64, at: f64) {
        self.waiters.retain(|(c, _)| *c != conn);
        if let Some(h) = self.holder.as_mut()
            && h.c.remove(&conn)
            && h.c.is_empty()
        {
            h.i = Some(at);
        }
        self.a(at);
    }
    pub fn tick(&mut self, at: f64) {
        self.a(at);
        if self.k == 0.0 {
            self.k = at;
        }
        if at - self.k >= KA {
            self.k = at;
            for (c, _) in &self.waiters {
                self.o.push((*c, "ka".into()));
            }
        }
    }
    fn a(&mut self, at: f64) {
        if self.holder.as_ref().is_some_and(|h| h.i.is_some_and(|t| at - t >= LING)) {
            self.holder = None;
        }
        if self.holder.is_none()
            && let Some((c, job)) = self.waiters.pop_front()
        {
            self.n += 1;
            let id = format!("L{}", self.n);
            self.o.push((c, format!("grant id={id} class=batch")));
            self.holder = Some(Holder { id, job, c: HashSet::from([c]), i: None });
        }
        let Some(h) = self.holder.as_mut() else { return };
        let m: Vec<u64> = self.waiters.iter().filter(|(_, j)| j.scope == h.job.scope).map(|(c, _)| *c).collect();
        self.waiters.retain(|(c, _)| !m.contains(c));
        for c in m {
            h.c.insert(c);
            h.i = None;
            self.o.push((c, format!("grant id={} class=batch", h.id)));
        }
    }
    pub fn drain(&mut self) -> Vec<(u64, S)> {
        std::mem::take(&mut self.o)
    }
    pub fn status(&self, at: f64) -> V {
        let js = |j: &Job| j!({"agent": j.agent, "pid": j.pid, "cmd": j.cmd, "device": j.device, "since": j.since});
        let holder = self.holder.as_ref().map(|h| {
            let mut v = js(&h.job);
            v["id"] = j!(h.id);
            v["ended"] = j!(h.c.is_empty());
            v
        });
        let waiters: Vec<V> = self.waiters.iter().map(|(_, j)| js(j)).collect();
        j!({"t": at, "holder": holder, "waiters": waiters})
    }
}
#[derive(Default)]
pub struct Gate {
    pub state: Mutex<State>,
    pub serving: AtomicBool,
    c: TM<HashMap<u64, OwnedWriteHalf>>,
    n: AtomicU64,
}
impl Gate {
    async fn w<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let (r, out) = {
            let mut st = self.state.lock().unwrap();
            let r = f(&mut st);
            (r, st.drain())
        };
        let mut cs = self.c.lock().await;
        for (c, l) in out {
            if let Some(w) = cs.get_mut(&c) {
                let _ = w.write_all(format!("{l}\n").as_bytes()).await;
            }
        }
        r
    }
    pub async fn run(self: Arc<Self>, path: PathBuf) {
        let l = loop {
            if UnixStream::connect(&path).await.is_err() {
                let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/")));
                let _ = std::fs::remove_file(&path);
                if let Ok(l) = UnixListener::bind(&path) {
                    self.serving.store(true, Ordering::Relaxed);
                    break l;
                }
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        };
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                me.w(|st| st.tick(now())).await;
            }
        });
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(self.clone().h(s));
        }
    }
    fn s(&self, id: &str) -> V {
        let scope = match &self.state.lock().unwrap().holder {
            Some(h) if h.id == id && h.job.scope.contains("/queue.slice/") => h.job.scope.clone(),
            _ => return j!({"error": format!("{id} does not hold the turn")}),
        };
        let procs = std::fs::read_to_string(format!("/sys/fs/cgroup{scope}/cgroup.procs")).unwrap_or_default();
        let pids: Vec<i32> = procs.lines().filter_map(|p| p.parse().ok()).collect();
        for p in &pids {
            seimei_core::procfs::kill_pid(*p as i64, seimei_core::sys::SIGTERM);
        }
        j!({"ok": true, "stopped": pids.len()})
    }
    async fn h(self: Arc<Self>, stream: UnixStream) {
        let peer = stream.peer_cred().ok().and_then(|c| c.pid());
        let (rd, mut wr) = stream.into_split();
        let mut rd = BufReader::new(rd);
        let mut first = S::new();
        if rd.read_line(&mut first).await.unwrap_or(0) == 0 {
            return;
        }
        if !first.starts_with("acquire") {
            let req: V = serde_json::from_str(&first).unwrap_or_default();
            let reply = match req["op"].as_str() {
                Some("status") => self.state.lock().unwrap().status(now()),
                Some("stop") => self.s(req["id"].as_str().unwrap_or("")),
                Some("ping") => j!({"ok": true}),
                _ => j!({"error": "seimei's queue knows status, stop and ping"}),
            };
            let _ = wr.write_all(format!("{reply}\n").as_bytes()).await;
            return;
        }
        let kv: HashMap<&str, &str> = first.split_whitespace().skip(1).filter_map(|x| x.split_once('=')).collect();
        let pid = peer.or_else(|| kv.get("pid").and_then(|p| p.parse().ok())).unwrap_or(0);
        let dev = kv.get("dev").unwrap_or(&"").to_string();
        let cg = proc_cgroup(pid);
        let out = !cg.contains("/queue.slice/");
        if out || (dev.contains("render") && DESK.contains(&seimei_core::procfs::comm(pid.into()).as_str())) {
            let why = if out { "outside" } else { "desktop" };
            let _ = wr.write_all(format!("pass reason={why}\n").as_bytes()).await;
            return;
        }
        let conn = self.n.fetch_add(1, Ordering::Relaxed) + 1;
        self.c.lock().await.insert(conn, wr);
        let cmd = seimei_core::procfs::cmdline_text(pid.into()).chars().take(200).collect();
        let job = Job { agent: agent_of(&cg), scope: cg, pid, cmd, device: dev, since: now() };
        self.w(|st| st.acquire(conn, job, now())).await;
        let mut line = S::new();
        while rd.read_line(&mut line).await.unwrap_or(0) > 0 && line.trim() != "release" {
            line.clear();
        }
        self.w(|st| st.left(conn, now())).await;
        self.c.lock().await.remove(&conn);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn job(s: &str) -> Job {
        Job { scope: s.into(), agent: "a".into(), pid: 1, cmd: "x".into(), device: "/dev/kfd".into(), since: 0.0 }
    }
    fn out<const N: usize>(st: &mut State, want: [(u64, &str); N]) {
        assert_eq!(st.drain(), want.map(|(c, l)| (c, l.to_string())));
    }
    #[test]
    fn state_machine() {
        let mut st = State::default();
        [(1, "s1"), (2, "s2"), (3, "s1")].map(|(c, s)| st.acquire(c, job(s), 0.0));
        out(&mut st, [(1, "hello"), (1, "grant id=L1 class=batch"), (2, "hello"), (3, "grant id=L1 class=batch")]);
        [(1, 10.0), (3, 10.0)].map(|(c, t)| st.left(c, t));
        st.tick(11.0);
        assert!(st.drain().is_empty());
        st.tick(13.0);
        out(&mut st, [(2, "grant id=L2 class=batch")]);
        assert_eq!(st.status(13.0)["holder"]["id"], "L2");
        let mut st = State::default();
        [(1, "s1"), (2, "s2"), (3, "s3")].map(|(c, s)| st.acquire(c, job(s), 0.0));
        [(2, 1.0), (1, 1.0)].map(|(c, t)| st.left(c, t));
        st.drain();
        st.tick(5.0);
        out(&mut st, [(3, "grant id=L2 class=batch")]);
        let mut st = State::default();
        [(1, "s1"), (2, "s2")].map(|(c, s)| st.acquire(c, job(s), 0.0));
        st.left(1, 5.0);
        st.acquire(4, job("s1"), 6.0);
        st.tick(20.0);
        assert_eq!(st.drain().last(), Some(&(4, "grant id=L1 class=batch".to_string())));
        assert_eq!(st.status(20.0)["waiters"].as_array().unwrap().len(), 1);
    }
}

//! Every agent session on the server, from the default harness registry/transcripts and external providers.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use regex::Regex;
use seimei_proto::BoxFuture;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::agy;
use crate::aliases::Aliases;
use crate::dsh_web;
use crate::events::EventLog;
use crate::paths::home;
use crate::procfs::{self, children};
use crate::terminal;
use crate::transcripts::{
    self, brief, input_of, project_of, prompt_text, rows_from, rows_since, summary, text_of, time_of, tool_results,
};
use crate::util::{as_text, chars, data_dir, mtime, now, read_json, read_tail, save_json, sha256_hex};
use crate::vibe;
use crate::workers::harness::{self, transcript, waiting_text};
use crate::workers::{Agent, Pool};

const TAIL: u64 = 4 << 20;
const TEXT: usize = 1500;
const RESULT: usize = 4000;
const FOLLOW: Duration = Duration::from_millis(250);

static ANSI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b(\[[0-9;:?]*[A-Za-z]|\][^\x07\x1b]*(\x07|\x1b\\)|[()][A-Z0-9])").unwrap());
static OURS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(seimei(-dev)?|shikigami .+)$").unwrap());
static DENIED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)hook (error|blocked|denied)|denied this tool|doesn't want to proceed|has been denied|blocked by")
        .unwrap()
});
static TASK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<task-notification>.*?<status>([^<]*)</status>.*?<summary>([^<]*)</summary>").unwrap()
});

pub type Own = HashMap<String, String>;
pub type Pending = (String, String, String, Value);
pub type Line = (String, bool, Option<String>);

#[derive(Clone)]
pub struct Live {
    pub name: String,
    pub pid: i64,
    pub session_id: String,
    pub status: String,
    pub since: f64,
    pub active: f64,
    pub cwd: String,
    pub kind: String,
    pub rec: Value,
    pub origin: String,
    pub origin_pid: i64,
    pub view_pid: i64,
}

impl Live {
    pub fn ids(&self) -> Vec<&str> {
        let mut out = vec![self.session_id.as_str()];
        out.extend(self.rec["sessionId"].as_str());
        if !self.origin.is_empty() {
            out.push(&self.origin);
        }
        out.into_iter().filter(|i| !i.is_empty()).collect()
    }

    pub fn moved(&self) -> bool {
        !self.origin.is_empty() && self.origin_pid > 0
    }
    pub fn elsewhere(&self) -> bool {
        self.screen_pid() != self.pid
    }
    pub fn is(&self, sid: &str) -> bool {
        !sid.is_empty() && self.ids().contains(&sid)
    }
    pub fn is_external(&self) -> bool {
        source_for(self).is_some()
    }
    pub fn app(&self) -> Option<&'static str> {
        source_for_kind(&self.kind).map(|s| s.app())
    }

    pub fn screen_pid(&self) -> i64 {
        if self.view_pid > 0 {
            self.view_pid
        } else if self.moved() {
            self.origin_pid
        } else {
            self.pid
        }
    }

    pub fn send_hint(&self, has_send_message: bool) -> String {
        match (source_for(self), has_send_message) {
            (Some(src), true) => {
                format!("message it with session_message, or SendMessage to uds:{}", as_text(&src.inbox_path(self)))
            }
            (Some(src), false) => {
                format!("message it with session_message (inbox uds:{})", as_text(&src.inbox_path(self)))
            }
            (None, true) => format!("SendMessage to {}", self.address()),
            (None, false) => format!("inbox {}", self.address()),
        }
    }

    pub fn pid_text(&self) -> String {
        source_for(self).map_or_else(|| format!("pid {}", self.pid), |s| s.pid_text(self))
    }

    pub fn address(&self) -> String {
        let sock = self.rec["messagingSocketPath"].as_str().filter(|p| !p.is_empty()).map(String::from);
        let uid = crate::sys::uid();
        format!("uds:{}", sock.unwrap_or_else(|| format!("/run/user/{uid}/cc-socks/{}.sock", self.pid)))
    }
}

pub struct SendOutcome {
    pub via: Option<&'static str>,
    pub note: Option<String>,
}
pub struct OpenCall {
    pub id: String,
    pub since: f64,
    pub ts: String,
    pub name: String,
    pub input: Value,
    pub what: String,
    pub is_ask: bool,
}

pub(crate) struct Timeline {
    pub events: Vec<Value>,
}

impl Timeline {
    pub fn new() -> Self {
        Self { events: Vec::new() }
    }
    pub fn push(&mut self, ev: Value) {
        self.events.push(ev);
    }
    pub fn user(&mut self, id: impl Into<Value>, text: String, t: f64, attachments: Option<Vec<Value>>) {
        let mut ev = json!({"id": id.into(), "type": "user", "text": text, "t": t});
        if let Some(files) = attachments.filter(|f| !f.is_empty()) {
            ev["attachments"] = json!(files);
        }
        self.events.push(ev);
    }
    pub fn msg(&mut self, id: impl Into<Value>, kind: &str, text: String, t: f64) {
        self.events.push(json!({"id": id.into(), "type": kind, "text": text, "t": t}));
    }
    pub fn tool(
        &mut self,
        id: impl Into<Value>,
        tool_id: impl Into<Value>,
        name: &str,
        input: &Value,
        sum: String,
        t: f64,
    ) {
        let mut ev =
            json!({"id": id.into(), "type": "tool", "name": name, "tool_id": tool_id.into(), "summary": sum, "t": t});
        if let Some(cmd) = transcripts::full_command(input, &sum) {
            ev["command"] = json!(cmd);
        }
        self.events.push(ev);
    }
    pub fn result(&mut self, id: impl Into<Value>, tool_id: impl Into<Value>, text: String, error: bool, t: f64) {
        self.events.push(json!({"id": id.into(), "type": "tool_result", "tool_id": tool_id.into(), "error": error, "text": text, "t": t}));
    }
    pub fn finish(mut self, next: u64, mut reset: bool, cap: usize) -> Value {
        if self.events.len() > cap {
            self.events.drain(..self.events.len() - cap);
            reset = true;
        }
        json!({"events": self.events, "next": next, "reset": reset})
    }
}

pub trait SessionSource: Sync {
    fn kind(&self) -> &'static str;
    fn app(&self) -> &'static str;
    fn key_band(&self) -> i64;
    fn owns_pid(&self, pid: i64) -> bool {
        in_key_band(self.key_band(), pid)
    }
    fn owns(&self, row: &Live) -> bool {
        row.kind == self.kind() && row.rec.get(self.kind()).is_some()
    }
    fn scan(&self, own: &Own) -> Vec<Live>;
    fn inbox_rows(&self, own: &Own) -> Vec<Live> {
        self.scan(own)
    }
    fn holder_pid(&self, _row: &Live) -> Option<i64> {
        None
    }
    fn pid_text(&self, row: &Live) -> String;
    fn inbox_path(&self, row: &Live) -> Value {
        row.rec[self.kind()]["inbox"].clone()
    }
    fn page_transport(&self, row: &Live) -> (Option<&'static str>, Value) {
        (None, row.rec["reach"].clone())
    }
    fn peek(&self, row: &Live, count: usize) -> Result<Value, String>;
    fn page(&self, row: &Live, from: Option<u64>) -> Result<(Value, Value), String>;
    fn send(&self, row: &Live, text: &str) -> BoxFuture<Result<SendOutcome, String>>;
    fn can_stop(&self, row: &Live) -> bool {
        row.rec["reach"].is_null()
    }
    fn stop(&self, _row: &Live) -> BoxFuture<Result<(), String>> {
        Box::pin(async { Err("This session cannot be interrupted from here.".into()) })
    }
    fn fingerprint(&self, row: &Live, tick: u64) -> Option<u64>;
    fn agent(&self, _agents: &BTreeMap<String, Agent>) -> Result<String, String> {
        Err(format!("a {} session cannot become a shikigami", self.app()))
    }
}

static SOURCES: [&'static dyn SessionSource; 3] = [&dsh_web::SOURCE, &vibe::SOURCE, &agy::SOURCE];

pub struct SessionPage {
    pub timeline: Value,
    pub ask: Value,
    pub doing: Value,
    pub live: Value,
    pub via: Option<&'static str>,
    pub reach: Value,
    pub stoppable: Option<bool>,
}

pub trait SessionProvider: Send + Sync {
    fn owns_pid(&self, pid: i64) -> bool;
    fn owns(&self, row: &Live) -> bool;
    fn find_user(&self, own: &Own, pid: i64) -> Option<Live>;
    fn fresh_info(&self, cached: Option<Value>, sess: &Live) -> Value;
    fn page(&self, sess: &Live, from: Option<u64>) -> Result<SessionPage, String>;
    fn stop(&self, sess: &Live) -> BoxFuture<Result<(), String>>;
    fn send(&self, sess: &Live, text: &str, mode: &str) -> BoxFuture<Result<SendOutcome, String>>;
}

struct ExternalProvider(&'static dyn SessionSource);

impl SessionProvider for ExternalProvider {
    fn owns_pid(&self, pid: i64) -> bool {
        self.0.owns_pid(pid)
    }
    fn owns(&self, row: &Live) -> bool {
        self.0.owns(row)
    }
    fn find_user(&self, own: &Own, pid: i64) -> Option<Live> {
        self.0.scan(own).into_iter().find(|x| x.pid == pid)
    }
    fn fresh_info(&self, cached: Option<Value>, sess: &Live) -> Value {
        let mut row = outside_row(sess, cached.as_ref().map_or(Value::Null, |r| r["project"].clone()));
        if let Some(c) = cached {
            (row["archived"], row["adoptable"]) = (c["archived"].clone(), c["adoptable"].clone());
        }
        row["session_id"] = json!(sess.session_id);
        row
    }
    fn page(&self, sess: &Live, from: Option<u64>) -> Result<SessionPage, String> {
        let ((via, reach), (timeline, open)) = (self.0.page_transport(sess), self.0.page(sess, from)?);
        Ok(SessionPage {
            timeline,
            ask: open["ask"].clone(),
            doing: open["doing"].clone(),
            live: Value::Null,
            via,
            reach,
            stoppable: None,
        })
    }
    fn stop(&self, sess: &Live) -> BoxFuture<Result<(), String>> {
        self.0.stop(sess)
    }
    fn send(&self, sess: &Live, text: &str, _mode: &str) -> BoxFuture<Result<SendOutcome, String>> {
        self.0.send(sess, text)
    }
}

struct BuiltinProvider;

impl SessionProvider for BuiltinProvider {
    fn owns_pid(&self, pid: i64) -> bool {
        source_for_pid(pid).is_none()
    }
    fn owns(&self, row: &Live) -> bool {
        !row.is_external()
    }
    fn find_user(&self, own: &Own, pid: i64) -> Option<Live> {
        live(own).into_iter().find(|x| x.pid == pid && !hidden(x, own))
    }
    fn fresh_info(&self, cached: Option<Value>, sess: &Live) -> Value {
        let mut row = cached.unwrap_or_else(|| json!({"pid": sess.pid}));
        for (k, v) in [
            ("pid", json!(sess.pid)),
            ("name", json!(sess.name)),
            ("status", json!(sess.rec["status"].as_str().unwrap_or(&sess.status))),
            ("waiting_for", sess.rec["waitingFor"].clone()),
            ("waiting_text", json!(waiting_text(sess.rec["waitingFor"].as_str()))),
            ("since", json!(sess.since)),
            ("active", json!(sess.active)),
            ("cwd", json!(sess.cwd)),
            ("kind", json!(sess.kind)),
            ("session_id", json!(sess.session_id)),
        ] {
            row[k] = v;
        }
        row
    }
    fn page(&self, sess: &Live, from: Option<u64>) -> Result<SessionPage, String> {
        let spid = sess.screen_pid();
        let (tl, b) = match transcript_of(&sess.rec) {
            Some(p) => (timeline(&p, from, 400), brief(&p).map_err(|e| e.to_string())?),
            None => (json!({"events": [], "next": 0}), json!({"ask": null, "doing": null})),
        };
        let ask = if b["ask"].is_null() { screen_ask(&sess.rec, spid) } else { Some(b["ask"].clone()) };
        let live_out = (b["doing"]["tool"] == "Bash")
            .then(|| json!({"tool_id": b["doing"]["tool_id"], "output": running_output(spid, 4)}));
        let reach = terminal::reachable(spid);
        let via = if reach.is_none() {
            Some("terminal")
        } else if harness::job_reachable(&sess.rec) {
            Some("job")
        } else if harness::inbox(&sess.rec, &sess.address()).is_some() {
            Some("seimei")
        } else {
            None
        };
        Ok(SessionPage {
            timeline: tl,
            ask: json!(ask),
            doing: b["doing"].clone(),
            live: json!(live_out),
            via,
            reach: json!(reach),
            stoppable: Some(reach.is_none() && (sess.rec["kind"] != "bg" || sess.elsewhere())),
        })
    }
    fn stop(&self, sess: &Live) -> BoxFuture<Result<(), String>> {
        let (spid, elsewhere, name, is_bg) =
            (sess.screen_pid(), sess.elsewhere(), sess.name.clone(), sess.rec["kind"] == "bg");
        Box::pin(async move {
            if is_bg && !elsewhere {
                return Err("Cannot interrupt a background session without an open terminal.".into());
            }
            terminal::interrupt(spid, elsewhere.then_some(name.as_str())).await
        })
    }
    fn send(&self, sess: &Live, text: &str, mode: &str) -> BoxFuture<Result<SendOutcome, String>> {
        let (rec, addr, pid, elsewhere, name) =
            (sess.rec.clone(), sess.address(), sess.screen_pid(), sess.elsewhere(), sess.name.clone());
        let (text, mode) = (text.to_string(), mode.to_string());
        Box::pin(async move {
            let named = name.clone();
            let typed = tokio::task::spawn_blocking(move || {
                terminal::reachable(pid).is_none() && (!elsewhere || terminal::shows(pid, &named))
            })
            .await
            .unwrap_or(false);
            let mut job_err = None;
            if !typed {
                match harness::reply_to_job(&rec, &text).await {
                    Ok(()) => return Ok(SendOutcome { via: Some("job"), note: None }),
                    Err(e) if harness::job_reachable(&rec) => job_err = Some(e),
                    Err(_) => {}
                }
                if let Some(inbox) = harness::inbox(&rec, &addr) {
                    return match harness::relay(&inbox, &mode, &text).await {
                        Ok(harness::Delivery::Inbox) => Ok(SendOutcome { via: Some("seimei"), note: None }),
                        Ok(harness::Delivery::Held(_)) => {
                            Ok(SendOutcome { via: Some("seimei"), note: Some(harness::held_note(&rec)) })
                        }
                        Ok(harness::Delivery::Refused(why)) => Err(why),
                        Err(e) => Err(format!("Could not deliver message to inbox: {e}")),
                    };
                }
                if let Some(e) = job_err {
                    return Err(format!("Could not deliver message to background job: {e}"));
                }
            }
            terminal::type_message(pid, &text, elsewhere.then_some(name.as_str())).await?;
            Ok(SendOutcome { via: None, note: None })
        })
    }
}

pub struct SessionRegistry {
    providers: Vec<Box<dyn SessionProvider>>,
}

impl SessionRegistry {
    pub fn for_pid(&self, pid: i64) -> &dyn SessionProvider {
        self.providers.iter().find(|p| p.owns_pid(pid)).map(AsRef::as_ref).unwrap_or(self.providers[0].as_ref())
    }
    pub fn for_row(&self, row: &Live) -> &dyn SessionProvider {
        self.providers.iter().find(|p| p.owns(row)).map(AsRef::as_ref).unwrap_or(self.providers[0].as_ref())
    }
    pub fn find_user(&self, own: &Own, pid: i64) -> Option<Live> {
        self.for_pid(pid).find_user(own, pid)
    }
}

static REGISTRY: LazyLock<SessionRegistry> = LazyLock::new(|| {
    let mut providers: Vec<Box<dyn SessionProvider>> = vec![Box::new(BuiltinProvider)];
    providers.extend(SOURCES.iter().map(|&s| Box::new(ExternalProvider(s)) as Box<dyn SessionProvider>));
    SessionRegistry { providers }
});

pub fn registry() -> &'static SessionRegistry {
    &REGISTRY
}
pub fn sources() -> &'static [&'static dyn SessionSource] {
    &SOURCES
}
pub fn source_for_kind(kind: &str) -> Option<&'static dyn SessionSource> {
    SOURCES.iter().copied().find(|s| s.kind() == kind)
}
pub fn source_for_pid(pid: i64) -> Option<&'static dyn SessionSource> {
    SOURCES.iter().copied().find(|s| s.owns_pid(pid))
}
pub fn source_for(row: &Live) -> Option<&'static dyn SessionSource> {
    SOURCES.iter().copied().find(|s| s.owns(row))
}

pub fn open_outside(sid: &str) -> bool {
    let own = Own::new();
    SOURCES.iter().any(|src| src.inbox_rows(&own).iter().any(|s| s.is(sid)))
}

pub fn in_key_band(band: i64, pid: i64) -> bool {
    (band << 32..(band + 1) << 32).contains(&pid)
}

pub fn synthetic_key(band: i64, sid: &str) -> i64 {
    let h = openssl::sha::sha256(sid.as_bytes());
    (band << 32) + i64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]))
}

pub(crate) fn scan_proc_fds<T>(
    cmd: impl Fn(&[String]) -> bool,
    mut inspect: impl FnMut(i64, Vec<PathBuf>, &mut Vec<T>),
) -> Vec<T> {
    let mut out = vec![];
    for pid in procfs::pids() {
        let args = procfs::cmdline(pid);
        if args.is_empty() || !cmd(&args) {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        let links = fds.flatten().filter_map(|f| std::fs::read_link(f.path()).ok()).collect();
        inspect(pid, links, &mut out);
    }
    out
}

pub fn outside_brief(last: &str, open: &[OpenCall]) -> Value {
    let line: String = last.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect();
    let (mut ask, mut doing) = (Value::Null, Value::Null);
    for c in open {
        if c.is_ask {
            ask = transcripts::question(&c.input);
            ask["answerable"] = json!(false);
            ask["tool_id"] = json!(c.id);
            ask["since"] = json!(c.since);
        } else if doing.is_null() {
            doing = json!({"tool_id": c.id, "since": c.since, "tool": c.name, "what": c.what});
        }
    }
    json!({"line": line.trim_start_matches(['#', '*', ' ']), "ask": ask, "doing": doing})
}

fn meta_nanos(meta: &std::fs::Metadata) -> u128 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos())
}

pub fn file_stamp(path: &Path) -> u64 {
    let Ok(meta) = std::fs::metadata(path) else { return 0 };
    let mut h = DefaultHasher::new();
    (meta.len(), meta_nanos(&meta)).hash(&mut h);
    h.finish().max(1)
}

pub fn dir_stamp(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut parts: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            Some((e.file_name().to_string_lossy().into_owned(), meta.len(), meta_nanos(&meta)))
        })
        .collect();
    if parts.is_empty() {
        return 0;
    }
    parts.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = DefaultHasher::new();
    parts.hash(&mut h);
    h.finish().max(1)
}

pub fn mix_stamps(stamps: &[u64]) -> u64 {
    if stamps.iter().all(|&s| s == 0) {
        return 0;
    }
    let mut h = DefaultHasher::new();
    stamps.hash(&mut h);
    h.finish().max(1)
}

pub fn inbox_path(kind: &str, sid: &str) -> PathBuf {
    crate::plugins::link::runtime_path(kind, false).with_extension("").join(format!("{sid}.sock"))
}

pub async fn inboxes(pool: Arc<Pool>) {
    let mut open: HashMap<PathBuf, (Arc<Mutex<Live>>, tokio::task::JoinHandle<()>)> = HashMap::new();
    loop {
        let p = pool.clone();
        let rows = tokio::task::spawn_blocking(move || {
            let own = p.own_sessions();
            SOURCES.iter().flat_map(|src| src.inbox_rows(&own)).collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        let id = |r: &Live| inbox_path(&r.kind, &r.session_id);
        open.retain(|path, (_, task)| {
            let keep = rows.iter().any(|r| &id(r) == path);
            if !keep {
                task.abort();
                let _ = std::fs::remove_file(path);
            }
            keep
        });
        for r in rows {
            let path = id(&r);
            if let Some((slot, _)) = open.get(&path) {
                *slot.lock().unwrap() = r;
                continue;
            }
            let dir = path.parent().expect("a folder");
            let _ = std::fs::create_dir_all(dir);
            let _ = crate::util::set_mode(dir, 0o700);
            let _ = std::fs::remove_file(&path);
            let Ok(listener) = seimei_proto::local::LocalListener::bind(&path) else { continue };
            let _ = crate::util::set_mode(&path, 0o600);
            let slot = Arc::new(Mutex::new(r));
            let task = tokio::spawn(serve_inbox(listener, slot.clone(), pool.clone()));
            open.insert(path, (slot, task));
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

async fn serve_inbox(listener: seimei_proto::local::LocalListener, slot: Arc<Mutex<Live>>, pool: Arc<Pool>) {
    use tokio::io::AsyncBufReadExt;
    while let Ok((s, _)) = listener.accept().await {
        let mut lines = tokio::io::BufReader::new(s).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Some((from, text)) = seimei_proto::peer::received(&line) else { continue };
            let row = slot.lock().unwrap().clone();
            pool.audit.message(&from, &row.session_id, &text);
            let said = format!("[from {from}] {text}");
            let sent = match source_for(&row) {
                Some(src) => src.send(&row, &said).await.map(|_| ()),
                None => Err(format!("unknown session kind {}", row.kind)),
            };
            if let Err(e) = sent {
                eprintln!("{} inbox {}: {e}", row.kind, row.session_id);
            }
        }
    }
}

pub fn alive(rec: &Value) -> bool {
    let Some(start) = rec["pid"].as_i64().and_then(procfs::stat).map(|s| s.start.to_string()) else { return false };
    rec.get("procStart").is_none_or(|v| !v.is_null() && as_text(v) == start)
}

pub fn ago(t: f64) -> String {
    let s = (now() - t).max(0.0) as i64;
    if s < 60 {
        format!("{s}s ago")
    } else if s < 3600 {
        format!("{} min ago", s / 60)
    } else if s < 86400 {
        format!("{} h ago", s / 3600)
    } else {
        format!("{} d ago", s / 86400)
    }
}

pub fn transcript_of(rec: &Value) -> Option<PathBuf> {
    transcript(rec["sessionId"].as_str().unwrap_or(""), rec["cwd"].as_str().unwrap_or(""))
}

fn parked_job(rec: &Value) -> Option<String> {
    Some(as_text(&rec["parkedJobId"])).filter(|j| !j.is_empty() && !rec["parkedJobId"].is_null())
}

static LINKS: LazyLock<Mutex<Option<HashMap<String, String>>>> = LazyLock::new(Default::default);

pub fn live(own: &Own) -> Vec<Live> {
    let Ok(dir) = std::fs::read_dir(harness::registry_dir()) else { return vec![] };
    let recs = dir
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()))
        .filter(|rec| rec.is_object() && alive(rec));
    let links_path = data_dir().join("moved-sessions.json");
    let mut links = LINKS.lock().unwrap();
    let known = links
        .get_or_insert_with(|| read_json(&links_path).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default());
    let mut out = rows(recs, own, known, &|rec| harness::forked_from(rec["pid"].as_i64().unwrap_or(0)));
    if out.iter().any(|s| s.rec["kind"] == "bg") {
        viewers(&mut out, &harness::attach_clients(), &terminal::showing);
    }
    let mut changed = false;
    for s in out.iter().filter(|s| !s.origin.is_empty()) {
        changed |= known.insert(as_text(&s.rec["sessionId"]), s.origin.clone()).as_ref() != Some(&s.origin);
    }
    if changed {
        if known.len() > 500 {
            known.retain(|job, _| out.iter().any(|s| s.rec["sessionId"] == json!(job)));
        }
        save_json(&links_path, &*known);
    }
    out
}

fn rows(
    recs: impl Iterator<Item = Value>,
    own: &Own,
    known: &HashMap<String, String>,
    forked: &dyn Fn(&Value) -> Option<String>,
) -> Vec<Live> {
    let mut out = vec![];
    for rec in recs {
        if rec["spare"] == true {
            continue;
        }
        let pid = rec["pid"].as_i64().unwrap_or(0);
        let path = transcript_of(&rec);
        let sid = path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| as_text(&rec["sessionId"]));
        let active = path.as_deref().map_or(0.0, mtime).max(rec["updatedAt"].as_f64().unwrap_or(0.0) / 1000.0);
        let status = if let Some(job) = rec["parkedJobId"].as_str().filter(|j| !j.is_empty()) {
            format!("parked (moved to background job {job})")
        } else if rec["status"] == "waiting" && rec["waitingFor"].as_str().is_some_and(|w| !w.is_empty()) {
            format!("waiting: {}", as_text(&rec["waitingFor"]))
        } else {
            rec["status"].as_str().unwrap_or("?").into()
        };
        let kind = own.get(&sid).or_else(|| own.get(&as_text(&rec["sessionId"]))).cloned().unwrap_or_else(|| {
            let k = match rec["kind"].as_str().unwrap_or("?") {
                "bg" => "background",
                k => k,
            };
            format!("{k}{}", if as_text(&rec["entrypoint"]).starts_with("sdk") { " (SDK)" } else { "" })
        });
        out.push(Live {
            name: rec["name"].as_str().filter(|n| !n.is_empty()).map_or_else(|| format!("pid {pid}"), String::from),
            pid,
            session_id: sid,
            status,
            since: rec["statusUpdatedAt"].as_f64().unwrap_or(0.0) / 1000.0,
            active,
            cwd: as_text(&rec["cwd"]),
            kind,
            rec,
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
        });
    }
    let parked: Vec<_> =
        out.iter().filter_map(|s| Some((parked_job(&s.rec)?, as_text(&s.rec["sessionId"]), s.pid))).collect();
    for (job, sid, pid) in parked {
        if let Some(j) = out.iter_mut().find(|s| s.rec["kind"] == "bg" && as_text(&s.rec["jobId"]) == job) {
            if let Some(k) = own.get(&sid) {
                j.kind = k.clone();
            }
            (j.origin, j.origin_pid) = (sid, pid);
        }
    }
    let running: HashSet<String> =
        out.iter().filter(|s| parked_job(&s.rec).is_none()).map(|s| as_text(&s.rec["sessionId"])).collect();
    for j in out.iter_mut().filter(|s| s.origin.is_empty() && s.rec["kind"] == "bg") {
        let sid = as_text(&j.rec["sessionId"]);
        if let Some(origin) = known
            .get(&sid)
            .cloned()
            .or_else(|| forked(&j.rec))
            .filter(|o| !o.is_empty() && *o != sid && !running.contains(o))
        {
            if let Some(k) = own.get(&origin) {
                j.kind = k.clone();
            }
            j.origin = origin;
        }
    }
    let moved: HashSet<i64> = out.iter().filter(|s| s.moved()).map(|s| s.origin_pid).collect();
    out.retain(|s| !moved.contains(&s.pid));
    out.sort_by(|a, b| b.active.total_cmp(&a.active));
    out
}

fn viewers(out: &mut [Live], clients: &[i64], showing: &dyn Fn(i64) -> Vec<String>) {
    let mut terms: Vec<i64> = out
        .iter()
        .filter(|s| parked_job(&s.rec).is_some())
        .map(|s| s.pid)
        .chain(out.iter().filter(|s| s.moved()).map(|s| s.origin_pid))
        .chain(clients.iter().copied())
        .collect();
    terms.sort_unstable();
    terms.dedup();
    let shown: Vec<_> = terms.into_iter().map(|p| (p, showing(p))).collect();
    let jobs: Vec<String> = out.iter().filter(|s| s.rec["kind"] == "bg").map(|s| s.name.clone()).collect();
    for j in out.iter_mut().filter(|s| s.rec["kind"] == "bg") {
        let at: Vec<i64> = shown.iter().filter(|(_, n)| n.contains(&j.name)).map(|(p, _)| *p).collect();
        if let [p] = at[..]
            && jobs.iter().filter(|n| **n == j.name).count() == 1
        {
            j.view_pid = p;
        }
    }
}

pub fn all(own: &Own) -> Vec<Live> {
    let mut rows = live(own);
    for src in SOURCES {
        rows.extend(src.scan(own));
    }
    rows
}

pub fn find(key: &str, own: &Own, aliases: Option<&Aliases>) -> Option<Live> {
    find_among(key, &live(own), aliases)
}
pub fn find_any(key: &str, own: &Own, aliases: Option<&Aliases>) -> Option<Live> {
    find_among(key, &all(own), aliases)
}

fn find_among(key: &str, rows: &[Live], aliases: Option<&Aliases>) -> Option<Live> {
    let key = key.trim();
    if let Some(s) = aliases.and_then(|a| a.resolve(key, rows)) {
        return Some(s.clone());
    }
    find_in(key, rows)
}

fn find_in(key: &str, rows: &[Live]) -> Option<Live> {
    let low = key.to_lowercase();
    let tests: [&dyn Fn(&Live) -> bool; 4] = [
        &|s| s.name == key,
        &|s| {
            s.pid.to_string() == key
                || (s.moved() && s.origin_pid.to_string() == key)
                || (!key.is_empty()
                    && source_for(s).and_then(|src| src.holder_pid(s)).is_some_and(|p| p.to_string() == key))
        },
        &|s| s.ids().iter().any(|i| i.starts_with(key)),
        &|s| s.name.to_lowercase().contains(&low),
    ];
    for test in tests {
        let hits: Vec<&Live> = rows.iter().filter(|s| test(s)).collect();
        match hits.len() {
            0 => continue,
            1 => return Some(hits[0].clone()),
            _ => return None,
        }
    }
    None
}

pub fn peek(path: &Path, count: usize) -> Value {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let (rows, _) = rows_since(path, size.saturating_sub(TAIL), now());
    let (mut users, mut texts, mut pending): (Vec<_>, Vec<_>, Vec<Pending>) = (vec![], vec![], vec![]);
    for row in &rows {
        let (content, t) = (&row["message"]["content"], as_text(&row["timestamp"]));
        if row["type"] == "user" {
            let results = tool_results(content);
            for b in &results {
                pending.retain(|p| json!(p.0) != b["tool_use_id"]);
            }
            if let Some(text) = prompt_text(row, !results.is_empty()) {
                pending.clear();
                users.push((t, text));
            }
        } else {
            for b in content.as_array().into_iter().flatten() {
                if b["type"] == "text" && b["text"].as_str().is_some_and(|x| !x.trim().is_empty()) {
                    texts.push((t.clone(), b["text"].as_str().unwrap_or("").trim().into()));
                } else if b["type"] == "tool_use" {
                    let id = as_text(&b["id"]);
                    pending.retain(|p| p.0 != id);
                    pending.push((id, t.clone(), as_text(&b["name"]), input_of(b)));
                }
            }
        }
    }
    peek_value(&users, &texts, pending, "AskUserQuestion", count)
}

pub fn peek_value(
    users: &[(String, String)],
    texts: &[(String, String)],
    pending: Vec<Pending>,
    ask: &str,
    count: usize,
) -> Value {
    let (mut questions, mut open) = (vec![], vec![]);
    for (_, t, name, inp) in pending {
        if name == ask {
            questions.push(json!({"asked": t, "questions": inp.get("questions").cloned().unwrap_or(json!([]))}));
        } else {
            open.push(json!({"since": t, "tool": name, "what": summary(&inp)}));
        }
    }
    let cut = |x: &str| if x.chars().count() <= TEXT { x.into() } else { format!("{} [...]", chars(x, TEXT)) };
    let last = |v: &[(String, String)]| {
        v[v.len().saturating_sub(count)..].iter().map(|(t, x)| json!([t, cut(x)])).collect::<Vec<_>>()
    };
    json!({"user": last(users), "assistant": last(texts), "questions": questions, "open_calls": open})
}

pub fn mode_of(path: &Path) -> Option<String> {
    const KEY: &[u8] = b"\"permissionMode\":\"";
    let buf = read_tail(path, 1 << 20).ok()?;
    let at = buf.windows(KEY.len()).rposition(|w| w == KEY)? + KEY.len();
    let end = buf[at..].iter().position(|b| *b == b'"')?;
    Some(String::from_utf8_lossy(&buf[at..at + end]).into_owned()).filter(|m| !m.is_empty())
}

pub fn timeline(path: &Path, start: Option<u64>, events: usize) -> Value {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let tail = start.is_none_or(|st| size.saturating_sub(st) > TAIL);
    let from = if tail { size.saturating_sub(TAIL) } else { start.unwrap_or(0).min(size) };
    let (rows, next) = rows_since(path, from, now());
    let mut calls: HashMap<String, String> = HashMap::new();
    for row in &rows {
        let first = row["message"]["content"].as_array().into_iter().flatten().find_map(|b| b["id"].as_str());
        if let (Some(m), Some(id)) = (row["message"]["id"].as_str(), first) {
            calls.entry(m.into()).or_insert_with(|| id.into());
        }
    }
    let mut tl = Timeline::new();
    for row in &rows {
        let (t, uid, content) = (time_of(row), as_text(&row["uuid"]), &row["message"]["content"]);
        if row["type"] == "attachment" {
            let q = &row["attachment"];
            if let Some(ev) = prompt_event(&text_of(&q["prompt"]), &as_text(&q["origin"]["kind"]), false, &uid, t) {
                tl.push(ev);
            }
            continue;
        }
        if row["type"] == "user" {
            let results = tool_results(content);
            for (i, b) in results.iter().enumerate() {
                let text = match &b["content"] {
                    Value::String(x) => x.clone(),
                    c => text_of(c),
                };
                let text =
                    if text.chars().count() <= RESULT { text } else { format!("{}\n[...]", chars(&text, RESULT)) };
                let id = b["tool_use_id"].as_str().map_or_else(|| format!("{uid}:r{i}"), |tid| format!("r:{tid}"));
                tl.result(id, b["tool_use_id"].clone(), text, b["is_error"] == true, t);
            }
            if results.is_empty()
                && let Some(ev) =
                    prompt_event(&text_of(content), &as_text(&row["origin"]["kind"]), row["isMeta"] == true, &uid, t)
            {
                tl.push(ev);
            }
            continue;
        }
        let blocks = content.as_array().into_iter().flatten();
        let call = row["message"]["id"]
            .as_str()
            .and_then(|m| calls.get(m))
            .map(String::as_str)
            .or_else(|| blocks.clone().find_map(|b| b["id"].as_str()));
        for (i, b) in blocks.enumerate() {
            let kind = match b["type"].as_str() {
                Some("text") => Some(("text", "assistant")),
                Some("thinking") => Some(("thinking", "update")),
                _ => None,
            };
            if let Some((key, kind)) = kind
                && b[key].as_str().is_some_and(|x| !x.trim().is_empty())
            {
                let text = chars(b[key].as_str().unwrap_or("").trim(), 20000);
                let id = call.map_or_else(
                    || format!("{uid}:{i}"),
                    |c| format!("{c}:{}", chars(&sha256_hex(text.as_bytes()), 12)),
                );
                tl.msg(id, kind, text, t);
            } else if b["type"] == "tool_use" {
                let inp = input_of(b);
                let id = b["id"].as_str().map_or_else(|| format!("{uid}:{i}"), String::from);
                tl.tool(id, b["id"].clone(), b["name"].as_str().unwrap_or(""), &inp, summary(&inp), t);
            }
        }
    }
    tl.finish(next, tail, events)
}

fn prompt_event(text: &str, origin: &str, meta: bool, id: &str, t: f64) -> Option<Value> {
    let text = text.trim();
    if text.is_empty() || text.starts_with("<command-") || text.starts_with("<local-command") {
        return None;
    }
    if let Some(m) = TASK.captures(text) {
        return Some(json!({"id": id, "type": "system", "text": m[2].trim(), "t": t}));
    }
    if text.starts_with("[Request interrupted by user") {
        return Some(json!({"id": id, "type": "system", "text": "Interrupted", "t": t}));
    }
    let said = match origin {
        "" | "human" if !meta => text.into(),
        _ => harness::relayed(text)?,
    };
    Some(json!({"id": id, "type": "user", "text": chars(&said, 8000), "t": t}))
}

pub fn running_output(pid: i64, lines: usize) -> Vec<String> {
    let best = children(pid)
        .into_iter()
        .filter_map(|c| std::fs::read_link(format!("/proc/{c}/fd/1")).ok())
        .filter(|out| harness::is_task_output(&out.to_string_lossy()) && out.is_file())
        .max_by(|a, b| mtime(a).total_cmp(&mtime(b)));
    let Some(data) = best.and_then(|p| read_tail(&p, 8192).ok()) else { return vec![] };
    let text = String::from_utf8_lossy(&data);
    static SPLIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\r?\n").unwrap());
    let rows: Vec<String> = SPLIT
        .split(&text)
        .map(|r| {
            let r = ANSI.replace_all(r, "").trim_end().to_string();
            let n = r.chars().count();
            let tail: String = r.chars().skip(n.saturating_sub(300)).collect();
            tail.rsplit('\r').next().unwrap_or("").to_string()
        })
        .filter(|r| !r.trim().is_empty())
        .collect();
    rows[rows.len().saturating_sub(lines)..].to_vec()
}

type ScreenAsks = HashMap<i64, (f64, Option<Value>)>;
static SCREEN_ASKS: LazyLock<Mutex<ScreenAsks>> = LazyLock::new(Default::default);

pub fn screen_ask(rec: &Value, pid: i64) -> Option<Value> {
    let at = rec["statusUpdatedAt"].as_f64().unwrap_or(0.0);
    if rec["status"] != "waiting" || terminal::reachable(pid).is_some() {
        return None;
    }
    if let Some((t, ask)) = SCREEN_ASKS.lock().unwrap().get(&pid)
        && *t == at
    {
        return ask.clone();
    }
    let ask = terminal::screen_sync(pid).ok().and_then(|text| terminal::question(&text));
    let mut cache = SCREEN_ASKS.lock().unwrap();
    if cache.len() >= 100
        && let Some(first) = cache.keys().next().copied()
    {
        cache.remove(&first);
    }
    cache.insert(pid, (at, ask.clone()));
    ask
}

pub fn forget_screen(pid: i64) {
    SCREEN_ASKS.lock().unwrap().remove(&pid);
}

pub fn evict_idle() {
    let mut asks = SCREEN_ASKS.lock().unwrap();
    asks.clear();
    asks.shrink_to_fit();
}

pub fn hidden(s: &Live, own: &Own) -> bool {
    parked_job(&s.rec).is_some()
        || s.ids().iter().any(|i| own.contains_key(*i))
        || (s.rec["entrypoint"] != "cli" && OURS.is_match(&s.name))
}

#[derive(Clone)]
pub(crate) enum FollowTarget {
    File { pid: i64, path: PathBuf },
    External { pid: i64, kind: &'static str, row: Box<Live> },
}

impl FollowTarget {
    fn fingerprint(&self, tick: u64) -> Option<(i64, u64)> {
        match self {
            Self::File { pid, path } => Some((*pid, file_stamp(path))),
            Self::External { pid, kind, row } => Some((*pid, source_for_kind(kind)?.fingerprint(row, tick)?)),
        }
    }
}

#[derive(Serialize)]
struct SessionRow {
    pid: i64,
    name: String,
    session_id: String,
    status: String,
    waiting_for: Value,
    waiting_text: String,
    since: f64,
    active: f64,
    cwd: String,
    kind: String,
    question: bool,
    ask: Value,
    project: Value,
    line: Value,
    context: Value,
    doing: Value,
    model: Value,
    effort: Value,
    ask_detail: Value,
    job: Value,
    moved_from: Value,
    screen: i64,
    proc_start: Value,
    reach: Value,
    stoppable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    holder: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inbox: Option<Value>,
}

impl SessionRow {
    fn base(s: &Live, status: String, waiting_for: Value, waiting_text: String, project: Value) -> Self {
        Self {
            pid: s.pid,
            name: s.name.clone(),
            session_id: s.session_id.clone(),
            status,
            waiting_for,
            waiting_text,
            since: s.since,
            active: s.active,
            cwd: s.cwd.clone(),
            kind: s.kind.clone(),
            question: false,
            ask: Value::Null,
            project,
            line: json!(""),
            context: Value::Null,
            doing: Value::Null,
            model: Value::Null,
            effort: Value::Null,
            ask_detail: Value::Null,
            job: Value::Null,
            moved_from: Value::Null,
            screen: s.pid,
            proc_start: Value::Null,
            reach: Value::Null,
            stoppable: false,
            holder: None,
            inbox: None,
        }
    }
}

pub fn listing(own: &Own) -> Vec<Value> {
    listing_with_targets(own).0
}

fn listing_with_targets(own: &Own) -> (Vec<Value>, Vec<FollowTarget>) {
    let (home, model_prefix, mut out, mut targets) =
        (home().display().to_string(), harness::model_name(""), vec![], vec![]);
    for s in live(own) {
        if hidden(&s, own) {
            continue;
        }
        let (rec, path) = (&s.rec, transcript_of(&s.rec));
        let b = path.as_deref().and_then(|p| brief(p).ok()).unwrap_or_else(|| json!({}));
        let ask = if b["ask"].is_null() { screen_ask(rec, s.screen_pid()) } else { Some(b["ask"].clone()) };
        let first = ask
            .as_ref()
            .and_then(|a| a["questions"].as_array().filter(|q| !q.is_empty()).map(|q| q[0]["question"].clone()));
        let project = if b["project"].as_str().is_some_and(|p| !p.is_empty()) {
            b["project"].clone()
        } else if s.cwd != home {
            json!(project_of(&format!("{}/x", s.cwd)))
        } else {
            Value::Null
        };
        let model = b["model"].as_str().map(|m| m.strip_prefix(&model_prefix).unwrap_or(m)).filter(|m| !m.is_empty());
        let reach = terminal::reachable(s.screen_pid());
        targets.push(FollowTarget::File {
            pid: s.pid,
            path: path.unwrap_or_else(|| harness::transcript_path(&s.session_id, &s.cwd)),
        });
        let mut row = SessionRow::base(
            &s,
            rec["status"].as_str().unwrap_or("?").into(),
            rec["waitingFor"].clone(),
            waiting_text(rec["waitingFor"].as_str()),
            project,
        );
        row.question = ask.is_some();
        row.ask = first.map_or(Value::Null, |q| if q.is_null() { json!("") } else { q });
        row.line = b.get("line").cloned().unwrap_or_else(|| json!(""));
        (row.context, row.doing, row.model, row.effort, row.ask_detail) =
            (b["context"].clone(), b["doing"].clone(), json!(model), b["effort"].clone(), json!(ask));
        row.job = if rec["kind"] == "bg" { rec["jobId"].clone() } else { Value::Null };
        row.moved_from =
            if s.origin.is_empty() { Value::Null } else { json!({"session_id": s.origin, "pid": s.origin_pid}) };
        (row.screen, row.proc_start, row.reach, row.stoppable) = (
            s.screen_pid(),
            rec["procStart"].clone(),
            json!(reach),
            reach.is_none() && (rec["kind"] != "bg" || s.elsewhere()),
        );
        out.push(serde_json::to_value(row).unwrap());
    }
    for src in SOURCES {
        for s in src.scan(own) {
            let project = if s.cwd.is_empty() || s.cwd == home {
                Value::Null
            } else {
                json!(project_of(&format!("{}/x", s.cwd)))
            };
            out.push(outside_row(&s, project));
            targets.push(FollowTarget::External { pid: s.pid, kind: src.kind(), row: Box::new(s) });
        }
    }
    (out, targets)
}

pub fn outside_row(s: &Live, project: Value) -> Value {
    let waiting = s.status.strip_prefix("waiting: ");
    let status = if waiting.is_some() {
        "waiting"
    } else if s.status == "busy" {
        "busy"
    } else {
        "idle"
    };
    let line = match s.status.strip_prefix("failed: ").or(s.status.strip_prefix("unreadable: ")) {
        Some(why) => format!("{}: {why}", if s.status.starts_with("failed") { "Failed" } else { "Unreadable" }),
        None => as_text(&s.rec["line"]),
    };
    let (ask, app, src) = (&s.rec["ask"], s.app().unwrap_or("its app"), source_for(s));
    let wt = match waiting {
        Some("approval") => format!("Waiting for an approval in {app}"),
        Some(_) => format!("Waiting for an answer in {app}"),
        None => String::new(),
    };
    let holder = src.and_then(|src| src.holder_pid(s));
    let mut row = SessionRow::base(s, status.into(), json!(waiting), wt, project);
    row.question = !ask.is_null();
    row.ask = if ask.is_null() { Value::Null } else { ask["questions"][0]["question"].clone() };
    (row.line, row.doing, row.model, row.ask_detail) =
        (json!(line), s.rec["doing"].clone(), s.rec["model"].clone(), ask.clone());
    row.proc_start = json!(holder.and_then(procfs::stat).map(|st| st.start.to_string()));
    (row.reach, row.stoppable) = (s.rec["reach"].clone(), src.is_some_and(|x| x.can_stop(s)));
    (row.holder, row.inbox) = (Some(json!(holder)), Some(src.map_or(Value::Null, |x| x.inbox_path(s))));
    serde_json::to_value(row).unwrap()
}

struct Seen {
    name: String,
    path: Option<PathBuf>,
    offset: u64,
    status: String,
    ask: Option<String>,
    perm: Option<String>,
    tools: HashMap<String, String>,
    order: VecDeque<String>,
    fails: HashMap<String, u32>,
}

#[derive(Default)]
pub struct SessionEvents {
    seen: HashMap<i64, Seen>,
}

impl SessionEvents {
    pub fn scan(&mut self, rows: &[Value]) -> Vec<Line> {
        let (mut out, jobs) = (vec![], harness::jobs_dir());
        let test = std::env::var_os("SEIMEI_TEST_SESSIONS").is_some_and(|v| !v.is_empty());
        let rows: Vec<&Value> = rows
            .iter()
            .filter(|r| source_for_kind(r["kind"].as_str().unwrap_or("")).is_none())
            .filter(|r| {
                test || !Path::new(r["cwd"].as_str().filter(|c| !c.is_empty()).unwrap_or("/")).starts_with(&jobs)
            })
            .collect();
        let pids: Vec<i64> = rows.iter().filter_map(|r| r["pid"].as_i64()).collect();
        for r in rows {
            let Some(pid) = r["pid"].as_i64() else { continue };
            let (name, status) = (as_text(&r["name"]), as_text(&r["status"]));
            let (who, path, ask) = (
                format!("session \"{name}\""),
                transcript(&as_text(&r["session_id"]), &as_text(&r["cwd"])),
                &r["ask_detail"],
            );
            let tid = ask["tool_id"].as_str().map(String::from);
            if self.seen.get(&pid).is_none_or(|st| st.path != path) {
                let offset = path.as_deref().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len());
                let st = self.seen.entry(pid).or_insert_with(|| Seen {
                    name: String::new(),
                    path: None,
                    offset: 0,
                    status: status.clone(),
                    ask: tid.clone(),
                    perm: None,
                    tools: HashMap::new(),
                    order: VecDeque::new(),
                    fails: HashMap::new(),
                });
                (st.name, st.path, st.offset) = (name, path, offset);
                continue;
            }
            let st = self.seen.get_mut(&pid).expect("seen");
            st.name = name;
            let was = st.status.clone();
            if let Some(p) = &path {
                let (new, offset) = rows_from(p, st.offset);
                st.offset = offset;
                for row in &new {
                    row_lines(row, st, &who, &was, &mut out);
                }
            }
            if let Some(t) = &tid
                && st.ask.as_ref() != Some(t)
            {
                let q = &ask["questions"][0];
                let opts: Vec<String> =
                    q["options"].as_array().into_iter().flatten().map(|o| as_text(&o["label"])).collect();
                let mut line = format!("{who} asks: {}", as_text(&q["question"]));
                if !opts.is_empty() {
                    line += &format!(" Options: {}.", opts.join(" | "));
                }
                if ask["answerable"] == false {
                    line += " (several questions or multi-select: in its terminal only)";
                }
                out.push((line, true, Some(format!("ask:{pid}"))));
            }
            st.ask = tid.clone();
            let mut perm = None;
            if status.starts_with("waiting") && tid.is_none() {
                let d = &r["doing"];
                let p = d["tool_id"].as_str().or(r["waiting_for"].as_str()).unwrap_or("?").to_string();
                if Some(&p) != st.perm.as_ref() {
                    let mut what = format!("{} {}", as_text(&d["tool"]), as_text(&d["what"])).trim().to_string();
                    if what.is_empty() {
                        what = terminal::screen_sync(r["screen"].as_i64().unwrap_or(pid))
                            .ok()
                            .and_then(|t| terminal::permission(&t))
                            .or_else(|| r["waiting_for"].as_str().filter(|w| !w.is_empty()).map(String::from))
                            .unwrap_or_else(|| "something".into());
                    }
                    out.push((
                        format!("{who} waits on the server for a permission prompt: {}", chars(&what, 200)),
                        true,
                        Some(format!("perm:{pid}")),
                    ));
                }
                perm = Some(p);
            }
            st.perm = perm;
            if was == "busy" && status == "idle" {
                let line = as_text(&r["line"]);
                let tail = if line.is_empty() { String::new() } else { format!(": {}", chars(&line, 200)) };
                out.push((format!("{who} finished a turn{tail}"), false, Some(format!("finished:{pid}"))));
            }
            st.status = status;
        }
        let gone: Vec<i64> = self.seen.keys().filter(|p| !pids.contains(p)).copied().collect();
        for pid in gone {
            let st = self.seen.remove(&pid).expect("seen");
            if Path::new(&format!("/proc/{pid}")).exists() {
                continue;
            }
            let line = if harness::registry_dir().join(format!("{pid}.json")).exists() {
                format!("session \"{}\" (pid {pid}) died without closing: killed or crashed{}", st.name, oomd())
            } else {
                format!("session \"{}\" (pid {pid}) was closed", st.name)
            };
            out.push((line, false, Some(format!("end:{pid}"))));
        }
        out
    }
}

fn row_lines(row: &Value, st: &mut Seen, who: &str, was: &str, out: &mut Vec<Line>) {
    let content = &row["message"]["content"];
    if row["type"] == "assistant" {
        for b in content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
            let id = as_text(&b["id"]);
            if st.tools.insert(id.clone(), b["name"].as_str().unwrap_or("?").into()).is_none() {
                st.order.push_back(id);
            }
            if st.tools.len() > 300
                && let Some(old) = st.order.pop_front()
            {
                st.tools.remove(&old);
            }
        }
        return;
    }
    let results = tool_results(content);
    if results.is_empty() {
        if let Some(m) = TASK.captures(&text_of(content))
            && was != "busy"
        {
            out.push((
                format!("{who}: a background task ended ({}): {}", m[1].trim(), chars(m[2].trim(), 200)),
                false,
                None,
            ));
        }
        return;
    }
    for b in results {
        let name = st.tools.get(b["tool_use_id"].as_str().unwrap_or("")).cloned().unwrap_or_else(|| "a tool".into());
        let text = text_of(&b["content"]).split_whitespace().collect::<Vec<_>>().join(" ");
        if b["is_error"] == true && DENIED.is_match(&text) {
            out.push((format!("{who}: a {name} call was blocked: {}", chars(&text, 200)), false, None));
        } else if b["is_error"] == true {
            let n = st.fails.entry(name.clone()).or_insert(0);
            *n += 1;
            if *n == 3 {
                out.push((format!("{who}: {name} failed 3 times in a row, last: {}", chars(&text, 200)), false, None));
            }
        } else {
            st.fails.remove(&name);
        }
    }
}

fn oomd() -> String {
    match std::process::Command::new("journalctl")
        .args(["-u", "systemd-oomd", "--since", "-2min", "-o", "cat", "--no-pager"])
        .output()
    {
        Ok(o) if String::from_utf8_lossy(&o.stdout).contains("Killed") => {
            " (systemd-oomd killed something in the last 2 minutes)".into()
        }
        _ => String::new(),
    }
}

pub struct Watcher {
    events: Arc<EventLog>,
    pool: Arc<Pool>,
    list: Mutex<Vec<Value>>,
    happenings: Mutex<SessionEvents>,
    targets: Mutex<Vec<FollowTarget>>,
    nudge: Notify,
}

fn grown(stamps: &mut HashMap<i64, u64>, now: &[(i64, u64)]) -> Vec<i64> {
    let out =
        now.iter().filter(|(pid, fp)| stamps.get(pid).is_some_and(|old| old != fp)).map(|(pid, _)| *pid).collect();
    *stamps = now.iter().copied().collect();
    out
}

fn probe_targets(targets: &[FollowTarget], tick: u64) -> Vec<(i64, u64)> {
    targets.iter().filter_map(|t| t.fingerprint(tick)).collect()
}

fn list_sig(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .map(|r| {
            let active = if r["status"] == "busy" {
                json!(true)
            } else {
                json!(r["active"].as_f64().unwrap_or(0.0).round() as i64)
            };
            json!([
                r["pid"],
                r["name"],
                r["session_id"],
                r["status"],
                r["waiting_for"],
                r["since"],
                r["question"],
                r["ask_detail"]["tool_id"],
                r["project"],
                r["line"],
                r["context"],
                r["doing"]["tool_id"],
                r["reach"],
                r["stoppable"],
                active,
                r["archived"]
            ])
        })
        .collect()
}

impl Watcher {
    pub fn new(events: Arc<EventLog>, pool: Arc<Pool>) -> Watcher {
        Watcher {
            events,
            pool,
            list: Mutex::default(),
            happenings: Mutex::default(),
            targets: Mutex::default(),
            nudge: Notify::new(),
        }
    }
    pub fn nudge(&self) {
        self.nudge.notify_waiters();
    }
    pub fn snapshot(&self) -> Value {
        json!({"type": "sessions", "list": *self.list.lock().unwrap()})
    }
    pub fn row(&self, pid: i64) -> Option<Value> {
        self.list.lock().unwrap().iter().find(|r| r["pid"] == json!(pid)).cloned()
    }

    fn mark(&self, rows: &mut [Value]) {
        for r in rows {
            (r["archived"], r["adoptable"]) = (json!(self.pool.archive.session(r)), json!(self.pool.adoptable(r)));
        }
    }

    pub fn set_archived(&self, session_id: &str, on: bool) -> std::io::Result<()> {
        self.pool.archive.set(&format!("s:{session_id}"), on)?;
        self.mark(&mut self.list.lock().unwrap());
        self.events.flash(self.snapshot());
        Ok(())
    }

    pub async fn run(self: Arc<Self>) {
        let mut sig: Option<Vec<Value>> = None;
        loop {
            let me = self.clone();
            match tokio::task::spawn_blocking(move || {
                let (mut rows, targets) = listing_with_targets(&me.pool.own_sessions());
                let lines = me.happenings.lock().unwrap().scan(&rows);
                me.mark(&mut rows);
                *me.targets.lock().unwrap() = targets;
                (rows, lines)
            })
            .await
            {
                Ok((rows, lines)) => {
                    for (line, urgent, key) in lines {
                        self.pool.notify(&line, urgent, key.as_deref());
                    }
                    let new = list_sig(&rows);
                    if sig.as_ref() != Some(&new) {
                        sig = Some(new);
                        let (state_dir, seen_rows) = (self.pool.state().to_path_buf(), rows.clone());
                        let _ = tokio::task::spawn_blocking(move || crate::boot::seen(&state_dir, &seen_rows)).await;
                        *self.list.lock().unwrap() = rows;
                        self.events.flash(self.snapshot());
                    }
                }
                Err(e) => eprintln!("seimei: session scan failed: {e}"),
            }
            let wait = if self.events.has_subscribers() { Duration::from_secs(4) } else { Duration::from_secs(12) };
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = self.events.wait_subscriber(), if wait > Duration::from_secs(4) => {}
                _ = self.nudge.notified() => { tokio::time::sleep(FOLLOW).await; }
            }
        }
    }

    pub async fn follow(self: Arc<Self>) {
        let (mut stamps, mut tick) = (HashMap::new(), 0u64);
        loop {
            if !self.events.has_subscribers() {
                self.events.wait_subscriber().await;
            }
            if let Some(push) = self.pool.push.get()
                && !push.any_viewing_sessions()
            {
                tokio::select! { _ = push.wait_session_viewer() => {} _ = self.nudge.notified() => {} }
                if !push.any_viewing_sessions() {
                    continue;
                }
            }
            tokio::select! { _ = tokio::time::sleep(FOLLOW) => {} _ = self.nudge.notified() => {} }
            let targets = self.targets.lock().unwrap().clone();
            if targets.is_empty() {
                stamps.clear();
                continue;
            }
            let cur = tick;
            tick = tick.wrapping_add(1);
            let now = tokio::task::spawn_blocking(move || probe_targets(&targets, cur)).await.unwrap_or_default();
            for pid in grown(&mut stamps, &now) {
                self.events.flash(json!({"type": "s", "pid": pid}));
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SpawnSpec {
    pub cwd: String,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub title: Option<String>,
    pub prompt: Option<String>,
}

pub fn build_spawn_argv(
    spec: &SpawnSpec,
    default_cli: &str,
    agents: &BTreeMap<String, Agent>,
) -> Result<Vec<String>, String> {
    fn trim(o: Option<&str>) -> Option<&str> {
        o.map(str::trim).filter(|s| !s.is_empty())
    }
    if let Some(e) = trim(spec.effort.as_deref())
        && !crate::workers::EFFORTS.contains(&e)
    {
        return Err(format!("effort is one of {}", crate::workers::EFFORTS.join(", ")));
    }
    let h = trim(spec.harness.as_deref());
    let mut argv = if h.is_none() || h == Some(harness::KIND) {
        let mut a = vec![default_cli.to_string()];
        if let Some(m) = trim(spec.model.as_deref()) {
            a.extend(["--model".into(), crate::plan::get().model_id(m)]);
        }
        if let Some(e) = trim(spec.effort.as_deref()) {
            a.extend(["--effort".into(), e.into()]);
        }
        if let Some(t) = trim(spec.title.as_deref()) {
            a.extend(["--name".into(), t.into()]);
        }
        a
    } else {
        let raw = h.unwrap_or("");
        let key = crate::harness::canonical_id(raw);
        let Some(agent) = agents.get(key) else {
            let known: Vec<&str> = std::iter::once(harness::KIND).chain(agents.keys().map(String::as_str)).collect();
            return Err(format!("unknown harness \"{raw}\"; one of {}", known.join(", ")));
        };
        let mut a = vec![agent.command.clone()];
        if let Some(m) = trim(spec.model.as_deref()) {
            if !agent.models.is_empty() && !agent.models.iter().any(|x| x == m) {
                return Err(format!("model for {key} is one of {}", agent.models.join(", ")));
            }
            a.extend(["--model".into(), m.into()]);
        }
        a
    };
    if let Some(p) = trim(spec.prompt.as_deref()) {
        argv.push(p.into());
    }
    Ok(argv)
}

pub fn build_terminal_cmd(
    terminal_template: &str,
    cwd: &str,
    title: &str,
    inner_argv: &[String],
    detach: &[String],
) -> Result<Vec<String>, String> {
    if inner_argv.is_empty() {
        return Err("empty agent command".into());
    }
    let mut argv = detach.to_vec();
    let tpl = terminal_template.trim();
    if !tpl.is_empty() {
        let filled =
            tpl.replace("{cwd}", &crate::util::sh_quote(cwd)).replace("{title}", &crate::util::sh_quote(title));
        argv.extend(shlex::split(&filled).filter(|a| !a.is_empty()).ok_or("the terminal command does not parse")?);
    }
    argv.extend(inner_argv.iter().cloned());
    Ok(argv)
}

pub fn spawn_detached_argv(argv: &[String], cwd: &str) -> Result<u32, String> {
    use std::process::{Command, Stdio};
    let (prog, args) = argv.split_first().ok_or("empty command")?;
    let mut c = Command::new(prog);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if !cwd.is_empty() {
        c.current_dir(cwd);
    }
    harness::strip_env(&mut c);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid only moves the child into a session of its own between fork and exec.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    crate::sys::detach_command(&mut c);
    let mut child = c.spawn().map_err(|e| format!("{prog}: {e}"))?;
    let pid = child.id();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pid)
}

pub fn close_target_pid(s: &Live) -> Result<i64, String> {
    let pid = match source_for(s) {
        Some(src) => src
            .holder_pid(s)
            .filter(|&p| p > 0)
            .or((s.pid > 0).then_some(s.pid))
            .ok_or_else(|| format!("{} ({}) has no local process pid to close", s.name, s.kind))?,
        None if s.pid > 0 => s.pid,
        None => return Err(format!("{} has no local process pid to close", s.name)),
    };
    if pid <= 1 || pid == std::process::id() as i64 {
        return Err(format!("refusing to terminate unsafe pid {pid}"));
    }
    Ok(pid)
}

pub fn terminate_session_pid(pid: i64, force: bool) -> Result<&'static str, String> {
    if pid <= 1 || pid == std::process::id() as i64 {
        return Err(format!("refusing to terminate unsafe pid {pid}"));
    }
    if !procfs::alive(pid) {
        return Ok("already exited");
    }
    #[cfg(unix)]
    {
        // SAFETY: kill only sends a POSIX signal to the validated pid.
        if unsafe { libc::kill(pid as i32, libc::SIGTERM) } != 0 {
            let err = std::io::Error::last_os_error();
            return if err.raw_os_error() == Some(libc::ESRCH) {
                Ok("already exited")
            } else {
                Err(format!("could not signal pid {pid}: {err}"))
            };
        }
    }
    #[cfg(not(unix))]
    crate::sys::kill(pid, crate::sys::SIGTERM);
    for _ in 0..(if force { 8 } else { 40 }) {
        std::thread::sleep(Duration::from_millis(50));
        if !procfs::alive(pid) {
            return Ok("terminated cleanly (SIGTERM)");
        }
    }
    crate::sys::kill(pid, crate::sys::SIGKILL);
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(50));
        if !procfs::alive(pid) {
            return Ok("killed (SIGKILL)");
        }
    }
    Ok("signaled (SIGKILL)")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn own_start() -> String {
        std::fs::read_to_string("/proc/self/stat")
            .unwrap()
            .rsplit_once(')')
            .unwrap()
            .1
            .split_whitespace()
            .nth(19)
            .unwrap()
            .into()
    }

    fn session(name: &str, sid: &str) -> Live {
        Live {
            name: name.into(),
            pid: 1,
            session_id: sid.into(),
            status: "idle".into(),
            since: 0.0,
            active: 0.0,
            cwd: "/".into(),
            kind: "interactive".into(),
            rec: json!({"sessionId": sid, "name": name}),
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
        }
    }

    fn moved_to_background() -> Vec<Value> {
        vec![
            json!({"pid": 101, "sessionId": "s-rel", "kind": "interactive", "name": "shikigami cleanup", "status": "busy", "parkedJobId": "j1", "entrypoint": "cli"}),
            json!({"pid": 102, "sessionId": "j1-fork", "kind": "bg", "jobId": "j1", "name": "shikigami cleanup", "status": "waiting", "waitingFor": "permission prompt", "entrypoint": "cli"}),
            json!({"pid": 103, "sessionId": "j2-spare", "kind": "bg", "jobId": "j2", "name": "j2", "spare": true, "status": "waiting", "waitingFor": "permission prompt"}),
            json!({"pid": 104, "sessionId": "s-user", "kind": "interactive", "name": "my work", "status": "idle"}),
        ]
    }

    #[test]
    fn a_reused_pid_is_not_the_session() {
        let pid = std::process::id();
        assert!(alive(&json!({"pid": pid, "procStart": own_start()})) && alive(&json!({"pid": pid})));
        assert!(
            !alive(&json!({"pid": pid, "procStart": "1"}))
                && !alive(&json!({"pid": pid, "procStart": null}))
                && !alive(&json!({"pid": "x"}))
        );
    }

    #[test]
    fn only_a_transcript_that_grew_is_news() {
        let mut sizes = HashMap::new();
        assert!(grown(&mut sizes, &[(1, 100), (2, 50)]).is_empty());
        assert_eq!(grown(&mut sizes, &[(1, 100), (2, 80)]), vec![2]);
        assert!(grown(&mut sizes, &[(1, 100), (2, 80), (3, 10)]).is_empty());
        assert_eq!(grown(&mut sizes, &[(1, 40)]), vec![1]);
    }

    #[test]
    fn a_session_moved_to_a_background_job_is_one_row() {
        let own: Own = [("s-own".into(), "shikigami dev".into())].into();
        let rows = rows(moved_to_background().into_iter(), &own, &HashMap::new(), &|_| None);
        let pids: Vec<i64> = rows.iter().map(|s| s.pid).collect();
        assert!(pids.contains(&102) && pids.contains(&104) && !pids.contains(&101) && !pids.contains(&103));
        let job = rows.iter().find(|s| s.pid == 102).unwrap();
        assert_eq!(
            (job.origin.as_str(), job.origin_pid, job.screen_pid(), job.status.as_str()),
            ("s-rel", 101, 101, "waiting: permission prompt")
        );
        assert!(
            job.is("s-rel")
                && job.is("j1-fork")
                && rows.iter().find(|s| s.pid == 104).unwrap().screen_pid() == 104
                && !hidden(job, &own)
        );

        let own: Own = [("s-rel".into(), "shikigami cleanup".into())].into();
        let rows = super::rows(moved_to_background().into_iter(), &own, &HashMap::new(), &|_| None);
        let job = rows.iter().find(|s| s.pid == 102).unwrap();
        assert!(hidden(job, &own) && job.kind == "shikigami cleanup");

        let rows = super::rows(
            moved_to_background().into_iter().filter(|r| r["pid"] != 102),
            &HashMap::new(),
            &HashMap::new(),
            &|_| None,
        );
        let parked = rows.iter().find(|s| s.pid == 101).unwrap();
        assert!(parked.status.starts_with("parked") && hidden(parked, &HashMap::new()));
    }

    #[test]
    fn a_moved_job_stays_the_users_once_its_terminal_closes() {
        let own = Own::new();
        let closed = || moved_to_background().into_iter().filter(|r| r["pid"] != 101);
        let job = |rows: &[Live]| rows.iter().find(|s| s.pid == 102).cloned().unwrap();
        let rows = super::rows(closed(), &own, &HashMap::new(), &|_| None);
        assert!(!hidden(&job(&rows), &own) && !job(&rows).is("s-rel"));

        let known: HashMap<String, String> = [("j1-fork".into(), "s-rel".into())].into();
        let j = job(&super::rows(closed(), &own, &known, &|_| None));
        assert!(!hidden(&j, &own) && j.is("s-rel") && !j.moved() && j.screen_pid() == 102);

        let fork = |rec: &Value| (rec["pid"] == 102).then(|| "s-rel".to_string());
        assert!(job(&super::rows(closed(), &own, &HashMap::new(), &fork)).is("s-rel"));
        let own: Own = [("s-rel".into(), "shikigami cleanup".into())].into();
        assert!(hidden(&job(&super::rows(closed(), &own, &known, &|_| None)), &own));

        let mut original = moved_to_background()[0].clone();
        original["parkedJobId"] = Value::Null;
        let rows = super::rows(closed().chain([original]), &Own::new(), &HashMap::new(), &fork);
        assert!(job(&rows).origin.is_empty() && rows.len() == 3 && find_in("0", &rows).is_none());
    }

    #[test]
    fn a_terminal_shows_the_job_its_window_names() {
        let mut recs = moved_to_background();
        recs[0]["parkedJobId"] = json!("j0");
        let on = |at: i64, names: &[&str]| {
            let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
            move |pid: i64| if pid == at { names.clone() } else { vec![] }
        };
        let eval = |recs: &[Value], clients: &[i64], showing: &dyn Fn(i64) -> Vec<String>| {
            let mut rows = super::rows(recs.iter().cloned(), &Own::new(), &HashMap::new(), &|_| None);
            viewers(&mut rows, clients, showing);
            rows
        };
        let job = |rows: &[Live]| rows.iter().find(|s| s.pid == 102).cloned().unwrap();
        let shown = eval(&recs, &[], &on(101, &["shikigami cleanup"]));
        assert!(
            job(&shown).elsewhere()
                && job(&shown).screen_pid() == 101
                && !shown.iter().find(|s| s.pid == 104).unwrap().elsewhere()
        );
        for names in [&["3 awaiting input · claude agents"][..], &["my work", "my work"]] {
            assert_eq!(job(&eval(&recs, &[], &on(101, names))).screen_pid(), 102);
        }
        assert_eq!(job(&eval(&recs, &[300], &on(300, &["kattach.sh", "shikigami cleanup"]))).screen_pid(), 300);
        assert_eq!(job(&eval(&recs, &[300], &on(301, &["shikigami cleanup"]))).screen_pid(), 102);
        recs.push(
            json!({"pid": 105, "sessionId": "j3-fork", "kind": "bg", "jobId": "j3", "name": "shikigami cleanup"}),
        );
        assert!(eval(&recs, &[], &on(101, &["shikigami cleanup"])).iter().all(|s| !s.elsewhere()));
    }

    #[test]
    fn a_turn_keeps_its_ids_when_its_rows_come_late() {
        let dir = std::env::temp_dir().join(format!("seimei-late-rows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let t0 = now() - 600.0;
        let at = |s: f64| {
            chrono::DateTime::from_timestamp(s as i64, 0).unwrap().format("%Y-%m-%dT%H:%M:%S.000Z").to_string()
        };
        let said = json!([{"type": "text", "text": "checking"}, {"type": "tool_use", "id": "t2", "name": "Bash", "input": {"command": "ls"}}]);
        let result = json!([{"type": "tool_result", "tool_use_id": "t2", "content": "ok"}]);
        let early = [
            json!({"type": "user", "uuid": "u1", "timestamp": at(t0), "message": {"role": "user", "content": "go"}}),
            json!({"type": "api-request-blob", "hash": "h3", "message": {"role": "assistant", "content": said}}),
            json!({"type": "api-request-blob", "hash": "h4", "message": {"role": "user", "content": result}}),
            json!({"type": "api-request", "querySource": "repl_main_thread", "keep": 2, "tail": ["h3", "h4"], "timestamp": at(t0 + 10.0)}),
        ];
        let late = [
            json!({"type": "assistant", "uuid": "a1", "timestamp": at(t0 + 5.0), "message": {"id": "m1", "role": "assistant", "content": [said[0]]}}),
            json!({"type": "assistant", "uuid": "a2", "timestamp": at(t0 + 5.0), "message": {"id": "m1", "role": "assistant", "content": [said[1]]}}),
            json!({"type": "user", "uuid": "a3", "timestamp": at(t0 + 9.0), "message": {"role": "user", "content": result}}),
        ];
        let ids = |lines: &[Value]| {
            std::fs::write(&path, lines.iter().map(|l| l.to_string() + "\n").collect::<String>()).unwrap();
            timeline(&path, None, 400)["events"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| (as_text(&e["type"]), as_text(&e["id"])))
                .collect::<Vec<_>>()
        };
        let before = ids(&early);
        assert!(before.len() == 4 && ids(&[&early[..], &late[..]].concat()) == before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_released_session_shows_whatever_its_name() {
        let own: Own = [("s-own".into(), "shikigami dev".into())].into();
        let cli = |name: &str, sid: &str| {
            let mut s = session(name, sid);
            s.rec["entrypoint"] = json!("cli");
            s
        };
        assert!(
            !hidden(&cli("shikigami cleanup", "s-rel"), &own)
                && !hidden(&cli("cleanup", "s-rel"), &own)
                && !hidden(&cli("my work", "s-user"), &own)
        );
        assert!(
            hidden(&cli("anything", "s-own"), &own)
                && hidden(&session("shikigami dev", "s-own"), &own)
                && hidden(&session("shikigami x", "s-other"), &own)
                && hidden(&session("seimei-dev", "s-dev"), &own)
                && !hidden(&session("my work", "s-user"), &own)
        );
        let mut parked = cli("shikigami cleanup", "s-rel");
        parked.rec["parkedJobId"] = json!("j1");
        assert!(hidden(&parked, &own));
    }

    #[test]
    fn ages_and_waits_read_short() {
        let t = now();
        assert_eq!(
            (ago(t - 5.0), ago(t - 190.0), ago(t - 7300.0), ago(t + 30.0)),
            ("5s ago".into(), "3 min ago".into(), "2 h ago".into(), "0s ago".into())
        );
    }

    #[test]
    fn session_sources_have_distinct_kinds_and_key_bands() {
        let srcs = sources();
        assert_eq!(srcs.iter().map(|s| s.kind()).collect::<Vec<_>>(), ["dsh", "vibe", "agy"]);
        for (src, pid) in srcs.iter().zip([dsh_web::key("s1"), vibe::key("s1"), agy::key("s1")]) {
            assert_eq!(
                (source_for_kind(src.kind()).map(|s| s.kind()), source_for_pid(pid).map(|s| s.kind())),
                (Some(src.kind()), Some(src.kind()))
            );
            let mut row = session("demo", "s1");
            (row.pid, row.kind, row.rec) = (pid, src.kind().into(), json!({src.kind(): {}}));
            assert!(source_for(&row).map(|s| s.kind()) == Some(src.kind()) && row.is_external());
        }
        assert!(
            source_for_kind("unknown").is_none()
                && source_for_pid(4242).is_none()
                && source_for(&session("demo", "s1")).is_none()
        );
    }

    #[test]
    fn probe_targets_wakes_on_new_transcript_and_external_sources() {
        let dir = std::env::temp_dir().join(format!("seimei-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (file, agy_compact, agy_full, vibe_dir, dsh_dir) = (
            dir.join("new.jsonl"),
            dir.join("transcript.jsonl"),
            dir.join("transcript_full.jsonl"),
            dir.join("vibe-s1"),
            dir.join("dsh-s1"),
        );
        std::fs::write(&agy_compact, "{}\n").unwrap();
        std::fs::create_dir_all(vibe_dir.join("journal")).unwrap();
        std::fs::write(vibe_dir.join("CURRENT"), "g1\n").unwrap();
        std::fs::create_dir_all(&dsh_dir).unwrap();
        std::fs::write(dsh_dir.join("events.jsonl"), "{}\n").unwrap();

        let ext = |kind: &'static str, sid: &str, pid: i64, rec: Value| {
            let mut r = session(kind, sid);
            (r.pid, r.kind, r.rec) = (pid, kind.into(), rec);
            FollowTarget::External { pid, kind, row: Box::new(r) }
        };
        let (ap, vp, dp) = (agy::key("a1"), vibe::key("v1"), dsh_web::key("d1"));
        let targets = vec![
            FollowTarget::File { pid: 100, path: file.clone() },
            ext("agy", "a1", ap, json!({"agy": {"transcript": agy_compact}})),
            ext("vibe", "v1", vp, json!({"vibe": {"dir": vibe_dir}})),
            ext("dsh", "d1", dp, json!({"dsh": {"dir": dsh_dir, "port": 0, "token": "", "session": "d1"}})),
        ];
        let mut prev = HashMap::new();
        assert!(
            grown(&mut prev, &probe_targets(&targets, 1)).is_empty()
                && grown(&mut prev, &probe_targets(&targets, 2)).is_empty()
        );
        std::fs::write(&file, "{\"type\":\"user\"}\n").unwrap();
        std::fs::write(&agy_full, "{\"step_index\":0}\n").unwrap();
        std::fs::write(vibe_dir.join("journal/0001.jsonl"), "{\"type\":\"delta\"}\n").unwrap();
        std::fs::write(dsh_dir.join("events.jsonl"), "{}\n{\"seq\":2}\n").unwrap();
        let (mut woke, mut want) = (grown(&mut prev, &probe_targets(&targets, 3)), vec![100, ap, vp, dp]);
        woke.sort();
        want.sort();
        assert_eq!(woke, want);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sig_changes_when_session_id_or_question_id_changes() {
        let base = vec![
            json!({"pid": 10, "name": "work", "status": "waiting", "line": "hi", "ask": "ok?", "ask_detail": {"tool_id": "t1"}, "session_id": "s1"}),
        ];
        let mut r2 = base.clone();
        r2[0]["session_id"] = json!("s2");
        let mut r3 = base.clone();
        r3[0]["ask_detail"]["tool_id"] = json!("t2");
        assert!(list_sig(&base) != list_sig(&r2) && list_sig(&base) != list_sig(&r3));
    }

    #[test]
    fn timeline_attaches_full_command_only_when_it_differs_from_summary() {
        let dir = std::env::temp_dir().join(format!("seimei-tl-cmd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let row = json!({"type": "assistant", "uuid": "u1", "timestamp": "2026-11-28T12:00:00Z", "message": {"content": [
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}},
            {"type": "tool_use", "id": "t2", "name": "Bash", "input": {"command": "echo hi\necho bye"}}
        ]}});
        std::fs::write(&path, format!("{row}\n")).unwrap();
        let evs = timeline(&path, None, 20)["events"].as_array().unwrap().clone();
        assert!(
            evs.len() == 2
                && evs[0]["summary"] == "ls"
                && evs[0].get("command").is_none()
                && evs[1]["summary"] == "echo hi"
                && evs[1]["command"] == "echo hi\necho bye"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_spawn_argv_and_terminal_cmd_validate_and_quote() {
        let agents = std::collections::BTreeMap::from([(
            "agy".into(),
            crate::workers::Agent {
                command: "/usr/bin/agy".into(),
                models: vec!["gemini-pro".into(), "gemini-flash".into()],
                ..Default::default()
            },
        )]);
        let spec = SpawnSpec {
            cwd: "/tmp/my repo".into(),
            harness: None,
            model: Some("sonnet".into()),
            effort: Some("high".into()),
            title: Some("dev box".into()),
            prompt: Some("check logs".into()),
        };
        let argv = build_spawn_argv(&spec, "/usr/bin/agent", &agents).unwrap();
        assert_eq!(
            argv,
            vec!["/usr/bin/agent", "--model", "sonnet", "--effort", "high", "--name", "dev box", "check logs"]
        );
        let acp_spec = SpawnSpec {
            cwd: "/tmp".into(),
            harness: Some("acp:agy".into()),
            model: Some("gemini-pro".into()),
            prompt: Some("hi".into()),
            ..Default::default()
        };
        assert_eq!(
            build_spawn_argv(&acp_spec, "/usr/bin/agent", &agents).unwrap(),
            vec!["/usr/bin/agy", "--model", "gemini-pro", "hi"]
        );
        for bad in [
            SpawnSpec { effort: Some("ultra".into()), ..Default::default() },
            SpawnSpec { harness: Some("acp:nope".into()), ..Default::default() },
            SpawnSpec { harness: Some("acp:agy".into()), model: Some("wrong".into()), ..Default::default() },
        ] {
            assert!(build_spawn_argv(&bad, "/usr/bin/agent", &agents).is_err());
        }
        let detach = vec!["systemd-run".into(), "--user".into(), "--scope".into(), "--".into()];
        assert_eq!(
            build_terminal_cmd("term --dir {cwd} --title {title}", "/tmp/my repo", "dev box", &argv, &detach).unwrap(),
            vec![
                "systemd-run",
                "--user",
                "--scope",
                "--",
                "term",
                "--dir",
                "/tmp/my repo",
                "--title",
                "dev box",
                "/usr/bin/agent",
                "--model",
                "sonnet",
                "--effort",
                "high",
                "--name",
                "dev box",
                "check logs"
            ]
        );
    }

    #[test]
    fn session_close_refuses_unsafe_pids_and_terminates_child_cleanly() {
        assert!(
            terminate_session_pid(0, false).is_err()
                && terminate_session_pid(1, false).is_err()
                && terminate_session_pid(std::process::id() as i64, false).is_err()
        );
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i64;
        let how = terminate_session_pid(pid, false).unwrap();
        let _ = child.wait();
        assert!((how.contains("SIGTERM") || how.contains("exited")) && !procfs::alive(pid));
    }
}

//! Live agent session discovery, listing, timelines, inbox relays, and spawn/close helpers.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use regex::Regex;
use seimei_proto::BoxFuture;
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
        format!("uds:{}", sock.unwrap_or_else(|| format!("/run/user/{}/cc-socks/{}.sock", crate::sys::uid(), self.pid)))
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

pub struct SessionRegistry;
static REGISTRY: SessionRegistry = SessionRegistry;

pub fn registry() -> &'static SessionRegistry {
    &REGISTRY
}

impl SessionRegistry {
    pub fn find_user(&self, own: &Own, pid: i64) -> Option<Live> {
        if let Some(src) = source_for_pid(pid) {
            src.scan(own).into_iter().find(|x| x.pid == pid)
        } else {
            live(own).into_iter().find(|x| x.pid == pid && !hidden(x, own))
        }
    }
    pub fn for_row(&self, row: &Live) -> RowOps {
        RowOps(source_for(row))
    }
}

pub struct RowOps(Option<&'static dyn SessionSource>);

impl RowOps {
    pub fn fresh_info(&self, cached: Option<Value>, sess: &Live) -> Value {
        if self.0.is_some() {
            let mut row = outside_row(sess, cached.as_ref().map_or(Value::Null, |r| r["project"].clone()));
            if let Some(c) = cached {
                (row["archived"], row["adoptable"]) = (c["archived"].clone(), c["adoptable"].clone());
            }
            row["session_id"] = json!(sess.session_id);
            return row;
        }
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

    pub fn page(&self, sess: &Live, from: Option<u64>) -> Result<SessionPage, String> {
        if let Some(src) = self.0 {
            let ((via, reach), (timeline, open)) = (src.page_transport(sess), src.page(sess, from)?);
            return Ok(SessionPage {
                timeline,
                ask: open["ask"].clone(),
                doing: open["doing"].clone(),
                live: Value::Null,
                via,
                reach,
                stoppable: None,
            });
        }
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

    pub fn stop(&self, sess: &Live) -> BoxFuture<Result<(), String>> {
        if let Some(src) = self.0 {
            return src.stop(sess);
        }
        let (spid, elsewhere, name, is_bg) =
            (sess.screen_pid(), sess.elsewhere(), sess.name.clone(), sess.rec["kind"] == "bg");
        Box::pin(async move {
            if is_bg && !elsewhere {
                return Err("Cannot interrupt a background session without an open terminal.".into());
            }
            terminal::interrupt(spid, elsewhere.then_some(name.as_str())).await
        })
    }

    pub fn send(&self, sess: &Live, text: &str, mode: &str) -> BoxFuture<Result<SendOutcome, String>> {
        if let Some(src) = self.0 {
            return src.send(sess, text);
        }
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
        inspect(pid, fds.flatten().filter_map(|f| std::fs::read_link(f.path()).ok()).collect(), &mut out);
    }
    out
}

pub fn outside_brief(last: &str, open: &[OpenCall]) -> Value {
    let line: String = last.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect();
    let (mut ask, mut doing) = (Value::Null, Value::Null);
    for c in open {
        if c.is_ask {
            ask = transcripts::question(&c.input);
            (ask["answerable"], ask["tool_id"], ask["since"]) = (json!(false), json!(c.id), json!(c.since));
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
            let dir = path.parent().unwrap();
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
            r.chars().skip(n.saturating_sub(300)).collect::<String>().rsplit('\r').next().unwrap_or("").to_string()
        })
        .filter(|r| !r.trim().is_empty())
        .collect();
    rows[rows.len().saturating_sub(lines)..].to_vec()
}

type ScreenAskMap = HashMap<i64, (f64, Option<Value>)>;
static SCREEN_ASKS: LazyLock<Mutex<ScreenAskMap>> = LazyLock::new(Default::default);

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
enum FollowTarget {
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
        out.push(json!({
            "pid": s.pid, "name": s.name, "session_id": s.session_id,
            "status": rec["status"].as_str().unwrap_or("?"),
            "waiting_for": rec["waitingFor"], "waiting_text": waiting_text(rec["waitingFor"].as_str()),
            "since": s.since, "active": s.active, "cwd": s.cwd, "kind": s.kind,
            "question": ask.is_some(),
            "ask": first.map_or(Value::Null, |q| if q.is_null() { json!("") } else { q }),
            "project": project, "line": b.get("line").cloned().unwrap_or_else(|| json!("")),
            "context": b["context"], "doing": b["doing"], "model": model, "effort": b["effort"],
            "ask_detail": ask, "job": if rec["kind"] == "bg" { rec["jobId"].clone() } else { Value::Null },
            "moved_from": if s.origin.is_empty() { Value::Null } else { json!({"session_id": s.origin, "pid": s.origin_pid}) },
            "screen": s.screen_pid(), "proc_start": rec["procStart"], "reach": reach,
            "stoppable": reach.is_none() && (rec["kind"] != "bg" || s.elsewhere()),
        }));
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
    json!({
        "pid": s.pid, "name": s.name, "session_id": s.session_id,
        "status": status, "waiting_for": waiting, "waiting_text": wt,
        "since": s.since, "active": s.active, "cwd": s.cwd, "kind": s.kind,
        "question": !ask.is_null(), "ask": if ask.is_null() { Value::Null } else { ask["questions"][0]["question"].clone() },
        "project": project, "line": line, "context": null, "doing": s.rec["doing"],
        "model": s.rec["model"], "effort": null, "ask_detail": ask,
        "job": null, "moved_from": null, "screen": s.pid,
        "proc_start": holder.and_then(procfs::stat).map(|st| st.start.to_string()),
        "reach": s.rec["reach"], "stoppable": src.is_some_and(|x| x.can_stop(s)),
        "holder": holder, "inbox": src.map_or(Value::Null, |x| x.inbox_path(s)),
    })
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
            let st = self.seen.get_mut(&pid).unwrap();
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
            let st = self.seen.remove(&pid).unwrap();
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
        let (mut stamps, mut tick): (HashMap<i64, u64>, u64) = (HashMap::new(), 0);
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
            let now = tokio::task::spawn_blocking(move || {
                targets.iter().filter_map(|t| t.fingerprint(cur)).collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let woke: Vec<i64> = now
                .iter()
                .filter(|(pid, fp)| stamps.get(pid).is_some_and(|old| old != fp))
                .map(|(pid, _)| *pid)
                .collect();
            stamps = now.into_iter().collect();
            for pid in woke {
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
        // SAFETY: setsid moves the child into a session of its own between fork and exec.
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
    // SAFETY: kill delivers a POSIX signal to the validated pid.
    if unsafe { libc::kill(pid as i32, libc::SIGTERM) } != 0 {
        let err = std::io::Error::last_os_error();
        return if err.raw_os_error() == Some(libc::ESRCH) {
            Ok("already exited")
        } else {
            Err(format!("could not signal pid {pid}: {err}"))
        };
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

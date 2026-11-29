//! The user's sessions in a running dsh web server: found by the session locks its process holds, read and messaged through its HTTP API.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use seimei_proto::BoxFuture;
use serde_json::{Value, json};

use crate::sessions::{self, Live, OpenCall, Own, Pending, SendOutcome, SessionSource};
use crate::transcripts::summary;
use crate::util::{as_text, b64url, b64url_decode, chars, now, stamp, text_parts, uuid4};

/// The kind its rows carry in the session list.
pub const KIND: &str = "dsh";
/// Synthetic PID key band for dsh web sessions.
const BAND: i64 = 1;
/// dsh's question tool: an open call is a question waiting for the user.
const ASK: &str = "ask_user_question";
/// A tool result on the page, at most.
const RESULT: usize = 4000;

/// SessionSource implementation for dsh web.
pub struct Source;
pub static SOURCE: Source = Source;

/// Cached API fingerprint per session id so intermediate follow ticks avoid remote calls.
static API_STAMPS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

/// A running `dsh web` process and the sessions it holds open.
pub struct Server {
    pub pid: i64,
    pub port: u16,
    /// dsh's home folder, which holds the sessions and the credentials.
    pub home: PathBuf,
    pub held: Vec<String>,
    /// Session directories by session id, for fast disk-change detection in `follow`.
    pub dirs: HashMap<String, PathBuf>,
}

/// A `dsh web` command line: the dsh launcher, then `web`.
fn is_web(args: &[String]) -> bool {
    let at = args.iter().position(|a| Path::new(a).file_name().is_some_and(|n| n == "dsh"));
    at.is_some_and(|i| args.get(i + 1).is_some_and(|a| a == "web"))
}

/// The dsh home and the session id of an open file, when it is a session's lock: <home>/sessions/<workspace>/<session>/session.lock.
fn lock_session(path: &Path) -> Option<(PathBuf, String)> {
    if path.file_name()? != "session.lock" {
        return None;
    }
    let dir = path.parent()?;
    let sid = dir.file_name()?.to_str()?;
    let sessions = dir.parent()?.parent()?;
    if !sid.starts_with("session-") || sessions.file_name()? != "sessions" {
        return None;
    }
    Some((sessions.parent()?.to_path_buf(), sid.to_string()))
}

/// The port of the first socket in `inodes` that listens on 127.0.0.1, from a /proc/<pid>/net/tcp table.
fn listen_port(table: &str, inodes: &HashSet<u64>) -> Option<u16> {
    for line in table.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (Some(local), Some(state), Some(inode)) = (f.get(1), f.get(3), f.get(9)) else { continue };
        let Some((ip, port)) = local.split_once(':') else { continue };
        if ip == "0100007F" && *state == "0A" && inode.parse().is_ok_and(|i| inodes.contains(&i)) {
            return u16::from_str_radix(port, 16).ok();
        }
    }
    None
}

/// Every running `dsh web` server that holds a session and listens on 127.0.0.1.
pub fn servers() -> Vec<Server> {
    sessions::scan_proc_fds(is_web, |pid, links, out| {
        let (mut home, mut held, mut dirs, mut inodes) = (None, vec![], HashMap::new(), HashSet::new());
        for link in links {
            let name = link.to_string_lossy();
            if let Some(n) = name.strip_prefix("socket:[").and_then(|n| n.strip_suffix(']')) {
                inodes.extend(n.parse::<u64>().ok());
            } else if let Some((h, sid)) = lock_session(&link) {
                home = Some(h);
                if let Some(dir) = link.parent() {
                    dirs.insert(sid.clone(), dir.to_path_buf());
                }
                held.push(sid);
            }
        }
        let table = std::fs::read_to_string(format!("/proc/{pid}/net/tcp")).unwrap_or_default();
        if let (Some(home), Some(port)) = (home, listen_port(&table, &inodes)) {
            held.sort();
            out.push(Server { pid, port, home, held, dirs });
        }
    })
}

/// The secret dsh web signs its browser cookies with, from <home>/.credentials.yaml.
fn secret(home: &Path) -> Result<Vec<u8>, String> {
    let file = home.join(".credentials.yaml");
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let at = text.find("client-connection/browser-session:").ok_or("dsh web has not signed in a browser yet")?;
    let line = text[at..].lines().map(str::trim).find(|l| l.starts_with("secret:")).ok_or("no cookie secret")?;
    let value = line["secret:".len()..].trim().trim_matches(['"', '\'']);
    b64url_decode(value).filter(|s| s.len() == 32).ok_or_else(|| "the cookie secret has an unknown format".into())
}

/// A browser cookie for `authority` (127.0.0.1:<port>), as dsh web mints one after its token login: the API takes no other credential.
fn cookie(secret: &[u8], authority: &str, now_ms: i64) -> String {
    let payload =
        json!({"version": 1, "authority": authority, "issuedAt": now_ms - 60_000, "expiresAt": now_ms + 600_000});
    let body = b64url(payload.to_string().as_bytes());
    let key = openssl::pkey::PKey::hmac(secret).expect("hmac key");
    let mut signer = openssl::sign::Signer::new(openssl::hash::MessageDigest::sha256(), &key).expect("hmac");
    let sig = signer.sign_oneshot_to_vec(body.as_bytes()).expect("hmac");
    format!("dsh-auth-{}=v1.{body}.{}", b64url(&openssl::sha::sha256(authority.as_bytes())), b64url(&sig))
}

/// One Remote call (`session/list`, ...): its value, or the server's error.
fn call(s: &Server, method: &str, args: Value) -> Result<Value, String> {
    call_timeout(s, method, args, Duration::from_secs(20))
}

fn call_timeout(s: &Server, method: &str, args: Value, read_timeout: Duration) -> Result<Value, String> {
    let authority = format!("127.0.0.1:{}", s.port);
    let cookie = cookie(&secret(&s.home)?, &authority, (now() * 1000.0) as i64);
    let body =
        json!({"type": "client-request", "rpcId": uuid4(), "method": method, "payload": {"args": args}}).to_string();
    // HTTP/1.0: the server answers without chunks and closes, so the body is all that follows the headers.
    let req = format!(
        "POST /api/{method} HTTP/1.0\r\nHost: {authority}\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let addr: SocketAddr = authority.parse().map_err(|e| format!("{e}"))?;
    let fail = |e: std::io::Error| format!("dsh web on port {}: {e}", s.port);
    let mut conn = TcpStream::connect_timeout(&addr, Duration::from_secs(2).min(read_timeout)).map_err(fail)?;
    conn.set_read_timeout(Some(read_timeout)).map_err(fail)?;
    conn.write_all(req.as_bytes()).map_err(fail)?;
    let mut raw = vec![];
    conn.read_to_end(&mut raw).map_err(fail)?;
    let raw = String::from_utf8_lossy(&raw);
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head.split_whitespace().nth(1).unwrap_or("?");
    if status != "200" {
        return Err(format!("dsh web answered {status}: {}", chars(body.trim(), 200)));
    }
    let v: Value = serde_json::from_str(body).map_err(|e| format!("dsh web sent no JSON: {e}"))?;
    match v["result"]["ok"].as_bool() {
        Some(true) => Ok(v["result"]["value"].clone()),
        _ => Err(format!("{}: {}", as_text(&v["result"]["error"]["code"]), as_text(&v["result"]["error"]["message"]))),
    }
}

/// The session's status, from its state and its last events: waiting on the user, busy, failed or idle.
fn status(state: &Value, events: &[Value]) -> String {
    let pending = state["pendingInput"].as_array().cloned().unwrap_or_default();
    if pending.contains(&json!("question")) {
        return "waiting: question".into();
    }
    if pending.contains(&json!("approval")) {
        return "waiting: approval".into();
    }
    if state["running"] == true {
        return "busy".into();
    }
    let last = events.iter().rev().find(|e| e["type"] == "turn/end" || e["type"] == "turn/start");
    match last {
        Some(e) if e["data"]["reason"]["kind"] == "error" => {
            format!("failed: {}", chars(&as_text(&e["data"]["reason"]["error"]["message"]), 160))
        }
        _ => "idle".into(),
    }
}

/// The last events of a session, oldest first: at least `turns` turns and `messages` messages.
fn events(s: &Server, sid: &str, turns: usize, messages: usize) -> Result<Vec<Value>, String> {
    let window = json!({"minMessages": messages, "minTurns": turns});
    let req = json!({"address": {"kind": "session", "sessionId": sid}, "maxMessages": 100, "turnWindow": window});
    let page = call(s, "session/events", json!({"request": req}))?;
    Ok(page["records"].as_array().into_iter().flatten().map(|r| r["event"].clone()).collect())
}

/// Whether a session list key is a dsh session's.
pub fn is_key(pid: i64) -> bool {
    sessions::in_key_band(BAND, pid)
}

/// The key a dsh session's row has in the session list where other rows have a pid: above any pid, and the same on every scan.
pub fn key(sid: &str) -> i64 {
    sessions::synthetic_key(BAND, sid)
}

/// The tool calls still open at the end of the events: a turn's end cuts off what it left open.
fn open_calls(evs: &[Value]) -> Vec<OpenCall> {
    let mut open: Vec<&Value> = vec![];
    for e in evs {
        match e["type"].as_str().unwrap_or("") {
            "tool/call" => open.push(e),
            "tool/result" => open.retain(|c| c["data"]["callId"] != e["data"]["message"]["toolCallId"]),
            "turn/end" => open.clear(),
            _ => {}
        }
    }
    open.into_iter()
        .map(|c| {
            let inp = input(c);
            let name = as_text(&c["data"]["name"]);
            let what = summary(&inp);
            OpenCall {
                id: as_text(&c["data"]["callId"]),
                since: c["time"].as_f64().unwrap_or(0.0) / 1000.0,
                ts: stamp(&c["time"]),
                is_ask: name == ASK,
                name,
                input: inp,
                what,
            }
        })
        .collect()
}

fn input(call: &Value) -> Value {
    serde_json::from_str(call["data"]["arguments"].as_str().unwrap_or("")).unwrap_or(json!({}))
}

/// What the lists show of a session's last turn, in the shape of a transcript's brief: its last line, the call it runs and its open question.
fn brief(evs: &[Value]) -> Value {
    let last = evs
        .iter()
        .rev()
        .filter(|e| e["type"] == "assistant/message")
        .map(|e| text_parts(&e["data"]["message"]["content"]))
        .find(|t| !t.is_empty())
        .unwrap_or_default();
    sessions::outside_brief(&last, &open_calls(evs))
}

/// The sessions the servers hold, as bare rows that reach them without reading them: for their sockets.
pub fn held(own: &Own) -> Vec<Live> {
    let mut out = vec![];
    for s in servers() {
        for sid in s.held.iter().filter(|sid| !own.contains_key(*sid)) {
            let dir = s.dirs.get(sid);
            out.push(Live {
                name: sid.clone(),
                pid: key(sid),
                session_id: sid.clone(),
                status: String::new(),
                since: 0.0,
                active: 0.0,
                cwd: String::new(),
                kind: KIND.into(),
                rec: json!({"dsh": {"port": s.port, "home": s.home, "server": s.pid, "dir": dir}}),
                origin: String::new(),
                origin_pid: 0,
                view_pid: 0,
            });
        }
    }
    out
}

/// The sessions the servers hold, as rows of the session list; seimei's own are left out.
fn rows(s: &Server, own: &Own) -> Vec<Live> {
    let held: Vec<&String> = s.held.iter().filter(|sid| !own.contains_key(*sid)).collect();
    if held.is_empty() {
        return vec![];
    }
    // A server seimei cannot read still lists its sessions, with the reason as their status.
    let (items, fault) = match call(s, "session/list", json!({"_request": {}})) {
        Ok(v) => (v["items"].as_array().cloned().unwrap_or_default(), None),
        Err(e) => (vec![], Some(e)),
    };
    let mut out = vec![];
    for sid in held {
        let item = items.iter().find(|i| i["sessionId"] == json!(sid)).cloned().unwrap_or_default();
        // A subagent's session belongs to its parent's row.
        if item["origin"] == "subagent" {
            continue;
        }
        let values = &item["projections"]["values"];
        let (state, recent) = match &fault {
            None => (
                call(s, "session/state", json!({"request": {"sessionId": sid}})).unwrap_or_default(),
                events(s, sid, 1, 1).unwrap_or_default(),
            ),
            Some(_) => (Value::Null, vec![]),
        };
        let idle = state["running"] == false && state["pendingInput"].as_array().is_some_and(|p| p.is_empty());
        let ended = recent.iter().rev().find(|e| e["type"] == "turn/end").and_then(|e| e["time"].as_f64());
        let active = item["updatedAt"].as_f64().unwrap_or(0.0) / 1000.0;
        let title = values["title"].as_str().filter(|t| !t.trim().is_empty());
        let mut rec = brief(&recent);
        rec["sessionId"] = json!(sid);
        rec["dsh"] = json!({
            "port": s.port,
            "home": s.home,
            "server": s.pid,
            "dir": s.dirs.get(sid),
            "inbox": sessions::inbox_path(KIND, sid),
        });
        out.push(Live {
            name: title.map_or_else(|| format!("dsh {}", chars(sid.trim_start_matches("session-"), 8)), String::from),
            pid: key(sid),
            session_id: sid.clone(),
            status: fault.as_ref().map_or_else(|| status(&state, &recent), |e| format!("unreadable: {e}")),
            since: ended.filter(|_| idle).map_or(active, |t| t / 1000.0),
            active,
            cwd: item["cwd"].as_str().map_or_else(|| as_text(&values["workingDirectory"]), String::from),
            kind: KIND.into(),
            rec,
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
        });
    }
    out
}

/// The user's sessions open in a dsh web server, newest activity first.
pub fn live(own: &Own) -> Vec<Live> {
    let mut out: Vec<Live> = servers().iter().flat_map(|s| rows(s, own)).collect();
    out.sort_by(|a, b| b.active.total_cmp(&a.active));
    out
}

/// The server a row's session is open in.
fn server_of(row: &Live) -> Result<Server, String> {
    let d = &row.rec["dsh"];
    let port = d["port"].as_u64().and_then(|p| u16::try_from(p).ok()).ok_or("not a dsh session")?;
    let home = PathBuf::from(as_text(&d["home"]));
    Ok(Server { pid: d["server"].as_i64().unwrap_or(0), port, home, held: vec![], dirs: HashMap::new() })
}

/// Last prompts and assistant texts, open questions and tool calls still running, in the shape of `sessions::peek`.
pub fn peek(row: &Live, count: usize) -> Result<Value, String> {
    // Turns of tool calls alone have no text: read on until enough messages for both sides.
    Ok(read(&events(&server_of(row)?, &row.session_id, count, count * 8)?, count))
}

/// What peek shows of a session's events, oldest first.
fn read(evs: &[Value], count: usize) -> Value {
    let (mut users, mut texts) = (vec![], vec![]);
    for e in evs {
        let (d, t) = (&e["data"], stamp(&e["time"]));
        if e["type"] == "user/message" && d["source"]["kind"] == "user" {
            users.push((t, text_parts(&d["content"])));
        } else if e["type"] == "assistant/message" {
            let said = text_parts(&d["message"]["content"]);
            if !said.is_empty() {
                texts.push((t, said));
            }
        }
    }
    let pending: Vec<Pending> = open_calls(evs).into_iter().map(|c| (c.id, c.ts, c.name, c.input)).collect();
    sessions::peek_value(&users, &texts, pending, ASK, count)
}

/// The events of a session as the page draws a transcript's: prompts, texts, tool calls and their results, failed turns.
fn page_events(evs: &[Value]) -> Vec<Value> {
    let mut out = vec![];
    for e in evs {
        let (d, t, seq) = (&e["data"], e["time"].as_f64().unwrap_or(0.0) / 1000.0, as_text(&e["seq"]));
        match e["type"].as_str().unwrap_or("") {
            "user/message" if d["source"]["kind"] == "user" => {
                out.push(json!({"id": format!("d{seq}"), "type": "user", "text": chars(&text_parts(&d["content"]), 8000), "t": t}));
            }
            "assistant/message" => {
                // The model's reasoning comes before its reply: the page folds it away until tapped.
                let parts = d["message"]["content"].as_array().into_iter().flatten().enumerate();
                for (i, c) in parts.filter(|(_, c)| c["type"] == "reasoning") {
                    let thought = c["text"].as_str().unwrap_or("").trim();
                    if !thought.is_empty() {
                        out.push(json!({"id": format!("d{seq}:{i}"), "type": "reasoning", "text": chars(thought, 20000), "t": t}));
                    }
                }
                let said = text_parts(&d["message"]["content"]);
                if !said.is_empty() {
                    out.push(
                        json!({"id": format!("d{seq}"), "type": "assistant", "text": chars(&said, 20000), "t": t}),
                    );
                }
            }
            "tool/call" => {
                let id = as_text(&d["callId"]);
                let inp = input(e);
                let sum = summary(&inp);
                let mut ev = json!({"id": id, "type": "tool", "name": d["name"], "tool_id": id, "summary": sum, "t": t});
                if let Some(cmd) = crate::transcripts::full_command(&inp, &sum) {
                    ev["command"] = json!(cmd);
                }
                out.push(ev);
            }
            "tool/result" => {
                let (id, text) = (as_text(&d["message"]["toolCallId"]), text_parts(&d["message"]["content"]));
                let text =
                    if text.chars().count() <= RESULT { text } else { format!("{}\n[...]", chars(&text, RESULT)) };
                out.push(json!({"id": format!("r:{id}"), "type": "tool_result", "tool_id": id,
                    "error": d["message"]["isError"] == true, "text": text, "t": t}));
            }
            "turn/end" if d["reason"]["kind"] != "completed" => {
                let why = match d["reason"]["kind"].as_str() {
                    Some("error") => format!("Failed: {}", chars(&as_text(&d["reason"]["error"]["message"]), 300)),
                    _ => "Interrupted".into(),
                };
                out.push(json!({"id": format!("d{seq}"), "type": "system", "text": why, "t": t}));
            }
            _ => {}
        }
    }
    out
}

/// The session's page from event `from` on, else its last turns: {events, next, reset}, as `sessions::timeline` answers for a transcript.
/// next is dsh's event cursor; a page too far behind to extend gets the last turns again, with reset.
pub fn timeline(row: &Live, from: Option<u64>) -> Result<Value, String> {
    let s = server_of(row)?;
    let address = json!({"kind": "session", "sessionId": row.session_id});
    if let Some(from) = from {
        let page = call(&s, "session/events", json!({"request": {"address": address, "maxMessages": 60}}))?;
        let evs: Vec<Value> = page["records"].as_array().into_iter().flatten().map(|r| r["event"].clone()).collect();
        let first = evs.first().and_then(|e| e["seq"].as_u64()).unwrap_or(0);
        let cursor = page["cursor"].as_u64().unwrap_or(from);
        if cursor >= from && (first <= from + 1 || page["hasMore"] == false) {
            let new: Vec<Value> = evs.into_iter().filter(|e| e["seq"].as_u64().is_some_and(|q| q > from)).collect();
            return Ok(json!({"events": page_events(&new), "next": cursor, "reset": false}));
        }
    }
    let window = json!({"minMessages": 40, "minTurns": 5});
    let page =
        call(&s, "session/events", json!({"request": {"address": address, "maxMessages": 100, "turnWindow": window}}))?;
    let evs: Vec<Value> = page["records"].as_array().into_iter().flatten().map(|r| r["event"].clone()).collect();
    let cursor = page["cursor"].as_u64().unwrap_or_else(|| from.unwrap_or(0));
    Ok(json!({"events": page_events(&evs), "next": cursor, "reset": from.is_some()}))
}

/// The open question and the running call, read now: what the session's page shows under its events.
pub fn now_open(row: &Live) -> Result<Value, String> {
    Ok(brief(&events(&server_of(row)?, &row.session_id, 1, 1)?))
}

/// Give the session the user's message as their own prompt: into its running turn at its next step, else as a new turn.
pub fn send(row: &Live, text: &str) -> Result<String, String> {
    let s = server_of(row)?;
    let sid = &row.session_id;
    let state = call(&s, "session/state", json!({"request": {"sessionId": sid}}))?;
    let mode = if state["running"] == true { "steer" } else { "queue" };
    let req = json!({"requestId": uuid4(), "sessionId": sid, "mode": mode,
        "content": [{"type": "text", "text": text}]});
    call(&s, "session/prompt", json!({"request": req}))?;
    let pending = state["pendingInput"].as_array().is_some_and(|p| !p.is_empty());
    Ok(match (mode, pending) {
        (_, true) => "queued: it waits for the user in dsh web, and takes the message once that is answered".into(),
        ("steer", _) => "into its running turn, at its next step".into(),
        _ => "as a new turn".into(),
    })
}

/// Interrupt the session's running turn through dsh web's cancel endpoint.
pub fn cancel(row: &Live) -> Result<(), String> {
    let s = server_of(row)?;
    call(&s, "session/cancel", json!({"request": {"sessionId": row.session_id}}))?;
    Ok(())
}

/// Lightweight API state fingerprint for `follow`, throttled to every 4th tick (~1 s).
fn api_stamp(row: &Live, tick: u64) -> u64 {
    if !tick.is_multiple_of(4)
        && let Some(&cached) = API_STAMPS.lock().unwrap().get(&row.session_id)
    {
        return cached;
    }
    let stamp = (|| -> Option<u64> {
        let s = server_of(row).ok()?;
        let address = json!({"kind": "session", "sessionId": row.session_id});
        let page = call_timeout(
            &s,
            "session/events",
            json!({"request": {"address": address, "maxMessages": 1}}),
            Duration::from_secs(1),
        )
        .ok()?;
        let mut h = DefaultHasher::new();
        page["cursor"].as_u64().hash(&mut h);
        page["records"].as_array().and_then(|a| a.last()).and_then(|r| r["event"]["seq"].as_u64()).hash(&mut h);
        Some(h.finish().max(1))
    })()
    .unwrap_or(0);
    let mut cache = API_STAMPS.lock().unwrap();
    if cache.len() > 200 {
        cache.clear();
    }
    cache.insert(row.session_id.clone(), stamp);
    stamp
}

impl SessionSource for Source {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn app(&self) -> &'static str {
        "dsh web"
    }

    fn key_band(&self) -> i64 {
        BAND
    }

    fn scan(&self, own: &Own) -> Vec<Live> {
        live(own)
    }

    fn inbox_rows(&self, own: &Own) -> Vec<Live> {
        held(own)
    }

    fn pid_text(&self, row: &Live) -> String {
        format!("dsh web pid {}", as_text(&row.rec["dsh"]["server"]))
    }

    fn page_transport(&self, _row: &Live) -> (Option<&'static str>, Value) {
        (Some("dsh"), Value::Null)
    }

    fn peek(&self, row: &Live, count: usize) -> Result<Value, String> {
        peek(row, count)
    }

    fn page(&self, row: &Live, from: Option<u64>) -> Result<(Value, Value), String> {
        Ok((timeline(row, from)?, now_open(row)?))
    }

    fn send(&self, row: &Live, text: &str) -> BoxFuture<Result<SendOutcome, String>> {
        let row = row.clone();
        let text = text.to_string();
        Box::pin(async move {
            let how = tokio::task::spawn_blocking(move || send(&row, &text)).await.map_err(|e| e.to_string())??;
            Ok(SendOutcome { via: Some("dsh"), note: Some(how) })
        })
    }

    fn can_stop(&self, _row: &Live) -> bool {
        true
    }

    fn stop(&self, row: &Live) -> BoxFuture<Result<(), String>> {
        let row = row.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || cancel(&row)).await.map_err(|e| e.to_string())?
        })
    }

    fn fingerprint(&self, row: &Live, tick: u64) -> Option<u64> {
        let disk = row.rec["dsh"]["dir"].as_str().map(Path::new).map_or(0, sessions::dir_stamp);
        let api = api_stamp(row, tick);
        Some(sessions::mix_stamps(&[disk, api]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_web_server_is_the_launcher_then_web() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_web(&args(&["node", "/usr/local/bin/dsh", "web", "--no-open"])));
        assert!(is_web(&args(&["dsh", "web"])));
        assert!(!is_web(&args(&["node", "/usr/local/bin/dsh", "acp"])));
        assert!(!is_web(&args(&["node", "/srv/web/dsh-tool.js", "web"])));
    }

    #[test]
    fn a_lock_names_the_home_and_the_session() {
        let lock = Path::new("/h/.dsh/sessions/--h-x--/session-abc/session.lock");
        assert_eq!(lock_session(lock), Some((PathBuf::from("/h/.dsh"), "session-abc".into())));
        assert_eq!(lock_session(Path::new("/h/.dsh/sessions/--h-x--/session-abc/session.v4.jsonl.zstd")), None);
        assert_eq!(lock_session(Path::new("/h/.dsh/other/--h-x--/session-abc/session.lock")), None);
    }

    #[test]
    fn the_port_is_the_loopback_listener_of_its_own_sockets() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
            0: 0100007F:0C08 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 111 1\n\
            1: 0100007F:9379 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 222 1\n\
            2: 0100007F:9379 0100007F:D2F0 01 00000000:00000000 00:00000000 00000000  1000        0 333 1\n";
        assert_eq!(listen_port(table, &HashSet::from([222, 333])), Some(0x9379));
        assert_eq!(listen_port(table, &HashSet::from([333])), None);
    }

    #[test]
    fn the_cookie_is_signed_as_dsh_web_signs_it() {
        // The value a Python client signed the same way, which dsh web accepted.
        let c = cookie(&[7u8; 32], "127.0.0.1:3080", 1_000_000);
        let (name, value) = c.split_once('=').unwrap();
        assert_eq!(name, "dsh-auth-VPhEEcLKeqRDBoBalzN2Nm7CnfxKhLE00pKIDWxt1sw");
        let body = "eyJ2ZXJzaW9uIjoxLCJhdXRob3JpdHkiOiIxMjcuMC4wLjE6MzA4MCIsImlzc3VlZEF0Ijo5NDAwMDAsImV4cGlyZXNBdCI6MTYwMDAwMH0";
        assert_eq!(value, format!("v1.{body}.-Dw4UVKHvnUxe0S5s298mNuO3NbR5HWhQO0-hTfqtS4"));
    }

    #[test]
    fn peek_reads_the_users_prompts_the_texts_and_what_is_still_open() {
        let ev =
            |seq: i64, kind: &str, data: Value| json!({"type": kind, "seq": seq, "time": 1_000 * seq, "data": data});
        let say = |text: &str| json!([{"type": "text", "text": text}]);
        let call =
            |id: &str, name: &str, args: Value| json!({"callId": id, "name": name, "arguments": args.to_string()});
        let evs = vec![
            ev(1, "user/message", json!({"content": say("first"), "source": {"kind": "user"}})),
            ev(2, "user/message", json!({"content": say("<system-reminder>"), "source": {"kind": "runtime-context"}})),
            ev(3, "assistant/message", json!({"message": {"content": [{"type": "reasoning", "text": "hm"}]}})),
            ev(4, "tool/call", call("a", "bash", json!({"command": "sleep 1"}))),
            ev(5, "tool/call", call("b", "bash", json!({"command": "make"}))),
            ev(6, "tool/result", json!({"message": {"toolCallId": "a"}})),
            ev(7, "turn/end", json!({"reason": {"kind": "error"}})),
            ev(8, "user/message", json!({"content": say("second"), "source": {"kind": "user"}})),
            ev(9, "assistant/message", json!({"message": {"content": say("on it")}})),
            ev(10, "tool/call", call("c", "bash", json!({"command": "cargo test"}))),
            ev(
                11,
                "tool/call",
                call("d", ASK, json!({"questions": [{"question": "tea?", "options": [{"label": "Tea"}]}]})),
            ),
        ];
        let p = read(&evs, 3);
        assert_eq!(p["user"], json!([["1970-01-01T00:00:01.000Z", "first"], ["1970-01-01T00:00:08.000Z", "second"]]));
        assert_eq!(p["assistant"], json!([["1970-01-01T00:00:09.000Z", "on it"]]));
        assert_eq!(
            p["open_calls"],
            json!([{"since": "1970-01-01T00:00:10.000Z", "tool": "bash", "what": "cargo test"}])
        );
        assert_eq!(p["questions"][0]["questions"][0]["question"], "tea?");
        assert_eq!(read(&evs, 1)["user"], json!([["1970-01-01T00:00:08.000Z", "second"]]));
    }

    #[test]
    fn a_key_is_above_every_pid_and_stays_the_same() {
        let k = key("session-144a13e6-319c-415c-bfdc-01c4491ed3ef");
        assert!(is_key(k) && !is_key(4_194_304));
        assert_eq!(k, key("session-144a13e6-319c-415c-bfdc-01c4491ed3ef"));
        assert_ne!(k, key("session-145bd9ae-6cc5-43b7-b378-cf37fba818ce"));
    }

    fn row(status: &str, rec: Value) -> Live {
        Live {
            name: "Greeting".into(),
            pid: key("session-a"),
            session_id: "session-a".into(),
            status: status.into(),
            since: 10.0,
            active: 12.0,
            cwd: "/w".into(),
            kind: KIND.into(),
            rec,
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
        }
    }

    #[test]
    fn a_list_row_has_the_fields_of_a_transcripts_row() {
        let ask = json!({"tool_id": "c1", "questions": [{"question": "tea?"}], "answerable": true});
        let r = sessions::outside_row(
            &row("waiting: question", json!({"line": "", "ask": ask, "doing": null})),
            json!("w"),
        );
        assert_eq!(
            (r["status"].as_str(), r["question"].as_bool(), r["ask"].as_str()),
            (Some("waiting"), Some(true), Some("tea?"))
        );
        assert_eq!(r["pid"], json!(key("session-a")));
        assert_eq!(r["waiting_text"], "Waiting for an answer in dsh web");
        let r = sessions::outside_row(
            &row("failed: 400: bad", json!({"line": "done", "ask": null, "doing": null})),
            Value::Null,
        );
        assert_eq!(
            (r["status"].as_str(), r["line"].as_str(), r["question"].as_bool()),
            (Some("idle"), Some("Failed: 400: bad"), Some(false))
        );
        let doing = json!({"tool": "bash", "what": "make"});
        let r = sessions::outside_row(&row("busy", json!({"line": "x", "ask": null, "doing": doing})), Value::Null);
        assert_eq!((r["status"].as_str(), &r["doing"]), (Some("busy"), &doing));
    }

    #[test]
    fn the_page_shows_prompts_reasoning_texts_calls_and_failed_turns() {
        let ev =
            |seq: i64, kind: &str, data: Value| json!({"type": kind, "seq": seq, "time": 1_000 * seq, "data": data});
        let say = |text: &str| json!([{"type": "text", "text": text}]);
        let evs = vec![
            ev(1, "user/message", json!({"content": say("hi"), "source": {"kind": "user"}})),
            ev(2, "user/message", json!({"content": say("<system-reminder>"), "source": {"kind": "time-context"}})),
            ev(
                3,
                "assistant/message",
                json!({"message": {"content": [{"type": "reasoning", "text": "hm"}, {"type": "text", "text": "yo"}]}}),
            ),
            ev(4, "tool/call", json!({"callId": "c1", "name": "bash", "arguments": "{\"command\":\"ls\"}"})),
            ev(5, "tool/result", json!({"message": {"toolCallId": "c1", "content": say("a\nb"), "isError": false}})),
            ev(6, "turn/end", json!({"reason": {"kind": "completed"}})),
            ev(7, "turn/end", json!({"reason": {"kind": "error", "error": {"message": "400"}}})),
        ];
        let rendered = page_events(&evs);
        let kinds: Vec<(String, String)> = rendered
            .iter()
            .map(|e| (as_text(&e["type"]), as_text(e.get("text").unwrap_or(&e["summary"]))))
            .collect();
        let want = [
            ("user", "hi"),
            ("reasoning", "hm"),
            ("assistant", "yo"),
            ("tool", "ls"),
            ("tool_result", "a\nb"),
            ("system", "Failed: 400"),
        ];
        assert_eq!(kinds, want.map(|(a, b)| (a.to_string(), b.to_string())));
        // Short single-line command omits the command field; multi-line keeps the full script.
        assert!(rendered[3].get("command").is_none());
        let multi = page_events(&[ev(
            8,
            "tool/call",
            json!({"callId": "c2", "name": "bash", "arguments": "{\"command\":\"cd /tmp\\nls -la\"}"}),
        )]);
        assert_eq!((multi[0]["summary"].as_str(), multi[0]["command"].as_str()), (Some("cd /tmp"), Some("cd /tmp\nls -la")));
        let b = brief(&evs[..4]);
        assert_eq!(
            (b["line"].as_str(), b["doing"]["tool"].as_str(), b["doing"]["since"].as_f64()),
            (Some("yo"), Some("bash"), Some(4.0))
        );
        assert!(brief(&evs).get("doing").is_some_and(Value::is_null));
    }

    #[test]
    fn status_reads_waits_before_work_and_a_failed_turn_last() {
        let st = |running: bool, pending: Value| json!({"running": running, "pendingInput": pending});
        let failed =
            vec![json!({"type": "turn/end", "data": {"reason": {"kind": "error", "error": {"message": "400: bad"}}}})];
        let done = vec![json!({"type": "turn/end", "data": {"reason": {"kind": "completed"}}})];
        assert_eq!(status(&st(true, json!(["question"])), &[]), "waiting: question");
        assert_eq!(status(&st(true, json!(["approval"])), &[]), "waiting: approval");
        assert_eq!(status(&st(true, json!([])), &failed), "busy");
        assert_eq!(status(&st(false, json!([])), &failed), "failed: 400: bad");
        assert_eq!(status(&st(false, json!([])), &done), "idle");
        assert_eq!(status(&json!({}), &[]), "idle");
    }

    #[test]
    fn cancel_posts_session_cancel_with_cookie_and_source_is_stoppable() {
        use std::net::TcpListener;
        let dir = std::env::temp_dir().join(format!("seimei-dsh-cancel-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let secret_b64 = b64url(&[9u8; 32]);
        std::fs::write(
            dir.join(".credentials.yaml"),
            format!("client-connection/browser-session:\n  secret: \"{secret_b64}\"\n"),
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = r#"{"result":{"ok":true,"value":{"accepted":true}}}"#;
            let resp = format!(
                "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(resp.as_bytes()).unwrap();
            req
        });
        let r = row("busy", json!({"dsh": {"port": port, "home": dir, "server": 1}}));
        assert!(SOURCE.can_stop(&r));
        assert_eq!(cancel(&r), Ok(()));
        let req = srv.join().unwrap();
        assert!(req.starts_with("POST /api/session/cancel HTTP/1.0\r\n"));
        assert!(req.contains("\"sessionId\":\"session-a\""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

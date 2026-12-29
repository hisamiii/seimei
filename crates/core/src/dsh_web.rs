//! Sessions in a running `dsh web` server, discovered via lock fds and messaged over HTTP.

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

use crate::sessions::{self, Live, OpenCall, Own, Pending, SendOutcome, SessionSource, Timeline};
use crate::transcripts::summary;
use crate::util::{as_text, b64url, b64url_decode, chars, now, stamp, text_parts, uuid4};

pub const KIND: &str = "dsh";
const BAND: i64 = 1;
const ASK: &str = "ask_user_question";
const RESULT: usize = 4000;

pub struct Source;
pub static SOURCE: Source = Source;
static API_STAMPS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

pub struct Server {
    pub pid: i64,
    pub port: u16,
    pub home: PathBuf,
    pub held: Vec<String>,
    pub dirs: HashMap<String, PathBuf>,
}

fn is_web(args: &[String]) -> bool {
    let at = args.iter().position(|a| Path::new(a).file_name().is_some_and(|n| n == "dsh"));
    at.is_some_and(|i| args.get(i + 1).is_some_and(|a| a == "web"))
}

fn lock_session(path: &Path) -> Option<(PathBuf, String)> {
    if path.file_name()? != "session.lock" {
        return None;
    }
    let dir = path.parent()?;
    let sid = dir.file_name()?.to_str()?;
    let sessions = dir.parent()?.parent()?;
    (sid.starts_with("session-") && sessions.file_name()? == "sessions")
        .then(|| Some((sessions.parent()?.to_path_buf(), sid.into())))?
}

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

fn secret(home: &Path) -> Result<Vec<u8>, String> {
    let file = home.join(".credentials.yaml");
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let at = text.find("client-connection/browser-session:").ok_or("dsh web has not signed in a browser yet")?;
    let line = text[at..].lines().map(str::trim).find(|l| l.starts_with("secret:")).ok_or("no cookie secret")?;
    let value = line["secret:".len()..].trim().trim_matches(['"', '\'']);
    b64url_decode(value).filter(|s| s.len() == 32).ok_or_else(|| "the cookie secret has an unknown format".into())
}

fn cookie(secret: &[u8], authority: &str, now_ms: i64) -> String {
    let payload =
        json!({"version": 1, "authority": authority, "issuedAt": now_ms - 60_000, "expiresAt": now_ms + 600_000});
    let body = b64url(payload.to_string().as_bytes());
    let key = openssl::pkey::PKey::hmac(secret).expect("hmac key");
    let mut signer = openssl::sign::Signer::new(openssl::hash::MessageDigest::sha256(), &key).expect("hmac");
    let sig = signer.sign_oneshot_to_vec(body.as_bytes()).expect("hmac");
    format!("dsh-auth-{}=v1.{body}.{}", b64url(&openssl::sha::sha256(authority.as_bytes())), b64url(&sig))
}

fn call(s: &Server, method: &str, args: Value) -> Result<Value, String> {
    call_timeout(s, method, args, Duration::from_secs(20))
}

fn call_timeout(s: &Server, method: &str, args: Value, read_timeout: Duration) -> Result<Value, String> {
    let authority = format!("127.0.0.1:{}", s.port);
    let cookie = cookie(&secret(&s.home)?, &authority, (now() * 1000.0) as i64);
    let body =
        json!({"type": "client-request", "rpcId": uuid4(), "method": method, "payload": {"args": args}}).to_string();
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
    match events.iter().rev().find(|e| e["type"] == "turn/end" || e["type"] == "turn/start") {
        Some(e) if e["data"]["reason"]["kind"] == "error" => {
            format!("failed: {}", chars(&as_text(&e["data"]["reason"]["error"]["message"]), 160))
        }
        _ => "idle".into(),
    }
}

fn events(s: &Server, sid: &str, turns: usize, messages: usize) -> Result<Vec<Value>, String> {
    let req = json!({"address": {"kind": "session", "sessionId": sid}, "maxMessages": 100, "turnWindow": {"minMessages": messages, "minTurns": turns}});
    let page = call(s, "session/events", json!({"request": req}))?;
    Ok(page["records"].as_array().into_iter().flatten().map(|r| r["event"].clone()).collect())
}

pub fn is_key(pid: i64) -> bool {
    sessions::in_key_band(BAND, pid)
}

pub fn key(sid: &str) -> i64 {
    sessions::synthetic_key(BAND, sid)
}

fn input(call: &Value) -> Value {
    serde_json::from_str(call["data"]["arguments"].as_str().unwrap_or("")).unwrap_or(json!({}))
}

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
            let (inp, name) = (input(c), as_text(&c["data"]["name"]));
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

fn mk_live(sid: &str, name: String, status: String, since: f64, active: f64, cwd: String, rec: Value) -> Live {
    Live {
        name,
        pid: key(sid),
        session_id: sid.into(),
        status,
        since,
        active,
        cwd,
        kind: KIND.into(),
        rec,
        origin: String::new(),
        origin_pid: 0,
        view_pid: 0,
    }
}

pub fn held(own: &Own) -> Vec<Live> {
    servers()
        .into_iter()
        .flat_map(|s| {
            s.held
                .into_iter()
                .filter(|sid| !own.contains_key(sid))
                .map(move |sid| {
                    let rec =
                        json!({"dsh": {"port": s.port, "home": s.home, "server": s.pid, "dir": s.dirs.get(&sid)}});
                    mk_live(&sid, sid.clone(), String::new(), 0.0, 0.0, String::new(), rec)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn rows(s: &Server, own: &Own) -> Vec<Live> {
    let held: Vec<&String> = s.held.iter().filter(|sid| !own.contains_key(*sid)).collect();
    if held.is_empty() {
        return vec![];
    }
    let (items, fault) = match call(s, "session/list", json!({"_request": {}})) {
        Ok(v) => (v["items"].as_array().cloned().unwrap_or_default(), None),
        Err(e) => (vec![], Some(e)),
    };
    let mut out = vec![];
    for sid in held {
        let item = items.iter().find(|i| i["sessionId"] == json!(sid)).cloned().unwrap_or_default();
        if item["origin"] == "subagent" {
            continue;
        }
        let values = &item["projections"]["values"];
        let (state, recent) = if fault.is_none() {
            (
                call(s, "session/state", json!({"request": {"sessionId": sid}})).unwrap_or_default(),
                events(s, sid, 1, 1).unwrap_or_default(),
            )
        } else {
            (Value::Null, vec![])
        };
        let idle = state["running"] == false && state["pendingInput"].as_array().is_some_and(|p| p.is_empty());
        let ended = recent.iter().rev().find(|e| e["type"] == "turn/end").and_then(|e| e["time"].as_f64());
        let active = item["updatedAt"].as_f64().unwrap_or(0.0) / 1000.0;
        let mut rec = brief(&recent);
        rec["sessionId"] = json!(sid);
        rec["dsh"] = json!({"port": s.port, "home": s.home, "server": s.pid, "dir": s.dirs.get(sid), "inbox": sessions::inbox_path(KIND, sid)});
        let name = values["title"]
            .as_str()
            .filter(|t| !t.trim().is_empty())
            .map_or_else(|| format!("dsh {}", chars(sid.trim_start_matches("session-"), 8)), String::from);
        let cwd = item["cwd"].as_str().map_or_else(|| as_text(&values["workingDirectory"]), String::from);
        out.push(mk_live(
            sid,
            name,
            fault.as_ref().map_or_else(|| status(&state, &recent), |_| "Unavailable".into()),
            ended.filter(|_| idle).map_or(active, |t| t / 1000.0),
            active,
            cwd,
            rec,
        ));
    }
    out
}

pub fn live(own: &Own) -> Vec<Live> {
    let mut out: Vec<Live> = servers().iter().flat_map(|s| rows(s, own)).collect();
    out.sort_by(|a, b| b.active.total_cmp(&a.active));
    out
}

fn server_of(row: &Live) -> Result<Server, String> {
    let d = &row.rec["dsh"];
    let port = d["port"].as_u64().and_then(|p| u16::try_from(p).ok()).ok_or("not a dsh session")?;
    Ok(Server {
        pid: d["server"].as_i64().unwrap_or(0),
        port,
        home: PathBuf::from(as_text(&d["home"])),
        held: vec![],
        dirs: HashMap::new(),
    })
}

pub fn peek(row: &Live, count: usize) -> Result<Value, String> {
    let evs = events(&server_of(row)?, &row.session_id, count, count * 8)?;
    let (mut users, mut texts) = (vec![], vec![]);
    for e in &evs {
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
    let pending: Vec<Pending> = open_calls(&evs).into_iter().map(|c| (c.id, c.ts, c.name, c.input)).collect();
    Ok(sessions::peek_value(&users, &texts, pending, ASK, count))
}

fn page_events(evs: &[Value]) -> Vec<Value> {
    let mut tl = Timeline::new();
    for e in evs {
        let (d, t, seq) = (&e["data"], e["time"].as_f64().unwrap_or(0.0) / 1000.0, as_text(&e["seq"]));
        match e["type"].as_str().unwrap_or("") {
            "user/message" if d["source"]["kind"] == "user" => {
                tl.user(format!("d{seq}"), chars(&text_parts(&d["content"]), 8000), t, None);
            }
            "assistant/message" => {
                for (i, c) in d["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter(|(_, c)| c["type"] == "reasoning")
                {
                    let thought = c["text"].as_str().unwrap_or("").trim();
                    if !thought.is_empty() {
                        tl.msg(format!("d{seq}:{i}"), "reasoning", chars(thought, 20000), t);
                    }
                }
                let said = text_parts(&d["message"]["content"]);
                if !said.is_empty() {
                    tl.msg(format!("d{seq}"), "assistant", chars(&said, 20000), t);
                }
            }
            "tool/call" => {
                let (id, inp) = (as_text(&d["callId"]), input(e));
                tl.tool(id.clone(), id, d["name"].as_str().unwrap_or(""), &inp, summary(&inp), t);
            }
            "tool/result" => {
                let (id, text) = (as_text(&d["message"]["toolCallId"]), text_parts(&d["message"]["content"]));
                let text =
                    if text.chars().count() <= RESULT { text } else { format!("{}\n[...]", chars(&text, RESULT)) };
                tl.result(format!("r:{id}"), id, text, d["message"]["isError"] == true, t);
            }
            "turn/end" if d["reason"]["kind"] != "completed" => {
                let why = match d["reason"]["kind"].as_str() {
                    Some("error") => format!("Failed: {}", chars(&as_text(&d["reason"]["error"]["message"]), 300)),
                    _ => "Interrupted".into(),
                };
                tl.msg(format!("d{seq}"), "system", why, t);
            }
            _ => {}
        }
    }
    tl.events
}

pub fn timeline(row: &Live, from: Option<u64>) -> Result<Value, String> {
    let (s, address) = (server_of(row)?, json!({"kind": "session", "sessionId": row.session_id}));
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
    let page = call(
        &s,
        "session/events",
        json!({"request": {"address": address, "maxMessages": 100, "turnWindow": {"minMessages": 40, "minTurns": 5}}}),
    )?;
    let evs: Vec<Value> = page["records"].as_array().into_iter().flatten().map(|r| r["event"].clone()).collect();
    let cursor = page["cursor"].as_u64().unwrap_or_else(|| from.unwrap_or(0));
    Ok(json!({"events": page_events(&evs), "next": cursor, "reset": from.is_some()}))
}

pub fn now_open(row: &Live) -> Result<Value, String> {
    Ok(brief(&events(&server_of(row)?, &row.session_id, 1, 1)?))
}

pub fn send(row: &Live, text: &str) -> Result<String, String> {
    let s = server_of(row)?;
    let state = call(&s, "session/state", json!({"request": {"sessionId": &row.session_id}}))?;
    let mode = if state["running"] == true { "steer" } else { "queue" };
    call(
        &s,
        "session/prompt",
        json!({"request": {"requestId": uuid4(), "sessionId": &row.session_id, "mode": mode, "content": [{"type": "text", "text": text}]}}),
    )?;
    let pending = state["pendingInput"].as_array().is_some_and(|p| !p.is_empty());
    Ok(match (mode, pending) {
        (_, true) => "Queued until you answer the prompt in dsh web.".into(),
        ("steer", _) => "into its running turn, at its next step".into(),
        _ => "as a new turn".into(),
    })
}

pub fn cancel(row: &Live) -> Result<(), String> {
    call(&server_of(row)?, "session/cancel", json!({"request": {"sessionId": row.session_id}})).map(|_| ())
}

fn api_stamp(row: &Live, tick: u64) -> u64 {
    if !tick.is_multiple_of(4)
        && let Some(&cached) = API_STAMPS.lock().unwrap().get(&row.session_id)
    {
        return cached;
    }
    let stamp = (|| -> Option<u64> {
        let s = server_of(row).ok()?;
        let req = json!({"address": {"kind": "session", "sessionId": row.session_id}, "maxMessages": 1});
        let page = call_timeout(&s, "session/events", json!({"request": req}), Duration::from_secs(1)).ok()?;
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
        let (row, text) = (row.clone(), text.to_string());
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
        Box::pin(async move { tokio::task::spawn_blocking(move || cancel(&row)).await.map_err(|e| e.to_string())? })
    }
    fn fingerprint(&self, row: &Live, tick: u64) -> Option<u64> {
        let disk = row.rec["dsh"]["dir"].as_str().map(Path::new).map_or(0, sessions::dir_stamp);
        Some(sessions::mix_stamps(&[disk, api_stamp(row, tick)]))
    }
}

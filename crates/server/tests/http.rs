//! Contract tests for `seimei-server`: HTTP routes, middleware security, ETag/304/gzip, SSE, slash commands, push, and themes.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use axum::http::{HeaderValue, header};
use futures_util::{SinkExt, StreamExt};
use seimei_core::auth::Auth;
use seimei_core::dispatcher;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Fcm, Push, WebPush};
use seimei_core::theme;
use seimei_server::{App, Setup, commands, router};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::{Message as WsMsg, client::IntoClientRequest};

const ORIGIN: &str = "https://seimei.example.test";
const HOST: &str = "seimei.example.test";

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Isolates global skill discovery from the user's home for the duration of a test.
struct SkillsEnv {
    saved: Option<OsString>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl SkillsEnv {
    fn set(path: &Path) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = std::env::var_os("SEIMEI_SKILLS_HOME");
        // SAFETY: every test that sets SEIMEI_SKILLS_HOME holds ENV_LOCK.
        unsafe { std::env::set_var("SEIMEI_SKILLS_HOME", path) };
        Self { saved, _lock: lock }
    }
}

impl Drop for SkillsEnv {
    fn drop(&mut self) {
        // SAFETY: the lock is still held until this guard's fields drop.
        unsafe {
            match self.saved.take() {
                Some(v) => std::env::set_var("SEIMEI_SKILLS_HOME", v),
                None => std::env::remove_var("SEIMEI_SKILLS_HOME"),
            }
        }
    }
}

fn write_skill(cwd: &Path, dir: &str, content: &str) {
    let d = cwd.join(".agents/skills").join(dir);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("SKILL.md"), content).unwrap();
}

struct Fx {
    dir: PathBuf,
    app: Arc<App>,
    addr: SocketAddr,
    srv: tokio::task::JoinHandle<()>,
}

impl Fx {
    async fn new(tag: &str, with_auth: bool, brand: Option<&str>, th: theme::Config) -> Self {
        let dir = std::env::temp_dir().join(format!("seimei-srv-{tag}-{}", seimei_core::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let brand_s = brand.unwrap_or("seimei");
        let auth = with_auth.then(|| {
            let a = Arc::new(Auth::with_brand(&dir, ORIGIN, brand_s));
            a.set_password("hunter2hunter2");
            a
        });
        let push = Push::with_brand(
            events.clone(),
            auth.clone(),
            Fcm::new(dir.join("fcm.json")),
            WebPush::new(dir.join("vapid.pem"), ORIGIN),
            brand_s,
        );
        let plugins = Arc::new(Plugins::load(&Default::default(), &dir, &[]));
        let mut disp = toml::Table::new();
        disp.insert("cwd".into(), toml::Value::String(dir.display().to_string()));
        let app = Arc::new(
            App::new(Setup {
                events,
                auth,
                origins: HashSet::from([ORIGIN.into()]),
                web: None,
                state: dir.clone(),
                push,
                dispatcher: dispatcher::Config::new(&disp, "default", "box", false),
                shikigami: "default".into(),
                terminal: "kitty".into(),
                plugins,
                asr: None,
                voice: Default::default(),
                theme: th,
            })
            .unwrap()
            .with_config_path(dir.join("config.toml")),
        );
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let r = router(app.clone());
        let srv = tokio::spawn(async move { axum::serve(l, r).await.unwrap() });
        Self { dir, app, addr, srv }
    }

    async fn raw_req(
        &self,
        method: &str,
        uri: &str,
        host: &str,
        hdrs: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, HashMap<String, String>, Vec<u8>) {
        let mut s = TcpStream::connect(self.addr).await.unwrap();
        let mut req = format!(
            "{method} {uri} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
        for &(k, v) in hdrs {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        if !body.is_empty() {
            s.write_all(body).await.unwrap();
        }
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await.unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&raw[..split]);
        let mut lines = head.split("\r\n");
        let status: u16 = lines.next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        let mut map = HashMap::new();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                map.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let mut out = raw[split + 4..].to_vec();
        if map.get("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
            out = unchunk(&out);
        }
        (status, map, out)
    }

    async fn req(
        &self,
        method: &str,
        uri: &str,
        hdrs: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, HashMap<String, String>, Vec<u8>) {
        self.raw_req(method, uri, HOST, hdrs, body).await
    }

    async fn get_json(&self, uri: &str, hdrs: &[(&str, &str)]) -> (u16, Value) {
        let (st, _, b) = self.req("GET", uri, hdrs, &[]).await;
        (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    async fn post_json(&self, uri: &str, hdrs: &[(&str, &str)], body: Value) -> (u16, HashMap<String, String>, Value) {
        let mut hs = vec![("origin", ORIGIN), ("content-type", "application/json")];
        hs.extend_from_slice(hdrs);
        let (st, hm, b) = self.req("POST", uri, &hs, body.to_string().as_bytes()).await;
        (st, hm, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }
}

fn unchunk(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let sz = usize::from_str_radix(std::str::from_utf8(&data[..pos]).unwrap_or("0").trim(), 16).unwrap_or(0);
        if sz == 0 {
            break;
        }
        data = &data[pos + 2..];
        out.extend_from_slice(&data[..sz.min(data.len())]);
        data = &data[(sz + 2).min(data.len())..];
    }
    out
}

impl Drop for Fx {
    fn drop(&mut self) {
        self.app.shutdown_streams();
        self.srv.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn middleware_security_headers_host_auth_csrf_and_caps() {
    let fx = Fx::new("sec", true, None, Default::default()).await;
    assert_eq!(fx.raw_req("GET", "/api/hello", "evil.invalid", &[], &[]).await.0, 421);

    let (st, hm, _) = fx.req("GET", "/api/hello", &[], &[]).await;
    assert_eq!(st, 200);
    assert!(hm.contains_key("content-security-policy"));
    assert_eq!(hm.get("x-content-type-options").map(String::as_str), Some("nosniff"));
    assert_eq!(hm.get("referrer-policy").map(String::as_str), Some("no-referrer"));
    assert!(hm.contains_key("strict-transport-security"));
    assert_eq!(fx.req("GET", "/api/state", &[], &[]).await.0, 401);

    let (st, hm, v) = fx.post_json("/api/auth/password", &[], json!({"password": "hunter2hunter2"})).await;
    assert_eq!((st, v["ok"].as_bool()), (200, Some(true)));
    let cookie = hm["set-cookie"].split(';').next().unwrap().to_string();
    assert_eq!(fx.req("GET", "/api/state", &[("cookie", &cookie)], &[]).await.0, 200);
    assert_eq!(
        fx.req("POST", "/api/interrupt", &[("cookie", &cookie), ("content-type", "application/json")], b"{}").await.0,
        403
    );
    assert_eq!(
        fx.req(
            "POST",
            "/api/interrupt",
            &[("cookie", &cookie), ("origin", ORIGIN), ("content-type", "text/plain")],
            b"{}"
        )
        .await
        .0,
        403
    );
    assert_eq!(
        fx.req(
            "POST",
            "/api/auth/password",
            &[("origin", ORIGIN), ("content-type", "application/json")],
            &vec![b'a'; 70 << 10]
        )
        .await
        .0,
        413
    );
    assert_eq!(fx.req("POST", "/_mcp/seimei", &[("content-type", "application/json")], b"{}").await.0, 403);
}

#[tokio::test]
async fn slash_commands_history_dedup_and_passthrough() {
    assert_eq!(commands::parse("/help"), Some(("help", "")));
    assert_eq!(commands::parse("/TASK fix bug"), Some(("task", "fix bug")));
    assert_eq!(commands::parse("/var/log/app"), None);
    assert_eq!(commands::parse("/unknown"), None);

    let fx = Fx::new("cmd", false, None, Default::default()).await;
    let _env = SkillsEnv::set(&fx.dir.join("home"));
    let (st, list) = fx.get_json("/api/commands", &[]).await;
    assert_eq!(st, 200);
    let names: Vec<&str> = list.as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["compact", "stop", "model", "task", "fork", "thread", "usage", "workers", "watches", "help"]);

    let (_, h1) = fx.get_json("/api/history", &[]).await;
    assert!(h1.get("commands").is_some());
    let (_, h2) = fx.get_json("/api/history?before=10", &[]).await;
    assert!(h2.get("commands").is_none());

    let (st, _, v1) = fx.post_json("/api/send", &[], json!({"text": "/task ship rewrite", "cid": "c1"})).await;
    assert_eq!((st, v1["mode"].as_str(), v1["command"].as_str()), (200, Some("command"), Some("task")));
    assert!(v1["reply"]["text"].as_str().unwrap().contains("ship rewrite"));
    let (st2, _, v2) = fx.post_json("/api/send", &[], json!({"text": "/task ship rewrite", "cid": "c1"})).await;
    assert_eq!((st2, v2["duplicate"].as_bool(), v2["id"].as_i64()), (200, Some(true), v1["id"].as_i64()));

    let (_, _, vh) = fx.post_json("/api/send", &[], json!({"text": "/help"})).await;
    assert!(vh["reply"]["text"].as_str().unwrap().contains("/compact"));
}

#[tokio::test]
async fn skills_discovery_slash_dispatch_and_thread_help() {
    let fx = Fx::new("skills", false, None, Default::default()).await;
    let home = fx.dir.join("home");
    let _env = SkillsEnv::set(&home);
    write_skill(
        &fx.dir,
        "demo-skill",
        "---\nname: demo-skill\ndescription: >-\n  Runs the demo\n  checklist\n---\n# Demo\n",
    );
    write_skill(&home, "global-skill", "---\nname: global-skill\ndescription: Available everywhere\n---\n");

    let (st, list) = fx.get_json("/api/commands", &[]).await;
    assert_eq!(st, 200);
    let arr = list.as_array().unwrap();
    let names: Vec<&str> = arr.iter().filter_map(|c| c["name"].as_str()).collect();
    assert!(
        names.starts_with(&[
            "compact", "stop", "model", "task", "fork", "thread", "usage", "workers", "watches", "help"
        ])
    );
    assert!(names.contains(&"demo-skill") && names.contains(&"global-skill"));
    assert!(names.windows(2).all(|w| w[0] != w[1]));
    assert_eq!(arr[0]["kind"], "builtin");
    let demo = arr.iter().find(|c| c["name"] == "demo-skill").unwrap();
    assert_eq!(demo["kind"], "skill");
    assert_eq!(demo["args"], "[prompt]");
    assert_eq!(demo["summary"], "Runs the demo checklist");
    assert_eq!(arr.iter().find(|c| c["name"] == "global-skill").unwrap()["summary"], "Available everywhere");

    let (_, history) = fx.get_json("/api/history?limit=0", &[]).await;
    assert_eq!(history["commands"], list);

    let (st, _, help) = fx.post_json("/api/send", &[], json!({"text": "/help"})).await;
    assert_eq!(st, 200);
    let help_text = help["reply"]["text"].as_str().unwrap();
    assert!(
        help_text.contains("Skills:")
            && help_text.contains("/demo-skill")
            && help_text.contains("Runs the demo checklist"),
        "{help_text}"
    );
    assert!(help_text.contains("/global-skill") && help_text.contains("Available everywhere"), "{help_text}");

    let (st, _, sent) =
        fx.post_json("/api/send", &[], json!({"text": "/demo-skill review the diff", "cid": "c-skill-main"})).await;
    assert_eq!((st, sent["mode"].as_str()), (200, Some("dispatcher")));
    assert_eq!(sent["event"]["text"], "/demo-skill review the diff");
    assert_eq!(sent["event"]["cid"], "c-skill-main");

    // A thread scopes discovery to its own cwd and its /help lists only its local skills.
    let thread_work = fx.dir.join("thread-work");
    std::fs::create_dir_all(&thread_work).unwrap();
    write_skill(&thread_work, "thread-skill", "---\nname: thread-skill\ndescription: Thread skill\n---\n");
    let (st, _, created) = fx
        .post_json("/api/threads", &[], json!({"name": "Skills thread", "cwd": thread_work.display().to_string()}))
        .await;
    assert_eq!(st, 200, "{created}");
    let tid = created["thread"]["id"].as_str().unwrap().to_string();
    let (st, thread_cmds) = fx.get_json(&format!("/api/commands?thread={tid}"), &[]).await;
    assert_eq!(st, 200);
    let thread_names: Vec<&str> = thread_cmds.as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
    assert!(thread_names.contains(&"thread-skill") && !thread_names.contains(&"demo-skill"));
    let (_, fallback_cmds) = fx.get_json("/api/commands?thread=missing", &[]).await;
    let fallback_names: Vec<&str> =
        fallback_cmds.as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
    assert!(fallback_names.contains(&"demo-skill") && !fallback_names.contains(&"thread-skill"));

    let (st, _, thread_help) =
        fx.post_json(&format!("/api/threads/{tid}/send"), &[], json!({"text": "/help", "cid": "c-thread-help"})).await;
    assert_eq!((st, thread_help["mode"].as_str()), (200, Some("command")));
    let thread_help_text = thread_help["reply"]["text"].as_str().unwrap();
    assert!(
        thread_help_text.contains("/thread-skill") && thread_help_text.contains("Thread skill"),
        "{thread_help_text}"
    );
    assert!(!thread_help_text.contains("/demo-skill"), "{thread_help_text}");
    assert!(thread_help_text.contains("/help"), "{thread_help_text}");
    let listed: Vec<&str> = thread_help_text.lines().filter_map(|l| l.strip_prefix("- `")?.split('`').next()).collect();
    for main_only in ["/compact", "/model", "/task", "/fork", "/thread", "/usage", "/workers", "/watches"] {
        assert!(
            !listed.iter().any(|c| *c == main_only || c.starts_with(&format!("{main_only} "))),
            "unsupported {main_only} listed: {thread_help_text}"
        );
    }
    let (st, _, dup) =
        fx.post_json(&format!("/api/threads/{tid}/send"), &[], json!({"text": "/help", "cid": "c-thread-help"})).await;
    assert_eq!((st, dup["duplicate"].as_bool(), dup["id"].as_i64()), (200, Some(true), thread_help["id"].as_i64()));
    let thread = fx.app.pool.thread(&tid).unwrap();
    let help_replies =
        thread.log.after(0).iter().filter(|e| e["type"] == "assistant" && e.get("command").is_some()).count();
    assert_eq!(help_replies, 1, "duplicate thread /help must not append another reply");
}

#[tokio::test]
async fn themes_branding_etag_304_local_and_artifacts() {
    let t: toml::Table = "[theme]\npreset = \"nord\"\naccent = \"#39f\"\n".parse().unwrap();
    let fx = Fx::new("theme", false, Some("kuro"), theme::Config::from_toml(t.get("theme").and_then(|v| v.as_table())))
        .await;

    let (st, hm, raw) = fx.req("GET", "/api/hello", &[], &[]).await;
    assert_eq!(st, 200);
    let hello: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!((hello["name"].as_str(), hello["theme"]["preset"].as_str()), (Some("kuro"), Some("custom")));
    let etag = hm["etag"].clone();
    assert!(etag.starts_with("W/\""));
    let (st304, _, b304) = fx.req("GET", "/api/hello", &[("if-none-match", &etag)], &[]).await;
    assert_eq!((st304, b304.is_empty()), (304, true));

    let (st, _, html) = fx.req("GET", "/", &[], &[]).await;
    assert_eq!(st, 200);
    let html = String::from_utf8(html).unwrap();
    assert!(html.contains("<title>kuro</title>") && html.contains("seimei-theme"));

    let (st, _, cj) = fx.req("GET", "/static/v1/themes/custom.json", &[], &[]).await;
    assert_eq!(st, 200);
    assert!(String::from_utf8(cj).unwrap().contains("#3399ff"));

    let (aid, _, _) = fx.app.artifacts.save("html", b"<h1>hi</h1>").unwrap();
    let (st, hm, body) = fx.req("GET", &format!("/api/artifacts/{aid}"), &[], &[]).await;
    assert_eq!((st, &body[..]), (200, b"<h1>hi</h1>".as_slice()));
    assert!(hm["content-security-policy"].contains("sandbox"));

    let sample = fx.dir.join("note.txt");
    std::fs::write(&sample, "line1\nline2\n").unwrap();
    let enc = |p: &std::path::Path| {
        percent_encoding::utf8_percent_encode(&p.display().to_string(), percent_encoding::NON_ALPHANUMERIC).to_string()
    };
    let (st, v) = fx.get_json(&format!("/api/local?path={}", enc(&sample)), &[]).await;
    assert_eq!((st, v["kind"].as_str(), &v["lines"]), (200, Some("text"), &json!(["line1", "line2"])));
    assert_eq!(fx.req("GET", &format!("/api/local?path={}", enc(&fx.app.config_path)), &[], &[]).await.0, 403);
}

#[tokio::test]
async fn push_ws_and_sse_stream_deliver_events() {
    let fx = Fx::new("push", true, None, Default::default()).await;
    let auth = fx.app.auth.as_ref().unwrap();
    let (code, _) = auth.pair_code();
    let ec = openssl::ec::EcKey::generate(
        &openssl::ec::EcGroup::from_curve_name(openssl::nid::Nid::X9_62_PRIME256V1).unwrap(),
    )
    .unwrap();
    let key = openssl::pkey::PKey::from_ec_key(ec).unwrap();
    let b64u =
        |b: &[u8]| seimei_core::util::b64(b).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string();
    let dev = auth.claim(&code, "phone", &b64u(&key.public_key_to_der().unwrap())).unwrap();
    let nonce = auth.device_challenge(&dev).unwrap();
    let mut signer = openssl::sign::Signer::new(openssl::hash::MessageDigest::sha256(), &key).unwrap();
    let sig = b64u(&signer.sign_oneshot_to_vec(&[b"seimei device login\n", nonce.as_bytes()].concat()).unwrap());
    let tok = auth.device_login(&dev, &nonce, &sig, "seimei-android").unwrap();
    let bear = format!("Bearer {tok}");

    let (st, _, v) = fx.post_json("/api/devices/push", &[("authorization", &bear)], json!({"ws": true})).await;
    assert_eq!((st, v["ok"].as_bool()), (200, Some(true)));
    let ws_sec = v["ws"].as_str().unwrap().to_string();

    let mut req = format!("ws://{}/api/push/ws", fx.addr).into_client_request().unwrap();
    req.headers_mut().insert(header::HOST, HeaderValue::from_static(HOST));
    req.headers_mut().insert(header::AUTHORIZATION, HeaderValue::from_str(&format!("Push {dev} {ws_sec}")).unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    fx.app.push.ping("hello", "body", "normal", None, false);
    let msg = tokio::time::timeout(Duration::from_secs(3), ws.next()).await.unwrap().unwrap().unwrap();
    assert!(matches!(msg, WsMsg::Text(t) if t.contains("hello")));
    let _ = ws.send(WsMsg::Close(None)).await;

    let mut s = TcpStream::connect(fx.addr).await.unwrap();
    s.write_all(format!("GET /api/stream HTTP/1.1\r\nHost: {HOST}\r\nAuthorization: {bear}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = vec![0u8; 2048];
    let n = tokio::time::timeout(Duration::from_secs(3), s.read(&mut buf)).await.unwrap().unwrap();
    let got = String::from_utf8_lossy(&buf[..n]);
    assert!(got.contains("text/event-stream") && got.contains("data: "), "{got}");
}

#[tokio::test]
async fn threads_rename_and_metrics_endpoints() {
    let fx = Fx::new("ren", false, None, Default::default()).await;

    let (st, m) = fx.get_json("/api/metrics", &[]).await;
    assert_eq!(st, 200);
    assert!(m["workers"].is_array(), "{m}");

    let (st, _, created) = fx.post_json("/api/threads", &[], json!({"text": "check rename"})).await;
    assert_eq!(st, 200, "{created}");
    let id = created["thread"]["id"].as_str().unwrap().to_string();

    let (st_bad, _, _) = fx.post_json(&format!("/api/threads/{id}/rename"), &[], json!({"name": "   "})).await;
    assert_eq!(st_bad, 400);

    let mut sub = fx.app.events.subscribe();
    let (st_ok, _, row) =
        fx.post_json(&format!("/api/threads/{id}/rename"), &[], json!({"name": "Renamed Side Thread"})).await;
    assert_eq!(st_ok, 200, "{row}");
    assert_eq!(row["name"].as_str(), Some("Renamed Side Thread"));

    let mut saw_threads_sse = false;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(200), sub.recv()).await {
        if ev["type"] == "threads" && ev.to_string().contains("Renamed Side Thread") {
            saw_threads_sse = true;
            break;
        }
    }
    assert!(saw_threads_sse, "rename did not broadcast SSE threads event");

    let (st_list, listed) = fx.get_json("/api/threads", &[]).await;
    assert_eq!(st_list, 200);
    assert!(
        listed["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == json!(id) && t["name"] == json!("Renamed Side Thread"))
    );
}

#[tokio::test]
async fn workspaces_fork_aliases_and_archive_summary() {
    let fx = Fx::new("ws", false, None, Default::default()).await;

    // Seed main chat with a short conversation to snapshot on /fork.
    let _ = fx.app.events.add(json!({"type": "user", "text": "compare rust and zig build times", "lane": "c"}));
    let _ = fx
        .app
        .events
        .add(json!({"type": "assistant", "text": "Rust incremental builds are fast with sccache.", "lane": "c"}));

    // /fork slash command creates a project with snapshotted context.
    let (st, _, res) = fx.post_json("/api/send", &[], json!({"text": "/fork build bench", "cid": "fk1"})).await;
    assert_eq!((st, res["mode"].as_str(), res["command"].as_str()), (200, Some("command"), Some("fork")));
    let reply = res["reply"]["text"].as_str().unwrap();
    assert!(reply.contains("Forked project") && reply.contains("build bench") && reply.contains("2 recent"), "{reply}");

    // POST /api/threads/fork and POST /api/workspaces/fork and fork:true on POST /api/threads all work.
    let (st_f, _, f1) = fx.post_json("/api/threads/fork", &[], json!({"title": "API Fork"})).await;
    assert_eq!(st_f, 200, "{f1}");
    assert_eq!(f1["workspace"]["name"].as_str(), Some("API Fork"));
    assert_eq!(f1["thread"]["id"], f1["workspace"]["id"]);
    assert!(f1["forked_count"].as_u64().unwrap_or(0) >= 2);
    let ws_id = f1["workspace"]["id"].as_str().unwrap().to_string();

    let (st_f2, _, f2) = fx.post_json("/api/workspaces/fork", &[], json!({"title": "Alias Fork"})).await;
    assert_eq!(st_f2, 200, "{f2}");
    assert_eq!(f2["workspace"]["name"].as_str(), Some("Alias Fork"));

    let (st_f3, _, f3) = fx.post_json("/api/threads", &[], json!({"fork": true, "title": "Flag Fork"})).await;
    assert_eq!(st_f3, 200, "{f3}");
    assert_eq!(f3["thread"]["name"].as_str(), Some("Flag Fork"));

    // GET /api/workspaces and GET /api/workspaces/{id} mirror /api/threads*.
    let (st_list, listed) = fx.get_json("/api/workspaces", &[]).await;
    assert_eq!(st_list, 200);
    assert!(listed["workspaces"].as_array().unwrap().iter().any(|w| w["id"] == json!(ws_id)));
    assert_eq!(listed["workspaces"].as_array().unwrap().len(), listed["threads"].as_array().unwrap().len());

    let (st_one, one) = fx.get_json(&format!("/api/workspaces/{ws_id}"), &[]).await;
    assert_eq!(st_one, 200);
    assert_eq!(one["workspace"]["id"], json!(ws_id));
    assert_eq!(one["workspace"]["worker_count"].as_u64(), Some(0));

    // Archiving an empty workspace does NOT spam main chat.
    let before_empty = fx.app.events.last_id();
    let (st_arch_empty, _, arch_empty) =
        fx.post_json(&format!("/api/workspaces/{ws_id}/archive"), &[], json!({"archived": true})).await;
    assert_eq!(st_arch_empty, 200, "{arch_empty}");
    assert_eq!(arch_empty["archived"].as_bool(), Some(true));
    assert!(arch_empty.get("archive_summary").is_none());
    assert!(
        !fx.app.events.after(before_empty).iter().any(|e| e["kind"] == "workspace_archive"),
        "empty workspace archive should not post summary"
    );

    // Unarchive, add substantive assistant output, then archive -> posts crisp 1-block summary once.
    let _ = fx.post_json(&format!("/api/workspaces/{ws_id}/archive"), &[], json!({"archived": false})).await;
    let ws = fx.app.pool.thread(&ws_id).unwrap();
    let _ = ws.log.add(json!({"type": "assistant", "text": "Benchmarked both: Rust incremental 1.4s vs Zig 0.9s."}));
    let before_nonempty = fx.app.events.last_id();
    let (st_arch, _, arch_res) =
        fx.post_json(&format!("/api/threads/{ws_id}/archive"), &[], json!({"archived": true, "summary": true})).await;
    assert_eq!(st_arch, 200, "{arch_res}");
    let sum = arch_res["archive_summary"].as_str().unwrap_or("");
    assert!(sum.contains("API Fork") && sum.contains("1.4s"), "{sum}");
    let posted: Vec<_> = fx
        .app
        .events
        .after(before_nonempty)
        .into_iter()
        .filter(|e| e["kind"] == "workspace_archive" && e["workspace_id"] == json!(ws_id))
        .collect();
    assert_eq!(posted.len(), 1);

    // Re-archiving does not duplicate the summary.
    let before_again = fx.app.events.last_id();
    let _ = fx.post_json(&format!("/api/threads/{ws_id}/archive"), &[], json!({"archived": false})).await;
    let (st_again, _, again_res) =
        fx.post_json(&format!("/api/threads/{ws_id}/archive"), &[], json!({"archived": true})).await;
    assert_eq!(st_again, 200);
    assert!(again_res.get("archive_summary").is_none());
    assert!(!fx.app.events.after(before_again).iter().any(|e| e["kind"] == "workspace_archive"));

    // summary: false suppresses archive summary even when non-empty.
    let ws2_id = f2["workspace"]["id"].as_str().unwrap().to_string();
    let ws2 = fx.app.pool.thread(&ws2_id).unwrap();
    let _ = ws2.log.add(json!({"type": "assistant", "text": "Quiet findings."}));
    let before_quiet = fx.app.events.last_id();
    let (st_q, _, q_res) = fx
        .post_json(&format!("/api/workspaces/{ws2_id}/archive"), &[], json!({"archived": true, "summary": false}))
        .await;
    assert_eq!(st_q, 200);
    assert!(q_res.get("archive_summary").is_none());
    assert!(!fx.app.events.after(before_quiet).iter().any(|e| e["kind"] == "workspace_archive"));
}

#[tokio::test]
async fn apns_push_registration_validation_and_test() {
    let fx = Fx::new("apns", true, None, Default::default()).await;
    let auth = fx.app.auth.as_ref().unwrap();
    let (code, _) = auth.pair_code();
    let ec = openssl::ec::EcKey::generate(
        &openssl::ec::EcGroup::from_curve_name(openssl::nid::Nid::X9_62_PRIME256V1).unwrap(),
    )
    .unwrap();
    let key = openssl::pkey::PKey::from_ec_key(ec).unwrap();
    let b64u =
        |b: &[u8]| seimei_core::util::b64(b).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string();
    let dev = auth.claim(&code, "iphone", &b64u(&key.public_key_to_der().unwrap())).unwrap();
    let nonce = auth.device_challenge(&dev).unwrap();
    let mut signer = openssl::sign::Signer::new(openssl::hash::MessageDigest::sha256(), &key).unwrap();
    let sig = b64u(&signer.sign_oneshot_to_vec(&[b"seimei device login\n", nonce.as_bytes()].concat()).unwrap());
    let tok = auth.device_login(&dev, &nonce, &sig, "seimei-ios").unwrap();
    let bear = format!("Bearer {tok}");

    // Test push before registration returns 409.
    let (st, _, _) = fx.post_json("/api/devices/push/test", &[("authorization", &bear)], json!({})).await;
    assert_eq!(st, 409);

    // Unknown or empty payload returns 400.
    let (st, _, _) = fx.post_json("/api/devices/push", &[("authorization", &bear)], json!({})).await;
    assert_eq!(st, 400);
    let (st, _, _) = fx.post_json("/api/devices/push", &[("authorization", &bear)], json!({"bogus": 1})).await;
    assert_eq!(st, 400);

    // Invalid APNs hex token returns 400.
    let (st, _, _) = fx.post_json("/api/devices/push", &[("authorization", &bear)], json!({"apns": "nothex"})).await;
    assert_eq!(st, 400);

    // Valid APNs registration stores apns record and sandbox flag.
    let hex_tok = "000FABFF".repeat(8);
    let (st, _, v) =
        fx.post_json("/api/devices/push", &[("authorization", &bear)], json!({"apns": hex_tok, "sandbox": true})).await;
    assert_eq!(
        (st, v["ok"].as_bool(), v["way"].as_str(), v["sending"].as_bool()),
        (200, Some(true), Some("apns"), Some(false))
    );
    assert_eq!(auth.device(&dev).unwrap().push, Some(json!({"apns": hex_tok.to_ascii_lowercase(), "sandbox": true})));

    // Unknown payload must not destructively clear the existing APNs record.
    let (st, _, _) = fx.post_json("/api/devices/push", &[("authorization", &bear)], json!({"unknown": "x"})).await;
    assert_eq!(st, 400);
    let (st, _, _) = fx.post_json("/api/devices/push", &[("authorization", &bear)], json!({})).await;
    assert_eq!(st, 400);
    assert!(auth.device(&dev).unwrap().push.is_some());

    // GET /api/devices/push reflects apns way.
    let (st, info) = fx.get_json("/api/devices/push", &[("authorization", &bear)]).await;
    assert_eq!((st, info["way"].as_str(), info["sending"].as_bool()), (200, Some("apns"), Some(false)));

    // POST /api/devices/push/test succeeds once APNs is registered.
    let (st, _, v) = fx.post_json("/api/devices/push/test", &[("authorization", &bear)], json!({})).await;
    assert_eq!((st, v["ok"].as_bool()), (200, Some(true)));

    // Explicit clear removes the push record.
    let (st, _, v) = fx.post_json("/api/devices/push", &[("authorization", &bear)], json!({"clear": true})).await;
    assert_eq!(
        (st, v["ok"].as_bool(), v["way"].is_null(), v["sending"].as_bool()),
        (200, Some(true), true, Some(false))
    );
    assert!(auth.device(&dev).unwrap().push.is_none());
}

#[tokio::test]
async fn harnesses_items_and_accounts_endpoint() {
    let fx = Fx::new("harness", false, None, Default::default()).await;
    let (st, hello) = fx.get_json("/api/hello", &[]).await;
    assert_eq!(st, 200);
    let items = hello["harnesses"]["items"].as_array().unwrap();
    assert_eq!(items[0]["id"], "claude");
    assert_eq!(items[0]["label"], "Claude");
    assert_eq!(items[0]["capabilities"]["effort"].as_bool(), Some(true));
    assert_eq!(hello["harnesses"]["list"]["claude"]["id"], "claude");
    assert!(items[0].get("protocol").is_none());

    let (st, acct) = fx.get_json("/api/harnesses/claude/accounts", &[]).await;
    assert_eq!((st, acct["accounts"].as_array().unwrap().len()), (200, 0));
    let (st, _) = fx.get_json("/api/harnesses/nope/accounts", &[]).await;
    assert_eq!(st, 404);
}

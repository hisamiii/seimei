//! The secret tool's card (docs/security.md): the value goes from the client to a 600 file in its own POST, never into the tool result, the chat, the events stream, the audit log or the export.
//! A refused or expired card writes nothing; the POST needs a login, seimei's own page (or the app) and an open card.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use seimei_core::auth::Auth;
use serde_json::{Value, json};

use crate::access::{Reply, call, call_raw, post_json};
use crate::dispatcher::{after, app, until};

const VALUE: &str = "hunter2-sekrit-7781";
const FIREFOX: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0";

#[test]
fn a_secret_goes_to_its_file_and_nowhere_else() {
    let base = std::env::temp_dir().join(format!("seimei-secrets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    // The state folder is the data folder, so the default deny_paths name its secrets/.
    let (state, work, agent) = (base.join("data/seimei"), base.join("work"), base.join("agent"));
    for d in [&state, &work, &agent, &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut env = crate::env::Env::lock();
    env.set("SEIMEI_CLAUDE", root.join("tests/fakes/claude.py"));
    env.set("CLAUDE_CONFIG_DIR", &agent);
    env.set("FAKE_CLAUDE_LOG", base.join("heard.jsonl"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_DATA_HOME", base.join("data"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run(base.clone(), state, work.canonicalize().unwrap()));
    drop(rt);
    drop(env);
    let _ = std::fs::remove_dir_all(&base);
}

/// A blocking HTTP call off the runtime's threads.
async fn http(port: u16, method: &'static str, path: String, headers: Vec<String>, body: String) -> Reply {
    tokio::task::spawn_blocking(move || {
        let h: Vec<&str> = headers.iter().map(String::as_str).collect();
        if method == "POST" { post_json(port, &path, &h, &body) } else { call(port, method, &path, &h, b"") }
    })
    .await
    .unwrap()
}

/// What the events stream sends in its first two seconds.
async fn stream(port: u16, cookie: String) -> String {
    tokio::task::spawn_blocking(move || {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(s, "GET /api/stream?after=0 HTTP/1.1\r\nHost: localhost:{port}\r\n{cookie}\r\n\r\n").unwrap();
        let mut out = vec![];
        let _ = s.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    })
    .await
    .unwrap()
}

/// The newest secret card since `from`.
async fn card(app: &seimei_server::App, from: i64) -> Value {
    let found = || after(app, from).into_iter().rfind(|e| e["type"] == "approval" && e["action"] == "secret");
    assert!(until(20, || found().is_some()).await, "a secret card");
    found().unwrap()
}

/// Calls the secret tool through seimei's MCP server as an ACP or Codex dispatcher reaches it (the plugin socket's hook).
fn ask(app: &seimei_server::App, args: Value) -> tokio::task::JoinHandle<Option<Value>> {
    let call = app.pool.plugins.seimei.get().unwrap();
    let msg =
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "secret", "arguments": args}});
    tokio::spawn(call(msg))
}

/// The tool's reply text, once its call ends.
async fn reply(task: tokio::task::JoinHandle<Option<Value>>) -> String {
    let r = tokio::time::timeout(Duration::from_secs(20), task).await.unwrap().unwrap().unwrap();
    r["result"]["content"][0]["text"].as_str().unwrap().to_string()
}

fn mode(p: &Path) -> u32 {
    std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
}

async fn run(base: PathBuf, state: PathBuf, work: PathBuf) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let origin = format!("http://localhost:{port}");
    let mut app = app(&state, &work);
    app.origins.insert(origin.clone());
    let auth = Arc::new(Auth::new(&state, &origin));
    app.auth = Some(auth.clone());
    let app = Arc::new(app);
    tokio::spawn(app.dispatcher.clone().run());
    let router = seimei_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let token = auth.new_session("password", FIREFOX, None);
    let cookie = format!("Cookie: {}", auth.set_cookie(&token).split(';').next().unwrap());
    let with = |extra: &[&str]| -> Vec<String> {
        std::iter::once(cookie.clone()).chain(extra.iter().map(|s| s.to_string())).collect()
    };
    let give = |aid: &str| format!("/api/approvals/{aid}/secret");
    let secrets = state.join("secrets");

    // The dispatcher asks through its harness (the fake agent CLI): the card names it, and the value is not in it.
    let from = app.events.last_id();
    let args = json!({"name": "ha_token", "label": "Home Assistant token", "reason": "for the homeassistant plugin's token_file"});
    app.dispatcher.send(&format!("!call secret {args}"), &[], vec![], &[], None, None);
    let c = card(&app, from).await;
    let aid = c["aid"].as_str().unwrap().to_string();
    assert_eq!(
        (&c["who"], &c["secret"]["name"], &c["secret"]["replaces"]),
        (&json!("seimei"), &json!("ha_token"), &json!(false))
    );
    assert!(c["detail"].as_str().unwrap().starts_with("Home Assistant token\nfor the homeassistant"), "{c}");
    assert!(c["expires"].as_f64().is_some(), "{c}");

    // The POST needs a login, seimei's own page and an open card; approving it with no value is refused.
    let body = json!({"value": format!("{VALUE}\n")}).to_string();
    let anon = http(port, "POST", give(&aid), vec![], body.clone()).await;
    assert_eq!(anon.status, 401, "{}", anon.body);
    let other = with(&["Origin: https://evil.example"]);
    let r = tokio::task::spawn_blocking({
        let (path, body) = (give(&aid), body.clone());
        move || {
            let h: Vec<&str> = other.iter().map(String::as_str).chain(["Content-Type: application/json"]).collect();
            call(port, "POST", &path, &h, body.as_bytes())
        }
    })
    .await
    .unwrap();
    assert_eq!(r.status, 403, "another site's Origin: {}", r.body);
    for site in ["cross-site", "same-site"] {
        let r = http(port, "POST", give(&aid), with(&[&format!("Sec-Fetch-Site: {site}")]), body.clone()).await;
        assert_eq!(r.status, 403, "{site}: {}", r.body);
    }
    assert_eq!(http(port, "POST", give("00000000"), with(&[]), body.clone()).await.status, 409, "an unknown card");
    let approve = json!({"decision": "approve"}).to_string();
    let r = http(port, "POST", format!("/api/approvals/{aid}"), with(&[]), approve.clone()).await;
    assert_eq!(r.status, 400, "a secret card is not approved without its value: {}", r.body);
    let two = json!({"value": "two\nlines"}).to_string();
    let r = http(port, "POST", give(&aid), with(&["Sec-Fetch-Site: same-origin"]), two).await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(!secrets.join("ha_token").exists(), "a refused value writes nothing, and the card stays open");
    let r = http(port, "POST", give(&aid), with(&["Sec-Fetch-Site: same-origin"]), body.clone()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(http(port, "POST", give(&aid), with(&[]), body.clone()).await.status, 409, "answered already");

    // The file holds the value, without the trailing line break; the agent gets its path, never the value.
    let file = secrets.join("ha_token");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), VALUE);
    assert_eq!((mode(&file), mode(&secrets)), (0o600, 0o700));
    let done = || after(&app, from).into_iter().any(|e| e["type"] == "assistant");
    assert!(until(20, || done() && !app.dispatcher.busy()).await, "{:?}", after(&app, from));
    let said = after(&app, from).into_iter().find(|e| e["type"] == "assistant").unwrap();
    let said = said["text"].as_str().unwrap();
    assert!(said.starts_with(&format!("Given and saved in {} (mode 600)", file.display())), "{said}");
    let quoted = seimei_core::util::sh_quote(&file.display().to_string());
    assert!(said.contains("token_file") && said.contains(&format!("TOKEN=\"$(cat {quoted})\" cmd")), "{said}");
    let outcome = after(&app, from).into_iter().find(|e| e["type"] == "approval_done").unwrap();
    assert_eq!(outcome["outcome"], "approved");
    let note = after(&app, from).into_iter().find(|e| e["type"] == "system").unwrap();
    assert_eq!(note["text"], "Secret ha_token saved, given from Firefox on Linux.");

    // Nowhere else: the event log, the history, the events stream, the audit log, Settings' list.
    let read = |name: &str| std::fs::read_to_string(state.join(name)).unwrap();
    assert!(!read("events.jsonl").contains(VALUE));
    let history = http(port, "GET", "/api/history".into(), with(&[]), String::new()).await;
    assert!(history.status == 200 && history.body.contains("ask you for a secret"), "{}", history.body);
    assert!(!history.body.contains(VALUE));
    let streamed = stream(port, cookie.clone()).await;
    assert!(streamed.contains("Secret ha_token saved") && !streamed.contains(VALUE), "{streamed}");
    let audit = read("audit.jsonl");
    let line = audit.lines().find(|l| l.contains("mcp__seimei__secret")).expect("the call is audited");
    assert!(line.contains("ha_token") && line.contains("Home Assistant token"), "{line}");
    assert!(!audit.contains(VALUE));
    let listed = http(port, "GET", "/api/secrets".into(), with(&[]), String::new()).await;
    let listed: Value = serde_json::from_str(&listed.body).unwrap();
    let row = &listed["secrets"][0];
    assert_eq!(
        (&row["name"], &row["label"], &row["by"]),
        (&json!("ha_token"), &json!("Home Assistant token"), &json!("Firefox on Linux"))
    );
    assert!(!listed.to_string().contains(VALUE));

    // Asked again under the same name, the card says it replaces the value; a key of many lines keeps them.
    let from = app.events.last_id();
    let task = ask(&app, json!({"name": "ha_token", "label": "New token", "reason": "rotated", "multiline": true}));
    let c = card(&app, from).await;
    assert_eq!((&c["secret"]["replaces"], &c["secret"]["multiline"]), (&json!(true), &json!(true)));
    assert!(c["detail"].as_str().unwrap().ends_with("It replaces the secret given before as ha_token."), "{c}");
    let pem = "-----BEGIN KEY-----\r\nAAAA\r\n-----END KEY-----";
    let r = http(port, "POST", give(c["aid"].as_str().unwrap()), with(&[]), json!({"value": pem}).to_string()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(reply(task).await.starts_with("Replaced; the new value is in"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "-----BEGIN KEY-----\nAAAA\n-----END KEY-----\n");
    std::fs::write(&file, VALUE).unwrap();

    // Refused, and expired: no file, and the card takes no value after.
    let from = app.events.last_id();
    let task = ask(&app, json!({"name": "refused", "label": "A password", "reason": "a test"}));
    let aid = card(&app, from).await["aid"].as_str().unwrap().to_string();
    // One card per name: a second ask while it waits is refused, with no card.
    let twice = reply(ask(&app, json!({"name": "refused", "label": "Again", "reason": "a test"}))).await;
    assert_eq!(twice, "Not asked: a card for refused is open already.");
    let cards = after(&app, from).into_iter().filter(|e| e["type"] == "approval").count();
    assert_eq!(cards, 1);
    let deny = json!({"decision": "deny"}).to_string();
    assert_eq!(http(port, "POST", format!("/api/approvals/{aid}"), with(&[]), deny).await.status, 200);
    assert_eq!(reply(task).await, "Not given: the user refused the card.");
    assert_eq!(http(port, "POST", give(&aid), with(&[]), body.clone()).await.status, 409);
    *app.approvals.wait.lock().unwrap() = Duration::from_millis(300);
    let from = app.events.last_id();
    let task = ask(&app, json!({"name": "late", "label": "A password", "reason": "a test"}));
    let aid = card(&app, from).await["aid"].as_str().unwrap().to_string();
    assert_eq!(reply(task).await, "Not given: the card expired with no answer.");
    *app.approvals.wait.lock().unwrap() = seimei_core::approvals::WAIT;
    assert_eq!(http(port, "POST", give(&aid), with(&[]), body.clone()).await.status, 409);
    assert!(!secrets.join("refused").exists() && !secrets.join("late").exists());

    // A name that is a path, or a link in its place, is refused with no card; one planted while the card waits is left alone.
    let outside = base.join("outside");
    std::fs::write(&outside, "keep me").unwrap();
    std::os::unix::fs::symlink(&outside, secrets.join("linked")).unwrap();
    std::fs::hard_link(&outside, secrets.join("hard")).unwrap();
    let from = app.events.last_id();
    for name in ["../evil", "a/b", "..", ".", "linked", "hard", "Upper"] {
        let said = reply(ask(&app, json!({"name": name, "label": "x", "reason": "y"}))).await;
        assert!(said.starts_with("Not asked: "), "{name}: {said}");
    }
    assert!(!after(&app, from).iter().any(|e| e["type"] == "approval"), "no card for a bad name");
    let task = ask(&app, json!({"name": "planted", "label": "A password", "reason": "a test"}));
    let aid = card(&app, from).await["aid"].as_str().unwrap().to_string();
    std::os::unix::fs::symlink(&outside, secrets.join("planted")).unwrap();
    let r = http(port, "POST", give(&aid), with(&[]), body.clone()).await;
    assert_eq!(r.status, 500, "{}", r.body);
    assert!(r.body.contains("is a link"), "{}", r.body);
    let deny = json!({"decision": "deny"}).to_string();
    assert_eq!(http(port, "POST", format!("/api/approvals/{aid}"), with(&[]), deny).await.status, 200);
    assert_eq!(reply(task).await, "Not given: the user refused the card.");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep me");
    assert!(!base.join("evil").exists());

    // The export: the value pasted in the chat later is hidden, and no secrets/ file goes in.
    app.events.add(json!({"type": "user", "text": format!("the token is {VALUE}")}));
    let (status, head, raw) = tokio::task::spawn_blocking({
        let cookie = cookie.clone();
        move || call_raw(port, "GET", "/api/export", &[cookie.as_str()], b"")
    })
    .await
    .unwrap();
    assert_eq!(status, 200, "{head}");
    let raw =
        if head.to_lowercase().contains("transfer-encoding: chunked") { crate::export::unchunk(&raw) } else { raw };
    let mut text = String::new();
    flate2::read::GzDecoder::new(&raw[..]).read_to_string(&mut text).unwrap();
    assert!(!text.contains(VALUE) && text.contains("the token is [hidden]"), "{text}");
    let files: Vec<Value> =
        text.lines().skip(1).map(|l| serde_json::from_str::<Value>(l).unwrap()["file"].clone()).collect();
    assert!(!files.iter().any(|f| f.as_str().unwrap().starts_with("secrets")), "{files:?}");
    assert!(app.pool.denied().contains(&format!("{}/", secrets.display())), "{:?}", app.pool.denied());

    // Settings' Delete: the file goes and the chat says so; another site cannot start it.
    let del = "/api/secrets/ha_token/delete".to_string();
    let r = http(port, "POST", del.clone(), with(&["Sec-Fetch-Site: cross-site"]), "{}".into()).await;
    assert_eq!(r.status, 403, "{}", r.body);
    let from = app.events.last_id();
    assert_eq!(http(port, "POST", del.clone(), with(&[]), "{}".into()).await.status, 200);
    assert!(!file.exists());
    let note = after(&app, from).into_iter().find(|e| e["type"] == "system").unwrap();
    assert_eq!(note["text"], "Secret ha_token deleted from Firefox on Linux.");
    assert_eq!(http(port, "POST", del, with(&[]), "{}".into()).await.status, 404);
    let listed = http(port, "GET", "/api/secrets".into(), with(&[]), String::new()).await;
    assert!(!listed.body.contains("ha_token"), "{}", listed.body);
}

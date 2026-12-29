//! End-to-end HTTP and MCP integration tests for the built-in `peers` plugin.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use seimei_core::auth::Auth;
use seimei_core::dispatcher;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Fcm, Push, WebPush};
use seimei_core::util::{now, uuid4};
use seimei_plugin_peers::{HEADER_SIGNATURE, HEADER_TIMESTAMP, MAX_BODY_BYTES, sign};
use seimei_server::{App, Setup, router};
use serde_json::{Value, json};

use crate::access::{call, login, put_json, start_with};

struct Instance {
    app: Arc<App>,
    addr: SocketAddr,
    dir: PathBuf,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.handle.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn spawn_on(name: &str, listener: tokio::net::TcpListener, plugins_toml: &str) -> Instance {
    let dir = std::env::temp_dir().join(format!("seimei-peers-it-{name}-{}", uuid4()));
    std::fs::create_dir_all(&dir).unwrap();
    let addr = listener.local_addr().unwrap();
    let origin = format!("http://{addr}");
    let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
    let auth = Arc::new(Auth::new(&dir, &origin));
    auth.set_password("correct horse battery");
    let push = Push::new(events.clone(), Some(auth.clone()), Fcm::new(dir.join("fcm.json")), WebPush::new(dir.join("vapid.pem"), &origin));
    let plugins = Arc::new(Plugins::load_at(&plugins_toml.parse().unwrap(), &dir, env!("CARGO_BIN_EXE_seimei"), &seimei::BUILTINS));
    plugins.set_http_base(origin.clone());
    let origins: HashSet<String> = [origin, format!("http://localhost:{}", addr.port())].into();
    let app = Arc::new(App::new(Setup {
        events, auth: Some(auth), origins, web: None, state: dir.clone(), push,
        dispatcher: dispatcher::Config::new(&toml::Table::new(), "default", "test host", true),
        shikigami: "default".into(), terminal: "true".into(), plugins, asr: None,
        voice: seimei_core::voice::Config::from_toml(None), theme: Default::default(),
    }).unwrap());
    let r = router(app.clone());
    let handle = tokio::spawn(async move { let _ = axum::serve(listener, r).await; });
    Instance { app, addr, dir, handle }
}

async fn spawn_instance(name: &str, plugins_toml: &str) -> Instance {
    spawn_on(name, tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(), plugins_toml).await
}

fn write_secret(dir: &Path, name: &str, value: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, value).unwrap();
    path
}

async fn mcp_call(inst: &Instance, tool: &str, args: Value) -> (String, bool) {
    let tok = inst.app.pool.plugins.servers("seimei", None, None)["peers"]["headers"]["Authorization"]
        .as_str().unwrap().strip_prefix("Bearer ").unwrap().to_string();
    let reply = inst.app.pool.plugins
        .handle_http_mcp("peers", &tok, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}}), &inst.app.approvals)
        .await.unwrap().unwrap();
    (reply["result"]["content"][0]["text"].as_str().unwrap_or("").into(), reply["result"]["isError"] == true)
}

async fn post_hook(client: &reqwest::Client, url: &str, ct: &str, ts: &str, sig: &str, body: Vec<u8>) -> reqwest::Response {
    client.post(url).header("content-type", ct).header(HEADER_TIMESTAMP, ts).header(HEADER_SIGNATURE, sig).body(body).send().await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn http_hook_auth_skew_body_cap_and_hop_limits() {
    let sec_dir = std::env::temp_dir().join(format!("seimei-peers-sec-{}", uuid4()));
    std::fs::create_dir_all(&sec_dir).unwrap();
    let secret_file = write_secret(&sec_dir, "bob.secret", "top-secret-hmac-key\n");
    let cfg = format!("enabled = [\"peers\"]\n[peers]\nself_name = \"alice\"\n[peers.bob]\nurl = \"https://bob.example.com\"\nsecret_file = \"{}\"\nmax_hops = 2\n", secret_file.display());
    let inst = spawn_instance("auth", &cfg).await;
    let client = reqwest::Client::new();
    let url = format!("http://{}/hooks/peers/bob", inst.addr);
    let body = br#"{"message":"hello from bob","hop":1,"thread_id":"t-100"}"#;
    let ts = (now() as i64).to_string();
    let sig = sign(b"top-secret-hmac-key", &ts, body).unwrap();

    let resp = post_hook(&client, &url, "application/json", &ts, &sig, body.to_vec()).await;
    assert_eq!(resp.status(), 200);
    let j: Value = resp.json().await.unwrap();
    assert_eq!((&j["ok"], &j["hop"], &j["max_hops"]), (&json!(true), &json!(1), &json!(2)));

    // Replay -> 409; non-increasing hop -> 409; bad HMAC -> 401; expired ts -> 401; unknown peer -> 401.
    assert_eq!(post_hook(&client, &url, "application/json", &ts, &sig, body.to_vec()).await.status(), 409);
    let stale = br#"{"message":"looping hop 1","hop":1,"thread_id":"t-100"}"#;
    assert_eq!(post_hook(&client, &url, "application/json", &ts, &sign(b"top-secret-hmac-key", &ts, stale).unwrap(), stale.to_vec()).await.status(), 409);
    assert_eq!(post_hook(&client, &url, "application/json", &ts, "sha256=ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff", body.to_vec()).await.status(), 401);
    let old_ts = ((now() as i64) - 400).to_string();
    assert_eq!(post_hook(&client, &url, "application/json", &old_ts, &sign(b"top-secret-hmac-key", &old_ts, body).unwrap(), body.to_vec()).await.status(), 401);
    assert_eq!(post_hook(&client, &format!("http://{}/hooks/peers/unknown", inst.addr), "application/json", &ts, &sig, body.to_vec()).await.status(), 401);

    // Hop > max_hops -> 429; oversized CL -> 413; non-JSON -> 403; GET -> 401; disabled -> 404.
    let over = br#"{"message":"looping","hop":3,"thread_id":"t-100"}"#;
    assert_eq!(post_hook(&client, &url, "application/json", &ts, &sign(b"top-secret-hmac-key", &ts, over).unwrap(), over.to_vec()).await.status(), 429);
    assert_eq!(post_hook(&client, &url, "application/json", &ts, &sig, vec![b'x'; MAX_BODY_BYTES + 128]).await.status(), 413);

    let chunk = vec![b'y'; MAX_BODY_BYTES + 64];
    let mut raw_req = format!("POST /hooks/peers/bob HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n{HEADER_TIMESTAMP}: {ts}\r\n{HEADER_SIGNATURE}: {sig}\r\nConnection: close\r\n\r\n{:x}\r\n", inst.addr.port(), chunk.len()).into_bytes();
    raw_req.extend_from_slice(&chunk);
    raw_req.extend_from_slice(b"\r\n0\r\n\r\n");
    let addr = inst.addr;
    let status = tokio::task::spawn_blocking(move || {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        let _ = s.write_all(&raw_req);
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        String::from_utf8_lossy(&out).lines().next().and_then(|l| l.split_whitespace().nth(1)?.parse::<u16>().ok()).unwrap_or(0)
    }).await.unwrap();
    assert_eq!(status, 413);

    assert_eq!(post_hook(&client, &url, "text/plain", &ts, &sig, body.to_vec()).await.status(), 403);
    assert_eq!(client.get(&url).send().await.unwrap().status(), 401);
    let disabled = spawn_instance("disabled", "enabled = []\n").await;
    assert_eq!(client.post(format!("http://{}/hooks/peers/bob", disabled.addr)).header("content-type", "application/json").body(body.as_slice()).send().await.unwrap().status(), 404);
    let _ = std::fs::remove_dir_all(&sec_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_round_trip_and_hop_guard() {
    let sec_dir = std::env::temp_dir().join(format!("seimei-peers-rt-{}", uuid4()));
    std::fs::create_dir_all(&sec_dir).unwrap();
    let sf = write_secret(&sec_dir, "pair.secret", "mutual-hmac-secret-999\n");
    let (bob_l, alice_l) = (tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(), tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
    let (bob_addr, alice_addr) = (bob_l.local_addr().unwrap(), alice_l.local_addr().unwrap());
    let cfg = |me, peer, addr| format!("enabled = [\"peers\"]\n[peers]\nself_name = \"{me}\"\n[peers.{peer}]\nurl = \"http://{addr}\"\nsecret_file = \"{}\"\nmax_hops = 3\ndescription = \"{peer}'s server\"\n", sf.display());
    let (alice, bob) = (spawn_on("alice", alice_l, &cfg("alice", "bob", bob_addr)).await, spawn_on("bob", bob_l, &cfg("bob", "alice", alice_addr)).await);

    let (out, err) = mcp_call(&alice, "peer_send", json!({"peer": "bob", "message": "GPU free?", "thread_id": "t1"})).await;
    assert!(!err && out.contains("hop 1/3") && out.contains("t1"), "{out}");
    let (bob_list, err) = mcp_call(&bob, "peers", json!({})).await;
    assert!(!err && bob_list.contains("alice ->") && bob_list.contains("in alice (hop 1/3, thread t1): GPU free?") && !bob_list.contains("mutual-hmac-secret-999"));
    let (out, err) = mcp_call(&bob, "peer_send", json!({"peer": "alice", "message": "Yes, free now", "thread_id": "t1"})).await;
    assert!(!err && out.contains("hop 2/3"));
    let (out, err) = mcp_call(&alice, "peer_send", json!({"peer": "bob", "message": "Thanks!", "thread_id": "t1"})).await;
    assert!(!err && out.contains("hop 3/3"));
    let (out, err) = mcp_call(&bob, "peer_send", json!({"peer": "alice", "message": "No problem", "thread_id": "t1"})).await;
    assert!(err && out.contains("hop limit reached"));
    let bob_audit = std::fs::read_to_string(bob.dir.join("audit.jsonl")).unwrap();
    assert!(bob_audit.contains("\"who\":\"peer:alice\"") && bob_audit.contains("GPU free?") && !bob_audit.contains("mutual-hmac-secret-999"));
    let _ = std::fs::remove_dir_all(&sec_dir);
}

#[test]
fn dev_server_serves_signed_peer_hook_and_config_redacts_secret_file() {
    let sec_dir = std::env::temp_dir().join(format!("seimei-peers-dev-{}", uuid4()));
    std::fs::create_dir_all(&sec_dir).unwrap();
    let sf = write_secret(&sec_dir, "bob.key", "dev-server-shared-secret\n");
    let cfg = format!("[plugins]\nenabled = [\"peers\"]\n[plugins.peers]\nself_name = \"alice\"\n[plugins.peers.bob]\nurl = \"https://bob.example.com\"\nsecret_file = \"{}\"\nmax_hops = 2\ndescription = \"Bob's test server\"\n", sf.display());
    let (clean, redacted) = seimei_core::config::sanitize_table(&cfg.parse().unwrap());
    assert!(redacted.iter().any(|k| k == "plugins.peers.bob.secret_file"));
    let bob = clean["plugins"]["peers"]["bob"].as_table().unwrap();
    assert!(bob.get("secret_file").is_none() && bob["url"].as_str() == Some("https://bob.example.com") && bob["max_hops"].as_integer() == Some(2));

    let srv = start_with("peers", &cfg);
    let body = br#"{"message":"ping from dev test","hop":1,"thread_id":"dev-1"}"#;
    let ts = (now() as i64).to_string();
    let (ts_hdr, sig_hdr) = (format!("X-Seimei-Peer-Timestamp: {ts}"), format!("X-Seimei-Peer-Signature: {}", sign(b"dev-server-shared-secret", &ts, body).unwrap()));
    let r = call(srv.port, "POST", "/hooks/peers/bob", &["Content-Type: application/json", &ts_hdr, &sig_hdr], body);
    let j: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!((r.status, &j["ok"], &j["peer"], &j["hop"]), (200, &json!(true), &json!("bob"), &json!(1)));
    assert_eq!(call(srv.port, "POST", "/hooks/peers/bob", &["Content-Type: application/json", &ts_hdr, "X-Seimei-Peer-Signature: sha256=00"], body).status, 401);

    let cookie = login(srv.port);
    let g = call(srv.port, "GET", "/api/config", &[cookie.as_str()], b"");
    assert!(g.status == 200 && !g.body.contains("bob.key"));
    let cfg_path = srv.home.join("cfg/seimei/config.toml");
    let before = std::fs::read_to_string(&cfg_path).unwrap();
    let bad = json!({"config": {"plugins": {"enabled": ["peers"], "settings": {"peers": {"self_name": "alice", "bob": {"url": "https://bob.example.com", "secret_file": "/etc/passwd", "max_hops": 2, "description": "Bob's test server"}}}}}});
    assert_eq!(put_json(srv.port, "/api/config", &[cookie.as_str()], &bad.to_string()).status, 400);
    assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), before);
    let ok = json!({"config": {"plugins": {"enabled": ["peers"], "settings": {"peers": {"self_name": "alice", "bob": {"url": "https://bob.example.com", "max_hops": 5, "description": "Bob's test server"}}}}}});
    assert_eq!(put_json(srv.port, "/api/config", &[cookie.as_str()], &ok.to_string()).status, 200);
    let after = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(after.contains("max_hops = 5") && after.contains(&sf.display().to_string()));
    let _ = std::fs::remove_dir_all(&sec_dir);
}

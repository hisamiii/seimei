//! End-to-end HTTP and MCP integration tests for the built-in `peers` plugin.
//! Exercises `seimei-server`'s auth gate, `/hooks/peers/{name}`, HMAC verification, body caps, hop limits, two-instance round-trip messaging, and secret redaction in config sanitization.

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
    let push = Push::new(
        events.clone(),
        Some(auth.clone()),
        Fcm::new(dir.join("fcm.json")),
        WebPush::new(dir.join("vapid.pem"), &origin),
    );
    let cfg: toml::Table = plugins_toml.parse().unwrap();
    let plugins = Arc::new(Plugins::load_at(&cfg, &dir, env!("CARGO_BIN_EXE_seimei"), &seimei::BUILTINS));
    plugins.set_http_base(origin.clone());

    let origins: HashSet<String> = [origin.clone(), format!("http://localhost:{}", addr.port())].into();
    let app = Arc::new(
        App::new(Setup {
            events,
            auth: Some(auth),
            origins,
            web: None,
            state: dir.clone(),
            push,
            dispatcher: dispatcher::Config::new(&toml::Table::new(), "default", "test host", true),
            shikigami: "default".into(),
            terminal: "true".into(),
            plugins,
            asr: None,
            voice: seimei_core::voice::Config::from_toml(None),
            theme: seimei_core::theme::Config::default(),
        })
        .unwrap(),
    );
    let r = router(app.clone());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, r).await;
    });
    Instance { app, addr, dir, handle }
}

async fn spawn_instance(name: &str, plugins_toml: &str) -> Instance {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    spawn_on(name, listener, plugins_toml).await
}

fn write_secret(dir: &Path, name: &str, value: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, value).unwrap();
    path
}

async fn mcp_call(inst: &Instance, tool: &str, args: Value) -> (String, bool) {
    let servers = inst.app.pool.plugins.servers("seimei", None, None);
    let token =
        servers["peers"]["headers"]["Authorization"].as_str().unwrap().strip_prefix("Bearer ").unwrap().to_string();
    let reply = inst
        .app
        .pool
        .plugins
        .handle_http_mcp(
            "peers",
            &token,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}}),
            &inst.app.approvals,
        )
        .await
        .unwrap()
        .unwrap();
    let text = reply["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
    let is_err = reply["result"]["isError"] == true;
    (text, is_err)
}

#[tokio::test(flavor = "multi_thread")]
async fn http_hook_auth_skew_body_cap_and_hop_limits() {
    let secrets_dir = std::env::temp_dir().join(format!("seimei-peers-sec-{}", uuid4()));
    std::fs::create_dir_all(&secrets_dir).unwrap();
    let secret_file = write_secret(&secrets_dir, "bob.secret", "top-secret-hmac-key\n");

    let cfg = format!(
        r#"
        enabled = ["peers"]
        [peers]
        self_name = "alice"
        [peers.bob]
        url = "https://bob.example.com"
        secret_file = "{}"
        max_hops = 2
        "#,
        secret_file.display()
    );
    let inst = spawn_instance("auth", &cfg).await;
    let client = reqwest::Client::new();
    let url = format!("http://{}/hooks/peers/bob", inst.addr);

    let body = br#"{"message":"hello from bob","hop":1,"thread_id":"t-100"}"#;
    let ts = (now() as i64).to_string();
    let sig = sign(b"top-secret-hmac-key", &ts, body).unwrap();

    // Valid HMAC bypasses user login and Origin checks -> 200.
    let resp = client
        .post(&url)
        .header("content-type", "application/json")
        .header(HEADER_TIMESTAMP, &ts)
        .header(HEADER_SIGNATURE, &sig)
        .body(body.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let j: Value = resp.json().await.unwrap();
    assert_eq!(j["ok"], true);
    assert_eq!(j["hop"], 1);
    assert_eq!(j["max_hops"], 2);

    // Replaying the exact same signed request inside the skew window -> 409.
    let resp = client
        .post(&url)
        .header("content-type", "application/json")
        .header(HEADER_TIMESTAMP, &ts)
        .header(HEADER_SIGNATURE, &sig)
        .body(body.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 409);

    // Freshly signed request with non-increasing hop on the same thread -> 409.
    let stale_body = br#"{"message":"looping hop 1","hop":1,"thread_id":"t-100"}"#;
    let stale_sig = sign(b"top-secret-hmac-key", &ts, stale_body).unwrap();
    let resp = client
        .post(&url)
        .header("content-type", "application/json")
        .header(HEADER_TIMESTAMP, &ts)
        .header(HEADER_SIGNATURE, &stale_sig)
        .body(stale_body.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 409);

    // Invalid HMAC -> 401.
    let resp = client
        .post(&url)
        .header("content-type", "application/json")
        .header(HEADER_TIMESTAMP, &ts)
        .header(HEADER_SIGNATURE, "sha256=ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff")
        .body(body.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);

    // Expired timestamp (>300s skew) -> 401.
    let old_ts = ((now() as i64) - 400).to_string();
    let old_sig = sign(b"top-secret-hmac-key", &old_ts, body).unwrap();
    let resp = client
        .post(&url)
        .header("content-type", "application/json")
        .header(HEADER_TIMESTAMP, &old_ts)
        .header(HEADER_SIGNATURE, &old_sig)
        .body(body.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);

    // Unknown peer -> 401 (does not leak configured peer names).
    let resp = client
        .post(format!("http://{}/hooks/peers/unknown", inst.addr))
        .header("content-type", "application/json")
        .header(HEADER_TIMESTAMP, &ts)
        .header(HEADER_SIGNATURE, &sig)
        .body(body.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);

    // Hop > max_hops -> 429.
    let over_body = br#"{"message":"looping","hop":3,"thread_id":"t-100"}"#;
    let over_sig = sign(b"top-secret-hmac-key", &ts, over_body).unwrap();
    let resp = client
        .post(&url)
        .header("content-type", "application/json")
        .header(HEADER_TIMESTAMP, &ts)
        .header(HEADER_SIGNATURE, &over_sig)
        .body(over_body.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 429);

    // Oversized body (> 16 KiB) with Content-Length -> 413.
    let big = vec![b'x'; MAX_BODY_BYTES + 128];
    let resp = client
        .post(&url)
        .header("content-type", "application/json")
        .header(HEADER_TIMESTAMP, &ts)
        .header(HEADER_SIGNATURE, &sig)
        .body(big)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 413);

    // Oversized chunked body (> 16 KiB without Content-Length) -> 413.
    let chunk = vec![b'y'; MAX_BODY_BYTES + 64];
    let mut raw_req = format!(
        "POST /hooks/peers/bob HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\n\
         Transfer-Encoding: chunked\r\n{HEADER_TIMESTAMP}: {ts}\r\n{HEADER_SIGNATURE}: {sig}\r\n\
         Connection: close\r\n\r\n{:x}\r\n",
        inst.addr.port(),
        chunk.len()
    )
    .into_bytes();
    raw_req.extend_from_slice(&chunk);
    raw_req.extend_from_slice(b"\r\n0\r\n\r\n");
    let addr = inst.addr;
    let status = tokio::task::spawn_blocking(move || {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        let _ = s.write_all(&raw_req);
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        String::from_utf8_lossy(&out)
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1)?.parse::<u16>().ok())
            .unwrap_or(0)
    })
    .await
    .unwrap();
    assert_eq!(status, 413);

    // Non-JSON Content-Type -> 403.
    let resp = client
        .post(&url)
        .header("content-type", "text/plain")
        .header(HEADER_TIMESTAMP, &ts)
        .header(HEADER_SIGNATURE, &sig)
        .body(body.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 403);

    // GET on /hooks/peers/... still requires user auth -> 401.
    let resp = client.get(&url).send().await.unwrap();
    assert_eq!(resp.status(), 401);

    // When the peers plugin is disabled, POST /hooks/peers/{name} returns 404.
    let disabled = spawn_instance("disabled", "enabled = []\n").await;
    let resp = client
        .post(format!("http://{}/hooks/peers/bob", disabled.addr))
        .header("content-type", "application/json")
        .body(body.as_slice())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);

    let _ = std::fs::remove_dir_all(&secrets_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_round_trip_and_hop_guard() {
    let secrets_dir = std::env::temp_dir().join(format!("seimei-peers-rt-{}", uuid4()));
    std::fs::create_dir_all(&secrets_dir).unwrap();
    let secret_file = write_secret(&secrets_dir, "pair.secret", "mutual-hmac-secret-999\n");

    let bob_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bob_addr = bob_listener.local_addr().unwrap();
    let alice_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let alice_addr = alice_listener.local_addr().unwrap();

    let alice_cfg = format!(
        r#"
        enabled = ["peers"]
        [peers]
        self_name = "alice"
        [peers.bob]
        url = "http://{bob_addr}"
        secret_file = "{}"
        max_hops = 3
        description = "Bob's server"
        "#,
        secret_file.display()
    );
    let bob_cfg = format!(
        r#"
        enabled = ["peers"]
        [peers]
        self_name = "bob"
        [peers.alice]
        url = "http://{alice_addr}"
        secret_file = "{}"
        max_hops = 3
        description = "Alice's server"
        "#,
        secret_file.display()
    );

    let alice = spawn_on("alice", alice_listener, &alice_cfg).await;
    let bob = spawn_on("bob", bob_listener, &bob_cfg).await;

    // Hop 1: Alice -> Bob.
    let (out, err) =
        mcp_call(&alice, "peer_send", json!({"peer": "bob", "message": "GPU free?", "thread_id": "t1"})).await;
    assert!(!err, "{out}");
    assert!(out.contains("hop 1/3") && out.contains("t1"), "{out}");

    // Bob's `peers` tool sees the inbound message from Alice.
    let (bob_list, err) = mcp_call(&bob, "peers", json!({})).await;
    assert!(!err, "{bob_list}");
    assert!(
        bob_list.contains("alice ->") && bob_list.contains("in alice (hop 1/3, thread t1): GPU free?"),
        "{bob_list}"
    );
    assert!(!bob_list.contains("mutual-hmac-secret-999"));

    // Hop 2: Bob replies to Alice on the same thread.
    let (out, err) =
        mcp_call(&bob, "peer_send", json!({"peer": "alice", "message": "Yes, free now", "thread_id": "t1"})).await;
    assert!(!err, "{out}");
    assert!(out.contains("hop 2/3"), "{out}");

    // Hop 3: Alice replies to Bob on the same thread.
    let (out, err) =
        mcp_call(&alice, "peer_send", json!({"peer": "bob", "message": "Thanks!", "thread_id": "t1"})).await;
    assert!(!err, "{out}");
    assert!(out.contains("hop 3/3"), "{out}");

    // Hop 4: Bob attempts another reply -> refused locally (max_hops = 3).
    let (out, err) =
        mcp_call(&bob, "peer_send", json!({"peer": "alice", "message": "No problem", "thread_id": "t1"})).await;
    assert!(err, "expected local hop-limit refusal, got: {out}");
    assert!(out.contains("hop limit reached"), "{out}");

    // Both audit logs recorded the inbound peer messages without leaking the secret.
    let bob_audit = std::fs::read_to_string(bob.dir.join("audit.jsonl")).unwrap();
    assert!(bob_audit.contains("\"who\":\"peer:alice\"") && bob_audit.contains("GPU free?"));
    assert!(!bob_audit.contains("mutual-hmac-secret-999"));

    let _ = std::fs::remove_dir_all(&secrets_dir);
}

#[test]
fn dev_server_serves_signed_peer_hook_and_config_redacts_secret_file() {
    let sec_dir = std::env::temp_dir().join(format!("seimei-peers-dev-{}", uuid4()));
    std::fs::create_dir_all(&sec_dir).unwrap();
    let secret_file = write_secret(&sec_dir, "bob.key", "dev-server-shared-secret\n");

    let cfg = format!(
        r#"
[plugins]
enabled = ["peers"]

[plugins.peers]
self_name = "alice"

[plugins.peers.bob]
url = "https://bob.example.com"
secret_file = "{}"
max_hops = 2
description = "Bob's test server"
"#,
        secret_file.display()
    );

    // Config API sanitization redacts secret_file while preserving the rest.
    let raw: toml::Table = cfg.parse().unwrap();
    let (clean, redacted) = seimei_core::config::sanitize_table(&raw);
    assert!(redacted.iter().any(|k| k == "plugins.peers.bob.secret_file"), "{redacted:?}");
    let bob = clean["plugins"]["peers"]["bob"].as_table().unwrap();
    assert!(bob.get("secret_file").is_none());
    assert_eq!(bob["url"].as_str(), Some("https://bob.example.com"));
    assert_eq!(bob["max_hops"].as_integer(), Some(2));

    // Real `seimei serve --dev` binary with login on accepts valid HMAC POST without session auth.
    let srv = start_with("peers", &cfg);
    let body = br#"{"message":"ping from dev test","hop":1,"thread_id":"dev-1"}"#;
    let ts = (now() as i64).to_string();
    let sig = sign(b"dev-server-shared-secret", &ts, body).unwrap();
    let ts_hdr = format!("X-Seimei-Peer-Timestamp: {ts}");
    let sig_hdr = format!("X-Seimei-Peer-Signature: {sig}");

    let r = call(srv.port, "POST", "/hooks/peers/bob", &["Content-Type: application/json", &ts_hdr, &sig_hdr], body);
    assert_eq!(r.status, 200, "{}", r.body);
    let j: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(j["ok"], true);
    assert_eq!(j["peer"], "bob");
    assert_eq!(j["hop"], 1);

    // Bad HMAC against real server -> 401.
    let r = call(
        srv.port,
        "POST",
        "/hooks/peers/bob",
        &["Content-Type: application/json", &ts_hdr, "X-Seimei-Peer-Signature: sha256=00"],
        body,
    );
    assert_eq!(r.status, 401, "{}", r.body);

    // Live HTTP GET /api/config redacts nested secret_file; structured PUT cannot overwrite it and preserves it on edit.
    let cookie = login(srv.port);
    let g = call(srv.port, "GET", "/api/config", &[cookie.as_str()], b"");
    assert_eq!(g.status, 200, "{}", g.body);
    assert!(!g.body.contains("bob.key"), "GET /api/config leaked secret_file: {}", g.body);

    let cfg_path = srv.home.join("cfg/seimei/config.toml");
    let before = std::fs::read_to_string(&cfg_path).unwrap();
    let bad_put = json!({
        "config": {
            "plugins": {
                "enabled": ["peers"],
                "settings": {
                    "peers": {
                        "self_name": "alice",
                        "bob": {
                            "url": "https://bob.example.com",
                            "secret_file": "/etc/passwd",
                            "max_hops": 2,
                            "description": "Bob's test server"
                        }
                    }
                }
            }
        }
    });
    let r = put_json(srv.port, "/api/config", &[cookie.as_str()], &bad_put.to_string());
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), before);

    let ok_put = json!({
        "config": {
            "plugins": {
                "enabled": ["peers"],
                "settings": {
                    "peers": {
                        "self_name": "alice",
                        "bob": {
                            "url": "https://bob.example.com",
                            "max_hops": 5,
                            "description": "Bob's test server"
                        }
                    }
                }
            }
        }
    });
    let r = put_json(srv.port, "/api/config", &[cookie.as_str()], &ok_put.to_string());
    assert_eq!(r.status, 200, "{}", r.body);
    let after = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(after.contains("max_hops = 5"), "{after}");
    assert!(after.contains(&secret_file.display().to_string()), "secret_file was wiped:\n{after}");

    let _ = std::fs::remove_dir_all(&sec_dir);
}

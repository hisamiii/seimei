//! Contract tests for `seimei-proto`: Claude CLI stream-json, ACP, Codex, local sockets, and plugin RPC.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seimei_proto::{
    BoxFuture, Client, ContentBlock, Handler, Message, Options, Permission, PermissionRequest, acp, codex,
    local::{LocalListener, LocalStream},
    plugin,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn fakes_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fakes")
}

struct TestHandler {
    mcp_calls: Mutex<Vec<String>>,
}

impl Handler for TestHandler {
    fn can_use_tool(&self, _req: PermissionRequest) -> BoxFuture<Permission> {
        Box::pin(async { Permission::Allow { updated_input: None, updated_permissions: None } })
    }
    fn mcp(&self, server: String, msg: Value) -> BoxFuture<Option<Value>> {
        self.mcp_calls.lock().unwrap().push(format!("{server}:{}", msg["method"].as_str().unwrap_or("")));
        let id = msg.get("id").cloned();
        Box::pin(async move {
            id.map(|id| json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": "ok"}]}}))
        })
    }
}

#[tokio::test]
async fn claude_stream_json_roundtrip_controls_and_mcp() {
    let base = std::env::temp_dir().join(format!("seimei-proto-claude-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let h = Arc::new(TestHandler { mcp_calls: Mutex::default() });
    let opts = Options {
        cli: Some(fakes_dir().join("claude.py")),
        cwd: Some(base.clone()),
        env: vec![
            ("FAKE_LOG".into(), base.join("log.jsonl").display().to_string()),
            ("CLAUDE_CONFIG_DIR".into(), base.display().to_string()),
        ],
        mcp_servers: json!({"seimei": {"type": "sdk", "name": "seimei"}}).as_object().unwrap().clone(),
        ..Default::default()
    };
    let mut cli = Client::connect(opts, h.clone()).await.expect("connect fake claude");
    cli.query("hello proto").unwrap();
    let mut texts = vec![];
    while let Some(ev) = cli.recv().await {
        match ev {
            Message::Assistant(m) => {
                for b in m.message.content {
                    if let ContentBlock::Text { text } = b {
                        texts.push(text);
                    }
                }
            }
            Message::Result(_) => break,
            _ => {}
        }
    }
    assert!(texts.iter().any(|t| t.contains("hello proto")), "{texts:?}");
    cli.set_model(Some("haiku")).await.unwrap();
    cli.set_permission_mode("acceptEdits").await.unwrap();
    cli.query("!call ping {}").unwrap();
    while let Some(ev) = cli.recv().await {
        if matches!(ev, Message::Result(_)) {
            break;
        }
    }
    assert!(!h.mcp_calls.lock().unwrap().is_empty());
    cli.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

struct AcpAllow;
impl acp::Handler for AcpAllow {
    fn permission(&self, req: acp::PermissionRequest) -> BoxFuture<acp::Outcome> {
        let opt = req.options.first().map(|o| o.id.clone());
        Box::pin(async move {
            match opt {
                Some(id) => acp::Outcome::Selected(id),
                None => acp::Outcome::Cancelled,
            }
        })
    }
    fn questions(&self, _qs: Vec<acp::Question>) -> BoxFuture<HashMap<String, Vec<String>>> {
        Box::pin(async { HashMap::new() })
    }
}

#[tokio::test]
async fn acp_and_codex_clients_prompt_and_plan() {
    let base = std::env::temp_dir().join(format!("seimei-proto-acp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let opts = acp::Options {
        program: fakes_dir().join("acp.py"),
        cwd: base.clone(),
        env: vec![
            ("FAKE_ACP_DIR".into(), base.display().to_string()),
            ("FAKE_ACP_LOG".into(), base.join("log.jsonl").display().to_string()),
        ],
        ..Default::default()
    };
    let mut cli = acp::Client::connect(opts, Arc::new(AcpAllow)).await.expect("connect fake acp");
    cli.prompt_text("hi acp").unwrap();
    let mut got = String::new();
    while let Some(ev) = cli.recv().await {
        match ev {
            acp::Event::Update(acp::Update::Text(t)) => got.push_str(&t),
            acp::Event::TurnEnd(_) => break,
            _ => {}
        }
    }
    assert!(got.contains("hi acp"), "{got}");
    cli.prompt_text("!plan").unwrap();
    let mut saw_plan = false;
    while let Some(ev) = cli.recv().await {
        match ev {
            acp::Event::Update(acp::Update::Plan(es)) => saw_plan = !es.is_empty(),
            acp::Event::TurnEnd(_) => break,
            _ => {}
        }
    }
    assert!(saw_plan);
    cli.close().await;

    let copts = acp::Options {
        program: fakes_dir().join("codex.py"),
        cwd: base.clone(),
        env: vec![("FAKE_CODEX_DIR".into(), base.display().to_string())],
        ..Default::default()
    };
    let mut c = codex::connect(copts, Arc::new(AcpAllow)).await.expect("connect fake codex");
    c.prompt_text("hello codex").unwrap();
    let mut cgot = String::new();
    while let Some(ev) = c.recv().await {
        match ev {
            acp::Event::Update(acp::Update::Text(t)) => cgot.push_str(&t),
            acp::Event::TurnEnd(_) => break,
            _ => {}
        }
    }
    assert!(cgot.contains("hello codex"), "{cgot}");
    c.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn local_socket_and_plugin_wire_roundtrip() {
    let dir = std::env::temp_dir().join(format!("seimei-proto-sock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("test.sock");
    let l = LocalListener::bind(&sock).unwrap();
    let srv = tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut buf = [0u8; 4];
        s.read_exact(&mut buf).await.unwrap();
        s.write_all(&buf).await.unwrap();
    });
    let mut c = LocalStream::connect(&sock).await.unwrap();
    c.write_all(b"ping").await.unwrap();
    let mut out = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(2), c.read_exact(&mut out)).await.unwrap().unwrap();
    assert_eq!(&out, b"ping");
    srv.await.unwrap();
    let line = plugin::line(&json!({"id": 7, "ok": true, "result": {"ok": true}}));
    assert_eq!(plugin::reply(&line), Some((7, Ok(json!({"ok": true})))));
    let _ = std::fs::remove_dir_all(&dir);
}

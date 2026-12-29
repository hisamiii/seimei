//! Side threads, watch rules and the files gallery: the routes behind the navigation drawer's pages.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use seimei_core::util::{as_text, chars, flag};
use seimei_core::workers::{EFFORTS, MODELS, NewThread, Quote, Summon, Worker};
use serde_json::{Map, Value, json};

use crate::{ApiResult, App, body, conflict, log_page, ok, said, text};

type Shared = State<Arc<App>>;

fn thread_of(app: &App, id: &str) -> Result<Arc<Worker>, Response> {
    app.pool.thread(id).filter(|w| w.id == id).ok_or_else(|| text(StatusCode::NOT_FOUND, "404: Not Found"))
}

/// Every thread, open and archived, newest first; and the folder a shikigami made from one starts in.
pub async fn list(State(app): Shared) -> Response {
    let rows: Vec<Value> = app.pool.threads().iter().take(500).map(|w| app.pool.thread_row(w)).collect();
    ok(json!({"threads": rows, "cwd": app.pool.last_cwd()}))
}

/// A new thread on the user's first message, from the top bar or from a message in the chat (quote: its event id).
pub async fn start(State(app): Shared, bytes: Bytes) -> ApiResult {
    let b = body(&bytes)?;
    let (said, shown, files) = said(&app, &b).await?;
    if said.is_empty() {
        return Err(text(StatusCode::BAD_REQUEST, "a thread starts with a message"));
    }
    let quote = match b["quote"].as_i64().or_else(|| as_text(&b["quote"]).parse().ok()) {
        None => None,
        Some(id) => {
            let ev = app.events.clone();
            let Some(ev) = tokio::task::spawn_blocking(move || ev.get(id)).await.ok().flatten() else {
                return Err(text(StatusCode::BAD_REQUEST, "no such message"));
            };
            let quoted = match ev["type"].as_str() {
                Some("assistant") => as_text(&ev["text"]),
                _ => seimei_core::dispatcher::quoted(&ev).0,
            };
            if quoted.is_empty() {
                return Err(text(StatusCode::BAD_REQUEST, &format!("not a message of {}'s", app.brand)));
            }
            Some(Quote { id, text: quoted })
        }
    };
    let t = NewThread { text: said, shown: Some(shown), files, quote, by_seimei: false };
    let w = app.pool.start_thread(t).await.map_err(conflict)?;
    Ok(ok(json!({"thread": app.pool.thread_row(&w)})))
}

/// A thread's row and its log: the last PAGE events, or those after ?after= (a page's cached copy), as for a shikigami.
pub async fn history(
    State(app): Shared,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let after = q.get("after").and_then(|a| a.parse::<i64>().ok());
    let (events, reset) = log_page(w.clone(), after).await;
    let mut row = app.pool.thread_row(&w);
    let listed = app.pool.thread_listing();
    let open = listed["list"].as_array().into_iter().flatten().find(|r| r["id"] == json!(w.id));
    row["context"] = open.map_or(Value::Null, |r| r["context"].clone());
    let events: Vec<&Value> = events.iter().map(|e| &**e).collect();
    Ok(ok(json!({"thread": row, "events": events, "reset": reset})))
}

/// The user writes in a thread.
pub async fn send(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    let (said, shown, files) = said(&app, &b).await?;
    if said.is_empty() {
        return Err(text(StatusCode::BAD_REQUEST, "400: Bad Request"));
    }
    let mut extra = Map::new();
    let cid = as_text(&b["cid"]);
    if !cid.is_empty() {
        extra.insert("cid".into(), json!(cid));
    }
    app.pool.thread_say(&w, &said, Some(&shown), files, false, extra).await.map_err(conflict)?;
    Ok(ok(json!({"ok": true})))
}

pub async fn stop(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let w = thread_of(&app, &id)?;
    w.stop().await;
    Ok(ok(json!({"ok": true})))
}

/// The thread's summary of itself, for the send sheet.
pub async fn summary(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let t = app.pool.thread_summary(&w).await.map_err(conflict)?;
    Ok(ok(json!({"text": t})))
}

/// Send to seimei: the user's message in the main chat, tagged with the thread, answering the message it came from.
pub async fn post(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    let said = as_text(&b["text"]).trim().to_string();
    if said.is_empty() {
        return Err(text(StatusCode::BAD_REQUEST, "400: Bad Request"));
    }
    let quote = w.rec().thread.and_then(|t| t.quote);
    let reply = match quote {
        Some(q) => {
            let ev = app.events.clone();
            tokio::task::spawn_blocking(move || ev.get(q.id)).await.ok().flatten()
        }
        None => None,
    };
    app.approvals.chat();
    app.dispatcher.send_from_thread(&said, (&w.id, &w.name()), reply.as_deref());
    app.pool.thread_sent(&w);
    Ok(ok(json!({"ok": true})))
}

/// The user saw the thread up to this event of its log.
pub async fn seen(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    app.pool.thread_seen(&w, b["last"].as_i64().unwrap_or(0));
    Ok(ok(json!({"ok": true})))
}

/// The user switches the thread's model.
pub async fn tune(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    w.tune(None, Some(&as_text(&b["model"])), None, None, None, "the user")
        .await
        .map_err(|e| text(StatusCode::BAD_REQUEST, &e))?;
    Ok(ok(app.pool.thread_row(&w)))
}

pub async fn archive(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    app.pool.set_thread_archived(&w, flag(&b["archived"])).map_err(|e| text(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    Ok(ok(json!({"archived": app.pool.archive.thread(&w.rec())})))
}

/// Make this a shikigami: the user's summon, with the thread's text as context.
pub async fn shikigami(State(app): Shared, UrlPath(id): UrlPath<String>, bytes: Bytes) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let b = body(&bytes)?;
    let pick = |k: &str, from: &[&str], or: &str| {
        let v = as_text(&b[k]);
        if from.contains(&v.as_str()) { v } else { or.to_string() }
    };
    let contexts = seimei_core::plan::get().contexts();
    let context = if contexts.contains(&"256k") { "256k" } else { contexts[0] };
    let rec = w.rec();
    let name = Some(as_text(&b["name"])).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| rec.name.clone());
    let harness = rec.harness.clone().or_else(|| app.pool.default_harness().map(String::from));
    let model = match harness.as_deref().and_then(|h| app.pool.agent(h)) {
        Some(a) => {
            let v = as_text(&b["model"]);
            if !a.models.is_empty() && a.models.iter().any(|m| m == &v) { v } else { String::new() }
        }
        None => pick("model", &MODELS, &rec.model),
    };
    let s = Summon {
        name,
        task: as_text(&b["task"]),
        cwd: as_text(&b["cwd"]),
        model,
        effort: Some(pick("effort", &EFFORTS, "high")),
        context: context.into(),
        subagents: String::new(),
        project: None,
        link: None,
        tools: vec![],
        mode: None,
        harness: rec.harness,
        account: None,
        worktree: None,
        base_ref: None,
        quiet: false,
        ephemeral: false,
        timeout_mins: None,
        handoff_from: None,
        role: None,
        can_message: vec![],
        max_peer_turns: None,
        channels: vec![],
        max_channel_messages: None,
        ..Summon::default()
    };
    let sw = app.pool.thread_to_shikigami(&w, s).await.map_err(conflict)?;
    Ok(ok(json!({"worker": sw.id, "name": sw.name(), "thread": app.pool.thread_row(&w)})))
}

/// Declarative UI panels for watches and enabled plugins.
pub async fn panels(State(app): Shared) -> Response {
    ok(json!({"panels": app.panels()}))
}

/// Dispatch an action on a declarative UI panel (`POST /api/panels/{panel}/{action}`).
pub async fn panel_action(
    State(app): Shared,
    UrlPath((panel, action)): UrlPath<(String, String)>,
    bytes: axum::body::Bytes,
) -> ApiResult {
    let b = if bytes.is_empty() { json!({}) } else { body(&bytes)? };
    let id = as_text(&b["id"]);
    if panel == "watches" && action == "remove" {
        if id.is_empty() {
            return Err(text(StatusCode::BAD_REQUEST, "id is required"));
        }
        return Ok(watch_remove(State(app), UrlPath(id)).await);
    }
    match app.pool.plugins.panel_action(&panel, &action, &id, &b).await {
        Some(Ok(v)) => Ok(ok(v)),
        Some(Err(e)) => Err(conflict(e)),
        None => Err(text(StatusCode::NOT_FOUND, "404: Not Found")),
    }
}

/// The armed watch rules, one row each.
pub async fn watches(State(app): Shared) -> Response {
    ok(json!({"watches": app.watches.rows()}))
}

/// The user removes a watch rule; seimei hears it at its next turn.
pub async fn watch_remove(State(app): Shared, UrlPath(id): UrlPath<String>) -> Response {
    let row = app.watches.rows().into_iter().find(|r| r["id"] == json!(id));
    if !app.watches.remove(&id) {
        return text(StatusCode::NOT_FOUND, "404: Not Found");
    }
    let what = row.map(|r| as_text(&r["title"])).unwrap_or_default();
    app.dispatcher.note(&format!("the user removed the watch rule {id} ({})", chars(&what, 200)), None);
    ok(json!({"ok": true}))
}

/// Gallery rows this page holds at most.
const GALLERY: usize = 600;

/// Every picture and file shown or sent in the chat, by seimei, the shikigami, the user's sessions or the user, newest first.
pub async fn gallery(State(app): Shared) -> Response {
    let items = tokio::task::spawn_blocking(move || gallery_items(&app)).await.unwrap_or_default();
    ok(json!({"items": items}))
}

fn gallery_items(app: &super::App) -> Vec<Value> {
    let mut items = vec![];
    let has_media_key = |line: &[u8]| {
        line.windows(7).any(|w| w == b"\"image\"" || w == b"\"files\"")
            || line.windows(6).any(|w| w == b"\"file\"")
            || line.windows(8).any(|w| w == b"\"images\"")
    };
    app.events.for_each_line_rev(|line| {
        if items.len() >= GALLERY {
            return false;
        }
        if !has_media_key(line) {
            return true;
        }
        let Ok(ev) = serde_json::from_slice::<Value>(line) else { return true };
        let from = match (ev["type"].as_str(), ev["from"].as_str()) {
            (Some("user"), _) => "you",
            (_, Some("seimei") | None) => app.brand.as_str(),
            (_, Some(f)) => f,
        };
        let base = json!({"event": ev["id"], "t": ev["t"], "from": from, "caption": ev["caption"]});
        let mut add = |extra: Value| {
            let mut item = base.clone();
            for (k, v) in extra.as_object().into_iter().flatten() {
                item[k] = v.clone();
            }
            items.push(item);
        };
        match ev["type"].as_str() {
            Some("image") => {
                let dims = app.files.dims(ev["file"].as_str().unwrap_or(""));
                add(json!({"type": "image", "file": ev["file"], "size": dims}));
            }
            Some("file") => add(
                json!({"type": "file", "file": ev["file"], "name": ev["name"], "bytes": ev["size"], "kind": ev["kind"]}),
            ),
            Some("user") => {
                for f in ev["files"].as_array().into_iter().flatten().rev() {
                    add(
                        json!({"type": "file", "file": f["id"], "name": f["name"], "bytes": f["size"], "kind": f["kind"]}),
                    );
                }
                for name in ev["images"].as_array().into_iter().flatten().rev() {
                    let dims = app.files.dims(name.as_str().unwrap_or(""));
                    add(json!({"type": "image", "file": name, "size": dims}));
                }
            }
            _ => {}
        }
        items.len() < GALLERY
    });
    items
}

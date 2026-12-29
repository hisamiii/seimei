//! Side threads, watch rules, panels, and the files gallery.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::response::Response;
use seimei_core::util::{as_text, chars, flag, has_bytes};
use seimei_core::workers::{EFFORTS, MODELS, NewThread, Quote, Summon, Worker};
use serde_json::{Map, Value, json};

use crate::{ApiError, ApiResult, App, JsonObj, QueryExt, body, log_page, lookup_event, ok, ok_true, said};

type Shared = State<Arc<App>>;
const GALLERY: usize = 600;

fn thread_of(app: &App, id: &str) -> Result<Arc<Worker>, ApiError> {
    app.pool.thread(id).filter(|w| w.id == id).ok_or_else(ApiError::not_found)
}
pub async fn list(State(app): Shared) -> Response {
    ok(
        json!({"threads": app.pool.threads().iter().take(500).map(|w| app.pool.thread_row(w)).collect::<Vec<_>>(), "cwd": app.pool.last_cwd()}),
    )
}
pub async fn stop(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    thread_of(&app, &id)?.stop().await;
    ok_true()
}
pub async fn summary(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    Ok(ok(json!({"text": app.pool.thread_summary(&thread_of(&app, &id)?).await.map_err(ApiError::conflict)?})))
}
pub async fn seen(State(app): Shared, UrlPath(id): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let w = thread_of(&app, &id)?;
    app.pool.thread_seen(&w, b["last"].as_i64().unwrap_or(0));
    ok_true()
}
pub async fn panels(State(app): Shared) -> Response {
    ok(json!({"panels": app.panels()}))
}
pub async fn watches(State(app): Shared) -> Response {
    ok(json!({"watches": app.watches.rows()}))
}
pub async fn gallery(State(app): Shared) -> Response {
    crate::blocking_json(move || json!({"items": gallery_items(&app)})).await
}

pub async fn start(State(app): Shared, JsonObj(b): JsonObj) -> ApiResult {
    let (said, shown, files) = said(&app, &b).await?;
    if said.is_empty() {
        return Err(ApiError::bad("a thread starts with a message"));
    }
    let quote = match b["quote"].as_i64().or_else(|| as_text(&b["quote"]).parse().ok()) {
        None => None,
        Some(id) => {
            let ev = lookup_event(&app, id).await.ok_or_else(|| ApiError::bad("no such message"))?;
            let quoted =
                if ev["type"] == "assistant" { as_text(&ev["text"]) } else { seimei_core::dispatcher::quoted(&ev).0 };
            if quoted.is_empty() {
                return Err(ApiError::bad(format!("not a message of {}'s", app.brand)));
            }
            Some(Quote { id, text: quoted })
        }
    };
    let w = app
        .pool
        .start_thread(NewThread { text: said, shown: Some(shown), files, quote, by_seimei: false })
        .await
        .map_err(ApiError::conflict)?;
    Ok(ok(json!({"thread": app.pool.thread_row(&w)})))
}

pub async fn history(
    State(app): Shared,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let (events, reset) = log_page(w.clone(), q.q_i64("after")).await;
    let mut row = app.pool.thread_row(&w);
    row["context"] = app.pool.thread_listing()["list"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["id"] == json!(w.id))
        .map_or(Value::Null, |r| r["context"].clone());
    Ok(ok(json!({"thread": row, "events": events.iter().map(|e| &**e).collect::<Vec<_>>(), "reset": reset})))
}

pub async fn send(State(app): Shared, UrlPath(id): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let (said, shown, files) = said(&app, &b).await?;
    if said.is_empty() {
        return Err(ApiError::bad("400: Bad Request"));
    }
    let mut extra = Map::new();
    let cid = as_text(&b["cid"]);
    if !cid.is_empty() {
        extra.insert("cid".into(), json!(cid));
    }
    app.pool.thread_say(&w, &said, Some(&shown), files, false, extra).await.map_err(ApiError::conflict)?;
    ok_true()
}

pub async fn post(State(app): Shared, UrlPath(id): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let said = as_text(&b["text"]).trim().to_string();
    if said.is_empty() {
        return Err(ApiError::bad("400: Bad Request"));
    }
    let reply = match w.rec().thread.and_then(|t| t.quote) {
        Some(q) => lookup_event(&app, q.id).await,
        None => None,
    };
    app.approvals.chat();
    app.dispatcher.send_from_thread(&said, (&w.id, &w.name()), reply.as_deref());
    app.pool.thread_sent(&w);
    ok_true()
}

pub async fn tune(State(app): Shared, UrlPath(id): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let w = thread_of(&app, &id)?;
    w.tune(None, Some(&as_text(&b["model"])), None, "the user").await.map_err(ApiError::bad)?;
    Ok(ok(app.pool.thread_row(&w)))
}

pub async fn archive(State(app): Shared, UrlPath(id): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let w = thread_of(&app, &id)?;
    app.pool.set_thread_archived(&w, flag(&b["archived"])).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(ok(json!({"archived": app.pool.archive.thread(&w.rec())})))
}

pub async fn shikigami(State(app): Shared, UrlPath(id): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let w = thread_of(&app, &id)?;
    let pick = |k: &str, from: &[&str], or: &str| {
        let v = as_text(&b[k]);
        if from.contains(&v.as_str()) { v } else { or.into() }
    };
    let contexts = seimei_core::plan::get().contexts();
    let rec = w.rec();
    let name = Some(as_text(&b["name"])).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| rec.name.clone());
    let model = match rec
        .harness
        .clone()
        .or_else(|| app.pool.default_harness().map(String::from))
        .as_deref()
        .and_then(|h| app.pool.agent(h))
    {
        Some(a) => {
            let v = as_text(&b["model"]);
            if a.models.iter().any(|m| m == &v) { v } else { String::new() }
        }
        None => pick("model", &MODELS, &rec.model),
    };
    let sw = app
        .pool
        .thread_to_shikigami(
            &w,
            Summon {
                name,
                task: as_text(&b["task"]),
                cwd: as_text(&b["cwd"]),
                model,
                effort: Some(pick("effort", &EFFORTS, "high")),
                context: if contexts.contains(&"256k") { "256k" } else { contexts[0] }.into(),
                harness: rec.harness,
                ..Summon::default()
            },
        )
        .await
        .map_err(ApiError::conflict)?;
    Ok(ok(json!({"worker": sw.id, "name": sw.name(), "thread": app.pool.thread_row(&w)})))
}

pub async fn panel_action(
    State(app): Shared,
    UrlPath((panel, action)): UrlPath<(String, String)>,
    bytes: axum::body::Bytes,
) -> ApiResult {
    let b = if bytes.is_empty() { json!({}) } else { body(&bytes)? };
    let id = as_text(&b["id"]);
    if panel == "watches" && action == "remove" {
        if id.is_empty() {
            return Err(ApiError::bad("id is required"));
        }
        return watch_remove(State(app), UrlPath(id)).await;
    }
    match app.pool.plugins.panel_action(&panel, &action, &id, &b).await {
        Some(Ok(v)) => Ok(ok(v)),
        Some(Err(e)) => Err(ApiError::conflict(e)),
        None => Err(ApiError::not_found()),
    }
}

pub async fn watch_remove(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let what =
        app.watches.rows().into_iter().find(|r| r["id"] == json!(id)).map(|r| as_text(&r["title"])).unwrap_or_default();
    if !app.watches.remove(&id) {
        return Err(ApiError::not_found());
    }
    app.dispatcher.note(&format!("the user removed the watch rule {id} ({})", chars(&what, 200)), None);
    ok_true()
}

fn gallery_items(app: &App) -> Vec<Value> {
    let mut items = vec![];
    app.events.for_each_line_rev(|line| {
        if items.len() >= GALLERY { return false; }
        if ![b"\"image\"".as_slice(), b"\"files\"", b"\"file\"", b"\"images\""].iter().any(|k| has_bytes(line, k)) { return true; }
        let Ok(ev) = serde_json::from_slice::<Value>(line) else { return true };
        let from = match (ev["type"].as_str(), ev["from"].as_str()) { (Some("user"), _) => "you", (_, Some("seimei") | None) => app.brand.as_str(), (_, Some(f)) => f };
        let push_img = |items: &mut Vec<Value>, file: &Value| items.push(json!({"event": ev["id"], "t": ev["t"], "from": from, "caption": ev["caption"], "type": "image", "file": file, "size": app.files.dims(file.as_str().unwrap_or(""))}));
        let push_file = |items: &mut Vec<Value>, file: &Value, name: &Value, bytes: &Value, kind: &Value| items.push(json!({"event": ev["id"], "t": ev["t"], "from": from, "caption": ev["caption"], "type": "file", "file": file, "name": name, "bytes": bytes, "kind": kind}));
        match ev["type"].as_str() {
            Some("image") => push_img(&mut items, &ev["file"]),
            Some("file") => push_file(&mut items, &ev["file"], &ev["name"], &ev["size"], &ev["kind"]),
            Some("user") => {
                for f in ev["files"].as_array().into_iter().flatten().rev() { push_file(&mut items, &f["id"], &f["name"], &f["size"], &f["kind"]); }
                for name in ev["images"].as_array().into_iter().flatten().rev() { push_img(&mut items, name); }
            }
            _ => {}
        }
        items.len() < GALLERY
    });
    items
}

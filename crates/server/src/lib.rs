#![forbid(unsafe_code)]
//! HTTP, SSE, and WebSocket server for seimei's web UI, phone app, MCP bridge, and plugin hooks.

pub mod adb;
pub mod asr;
pub mod commands;
pub mod skills;
mod voice;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/web.rs"));
}

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::fmt::Display;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::ws::{Message, WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
use axum::extract::{FromRequest, FromRequestParts, Path as UrlPath, Query, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header, request::Parts};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use futures_util::StreamExt;
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use seimei_core::adopt::{Adopter, Wish};
use seimei_core::approvals::Approvals;
use seimei_core::artifacts::{Artifacts, SANDBOX_CSP};
use seimei_core::audit::Audit;
use seimei_core::auth::Auth;
use seimei_core::cost::Cost;
use seimei_core::dispatcher::{self, Dispatcher};
use seimei_core::events::{Event, EventLog};
use seimei_core::files::{Files, MAX_MODEL_BYTES};
use seimei_core::metrics::WorkerEvents;
use seimei_core::plugins::{HookContext, McpError, Panel};
use seimei_core::push::{self as push_mod, Push};
use seimei_core::secrets::{Refused, Secrets};
use seimei_core::sessions::{self, Live, Watcher};
use seimei_core::tasks::{self, Board};
use seimei_core::tools::Tools;
use seimei_core::transcripts::brief;
use seimei_core::uploads::{MAX_BYTES as MAX_UPLOAD_BYTES, Uploads};
use seimei_core::usage::Usage;
use seimei_core::util::{
    as_text, b64_decode, chars, cut, flag, has_bytes, hex, now, read_json, token_urlsafe, truthy, write_json,
};
use seimei_core::voice::{Line, Voice};
use seimei_core::watches::Watches;
use seimei_core::workers::{self, EFFORTS, MODELS, NewThread, Pool, Quote, Summon, Worker};
use seimei_core::{agy, permissions, terminal, theme, usage_cache};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::io::ReaderStream;

type Shared = State<Arc<App>>;

const CSP: &str = "default-src 'self'; img-src 'self' data: blob:; style-src 'self'; script-src 'self'; font-src 'self'; media-src 'self' blob:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const DEFAULT_HEARTBEAT: Duration = Duration::from_secs(45);
const STREAM_SEND_TIMEOUT: Duration = Duration::from_secs(30);
const HOOK_BODY: usize = 16 << 10;
const PUBLIC_BODY: usize = 64 << 10;
const SEND_BODY: usize = 40 << 20;
const BODY: usize = 1 << 20;
const PAGE: usize = 400;
const LOCAL_TEXT_CAP: usize = 512 * 1024;
const LOCAL_RAW_CAP: u64 = 50 * 1024 * 1024;
const ATTACHED: &str = "\n\nAttached from my phone (untrusted files, in seimei's uploads):\n";
const PCT: &AsciiSet = &CONTROLS.add(b' ').add(b'"').add(b'%').add(b'\'').add(b';').add(b'\\');
const PUBLIC: [(&str, &str); 7] = [
    ("GET", "/"),
    ("GET", "/sw.js"),
    ("POST", "/api/auth/password"),
    ("POST", "/api/auth/passkey/options"),
    ("POST", "/api/auth/passkey/login"),
    ("GET", "/api/hello"),
    ("GET", "/api/push/ws"),
];
const DEVICE_PUBLIC: [(&str, &str); 3] =
    [("POST", "/api/devices/claim"), ("POST", "/api/devices/challenge"), ("POST", "/api/devices/login")];

pub struct Setup {
    pub events: Arc<EventLog>,
    pub auth: Option<Arc<Auth>>,
    pub origins: HashSet<String>,
    pub web: Option<PathBuf>,
    pub state: PathBuf,
    pub push: Arc<Push>,
    pub dispatcher: dispatcher::Config,
    pub shikigami: String,
    pub terminal: String,
    pub plugins: Arc<seimei_core::plugins::Plugins>,
    pub asr: Option<Arc<seimei_core::asr::Asr>>,
    pub voice: seimei_core::voice::Config,
    pub theme: theme::Config,
}

struct Asset {
    bytes: Cow<'static, [u8]>,
    gzip: bool,
}
struct WebBundle {
    etag: HeaderValue,
    theme: theme::Config,
    assets: HashMap<String, Asset>,
    pages: HashMap<String, Asset>,
}

pub struct App {
    pub brand: String,
    pub config_path: PathBuf,
    pub events: Arc<EventLog>,
    pub auth: Option<Arc<Auth>>,
    pub origins: HashSet<String>,
    pub app_dir: PathBuf,
    pub theme: PathBuf,
    pub board: Arc<Mutex<Board>>,
    pub dispatcher: Arc<Dispatcher>,
    pub approvals: Arc<Approvals>,
    pub files: Arc<Files>,
    pub uploads: Arc<Uploads>,
    pub artifacts: Arc<Artifacts>,
    pub push: Arc<Push>,
    pub pool: Arc<Pool>,
    pub watcher: Arc<Watcher>,
    pub adopter: Arc<Adopter>,
    pub watches: Arc<Watches>,
    pub usage: Arc<Usage>,
    pub cost: Arc<Cost>,
    pub worker_events: Arc<WorkerEvents>,
    pub asr: Option<Arc<seimei_core::asr::Asr>>,
    pub voice: Option<Arc<Voice>>,
    pub voice_calls: voice::ActiveCalls,
    pub adb: adb::Relay,
    pub secrets: Arc<Secrets>,
    web_dir: Option<PathBuf>,
    web: RwLock<WebBundle>,
    config_lock: Mutex<()>,
    hosts: HashSet<String>,
    audit: PathBuf,
    shutdown: tokio::sync::watch::Sender<bool>,
}

impl App {
    pub fn new(setup: Setup) -> std::io::Result<App> {
        let (st, brand) = (&setup.state, setup.push.brand().to_string());
        let mut hosts: HashSet<String> = ["localhost", "127.0.0.1", "::1"].into_iter().map(String::from).collect();
        for o in &setup.origins {
            if let Some(h) = url::Url::parse(o).ok().and_then(|u| u.host_str().map(String::from)) {
                hosts.insert(h);
            }
        }
        let web_bundle = build_web_bundle(setup.web.as_deref(), &brand, setup.theme);
        let board = Arc::new(Mutex::new(Board::open(&st.join("tasks.json"), Some(setup.events.clone()))));
        let usage = Arc::new(Usage::new(st, Some(setup.events.clone())));
        let cost = Arc::new(Cost::with_cache(&workers::harness::projects_dir(), st.join("cost-cache.json")));
        let approvals = Arc::new(Approvals::new(setup.events.clone()));
        let audit = Arc::new(Audit::new(st));
        let pool = Pool::new(
            st,
            &setup.shikigami,
            &setup.dispatcher.about,
            workers::Parts {
                events: setup.events.clone(),
                board: board.clone(),
                usage: usage.clone(),
                approvals: approvals.clone(),
                audit: audit.clone(),
                terminal: setup.terminal,
                plugins: setup.plugins,
            },
        )?;
        if setup.dispatcher.on_acp() {
            let _ = pool.thread_harness.set(setup.dispatcher.harness.clone());
        }
        if let Some(m) = &setup.dispatcher.explicit_model {
            let _ = pool.thread_model.set(m.clone());
        }
        let (files, uploads, artifacts) = (pool.files.clone(), pool.uploads.clone(), pool.artifacts.clone());
        let p = pool.clone();
        let _ = audit.tell.set(Box::new(move |w, line, urgent, key| p.tell(w, line, urgent, key)));
        let worker_events = Arc::new(WorkerEvents::new(setup.events.clone()));
        let adopter = Adopter::new(pool.clone(), approvals.clone(), st);
        let p = pool.clone();
        let watches = Arc::new(Watches::new(
            &st.join("watches.json"),
            setup.push.clone(),
            Box::new(move |l| p.notify(l, false, None)),
        ));
        let _ = watches.plugins.set(pool.plugins.clone());
        let (w_weak, ev_p, pl_p) = (Arc::downgrade(&watches), setup.events.clone(), pool.plugins.clone());
        let _ = watches.on_change.set(Box::new(move || {
            if let Some(w) = w_weak.upgrade() {
                let mut panels = vec![w.panel()];
                panels.extend(pl_p.panels());
                ev_p.flash(json!({"type": "panels", "panels": panels}));
            }
        }));
        let p = pool.clone();
        let _ = watches.worker_state.set(Box::new(move |id| p.get(id).map(|w| w.state())));
        let p = pool.clone();
        let _ = watches.worker_report.set(Box::new(move |id| {
            let w = p.get(id)?;
            let r = w.rec();
            let t = if !r.result.trim().is_empty() {
                r.result
            } else {
                seimei_core::tools::peek_log_last_assistant(w.log.path()).unwrap_or(r.summary)
            };
            let tr = t.trim();
            (!tr.is_empty()).then(|| tr.to_string())
        }));
        let (line, secrets) =
            (Arc::new(Line::default()), Arc::new(Secrets::new(st, setup.events.clone(), approvals.clone())));
        let tools = Arc::new(Tools {
            secrets: secrets.clone(),
            line: line.clone(),
            adopter: adopter.clone(),
            watches: watches.clone(),
            pool: pool.clone(),
            worker_events: worker_events.clone(),
            events: setup.events.clone(),
            files: files.clone(),
            uploads: uploads.clone(),
            artifacts: artifacts.clone(),
            board: board.clone(),
            usage: usage.clone(),
            cost: cost.clone(),
            push: setup.push.clone(),
            ask: setup.dispatcher.on_acp(),
            offer: Default::default(),
        });
        let t_weak = Arc::downgrade(&tools);
        let _ = pool.plugins.seimei.set(Box::new(move |msg| {
            let t = t_weak.clone();
            Box::pin(async move {
                match t.upgrade() {
                    Some(tools) => tools.handle(msg).await,
                    None => None,
                }
            })
        }));
        let dispatcher = Dispatcher::new(
            setup.dispatcher,
            setup.events.clone(),
            st,
            usage.clone(),
            approvals.clone(),
            audit,
            tools.clone(),
        );
        let voice = setup.voice.on.then(|| {
            let reader = tools.clone();
            Voice::new(
                setup.voice,
                setup.events.clone(),
                dispatcher.clone(),
                Box::new(move |n, a| reader.lookup(n, a)),
                setup.asr.clone(),
                line,
            )
        });
        let _ = pool.dispatcher.set(dispatcher.clone());
        let d = dispatcher.clone();
        let _ = watches.wake.set(Box::new(move |l| d.wake(l)));
        let _ = pool.watches.set(watches.clone());
        let _ = pool.push.set(setup.push.clone());
        let watcher = Arc::new(Watcher::new(setup.events.clone(), pool.clone()));
        Ok(App {
            brand,
            config_path: seimei_core::util::config_file(),
            events: setup.events,
            auth: setup.auth,
            origins: setup.origins,
            app_dir: st.join("app"),
            theme: st.join("theme.json"),
            board,
            dispatcher,
            approvals,
            files,
            uploads,
            artifacts,
            push: setup.push,
            pool,
            watcher,
            adopter,
            watches,
            usage,
            cost,
            worker_events,
            asr: setup.asr,
            voice,
            voice_calls: voice::ActiveCalls::default(),
            adb: adb::Relay::default(),
            secrets,
            web_dir: setup.web,
            web: RwLock::new(web_bundle),
            config_lock: Mutex::new(()),
            hosts,
            audit: st.join("audit.jsonl"),
            shutdown: tokio::sync::watch::channel(false).0,
        })
    }
    pub fn panels(&self) -> Vec<Panel> {
        let mut p = vec![self.watches.panel()];
        p.extend(self.pool.plugins.panels());
        p
    }
    pub fn with_config_path(mut self, path: PathBuf) -> Self {
        self.config_path = path;
        self
    }
    pub fn reload_theme(&self, cfg: theme::Config) {
        *self.web.write().unwrap() = build_web_bundle(self.web_dir.as_deref(), &self.brand, cfg);
    }
    pub fn shutdown_streams(&self) {
        self.events.close();
        self.push.stream.close_all();
        self.adb.close_waiting();
        let _ = self.shutdown.send(true);
    }
    pub(crate) fn shutdown_rx(&self) -> tokio::sync::watch::Receiver<bool> {
        self.shutdown.subscribe()
    }
    pub fn alarm(events: &EventLog, push: &Arc<Push>, title: &str, text: &str) {
        let _ = events.add(json!({"type": "system", "level": "error", "text": format!("{title}. {text}")}));
        push.ping(title, text, "urgent", None, false);
    }
    pub(crate) fn sized<'a>(&self, ev: &'a Value) -> Cow<'a, Value> {
        if ev["type"] == "image"
            && ev.get("w").is_none()
            && let Some([w, h]) = ev["file"].as_str().and_then(|f| self.files.dims(f))
        {
            let mut c = ev.clone();
            (c["w"], c["h"]) = (json!(w), json!(h));
            return Cow::Owned(c);
        }
        if ev.get("sizes").is_none()
            && let Some(imgs) = ev["images"].as_array().filter(|a| !a.is_empty())
        {
            let mut c = ev.clone();
            c["sizes"] = json!(
                imgs.iter().map(|i| i.as_str().and_then(|f| self.files.dims(f)).unwrap_or([0, 0])).collect::<Vec<_>>()
            );
            return Cow::Owned(c);
        }
        Cow::Borrowed(ev)
    }
    fn theme_api(&self) -> Option<Value> {
        self.web.read().unwrap().theme.api_json()
    }
}

pub(crate) enum ApiError {
    Text(StatusCode, Cow<'static, str>),
    Json(StatusCode, Value),
    Raw(Box<Response>),
}
impl ApiError {
    pub(crate) fn status(code: StatusCode, msg: impl Into<Cow<'static, str>>) -> Self {
        Self::Text(code, msg.into())
    }
    pub(crate) fn bad(msg: impl Into<Cow<'static, str>>) -> Self {
        Self::status(StatusCode::BAD_REQUEST, msg)
    }
    pub(crate) fn forbidden(msg: &'static str) -> Self {
        Self::status(StatusCode::FORBIDDEN, msg)
    }
    pub(crate) fn not_found() -> Self {
        Self::status(StatusCode::NOT_FOUND, "404: Not Found")
    }
    pub(crate) fn internal(msg: impl Into<Cow<'static, str>>) -> Self {
        Self::status(StatusCode::INTERNAL_SERVER_ERROR, msg)
    }
    pub(crate) fn conflict(e: impl Display) -> Self {
        Self::Json(StatusCode::CONFLICT, json!({"error": e.to_string()}))
    }
    pub(crate) fn json(code: StatusCode, v: Value) -> Self {
        Self::Json(code, v)
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Text(c, m) => text(c, &m),
            Self::Json(c, v) => json_status(c, v),
            Self::Raw(r) => *r,
        }
    }
}
pub(crate) type ApiResult<T = Response> = Result<T, ApiError>;

pub(crate) fn text(status: StatusCode, body: &str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], body.to_string()).into_response()
}
fn json_status(status: StatusCode, v: Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], v.to_string()).into_response()
}
pub(crate) fn ok(v: Value) -> Response {
    json_status(StatusCode::OK, v)
}
pub(crate) fn ok_true() -> ApiResult {
    Ok(ok(json!({"ok": true})))
}
pub(crate) async fn blocking_json<F: FnOnce() -> Value + Send + 'static>(f: F) -> Response {
    ok(tokio::task::spawn_blocking(f).await.unwrap_or_else(|_| json!({})))
}
pub(crate) fn body(bytes: &Bytes) -> Result<Value, ApiError> {
    serde_json::from_slice::<Value>(bytes).ok().filter(Value::is_object).ok_or_else(|| ApiError::bad("Bad request."))
}
pub(crate) struct JsonObj(pub Value);
impl<S: Send + Sync> FromRequest<S> for JsonObj {
    type Rejection = ApiError;
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(body(&Bytes::from_request(req, state).await.map_err(|_| ApiError::bad("Bad request."))?)?))
    }
}
fn auth(app: &App) -> &Auth {
    app.auth.as_ref().expect("auth route requires auth")
}

pub(crate) struct PhoneDevice(pub String);
impl FromRequestParts<Arc<App>> for PhoneDevice {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Self::Rejection> {
        app.auth
            .as_ref()
            .and_then(|a| a.device_of(&parts.headers))
            .map(Self)
            .ok_or_else(|| ApiError::forbidden("only the phone app registers for notifications"))
    }
}
struct BrowserOnly(String);
impl FromRequestParts<Arc<App>> for BrowserOnly {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Self::Rejection> {
        auth(app)
            .browser_of(&parts.headers)
            .map(Self)
            .ok_or_else(|| ApiError::forbidden("the phone app has its own notifications"))
    }
}
struct FreshBrowser;
impl FromRequestParts<Arc<App>> for FreshBrowser {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Self::Rejection> {
        auth(app)
            .recent(&parts.headers)
            .then_some(Self)
            .ok_or_else(|| ApiError::json(StatusCode::FORBIDDEN, json!({"error": "Log out and in again first"})))
    }
}

pub(crate) trait QueryExt {
    fn q_str(&self, k: &str) -> &str;
    fn q_i64(&self, k: &str) -> Option<i64>;
    fn q_u64(&self, k: &str) -> Option<u64>;
    fn q_digits<T: FromStr>(&self, k: &str) -> Option<T>;
}
impl QueryExt for HashMap<String, String> {
    fn q_str(&self, k: &str) -> &str {
        self.get(k).map_or("", String::as_str)
    }
    fn q_i64(&self, k: &str) -> Option<i64> {
        self.get(k)?.parse().ok()
    }
    fn q_u64(&self, k: &str) -> Option<u64> {
        self.get(k)?.parse().ok()
    }
    fn q_digits<T: FromStr>(&self, k: &str) -> Option<T> {
        self.get(k).filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()
    }
}

pub(crate) async fn wait_shutdown(shut: &mut tokio::sync::watch::Receiver<bool>) {
    let _ = shut.wait_for(|&v| v).await;
}
pub(crate) fn ws_origin_ok(app: &App, headers: &HeaderMap) -> Result<(), ApiError> {
    if app.auth.is_some()
        && Auth::bearer(headers).is_none()
        && !headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()).is_some_and(|o| app.origins.contains(o))
    {
        return Err(ApiError::forbidden("forbidden"));
    }
    Ok(())
}
async fn log_page(w: Arc<Worker>, after: Option<i64>) -> (Vec<Event>, bool) {
    tokio::task::spawn_blocking(move || match after {
        Some(a) if a > 0 => {
            let (evs, reset, _) = w.log.after_bounded(a, PAGE);
            (evs, reset)
        }
        _ => (w.log.before(None, PAGE), true),
    })
    .await
    .unwrap_or((vec![], true))
}
async fn lookup_event(app: &App, id: i64) -> Option<Event> {
    let ev = app.events.clone();
    tokio::task::spawn_blocking(move || ev.get(id)).await.ok().flatten()
}
fn resolve_uploads(app: &App, raw: &Value) -> Result<(Vec<Value>, Vec<Value>), ApiError> {
    let Some(arr) = raw.as_array() else { return Ok((vec![], vec![])) };
    if arr.len() > 10 {
        return Err(ApiError::bad("text, up to 6 images or up to 10 files"));
    }
    let (mut infos, mut chips) = (Vec::with_capacity(arr.len()), Vec::with_capacity(arr.len()));
    for id in arr {
        let info = id.as_str().and_then(|s| app.uploads.info(s)).ok_or_else(|| ApiError::bad("unknown file"))?;
        chips.push(json!({"id": info["id"], "name": info["name"], "size": info["size"], "kind": info["kind"]}));
        infos.push(info);
    }
    Ok((infos, chips))
}
async fn said(app: &App, b: &Value) -> Result<(String, String, Vec<Value>), ApiError> {
    let shown = as_text(&b["text"]).trim().to_string();
    let (infos, chips) = resolve_uploads(app, &b["files"])?;
    if infos.is_empty() {
        return Ok((shown.clone(), shown, chips));
    }
    let lines: Vec<String> = infos
        .iter()
        .map(|i| {
            let mut s = as_text(&i["path"]);
            if let Some(m) = i["media"].as_str().filter(|m| !m.is_empty()) {
                s.push_str(&format!(" ({m})"));
            }
            s
        })
        .collect();
    Ok((format!("{shown}{ATTACHED}{}", lines.join("\n")).trim().to_string(), shown, chips))
}

// --- Web assets, branding, theme injection ---

fn is_compressible(name: &str) -> bool {
    matches!(name.rsplit('.').next(), Some("html" | "css" | "js" | "webmanifest" | "json" | "svg" | "txt" | "LICENSE"))
}
fn gzip_bytes(raw: &[u8], level: Compression) -> Option<Vec<u8>> {
    let mut enc = GzEncoder::new(Vec::new(), level);
    enc.write_all(raw).ok()?;
    let gz = enc.finish().ok()?;
    (gz.len() < raw.len()).then_some(gz)
}
fn pack_asset(name: &str, raw: Vec<u8>) -> Asset {
    if !matches!(name, "index.html" | "login.html")
        && is_compressible(name)
        && raw.len() >= 256
        && let Some(gz) = gzip_bytes(&raw, Compression::default())
    {
        return Asset { bytes: Cow::Owned(gz), gzip: true };
    }
    Asset { bytes: Cow::Owned(raw), gzip: false }
}
fn gunzip_cow(a: &Asset) -> Cow<'_, [u8]> {
    if !a.gzip {
        return Cow::Borrowed(&a.bytes);
    }
    let mut out = Vec::new();
    let _ = GzDecoder::new(&a.bytes[..]).read_to_end(&mut out);
    Cow::Owned(out)
}
fn build_web_bundle(web: Option<&Path>, brand: &str, cfg: theme::Config) -> WebBundle {
    let mut files: Vec<(String, Asset)> = match web {
        Some(dir) => {
            let (mut paths, mut stack) = (vec![], vec![dir.to_path_buf()]);
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else {
                        paths.push(p);
                    }
                }
            }
            paths.sort();
            paths
                .into_iter()
                .filter_map(|p| {
                    let name = p.strip_prefix(dir).ok()?.to_string_lossy().replace('\\', "/");
                    Some((name.clone(), pack_asset(&name, std::fs::read(&p).ok()?)))
                })
                .collect()
        }
        None => {
            embedded::WEB.iter().map(|&(n, b, g)| (n.to_string(), Asset { bytes: Cow::Borrowed(b), gzip: g })).collect()
        }
    };
    for (name, asset) in &mut files {
        match name.as_str() {
            "manifest.webmanifest" => {
                if let Ok(mut v) = serde_json::from_slice::<Value>(&gunzip_cow(asset))
                    && let Some(o) = v.as_object_mut()
                {
                    o.insert("name".into(), json!(brand));
                    o.insert("short_name".into(), json!(brand));
                    if !cfg.is_empty()
                        && let Some(s) = cfg.default_surface()
                    {
                        o.insert("background_color".into(), json!(s));
                        o.insert("theme_color".into(), json!(s));
                    }
                    if let Ok(raw) = serde_json::to_vec_pretty(&v) {
                        *asset = pack_asset(name, raw);
                    }
                }
            }
            "sw.js" => {
                let rep =
                    format!("d.title || {}", serde_json::to_string(brand).unwrap_or_else(|_| "\"seimei\"".into()));
                *asset = pack_asset(
                    name,
                    String::from_utf8_lossy(&gunzip_cow(asset)).replace("d.title || 'seimei'", &rep).into_bytes(),
                );
            }
            "style.css" if !cfg.is_empty() => {
                if let Some(extra) = cfg.default_css() {
                    let mut raw = gunzip_cow(asset).into_owned();
                    raw.extend_from_slice(extra.as_bytes());
                    *asset = pack_asset(name, raw);
                }
            }
            _ => {}
        }
    }
    if !cfg.is_empty()
        && let Some(cj) = cfg.custom_theme_json()
    {
        let a = pack_asset("themes/custom.json", cj);
        if let Some((_, slot)) = files.iter_mut().find(|(n, _)| n == "themes/custom.json") {
            *slot = a;
        } else {
            files.push(("themes/custom.json".into(), a));
            files.sort_by(|a, b| a.0.cmp(&b.0));
        }
    }
    let mut sha = openssl::sha::Sha256::new();
    sha.update(brand.as_bytes());
    if let Some(m) = cfg.web_meta_json() {
        sha.update(m.as_bytes());
    }
    for (n, a) in &files {
        sha.update(n.as_bytes());
        sha.update(&a.bytes);
    }
    let version = hex(&sha.finish())[..12].to_string();
    let etag = HeaderValue::from_str(&format!("\"{version}\"")).expect("etag");
    let (mut assets, mut pages) = (files.into_iter().collect::<HashMap<_, _>>(), HashMap::new());
    let esc = seimei_core::brand::html_escape(brand);
    for p in ["index.html", "login.html"] {
        if let Some(a) = assets.remove(p) {
            let mut h = String::from_utf8_lossy(&gunzip_cow(&a)).into_owned();
            for (from, to) in [
                (
                    "<meta name=\"application-name\" content=\"seimei\">",
                    format!("<meta name=\"application-name\" content=\"{esc}\">"),
                ),
                ("<title>seimei</title>", format!("<title>{esc}</title>")),
                ("<h1 id=\"title\">seimei</h1>", format!("<h1 id=\"title\">{esc}</h1>")),
                ("<h1>seimei</h1>", format!("<h1>{esc}</h1>")),
                ("<b id=\"hello-name\">seimei</b>", format!("<b id=\"hello-name\">{esc}</b>")),
                ("<b>seimei</b>", format!("<b id=\"hello-name\">{esc}</b>")),
                ("placeholder=\"Message seimei\"", format!("placeholder=\"Message {esc}\"")),
                ("aria-label=\"Message seimei\"", format!("aria-label=\"Message {esc}\"")),
            ] {
                h = h.replace(from, &to);
            }
            if !cfg.is_empty() {
                let mut tag = "<meta name=\"theme-color\" content=\"#1e1e2e\">".to_string();
                if let Some(s) = cfg.default_surface() {
                    let next = format!("<meta name=\"theme-color\" content=\"{s}\">");
                    h = h.replace(&tag, &next);
                    tag = next;
                }
                if let Some(meta) = cfg.web_meta_json()
                    && h.contains(&tag)
                {
                    h = h.replacen(
                        &tag,
                        &format!(
                            "{tag}\n<meta name=\"seimei-theme\" content=\"{}\">",
                            seimei_core::brand::html_escape(&meta)
                        ),
                        1,
                    );
                }
            }
            let raw = h.replace("\"static/", &format!("\"static/{version}/")).into_bytes();
            let packed = match gzip_bytes(&raw, Compression::default()) {
                Some(gz) => Asset { bytes: Cow::Owned(gz), gzip: true },
                None => Asset { bytes: Cow::Owned(raw), gzip: false },
            };
            pages.insert(p.to_string(), packed);
        }
    }
    WebBundle { etag, theme: cfg, assets, pages }
}

fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html",
        "css" => "text/css",
        "js" => "text/javascript",
        "webmanifest" => "application/manifest+json",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "woff2" => "font/woff2",
        "wav" => "audio/wav",
        "txt" | "license" => "text/plain",
        _ => "application/octet-stream",
    }
}
fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.split(',').any(|p| p.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("gzip")))
}
fn strip_weak(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix("W/").or_else(|| s.strip_prefix("w/")).unwrap_or(s)
}
fn check_etag_304(inm: Option<&str>, etag: &HeaderValue, cc: HeaderValue, vary: bool) -> Option<Response> {
    let want = strip_weak(etag.to_str().ok()?);
    if !inm?.split(',').any(|p| {
        let p = p.trim();
        p == "*" || strip_weak(p) == want
    }) {
        return None;
    }
    let mut r = StatusCode::NOT_MODIFIED.into_response();
    r.headers_mut().insert(header::ETAG, etag.clone());
    r.headers_mut().insert(header::CACHE_CONTROL, cc);
    if vary {
        r.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    Some(r)
}
fn serve_asset(a: &Asset, ctype: &'static str, cc: &'static str, etag: Option<HeaderValue>, gz: bool) -> Response {
    let (body, enc) =
        if a.gzip && gz { (a.bytes.clone().into_owned(), true) } else { (gunzip_cow(a).into_owned(), false) };
    let mut r = (StatusCode::OK, body).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cc));
    h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    if enc {
        h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    if let Some(et) = etag {
        h.insert(header::ETAG, et);
    }
    r
}
async fn serve_stream(path: &Path, ctype: &str, cc: &'static str, extra: Vec<(HeaderName, HeaderValue)>) -> ApiResult {
    let f = tokio::fs::File::open(path).await.map_err(|_| ApiError::not_found())?;
    let len = f.metadata().await.map_err(|_| ApiError::not_found())?.len();
    let mut r = Response::new(Body::from_stream(ReaderStream::with_capacity(f, 32 * 1024)));
    let h = r.headers_mut();
    if let Ok(v) = HeaderValue::from_str(ctype) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cc));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    for (k, v) in extra {
        h.insert(k, v);
    }
    Ok(r)
}
fn content_disposition(name: &str) -> HeaderValue {
    let clean: String = name.chars().filter(|&c| !c.is_control() && !matches!(c, '"' | '\\' | '/')).collect();
    let clean = if clean.is_empty() { "file".to_string() } else { clean };
    let val = if clean.is_ascii() {
        format!("attachment; filename=\"{clean}\"")
    } else {
        let ascii: String = clean.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
        format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{}", utf8_percent_encode(&clean, PCT))
    };
    HeaderValue::from_str(&val).unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

// --- Middleware gate ---

async fn gate(State(app): Shared, req: Request, next: Next) -> Response {
    let raw_h = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    let host = if let Some(rest) = raw_h.strip_prefix('[') {
        rest.split_once(']').map_or("", |(h, _)| h)
    } else {
        raw_h.rsplit_once(':').map_or(raw_h, |(h, _)| h)
    }
    .to_string();
    let (method, path) = (req.method().clone(), req.uri().path().to_string());
    let mut resp = gate_inner(&app, &host, &method, &path, req, next).await;
    if resp.status().is_client_error() || resp.status().is_server_error() {
        eprintln!("INFO seimei.server: {method} {path} {}", resp.status().as_u16());
    }
    let h = resp.headers_mut();
    h.entry(header::CONTENT_SECURITY_POLICY).or_insert(HeaderValue::from_static(CSP));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if app.auth.as_ref().is_some_and(|a| a.secure) {
        h.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    }
    resp
}

async fn gate_inner(app: &Arc<App>, host: &str, method: &Method, path: &str, mut req: Request, next: Next) -> Response {
    if !app.hosts.contains(host) {
        return text(StatusCode::MISDIRECTED_REQUEST, "unknown host");
    }
    let mcp = path.starts_with("/_mcp/");
    if mcp && !matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return text(StatusCode::FORBIDDEN, "localhost only");
    }
    let (m, hook, dev_pub) = (
        method.as_str(),
        method == Method::POST && path.starts_with("/hooks/"),
        DEVICE_PUBLIC.contains(&(method.as_str(), path)),
    );
    let public = mcp
        || hook
        || PUBLIC.contains(&(m, path))
        || dev_pub
        || (method == Method::GET && path.starts_with("/static/"));
    if let Some(a) = &app.auth
        && !public
        && !a.session(req.headers())
    {
        return text(StatusCode::UNAUTHORIZED, "Sign in required.");
    }
    let wants_gzip = accepts_gzip(req.headers());
    let inm = (method == Method::GET)
        .then(|| req.headers().get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).map(String::from))
        .flatten();
    if matches!(*method, Method::POST | Method::PUT) {
        let cap = match path {
            "/api/upload" => None,
            _ if hook => Some(HOOK_BODY),
            _ if public && !mcp => Some(PUBLIC_BODY),
            "/api/send" => Some(SEND_BODY),
            "/api/asr" => Some(asr::ASR_BODY),
            _ => Some(BODY),
        };
        if (hook || (public && !mcp))
            && let Some(c) = cap
            && req
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<usize>().ok())
                .is_some_and(|n| n > c)
        {
            return text(StatusCode::PAYLOAD_TOO_LARGE, "too large");
        }
        let app_call = mcp || hook || dev_pub || (app.auth.is_some() && Auth::bearer_str(req.headers()).is_some());
        let want_ct = match path {
            "/api/upload" => "application/octet-stream",
            "/api/asr" => "audio/wav",
            _ => "application/json",
        };
        let ct_ok = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case(want_ct));
        let origin_ok = app_call
            || req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()).is_some_and(|o| app.origins.contains(o));
        if !origin_ok || !ct_ok {
            return text(StatusCode::FORBIDDEN, "forbidden");
        }
        if let Some(c) = cap {
            let (parts, b) = req.into_parts();
            let Ok(bytes) = axum::body::to_bytes(b, c).await else {
                return text(StatusCode::PAYLOAD_TOO_LARGE, "too large");
            };
            req = Request::from_parts(parts, Body::from(bytes));
        }
    }
    let resp = next.run(req).await;
    let is_json = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.starts_with("application/json"));
    let (no_enc, exact) = (!resp.headers().contains_key(header::CONTENT_ENCODING), resp.body().size_hint().exact());
    let do_etag = *method == Method::GET
        && resp.status() == StatusCode::OK
        && no_enc
        && !resp.headers().contains_key(header::ETAG)
        && is_json
        && exact.is_some();
    if !(do_etag || (wants_gzip && no_enc && is_json && exact >= Some(1024))) {
        return resp;
    }
    let (mut parts, b) = resp.into_parts();
    let Ok(raw) = axum::body::to_bytes(b, usize::MAX).await else {
        return text(StatusCode::INTERNAL_SERVER_ERROR, "response error");
    };
    if do_etag {
        let etag = HeaderValue::from_str(&format!("W/\"{}\"", hex(&openssl::sha::sha256(&raw)[..16]))).unwrap();
        let cc =
            parts.headers.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("private, no-cache")).clone();
        if let Some(r304) = check_etag_304(inm.as_deref(), &etag, cc, true) {
            return r304;
        }
        parts.headers.insert(header::ETAG, etag);
    }
    if wants_gzip
        && raw.len() >= 1024
        && let Some(gz) = gzip_bytes(&raw, Compression::fast())
    {
        parts.headers.remove(header::CONTENT_LENGTH);
        parts.headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        parts.headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        return Response::from_parts(parts, Body::from(gz));
    }
    Response::from_parts(parts, Body::from(raw))
}

// --- Router ---

pub fn router(app: Arc<App>) -> Router {
    let mut r = Router::new()
        .route("/", get(|State(a): Shared, h: HeaderMap| async move {
            let p = if a.auth.as_ref().is_some_and(|x| !x.session(&h)) { "login.html" } else { "index.html" };
            let w = a.web.read().unwrap();
            Ok::<_, ApiError>(serve_asset(w.pages.get(p).ok_or_else(ApiError::not_found)?, "text/html; charset=utf-8", "no-store", None, accepts_gzip(&h)))
        }))
        .route("/static/{version}/{*path}", get(|State(a): Shared, UrlPath((_, p)): UrlPath<(String, String)>, h: HeaderMap| async move {
            let w = a.web.read().unwrap();
            Ok::<_, ApiError>(serve_asset(w.assets.get(&p).ok_or_else(ApiError::not_found)?, mime(&p), "public, max-age=31536000, immutable", None, accepts_gzip(&h)))
        }))
        .route("/sw.js", get(|State(a): Shared, h: HeaderMap| async move {
            let w = a.web.read().unwrap();
            let sw = w.assets.get("sw.js").ok_or_else(ApiError::not_found)?;
            if let Some(r304) = check_etag_304(h.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()), &w.etag, HeaderValue::from_static("no-cache"), false) { return Ok::<_, ApiError>(r304); }
            Ok(serve_asset(sw, "text/javascript", "no-cache", Some(w.etag.clone()), accepts_gzip(&h)))
        }))
        .route("/api/hello", get(|State(a): Shared| async move {
            let mut out = json!({"seimei": 1, "name": a.brand, "harnesses": a.pool.harnesses()});
            if let Some(t) = a.theme_api() { out["theme"] = t; }
            ok(out)
        }))
        .route("/api/harnesses/{id}/accounts", get(harness_accounts))
        .route("/api/auth/me", get(|State(a): Shared| async move {
            let mut out = json!({"auth": a.auth.is_some(), "passkeys": a.auth.as_ref().map_or(0, |x| x.passkeys().len()), "name": a.brand});
            if let Some(t) = a.theme_api() { out["theme"] = t; }
            ok(out)
        }))
        .route("/api/state", get(|State(a): Shared| async move {
            ok(json!({"state": a.dispatcher.state(), "harnesses": a.pool.harnesses(), "panels": a.panels(), "workers": a.pool.listing()["list"], "threads": a.pool.thread_listing()}))
        }))
        .route("/api/commands", get(commands::list))
        .route("/api/history", get(history))
        .route("/api/search", get(search))
        .route("/api/stream", get(stream))
        .route("/api/presence", post(|State(a): Shared, h: HeaderMap, JsonObj(b): JsonObj| async move {
            let v = chars(&as_text(&b["view"]), 80);
            let dev = presence_client(&a, &h);
            if !v.is_empty() { a.push.shows(dev.as_deref(), &v); }
            if let Some(focused) = b.get("focused").and_then(Value::as_bool) {
                a.push.set_focused(dev.as_deref(), focused);
            }
            ok_true()
        }))
        .route("/api/config", get(|State(a): Shared| async move {
            let _g = a.config_lock.lock().unwrap();
            seimei_core::config::load_view(&a.config_path).map(ok).map_err(|e| ApiError::json(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": e})))
        }).put(config_put))
        .route("/api/theme", get(|State(a): Shared| async move { ok(read_json(&a.theme).filter(Value::is_object).unwrap_or_else(|| json!({}))) }).post(theme_set))
        .route("/api/app", get(|State(a): Shared| async move {
            let (apk, meta) = (a.app_dir.join("seimei.apk"), read_json(&a.app_dir.join("app.json")).filter(Value::is_object));
            ok(match (meta, std::fs::metadata(&apk).ok()) {
                (Some(mut m), Some(md)) => { (m["available"], m["size"]) = (json!(true), json!(md.len())); m }
                _ => json!({"available": false}),
            })
        }))
        .route("/api/app/seimei.apk", get(|State(a): Shared| async move {
            serve_stream(&a.app_dir.join("seimei.apk"), "application/vnd.android.package-archive", "no-store", vec![(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"seimei.apk\""))]).await
        }))
        .route("/api/tasks", get(|State(a): Shared| async move { ok(a.board.lock().unwrap().snapshot()) }))
        .route("/api/tasks/archive", get(|State(a): Shared, Query(q): Query<HashMap<String, String>>| async move {
            ok(json!({"tasks": a.board.lock().unwrap().archived(q.q_str("q"), q.q_u64("limit").unwrap_or(500) as usize)}))
        }))
        .route("/api/tasks/{tid}/tick", post(task_tick))
        .route("/api/files/{name}", get(file_get))
        .route("/api/artifacts/{id}", get(artifact_get))
        .route("/api/local", get(local_file))
        .route("/api/upload", post(upload_post))
        .route("/api/uploads/{id}", get(upload_get))
        .route("/api/send", post(send))
        .route("/api/interrupt", post(|State(a): Shared| async move { a.dispatcher.interrupt(); ok_true() }))
        .route("/api/approvals/{aid}", post(approval_decide))
        .route("/api/approvals/{aid}/secret", post(approval_secret))
        .route("/api/secrets", get(|State(a): Shared| async move { ok(json!({"secrets": a.secrets.list()})) }))
        .route("/api/secrets/{name}/delete", post(secret_delete))
        .route("/api/usage", get(|State(a): Shared, Query(q): Query<HashMap<String, String>>| async move {
            if matches!(q.q_str("refresh"), "1" | "true") { a.usage.refresh_commands(true).await; }
            a.usage.nudge();
            let snap = a.usage.snapshot();
            seimei_core::util::trim_heap();
            ok(snap)
        }))
        .route("/api/usage/today", get(usage_today))
        .route("/api/cost", get(|State(a): Shared| async move {
            blocking_json(move || {
                a.usage.cost_all(
                    &a.cost,
                    &agy::default_root(),
                    &usage_cache::default_codex_root(),
                    &usage_cache::default_vibe_roots(),
                    &a.pool.own_sessions(),
                )
            })
            .await
        }))
        .route("/api/metrics", get(|State(a): Shared| async move {
            blocking_json(move || json!({"workers": a.pool.metrics(&a.cost, &a.worker_events, None)})).await
        }))
        .route("/api/audit", get(|State(a): Shared, Query(q): Query<HashMap<String, String>>| async move {
            let n = q.q_u64("limit").unwrap_or(200).clamp(1, 1000) as usize;
            blocking_json(move || json!({"calls": seimei_core::audit::tail(&a.audit, n)})).await
        }))
        .route("/api/workers", get(|State(a): Shared| async move { blocking_json(move || json!({"workers": a.pool.all_rows(200)})).await }))
        .route("/api/workers/{id}", get(worker_history))
        .route("/api/workers/{id}/metrics", get(|State(a): Shared, UrlPath(id): UrlPath<String>| async move {
            let _ = worker_of(&a, &id)?;
            Ok::<_, ApiError>(blocking_json(move || json!({"metrics": a.pool.metrics(&a.cost, &a.worker_events, Some(&id)).into_iter().next()})).await)
        }))
        .route("/api/workers/{id}/{action}", post(worker_post))
        .route("/api/panels", get(|State(a): Shared| async move { ok(json!({"panels": a.panels()})) }))
        .route("/api/panels/{panel}/{action}", post(panel_action))
        .route("/api/watches", get(|State(a): Shared| async move { ok(json!({"watches": a.watches.rows()})) }))
        .route("/api/watches/{id}/remove", post(|State(a): Shared, UrlPath(id): UrlPath<String>| async move { watch_remove(&a, &id) }))
        .route("/api/gallery", get(|State(a): Shared| async move { blocking_json(move || json!({"items": gallery_items(&a)})).await }))
        .route("/api/threads", get(threads_list).post(thread_start))
        .route("/api/threads/fork", post(thread_fork))
        .route("/api/threads/{id}", get(thread_history))
        .route("/api/threads/{id}/{action}", post(thread_post))
        .route("/api/workspaces", get(threads_list).post(thread_start))
        .route("/api/workspaces/fork", post(thread_fork))
        .route("/api/workspaces/{id}", get(thread_history))
        .route("/api/workspaces/{id}/{action}", post(thread_post))
        .route("/api/sessions/{pid}", get(session_get))
        .route("/api/sessions/{pid}/{action}", post(session_post))
        .route("/api/asr", get(asr::status).post(asr::transcribe))
        .route("/api/asr/ws", get(asr::ws))
        .route("/api/asr/edit", post(asr::edited))
        .route("/api/voice", get(|State(a): Shared| async move { ok(json!({"enabled": a.voice.is_some()})) }))
        .route("/api/voice/ws", get(voice::ws))
        .route("/_mcp/{plugin}", post(mcp_http))
        .route("/hooks/{plugin}/{target}", post(plugin_hook));
    if app.auth.is_some() {
        r = r
            .route("/api/auth/password", post(auth_password))
            .route("/api/auth/passkey/options", post(|State(a): Shared| async move {
                let x = auth(&a);
                if x.passkey_count() == 0 { return Err(ApiError::conflict("no passkeys yet")); }
                x.login_options().map(ok).map_err(|e| ApiError::json(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": e.0})))
            }))
            .route("/api/auth/passkey/login", post(|State(a): Shared, h: HeaderMap, bytes: Bytes| async move {
                let Ok(b) = body(&bytes) else { return Err(ApiError::json(StatusCode::UNAUTHORIZED, json!({"ok": false}))); };
                if auth(&a).login_verify(&b).is_err() { return Err(ApiError::json(StatusCode::UNAUTHORIZED, json!({"ok": false}))); }
                Ok(logged_in(&a, "passkey", &h))
            }))
            .route("/api/auth/passkey/register/options", post(|State(a): Shared, _: FreshBrowser| async move {
                auth(&a).register_options().map(ok).map_err(|e| ApiError::json(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": e.0})))
            }))
            .route("/api/auth/passkey/register", post(passkey_reg))
            .route("/api/auth/logout", post(|State(a): Shared, h: HeaderMap| async move {
                let x = auth(&a);
                x.end_session(&h);
                with_cookie(ok(json!({"ok": true})), x.del_cookie())
            }))
            .route("/api/devices/pair", post(|State(a): Shared, h: HeaderMap, _: FreshBrowser| async move {
                if Auth::bearer(&h).is_some() { return Err(ApiError::json(StatusCode::FORBIDDEN, json!({"error": "pair from the web page"}))); }
                let (code, expires) = auth(&a).pair_code();
                Ok(ok(json!({"code": code, "expires": expires})))
            }))
            .route("/api/devices/claim", post(devices_claim))
            .route("/api/devices/challenge", post(|State(a): Shared, JsonObj(b): JsonObj| async move {
                auth(&a).device_challenge(&as_text(&b["device"])).map(|n| ok(json!({"nonce": n}))).map_err(|_| ApiError::json(StatusCode::UNAUTHORIZED, json!({"error": "unknown device"})))
            }))
            .route("/api/devices/login", post(|State(a): Shared, h: HeaderMap, JsonObj(b): JsonObj| async move {
                auth(&a).device_login(&as_text(&b["device"]), &as_text(&b["nonce"]), &as_text(&b["signature"]), &agent(&h)).map(|t| ok(json!({"token": t}))).map_err(|_| ApiError::json(StatusCode::UNAUTHORIZED, json!({"error": "login failed"})))
            }))
            .route("/api/devices", get(|State(a): Shared, h: HeaderMap| async move {
                let (x, mine) = (auth(&a), auth(&a).device_of(&h));
                ok(json!({"devices": x.devices().into_iter().map(|mut d| { d["this"] = json!(mine.as_deref() == d["id"].as_str()); d }).collect::<Vec<_>>()}))
            }))
            .route("/api/devices/{id}/revoke", post(|State(a): Shared, h: HeaderMap, UrlPath(id): UrlPath<String>| async move {
                let x = auth(&a);
                if Auth::bearer(&h).is_some() && x.device_of(&h).as_deref() != Some(id.as_str()) {
                    return Err(ApiError::json(StatusCode::FORBIDDEN, json!({"error": "unpair other phones from the web page"})));
                }
                if !x.revoke(&id) { return Err(ApiError::not_found()); }
                a.push.stream.drop_device(&id);
                ok_true()
            }))
            .route("/api/devices/push", get(|State(a): Shared, PhoneDevice(dev): PhoneDevice| async move {
                let rec = auth(&a).device(&dev).and_then(|d| d.push);
                ok(json!({"vapid": a.push.webpush.public(), "way": rec.as_ref().map(Push::way), "sending": rec.as_ref().is_some_and(|r| a.push.can_send(r))}))
            }).post(devices_push_set))
            .route("/api/devices/push/test", post(|State(a): Shared, PhoneDevice(dev): PhoneDevice| async move {
                if auth(&a).device(&dev).and_then(|d| d.push).is_none() && !a.push.ntfy.ready() {
                    return Err(ApiError::status(StatusCode::CONFLICT, "this phone has no notifications registered"));
                }
                a.push.test(&dev);
                ok_true()
            }))
            .route("/api/push/web", get(|State(a): Shared, BrowserOnly(sid): BrowserOnly| async move {
                ok(json!({"vapid": a.push.webpush.public(), "on": auth(&a).push_devices().iter().any(|d| d["id"] == sid.as_str())}))
            }).post(push_web_set))
            .route("/api/push/ws", get(push_ws))
            .route("/api/adb/ready", post(adb::ready))
            .route("/api/adb/ws", get(adb::ws));
    }
    r.fallback(|| async { ApiError::not_found() })
        .layer(middleware::from_fn_with_state(app.clone(), gate))
        .with_state(app)
}

// --- History, search, SSE stream ---

async fn history(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let before = match q.get("before").filter(|s| !s.is_empty()) {
        Some(s) => Some(s.parse::<i64>().map_err(|_| ApiError::bad("Bad request."))?),
        None => None,
    };
    let limit = match q.get("limit").filter(|s| !s.is_empty()) {
        Some(s) => s.parse::<i64>().map_err(|_| ApiError::bad("Bad request."))?.clamp(0, 1000) as usize,
        None => 200,
    };
    Ok(blocking_json(move || {
        let evs: Vec<Value> = app.events.before(before, limit).iter().map(|e| app.sized(e).into_owned()).collect();
        let mut res = json!({
            "events": evs, "last": app.events.last_id(), "state": app.dispatcher.state(),
            "workers": app.pool.listing()["list"], "threads": app.pool.thread_listing(),
            "name": app.brand, "harnesses": app.pool.harnesses(),
        });
        if before.is_none() {
            res["commands"] = commands::list_json_at(Some(&app.dispatcher.config().cwd));
        }
        if let Some(t) = app.theme_api() {
            res["theme"] = t;
        }
        res
    })
    .await)
}

async fn search(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let before = match q.get("before").filter(|s| !s.is_empty()) {
        Some(s) => Some(s.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| ApiError::bad("Bad request."))?),
        None => None,
    };
    let query = q.q_str("q").to_string();
    Ok(blocking_json(move || {
        use seimei_core::search::{LogSource, search_logs};
        let (threads, workers) = (app.pool.threads(), app.pool.all());
        let mut sources = vec![LogSource { kind: "chat", id: String::new(), name: String::new(), log: &app.events }];
        sources.extend(threads.iter().map(|t| LogSource {
            kind: "thread",
            id: t.id.clone(),
            name: t.name(),
            log: &t.log,
        }));
        sources.extend(workers.iter().map(|w| LogSource {
            kind: "worker",
            id: w.id.clone(),
            name: w.name(),
            log: &w.log,
        }));
        let (hits, more) = search_logs(&sources, &query, before, 50);
        json!({"hits": hits, "more": more})
    })
    .await)
}

fn sse(ev: &Value) -> Bytes {
    let mut buf = Vec::with_capacity(256);
    if let Some(i) = ev.get("id") {
        buf.extend_from_slice(b"id: ");
        let _ = serde_json::to_writer(&mut buf, i);
        buf.push(b'\n');
    }
    buf.extend_from_slice(b"data: ");
    let _ = serde_json::to_writer(&mut buf, ev);
    buf.extend_from_slice(b"\n\n");
    Bytes::from(buf)
}
/// Stable presence key for a connected client: paired device or cookie session with auth, or a synthetic key without auth.
fn presence_client(app: &App, headers: &HeaderMap) -> Option<String> {
    match &app.auth {
        Some(a) => a.client_of(headers),
        None => Some(if seimei_core::push::is_pc_client(headers) { "anon:pc".into() } else { "anon:client".into() }),
    }
}
async fn send_sse(
    tx: &mpsc::Sender<Result<Bytes, Infallible>>,
    shut: &mut tokio::sync::watch::Receiver<bool>,
    b: Bytes,
) -> bool {
    tokio::select! { _ = wait_shutdown(shut) => false, r = tokio::time::timeout(STREAM_SEND_TIMEOUT, tx.send(Ok(b))) => matches!(r, Ok(Ok(()))) }
}

async fn stream(State(app): Shared, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let last = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .or_else(|| q.q_i64("after"))
        .unwrap_or(0);
    let ping = q.q_u64("ping").map(|s| Duration::from_secs(s.clamp(15, 75))).unwrap_or(DEFAULT_HEARTBEAT);
    let cap = q.q_u64("cap").map(|n| (n as usize).clamp(1, 1000)).unwrap_or(250);
    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(256);
    let (device, alive) = (presence_client(&app, &headers), tx.clone());
    let opened = app.push.opened(device.as_deref(), Box::new(move || !alive.is_closed()));
    tokio::spawn(async move {
        let (mut shut, mut sub, ev_log) = (app.shutdown_rx(), app.events.subscribe_client(), app.events.clone());
        let (missed, reset, head_last) =
            tokio::task::spawn_blocking(move || ev_log.after_bounded(last, cap)).await.unwrap_or((vec![], false, last));
        let mut cur = last;
        let ok_replay = async {
            if reset {
                if !send_sse(&tx, &mut shut, Bytes::from_static(b"id: 0\ndata: {\"type\":\"reset\"}\n\n")).await {
                    return false;
                }
                cur = 0;
            }
            for ev in missed {
                cur = ev["id"].as_i64().unwrap_or(cur);
                if !send_sse(&tx, &mut shut, sse(&app.sized(&ev))).await {
                    return false;
                }
            }
            if reset && cur == 0 {
                cur = head_last;
            }
            for snap in [
                app.dispatcher.state(),
                app.pool.listing(),
                app.pool.thread_listing(),
                app.usage.snapshot(),
                app.watcher.snapshot(),
                json!({"type": "panels", "panels": app.panels()}),
            ] {
                if !send_sse(&tx, &mut shut, sse(&snap)).await {
                    return false;
                }
            }
            true
        }
        .await;
        if ok_replay {
            let mut checked = tokio::time::Instant::now();
            loop {
                if checked.elapsed() > ping {
                    checked = tokio::time::Instant::now();
                    if app.auth.as_ref().is_some_and(|a| !a.session(&headers)) {
                        break;
                    }
                }
                tokio::select! {
                    _ = wait_shutdown(&mut shut) => break,
                    item = tokio::time::timeout(ping, sub.recv()) => match item {
                        Err(_) => if !send_sse(&tx, &mut shut, Bytes::from_static(b"data: {\"type\":\"ping\"}\n\n")).await { break; },
                        Ok(None) => break,
                        Ok(Some(ev)) => {
                            if ev["type"] == "s" && !app.push.viewing_sessions(device.as_deref()) { continue; }
                            if let Some(id) = ev["id"].as_i64() { if id <= cur { continue; } cur = id; }
                            if !send_sse(&tx, &mut shut, sse(&app.sized(&ev))).await { break; }
                        }
                    }
                }
            }
        }
        app.push.closed(device.as_deref(), opened);
    });
    let mut r = Response::new(Body::from_stream(ReceiverStream::new(rx)));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache, no-transform"));
    h.insert(HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
    r
}

// --- Auth, devices, push, config, theme, tasks ---

fn with_cookie(mut resp: Response, cookie: String) -> Response {
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    resp
}
fn agent(headers: &HeaderMap) -> String {
    headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("").into()
}
fn logged_in(app: &App, how: &str, headers: &HeaderMap) -> Response {
    let a = auth(app);
    with_cookie(ok(json!({"ok": true})), a.set_cookie(&a.new_session(how, &agent(headers), None)))
}
async fn auth_password(State(app): Shared, headers: HeaderMap, JsonObj(b): JsonObj) -> ApiResult {
    let (ok_pw, wait) = auth(&app).check_password(&as_text(&b["password"])).await;
    if !ok_pw {
        return Err(ApiError::json(StatusCode::UNAUTHORIZED, json!({"ok": false, "wait": wait})));
    }
    Ok(logged_in(&app, "password", &headers))
}
async fn passkey_reg(State(app): Shared, _: FreshBrowser, JsonObj(b): JsonObj) -> ApiResult {
    let name = as_text(&b["name"]);
    auth(&app)
        .register_verify(&b["credential"], &name)
        .map_err(|e| ApiError::json(StatusCode::BAD_REQUEST, json!({"ok": false, "error": chars(&e.0, 200)})))?;
    let shown = if name.trim().is_empty() { "Unnamed" } else { name.trim() };
    App::alarm(
        &app.events,
        &app.push,
        "Passkey added",
        &format!("{shown}. If it was not you, run `seimei lockdown` on the server."),
    );
    ok_true()
}
async fn devices_claim(State(app): Shared, JsonObj(b): JsonObj) -> ApiResult {
    let name = as_text(&b["name"]);
    match auth(&app).claim(&as_text(&b["code"]), &name, &as_text(&b["public_key"])) {
        Ok(id) => {
            App::alarm(
                &app.events,
                &app.push,
                "A phone was paired",
                &format!("{name}. If it was not you, run `seimei lockdown` on the server."),
            );
            Ok(ok(json!({"device": id})))
        }
        Err(e) => {
            tokio::time::sleep(Duration::from_secs(1)).await;
            Err(ApiError::json(StatusCode::UNAUTHORIZED, json!({"error": chars(&e.0, 200)})))
        }
    }
}
fn validate_push_sub(app: &App, ep: &Value, p256: &Value, ak: &Value, err: &'static str) -> Result<Value, ApiError> {
    let (ep_s, p256_s, ak_s) = (as_text(ep), as_text(p256), as_text(ak));
    let (ep, p256, ak) = (cut(&ep_s, 2048), cut(&p256_s, 200), cut(&ak_s, 100));
    if !app.push.webpush.valid_endpoint(ep) || p256.is_empty() || ak.is_empty() {
        return Err(ApiError::bad(err));
    }
    Ok(json!({"endpoint": ep, "p256dh": p256, "auth": ak}))
}
async fn devices_push_set(State(app): Shared, PhoneDevice(dev): PhoneDevice, JsonObj(b): JsonObj) -> ApiResult {
    let mut out = json!({"ok": true});
    let rec = if flag(&b["clear"]) || flag(&b["off"]) {
        None
    } else if let Some(apns) = b.get("apns") {
        let tok = apns.as_str().map(str::trim).unwrap_or("").to_ascii_lowercase();
        if !push_mod::Apns::valid_token(&tok) {
            return Err(ApiError::bad("invalid apns token"));
        }
        Some(json!({"apns": tok, "sandbox": flag(&b["sandbox"])}))
    } else if let Some(up) = b.get("up").filter(|v| v.is_object()) {
        Some(validate_push_sub(&app, &up["endpoint"], &up["p256dh"], &up["auth"], "not a push endpoint")?)
    } else if b["ws"] == true || b["ws"].as_i64().is_some_and(|n| n != 0) {
        let s = token_urlsafe(32);
        out["ws"] = json!(s);
        Some(json!({"ws": push_mod::secret_hash(&s)}))
    } else if b.get("token").is_some() {
        Some(json!(cut(&as_text(&b["token"]), 4096))).filter(|t| t != "")
    } else {
        return Err(ApiError::bad("expected apns, token, up, ws, or clear"));
    };
    if !rec.as_ref().is_some_and(|r| r.get("ws").is_some()) {
        app.push.stream.drop_device(&dev);
    }
    auth(&app).set_push(&dev, rec.clone());
    out["way"] = json!(rec.as_ref().map(Push::way));
    out["sending"] = json!(rec.as_ref().is_some_and(|r| app.push.can_send(r)));
    Ok(ok(out))
}
async fn push_web_set(State(app): Shared, BrowserOnly(sid): BrowserOnly, JsonObj(b): JsonObj) -> ApiResult {
    if flag(&b["off"]) {
        auth(&app).set_browser_push(&sid, None);
        return Ok(ok(json!({"on": false})));
    }
    let rec =
        validate_push_sub(&app, &b["endpoint"], &b["keys"]["p256dh"], &b["keys"]["auth"], "not a push subscription")?;
    auth(&app).set_browser_push(&sid, Some(rec));
    app.push.test(&sid);
    Ok(ok(json!({"on": true})))
}
async fn push_ws(
    State(app): Shared,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> ApiResult {
    let dev = app
        .push
        .stream_device(headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or(""))
        .ok_or_else(|| ApiError::status(StatusCode::UNAUTHORIZED, "not a push stream"))?;
    let ws = ws.map_err(|e| ApiError::Raw(Box::new(e.into_response())))?;
    Ok(ws.on_upgrade(move |mut sock| async move {
        let ((id, mut rx), mut shut, mut ping) = (app.push.stream.connect(&dev), app.shutdown_rx(), tokio::time::interval(DEFAULT_HEARTBEAT));
        ping.tick().await;
        loop {
            tokio::select! {
                _ = wait_shutdown(&mut shut) => { let _ = sock.send(Message::Close(None)).await; break; }
                _ = ping.tick() => if sock.send(Message::Ping(vec![].into())).await.is_err() { break; },
                msg = rx.recv() => match msg {
                    Some(t) => if sock.send(Message::Text(t.into())).await.is_err() { break; },
                    None => { let _ = sock.send(Message::Close(None)).await; break; }
                },
                inc = sock.recv() => match inc { Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break, Some(Ok(_)) => {} }
            }
        }
        app.push.stream.disconnect(&dev, id);
    }))
}
async fn config_put(State(app): Shared, headers: HeaderMap, JsonObj(b): JsonObj) -> ApiResult {
    if app.auth.as_ref().and_then(|a| a.device_of(&headers)).is_some() {
        return Err(ApiError::forbidden("server config can only be edited from a browser session"));
    }
    let _g = app.config_lock.lock().unwrap();
    let saved = seimei_core::config::apply_update(&app.config_path, &b).map_err(|errs| {
        ApiError::json(StatusCode::BAD_REQUEST, json!({"ok": false, "error": errs.join("; "), "errors": errs}))
    })?;
    if saved.changed.iter().any(|k| k == "theme" || k.starts_with("theme.")) {
        app.reload_theme(saved.theme);
    }
    let mut out = saved.view;
    (out["ok"], out["restart_required"], out["changed"]) =
        (json!(true), json!(saved.restart_required), json!(saved.changed));
    Ok(ok(out))
}

async fn harness_accounts(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let id = seimei_core::harness::canonical_id(&id).to_string();
    let reg = app.pool.registry();
    let Some(entry) = reg.get(&id) else {
        return Err(ApiError::not_found());
    };
    let Some(cmd) = entry.account_command.clone() else {
        return Ok(ok(json!({"accounts": []})));
    };
    let run = tokio::process::Command::new(&cmd).args(["list", "--json"]).kill_on_drop(true).output();
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(5), run).await else {
        return Ok(ok(json!({"accounts": []})));
    };
    if !out.status.success() {
        return Ok(ok(json!({"accounts": []})));
    }
    let parsed: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let rows = parsed.as_array().cloned().or_else(|| parsed["accounts"].as_array().cloned()).unwrap_or_default();
    let accounts: Vec<Value> = rows
        .into_iter()
        .filter_map(|row| {
            let (id, label) = match row {
                Value::String(s) => (s, String::new()),
                Value::Object(o) => {
                    let id = o.get("id").or_else(|| o.get("name")).and_then(Value::as_str).unwrap_or("").to_string();
                    let label =
                        o.get("label").or_else(|| o.get("name")).and_then(Value::as_str).unwrap_or("").to_string();
                    (id, label)
                }
                _ => return None,
            };
            let id = id.trim();
            if id.is_empty() {
                return None;
            }
            let label = if label.trim().is_empty() { id } else { label.trim() };
            Some(json!({"id": id, "label": label}))
        })
        .collect();
    Ok(ok(json!({"accounts": accounts})))
}
async fn theme_set(State(app): Shared, headers: HeaderMap, JsonObj(b): JsonObj) -> ApiResult {
    let seed = as_text(&b["seed"]).trim().to_ascii_lowercase();
    if seed.len() != 7 || !seed.starts_with('#') || !seed[1..].bytes().all(|x| x.is_ascii_hexdigit()) {
        return Err(ApiError::json(StatusCode::BAD_REQUEST, json!({"error": "seed is #rrggbb"})));
    }
    let from = match app.auth.as_ref().and_then(|a| a.current(&headers)) {
        Some(s) => {
            s.device.map_or_else(|| json!("browser"), |id| json!(auth(&app).device(&id).map(|d| d.name).unwrap_or(id)))
        }
        None => Value::Null,
    };
    let prev = read_json(&app.theme).filter(Value::is_object).unwrap_or_else(|| json!({}));
    if prev["seed"].as_str() == Some(seed.as_str()) {
        return Ok(ok(prev));
    }
    let rec = json!({"seed": seed, "from": from, "at": now()});
    write_json(&app.theme, &rec).map_err(|e| {
        ApiError::json(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": format!("Couldn't save the theme: {e}")}))
    })?;
    app.events.flash(json!({"type": "theme", "seed": rec["seed"], "from": rec["from"], "at": rec["at"]}));
    Ok(ok(rec))
}
async fn task_tick(State(app): Shared, UrlPath(tid): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let done = flag(&b["done"]);
    let t = match app.board.lock().unwrap().tick(&tid, done) {
        Ok(t) => t,
        Err(tasks::Error::NotFound(_)) => return Err(ApiError::status(StatusCode::NOT_FOUND, "no such task")),
        Err(e) => return Err(ApiError::json(StatusCode::FORBIDDEN, json!({"error": e.to_string()}))),
    };
    app.dispatcher.note(
        &format!("the user {} task {} ({}) as {}", if done { "marked" } else { "reopened" }, t.id, t.title, t.state),
        Some(&format!("tick:{}", t.id)),
    );
    Ok(ok(json!({"ok": true, "task": t})))
}

// --- Files, artifacts, local viewer, uploads ---

async fn file_get(
    State(app): Shared,
    UrlPath(name): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let thumb = q.q_str("w") == "thumb";
    let path = if thumb {
        let (f, n) = (app.files.clone(), name.clone());
        tokio::task::spawn_blocking(move || f.thumb(&n)).await.ok().flatten().ok_or_else(ApiError::not_found)?
    } else {
        app.files.path(&name).ok_or_else(ApiError::not_found)?
    };
    let mut extra = vec![];
    if !thumb && !q.q_str("download").is_empty() {
        let ext = Path::new(&name).extension().and_then(|e| e.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
        extra.push((
            header::CONTENT_DISPOSITION,
            content_disposition(&format!("{}-{}{ext}", workers::slug(&app.brand), chars(&name, 8))),
        ));
    }
    serve_stream(
        &path,
        mime(path.file_name().and_then(|n| n.to_str()).unwrap_or(&name)),
        "private, max-age=31536000, immutable",
        extra,
    )
    .await
}

async fn artifact_get(
    State(app): Shared,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let (path, kind) = app.artifacts.load(&id).ok_or_else(ApiError::not_found)?;
    let mut extra = vec![
        (header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(SANDBOX_CSP)),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
    ];
    if !q.q_str("download").is_empty() {
        let base = q.q_str("name").trim();
        let mut fname = if base.is_empty() { format!("artifact-{}", chars(&id, 8)) } else { base.to_string() };
        let ext = format!(".{kind}");
        if !fname.to_ascii_lowercase().ends_with(&ext) {
            fname.push_str(&ext);
        }
        extra.push((header::CONTENT_DISPOSITION, content_disposition(&fname)));
    }
    serve_stream(&path, Artifacts::media_type(kind), "private, no-store", extra).await
}

async fn local_file(State(app): Shared, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let raw = q.q_str("path").trim();
    if raw.is_empty() {
        return Err(ApiError::bad("missing path"));
    }
    let expanded = PathBuf::from(seimei_core::paths::expand(raw));
    if !expanded.is_absolute() {
        return Err(ApiError::bad("path must be absolute"));
    }
    let mut denied = app.pool.denied();
    denied.extend([
        app.config_path.display().to_string(),
        app.config_path.with_extension("toml.bak").display().to_string(),
    ]);
    if permissions::path_denied(&expanded, &denied) {
        return Err(ApiError::forbidden("path is denied"));
    }
    let meta = tokio::fs::metadata(&expanded).await.map_err(|_| ApiError::not_found())?;
    if !meta.is_file() {
        return Err(ApiError::bad("not a regular file"));
    }
    let canon = tokio::fs::canonicalize(&expanded).await.map_err(|_| ApiError::not_found())?;
    if permissions::path_denied(&canon, &denied) {
        return Err(ApiError::forbidden("path is denied"));
    }
    let name = canon.file_name().map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    let (size, m) = (meta.len(), mime(&name));
    let img_mime = (m.starts_with("image/") && m != "image/svg+xml").then_some(m);
    let (want_raw, want_dl) = (!q.q_str("raw").is_empty(), !q.q_str("download").is_empty());
    let want_thumb = want_raw && !want_dl && img_mime.is_some() && q.q_str("w") == "thumb";
    if want_raw || want_dl {
        if size > LOCAL_RAW_CAP {
            return Err(ApiError::status(StatusCode::PAYLOAD_TOO_LARGE, "file is larger than 50 MB"));
        }
        let mtime =
            meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
        let etag =
            HeaderValue::from_str(&format!("W/\"{mtime:x}-{size:x}-{}\"", if want_thumb { "t" } else { "r" })).ok();
        if !want_dl
            && let Some(et) = &etag
            && let Some(r304) = check_etag_304(
                headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()),
                et,
                HeaderValue::from_static("private, no-cache"),
                false,
            )
        {
            return Ok(r304);
        }
        let (serve_path, ctype) = if want_thumb {
            let (files, src) = (app.files.clone(), canon.clone());
            match tokio::task::spawn_blocking(move || files.local_thumb(&src, size, mtime)).await.ok().flatten() {
                Some(p) => (p, "image/webp"),
                None => (canon, img_mime.unwrap_or("application/octet-stream")),
            }
        } else {
            (canon, if want_dl { "application/octet-stream" } else { img_mime.unwrap_or("application/octet-stream") })
        };
        let mut extra = vec![];
        if let Some(et) = etag {
            extra.push((header::ETAG, et));
        }
        if want_dl || img_mime.is_none() {
            extra.push((header::CONTENT_DISPOSITION, content_disposition(&name)));
        }
        return serve_stream(&serve_path, ctype, "private, no-cache", extra).await;
    }
    let path_str = canon.display().to_string();
    if img_mime.is_some() {
        return Ok(ok(json!({"kind": "image", "name": name, "path": path_str, "size": size})));
    }
    Ok(blocking_json(move || {
        let fallback = || json!({"kind": "file", "name": name, "path": path_str, "size": size});
        let Ok(f) = std::fs::File::open(&canon) else { return fallback() };
        let mut buf = Vec::new();
        if f.take((LOCAL_TEXT_CAP + 1) as u64).read_to_end(&mut buf).is_err() { return fallback(); }
        let truncated = buf.len() > LOCAL_TEXT_CAP;
        if truncated { buf.truncate(LOCAL_TEXT_CAP); }
        if buf[..buf.len().min(8192)].contains(&0) { return fallback(); }
        let text = match std::str::from_utf8(&buf) {
            Ok(s) => s,
            Err(e) if truncated && e.error_len().is_none() => std::str::from_utf8(&buf[..e.valid_up_to()]).unwrap_or(""),
            Err(_) => return fallback(),
        };
        json!({"kind": "text", "name": name, "path": path_str, "size": size, "lines": text.lines().collect::<Vec<_>>(), "truncated": truncated})
    }).await)
}

async fn upload_post(State(app): Shared, Query(q): Query<HashMap<String, String>>, req: Request) -> ApiResult {
    let name = q.get("name").map(String::as_str).filter(|s| !s.is_empty()).unwrap_or("file");
    let mut rec = app.uploads.receive(name).map_err(|_| ApiError::internal("could not store the file"))?;
    let mut stream = req.into_body().into_data_stream();
    while let Some(chunk) = stream.next().await {
        let data = chunk.map_err(|_| ApiError::bad("Bad request."))?;
        if tokio::task::block_in_place(|| rec.write(&data)).is_err() {
            return Err(ApiError::json(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({"error": format!("files are limited to {} MB", MAX_UPLOAD_BYTES >> 20)}),
            ));
        }
    }
    let id = tokio::task::block_in_place(|| rec.finish());
    let (u, id_c) = (app.uploads.clone(), id.clone());
    let _ = tokio::task::spawn_blocking(move || u.prepare_media(&id_c)).await;
    let info = app.uploads.info(&id).ok_or_else(|| ApiError::internal("could not store the file"))?;
    Ok(ok(json!({"id": info["id"], "name": info["name"], "size": info["size"], "kind": info["kind"]})))
}

async fn upload_get(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let path = app.uploads.path(&id).ok_or_else(ApiError::not_found)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let cd = HeaderValue::from_str(&format!(
        "attachment; filename*=UTF-8''{}",
        utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC)
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("attachment"));
    serve_stream(&path, "application/octet-stream", "private, no-store", vec![(header::CONTENT_DISPOSITION, cd)]).await
}

// --- Chat send, approvals, secrets ---

fn sec_fetch_ok(headers: &HeaderMap) -> Result<(), ApiError> {
    if headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()).is_some_and(|s| !matches!(s, "same-origin" | "none"))
    {
        return Err(ApiError::forbidden("forbidden"));
    }
    Ok(())
}
fn requester(app: &App, headers: &HeaderMap) -> Option<String> {
    let s = app.auth.as_ref()?.current(headers)?;
    if let Some(id) = s.device {
        return Some(format!("the phone {}", auth(app).device(&id).map(|d| d.name).unwrap_or(id)));
    }
    let pick = |list: &[(&str, &'static str)]| list.iter().find(|(m, _)| s.agent.contains(m)).map(|(_, n)| *n);
    let name = pick(&[
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    let os = pick(&[
        ("Android", "Android"),
        ("iPhone", "iOS"),
        ("iPad", "iPadOS"),
        ("Windows", "Windows"),
        ("Mac OS", "macOS"),
        ("CrOS", "ChromeOS"),
        ("Linux", "Linux"),
    ]);
    Some(match (name, os) {
        (Some(n), Some(o)) => format!("{n} on {o}"),
        (Some(n), None) => n.into(),
        (None, Some(o)) => format!("a browser on {o}"),
        (None, None) => "a browser".into(),
    })
}

async fn send(State(app): Shared, headers: HeaderMap, JsonObj(b): JsonObj) -> ApiResult {
    let (said_txt, raw_imgs) =
        (as_text(&b["text"]).trim().to_string(), b["images"].as_array().cloned().unwrap_or_default());
    let (mut infos, _) = resolve_uploads(&app, &b["files"])?;
    if (said_txt.is_empty() && raw_imgs.is_empty() && infos.is_empty()) || raw_imgs.len() > 6 {
        return Err(ApiError::bad("text, up to 6 images or up to 10 files"));
    }
    let mut decoded = Vec::with_capacity(raw_imgs.len());
    for img in &raw_imgs {
        let data = b64_decode(&as_text(&img["data"])).ok_or_else(|| ApiError::bad("an image is not base64"))?;
        if data.len() > MAX_MODEL_BYTES {
            return Err(ApiError::bad("an image is larger than 5 MB"));
        }
        Files::check(&data).map_err(ApiError::bad)?;
        decoded.push(data);
    }
    let (mut saved, mut names) = (vec![], vec![]);
    for data in decoded {
        let (name, media) = app.files.save(&data).map_err(ApiError::bad)?;
        let vid = if seimei_core::files::is_animated_gif(&data) {
            let (f, n) = (app.files.clone(), name.clone());
            tokio::task::spawn_blocking(move || f.video(&n)).await.ok().and_then(Result::ok)
        } else {
            None
        };
        if let Some(vp) = vid {
            infos.push(json!({"id": "", "name": format!("{name}.mp4"), "size": 0, "kind": "video", "path": vp.display().to_string(), "hidden": true}));
        } else {
            saved.push((media.to_string(), seimei_core::util::b64(&data)));
        }
        names.push(name);
    }
    let cid_s = as_text(&b["cid"]);
    let cid = cut(&cid_s, 40);
    let cid_opt = (!cid.is_empty()).then_some(cid);
    if names.is_empty()
        && infos.is_empty()
        && let Some((cmd, arg)) = commands::parse(&said_txt)
    {
        return commands::execute(&app, &said_txt, cid_opt, cmd, arg).await;
    }
    let reply = match b["reply"].as_i64().or_else(|| as_text(&b["reply"]).parse().ok()) {
        Some(id) => lookup_event(&app, id).await.filter(|ev| !dispatcher::quoted(ev).0.is_empty()),
        None => None,
    };
    app.approvals.chat();
    let from_pc = seimei_core::push::is_pc_client(&headers);
    let skill_prompt =
        commands::parse_skill(&said_txt, Some(&app.dispatcher.config().cwd)).map(|inv| commands::skill_prompt(&inv));
    let id = match &skill_prompt {
        Some(prompt) => app.dispatcher.send_with_prompt_from(
            &said_txt,
            prompt,
            &names,
            saved,
            &infos,
            cid_opt,
            reply.as_deref(),
            from_pc,
        ),
        None => app.dispatcher.send_from(&said_txt, &names, saved, &infos, cid_opt, reply.as_deref(), from_pc),
    };
    let mut out = json!({"ok": true, "mode": "dispatcher", "id": id});
    if let Some(ev) = lookup_event(&app, id).await {
        out["event"] = app.sized(&ev).into_owned();
    }
    Ok(ok(out))
}

async fn approval_decide(State(app): Shared, UrlPath(aid): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let dec = as_text(&b["decision"]);
    if !matches!(dec.as_str(), "approve" | "deny") {
        return Err(ApiError::bad("Bad request."));
    }
    let approved = dec == "approve";
    if approved && app.secrets.is_open(&aid) {
        return Err(ApiError::bad("a secret card takes its value"));
    }
    let opt = match &b["option"] {
        Value::Bool(false) | Value::Null => None,
        v => Some(cut(&as_text(v), 40).to_string()).filter(|s| !s.is_empty()),
    };
    let note = Some(cut(as_text(&b["note"]).trim(), 2000).to_string()).filter(|s| !s.is_empty());
    if !app.approvals.decide(&aid, approved, opt, note) {
        return Err(ApiError::status(StatusCode::CONFLICT, "already answered or expired"));
    }
    ok_true()
}

async fn approval_secret(
    State(app): Shared,
    headers: HeaderMap,
    UrlPath(aid): UrlPath<String>,
    JsonObj(b): JsonObj,
) -> ApiResult {
    sec_fetch_ok(&headers)?;
    let val = b["value"].as_str().ok_or_else(|| ApiError::bad("Bad request."))?;
    match app.secrets.give(&aid, val, &requester(&app, &headers).unwrap_or_default()) {
        Ok(()) => ok_true(),
        Err(Refused::Bad(w)) => Err(ApiError::json(StatusCode::BAD_REQUEST, json!({"error": w}))),
        Err(Refused::Gone) => Err(ApiError::status(StatusCode::CONFLICT, "already answered or expired")),
        Err(Refused::Failed(w)) => Err(ApiError::json(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": w}))),
    }
}

async fn secret_delete(State(app): Shared, headers: HeaderMap, UrlPath(name): UrlPath<String>) -> ApiResult {
    sec_fetch_ok(&headers)?;
    match app.secrets.delete(&name, &requester(&app, &headers).unwrap_or_default()) {
        Ok(true) => ok_true(),
        Ok(false) => Err(ApiError::not_found()),
        Err(e) => Err(ApiError::json(StatusCode::BAD_REQUEST, json!({"error": e}))),
    }
}

// --- Usage, workers, threads, panels, gallery ---

async fn usage_today(State(app): Shared) -> Response {
    blocking_json(move || {
        let (own, d_sid, (d_model, d_effort), d_busy) = (
            app.pool.own_sessions(),
            app.dispatcher.session_id(),
            app.dispatcher.current_model(),
            app.dispatcher.busy(),
        );
        app.usage.today_enriched_with(
            &app.cost,
            &agy::default_root(),
            &usage_cache::default_codex_root(),
            &usage_cache::default_vibe_roots(),
            &own,
            |wanted| {
                let mut m = app.pool.session_meta_for(&app.worker_events, Some(wanted));
                if let Some(sid) = &d_sid
                    && wanted.contains(sid)
                    && !m.contains_key(sid)
                {
                    m.insert(
                        sid.clone(),
                        seimei_core::usage::SessionMeta {
                            worker_id: None,
                            thread_id: None,
                            state: if d_busy { "running" } else { "idle" }.into(),
                            model: d_model.clone(),
                            effort: d_effort.clone().unwrap_or_default(),
                            context: String::new(),
                            cwd: String::new(),
                            wall_sec: 0.0,
                            busy_sec: 0.0,
                            reopened: false,
                            followups: 0,
                            followups_seimei: 0,
                            followups_user: 0,
                            asks: 0,
                        },
                    );
                }
                m
            },
        )
    })
    .await
}

fn worker_of(app: &App, id: &str) -> Result<Arc<Worker>, ApiError> {
    app.pool.get(id).ok_or_else(ApiError::not_found)
}
fn thread_of(app: &App, id: &str) -> Result<Arc<Worker>, ApiError> {
    app.pool.thread(id).filter(|w| w.id == id).ok_or_else(ApiError::not_found)
}

async fn worker_history(
    State(app): Shared,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let (events, reset) = log_page(w.clone(), q.q_digits("after")).await;
    let rec = w.rec();
    let mut info = app.pool.info(&rec);
    info["task"] = json!(rec.task);
    Ok(ok(json!({"worker": info, "events": events.iter().map(|e| &**e).collect::<Vec<_>>(), "reset": reset})))
}

async fn worker_post(State(app): Shared, UrlPath((id, act)): UrlPath<(String, String)>, bytes: Bytes) -> ApiResult {
    let w = worker_of(&app, &id)?;
    match act.as_str() {
        "send" => {
            let b = body(&bytes)?;
            let (said_txt, shown, files) = said(&app, &b).await?;
            if said_txt.is_empty() {
                return Err(ApiError::bad("Bad request."));
            }
            let (asked, mut extra, cid) = (w.state() == "asking", Map::new(), as_text(&b["cid"]));
            if !cid.is_empty() {
                extra.insert("cid".into(), json!(cid));
            }
            w.send_with(&said_txt, Some(&shown), files, extra).await.map_err(ApiError::conflict)?;
            let _ = app.events.add(json!({"type": "worker", "event": "replied", "worker": w.id, "name": w.name(), "asked": asked, "text": chars(&shown, 4000)}));
            app.dispatcher.note(
                &format!(
                    "the user {} shikigami {} ({}): {}",
                    if asked { "answered" } else { "messaged" },
                    w.name(),
                    w.id,
                    chars(&shown, 400)
                ),
                None,
            );
            ok_true()
        }
        "settle" => {
            let _ = app
                .events
                .add(json!({"type": "worker", "event": "settled", "worker": w.id, "name": w.name(), "by": "user"}));
            ok_true()
        }
        "stop" => {
            w.stop().await;
            if let Some(cid) = app.pool.cohort_holds_worker(&w.id) {
                app.pool.flush_cohort(&cid, "stop");
            }
            ok_true()
        }
        "tune" => {
            let b = body(&bytes)?;
            if let Some(m) = b["mode"].as_str().filter(|s| !s.is_empty())
                && w.mode() != m
            {
                w.set_mode(m).await.map_err(ApiError::bad)?;
            }
            let (eff, model, quiet) = (
                b["effort"].as_str().filter(|s| !s.is_empty()),
                b["model"].as_str().filter(|s| !s.is_empty()),
                b.get("quiet").and_then(Value::as_bool),
            );
            if eff.is_some() || model.is_some() || quiet.is_some() {
                w.tune(eff, model, quiet, "the user").await.map_err(ApiError::bad)?;
            }
            Ok(ok(app.pool.info(&w.rec())))
        }
        "archive" => {
            let b = body(&bytes)?;
            app.pool.set_archived(&w, flag(&b["archived"])).map_err(|e| ApiError::internal(e.to_string()))?;
            Ok(ok(json!({"archived": app.pool.archive.worker(&w.rec())})))
        }
        "laptop" => {
            let win = w.hand_over().await.map_err(ApiError::conflict)?;
            let _ = app
                .events
                .add(json!({"type": "system", "text": format!("Opened shikigami {} on the server.", w.name())}));
            app.dispatcher.note(&format!("the user opened shikigami {} ({}) on the server", w.name(), w.id), None);
            Ok(ok(json!({"ok": true, "window": win.as_ref().map(|x| &x["id"])})))
        }
        "release" => {
            if w.state() == "released" {
                return Err(ApiError::conflict("it is your session already"));
            }
            let res = app.adopter.release(&w, false).await.map_err(ApiError::conflict)?;
            if w.state() != "released" {
                return Err(ApiError::conflict(res));
            }
            app.dispatcher.note(&format!("the user took over shikigami {} ({})", w.name(), w.id), None);
            ok_true()
        }
        _ => Err(ApiError::not_found()),
    }
}

async fn threads_list(State(a): Shared) -> Response {
    let rows: Vec<Value> = a.pool.threads().iter().take(500).map(|w| a.pool.thread_row(w)).collect();
    ok(json!({"threads": rows, "workspaces": rows, "cwd": a.pool.last_cwd()}))
}

async fn thread_fork(State(app): Shared, JsonObj(b): JsonObj) -> ApiResult {
    let title = b["title"].as_str().or_else(|| b["name"].as_str());
    let text = b["text"].as_str();
    let limit = b["limit"].as_u64().map(|n| n as usize);
    let w = app.pool.fork_workspace(title, text, &app.events, limit, false).await.map_err(ApiError::conflict)?;
    let row = app.pool.thread_row(&w);
    let forked_count = w.with_rec(|r| r.thread.as_ref().and_then(|t| t.forked_count).unwrap_or(0));
    Ok(ok(json!({"ok": true, "thread": row, "workspace": row, "forked_count": forked_count})))
}

async fn thread_start(State(app): Shared, headers: HeaderMap, JsonObj(b): JsonObj) -> ApiResult {
    if flag(&b["fork"]) {
        return thread_fork(State(app), JsonObj(b)).await;
    }
    let (said_txt, shown, files) = said(&app, &b).await?;
    let name = b["title"].as_str().or_else(|| b["name"].as_str()).map(String::from);
    let cwd = b["cwd"].as_str().map(String::from);
    if said_txt.is_empty() && name.is_none() && cwd.is_none() {
        return Err(ApiError::bad("Add a message to start a project."));
    }
    let quote = match b["quote"].as_i64().or_else(|| as_text(&b["quote"]).parse().ok()) {
        None => None,
        Some(id) => {
            let ev = lookup_event(&app, id).await.ok_or_else(|| ApiError::bad("no such message"))?;
            let q = if ev["type"] == "assistant" { as_text(&ev["text"]) } else { dispatcher::quoted(&ev).0 };
            if q.is_empty() {
                return Err(ApiError::bad(format!("not a message of {}'s", app.brand)));
            }
            Some(Quote { id, text: q })
        }
    };
    let from_pc = seimei_core::push::is_pc_client(&headers);
    let w = app
        .pool
        .start_thread(NewThread {
            name,
            text: said_txt,
            shown: Some(shown),
            files,
            quote,
            by_seimei: false,
            from_pc,
            cwd,
            ..NewThread::default()
        })
        .await
        .map_err(ApiError::conflict)?;
    let row = app.pool.thread_row(&w);
    Ok(ok(json!({"thread": row, "workspace": row})))
}

async fn thread_history(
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
    Ok(ok(
        json!({"thread": row, "workspace": row, "events": events.iter().map(|e| &**e).collect::<Vec<_>>(), "reset": reset}),
    ))
}

async fn thread_post(
    State(app): Shared,
    headers: HeaderMap,
    UrlPath((id, act)): UrlPath<(String, String)>,
    bytes: Bytes,
) -> ApiResult {
    let w = thread_of(&app, &id)?;
    match act.as_str() {
        "send" => {
            let b = body(&bytes)?;
            let (said_txt, shown, files) = said(&app, &b).await?;
            if said_txt.is_empty() {
                return Err(ApiError::bad("400: Bad Request"));
            }
            let from_pc = seimei_core::push::is_pc_client(&headers);
            let cwd = PathBuf::from(w.with_rec(|r| r.cwd.clone()));
            let no_media = files.is_empty() && b["images"].as_array().is_none_or(|a| a.is_empty());
            if no_media && let Some(("help", _)) = commands::parse(&said_txt) {
                let cid_s = as_text(&b["cid"]);
                let cid = cut(&cid_s, 40);
                let cid_opt = (!cid.is_empty()).then_some(cid);
                if let Some(cid) = cid_opt
                    && let Some(ev) =
                        w.log.after(0).into_iter().rev().find(|e| e["type"] == "user" && e["cid"].as_str() == Some(cid))
                {
                    let id = ev["id"].as_i64().unwrap_or(0);
                    let reply = w.log.after(id).into_iter().find(|e| {
                        e["type"] == "assistant" && e["re"].as_i64() == Some(id) && e.get("command").is_some()
                    });
                    let mut out = json!({"ok": true, "mode": "command", "command": "help", "id": id, "duplicate": true,
                            "event": app.sized(&ev)});
                    if let Some(rep) = reply {
                        out["reply"] = app.sized(&rep).into_owned();
                    }
                    return Ok(ok(out));
                }
                let mut uev = json!({"type": "user", "text": said_txt});
                if let Some(cid) = cid_opt {
                    uev["cid"] = json!(cid);
                }
                let user_ev = w.log.add(uev).map_err(|e| {
                    eprintln!("seimei: thread log: {e}");
                    ApiError::internal("could not record command")
                })?;
                let uid = user_ev["id"].as_i64().unwrap_or(0);
                let reply_ev = w
                    .log
                    .add(json!({"type": "assistant", "text": commands::thread_help_text(Some(&cwd)), "re": uid, "command": "help"}))
                    .map_err(|e| {
                        eprintln!("seimei: thread log: {e}");
                        ApiError::internal("could not record command reply")
                    })?;
                app.pool.thread_seen(&w, w.log.last_id());
                return Ok(ok(json!({"ok": true, "mode": "command", "command": "help", "id": uid,
                    "event": app.sized(&user_ev), "reply": app.sized(&reply_ev)})));
            }
            let (mut extra, cid) = (Map::new(), as_text(&b["cid"]));
            if !cid.is_empty() {
                extra.insert("cid".into(), json!(cid));
            }
            let skill_prompt = commands::parse_skill(&said_txt, Some(&cwd)).map(|inv| commands::skill_prompt(&inv));
            let before = w.log.last_id();
            if let Some(prompt) = &skill_prompt {
                app.pool
                    .thread_say_with_prompt_from(
                        &w,
                        &said_txt,
                        Some(prompt),
                        Some(&shown),
                        files,
                        false,
                        extra,
                        from_pc,
                    )
                    .await
                    .map_err(ApiError::conflict)?;
            } else {
                app.pool
                    .thread_say_from(&w, &said_txt, Some(&shown), files, false, extra, from_pc)
                    .await
                    .map_err(ApiError::conflict)?;
            }
            let mut out = json!({"ok": true, "mode": "dispatcher"});
            if let Some(ev) = w.log.after(before).into_iter().find(|e| e["type"] == "user") {
                out["id"] = json!(ev["id"].as_i64().unwrap_or(0));
                out["event"] = app.sized(&ev).into_owned();
            }
            Ok(ok(out))
        }
        "stop" => {
            w.stop().await;
            if let Some(cid) = app.pool.cohort_holds_worker(&w.id) {
                app.pool.flush_cohort(&cid, "stop");
            }
            ok_true()
        }
        "summary" => Ok(ok(json!({"text": app.pool.thread_summary(&w).await.map_err(ApiError::conflict)?}))),
        "post" => {
            let b = body(&bytes)?;
            let said_txt = as_text(&b["text"]).trim().to_string();
            if said_txt.is_empty() {
                return Err(ApiError::bad("400: Bad Request"));
            }
            let reply = match w.rec().thread.and_then(|t| t.quote) {
                Some(q) => lookup_event(&app, q.id).await,
                None => None,
            };
            app.approvals.chat();
            let from_pc = seimei_core::push::is_pc_client(&headers);
            app.dispatcher.send_from_thread_from(&said_txt, (&w.id, &w.name()), reply.as_deref(), from_pc);
            app.pool.thread_sent(&w);
            ok_true()
        }
        "seen" => {
            app.pool.thread_seen(&w, body(&bytes)?["last"].as_i64().unwrap_or(0));
            ok_true()
        }
        "tune" => {
            w.tune(None, Some(&as_text(&body(&bytes)?["model"])), None, "the user").await.map_err(ApiError::bad)?;
            Ok(ok(app.pool.thread_row(&w)))
        }
        "rename" => {
            let b = body(&bytes)?;
            app.pool.rename_thread(&w, &as_text(&b["name"])).map_err(ApiError::bad)?;
            Ok(ok(app.pool.thread_row(&w)))
        }
        "archive" => {
            let b = body(&bytes)?;
            let on = flag(&b["archived"]);
            let post_summary = b.get("summary").and_then(Value::as_bool).unwrap_or(true);
            let custom = b["summary_text"].as_str();
            let posted = app
                .pool
                .archive_workspace(&w, on, post_summary, custom)
                .map_err(|e| ApiError::internal(e.to_string()))?;
            let mut out = json!({"archived": app.pool.archive.thread(&w.rec())});
            if let Some(s) = posted {
                out["archive_summary"] = json!(s);
            }
            Ok(ok(out))
        }
        "shikigami" | "summon" => {
            let (b, rec, contexts) = (body(&bytes)?, w.rec(), seimei_core::plan::get().contexts());
            let pick = |k: &str, from: &[&str], or: &str| {
                let v = as_text(&b[k]);
                if from.contains(&v.as_str()) { v } else { or.into() }
            };
            let resolve_one = |item: &Value| -> Summon {
                let name =
                    Some(as_text(&item["name"])).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| rec.name.clone());
                let harness = item["harness"]
                    .as_str()
                    .or_else(|| b["harness"].as_str())
                    .map(String::from)
                    .or_else(|| rec.harness.clone());
                let model = match harness
                    .clone()
                    .or_else(|| app.pool.default_harness().map(String::from))
                    .as_deref()
                    .and_then(|h| app.pool.agent(h))
                {
                    Some(a) => {
                        let v = as_text(&item["model"]);
                        let v = if v.is_empty() { as_text(&b["model"]) } else { v };
                        if a.models.iter().any(|m| m == &v) { v } else { String::new() }
                    }
                    None => {
                        let v = as_text(&item["model"]);
                        if MODELS.contains(&v.as_str()) { v } else { pick("model", &MODELS, &rec.model) }
                    }
                };
                let eff = item["effort"]
                    .as_str()
                    .filter(|v| EFFORTS.contains(v))
                    .map(String::from)
                    .unwrap_or_else(|| pick("effort", &EFFORTS, "high"));
                let cwd =
                    item["cwd"].as_str().filter(|s| !s.trim().is_empty()).map(String::from).unwrap_or_else(|| {
                        let top = as_text(&b["cwd"]);
                        if top.trim().is_empty() { rec.cwd.clone() } else { top }
                    });
                Summon {
                    name,
                    task: as_text(&item["task"]),
                    cwd,
                    model,
                    effort: Some(eff),
                    context: if contexts.contains(&"256k") { "256k" } else { contexts[0] }.into(),
                    harness,
                    account: item["account"].as_str().or_else(|| b["account"].as_str()).map(String::from),
                    parent_id: item["parent_id"].as_str().or_else(|| b["parent_id"].as_str()).map(String::from),
                    thread_id: item["thread_id"]
                        .as_str()
                        .or_else(|| b["thread_id"].as_str())
                        .map(String::from)
                        .or_else(|| Some(w.id.clone())),
                    project: item["project"].as_str().or_else(|| b["project"].as_str()).map(String::from),
                    workspace_id: Some(w.id.clone()),
                    cohort: item["cohort"].as_str().or_else(|| b["cohort"].as_str()).map(String::from),
                    arrival: item["arrival"].as_str().or_else(|| b["arrival"].as_str()).map(String::from),
                    quiet: flag(&item["quiet"]) || flag(&b["quiet"]),
                    ephemeral: flag(&item["ephemeral"]) || flag(&b["ephemeral"]),
                    ..Summon::default()
                }
            };
            if let Some(arr) = b.get("batch").and_then(Value::as_array) {
                let arrival = seimei_core::workers::normalize_arrival(b["arrival"].as_str(), flag(&b["wait_all"]))
                    .map_err(ApiError::bad)?;
                let items: Vec<Summon> = arr.iter().map(resolve_one).collect();
                let (cid, ws) = app
                    .pool
                    .summon_batch(
                        items,
                        b["cohort"].as_str().map(String::from),
                        arrival,
                        Some(w.id.clone()),
                        b["cohort_timeout_mins"].as_u64().map(|m| m as f64 * 60.0),
                        flag(&b["fail_fast"]),
                    )
                    .await
                    .map_err(ApiError::conflict)?;
                let row = app.pool.thread_row(&w);
                let workers: Vec<Value> =
                    ws.iter().map(|sw| json!({"id": sw.id, "name": sw.name(), "state": sw.state()})).collect();
                return Ok(ok(json!({"cohort": cid, "workers": workers, "thread": row, "workspace": row})));
            }
            let s = resolve_one(&b);
            let sw = if act == "shikigami" {
                app.pool.thread_to_shikigami(&w, s).await.map_err(ApiError::conflict)?
            } else {
                app.pool.summon(s).await.map_err(ApiError::conflict)?
            };
            let row = app.pool.thread_row(&w);
            Ok(ok(json!({"worker": sw.id, "name": sw.name(), "thread": row, "workspace": row})))
        }
        _ => Err(ApiError::not_found()),
    }
}

fn watch_remove(app: &App, id: &str) -> ApiResult {
    let what =
        app.watches.rows().into_iter().find(|r| r["id"] == json!(id)).map(|r| as_text(&r["title"])).unwrap_or_default();
    if !app.watches.remove(id) {
        return Err(ApiError::not_found());
    }
    app.dispatcher.note(&format!("the user removed the watch rule {id} ({})", chars(&what, 200)), None);
    ok_true()
}

async fn panel_action(
    State(app): Shared,
    UrlPath((panel, action)): UrlPath<(String, String)>,
    bytes: Bytes,
) -> ApiResult {
    let b = if bytes.is_empty() { json!({}) } else { body(&bytes)? };
    let id = as_text(&b["id"]);
    if panel == "watches" && action == "remove" {
        if id.is_empty() {
            return Err(ApiError::bad("id is required"));
        }
        return watch_remove(&app, &id);
    }
    match app.pool.plugins.panel_action(&panel, &action, &id, &b).await {
        Some(Ok(v)) => Ok(ok(v)),
        Some(Err(e)) => Err(ApiError::conflict(e)),
        None => Err(ApiError::not_found()),
    }
}

fn gallery_items(app: &App) -> Vec<Value> {
    let mut items = vec![];
    app.events.for_each_line_rev(|line| {
        if items.len() >= 600 { return false; }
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
        items.len() < 600
    });
    items
}

// --- External / user sessions, HTTP MCP, plugin hooks ---

async fn user_session(app: &App, pid: &str) -> Result<Live, ApiError> {
    let pid: i64 =
        pid.parse().ok().filter(|_| pid.bytes().all(|b| b.is_ascii_digit())).ok_or_else(ApiError::not_found)?;
    let pool = app.pool.clone();
    tokio::task::spawn_blocking(move || sessions::registry().find_user(&pool.own_sessions(), pid))
        .await
        .ok()
        .flatten()
        .ok_or_else(ApiError::not_found)
}

async fn session_get(
    State(app): Shared,
    UrlPath(pid): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let sess = user_session(&app, &pid).await?;
    let (prov, ext, app2, start) =
        (sessions::registry().for_row(&sess), sess.is_external(), app.clone(), q.q_digits("from"));
    let mut info = prov.fresh_info(app.watcher.row(sess.pid), &sess);
    let page = match tokio::task::spawn_blocking(move || {
        let mut p = prov.page(&sess, start)?;
        let mark = ATTACHED.trim();
        for ev in p.timeline["events"].as_array_mut().into_iter().flatten() {
            if let Some(said) = ev["text"].as_str().filter(|t| ev["type"] == "user" && t.contains(mark)) {
                let (head, paths) = said.split_once(mark).unwrap();
                let infos: Vec<Value> = paths
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .filter_map(|l| app2.uploads.info(&Path::new(l.trim()).parent()?.file_name()?.to_string_lossy()))
                    .map(|i| json!({"id": i["id"], "name": i["name"], "size": i["size"], "kind": i["kind"]}))
                    .collect();
                ev["text"] = json!(head.trim());
                if !infos.is_empty() {
                    ev["files"] = json!(infos);
                }
            }
            if ext {
                let denied = app2.pool.denied();
                for a in ev["attachments"].as_array_mut().into_iter().flatten() {
                    if a["path"].as_str().is_some_and(|p| permissions::path_denied(Path::new(p), &denied)) {
                        *a = json!({"name": a["name"], "kind": "file", "denied": true});
                    }
                }
            }
        }
        Ok::<_, String>(p)
    })
    .await
    {
        Ok(Ok(p)) => p,
        Ok(Err(e)) if ext => return Err(ApiError::conflict(e)),
        Ok(Err(e)) => return Err(ApiError::internal(e)),
        Err(e) => return Err(ApiError::internal(e.to_string())),
    };
    if let Some(s) = page.stoppable {
        info["stoppable"] = json!(s);
    }
    let mut out = json!({"session": info});
    for (k, v) in page.timeline.as_object().into_iter().flatten() {
        out[k] = v.clone();
    }
    (out["ask"], out["doing"], out["live"], out["via"], out["reach"]) =
        (page.ask, page.doing, page.live, json!(page.via), json!(page.reach));
    Ok(ok(out))
}

async fn session_post(State(app): Shared, UrlPath((pid, act)): UrlPath<(String, String)>, bytes: Bytes) -> ApiResult {
    let sess = user_session(&app, &pid).await?;
    match act.as_str() {
        "adopt" => {
            app.pool.adopt_harness(&sess.kind).map_err(ApiError::conflict)?;
            let (ad, name, id) = (app.adopter.clone(), sess.name.clone(), pid.clone());
            tokio::spawn(async move {
                let _ = ad.request(&id, "idle", Wish::default()).await;
            });
            app.dispatcher.note(&format!("the user asked to hand off session \"{name}\" (pid {pid})"), None);
            ok_true()
        }
        "send" => {
            let (said_txt, _, _) = said(&app, &body(&bytes)?).await?;
            if said_txt.is_empty() || said_txt.chars().count() > 20_000 {
                return Err(ApiError::bad("text, up to 20000 characters"));
            }
            let res = sessions::registry()
                .for_row(&sess)
                .send(&sess, &said_txt, &app.dispatcher.current_mode())
                .await
                .map_err(ApiError::conflict)?;
            app.watcher.nudge();
            let mut out = json!({"ok": true});
            if let Some(v) = &res.via {
                out["via"] = json!(v);
            }
            if res.via == Some("seimei") && res.note.is_some() {
                out["held"] = json!(true);
            }
            if let Some(n) = &res.note {
                out["note"] = json!(n);
            }
            Ok(ok(out))
        }
        "stop" => {
            sessions::registry().for_row(&sess).stop(&sess).await.map_err(ApiError::conflict)?;
            app.watcher.nudge();
            ok_true()
        }
        "archive" => {
            let on = flag(&body(&bytes)?["archived"]);
            app.watcher.set_archived(&sess.session_id, on).map_err(|e| ApiError::internal(e.to_string()))?;
            Ok(ok(json!({"archived": on})))
        }
        "answer" => {
            if let Some(a) = sess.app() {
                return Err(ApiError::conflict(format!("Answer this one in {a}")));
            }
            let b = body(&bytes)?;
            let (path, rec, spid) = (sessions::transcript_of(&sess.rec), sess.rec.clone(), sess.screen_pid());
            let ask = tokio::task::spawn_blocking(move || {
                path.and_then(|p| brief(&p).ok()).map(|b| b["ask"].clone()).filter(|a| !a.is_null()).or_else(|| {
                    sessions::forget_screen(spid);
                    sessions::screen_ask(&rec, spid)
                })
            })
            .await
            .ok()
            .flatten()
            .filter(|a| a["tool_id"] == b["tool_id"])
            .ok_or_else(|| ApiError::conflict("That question was already answered"))?;
            if !truthy(&ask["answerable"]) {
                return Err(ApiError::conflict("Answer this one on the server"));
            }
            let q = &ask["questions"][0];
            let (question, options): (String, Vec<String>) = (
                as_text(&q["question"]),
                q["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|o| o.is_object())
                    .map(|o| as_text(&o["label"]))
                    .collect(),
            );
            let done = if b.get("text").is_some() {
                let (said_txt, _, _) = said(&app, &b).await?;
                if said_txt.is_empty() {
                    return Err(ApiError::bad("Message text is required."));
                }
                terminal::answer_text(sess.screen_pid(), &question, options.len() as i64, &said_txt).await
            } else {
                let n = b["option"]
                    .as_i64()
                    .or_else(|| as_text(&b["option"]).parse().ok())
                    .filter(|&n| n >= 1 && (n as usize) <= options.len())
                    .ok_or_else(|| ApiError::bad("Option is required."))?;
                terminal::answer(sess.screen_pid(), &question, n, &options[n as usize - 1]).await
            };
            done.map_err(ApiError::conflict)?;
            app.watcher.nudge();
            ok_true()
        }
        _ => Err(ApiError::not_found()),
    }
}

async fn mcp_http(
    State(app): Shared,
    headers: HeaderMap,
    UrlPath(plugin): UrlPath<String>,
    JsonObj(msg): JsonObj,
) -> ApiResult {
    let tok =
        Auth::bearer_str(&headers).ok_or_else(|| ApiError::status(StatusCode::UNAUTHORIZED, "missing bearer token"))?;
    match app.pool.plugins.handle_http_mcp(&plugin, tok, msg, &app.approvals).await {
        Ok(Some(v)) => Ok(ok(v)),
        Ok(None) => Ok(StatusCode::ACCEPTED.into_response()),
        Err(McpError::Unauthorized) => Err(ApiError::status(StatusCode::UNAUTHORIZED, "invalid session token")),
        Err(McpError::Forbidden) => Err(ApiError::forbidden("plugin not granted")),
        Err(McpError::NotFound) => Err(ApiError::not_found()),
    }
}

async fn plugin_hook(
    State(app): Shared,
    headers: HeaderMap,
    UrlPath((plugin, target)): UrlPath<(String, String)>,
    body_bytes: Bytes,
) -> ApiResult {
    let d = app.dispatcher.clone();
    let wake = move |line: &str| d.wake(line);
    let ctx = HookContext { audit: &app.pool.audit, wake: &wake };
    match app.pool.plugins.hook(&plugin, &target, &headers, &body_bytes, &ctx).await {
        Some(rep) => {
            Ok(json_status(StatusCode::from_u16(rep.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), rep.body))
        }
        None => Err(ApiError::not_found()),
    }
}

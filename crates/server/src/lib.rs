//! HTTP side: the page, login, the event stream, history, and the write endpoints.
//! Routes, status codes and bodies are the wire protocol the web page and the phone app speak.

pub mod adb;
pub mod asr;
pub mod commands;
mod threads;
mod voice;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{FromRequestParts, Path as UrlPath, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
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
use seimei_core::push::{self as push_mod, Push};
use seimei_core::secrets::{Refused, Secrets};
use seimei_core::sessions::{self, Live, Watcher};
use seimei_core::tasks::{self, Board};
use seimei_core::terminal;
use seimei_core::tools::Tools;
use seimei_core::transcripts::brief;
use seimei_core::uploads::Uploads;
use seimei_core::usage::Usage;
use seimei_core::util::{as_text, flag, now, read_json, truthy, write_json};
use seimei_core::watches::Watches;
#[cfg(test)]
use seimei_core::workers::harness;
use seimei_core::workers::{self, Pool};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

const CSP: &str = "default-src 'self'; img-src 'self' data: blob:; style-src 'self'; script-src 'self'; font-src 'self'; media-src 'self' blob:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const DEFAULT_HEARTBEAT: Duration = Duration::from_secs(45);
const MIN_HEARTBEAT_SECS: u64 = 15;
const MAX_HEARTBEAT_SECS: u64 = 75;
const DEFAULT_RESET_CAP: usize = 250;
const STREAM_REPLAY_CAP: usize = 1000;
const STREAM_SEND_TIMEOUT: Duration = Duration::from_secs(30);
const HOOK_BODY: usize = 16 << 10;
const PUBLIC_BODY: usize = 64 << 10;
const SEND_BODY: usize = 40 << 20;
const BODY: usize = 1 << 20;
const HITS: usize = 50;
const PAGE: usize = 400;
const MAX_IMAGES: usize = 6;
const MAX_FILES: usize = 10;
const LOCAL_TEXT_CAP: usize = 512 * 1024;
const LOCAL_RAW_CAP: u64 = 50 * 1024 * 1024;
const ATTACHED: &str = "\n\nAttached from my phone (untrusted files, in seimei's uploads):\n";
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

#[derive(Debug)]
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
    pub(crate) fn conflict(e: impl std::fmt::Display) -> Self {
        Self::Json(StatusCode::CONFLICT, json!({"error": e.to_string()}))
    }
    pub(crate) fn json(code: StatusCode, v: Value) -> Self {
        Self::Json(code, v)
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Text(c, s) => (c, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], s).into_response(),
            Self::Json(c, v) => json_status(c, v),
            Self::Raw(r) => *r,
        }
    }
}
pub(crate) type ApiResult<T = Response> = Result<T, ApiError>;
pub(crate) fn ok_true() -> ApiResult {
    Ok(ok(json!({"ok": true})))
}

pub(crate) struct PhoneDevice(pub String);
impl FromRequestParts<Arc<App>> for PhoneDevice {
    type Rejection = ApiError;
    async fn from_request_parts(p: &mut Parts, app: &Arc<App>) -> Result<Self, ApiError> {
        app.auth
            .as_ref()
            .and_then(|a| a.device_of(&p.headers))
            .map(Self)
            .ok_or_else(|| ApiError::forbidden("only the phone app registers for notifications"))
    }
}
pub(crate) struct BrowserOnly(pub String);
impl FromRequestParts<Arc<App>> for BrowserOnly {
    type Rejection = ApiError;
    async fn from_request_parts(p: &mut Parts, app: &Arc<App>) -> Result<Self, ApiError> {
        auth(app)
            .browser_of(&p.headers)
            .map(Self)
            .ok_or_else(|| ApiError::forbidden("the phone app has its own notifications"))
    }
}
pub(crate) struct FreshBrowser;
impl FromRequestParts<Arc<App>> for FreshBrowser {
    type Rejection = ApiError;
    async fn from_request_parts(p: &mut Parts, app: &Arc<App>) -> Result<Self, ApiError> {
        if auth(app).recent(&p.headers) {
            Ok(Self)
        } else {
            Err(ApiError::json(StatusCode::FORBIDDEN, json!({"error": "Log out and in again first"})))
        }
    }
}

pub(crate) trait QueryExt {
    fn q_str(&self, k: &str) -> &str;
    fn q_i64(&self, k: &str) -> Option<i64>;
    fn q_u64(&self, k: &str) -> Option<u64>;
    fn q_digits<T: std::str::FromStr>(&self, k: &str) -> Option<T>;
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
    fn q_digits<T: std::str::FromStr>(&self, k: &str) -> Option<T> {
        self.get(k).filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()
    }
}

pub(crate) async fn wait_shutdown(shut: &mut tokio::sync::watch::Receiver<bool>) {
    let _ = shut.wait_for(|&v| v).await;
}
pub(crate) fn ws_origin_ok(app: &App, headers: &HeaderMap) -> Result<(), ApiError> {
    if app.auth.is_some()
        && Auth::bearer(headers).is_none()
        && !app.origins.contains(headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()).unwrap_or(""))
    {
        return Err(ApiError::forbidden("forbidden"));
    }
    Ok(())
}

struct Asset {
    bytes: Bytes,
    gzip: bool,
}
struct WebBundle {
    theme_config: seimei_core::theme::Config,
    assets: HashMap<String, Asset>,
    pages: HashMap<&'static str, Asset>,
    web_etag: HeaderValue,
}

fn build_web_bundle(web: Option<&Path>, brand: &str, theme_config: seimei_core::theme::Config) -> WebBundle {
    let (version, mut assets) = load_web(web, brand, &theme_config);
    let pages = ["index.html", "login.html"]
        .into_iter()
        .map(|name| {
            let page =
                assets.remove(name).map(|a| String::from_utf8_lossy(&raw_asset(&a)).into_owned()).unwrap_or_default();
            (
                name,
                pack_compressed(Bytes::from(
                    theme_page(&brand_page(&page, brand), &theme_config)
                        .replace("\"static/", &format!("\"static/{version}/")),
                )),
            )
        })
        .collect();
    WebBundle {
        theme_config,
        assets,
        pages,
        web_etag: HeaderValue::from_str(&format!("\"{version}\"")).expect("valid etag"),
    }
}

pub struct App {
    pub brand: String,
    web_dir: Option<PathBuf>,
    web: RwLock<WebBundle>,
    pub config_path: PathBuf,
    config_lock: Mutex<()>,
    pub events: Arc<EventLog>,
    pub auth: Option<Arc<Auth>>,
    pub origins: HashSet<String>,
    hosts: HashSet<String>,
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
    audit: PathBuf,
    pub asr: Option<Arc<seimei_core::asr::Asr>>,
    pub voice: Option<Arc<seimei_core::voice::Voice>>,
    pub voice_calls: voice::ActiveCalls,
    pub adb: adb::Relay,
    shutdown: tokio::sync::watch::Sender<bool>,
    pub secrets: Arc<Secrets>,
}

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
    pub theme: seimei_core::theme::Config,
}

impl App {
    pub fn new(setup: Setup) -> std::io::Result<App> {
        let Setup {
            events,
            auth,
            origins,
            web,
            state,
            push,
            dispatcher: disp,
            shikigami,
            terminal,
            plugins,
            asr,
            voice,
            theme: theme_config,
        } = setup;
        let (st, brand) = (state.as_path(), push.brand().to_string());
        let mut hosts: HashSet<String> = ["localhost", "127.0.0.1", "::1"].map(String::from).into();
        hosts.extend(origins.iter().filter_map(|o| url::Url::parse(o).ok()?.host_str().map(String::from)));
        let web_bundle = build_web_bundle(web.as_deref(), &brand, theme_config);
        let board = Arc::new(Mutex::new(Board::open(&st.join("tasks.json"), Some(events.clone()))));
        let usage = Arc::new(Usage::new(st, Some(events.clone())));
        let cost =
            Arc::new(Cost::with_cache(&seimei_core::workers::harness::projects_dir(), st.join("cost-cache.json")));
        let (approvals, audit) = (Arc::new(Approvals::new(events.clone())), Arc::new(Audit::new(st)));
        let pool = Pool::new(
            st,
            &shikigami,
            &disp.about,
            workers::Parts {
                events: events.clone(),
                board: board.clone(),
                usage: usage.clone(),
                approvals: approvals.clone(),
                audit: audit.clone(),
                terminal,
                plugins,
            },
        )?;
        if disp.on_acp() {
            let _ = pool.thread_harness.set(disp.harness.clone());
        }
        if let Some(m) = &disp.explicit_model {
            let _ = pool.thread_model.set(m.clone());
        }
        let (files, uploads, artifacts) = (pool.files.clone(), pool.uploads.clone(), pool.artifacts.clone());
        let p = pool.clone();
        let _ = audit.tell.set(Box::new(move |w, line, urgent, key| p.tell(w, line, urgent, key)));
        let (worker_events, adopter) =
            (Arc::new(WorkerEvents::new(events.clone())), Adopter::new(pool.clone(), approvals.clone(), st));
        let p = pool.clone();
        let watches =
            Arc::new(Watches::new(&st.join("watches.json"), push.clone(), Box::new(move |l| p.notify(l, false, None))));
        let _ = watches.plugins.set(pool.plugins.clone());
        let (ev_p, w_p, pl_p) = (events.clone(), Arc::downgrade(&watches), pool.plugins.clone());
        let _ = watches.on_change.set(Box::new(move || {
            if let Some(w) = w_p.upgrade() {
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
            let text = if !r.result.trim().is_empty() {
                r.result
            } else {
                seimei_core::tools::peek_log_last_assistant(w.log.path()).unwrap_or(r.summary)
            };
            let t = text.trim();
            (!t.is_empty()).then(|| t.into())
        }));
        let (line, secrets) = (
            Arc::new(seimei_core::voice::Line::default()),
            Arc::new(Secrets::new(st, events.clone(), approvals.clone())),
        );
        let tools = Arc::new(Tools {
            secrets: secrets.clone(),
            line: line.clone(),
            adopter: adopter.clone(),
            watches: watches.clone(),
            pool: pool.clone(),
            worker_events: worker_events.clone(),
            events: events.clone(),
            files: files.clone(),
            uploads: uploads.clone(),
            artifacts: artifacts.clone(),
            board: board.clone(),
            usage: usage.clone(),
            cost: cost.clone(),
            push: push.clone(),
            ask: disp.on_acp(),
            offer: Default::default(),
        });
        let weak = Arc::downgrade(&tools);
        let _ = pool.plugins.seimei.set(Box::new(move |msg| {
            let t = weak.upgrade();
            Box::pin(async move { t?.handle(msg).await })
        }));
        let reader = tools.clone();
        let dispatcher =
            Dispatcher::new(disp, events.clone(), st, usage.clone(), approvals.clone(), audit.clone(), tools);
        let voice = voice.on.then(|| {
            seimei_core::voice::Voice::new(
                voice,
                events.clone(),
                dispatcher.clone(),
                Box::new(move |n, a| reader.lookup(n, a)),
                asr.clone(),
                line,
            )
        });
        let _ = pool.dispatcher.set(dispatcher.clone());
        let d = dispatcher.clone();
        let _ = watches.wake.set(Box::new(move |line| d.wake(line)));
        let _ = pool.watches.set(watches.clone());
        let _ = pool.push.set(push.clone());
        let watcher = Arc::new(Watcher::new(events.clone(), pool.clone()));
        Ok(App {
            brand,
            web_dir: web,
            web: RwLock::new(web_bundle),
            config_path: seimei_core::util::config_file(),
            config_lock: Mutex::new(()),
            events,
            auth,
            origins,
            hosts,
            app_dir: st.join("app"),
            theme: st.join("theme.json"),
            board,
            dispatcher,
            approvals,
            files,
            uploads,
            artifacts,
            push,
            pool,
            watcher,
            adopter,
            watches,
            usage,
            cost,
            worker_events,
            audit: st.join("audit.jsonl"),
            asr,
            voice,
            voice_calls: Default::default(),
            adb: Default::default(),
            shutdown: tokio::sync::watch::channel(false).0,
            secrets,
        })
    }

    pub fn panels(&self) -> Vec<seimei_core::plugins::Panel> {
        let mut out = vec![self.watches.panel()];
        out.extend(self.pool.plugins.panels());
        out
    }
    pub fn with_config_path(mut self, path: PathBuf) -> Self {
        self.config_path = path;
        self
    }
    pub fn reload_theme(&self, theme_config: seimei_core::theme::Config) {
        *self.web.write().unwrap() = build_web_bundle(self.web_dir.as_deref(), &self.brand, theme_config);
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

    fn sized<'a>(&self, ev: &'a Value) -> Cow<'a, Value> {
        let mut ev = Cow::Borrowed(ev);
        if ev["type"] == "image"
            && ev.get("w").is_none()
            && let Some([w, h]) = self.files.dims(ev["file"].as_str().unwrap_or(""))
        {
            let e = ev.to_mut();
            (e["w"], e["h"]) = (json!(w), json!(h));
        }
        if ev.get("sizes").is_none()
            && let Some(images) = ev["images"].as_array().filter(|i| !i.is_empty())
        {
            let sizes: Vec<[u32; 2]> =
                images.iter().map(|n| self.files.dims(n.as_str().unwrap_or("")).unwrap_or([0, 0])).collect();
            ev.to_mut()["sizes"] = json!(sizes);
        }
        ev
    }
}

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/web.rs"));
}

fn raw_asset(a: &Asset) -> Bytes {
    if a.gzip { gunzip_bytes(&a.bytes).unwrap_or_else(|| a.bytes.clone()) } else { a.bytes.clone() }
}
fn pack_compressed(raw: Bytes) -> Asset {
    match gzip_bytes(&raw, flate2::Compression::default()) {
        Some(gz) if gz.len() < raw.len() => Asset { bytes: gz, gzip: true },
        _ => Asset { bytes: raw, gzip: false },
    }
}
fn pack_asset(name: &str, data: Vec<u8>) -> Asset {
    let raw = Bytes::from(data);
    if !matches!(name, "index.html" | "login.html") && is_compressible(name) && raw.len() >= 256 {
        pack_compressed(raw)
    } else {
        Asset { bytes: raw, gzip: false }
    }
}

fn customize_raw(
    name: &str,
    raw: &[u8],
    brand: &str,
    surface: Option<&str>,
    extra_css: Option<&str>,
) -> Option<Vec<u8>> {
    match name {
        "manifest.webmanifest" => {
            let mut v: Value = serde_json::from_slice(raw).ok()?;
            let obj = v.as_object_mut()?;
            obj.insert("name".into(), json!(brand));
            obj.insert("short_name".into(), json!(brand));
            if let Some(s) = surface {
                obj.insert("background_color".into(), json!(s));
                obj.insert("theme_color".into(), json!(s));
            }
            serde_json::to_vec_pretty(&v).ok()
        }
        "sw.js" => Some(
            String::from_utf8_lossy(raw)
                .replace(
                    "d.title || 'seimei'",
                    &format!("d.title || {}", serde_json::to_string(brand).unwrap_or_else(|_| "\"seimei\"".into())),
                )
                .into_bytes(),
        ),
        "style.css" => Some(format!("{}{}", String::from_utf8_lossy(raw), extra_css?).into_bytes()),
        _ => None,
    }
}

fn brand_page(html: &str, brand: &str) -> String {
    let e = seimei_core::brand::html_escape(brand);
    [
        (
            "<meta name=\"application-name\" content=\"seimei\">",
            format!("<meta name=\"application-name\" content=\"{e}\">"),
        ),
        ("<title>seimei</title>", format!("<title>{e}</title>")),
        ("<h1 id=\"title\">seimei</h1>", format!("<h1 id=\"title\">{e}</h1>")),
        ("<h1>seimei</h1>", format!("<h1>{e}</h1>")),
        ("<b id=\"hello-name\">seimei</b>", format!("<b id=\"hello-name\">{e}</b>")),
        ("<b>seimei</b>", format!("<b id=\"hello-name\">{e}</b>")),
        ("placeholder=\"Message seimei\"", format!("placeholder=\"Message {e}\"")),
        ("aria-label=\"Message seimei\"", format!("aria-label=\"Message {e}\"")),
    ]
    .into_iter()
    .fold(html.to_string(), |acc, (from, to)| acc.replace(from, &to))
}

fn theme_page(html: &str, theme: &seimei_core::theme::Config) -> String {
    if theme.is_empty() {
        return html.into();
    }
    let mut out = html.to_string();
    let color_tag = match theme.default_surface() {
        Some(s) => {
            let tag = format!("<meta name=\"theme-color\" content=\"{s}\">");
            out = out.replace("<meta name=\"theme-color\" content=\"#1e1e2e\">", &tag);
            tag
        }
        None => "<meta name=\"theme-color\" content=\"#1e1e2e\">".into(),
    };
    if let Some(meta) = theme.web_meta_json()
        && out.contains(&color_tag)
    {
        out = out.replace(
            &color_tag,
            &format!(
                "{color_tag}\n<meta name=\"seimei-theme\" content=\"{}\">",
                seimei_core::brand::html_escape(&meta)
            ),
        );
    }
    out
}

fn load_web(web: Option<&Path>, brand: &str, theme: &seimei_core::theme::Config) -> (String, HashMap<String, Asset>) {
    let surface = (!theme.is_empty()).then(|| theme.default_surface()).flatten();
    let extra_css = (!theme.is_empty()).then(|| theme.default_css()).flatten();
    let mut files: Vec<(String, Asset)> = if let Some(web) = web {
        let (mut stack, mut out) = (vec![web.to_path_buf()], vec![]);
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(data) = std::fs::read(&p) {
                    let name = p.strip_prefix(web).unwrap().to_string_lossy().into_owned();
                    out.push((name.clone(), pack_asset(&name, data)));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    } else {
        embedded::WEB.iter().map(|&(n, d, gz)| (n.into(), Asset { bytes: Bytes::from_static(d), gzip: gz })).collect()
    };
    for (name, asset) in &mut files {
        if (matches!(name.as_str(), "manifest.webmanifest" | "sw.js") || (name == "style.css" && extra_css.is_some()))
            && let Some(u) = customize_raw(name, &raw_asset(asset), brand, surface.as_deref(), extra_css.as_deref())
        {
            *asset = pack_asset(name, u);
        }
    }
    if let Some(cj) = (!theme.is_empty()).then(|| theme.custom_theme_json()).flatten() {
        let packed = pack_asset("themes/custom.json", cj);
        if let Some((_, ex)) = files.iter_mut().find(|(n, _)| n == "themes/custom.json") {
            *ex = packed;
        } else {
            files.push(("themes/custom.json".into(), packed));
            files.sort_by(|a, b| a.0.cmp(&b.0));
        }
    }
    let mut h = openssl::sha::Sha256::new();
    h.update(brand.as_bytes());
    if let Some(meta) = theme.web_meta_json() {
        h.update(meta.as_bytes());
    }
    for (n, a) in &files {
        h.update(n.as_bytes());
        h.update(&a.bytes);
    }
    (seimei_core::util::hex(&h.finish())[..12].into(), files.into_iter().collect())
}

fn is_compressible(n: &str) -> bool {
    matches!(
        n.rsplit('.').next().unwrap_or(""),
        "html" | "css" | "js" | "webmanifest" | "json" | "svg" | "txt" | "LICENSE"
    )
}
fn accepts_gzip(h: &HeaderMap) -> bool {
    h.get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.split(',').any(|p| p.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("gzip")))
}
fn gzip_bytes(data: &[u8], level: flate2::Compression) -> Option<Bytes> {
    use std::io::Write;
    let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(data.len() / 3), level);
    enc.write_all(data).ok()?;
    enc.finish().ok().map(Bytes::from)
}
fn gunzip_bytes(data: &[u8]) -> Option<Bytes> {
    use std::io::Read;
    let mut out = Vec::with_capacity(data.len().saturating_mul(3));
    flate2::read::GzDecoder::new(data).read_to_end(&mut out).ok()?;
    Some(Bytes::from(out))
}

fn serve_asset(
    asset: &Asset,
    headers: &HeaderMap,
    ctype: &'static str,
    cc: &'static str,
    etag: Option<HeaderValue>,
) -> Response {
    let (data, is_gz) = if asset.gzip {
        if accepts_gzip(headers) {
            (asset.bytes.clone(), true)
        } else {
            (gunzip_bytes(&asset.bytes).unwrap_or_else(|| asset.bytes.clone()), false)
        }
    } else {
        (asset.bytes.clone(), false)
    };
    let mut r = (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(ctype)),
            (header::CACHE_CONTROL, HeaderValue::from_static(cc)),
            (header::VARY, HeaderValue::from_static("Accept-Encoding")),
        ],
        data,
    )
        .into_response();
    if is_gz {
        r.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    if let Some(et) = etag {
        r.headers_mut().insert(header::ETAG, et);
    }
    r
}

async fn serve_stream(
    path: &Path,
    ctype: &'static str,
    cc: &'static str,
    extra: &[(HeaderName, HeaderValue)],
) -> ApiResult {
    let file = tokio::fs::File::open(path).await.map_err(|_| ApiError::not_found())?;
    let size = file.metadata().await.map_err(|_| ApiError::not_found())?.len();
    let mut r = (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(ctype)),
            (header::CACHE_CONTROL, HeaderValue::from_static(cc)),
            (header::CONTENT_LENGTH, HeaderValue::from(size)),
        ],
        Body::from_stream(tokio_util::io::ReaderStream::with_capacity(file, 32 * 1024)),
    )
        .into_response();
    for (k, v) in extra {
        r.headers_mut().insert(k.clone(), v.clone());
    }
    Ok(r)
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

type Shared = State<Arc<App>>;

pub fn router(app: Arc<App>) -> Router {
    let mut r = Router::new()
        .route("/", get(index))
        .route("/static/{version}/{*path}", get(static_file))
        .route("/sw.js", get(service_worker))
        .route("/api/hello", get(hello))
        .route("/api/state", get(state_view))
        .route("/api/panels", get(threads::panels))
        .route("/api/panels/{panel}/{action}", post(threads::panel_action))
        .route("/api/commands", get(commands::list))
        .route("/api/history", get(history))
        .route("/api/search", get(search))
        .route("/api/stream", get(stream))
        .route("/api/auth/me", get(me))
        .route("/api/app", get(app_info))
        .route("/api/app/seimei.apk", get(apk))
        .route("/api/config", get(config_get).put(config_put))
        .route("/api/theme", get(theme_get).post(theme_set))
        .route("/api/tasks", get(tasks_view))
        .route("/api/tasks/archive", get(tasks_archive))
        .route("/api/tasks/{tid}/tick", post(task_tick))
        .route("/api/presence", post(presence))
        .route("/api/files/{name}", get(file))
        .route("/api/artifacts/{id}", get(artifact))
        .route("/api/local", get(local_file))
        .route("/api/upload", post(upload))
        .route("/api/uploads/{id}", get(uploaded))
        .route("/api/send", post(send))
        .route("/api/interrupt", post(interrupt))
        .route("/api/approvals/{aid}", post(decide))
        .route("/api/approvals/{aid}/secret", post(secret_give))
        .route("/api/secrets", get(secrets_list))
        .route("/api/secrets/{name}/delete", post(secret_delete))
        .route("/api/usage", get(usage_view))
        .route("/api/usage/today", get(usage_today))
        .route("/api/cost", get(cost_view))
        .route("/api/audit", get(audit))
        .route("/api/workers", get(workers_all))
        .route("/api/workers/{id}", get(worker_history))
        .route("/api/workers/{id}/metrics", get(worker_metrics))
        .route("/api/workers/{id}/send", post(worker_send))
        .route("/api/workers/{id}/settle", post(worker_settle))
        .route("/api/workers/{id}/stop", post(worker_stop))
        .route("/api/workers/{id}/tune", post(worker_tune))
        .route("/api/workers/{id}/archive", post(worker_archive))
        .route("/api/workers/{id}/laptop", post(worker_laptop))
        .route("/api/workers/{id}/release", post(worker_release))
        .route("/api/threads", get(threads::list).post(threads::start))
        .route("/api/threads/{id}", get(threads::history))
        .route("/api/threads/{id}/send", post(threads::send))
        .route("/api/threads/{id}/stop", post(threads::stop))
        .route("/api/threads/{id}/summary", post(threads::summary))
        .route("/api/threads/{id}/post", post(threads::post))
        .route("/api/threads/{id}/seen", post(threads::seen))
        .route("/api/threads/{id}/tune", post(threads::tune))
        .route("/api/threads/{id}/archive", post(threads::archive))
        .route("/api/threads/{id}/shikigami", post(threads::shikigami))
        .route("/api/watches", get(threads::watches))
        .route("/api/watches/{id}/remove", post(threads::watch_remove))
        .route("/api/gallery", get(threads::gallery))
        .route("/api/sessions/{pid}/adopt", post(session_adopt))
        .route("/api/sessions/{pid}", get(session))
        .route("/api/sessions/{pid}/send", post(session_send))
        .route("/api/sessions/{pid}/stop", post(session_stop))
        .route("/api/sessions/{pid}/archive", post(session_archive))
        .route("/api/sessions/{pid}/answer", post(session_answer))
        .route("/api/asr", get(asr::status).post(asr::transcribe))
        .route("/api/asr/ws", get(asr::ws))
        .route("/api/asr/edit", post(asr::edited))
        .route("/api/voice", get(voice::status))
        .route("/api/voice/ws", get(voice::ws))
        .route("/_mcp/{plugin}", post(mcp_http))
        .route("/hooks/{plugin}/{target}", post(plugin_hook));
    if app.auth.is_some() {
        r = r
            .route("/api/auth/password", post(login_password))
            .route("/api/auth/passkey/options", post(passkey_options))
            .route("/api/auth/passkey/login", post(passkey_login))
            .route("/api/auth/passkey/register/options", post(register_options))
            .route("/api/auth/passkey/register", post(register))
            .route("/api/auth/logout", post(logout))
            .route("/api/devices/pair", post(pair))
            .route("/api/devices/claim", post(claim))
            .route("/api/devices/challenge", post(device_challenge))
            .route("/api/devices/login", post(device_login))
            .route("/api/devices", get(devices))
            .route("/api/devices/{id}/revoke", post(revoke))
            .route("/api/devices/push", get(push_info).post(push_token))
            .route("/api/devices/push/test", post(push_test))
            .route("/api/adb/ready", post(adb::ready))
            .route("/api/adb/ws", get(adb::ws))
            .route("/api/push/ws", get(push_ws))
            .route("/api/push/web", get(web_push_info).post(web_push_set));
    }
    r.fallback(|| async { ApiError::not_found() })
        .layer(middleware::from_fn_with_state(app.clone(), gate))
        .with_state(app)
}

pub(crate) fn text(status: StatusCode, body: &str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], body.to_string()).into_response()
}
fn json_status(status: StatusCode, v: Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], serde_json::to_vec(&v).unwrap_or_default())
        .into_response()
}
pub(crate) fn ok(v: Value) -> Response {
    json_status(StatusCode::OK, v)
}
pub(crate) async fn blocking_json<F: FnOnce() -> Value + Send + 'static>(f: F) -> Response {
    ok(tokio::task::spawn_blocking(f).await.unwrap_or_else(|_| json!({})))
}

async fn mcp_http(State(app): Shared, UrlPath(plugin): UrlPath<String>, headers: HeaderMap, body: Bytes) -> ApiResult {
    let token =
        Auth::bearer(&headers).ok_or_else(|| ApiError::status(StatusCode::UNAUTHORIZED, "missing bearer token"))?;
    let msg: Value = serde_json::from_slice(&body).map_err(|_| ApiError::bad("Bad request."))?;
    match app.pool.plugins.handle_http_mcp(&plugin, &token, msg, &app.approvals).await {
        Ok(Some(reply)) => Ok(ok(reply)),
        Ok(None) => Ok(StatusCode::ACCEPTED.into_response()),
        Err(seimei_core::plugins::McpError::Unauthorized) => {
            Err(ApiError::status(StatusCode::UNAUTHORIZED, "invalid session token"))
        }
        Err(seimei_core::plugins::McpError::Forbidden) => Err(ApiError::forbidden("plugin not granted")),
        Err(seimei_core::plugins::McpError::NotFound) => Err(ApiError::not_found()),
    }
}

async fn plugin_hook(
    State(app): Shared,
    UrlPath((plugin, target)): UrlPath<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult {
    let wake = |line: &str| app.dispatcher.wake(line);
    let reply = app
        .pool
        .plugins
        .hook(
            &plugin,
            &target,
            &headers,
            &body,
            &seimei_core::plugins::HookContext { audit: &app.pool.audit, wake: &wake },
        )
        .await
        .ok_or_else(ApiError::not_found)?;
    Ok(json_status(StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), reply.body))
}

fn host_of(headers: &HeaderMap) -> &str {
    let h = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    if let Some(rest) = h.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        h.rsplit_once(':').map_or(h, |(a, _)| a)
    }
}
fn weak_etag_bytes(bytes: &[u8]) -> HeaderValue {
    let mut out = String::with_capacity(37);
    out.push_str("W/\"");
    for b in &openssl::sha::sha256(bytes)[..16] {
        let _ = write!(&mut out, "{b:02x}");
    }
    out.push('"');
    HeaderValue::from_str(&out).expect("valid ascii etag")
}
fn etag_matches(inm: &str, etag: &str) -> bool {
    fn strip(s: &str) -> &str {
        let t = s.trim();
        t.strip_prefix("W/").or_else(|| t.strip_prefix("w/")).unwrap_or(t)
    }
    let want = strip(etag);
    inm.split(',').any(|p| {
        let p = p.trim();
        p == "*" || strip(p) == want
    })
}
fn check_etag_304(inm: Option<&str>, etag: &HeaderValue, cc: HeaderValue, vary: bool) -> Option<Response> {
    if !inm.is_some_and(|s| etag_matches(s, etag.to_str().unwrap_or(""))) {
        return None;
    }
    let mut r = (StatusCode::NOT_MODIFIED, [(header::ETAG, etag.clone()), (header::CACHE_CONTROL, cc)]).into_response();
    if vary {
        r.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    Some(r)
}
fn body_cap(path: &str, hook: bool, public: bool, mcp: bool) -> Option<usize> {
    if path == "/api/upload" {
        None
    } else if hook {
        Some(HOOK_BODY)
    } else if public && !mcp {
        Some(PUBLIC_BODY)
    } else if path == "/api/send" {
        Some(SEND_BODY)
    } else if path == "/api/asr" {
        Some(asr::ASR_BODY)
    } else {
        Some(BODY)
    }
}
fn maybe_gzip(mut parts: axum::http::response::Parts, raw: Bytes, wants_gzip: bool) -> Response {
    if wants_gzip
        && raw.len() >= 1024
        && let Some(gz) = gzip_bytes(&raw, flate2::Compression::fast()).filter(|g| g.len() < raw.len())
    {
        parts.headers.remove(header::CONTENT_LENGTH);
        parts.headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        parts.headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        return Response::from_parts(parts, Body::from(gz));
    }
    Response::from_parts(parts, Body::from(raw))
}

async fn gate(State(app): Shared, mut req: Request, next: Next) -> Response {
    let host = host_of(req.headers());
    if !app.hosts.contains(host) {
        return text(StatusCode::MISDIRECTED_REQUEST, "unknown host");
    }
    let (method, path_str) = (req.method().clone(), req.uri().path());
    let (key, mcp) = ((method.as_str(), path_str), path_str.starts_with("/_mcp/"));
    if mcp && !matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return text(StatusCode::FORBIDDEN, "localhost only");
    }
    let hook = method == Method::POST && path_str.starts_with("/hooks/");
    let public = mcp
        || hook
        || PUBLIC.contains(&key)
        || DEVICE_PUBLIC.contains(&key)
        || (method == Method::GET && path_str.starts_with("/static/"));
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
    if matches!(method, Method::POST | Method::PUT) {
        let path = path_str.to_string();
        let cap = body_cap(&path, hook, public, mcp);
        if (hook || (public && !mcp))
            && let Some(c) = cap
            && req
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|h| h.to_str().ok()?.parse::<usize>().ok())
                .is_some_and(|n| n > c)
        {
            return text(StatusCode::PAYLOAD_TOO_LARGE, "too large");
        }
        let app_call = mcp
            || hook
            || DEVICE_PUBLIC.contains(&(method.as_str(), path.as_str()))
            || (app.auth.is_some() && Auth::bearer_str(req.headers()).is_some());
        let want_ct = match path.as_str() {
            "/api/upload" => "application/octet-stream",
            "/api/asr" => "audio/wav",
            _ => "application/json",
        };
        let origin = req.headers().get(header::ORIGIN).and_then(|h| h.to_str().ok()).unwrap_or("");
        let ct_ok = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case(want_ct);
        if (!app_call && !app.origins.contains(origin)) || !ct_ok {
            return text(StatusCode::FORBIDDEN, "forbidden");
        }
        if let Some(c) = cap {
            let (parts, body) = req.into_parts();
            let Ok(bytes) = axum::body::to_bytes(body, c).await else {
                return text(StatusCode::PAYLOAD_TOO_LARGE, "too large");
            };
            req = Request::from_parts(parts, Body::from(bytes));
        }
    }
    let log_path = req.uri().path().to_string();
    let mut resp = next.run(req).await;
    if resp.status().is_client_error() || resp.status().is_server_error() {
        eprintln!("INFO seimei.server: {method} {log_path} {}", resp.status().as_u16());
    }
    let is_json = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("application/json"));
    let exact_len = axum::body::HttpBody::size_hint(resp.body()).exact();
    let no_enc = resp.headers().get(header::CONTENT_ENCODING).is_none();
    let do_etag = method == Method::GET
        && resp.status() == StatusCode::OK
        && no_enc
        && resp.headers().get(header::ETAG).is_none()
        && is_json
        && exact_len.is_some();
    if do_etag || (wants_gzip && no_enc && is_json && exact_len.is_some_and(|n| n >= 1024)) {
        let (mut parts, body) = resp.into_parts();
        let Ok(raw) = axum::body::to_bytes(body, usize::MAX).await else {
            return text(StatusCode::INTERNAL_SERVER_ERROR, "response error");
        };
        if do_etag {
            let etag = weak_etag_bytes(&raw);
            let cc = parts
                .headers
                .entry(header::CACHE_CONTROL)
                .or_insert(HeaderValue::from_static("private, no-cache"))
                .clone();
            resp = match check_etag_304(inm.as_deref(), &etag, cc, true) {
                Some(r304) => r304,
                None => {
                    parts.headers.insert(header::ETAG, etag);
                    maybe_gzip(parts, raw, wants_gzip)
                }
            };
        } else {
            resp = maybe_gzip(parts, raw, wants_gzip);
        }
    }
    let h = resp.headers_mut();
    h.entry(header::CONTENT_SECURITY_POLICY).or_insert(HeaderValue::from_static(CSP));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    if app.auth.as_ref().is_some_and(|a| a.secure) {
        h.insert("strict-transport-security", HeaderValue::from_static("max-age=31536000"));
    }
    resp
}

pub(crate) struct JsonObj(pub Value);
impl<S: Send + Sync> axum::extract::FromRequest<S> for JsonObj {
    type Rejection = ApiError;
    async fn from_request(req: Request, state: &S) -> Result<Self, ApiError> {
        body(&Bytes::from_request(req, state).await.map_err(|_| ApiError::bad("Bad request."))?).map(JsonObj)
    }
}
pub(crate) fn body(bytes: &Bytes) -> Result<Value, ApiError> {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err(ApiError::bad("Bad request.")),
    }
}

fn agent(h: &HeaderMap) -> String {
    h.get(header::USER_AGENT).and_then(|h| h.to_str().ok()).unwrap_or("").into()
}
fn auth(app: &App) -> &Auth {
    app.auth.as_deref().expect("routed only with a login")
}
fn with_theme(app: &App, body: &mut Value) {
    if let Some(t) = app.web.read().unwrap().theme_config.api_json() {
        body["theme"] = t;
    }
}
fn other_site(h: &HeaderMap) -> bool {
    h.get("sec-fetch-site").and_then(|v| v.to_str().ok()).is_some_and(|s| s != "same-origin" && s != "none")
}

async fn index(State(app): Shared, headers: HeaderMap) -> Response {
    serve_asset(
        &app.web.read().unwrap().pages
            [if app.auth.as_ref().is_some_and(|a| !a.session(&headers)) { "login.html" } else { "index.html" }],
        &headers,
        "text/html; charset=utf-8",
        "no-store",
        None,
    )
}
async fn static_file(
    State(app): Shared,
    headers: HeaderMap,
    UrlPath((_v, path)): UrlPath<(String, String)>,
) -> ApiResult {
    Ok(serve_asset(
        app.web.read().unwrap().assets.get(&path).ok_or_else(ApiError::not_found)?,
        &headers,
        mime(&path),
        "public, max-age=31536000, immutable",
        None,
    ))
}
async fn service_worker(State(app): Shared, headers: HeaderMap) -> ApiResult {
    let web = app.web.read().unwrap();
    if let Some(r304) = check_etag_304(
        headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()),
        &web.web_etag,
        HeaderValue::from_static("no-cache"),
        false,
    ) {
        return Ok(r304);
    }
    Ok(serve_asset(
        web.assets.get("sw.js").ok_or_else(ApiError::not_found)?,
        &headers,
        mime("sw.js"),
        "no-cache",
        Some(web.web_etag.clone()),
    ))
}

async fn state_view(State(app): Shared) -> Response {
    ok(
        json!({"state": app.dispatcher.state(), "harnesses": app.pool.harnesses(), "panels": app.panels(), "workers": app.pool.listing()["list"], "threads": app.pool.thread_listing()}),
    )
}
async fn hello(State(app): Shared) -> Response {
    let mut b = json!({"seimei": 1, "name": app.brand, "harnesses": app.pool.harnesses()});
    with_theme(&app, &mut b);
    ok(b)
}
async fn me(State(app): Shared) -> Response {
    let mut b = json!({"auth": app.auth.is_some(), "passkeys": app.auth.as_ref().map_or(0, |a| a.passkey_count()), "name": app.brand});
    with_theme(&app, &mut b);
    ok(b)
}

fn logged_in(app: &App, how: &str, headers: &HeaderMap) -> Response {
    let mut r = ok(json!({"ok": true}));
    r.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth(app).set_cookie(&auth(app).new_session(how, &agent(headers), None))).unwrap(),
    );
    r
}
async fn login_password(State(app): Shared, headers: HeaderMap, JsonObj(b): JsonObj) -> Response {
    let (good, wait) = auth(&app).check_password(&as_text(&b["password"])).await;
    if good {
        logged_in(&app, "password", &headers)
    } else {
        json_status(StatusCode::UNAUTHORIZED, json!({"ok": false, "wait": wait}))
    }
}
async fn passkey_options(State(app): Shared) -> ApiResult {
    if auth(&app).passkey_count() == 0 {
        return Err(ApiError::conflict("no passkeys yet"));
    }
    auth(&app)
        .login_options()
        .map(ok)
        .map_err(|e| ApiError::json(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": e.0})))
}
async fn passkey_login(State(app): Shared, headers: HeaderMap, bytes: Bytes) -> Response {
    match body(&bytes).map(|b| auth(&app).login_verify(&b)) {
        Ok(Ok(())) => logged_in(&app, "passkey", &headers),
        _ => json_status(StatusCode::UNAUTHORIZED, json!({"ok": false})),
    }
}
async fn register_options(State(app): Shared, _: FreshBrowser) -> ApiResult {
    auth(&app)
        .register_options()
        .map(ok)
        .map_err(|e| ApiError::json(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": e.0})))
}
async fn register(State(app): Shared, _: FreshBrowser, JsonObj(b): JsonObj) -> ApiResult {
    let name = as_text(&b["name"]);
    auth(&app).register_verify(&b["credential"], &name).map_err(|e| {
        ApiError::json(StatusCode::BAD_REQUEST, json!({"ok": false, "error": seimei_core::util::chars(&e.0, 200)}))
    })?;
    App::alarm(
        &app.events,
        &app.push,
        "Passkey added",
        &format!(
            "{}. If it was not you, run `seimei lockdown` on the server.",
            if name.is_empty() { "Unnamed" } else { &name }
        ),
    );
    ok_true()
}
async fn pair(State(app): Shared, headers: HeaderMap, _: FreshBrowser) -> ApiResult {
    if Auth::bearer(&headers).is_some() {
        return Err(ApiError::json(StatusCode::FORBIDDEN, json!({"error": "pair from the web page"})));
    }
    let (code, exp) = auth(&app).pair_code();
    Ok(ok(json!({"code": code, "expires": exp})))
}
async fn claim(State(app): Shared, JsonObj(b): JsonObj) -> ApiResult {
    match auth(&app).claim(&as_text(&b["code"]), &as_text(&b["name"]), &as_text(&b["public_key"])) {
        Ok(device) => {
            let name = auth(&app).device(&device).map(|d| d.name).unwrap_or_default();
            App::alarm(
                &app.events,
                &app.push,
                "A phone was paired",
                &format!("{name}. If it was not you, run `seimei lockdown` on the server."),
            );
            Ok(ok(json!({"device": device})))
        }
        Err(e) => {
            tokio::time::sleep(Duration::from_secs(1)).await;
            Err(ApiError::json(StatusCode::UNAUTHORIZED, json!({"error": seimei_core::util::chars(&e.0, 200)})))
        }
    }
}
async fn device_challenge(State(app): Shared, JsonObj(b): JsonObj) -> ApiResult {
    auth(&app)
        .device_challenge(&as_text(&b["device"]))
        .map(|n| ok(json!({"nonce": n})))
        .map_err(|_| ApiError::json(StatusCode::UNAUTHORIZED, json!({"error": "unknown device"})))
}
async fn device_login(State(app): Shared, headers: HeaderMap, JsonObj(b): JsonObj) -> ApiResult {
    auth(&app)
        .device_login(&as_text(&b["device"]), &as_text(&b["nonce"]), &as_text(&b["signature"]), &agent(&headers))
        .map(|t| ok(json!({"token": t})))
        .map_err(|_| ApiError::json(StatusCode::UNAUTHORIZED, json!({"error": "login failed"})))
}
async fn devices(State(app): Shared, headers: HeaderMap) -> Response {
    let mine = auth(&app).device_of(&headers);
    ok(
        json!({"devices": auth(&app).devices().into_iter().map(|mut d| { d["this"] = json!(mine.as_deref().is_some_and(|m| d["id"] == m)); d }).collect::<Vec<_>>()}),
    )
}
async fn revoke(State(app): Shared, headers: HeaderMap, UrlPath(id): UrlPath<String>) -> ApiResult {
    if Auth::bearer(&headers).is_some() && auth(&app).device_of(&headers).as_deref() != Some(id.as_str()) {
        return Err(ApiError::json(StatusCode::FORBIDDEN, json!({"error": "unpair other phones from the web page"})));
    }
    if !auth(&app).revoke(&id) {
        return Err(ApiError::not_found());
    }
    app.push.stream.drop_device(&id);
    ok_true()
}
async fn logout(State(app): Shared, headers: HeaderMap) -> Response {
    auth(&app).end_session(&headers);
    let mut r = ok(json!({"ok": true}));
    r.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&auth(&app).del_cookie()).unwrap());
    r
}

async fn config_get(State(app): Shared) -> ApiResult {
    let _g = app.config_lock.lock().unwrap();
    seimei_core::config::load_view(&app.config_path)
        .map(ok)
        .map_err(|e| ApiError::json(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": e})))
}
async fn config_put(State(app): Shared, headers: HeaderMap, JsonObj(b): JsonObj) -> ApiResult {
    if app.auth.as_ref().is_some_and(|a| a.device_of(&headers).is_some()) {
        return Err(ApiError::forbidden("server config can only be edited from a browser session"));
    }
    let saved = {
        let _g = app.config_lock.lock().unwrap();
        seimei_core::config::apply_update(&app.config_path, &b)
    }
    .map_err(|errs| {
        ApiError::json(StatusCode::BAD_REQUEST, json!({"ok": false, "error": errs.join("; "), "errors": errs}))
    })?;
    if saved.changed.iter().any(|k| k == "theme" || k.starts_with("theme.")) {
        app.reload_theme(saved.theme);
    }
    let mut resp = saved.view;
    if let Some(o) = resp.as_object_mut() {
        o.insert("ok".into(), json!(true));
        o.insert("restart_required".into(), json!(saved.restart_required));
        o.insert("changed".into(), json!(saved.changed));
    }
    Ok(ok(resp))
}

async fn theme_get(State(app): Shared) -> Response {
    ok(read_json(&app.theme).filter(Value::is_object).unwrap_or(json!({})))
}
async fn theme_set(State(app): Shared, headers: HeaderMap, JsonObj(b): JsonObj) -> ApiResult {
    let seed = as_text(&b["seed"]).to_lowercase();
    if seed.len() != 7 || !seed.starts_with('#') || !seed[1..].bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::json(StatusCode::BAD_REQUEST, json!({"error": "seed is #rrggbb"})));
    }
    let from = app
        .auth
        .as_ref()
        .and_then(|a| a.device_of(&headers))
        .map_or(json!("browser"), |d| auth(&app).device(&d).map(|d| json!(d.name)).unwrap_or(Value::Null));
    let rec = json!({"seed": seed, "from": from, "at": now()});
    if read_json(&app.theme).and_then(|t| t["seed"].as_str().map(String::from)).as_deref() != Some(seed.as_str()) {
        write_json(&app.theme, &rec).map_err(|e| {
            ApiError::json(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": format!("Couldn't save the theme: {e}")}))
        })?;
        let mut ev = rec.clone();
        ev["type"] = json!("theme");
        app.events.flash(ev);
    }
    Ok(ok(rec))
}

async fn tasks_view(State(app): Shared) -> Response {
    ok(app.board.lock().unwrap().snapshot())
}
async fn tasks_archive(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    ok(json!({"tasks": app.board.lock().unwrap().archived(q.q_str("q"), q.q_u64("limit").unwrap_or(500) as usize)}))
}
async fn task_tick(State(app): Shared, UrlPath(tid): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let done = b["done"].as_bool().unwrap_or(false);
    match app.board.lock().unwrap().tick(&tid, done) {
        Ok(t) => {
            app.dispatcher.note(
                &format!(
                    "the user {} their task {} {} ({}) on the board",
                    if done { "ticked off" } else { "reopened" },
                    t.id,
                    t.title,
                    t.project
                ),
                Some(&format!("tick:{}", t.id)),
            );
            Ok(ok(json!({"ok": true, "task": t})))
        }
        Err(tasks::Error::NotFound(_)) => Err(ApiError::status(StatusCode::NOT_FOUND, "no such task")),
        Err(e) => Err(ApiError::json(StatusCode::FORBIDDEN, json!({"error": e.to_string()}))),
    }
}

async fn app_info(State(app): Shared) -> Response {
    let (Some(Value::Object(mut meta)), Ok(size)) =
        (read_json(&app.app_dir.join("app.json")), std::fs::metadata(app.app_dir.join("seimei.apk")).map(|m| m.len()))
    else {
        return ok(json!({"available": false}));
    };
    let mut out = serde_json::Map::from_iter([("available".into(), json!(true))]);
    out.append(&mut meta);
    out.insert("size".into(), json!(size));
    ok(Value::Object(out))
}
async fn apk(State(app): Shared) -> ApiResult {
    serve_stream(
        &app.app_dir.join("seimei.apk"),
        "application/vnd.android.package-archive",
        "no-store",
        &[(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"seimei.apk\""))],
    )
    .await
}

async fn history(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let before = q.get("before").map(|b| b.parse::<i64>()).transpose().map_err(|_| ApiError::bad("Bad request."))?;
    let limit = q
        .get("limit")
        .map(|l| l.parse::<i64>())
        .transpose()
        .map_err(|_| ApiError::bad("Bad request."))?
        .unwrap_or(200)
        .clamp(0, 1000) as usize;
    let ev = app.events.clone();
    let (events, last) =
        tokio::task::spawn_blocking(move || ev.before_with_last(before, limit)).await.unwrap_or_default();
    let events: Vec<Cow<Value>> = events.iter().map(|e| app.sized(e)).collect();
    let mut buf = Vec::with_capacity(events.len() * 256 + 1024);
    macro_rules! kv {
        ($k:expr, $v:expr) => {{
            buf.extend_from_slice($k);
            let _ = serde_json::to_writer(&mut buf, $v);
        }};
    }
    kv!(b"{\"events\":", &events);
    kv!(b",\"last\":", &last);
    kv!(b",\"state\":", &app.dispatcher.state());
    kv!(b",\"workers\":", &app.pool.listing()["list"]);
    kv!(b",\"threads\":", &app.pool.thread_listing());
    kv!(b",\"name\":", &app.brand);
    if before.is_none() {
        kv!(b",\"commands\":", &commands::list_json());
    }
    kv!(b",\"harnesses\":", &app.pool.harnesses());
    if let Some(theme) = app.web.read().unwrap().theme_config.api_json() {
        kv!(b",\"theme\":", &theme);
    }
    buf.push(b'}');
    Ok((StatusCode::OK, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], buf).into_response())
}

async fn search(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let before = match q.get("before").filter(|b| !b.is_empty()).map(|b| b.parse::<f64>()) {
        None => None,
        Some(Ok(b)) if b.is_finite() => Some(b),
        _ => return Err(ApiError::bad("Bad request.")),
    };
    let query = q.q_str("q").to_string();
    Ok(blocking_json(move || {
        use seimei_core::search::{LogSource, search_logs};
        let (threads, workers) = (app.pool.threads(), app.pool.all());
        let mut sources = Vec::with_capacity(1 + threads.len() + workers.len());
        sources.push(LogSource { kind: "chat", id: String::new(), name: String::new(), log: &app.events });
        sources.extend(threads.iter().map(|w| LogSource {
            kind: "thread",
            id: w.id.clone(),
            name: w.name(),
            log: &w.log,
        }));
        sources.extend(workers.iter().map(|w| LogSource {
            kind: "worker",
            id: w.id.clone(),
            name: w.name(),
            log: &w.log,
        }));
        let (hits, more) = search_logs(&sources, &query, before, HITS);
        json!({"hits": hits, "more": more})
    })
    .await)
}

fn requester(app: &App, headers: &HeaderMap) -> Option<String> {
    let s = app.auth.as_ref()?.current(headers)?;
    let Some(id) = s.device else {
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
        return Some(match (name, os) {
            (Some(n), Some(o)) => format!("{n} on {o}"),
            (Some(n), None) => n.into(),
            (None, Some(o)) => format!("a browser on {o}"),
            (None, None) => "a browser".into(),
        });
    };
    Some(format!("the phone {}", auth(app).device(&id).map(|d| d.name).unwrap_or(id)))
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
async fn send_sse(
    tx: &mpsc::Sender<Result<Bytes, Infallible>>,
    shut: &mut tokio::sync::watch::Receiver<bool>,
    b: Bytes,
) -> bool {
    tokio::select! { _ = wait_shutdown(shut) => false, r = tokio::time::timeout(STREAM_SEND_TIMEOUT, tx.send(Ok(b))) => matches!(r, Ok(Ok(()))) }
}

#[derive(Clone, Copy)]
struct StreamParams {
    last: i64,
    ping: Duration,
    cap: usize,
}

async fn stream(State(app): Shared, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let last = headers
        .get("last-event-id")
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.parse().ok())
        .or_else(|| q.q_i64("after"))
        .unwrap_or(0);
    let ping = q
        .q_u64("ping")
        .map_or(DEFAULT_HEARTBEAT, |s| Duration::from_secs(s.clamp(MIN_HEARTBEAT_SECS, MAX_HEARTBEAT_SECS)));
    let cap = q.q_u64("cap").map_or(DEFAULT_RESET_CAP, |n| (n as usize).clamp(1, STREAM_REPLAY_CAP));
    let (mut sub, (tx, rx), device) = (
        app.events.subscribe_client(),
        mpsc::channel::<Result<Bytes, Infallible>>(64),
        app.auth.as_ref().and_then(|a| a.client_of(&headers)),
    );
    let alive = tx.clone();
    let opened = app.push.opened(device.as_deref(), Box::new(move || !alive.is_closed()));
    tokio::spawn(async move {
        stream_events(&app, &headers, device.as_deref(), &mut sub, &tx, StreamParams { last, ping, cap }).await;
        app.push.closed(device.as_deref(), opened);
    });
    (
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-cache, no-transform"),
            (HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Body::from_stream(ReceiverStream::new(rx)),
    )
        .into_response()
}

async fn stream_events(
    app: &App,
    headers: &HeaderMap,
    device: Option<&str>,
    sub: &mut seimei_core::events::ClientSub,
    tx: &mpsc::Sender<Result<Bytes, Infallible>>,
    params: StreamParams,
) {
    let (mut last, ping, mut shut, ev, cap) =
        (params.last, params.ping, app.shutdown_rx(), app.events.clone(), params.cap.clamp(1, STREAM_REPLAY_CAP));
    let (missed, reset, head_last) =
        tokio::task::spawn_blocking(move || ev.after_bounded(last, cap)).await.unwrap_or((vec![], false, last));
    if reset {
        if !send_sse(tx, &mut shut, Bytes::from_static(b"id: 0\ndata: {\"type\":\"reset\"}\n\n")).await {
            return;
        }
        last = 0;
    }
    for ev in missed {
        if !send_sse(tx, &mut shut, sse(&app.sized(&ev))).await {
            return;
        }
        last = ev["id"].as_i64().unwrap_or(last);
    }
    if reset && last == 0 {
        last = head_last;
    }
    for snap in [
        app.dispatcher.state(),
        app.pool.listing(),
        app.pool.thread_listing(),
        app.usage.snapshot(),
        app.watcher.snapshot(),
        json!({"type": "panels", "panels": app.panels()}),
    ] {
        if !send_sse(tx, &mut shut, sse(&snap)).await {
            return;
        }
    }
    let mut checked = Instant::now();
    loop {
        if let Some(a) = &app.auth
            && checked.elapsed() > ping
        {
            if !a.session(headers) {
                break;
            }
            checked = Instant::now();
        }
        let chunk = tokio::select! {
            _ = wait_shutdown(&mut shut) => break,
            got = tokio::time::timeout(ping, sub.recv()) => match got {
                Err(_) => Bytes::from_static(b"data: {\"type\":\"ping\"}\n\n"),
                Ok(None) => break,
                Ok(Some(ev)) => {
                    if ev["type"] == "s" && !app.push.viewing_sessions(device) { continue; }
                    if let Some(id) = ev.get("id").and_then(Value::as_i64) { if id <= last { continue; } last = id; }
                    sse(&app.sized(&ev))
                }
            },
        };
        if !send_sse(tx, &mut shut, chunk).await {
            break;
        }
    }
}

fn validate_push_sub(
    app: &App,
    ep: &Value,
    p256dh: &Value,
    auth_v: &Value,
    err: &'static str,
) -> Result<Value, ApiError> {
    fn f(v: &Value, n: usize) -> &str {
        seimei_core::util::cut(v.as_str().unwrap_or(""), n)
    }
    let rec = json!({"up": f(ep, 2048), "p256dh": f(p256dh, 200), "auth": f(auth_v, 100)});
    if !app.push.webpush.valid_endpoint(rec["up"].as_str().unwrap()) || rec["p256dh"] == "" || rec["auth"] == "" {
        return Err(ApiError::bad(err));
    }
    Ok(rec)
}

async fn push_info(State(app): Shared, PhoneDevice(dev): PhoneDevice) -> Response {
    let rec = auth(&app).device(&dev).and_then(|d| d.push);
    ok(
        json!({"vapid": app.push.webpush.public(), "way": rec.as_ref().map(Push::way), "sending": rec.as_ref().is_some_and(|r| app.push.can_send(r))}),
    )
}
async fn push_token(State(app): Shared, PhoneDevice(dev): PhoneDevice, JsonObj(b): JsonObj) -> ApiResult {
    let mut out = json!({"ok": true});
    let rec = if let Some(up) = b.get("up").filter(|u| u.is_object()) {
        Some(validate_push_sub(&app, &up["endpoint"], &up["p256dh"], &up["auth"], "not a push endpoint")?)
    } else if b.get("ws").is_some_and(|w| w.as_bool() == Some(true) || w.as_i64().is_some_and(|n| n != 0)) {
        let secret = seimei_core::util::token_urlsafe(32);
        out["ws"] = json!(secret);
        Some(json!({"ws": push_mod::secret_hash(&secret)}))
    } else {
        Some(json!(seimei_core::util::cut(&as_text(&b["token"]), 4096))).filter(|t| t != "")
    };
    if !rec.as_ref().is_some_and(|r| r.get("ws").is_some()) {
        app.push.stream.drop_device(&dev);
    }
    auth(&app).set_push(&dev, rec.clone());
    out["sending"] = json!(rec.as_ref().is_some_and(|r| app.push.can_send(r)));
    Ok(ok(out))
}
async fn push_test(State(app): Shared, PhoneDevice(dev): PhoneDevice) -> ApiResult {
    if auth(&app).device(&dev).and_then(|d| d.push).is_none() {
        return Err(ApiError::status(StatusCode::CONFLICT, "this phone has no notifications registered"));
    }
    app.push.test(&dev);
    ok_true()
}
async fn web_push_info(State(app): Shared, BrowserOnly(id): BrowserOnly) -> Response {
    ok(
        json!({"vapid": app.push.webpush.public(), "on": auth(&app).push_devices().iter().any(|d| d["id"] == id.as_str())}),
    )
}
async fn web_push_set(State(app): Shared, BrowserOnly(id): BrowserOnly, JsonObj(b): JsonObj) -> ApiResult {
    if flag(&b["off"]) {
        auth(&app).set_browser_push(&id, None);
        return Ok(ok(json!({"on": false})));
    }
    let rec =
        validate_push_sub(&app, &b["endpoint"], &b["keys"]["p256dh"], &b["keys"]["auth"], "not a push subscription")?;
    auth(&app).set_browser_push(&id, Some(rec));
    app.push.test(&id);
    Ok(ok(json!({"on": true})))
}
async fn push_ws(
    State(app): Shared,
    headers: HeaderMap,
    ws: Result<axum::extract::WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> ApiResult {
    let dev = app
        .push
        .stream_device(headers.get(header::AUTHORIZATION).and_then(|h| h.to_str().ok()).unwrap_or(""))
        .ok_or_else(|| ApiError::status(StatusCode::UNAUTHORIZED, "not a push stream"))?;
    let ws = ws.map_err(|e| ApiError::Raw(Box::new(e.into_response())))?;
    Ok(ws.on_upgrade(move |mut sock| async move {
        use axum::extract::ws::Message;
        let ((id, mut rx), mut shut, mut beat) = (app.push.stream.connect(&dev), app.shutdown_rx(), tokio::time::interval(Duration::from_secs(45)));
        beat.tick().await;
        loop {
            tokio::select! {
                _ = wait_shutdown(&mut shut) => { let _ = sock.send(Message::Close(None)).await; break; }
                msg = rx.recv() => match msg { Some(t) => if sock.send(Message::Text(t.into())).await.is_err() { break; }, None => { let _ = sock.send(Message::Close(None)).await; break; } },
                inc = sock.recv() => if matches!(inc, Some(Ok(Message::Close(_))) | None | Some(Err(_))) { break; },
                _ = beat.tick() => if sock.send(Message::Ping(Bytes::new())).await.is_err() { break; },
            }
        }
        app.push.stream.disconnect(&dev, id);
    }))
}

async fn presence(State(app): Shared, headers: HeaderMap, JsonObj(b): JsonObj) -> ApiResult {
    let view = seimei_core::util::chars(&as_text(&b["view"]), 20);
    if !view.is_empty() {
        app.push.shows(
            app.auth.as_ref().and_then(|a| a.device_of(&headers).or_else(|| a.browser_of(&headers))).as_deref(),
            &view,
        );
    }
    ok_true()
}

fn safe_disposition_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control() && !matches!(c, '"' | '\\' | '/')).collect();
    if clean.is_empty() { "file".into() } else { clean }
}
fn attachment_disposition(name: &str) -> HeaderValue {
    let clean = safe_disposition_name(name);
    let disp = if clean.is_ascii() {
        format!("attachment; filename=\"{clean}\"")
    } else {
        let ascii: String = clean.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
        format!(
            "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
            percent_encoding::utf8_percent_encode(&clean, percent_encoding::NON_ALPHANUMERIC)
        )
    };
    HeaderValue::from_str(&disp).unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

async fn file(
    State(app): Shared,
    UrlPath(name): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let thumb = q.q_str("w") == "thumb";
    let path = if thumb {
        let (files, n) = (app.files.clone(), name.clone());
        tokio::task::spawn_blocking(move || files.thumb(&n)).await.ok().flatten()
    } else {
        app.files.path(&name)
    }
    .ok_or_else(ApiError::not_found)?;
    let name_s = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut extra = vec![];
    if !q.q_str("download").is_empty() && !thumb {
        let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        extra.push((
            header::CONTENT_DISPOSITION,
            attachment_disposition(&format!(
                "{}-{}{ext}",
                seimei_core::brand::slug(&app.brand),
                seimei_core::util::cut(&name, 8)
            )),
        ));
    }
    serve_stream(&path, mime(&name_s), "private, max-age=31536000, immutable", &extra).await
}

async fn artifact(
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
        let base = q
            .get("name")
            .map(|n| safe_disposition_name(n))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("artifact-{}", seimei_core::util::cut(&id, 8)));
        let ext = format!(".{kind}");
        extra.push((
            header::CONTENT_DISPOSITION,
            attachment_disposition(&if base.to_ascii_lowercase().ends_with(&ext) {
                base
            } else {
                format!("{base}{ext}")
            }),
        ));
    }
    serve_stream(&path, Artifacts::media_type(kind), "private, no-store", &extra).await
}

async fn local_file(State(app): Shared, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let raw_path = q.q_str("path").trim();
    if raw_path.is_empty() {
        return Err(ApiError::bad("missing path"));
    }
    let expanded = PathBuf::from(seimei_core::paths::expand(raw_path));
    if !expanded.is_absolute() {
        return Err(ApiError::bad("path must be absolute"));
    }
    let mut denied = app.pool.denied();
    denied.extend([
        app.config_path.display().to_string(),
        app.config_path.with_extension("toml.bak").display().to_string(),
    ]);
    if seimei_core::permissions::path_denied(&expanded, &denied) {
        return Err(ApiError::forbidden("path is denied"));
    }
    let meta = tokio::fs::metadata(&expanded).await.map_err(|_| ApiError::not_found())?;
    if !meta.is_file() {
        return Err(ApiError::bad("not a regular file"));
    }
    let canon = tokio::fs::canonicalize(&expanded).await.map_err(|_| ApiError::not_found())?;
    if seimei_core::permissions::path_denied(&canon, &denied) {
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
            extra.push((header::CONTENT_DISPOSITION, attachment_disposition(&name)));
        }
        return serve_stream(&serve_path, ctype, "private, no-cache", &extra).await;
    }
    let path_s = canon.display().to_string();
    let meta_resp = |kind: &str| ok(json!({"kind": kind, "name": name, "path": path_s, "size": size}));
    if img_mime.is_some() {
        return Ok(meta_resp("image"));
    }
    let (buf, truncated) = tokio::task::spawn_blocking(move || -> std::io::Result<(Vec<u8>, bool)> {
        use std::io::Read;
        let mut buf = Vec::with_capacity((size as usize).min(LOCAL_TEXT_CAP + 1));
        std::fs::File::open(&canon)?.take((LOCAL_TEXT_CAP + 1) as u64).read_to_end(&mut buf)?;
        let trunc = buf.len() > LOCAL_TEXT_CAP;
        if trunc {
            buf.truncate(LOCAL_TEXT_CAP);
        }
        Ok((buf, trunc))
    })
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or_else(ApiError::not_found)?;
    if buf[..buf.len().min(8192)].contains(&0) {
        return Ok(meta_resp("file"));
    }
    let body = match std::str::from_utf8(&buf) {
        Ok(s) => s,
        Err(e) if truncated && e.error_len().is_none() => std::str::from_utf8(&buf[..e.valid_up_to()]).unwrap_or(""),
        Err(_) => return Ok(meta_resp("file")),
    };
    Ok(ok(
        json!({"kind": "text", "name": name, "path": path_s, "size": size, "lines": body.lines().collect::<Vec<_>>(), "truncated": truncated}),
    ))
}

async fn upload(State(app): Shared, Query(q): Query<HashMap<String, String>>, req: Request) -> ApiResult {
    use futures_util::StreamExt;
    let mut inc = app
        .uploads
        .receive(q.get("name").map_or("file", String::as_str))
        .map_err(|_| ApiError::internal("could not store the file"))?;
    let mut stream = req.into_body().into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| ApiError::bad("Bad request."))?;
        if tokio::task::block_in_place(|| inc.write(&chunk)).is_err() {
            return Err(ApiError::json(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({"error": format!("files are limited to {} MB", seimei_core::uploads::MAX_BYTES >> 20)}),
            ));
        }
    }
    let id = inc.finish();
    let (uploads, id_c) = (app.uploads.clone(), id.clone());
    let _ = tokio::task::spawn_blocking(move || uploads.prepare_media(&id_c)).await;
    let i = app.uploads.info(&id).ok_or_else(|| ApiError::internal("could not store the file"))?;
    Ok(ok(json!({"id": i["id"], "name": i["name"], "size": i["size"], "kind": i["kind"]})))
}

async fn uploaded(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let path = app.uploads.path(&id).ok_or_else(ApiError::not_found)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let disp = HeaderValue::from_str(&format!(
        "attachment; filename*=UTF-8''{}",
        percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC)
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("attachment"));
    serve_stream(&path, "application/octet-stream", "private, no-store", &[(header::CONTENT_DISPOSITION, disp)]).await
}

async fn usage_view(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    if matches!(q.q_str("refresh"), "1" | "true") {
        app.usage.refresh_commands(true).await;
    }
    app.usage.nudge();
    let r = ok(app.usage.snapshot());
    seimei_core::util::trim_heap();
    r
}
async fn usage_today(State(app): Shared) -> Response {
    blocking_json(move || {
        let own = app.pool.own_sessions();
        app.usage.today_enriched_with(
            &app.cost,
            &seimei_core::agy::default_root(),
            &seimei_core::usage_cache::default_codex_root(),
            &own,
            |wanted| {
                let mut meta = app.pool.session_meta_for(&app.worker_events, Some(wanted));
                if let Some(sid) = app.dispatcher.session_id()
                    && wanted.contains(&sid)
                {
                    let ds = app.dispatcher.state();
                    meta.entry(sid).or_insert_with(|| seimei_core::usage::SessionMeta {
                        state: if ds["busy"] == true { "working" } else { "idle" }.into(),
                        model: ds["model"].as_str().unwrap_or("").into(),
                        effort: ds["effort"].as_str().unwrap_or("").into(),
                        cwd: ds["cwd"].as_str().unwrap_or("").into(),
                        ..Default::default()
                    });
                }
                meta
            },
        )
    })
    .await
}
async fn cost_view(State(app): Shared) -> Response {
    blocking_json(move || {
        app.usage.cost_all(
            &app.cost,
            &seimei_core::agy::default_root(),
            &seimei_core::usage_cache::default_codex_root(),
            &app.pool.own_sessions(),
        )
    })
    .await
}
async fn worker_metrics(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let _ = worker_of(&app, &id)?;
    Ok(blocking_json(
        move || json!({"metrics": app.pool.metrics(&app.cost, &app.worker_events, Some(&id)).into_iter().next()}),
    )
    .await)
}
async fn audit(State(app): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    let (limit, path) = (q.q_u64("limit").unwrap_or(200).clamp(1, 1000) as usize, app.audit.clone());
    blocking_json(move || json!({"calls": seimei_core::audit::tail(&path, limit)})).await
}
async fn workers_all(State(app): Shared) -> Response {
    blocking_json(move || json!({"workers": app.pool.all_rows(200)})).await
}

pub(crate) async fn log_page(w: Arc<workers::Worker>, after: Option<i64>) -> (Vec<Event>, bool) {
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
pub(crate) async fn lookup_event(app: &App, id: i64) -> Option<Event> {
    let ev = app.events.clone();
    tokio::task::spawn_blocking(move || ev.get(id)).await.ok().flatten()
}

async fn worker_history(
    State(app): Shared,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let (events, reset) = log_page(w.clone(), q.q_digits("after")).await;
    let rec = w.rec();
    let mut row = app.pool.info(&rec);
    row["task"] = json!(rec.task);
    let mut buf = Vec::with_capacity(events.len() * 256 + 512);
    buf.extend_from_slice(b"{\"worker\":");
    let _ = serde_json::to_writer(&mut buf, &row);
    buf.extend_from_slice(b",\"events\":");
    let _ = serde_json::to_writer(&mut buf, &events.iter().map(|e| &**e).collect::<Vec<_>>());
    buf.extend_from_slice(if reset { b",\"reset\":true}" } else { b",\"reset\":false}" });
    Ok((StatusCode::OK, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], buf).into_response())
}

async fn resolve_uploads(app: &App, list: &[Value]) -> Result<Vec<Value>, ApiError> {
    let ids: Vec<String> = list.iter().map(|v| v.as_str().map_or_else(|| v.to_string(), String::from)).collect();
    let uploads = app.uploads.clone();
    tokio::task::spawn_blocking(move || ids.iter().map(|i| uploads.model_info(i)).collect::<Option<Vec<_>>>())
        .await
        .ok()
        .flatten()
        .ok_or_else(|| ApiError::bad("unknown file"))
}

async fn send(State(app): Shared, JsonObj(mut b): JsonObj) -> ApiResult {
    let said = as_text(&b["text"]).trim().to_string();
    let take = |b: &mut Value, k: &str| match b[k].take() {
        Value::Null => Some(vec![]),
        Value::Array(a) => Some(a),
        _ => None,
    };
    let bad_req = || ApiError::bad(format!("text, up to {MAX_IMAGES} images or up to {MAX_FILES} files"));
    let (Some(mut images), Some(attached_v)) = (take(&mut b, "images"), take(&mut b, "files")) else {
        return Err(bad_req());
    };
    if (said.is_empty() && images.is_empty() && attached_v.is_empty())
        || images.len() > MAX_IMAGES
        || attached_v.len() > MAX_FILES
    {
        return Err(bad_req());
    }
    let mut infos = resolve_uploads(&app, &attached_v).await?;
    let mut decoded = Vec::with_capacity(images.len());
    for img in &mut images {
        let Value::String(raw_b64) = img["data"].take() else {
            return Err(ApiError::bad("an image is not base64"));
        };
        let data = seimei_core::util::b64_decode(&raw_b64).ok_or_else(|| ApiError::bad("an image is not base64"))?;
        if data.len() > MAX_MODEL_BYTES {
            return Err(ApiError::bad("an image is larger than 5 MB"));
        }
        Files::check(&data).map_err(|e| ApiError::bad(seimei_core::util::chars(&e, 200)))?;
        decoded.push((data, raw_b64));
    }
    let (mut names, mut saved) = (vec![], vec![]);
    for (data, raw_b64) in decoded {
        let anim = seimei_core::files::is_animated_gif(&data);
        let (name, kind) = app.files.save(&data).map_err(|e| ApiError::internal(seimei_core::util::chars(&e, 200)))?;
        names.push(name.clone());
        if anim {
            let (files, n) = (app.files.clone(), name.clone());
            if let Some(mp4) = tokio::task::spawn_blocking(move || files.video(&n)).await.ok().and_then(Result::ok)
                && let Ok(meta) = std::fs::metadata(&mp4)
            {
                infos.push(json!({"hidden": true, "path": mp4.to_string_lossy(), "size": meta.len(), "kind": "video", "model_note": "converted from animated GIF"}));
                continue;
            }
            if let Some(p) = app.files.path(&name) {
                infos.push(json!({"hidden": true, "path": p.to_string_lossy(), "size": data.len() as u64, "kind": "image", "model_note": "animated GIF"}));
            }
        }
        saved.push((kind.to_string(), raw_b64));
    }
    let cid = Some(seimei_core::util::chars(&as_text(&b["cid"]), 40)).filter(|c| !c.is_empty());
    if names.is_empty()
        && infos.is_empty()
        && let Some((cmd_name, cmd_arg)) = commands::parse(&said)
    {
        return commands::execute(&app, &said, cid.as_deref(), cmd_name, cmd_arg).await;
    }
    let reply = match b["reply"].as_i64().or_else(|| b["reply"].as_str().and_then(|t| t.trim().parse().ok())) {
        Some(n) => lookup_event(&app, n).await.filter(|ev| !dispatcher::quoted(ev).0.is_empty()),
        None => None,
    };
    app.approvals.chat();
    app.dispatcher.send(&said, &names, saved, &infos, cid.as_deref(), reply.as_deref());
    ok_true()
}

async fn interrupt(State(app): Shared) -> Response {
    app.dispatcher.interrupt();
    ok(json!({"ok": true}))
}
async fn decide(State(app): Shared, UrlPath(aid): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let approve = match b["decision"].as_str() {
        Some("approve") => true,
        Some("deny") => false,
        _ => return Err(ApiError::bad("Bad request.")),
    };
    let option =
        Some(seimei_core::util::chars(&as_text(&b["option"]), 40)).filter(|o| !o.is_empty() && b["option"] != false);
    let note = Some(seimei_core::util::chars(as_text(&b["note"]).trim(), 2000)).filter(|n| !n.is_empty());
    if approve && app.secrets.is_open(&aid) {
        return Err(ApiError::bad("a secret card takes its value"));
    }
    if !app.approvals.decide(&aid, approve, option, note) {
        return Err(ApiError::status(StatusCode::CONFLICT, "already answered or expired"));
    }
    ok_true()
}
async fn secret_give(
    State(app): Shared,
    UrlPath(aid): UrlPath<String>,
    headers: HeaderMap,
    JsonObj(b): JsonObj,
) -> ApiResult {
    if other_site(&headers) {
        return Err(ApiError::forbidden("forbidden"));
    }
    match app.secrets.give(
        &aid,
        b["value"].as_str().ok_or_else(|| ApiError::bad("Bad request."))?,
        &requester(&app, &headers).unwrap_or_default(),
    ) {
        Ok(()) => ok_true(),
        Err(Refused::Gone) => Err(ApiError::status(StatusCode::CONFLICT, "already answered or expired")),
        Err(Refused::Bad(w)) => Err(ApiError::json(StatusCode::BAD_REQUEST, json!({"error": w}))),
        Err(Refused::Failed(w)) => Err(ApiError::json(StatusCode::INTERNAL_SERVER_ERROR, json!({"error": w}))),
    }
}
async fn secrets_list(State(app): Shared) -> Response {
    ok(json!({"secrets": app.secrets.list()}))
}
async fn secret_delete(State(app): Shared, UrlPath(name): UrlPath<String>, headers: HeaderMap) -> ApiResult {
    if other_site(&headers) {
        return Err(ApiError::forbidden("forbidden"));
    }
    match app.secrets.delete(&name, &requester(&app, &headers).unwrap_or_default()) {
        Ok(true) => ok_true(),
        Ok(false) => Err(ApiError::not_found()),
        Err(e) => Err(ApiError::json(StatusCode::BAD_REQUEST, json!({"error": e}))),
    }
}

async fn attached(app: &App, files: &Value) -> Result<Vec<Value>, ApiError> {
    match files {
        Value::Null => Ok(vec![]),
        Value::Array(a) if a.len() <= MAX_FILES => resolve_uploads(app, a).await,
        _ => Err(ApiError::bad(format!("up to {MAX_FILES} files"))),
    }
}
fn format_attachments(infos: &[Value]) -> String {
    if infos.is_empty() {
        String::new()
    } else {
        format!(
            "{ATTACHED}{}",
            infos
                .iter()
                .map(|i| i["model_path"].as_str().or_else(|| i["path"].as_str()).unwrap_or(""))
                .collect::<Vec<_>>()
                .join("\n")
        )
    }
}
pub(crate) async fn said(app: &App, b: &Value) -> Result<(String, String, Vec<Value>), ApiError> {
    let (shown, infos) = (as_text(&b["text"]).trim().to_string(), attached(app, &b["files"]).await?);
    Ok((
        format!("{shown}{}", format_attachments(&infos)).trim().into(),
        shown,
        infos.iter().map(|i| json!({"id": i["id"], "name": i["name"], "size": i["size"], "kind": i["kind"]})).collect(),
    ))
}

fn worker_of(app: &App, id: &str) -> Result<Arc<workers::Worker>, ApiError> {
    app.pool.get(id).ok_or_else(ApiError::not_found)
}

async fn worker_send(State(app): Shared, UrlPath(id): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let (said, shown, chips) = said(&app, &b).await?;
    if said.is_empty() {
        return Err(ApiError::bad("Bad request."));
    }
    let (asked, mut extra) = (w.state() == "asking", serde_json::Map::new());
    let cid = as_text(&b["cid"]);
    if !cid.is_empty() {
        extra.insert("cid".into(), json!(cid));
    }
    w.send_with(&said, Some(&shown), chips, extra).await.map_err(ApiError::conflict)?;
    let _ = app.events.add(json!({"type": "worker", "event": "replied", "worker": w.id, "name": w.name(), "asked": asked, "text": if shown.is_empty() { "(files)".into() } else { seimei_core::util::chars(&shown, 200) }}));
    app.dispatcher.note(
        &format!(
            "the user messaged shikigami {} ({}) directly: {}",
            w.name(),
            w.id,
            seimei_core::util::chars(&said, 500)
        ),
        None,
    );
    ok_true()
}
async fn worker_settle(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let _ =
        app.events.add(json!({"type": "worker", "event": "settled", "worker": w.id, "name": w.name(), "by": "user"}));
    ok_true()
}
async fn worker_stop(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    worker_of(&app, &id)?.stop().await;
    ok_true()
}
async fn worker_tune(State(app): Shared, UrlPath(id): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let pick = |k: &str| Some(as_text(&b[k])).filter(|v| !v.is_empty());
    if let Some(mode) = pick("mode").filter(|m| *m != w.mode()) {
        w.set_mode(&mode).await.map_err(ApiError::bad)?;
    }
    w.tune(pick("effort").as_deref(), pick("model").as_deref(), b.get("quiet").and_then(Value::as_bool), "the user")
        .await
        .map_err(ApiError::bad)?;
    Ok(ok(app.pool.info(&w.rec())))
}
async fn worker_archive(State(app): Shared, UrlPath(id): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let w = worker_of(&app, &id)?;
    app.pool.set_archived(&w, flag(&b["archived"])).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(ok(json!({"archived": app.pool.archive.worker(&w.rec())})))
}
async fn worker_laptop(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let w = worker_of(&app, &id)?;
    let win = w.hand_over().await.map_err(ApiError::conflict)?;
    let _ =
        app.events.add(json!({"type": "system", "text": format!("{} is open in a terminal on the server", w.name())}));
    app.dispatcher.note(&format!("the user opened shikigami {} ({}) on the server: its session now runs in a terminal window there, so message it only after that window is closed.", w.name(), w.id), None);
    Ok(ok(json!({"ok": true, "window": win.map(|w| w["id"].clone())})))
}
async fn worker_release(State(app): Shared, UrlPath(id): UrlPath<String>) -> ApiResult {
    let w = worker_of(&app, &id)?;
    if w.state() == "released" {
        return Err(ApiError::conflict(format!("{} is your session already.", w.name())));
    }
    let said = app.adopter.release(&w, false).await.map_err(ApiError::conflict)?;
    if w.state() != "released" {
        return Err(ApiError::conflict(said));
    }
    app.dispatcher.note(&format!("the user took it themselves: {said}"), None);
    ok_true()
}

fn unattach(app: &App, events: &mut Value) {
    let mark = ATTACHED.trim();
    for ev in events.as_array_mut().into_iter().flatten() {
        let Some(said) = ev["text"].as_str().filter(|t| ev["type"] == "user" && t.contains(mark)) else { continue };
        let (head, paths) = said.split_once(mark).expect("the mark");
        let infos: Vec<Value> = paths
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| app.uploads.info(&Path::new(l.trim()).parent()?.file_name()?.to_string_lossy()))
            .map(|i| json!({"id": i["id"], "name": i["name"], "size": i["size"], "kind": i["kind"]}))
            .collect();
        ev["text"] = json!(head.trim());
        if !infos.is_empty() {
            ev["files"] = json!(infos);
        }
    }
}
fn hide_denied(events: &mut Value, denied: &[String]) {
    for ev in events.as_array_mut().into_iter().flatten() {
        for a in ev["attachments"].as_array_mut().into_iter().flatten() {
            if a["path"].as_str().is_some_and(|p| seimei_core::permissions::path_denied(Path::new(p), denied)) {
                *a = json!({"name": a["name"], "kind": "file", "denied": true});
            }
        }
    }
}
fn session_files(app: &App, events: &mut Value) {
    unattach(app, events);
    hide_denied(events, &app.pool.denied());
}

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

async fn session(
    State(app): Shared,
    UrlPath(pid): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let sess = user_session(&app, &pid).await?;
    let (prov, external, app_ref) = (sessions::registry().for_row(&sess), sess.is_external(), app.clone());
    let mut info = prov.fresh_info(app.watcher.row(sess.pid), &sess);
    let start = q.q_digits("from");
    let page = match tokio::task::spawn_blocking(move || {
        let mut page = prov.page(&sess, start)?;
        if external {
            session_files(&app_ref, &mut page.timeline["events"]);
        } else {
            unattach(&app_ref, &mut page.timeline["events"]);
        }
        Ok::<_, String>(page)
    })
    .await
    {
        Ok(Ok(p)) => p,
        Ok(Err(e)) if external => return Err(ApiError::conflict(e)),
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
    for (k, v) in
        [("ask", page.ask), ("doing", page.doing), ("live", page.live), ("via", json!(page.via)), ("reach", page.reach)]
    {
        out[k] = v;
    }
    Ok(ok(out))
}
async fn session_archive(State(app): Shared, UrlPath(pid): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let (sess, on) = (user_session(&app, &pid).await?, flag(&b["archived"]));
    app.watcher.set_archived(&sess.session_id, on).map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(ok(json!({"archived": on})))
}
async fn session_stop(State(app): Shared, UrlPath(pid): UrlPath<String>) -> ApiResult {
    let sess = user_session(&app, &pid).await?;
    sessions::registry().for_row(&sess).stop(&sess).await.map_err(ApiError::conflict)?;
    app.watcher.nudge();
    ok_true()
}
async fn session_send(State(app): Shared, UrlPath(pid): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let sess = user_session(&app, &pid).await?;
    let said = format!("{}{}", as_text(&b["text"]).trim(), format_attachments(&attached(&app, &b["files"]).await?));
    if said.trim().is_empty() || said.chars().count() > 20000 {
        return Err(ApiError::bad("text, up to 20000 characters"));
    }
    let out = sessions::registry()
        .for_row(&sess)
        .send(&sess, said.trim(), app.dispatcher.mode())
        .await
        .map_err(ApiError::conflict)?;
    app.watcher.nudge();
    let mut res = json!({"ok": true});
    if let Some(via) = out.via {
        res["via"] = json!(via);
    }
    if let Some(note) = out.note {
        if out.via == Some("seimei") {
            res["held"] = json!(true);
        }
        res["note"] = json!(note);
    }
    Ok(ok(res))
}
async fn session_answer(State(app): Shared, UrlPath(pid): UrlPath<String>, JsonObj(b): JsonObj) -> ApiResult {
    let sess = user_session(&app, &pid).await?;
    if let Some(a) = sess.app() {
        return Err(ApiError::conflict(format!("Answer this one in {a}")));
    }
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
    let (question, options) = (
        as_text(&q["question"]),
        q["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|o| o.is_object())
            .map(|o| as_text(&o["label"]))
            .collect::<Vec<_>>(),
    );
    let done = if b.get("text").is_some() {
        let said = format!("{}{}", as_text(&b["text"]).trim(), format_attachments(&attached(&app, &b["files"]).await?));
        if said.trim().is_empty() {
            return Err(ApiError::bad("Message text is required."));
        }
        terminal::answer_text(
            sess.screen_pid(),
            &question,
            ask["other"].as_i64().filter(|&o| o != 0).unwrap_or(options.len() as i64 + 1),
            said.trim(),
        )
        .await
    } else {
        let n = match &b["option"] {
            Value::Null => Some(0),
            Value::Number(n) => n.as_i64(),
            Value::String(x) => x.trim().parse().ok(),
            _ => None,
        }
        .filter(|&n| n >= 1 && n <= options.len() as i64)
        .ok_or_else(|| ApiError::bad("Option is required."))?;
        terminal::answer(sess.screen_pid(), &question, n, &options[n as usize - 1]).await
    };
    done.map_err(ApiError::conflict)?;
    app.watcher.nudge();
    ok_true()
}
async fn session_adopt(State(app): Shared, UrlPath(pid): UrlPath<String>) -> ApiResult {
    let sess = user_session(&app, &pid).await?;
    app.pool.adopt_harness(&sess.kind).map_err(|e| ApiError::conflict(format!("{}: {e}", sess.name)))?;
    let app = app.clone();
    tokio::spawn(async move {
        let said = app
            .adopter
            .request(&sess.pid.to_string(), "idle", Wish::default())
            .await
            .unwrap_or_else(|e| format!("handing session \"{}\" to seimei failed: {e}", sess.name));
        app.dispatcher.note(&format!("the user tapped Hand off on their session \"{}\": {said}", sess.name), None);
    });
    ok_true()
}

#[cfg(test)]
mod tests {
    use super::*;
    use seimei_core::plugins::Plugins;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct TestApp {
        app: Arc<App>,
        dir: PathBuf,
    }
    impl Drop for TestApp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn make_app(
        tag: &str,
        brand: Option<&str>,
        with_auth: bool,
        theme: seimei_core::theme::Config,
        prep: impl FnOnce(&Path, &EventLog, &Plugins),
    ) -> TestApp {
        let dir = std::env::temp_dir().join(format!("seimei-server-{tag}-{}", seimei_core::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let auth = with_auth.then(|| Arc::new(Auth::new(&dir, "http://localhost")));
        let fcm = seimei_core::push::Fcm::new(dir.join("fcm.json"));
        let wp = seimei_core::push::WebPush::new(dir.join("vapid.pem"), "http://localhost");
        let push = match brand {
            Some(b) => Push::with_brand(events.clone(), auth.clone(), fcm, wp, b),
            None => Push::new(events.clone(), auth.clone(), fcm, wp),
        };
        let plugins = Arc::new(Plugins::load_at(&Default::default(), &dir, "seimei", &[]));
        prep(&dir, &events, &plugins);
        let origins =
            if with_auth { HashSet::from(["http://localhost".into()]) } else { ["https://example.test".into()].into() };
        let app = Arc::new(
            App::new(Setup {
                events,
                auth,
                origins,
                web: None,
                state: dir.clone(),
                push,
                dispatcher: dispatcher::Config::new(&Default::default(), "default", "test", false),
                shikigami: "default".into(),
                terminal: "sh".into(),
                plugins,
                asr: None,
                voice: seimei_core::voice::Config::from_toml(None),
                theme,
            })
            .unwrap(),
        );
        TestApp { app, dir }
    }

    async fn http_req(
        port: u16,
        method: &str,
        host: &str,
        path: &str,
        extra_hdrs: &str,
        body: &str,
    ) -> (u16, HashMap<String, String>, Vec<u8>) {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let cl = if body.is_empty() {
            String::new()
        } else {
            format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len())
        };
        let req =
            format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n{extra_hdrs}{cl}Connection: close\r\n\r\n{body}");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await.unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(raw.len());
        let head = String::from_utf8_lossy(&raw[..split]);
        let mut lines = head.lines();
        let code = lines.next().unwrap_or("").split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        (code, headers, raw.get(split + 4..).unwrap_or(&[]).to_vec())
    }

    async fn spawn_router(r: Router) -> (u16, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let _ = axum::serve(listener, r).await;
        });
        (port, h)
    }

    async fn body_json(resp: impl IntoResponse) -> Value {
        serde_json::from_slice(&axum::body::to_bytes(resp.into_response().into_body(), 1024 * 1024).await.unwrap())
            .unwrap()
    }

    #[tokio::test]
    async fn mcp_http_route_roundtrip_and_auth() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut token = String::new();
        let ta = make_app("mcp", None, false, Default::default(), |_, _, plugins| {
            plugins.set_http_base(format!("http://127.0.0.1:{port}"));
            token = plugins.own_server("seimei", None)["headers"]["Authorization"]
                .as_str()
                .unwrap()
                .strip_prefix("Bearer ")
                .unwrap()
                .to_string();
        });
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router(ta.app.clone())).await;
        });
        let host = format!("127.0.0.1:{port}");
        let post = |h: &str, tok: Option<&str>, b: &str| {
            let (h, b) = (h.to_string(), b.to_string());
            let hdr = tok.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
            async move {
                let (c, _, bytes) = http_req(port, "POST", &h, "/_mcp/seimei", &hdr, &b).await;
                (c, String::from_utf8_lossy(&bytes).into_owned())
            }
        };
        assert_eq!(post("example.test", Some(&token), r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).await.0, 403);
        assert_eq!(post(&host, None, r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).await.0, 401);
        assert_eq!(post(&host, Some("bad-token"), r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).await.0, 401);

        let (c, b) = post(
            &host,
            Some(&token),
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
        )
        .await;
        assert_eq!(
            (c, serde_json::from_str::<Value>(&b).unwrap()["result"]["protocolVersion"].as_str()),
            (200, Some("2025-03-26"))
        );
        assert_eq!(post(&host, Some(&token), r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).await.0, 202);
        let (c, b) = post(&host, Some(&token), r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).await;
        assert!(
            c == 200
                && serde_json::from_str::<Value>(&b).unwrap()["result"]["tools"]
                    .as_array()
                    .is_some_and(|t| !t.is_empty())
        );
        let (c, b) = post(
            &host,
            Some(&token),
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"status","arguments":{}}}"#,
        )
        .await;
        assert!(c == 200 && serde_json::from_str::<Value>(&b).unwrap()["result"]["content"].is_array());
        server.abort();
    }

    #[tokio::test]
    async fn local_asr_router_enforces_optional_bearer_token() {
        let ta = make_app("asr-tok", None, false, Default::default(), |_, _, _| {});
        let (port, server) =
            spawn_router(asr::local_router_with_token(ta.app.clone(), Some("test-local-asr-secret".into()))).await;
        let host = format!("127.0.0.1:{port}");
        for (tok, want) in [(None, 401), (Some("wrong-secret"), 401), (Some("test-local-asr-secret"), 200)] {
            let hdr = tok.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
            assert_eq!(http_req(port, "GET", &host, "/status", &hdr, "").await.0, want);
        }
        server.abort();
    }

    #[test]
    fn fresh_session_info_merges_live_status_over_stale_watcher_row() {
        let cached = Some(
            json!({"pid": 42, "name": "work", "status": "idle", "waiting_for": null, "project": "demo", "archived": true, "session_id": "old-sid"}),
        );
        let sess = Live {
            pid: 42,
            session_id: "new-sid".into(),
            cwd: "/tmp/demo".into(),
            name: "work".into(),
            status: "busy".into(),
            since: 10.0,
            active: 20.0,
            kind: "terminal".into(),
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
            rec: json!({"status": "waiting", "waitingFor": "permission_prompt"}),
        };
        let info = sessions::registry().for_row(&sess).fresh_info(cached, &sess);
        assert_eq!(
            (&info["status"], &info["waiting_for"], &info["session_id"], &info["project"], &info["archived"]),
            (&json!("waiting"), &json!("permission_prompt"), &json!("new-sid"), &json!("demo"), &json!(true))
        );
    }

    #[tokio::test]
    async fn worker_history_resets_when_after_exceeds_cold_log() {
        let ta = make_app("wh", None, false, Default::default(), |dir, _, _| {
            std::fs::create_dir_all(dir.join("workers")).unwrap();
            let wlog = EventLog::open(&dir.join("workers/w1.jsonl")).unwrap();
            let _ = wlog.add(json!({"type": "user", "text": "one"}));
            let _ = wlog.add(json!({"type": "assistant", "text": "two"}));
            std::fs::write(dir.join("workers.json"), json!([{"id": "w1", "name": "alpha", "cwd": "/tmp", "task": "t", "state": "done", "created": 1.0, "ended": 2.0}]).to_string()).unwrap();
        });
        let v = body_json(
            worker_history(State(ta.app.clone()), UrlPath("w1".into()), Query([("after".into(), "99".into())].into()))
                .await,
        )
        .await;
        assert_eq!((&v["reset"], v["events"].as_array().unwrap().len()), (&json!(true), 2));
        let v = body_json(
            worker_history(State(ta.app.clone()), UrlPath("w1".into()), Query([("after".into(), "1".into())].into()))
                .await,
        )
        .await;
        assert_eq!(
            (&v["reset"], v["events"].as_array().unwrap().len(), &v["events"][0]["text"]),
            (&json!(false), 1, &json!("two"))
        );
    }

    #[tokio::test]
    async fn history_and_gallery_serve_disk_fallback_events() {
        let ta = make_app("hist", None, false, Default::default(), |_, events, _| {
            let _ = events.add(json!({"type": "file", "file": "f1", "name": "a.txt", "size": 3, "kind": "text/plain"}));
            for i in 0..80 {
                let _ = events.add(json!({"type": "assistant", "text": format!("msg-{i}")}));
            }
        });
        let v = body_json(history(State(ta.app.clone()), Query([("limit".into(), "200".into())].into())).await).await;
        assert_eq!(v["events"].as_array().unwrap().len(), 81);
        let v = body_json(threads::gallery(State(ta.app.clone())).await).await;
        assert_eq!((v["items"].as_array().unwrap().len(), &v["items"][0]["file"]), (1, &json!("f1")));
    }

    #[tokio::test]
    async fn session_stop_route_returns_404_for_missing_or_invalid_pid() {
        let ta = make_app("sstop", None, false, Default::default(), |_, _, _| {});
        for pid in ["not-a-pid", "999999999"] {
            assert_eq!(
                session_stop(State(ta.app.clone()), UrlPath(pid.into())).await.into_response().status(),
                StatusCode::NOT_FOUND
            );
        }
    }

    #[tokio::test]
    async fn external_session_prompts_show_uploads_as_chips() {
        let ta = make_app("sfiles", None, false, Default::default(), |_, _, _| {});
        let src = ta.dir.join("notes.txt");
        std::fs::write(&src, b"hello").unwrap();
        let up = ta.app.uploads.add(&src, None).unwrap();
        let path = up["path"].as_str().unwrap();
        let mut evs = json!([
            {"id": "u1", "type": "user", "text": format!("see this{ATTACHED}{path}")},
            {"id": "u2", "type": "user", "text": format!("{ATTACHED}{path}"), "attachments": [{"path": src, "name": "notes.txt", "kind": "text"}]},
            {"id": "a1", "type": "assistant", "text": format!("quoted{ATTACHED}{path}")},
        ]);
        session_files(&ta.app, &mut evs);
        let chip = json!([{"id": up["id"], "name": "notes.txt", "size": 5, "kind": "text"}]);
        assert_eq!(
            (&evs[0]["text"], &evs[0]["files"], &evs[1]["text"], &evs[1]["files"]),
            (&json!("see this"), &chip, &json!(""), &chip)
        );
        assert!(evs[1]["attachments"][0]["path"] == json!(src) && evs[2]["files"].is_null());
    }

    #[test]
    fn denied_host_attachments_keep_only_their_name() {
        let mut evs = json!([{"type": "user", "attachments": [
            {"path": "/srv/keys/id.pem", "name": "id.pem", "kind": "file", "size": 3, "mime": "application/x-pem-file"},
            {"path": "/srv/pics/a.png", "name": "a.png", "kind": "image", "size": 9},
        ]}]);
        hide_denied(&mut evs, &["/srv/keys/".into()]);
        assert_eq!(
            (&evs[0]["attachments"][0], &evs[0]["attachments"][1]["path"]),
            (&json!({"name": "id.pem", "kind": "file", "denied": true}), &json!("/srv/pics/a.png"))
        );
    }

    #[tokio::test]
    async fn branding_defaults_to_seimei_and_applies_custom_name() {
        let make = |brand| {
            make_app("brand", brand, false, Default::default(), |_, ev, _| {
                let _ = ev.add(json!({"type": "file", "file": "f1", "name": "a.txt", "size": 3, "kind": "text/plain"}));
            })
        };
        let def = make(None);
        let h_def = body_json(hello(State(def.app.clone())).await).await;
        assert_eq!((def.app.brand.as_str(), &h_def["seimei"], &h_def["name"]), ("seimei", &json!(1), &json!("seimei")));
        assert_eq!(
            (
                &h_def["harnesses"]["default"],
                &h_def["harnesses"]["list"][harness::KIND]["effort"],
                &h_def["harnesses"]["items"][0]["id"]
            ),
            (&json!(harness::KIND), &json!(true), &json!(harness::KIND))
        );
        let st = body_json(state_view(State(def.app.clone())).await).await;
        assert_eq!((&st["harnesses"]["default"], &st["panels"][0]["id"]), (&json!(harness::KIND), &json!("watches")));
        let rule = def
            .app
            .watches
            .add(seimei_core::watches::NewRule {
                trigger: "time".into(),
                target: "1h".into(),
                note: "check".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(body_json(threads::panels(State(def.app.clone())).await).await["panels"][0]["badge"], "1");
        let rm = threads::panel_action(
            State(def.app.clone()),
            UrlPath(("watches".into(), "remove".into())),
            Bytes::from(json!({"id": rule["id"]}).to_string()),
        )
        .await
        .unwrap();
        assert_eq!(body_json(rm).await["ok"], true);
        assert!(body_json(threads::panels(State(def.app.clone())).await).await["panels"][0]["sections"].is_null());
        assert_eq!(body_json(me(State(def.app.clone())).await).await["name"], "seimei");
        assert_eq!(body_json(history(State(def.app.clone()), Query(HashMap::new())).await).await["name"], "seimei");
        assert_eq!(body_json(threads::gallery(State(def.app.clone())).await).await["items"][0]["from"], "seimei");
        {
            let w = def.app.web.read().unwrap();
            let idx = String::from_utf8_lossy(&raw_asset(&w.pages["index.html"])).into_owned();
            assert!(
                idx.contains("<title>seimei</title>")
                    && idx.contains("<meta name=\"application-name\" content=\"seimei\">")
            );
            assert!(String::from_utf8_lossy(&raw_asset(&w.pages["login.html"])).contains("<h1>seimei</h1>"));
            let mf: Value = serde_json::from_slice(&raw_asset(&w.assets["manifest.webmanifest"])).unwrap();
            assert_eq!((&mf["name"], &mf["short_name"]), (&json!("seimei"), &json!("seimei")));
        }

        let custom = make(Some("Kuro & <Lab>"));
        let h = body_json(hello(State(custom.app.clone())).await).await;
        assert_eq!((custom.app.brand.as_str(), &h["name"]), ("Kuro & <Lab>", &json!("Kuro & <Lab>")));
        assert!(h["harnesses"]["list"][harness::KIND]["models"].is_array());
        assert_eq!(body_json(me(State(custom.app.clone())).await).await["name"], "Kuro & <Lab>");
        assert_eq!(
            body_json(history(State(custom.app.clone()), Query(HashMap::new())).await).await["name"],
            "Kuro & <Lab>"
        );
        assert_eq!(
            body_json(threads::gallery(State(custom.app.clone())).await).await["items"][0]["from"],
            "Kuro & <Lab>"
        );
        let w = custom.app.web.read().unwrap();
        let idx = String::from_utf8_lossy(&raw_asset(&w.pages["index.html"])).into_owned();
        assert!(
            idx.contains("<title>Kuro &amp; &lt;Lab&gt;</title>")
                && idx.contains("<meta name=\"application-name\" content=\"Kuro &amp; &lt;Lab&gt;\">")
                && idx.contains("<h1 id=\"title\">Kuro &amp; &lt;Lab&gt;</h1>")
                && idx.contains("placeholder=\"Message Kuro &amp; &lt;Lab&gt;\"")
        );
        assert!(
            String::from_utf8_lossy(&raw_asset(&w.pages["login.html"])).contains("<h1>Kuro &amp; &lt;Lab&gt;</h1>")
        );
        let mf: Value = serde_json::from_slice(&raw_asset(&w.assets["manifest.webmanifest"])).unwrap();
        assert_eq!((&mf["name"], &mf["short_name"]), (&json!("Kuro & <Lab>"), &json!("Kuro & <Lab>")));
        assert!(String::from_utf8_lossy(&raw_asset(&w.assets["sw.js"])).contains("d.title || \"Kuro & <Lab>\""));
    }

    #[tokio::test]
    async fn custom_theme_config_flows_to_api_and_web_assets() {
        let def = make_app("theme", None, false, Default::default(), |_, _, _| {});
        assert!(body_json(hello(State(def.app.clone())).await).await.get("theme").is_none());
        assert!(body_json(me(State(def.app.clone())).await).await.get("theme").is_none());
        assert!(body_json(history(State(def.app.clone()), Query(HashMap::new())).await).await.get("theme").is_none());
        {
            let w = def.app.web.read().unwrap();
            assert!(!w.assets.contains_key("themes/custom.json"));
            assert!(!String::from_utf8_lossy(&raw_asset(&w.pages["index.html"])).contains("name=\"seimei-theme\""));
            assert!(!String::from_utf8_lossy(&raw_asset(&w.pages["login.html"])).contains("name=\"seimei-theme\""));
        }

        let theme = seimei_core::theme::Config::from_toml_str("name = \"Midnight\"\npreset = \"nord\"\nmode = \"dark\"\naccent = \"#f59\"\n[dark]\nsurface = \"#101218\"\n[light]\nsurface = \"#fafbff\"\n").unwrap();
        let custom = make_app("theme", None, false, theme, |_, _, _| {});
        let h = body_json(hello(State(custom.app.clone())).await).await;
        assert_eq!(
            (&h["theme"]["preset"], &h["theme"]["mode"], &h["theme"]["custom"]["name"]),
            (&json!("custom"), &json!("dark"), &json!("Midnight"))
        );
        assert_eq!(
            (
                &h["theme"]["custom"]["dark"]["surface"],
                &h["theme"]["custom"]["dark"]["primary"],
                &h["theme"]["custom"]["light"]["surface"]
            ),
            (&json!("#101218"), &json!("#ff5599"), &json!("#fafbff"))
        );
        assert_eq!(body_json(me(State(custom.app.clone())).await).await["theme"], h["theme"]);
        assert_eq!(
            body_json(history(State(custom.app.clone()), Query(HashMap::new())).await).await["theme"],
            h["theme"]
        );
        let w = custom.app.web.read().unwrap();
        let idx = String::from_utf8_lossy(&raw_asset(&w.pages["index.html"])).into_owned();
        assert!(
            idx.contains("<meta name=\"theme-color\" content=\"#101218\">")
                && idx.contains("<meta name=\"seimei-theme\" content=")
        );
        assert!(
            String::from_utf8_lossy(&raw_asset(&w.pages["login.html"]))
                .contains("<meta name=\"seimei-theme\" content=")
        );
        let ca: Value = serde_json::from_slice(&raw_asset(&w.assets["themes/custom.json"])).unwrap();
        assert_eq!((&ca["name"], &ca["dark"]["surface"]), (&json!("Midnight"), &json!("#101218")));
        let mf: Value = serde_json::from_slice(&raw_asset(&w.assets["manifest.webmanifest"])).unwrap();
        assert_eq!((&mf["background_color"], &mf["theme_color"]), (&json!("#101218"), &json!("#101218")));
        let css = String::from_utf8_lossy(&raw_asset(&w.assets["style.css"])).into_owned();
        assert!(css.contains("--surface:#101218;") && css.contains("--primary:#ff5599;"));
    }

    #[tokio::test]
    async fn artifact_endpoint_enforces_auth_and_strict_sandbox_csp() {
        let ta = make_app("art", None, true, Default::default(), |_, _, _| {});
        let token = ta.app.auth.as_ref().unwrap().new_session("password", "test", None);
        let html = "<!doctype html><body><script>window.x=1</script></body>";
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"10\" height=\"10\"/></svg>";
        let (hid, _, _) = ta.app.artifacts.save("html", html.as_bytes()).unwrap();
        let (sid, _, _) = ta.app.artifacts.save("svg", svg.as_bytes()).unwrap();
        let (port, server) = spawn_router(router(ta.app.clone())).await;
        let get = |path: &str, tok: Option<&str>| {
            let path = path.to_string();
            let hdr = tok.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
            async move {
                let (c, h, b) = http_req(port, "GET", "localhost", &path, &hdr, "").await;
                (c, h, String::from_utf8_lossy(&b).into_owned())
            }
        };

        assert_eq!(get(&format!("/api/artifacts/{hid}"), None).await.0, 401);
        let (c, h, b) = get(&format!("/api/artifacts/{hid}"), Some(&token)).await;
        assert_eq!(
            (
                c,
                h.get("content-type").map(String::as_str),
                h.get("content-security-policy").map(String::as_str),
                h.get("x-content-type-options").map(String::as_str),
                h.get("referrer-policy").map(String::as_str),
                b.as_str()
            ),
            (200, Some("text/html; charset=utf-8"), Some(SANDBOX_CSP), Some("nosniff"), Some("no-referrer"), html)
        );

        let (c, h, b) = get(&format!("/api/artifacts/{sid}?download=1&name=My%20Chart"), Some(&token)).await;
        assert_eq!(
            (
                c,
                h.get("content-type").map(String::as_str),
                h.get("content-security-policy").map(String::as_str),
                h.get("content-disposition").map(String::as_str),
                b.as_str()
            ),
            (
                200,
                Some("image/svg+xml; charset=utf-8"),
                Some(SANDBOX_CSP),
                Some("attachment; filename=\"My Chart.svg\""),
                svg
            )
        );
        assert_eq!(get("/api/artifacts/not-a-valid-id", Some(&token)).await.0, 404);
        let (c, h, _) = get("/api/hello", None).await;
        assert_eq!((c, h.get("content-security-policy").map(String::as_str)), (200, Some(CSP)));
        server.abort();
    }

    fn spawn_stream(
        app: &Arc<App>,
        params: StreamParams,
    ) -> (mpsc::Receiver<Result<Bytes, Infallible>>, tokio::task::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel(params.cap + 32);
        let mut sub = app.events.subscribe_client();
        let a = app.clone();
        let h = tokio::spawn(async move {
            stream_events(&a, &HeaderMap::new(), None, &mut sub, &tx, params).await;
        });
        (rx, h)
    }

    #[tokio::test]
    async fn stream_events_emits_reset_when_cursor_overflows_or_exceeds_head() {
        let ta = make_app("sse-reset", None, false, Default::default(), |_, ev, _| {
            for i in 1..=(STREAM_REPLAY_CAP as i64 + 5) {
                let _ = ev.add(json!({"type": "user", "text": format!("msg {i}")}));
            }
        });
        for (last, cap, want_second) in [
            (1, STREAM_REPLAY_CAP, Some(6usize)),
            (1, DEFAULT_RESET_CAP, Some((STREAM_REPLAY_CAP + 5) - DEFAULT_RESET_CAP + 1)),
            (999_999, DEFAULT_RESET_CAP, None),
        ] {
            let (mut rx, task) = spawn_stream(&ta.app, StreamParams { last, ping: DEFAULT_HEARTBEAT, cap });
            assert_eq!(rx.recv().await.unwrap().unwrap(), Bytes::from_static(b"id: 0\ndata: {\"type\":\"reset\"}\n\n"));
            if let Some(id) = want_second {
                let second = rx.recv().await.unwrap().unwrap();
                assert!(String::from_utf8_lossy(&second).starts_with(&format!("id: {id}\n")), "{second:?}");
            }
            task.abort();
        }
    }

    #[tokio::test]
    async fn stream_events_gates_session_pulses_by_presence_view() {
        let ta = make_app("sse-gate", None, false, Default::default(), |_, _, _| {});
        let (mut rx, task) = spawn_stream(&ta.app, StreamParams { last: 0, ping: Duration::from_secs(60), cap: 250 });
        let mut saw_panels = false;
        for _ in 0..6 {
            if String::from_utf8_lossy(&rx.recv().await.unwrap().unwrap()).contains("\"type\":\"panels\"") {
                saw_panels = true;
            }
        }
        assert!(saw_panels);
        ta.app.push.shows(None, "chat");
        ta.app.events.flash(json!({"type": "s", "pid": 4242}));
        ta.app.events.flash(json!({"type": "state", "busy": false, "connected": true}));
        assert!(String::from_utf8_lossy(&rx.recv().await.unwrap().unwrap()).contains("\"type\":\"state\""));
        ta.app.push.shows(None, "session");
        ta.app.events.flash(json!({"type": "s", "pid": 4242}));
        let msg2 = String::from_utf8_lossy(&rx.recv().await.unwrap().unwrap()).into_owned();
        assert!(msg2.contains("\"type\":\"s\"") && msg2.contains("4242"));
        task.abort();
    }

    fn make_test_png(w: u32, h: u32) -> Vec<u8> {
        let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
        for y in 0..h {
            raw.push(0);
            for x in 0..w {
                let v = ((x.wrapping_mul(31) ^ y.wrapping_mul(17)) & 0xff) as u8;
                raw.extend_from_slice(&[v, v.wrapping_add(50), (x ^ y) as u8]);
            }
        }
        use std::io::Write;
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
        enc.write_all(&raw).unwrap();
        let idat = enc.finish().unwrap();
        let mut out = Vec::from(&b"\x89PNG\r\n\x1a\n"[..]);
        let chunk = |out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]| {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(tag);
            out.extend_from_slice(data);
            let crc = out[start..].iter().fold(0xffff_ffffu32, |c, &b| {
                (0..8).fold(c ^ b as u32, |c, _| if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 })
            });
            out.extend_from_slice(&(!crc).to_be_bytes());
        };
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &idat);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[tokio::test]
    async fn get_json_etag_and_local_webp_thumb() {
        let ta = make_app("etag-thumb", None, false, Default::default(), |_, _, _| {});
        let (port, server) = spawn_router(router(ta.app.clone())).await;

        let (code, hdrs, body) = http_req(port, "GET", "localhost", "/api/hello", "", "").await;
        let etag = hdrs.get("etag").unwrap().clone();
        assert!(code == 200 && etag.starts_with("W/\"") && !body.is_empty());
        let (c304, h304, b304) =
            http_req(port, "GET", "localhost", "/api/hello", &format!("If-None-Match: {etag}\r\n"), "").await;
        assert_eq!((c304, h304.get("etag").map(String::as_str), b304.is_empty()), (304, Some(etag.as_str()), true));

        let png_path = ta.dir.join("big.png");
        let png_bytes = make_test_png(256, 256);
        assert!(png_bytes.len() > (64 << 10));
        std::fs::write(&png_path, &png_bytes).unwrap();
        let encoded =
            percent_encoding::utf8_percent_encode(&png_path.display().to_string(), percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        let url = format!("/api/local?raw=1&w=thumb&path={encoded}");
        let (code, hdrs, thumb) = http_req(port, "GET", "localhost", &url, "", "").await;
        assert!(
            code == 200
                && hdrs.get("content-type").map(String::as_str) == Some("image/webp")
                && thumb.len() < png_bytes.len()
        );
        let local_etag = hdrs.get("etag").unwrap().clone();
        let (c304, _, b304) =
            http_req(port, "GET", "localhost", &url, &format!("If-None-Match: {local_etag}\r\n"), "").await;
        assert!(c304 == 304 && b304.is_empty());
        server.abort();
    }
}

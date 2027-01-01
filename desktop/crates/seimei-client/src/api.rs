//! Async HTTP client for seimei's REST API.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::auth::AuthMode;
use crate::models::{
    AsrStatus, AuditResponse, AuthMe, ConfigResponse, DeviceInfo, HistoryResponse, LocalFileResponse, Panel,
    SearchResponse, SecretInfo, SendRequest, SlashCommand, ThemeSeedRecord, UploadResponse, VoiceStatus, WatchItem,
    WorkerInfo,
};

#[derive(Clone, Debug, PartialEq)]
pub enum ApiError {
    Unauthorized,
    Unpaired,
    WrongHost,
    NotFound,
    Status(u16, String),
    Network(String),
    Decode(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::Unauthorized => f.write_str("Session expired. Sign in again."),
            ApiError::Unpaired => f.write_str("This computer was unpaired."),
            ApiError::WrongHost => f.write_str("The server's config names another origin."),
            ApiError::NotFound => f.write_str("Not found."),
            ApiError::Status(code, msg) if msg.is_empty() => write!(f, "HTTP {code}"),
            ApiError::Status(_, msg) => f.write_str(msg),
            ApiError::Network(e) => write!(f, "Couldn't reach the server: {e}"),
            ApiError::Decode(e) => write!(f, "Invalid server response: {e}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<crate::device::Error> for ApiError {
    fn from(e: crate::device::Error) -> Self {
        match e {
            crate::device::Error::Unpaired => ApiError::Unpaired,
            crate::device::Error::Status(401, _) => ApiError::Unauthorized,
            crate::device::Error::Status(421, _) => ApiError::WrongHost,
            crate::device::Error::Status(404, _) => ApiError::NotFound,
            crate::device::Error::Status(c, m) => ApiError::Status(c, m),
            crate::device::Error::Network(m) => ApiError::Network(m),
        }
    }
}

/// Computes the RFC 6454 `Origin` (`scheme://host[:port]`) for a server base URL, stripping any path prefix.
pub fn origin_for_base(base: &str) -> Option<String> {
    let u = url::Url::parse(base).ok()?;
    let origin = u.origin().ascii_serialization();
    (origin != "null").then_some(origin)
}

/// Percent-encodes one URL path segment using RFC 3986 unreserved characters.
pub fn encode_path_segment(seg: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(seg.len());
    for b in seg.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

/// Formats `api/tasks/{tid}/tick`, stripping any leading `#` so numbered IDs do not become URL fragments.
pub fn task_tick_path(tid: &str) -> String {
    let clean = tid.trim().trim_start_matches('#');
    let enc = encode_path_segment(clean);
    format!("api/tasks/{enc}/tick")
}

fn desktop_default_headers() -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::HeaderName::from_static("x-seimei-client"),
        reqwest::header::HeaderValue::from_static("desktop"),
    );
    headers
}

fn build_http_clients() -> (reqwest::Client, reqwest::Client) {
    let http = reqwest::Client::builder()
        .user_agent(crate::device::AGENT)
        .default_headers(desktop_default_headers())
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .build()
        .expect("reqwest client builds");
    let http_unbounded = reqwest::Client::builder()
        .user_agent(crate::device::AGENT)
        .default_headers(desktop_default_headers())
        .connect_timeout(Duration::from_secs(15))
        .build()
        .expect("unbounded reqwest client builds");
    (http, http_unbounded)
}

type EtagCache = Arc<Mutex<HashMap<String, (String, Vec<u8>)>>>;

#[derive(Clone)]
pub struct SeimeiClient {
    base: String,
    origin: Option<String>,
    auth: AuthMode,
    http: reqwest::Client,
    http_unbounded: reqwest::Client,
    etag_cache: EtagCache,
}

/// Percent-encodes a query-string value (form-urlencoding).
fn form_enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Generates the repetitive typed-endpoint wrappers with signatures identical to hand-written ones.
macro_rules! endpoint {
    (get $name:ident, $path:literal) => {
        pub async fn $name(&self) -> Result<Value, ApiError> {
            self.get_value($path).await
        }
    };
    (get_typed $name:ident, $ty:ty, $path:literal) => {
        pub async fn $name(&self) -> Result<$ty, ApiError> {
            self.get_json($path).await
        }
    };
    (post_empty $name:ident, $path:literal) => {
        pub async fn $name(&self) -> Result<Value, ApiError> {
            self.post_value($path, json!({})).await
        }
    };
    (get_id $name:ident, $base:literal, $action:literal) => {
        pub async fn $name(&self, id: &str) -> Result<Value, ApiError> {
            self.get_id($base, id, $action).await
        }
    };
    (post_id_empty $name:ident, $base:literal, $action:literal) => {
        pub async fn $name(&self, id: &str) -> Result<Value, ApiError> {
            self.post_id($base, id, $action, json!({})).await
        }
    };
    (post_id_body $name:ident, $base:literal, $action:literal) => {
        pub async fn $name(&self, id: &str, body: Value) -> Result<Value, ApiError> {
            self.post_id($base, id, $action, body).await
        }
    };
}

impl SeimeiClient {
    pub fn new(base: String, auth: AuthMode) -> Self {
        let base = base.trim_end_matches('/').to_string();
        let origin = origin_for_base(&base);
        let (http, http_unbounded) = build_http_clients();
        SeimeiClient { base, origin, auth, http, http_unbounded, etag_cache: Arc::new(Mutex::new(HashMap::new())) }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn origin(&self) -> Option<&str> {
        self.origin.as_deref()
    }

    pub fn auth(&self) -> &AuthMode {
        &self.auth
    }

    pub fn url(&self, path: &str) -> String {
        let p = path.trim_start_matches('/');
        format!("{}/{p}", self.base)
    }

    fn resolve_url(&self, path_or_rel: &str) -> (String, bool) {
        if path_or_rel.starts_with("http://") || path_or_rel.starts_with("https://") {
            let target_origin = origin_for_base(path_or_rel);
            let same_origin = target_origin.is_some() && target_origin.as_deref() == self.origin.as_deref();
            (path_or_rel.to_string(), same_origin)
        } else {
            (self.url(path_or_rel), true)
        }
    }

    fn needs_origin(&self) -> bool {
        // Server enforces Origin checks on mutating requests whenever Bearer auth is not used (both Cookie and None).
        !matches!(self.auth, AuthMode::Device(_))
    }

    /// Applies the auth header to a request builder when present.
    fn apply_auth(req: reqwest::RequestBuilder, hdr: &Option<(&'static str, String)>) -> reqwest::RequestBuilder {
        match hdr {
            Some((k, v)) => req.header(*k, v),
            None => req,
        }
    }

    /// Adds the RFC 6454 `Origin` header on mutating requests when the auth mode requires it.
    fn with_origin(&self, req: reqwest::RequestBuilder, method: &Method) -> reqwest::RequestBuilder {
        if self.needs_origin()
            && method != Method::GET
            && method != Method::HEAD
            && let Some(orig) = self.origin()
        {
            req.header("Origin", orig)
        } else {
            req
        }
    }

    /// Device-token 401 handling: refreshes the session and reports whether to retry the request once.
    async fn retry_401(
        &self,
        status: u16,
        attempt: usize,
        send_auth: bool,
        hdr: &Option<(&'static str, String)>,
    ) -> bool {
        if status == 401 && attempt == 0 && send_auth && matches!(self.auth, AuthMode::Device(_)) {
            self.auth.on_unauthorized(hdr.as_ref().map(|(_, v)| v.as_str())).await;
            true
        } else {
            false
        }
    }

    /// POSTs `body` to `{base}/{id}/{action}` with the id path-segment-encoded.
    async fn post_id(&self, base: &str, id: &str, action: &str, body: Value) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.post_value(&format!("{base}/{enc}/{action}"), body).await
    }

    /// GETs `{base}/{id}/{action}` with the id path-segment-encoded.
    async fn get_id(&self, base: &str, id: &str, action: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.get_value(&format!("{base}/{enc}/{action}")).await
    }

    /// GETs a JSON object and decodes the array field `key` from it.
    async fn get_list<T: DeserializeOwned>(&self, path: &str, key: &str) -> Result<Vec<T>, ApiError> {
        let mut v = self.get_value(path).await?;
        serde_json::from_value(v[key].take()).map_err(|e| ApiError::Decode(e.to_string()))
    }

    /// Logs in with a password and returns a cookie-authenticated client on success.
    pub async fn login_password(base: &str, password: &str) -> Result<Self, ApiError> {
        let base = base.trim_end_matches('/').to_string();
        let (http, http_unbounded) = build_http_clients();
        let origin = origin_for_base(&base);
        let mut req = http.post(format!("{base}/api/auth/password")).json(&json!({ "password": password }));
        if let Some(ref orig) = origin {
            req = req.header("Origin", orig);
        }
        let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let cookie = resp
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .map(String::from);
        let body = resp.bytes().await.unwrap_or_default();
        if status == 401 {
            let wait = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["wait"].as_u64());
            let msg = match wait {
                Some(w) if w > 0 => format!("Too many attempts. Try again in {w}s."),
                _ => "Wrong password.".into(),
            };
            return Err(ApiError::Status(401, msg));
        }
        if !(200..300).contains(&status) {
            return Err(status_error(status, &body));
        }
        let auth = match cookie {
            Some(c) => AuthMode::cookie(c),
            None => AuthMode::none(),
        };
        Ok(SeimeiClient { base, origin, auth, http, http_unbounded, etag_cache: Arc::new(Mutex::new(HashMap::new())) })
    }

    async fn request_bytes(&self, method: Method, path: &str, body: Option<Value>) -> Result<Vec<u8>, ApiError> {
        let url = self.url(path);
        let get = method == Method::GET && body.is_none();
        let cached = if get { self.etag_cache.lock().ok().and_then(|g| g.get(&url).cloned()) } else { None };
        for attempt in 0..2 {
            let hdr = self.auth.auth_header().await?;
            let mut req = self.http.request(method.clone(), &url);
            req = Self::apply_auth(req, &hdr);
            req = self.with_origin(req, &method);
            if let Some((etag, _)) = &cached {
                req = req.header("If-None-Match", etag);
            }
            let req = match &body {
                Some(b) => req.header("Content-Type", "application/json").json(b),
                None => req,
            };
            let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            let etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(String::from);
            if status == 304 {
                if let Some((_, bytes)) = cached {
                    return Ok(bytes);
                }
                return Err(ApiError::Status(304, "Not Modified".into()));
            }
            let bytes = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
            if self.retry_401(status, attempt, true, &hdr).await {
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(status_error(status, &bytes));
            }
            if get && let Ok(mut g) = self.etag_cache.lock() {
                if let Some(e) = etag {
                    g.insert(url.clone(), (e, bytes.to_vec()));
                } else {
                    g.remove(&url);
                }
            }
            return Ok(bytes.to_vec());
        }
        Err(ApiError::Unauthorized)
    }

    /// Fetches authenticated response bytes with no 60s total timeout (for large downloads and exports).
    pub async fn get_bytes_unbounded(&self, path_or_rel: &str) -> Result<Vec<u8>, ApiError> {
        self.get_bytes_unbounded_with_range(path_or_rel, None).await
    }

    async fn get_bytes_unbounded_with_range(
        &self,
        path_or_rel: &str,
        range: Option<&str>,
    ) -> Result<Vec<u8>, ApiError> {
        let (url, send_auth) = self.resolve_url(path_or_rel);
        let cacheable = range.is_none();
        let cached = if cacheable { self.etag_cache.lock().ok().and_then(|g| g.get(&url).cloned()) } else { None };
        for attempt in 0..2 {
            let hdr = if send_auth { self.auth.auth_header().await? } else { None };
            let mut req = self.http_unbounded.get(&url);
            req = Self::apply_auth(req, &hdr);
            if let Some((etag, _)) = &cached {
                req = req.header("If-None-Match", etag);
            }
            let req = match range {
                Some(r) => req.header("Range", r),
                None => req,
            };
            let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            let etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(String::from);
            if status == 304 {
                if let Some((_, bytes)) = cached {
                    return Ok(bytes);
                }
                return Err(ApiError::Status(304, "Not Modified".into()));
            }
            let bytes = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
            if self.retry_401(status, attempt, send_auth, &hdr).await {
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(status_error(status, &bytes));
            }
            if cacheable && let Ok(mut g) = self.etag_cache.lock() {
                if let Some(e) = etag {
                    g.insert(url.clone(), (e, bytes.to_vec()));
                } else {
                    g.remove(&url);
                }
            }
            return Ok(bytes.to_vec());
        }
        Err(ApiError::Unauthorized)
    }

    /// Streams an authenticated GET response directly to `dest_path` with no 60s total timeout.
    pub async fn download_to_file(&self, path_or_rel: &str, dest_path: &Path) -> Result<u64, ApiError> {
        let (url, send_auth) = self.resolve_url(path_or_rel);
        for attempt in 0..2 {
            let hdr = if send_auth { self.auth.auth_header().await? } else { None };
            let req = Self::apply_auth(self.http_unbounded.get(&url), &hdr);
            let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            if self.retry_401(status, attempt, send_auth, &hdr).await {
                continue;
            }
            if !(200..300).contains(&status) {
                let body = resp.bytes().await.unwrap_or_default();
                return Err(status_error(status, &body));
            }
            if let Some(parent) = dest_path.parent()
                && !parent.as_os_str().is_empty()
            {
                tokio::fs::create_dir_all(parent).await.map_err(|e| ApiError::Network(e.to_string()))?;
            }
            let tmp_path = dest_path
                .with_extension(format!("{}.part", dest_path.extension().and_then(|e| e.to_str()).unwrap_or("tmp")));
            let mut file = tokio::fs::File::create(&tmp_path).await.map_err(|e| ApiError::Network(e.to_string()))?;
            let mut total: u64 = 0;
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = match chunk {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = tokio::fs::remove_file(&tmp_path).await;
                        return Err(ApiError::Network(e.to_string()));
                    }
                };
                if let Err(e) = file.write_all(&chunk).await {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return Err(ApiError::Network(e.to_string()));
                }
                total += chunk.len() as u64;
            }
            if let Err(e) = file.flush().await {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(ApiError::Network(e.to_string()));
            }
            drop(file);
            if let Err(e) = tokio::fs::rename(&tmp_path, dest_path).await {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(ApiError::Network(e.to_string()));
            }
            return Ok(total);
        }
        Err(ApiError::Unauthorized)
    }

    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        let bytes = self.request_bytes(Method::GET, path, None).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn get_value(&self, path: &str) -> Result<Value, ApiError> {
        self.get_json(path).await
    }

    pub async fn get_bytes(&self, path: &str) -> Result<Vec<u8>, ApiError> {
        self.request_bytes(Method::GET, path, None).await
    }

    pub async fn post_json<T: DeserializeOwned>(&self, path: &str, body: Value) -> Result<T, ApiError> {
        let bytes = self.request_bytes(Method::POST, path, Some(body)).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn post_value(&self, path: &str, body: Value) -> Result<Value, ApiError> {
        self.post_json(path, body).await
    }

    pub async fn put_value(&self, path: &str, body: Value) -> Result<Value, ApiError> {
        let bytes = self.request_bytes(Method::PUT, path, Some(body)).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn delete_value(&self, path: &str) -> Result<Value, ApiError> {
        let bytes = self.request_bytes(Method::DELETE, path, None).await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn upload_file(&self, name: &str, mut data: Vec<u8>) -> Result<UploadResponse, ApiError> {
        let encoded = url::form_urlencoded::byte_serialize(name.as_bytes()).collect::<String>();
        let url = self.url(&format!("api/upload?name={encoded}"));
        for attempt in 0..2 {
            let hdr = self.auth.auth_header().await?;
            let payload = if attempt == 0 && matches!(self.auth, AuthMode::Device(_)) {
                data.clone()
            } else {
                std::mem::take(&mut data)
            };
            let req = self.http_unbounded.post(&url).header("Content-Type", "application/octet-stream").body(payload);
            let req = Self::apply_auth(req, &hdr);
            let req = self.with_origin(req, &Method::POST);
            let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            let bytes = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
            if self.retry_401(status, attempt, true, &hdr).await {
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(status_error(status, &bytes));
            }
            return serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()));
        }
        Err(ApiError::Unauthorized)
    }

    // ---------- typed endpoints ----------

    endpoint!(get_typed me, AuthMe, "api/auth/me");

    endpoint!(get app_info, "api/app");

    pub async fn history(&self, before: Option<u64>, limit: usize) -> Result<HistoryResponse, ApiError> {
        let path = match before {
            Some(b) => format!("api/history?before={b}&limit={limit}"),
            None => format!("api/history?limit={limit}"),
        };
        self.get_json(&path).await
    }

    /// Probes `GET /api/history?limit=0` and reports whether cached events have drifted past `KEEP_CHAT`.
    pub async fn history_drift_check(&self, cached_last_id: u64) -> Result<(HistoryResponse, bool), ApiError> {
        let resp = self.history(None, 0).await?;
        let needs_reload = crate::cache::cache_needs_full_reload(cached_last_id, resp.last);
        Ok((resp, needs_reload))
    }

    pub async fn commands(&self) -> Result<Vec<SlashCommand>, ApiError> {
        let mut v = self.get_value("api/commands").await?;
        if v.is_array() {
            return serde_json::from_value(v).map_err(|e| ApiError::Decode(e.to_string()));
        }
        serde_json::from_value(v["commands"].take()).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn send(&self, req: &SendRequest) -> Result<Value, ApiError> {
        let body = serde_json::to_value(req).map_err(|e| ApiError::Decode(e.to_string()))?;
        self.post_value("api/send", body).await
    }

    endpoint!(post_empty interrupt, "api/interrupt");

    pub async fn presence(&self, view: &str, focused: bool) -> Result<Value, ApiError> {
        self.post_value("api/presence", json!({ "view": view, "focused": focused })).await
    }

    pub async fn decide_approval(
        &self,
        aid: &str,
        decision: &str,
        option: Option<&str>,
        note: Option<&str>,
    ) -> Result<Value, ApiError> {
        let mut body = json!({ "decision": decision });
        if let Some(o) = option {
            body["option"] = json!(o);
        }
        if let Some(n) = note {
            body["note"] = json!(n);
        }
        let enc = encode_path_segment(aid);
        self.post_value(&format!("api/approvals/{enc}"), body).await
    }

    pub async fn submit_secret(&self, aid: &str, value: &str) -> Result<Value, ApiError> {
        self.post_id("api/approvals", aid, "secret", json!({ "value": value })).await
    }

    endpoint!(get tasks, "api/tasks");

    pub async fn tasks_archive(&self, q: &str, limit: usize) -> Result<Value, ApiError> {
        let enc = form_enc(q);
        self.get_value(&format!("api/tasks/archive?q={enc}&limit={limit}")).await
    }

    pub async fn tick_task(&self, tid: &str, done: bool) -> Result<Value, ApiError> {
        self.post_value(&task_tick_path(tid), json!({ "done": done })).await
    }

    pub async fn workers(&self) -> Result<Vec<WorkerInfo>, ApiError> {
        let mut v = self.get_value("api/workers").await?;
        let Value::Array(arr) = v["workers"].take() else {
            return Err(ApiError::Decode("missing workers array".into()));
        };
        Ok(arr.into_iter().filter_map(|x| serde_json::from_value::<WorkerInfo>(x).ok()).collect())
    }

    pub async fn worker_history(&self, id: &str, before: Option<u64>, after: Option<u64>) -> Result<Value, ApiError> {
        self.get_value(&history_path("api/workers", id, before, after)).await
    }

    endpoint!(get_id worker_metrics, "api/workers", "metrics");

    pub async fn worker_send(
        &self,
        id: &str,
        text: Option<&str>,
        files: Option<&[String]>,
        cid: Option<&str>,
    ) -> Result<Value, ApiError> {
        let mut body = json!({});
        if let Some(t) = text {
            body["text"] = json!(t);
        }
        if let Some(f) = files {
            body["files"] = json!(f);
        }
        if let Some(c) = cid {
            body["cid"] = json!(c);
        }
        let enc = encode_path_segment(id);
        self.post_value(&format!("api/workers/{enc}/send"), body).await
    }

    endpoint!(post_id_empty worker_stop, "api/workers", "stop");

    endpoint!(post_id_empty worker_settle, "api/workers", "settle");

    endpoint!(post_id_empty worker_release, "api/workers", "release");

    endpoint!(post_id_empty worker_laptop, "api/workers", "laptop");

    endpoint!(post_id_body worker_tune, "api/workers", "tune");

    pub async fn worker_archive(&self, id: &str, archived: bool) -> Result<Value, ApiError> {
        self.post_id("api/workers", id, "archive", json!({ "archived": archived })).await
    }

    pub async fn session_detail(&self, pid: u64, from: Option<&str>) -> Result<Value, ApiError> {
        let path = match from {
            Some(f) if !f.is_empty() => format!("api/sessions/{pid}?from={}", form_enc(f)),
            _ => format!("api/sessions/{pid}"),
        };
        self.get_value(&path).await
    }

    pub async fn session_send(
        &self,
        pid: u64,
        text: Option<&str>,
        files: Option<&[String]>,
    ) -> Result<Value, ApiError> {
        let mut body = json!({});
        if let Some(t) = text {
            body["text"] = json!(t);
        }
        if let Some(f) = files {
            body["files"] = json!(f);
        }
        self.post_value(&format!("api/sessions/{pid}/send"), body).await
    }

    pub async fn session_answer(&self, pid: u64, body: Value) -> Result<Value, ApiError> {
        self.post_value(&format!("api/sessions/{pid}/answer"), body).await
    }

    /// Answers a user session's open `AskUserQuestion` by selecting a 1-based option index.
    pub async fn answer_session_option(&self, pid: u64, tool_id: &str, option_1based: i64) -> Result<Value, ApiError> {
        self.session_answer(pid, json!({ "tool_id": tool_id, "option": option_1based })).await
    }

    /// Answers a user session's open `AskUserQuestion` with custom text and optional uploaded file IDs.
    pub async fn answer_session_text(
        &self,
        pid: u64,
        tool_id: &str,
        text: &str,
        files: Option<&[String]>,
    ) -> Result<Value, ApiError> {
        let mut body = json!({ "tool_id": tool_id, "text": text });
        if let Some(f) = files
            && !f.is_empty()
        {
            body["files"] = json!(f);
        }
        self.session_answer(pid, body).await
    }

    pub async fn session_adopt(&self, pid: u64) -> Result<Value, ApiError> {
        self.post_value(&format!("api/sessions/{pid}/adopt"), json!({})).await
    }

    pub async fn session_stop(&self, pid: u64) -> Result<Value, ApiError> {
        self.post_value(&format!("api/sessions/{pid}/stop"), json!({})).await
    }

    pub async fn session_archive(&self, pid: u64, archived: bool) -> Result<Value, ApiError> {
        self.post_value(&format!("api/sessions/{pid}/archive"), json!({ "archived": archived })).await
    }

    endpoint!(get threads, "api/threads");

    pub async fn thread_start(&self, body: Value) -> Result<Value, ApiError> {
        self.post_value("api/threads", body).await
    }

    pub async fn thread_history(&self, id: &str, before: Option<u64>, after: Option<u64>) -> Result<Value, ApiError> {
        self.get_value(&history_path("api/threads", id, before, after)).await
    }

    endpoint!(post_id_body thread_send, "api/threads", "send");

    endpoint!(post_id_empty thread_stop, "api/threads", "stop");

    endpoint!(post_id_empty thread_summary, "api/threads", "summary");

    pub async fn thread_post(&self, id: &str, text: &str) -> Result<Value, ApiError> {
        self.post_id("api/threads", id, "post", json!({ "text": text })).await
    }

    pub async fn thread_seen(&self, id: &str, last: u64) -> Result<Value, ApiError> {
        self.post_id("api/threads", id, "seen", json!({ "last": last })).await
    }

    endpoint!(post_id_body thread_tune, "api/threads", "tune");

    pub async fn thread_mode(&self, id: &str, mode: &str) -> Result<Value, ApiError> {
        self.post_id("api/threads", id, "mode", json!({ "mode": mode })).await
    }

    endpoint!(post_id_empty thread_compact, "api/threads", "compact");

    endpoint!(get_id thread_metrics, "api/threads", "metrics");

    pub async fn thread_rename(&self, id: &str, name: &str) -> Result<Value, ApiError> {
        self.post_id("api/threads", id, "rename", json!({ "name": name })).await
    }

    pub async fn thread_delete(&self, id: &str) -> Result<Value, ApiError> {
        let enc = encode_path_segment(id);
        self.delete_value(&format!("api/threads/{enc}")).await
    }

    pub async fn thread_archive(&self, id: &str, archived: bool) -> Result<Value, ApiError> {
        self.post_id("api/threads", id, "archive", json!({ "archived": archived })).await
    }

    endpoint!(post_id_body thread_shikigami, "api/threads", "shikigami");

    pub async fn search(&self, q: &str, before: Option<f64>) -> Result<SearchResponse, ApiError> {
        let enc = form_enc(q);
        let path = match before {
            Some(b) => format!("api/search?q={enc}&before={b}"),
            None => format!("api/search?q={enc}"),
        };
        self.get_json(&path).await
    }

    pub async fn watches(&self) -> Result<Vec<WatchItem>, ApiError> {
        self.get_list("api/watches", "watches").await
    }

    endpoint!(get state_snapshot, "api/state");

    /// Loads watches from the declarative plugin panel, falling back to legacy `/api/watches`.
    pub async fn watches_or_panels(&self) -> Result<Vec<WatchItem>, ApiError> {
        if let Ok(panels) = self.panels().await
            && panels.iter().any(|p| p.id == "watches")
        {
            return Ok(crate::models::watches_from_panels(&panels));
        }
        self.watches().await
    }

    pub async fn panels(&self) -> Result<Vec<Panel>, ApiError> {
        let mut v = self.get_value("api/panels").await?;
        serde_json::from_value(v["panels"].take()).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn panel_action(&self, panel: &str, action: &str, body: Value) -> Result<Value, ApiError> {
        let p = encode_path_segment(panel);
        let a = encode_path_segment(action);
        self.post_value(&format!("api/panels/{p}/{a}"), body).await
    }

    endpoint!(post_id_empty watch_remove, "api/watches", "remove");

    endpoint!(get gallery, "api/gallery");

    endpoint!(get usage, "api/usage");

    endpoint!(get usage_today, "api/usage/today");

    endpoint!(get cost, "api/cost");

    endpoint!(get metrics, "api/metrics");

    pub async fn audit(&self, limit: usize) -> Result<Value, ApiError> {
        self.get_value(&format!("api/audit?limit={limit}")).await
    }

    pub async fn audit_typed(&self, limit: usize) -> Result<AuditResponse, ApiError> {
        self.get_json(&format!("api/audit?limit={limit}")).await
    }

    endpoint!(get_typed config_get_typed, ConfigResponse, "api/config");

    pub async fn put_config(&self, body: Value) -> Result<Value, ApiError> {
        self.put_value("api/config", body).await
    }

    endpoint!(get_typed theme_get, ThemeSeedRecord, "api/theme");

    pub async fn devices(&self) -> Result<Vec<DeviceInfo>, ApiError> {
        self.get_list("api/devices", "devices").await
    }

    endpoint!(post_empty device_pair, "api/devices/pair");

    endpoint!(post_id_empty device_revoke, "api/devices", "revoke");

    pub async fn secrets(&self) -> Result<Vec<SecretInfo>, ApiError> {
        self.get_list("api/secrets", "secrets").await
    }

    endpoint!(post_id_empty secret_delete, "api/secrets", "delete");

    pub async fn local_file_preview_typed(&self, path: &str) -> Result<LocalFileResponse, ApiError> {
        let enc = form_enc(path);
        self.get_json(&format!("api/local?path={enc}")).await
    }

    pub async fn local_download(&self, path: &str, dest_path: &Path) -> Result<u64, ApiError> {
        let enc = form_enc(path);
        self.download_to_file(&format!("api/local?download=1&path={enc}"), dest_path).await
    }

    pub async fn download_export(&self, dest_path: &Path) -> Result<u64, ApiError> {
        self.download_to_file("api/export", dest_path).await
    }

    pub async fn upload_bytes(&self, id: &str, range: Option<&str>) -> Result<Vec<u8>, ApiError> {
        let enc = encode_path_segment(id);
        self.get_bytes_unbounded_with_range(&format!("api/uploads/{enc}"), range).await
    }

    pub async fn upload_download(&self, id: &str, dest_path: &Path) -> Result<u64, ApiError> {
        let enc = encode_path_segment(id);
        self.download_to_file(&format!("api/uploads/{enc}?download=1"), dest_path).await
    }

    pub async fn artifact_download(&self, id: &str, name: Option<&str>, dest_path: &Path) -> Result<u64, ApiError> {
        let enc = encode_path_segment(id);
        let path = match name {
            Some(n) if !n.is_empty() => format!("api/artifacts/{enc}?download=1&name={}", form_enc(n)),
            _ => format!("api/artifacts/{enc}?download=1"),
        };
        self.download_to_file(&path, dest_path).await
    }

    endpoint!(get_typed asr_status, AsrStatus, "api/asr");

    pub async fn asr_transcribe_with_hint(
        &self,
        mut wav_bytes: Vec<u8>,
        hint: Option<&Value>,
    ) -> Result<String, ApiError> {
        let url = self.url("api/asr");
        let hint_hdr = hint.and_then(|h| serde_json::to_string(h).ok());
        for attempt in 0..2 {
            let hdr = self.auth.auth_header().await?;
            let payload = if attempt == 0 && matches!(self.auth, AuthMode::Device(_)) {
                wav_bytes.clone()
            } else {
                std::mem::take(&mut wav_bytes)
            };
            let req = self.http_unbounded.post(&url).header("Content-Type", "audio/wav").body(payload);
            let req = Self::apply_auth(req, &hdr);
            let req = self.with_origin(req, &Method::POST);
            let req = match &hint_hdr {
                Some(h) => req.header("X-Seimei-Asr", h),
                None => req,
            };
            let resp = req.send().await.map_err(|e| ApiError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            let body = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
            if self.retry_401(status, attempt, true, &hdr).await {
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(status_error(status, &body));
            }
            let v: Value = serde_json::from_slice(&body).map_err(|e| ApiError::Decode(e.to_string()))?;
            return Ok(v["text"].as_str().unwrap_or("").to_string());
        }
        Err(ApiError::Unauthorized)
    }

    pub async fn asr_edit(&self, dictated: &str, sent: &str) -> Result<Value, ApiError> {
        self.post_value("api/asr/edit", json!({ "dictated": dictated, "sent": sent })).await
    }

    endpoint!(get_typed voice_status, VoiceStatus, "api/voice");

    endpoint!(post_empty logout, "api/auth/logout");
}

fn history_path(base: &str, id: &str, before: Option<u64>, after: Option<u64>) -> String {
    let enc = encode_path_segment(id);
    match (before, after) {
        (Some(b), Some(a)) => format!("{base}/{enc}?before={b}&after={a}"),
        (Some(b), None) => format!("{base}/{enc}?before={b}"),
        (None, Some(a)) => format!("{base}/{enc}?after={a}"),
        (None, None) => format!("{base}/{enc}"),
    }
}

fn status_error(status: u16, body: &[u8]) -> ApiError {
    if status == 401 {
        return ApiError::Unauthorized;
    }
    if status == 421 {
        return ApiError::WrongHost;
    }
    if status == 404 {
        return ApiError::NotFound;
    }
    let msg = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(String::from))
        .unwrap_or_else(|| {
            let head = &body[..body.len().min(800)];
            String::from_utf8_lossy(head).chars().take(200).collect::<String>().trim().to_string()
        });
    ApiError::Status(status, msg)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    async fn spawn_one_shot_server(
        response_status: &str,
        response_body: &'static [u8],
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let status = response_status.to_string();
        let handle = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response_body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.write_all(response_body).await;
            req
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn origin_strips_subpath_and_default_ports() {
        assert_eq!(origin_for_base("https://host.example/seimei").as_deref(), Some("https://host.example"));
        assert_eq!(
            origin_for_base("https://host.example:8443/seimei/sub").as_deref(),
            Some("https://host.example:8443")
        );
        assert_eq!(origin_for_base("https://host.example:443/seimei").as_deref(), Some("https://host.example"));
        assert_eq!(origin_for_base("http://127.0.0.1:8431/app").as_deref(), Some("http://127.0.0.1:8431"));
    }

    #[test]
    fn tick_task_path_strips_hash_and_percent_encodes() {
        assert_eq!(task_tick_path("#55"), "api/tasks/55/tick");
        assert_eq!(task_tick_path("  #42 "), "api/tasks/42/tick");
        assert_eq!(task_tick_path("task with spaces/a#b"), "api/tasks/task%20with%20spaces%2Fa%23b/tick");
        assert_eq!(encode_path_segment("my secret"), "my%20secret");
    }

    #[tokio::test]
    async fn post_sends_rfc6454_origin_under_auth_none_and_subpath() {
        let (base, req_handle) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        let client = SeimeiClient::new(format!("{base}/sub/path"), AuthMode::none());
        client.tick_task("#55", true).await.expect("tick succeeds");
        let raw_req = req_handle.await.unwrap();
        assert!(raw_req.starts_with("POST /sub/path/api/tasks/55/tick HTTP/1.1"), "req was: {raw_req}");
        let lower = raw_req.to_ascii_lowercase();
        assert!(lower.contains(&format!("origin: {base}\r\n")), "expected origin {base} in:\n{raw_req}");
        assert!(!lower.contains(&format!("origin: {base}/sub")), "origin must strip subpath:\n{raw_req}");
    }

    #[tokio::test]
    async fn answer_session_option_and_text_emit_exact_server_payloads() {
        let (base, req_handle) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        let client = SeimeiClient::new(base, AuthMode::none());
        client.answer_session_option(77, "toolu_abc", 2).await.unwrap();
        let raw_req = req_handle.await.unwrap();
        assert!(raw_req.starts_with("POST /api/sessions/77/answer HTTP/1.1"), "req was: {raw_req}");
        let body: Value = serde_json::from_str(raw_req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body, json!({"tool_id": "toolu_abc", "option": 2}));

        let (base2, req_handle2) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        let client2 = SeimeiClient::new(base2, AuthMode::none());
        let files = vec!["u1".to_string()];
        client2.answer_session_text(77, "toolu_abc", "custom answer", Some(&files)).await.unwrap();
        let raw_req2 = req_handle2.await.unwrap();
        let body2: Value = serde_json::from_str(raw_req2.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body2, json!({"tool_id": "toolu_abc", "text": "custom answer", "files": ["u1"]}));
    }

    #[tokio::test]
    async fn download_to_file_and_unbounded_bytes_send_auth_cookie() {
        let payload = b"exported-bytes-12345";
        let (base, req_handle) = spawn_one_shot_server("200 OK", payload).await;
        let client = SeimeiClient::new(base, AuthMode::cookie("seimei=tok123".into()));
        let dir = std::env::temp_dir().join(format!("seimei-client-dl-test-{}", std::process::id()));
        let dest = dir.join("out.bin");
        let n = client.download_to_file("api/export", &dest).await.expect("download succeeds");
        assert_eq!(n, payload.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        let raw_req = req_handle.await.unwrap();
        assert!(raw_req.to_ascii_lowercase().contains("cookie: seimei=tok123\r\n"));
        let _ = std::fs::remove_dir_all(&dir);

        let (base2, req_handle2) = spawn_one_shot_server("200 OK", b"raw-media").await;
        let client2 = SeimeiClient::new(base2, AuthMode::cookie("seimei=tok456".into()));
        let got = client2.get_bytes_unbounded("api/files/pic.png").await.expect("get_bytes_unbounded succeeds");
        assert_eq!(got, b"raw-media");
        let raw_req2 = req_handle2.await.unwrap();
        assert!(raw_req2.to_ascii_lowercase().contains("cookie: seimei=tok456\r\n"));
    }

    #[tokio::test]
    async fn login_password_and_asr_send_subpath_stripped_origin_and_hint() {
        let (base, req_handle) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        let _client = SeimeiClient::login_password(&format!("{base}/prefix"), "secret").await.expect("login ok");
        let raw_req = req_handle.await.unwrap();
        assert!(raw_req.starts_with("POST /prefix/api/auth/password HTTP/1.1"), "req was: {raw_req}");
        let lower = raw_req.to_ascii_lowercase();
        assert!(lower.contains(&format!("origin: {base}\r\n")), "expected stripped origin:\n{raw_req}");

        let (base2, req_handle2) = spawn_one_shot_server("200 OK", br#"{"text":"hello world"}"#).await;
        let client2 = SeimeiClient::new(format!("{base2}/sub"), AuthMode::none());
        let hint = json!({"client": "desktop", "draft": "test"});
        let text = client2.asr_transcribe_with_hint(b"RIFF....".to_vec(), Some(&hint)).await.expect("asr ok");
        assert_eq!(text, "hello world");
        let raw_req2 = req_handle2.await.unwrap();
        let lower2 = raw_req2.to_ascii_lowercase();
        assert!(lower2.contains(&format!("origin: {base2}\r\n")), "expected stripped origin:\n{raw_req2}");
        assert!(lower2.contains("x-seimei-asr: "), "expected X-Seimei-Asr header:\n{raw_req2}");
    }

    #[tokio::test]
    async fn login_password_lockout_copy_matches_web() {
        let (base, _h) = spawn_one_shot_server("401 Unauthorized", br#"{"ok":false,"wait":30}"#).await;
        let err = SeimeiClient::login_password(&base, "bad").await.err().expect("must fail");
        assert_eq!(err, ApiError::Status(401, "Too many attempts. Try again in 30s.".into()));

        let (base2, _h2) = spawn_one_shot_server("401 Unauthorized", br#"{"ok":false,"wait":0}"#).await;
        let err2 = SeimeiClient::login_password(&base2, "bad").await.err().expect("must fail");
        assert_eq!(err2, ApiError::Status(401, "Wrong password.".into()));
    }

    #[tokio::test]
    async fn path_segments_use_rfc3986_percent_encoding_never_plus() {
        let seg = "my key/a#b?c%20";
        let expected = "my%20key%2Fa%23b%3Fc%2520";
        assert_eq!(encode_path_segment(seg), expected);
        assert!(!encode_path_segment(seg).contains('+'));

        let (base, h1) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        SeimeiClient::new(base, AuthMode::none()).secret_delete(seg).await.unwrap();
        let req1 = h1.await.unwrap();
        assert!(req1.starts_with(&format!("POST /api/secrets/{expected}/delete HTTP/1.1")), "got: {req1}");

        let (base2, h2) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        SeimeiClient::new(base2, AuthMode::none()).watch_remove(seg).await.unwrap();
        let req2 = h2.await.unwrap();
        assert!(req2.starts_with(&format!("POST /api/watches/{expected}/remove HTTP/1.1")), "got: {req2}");

        let (base3, h3) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        SeimeiClient::new(base3, AuthMode::none()).device_revoke(seg).await.unwrap();
        let req3 = h3.await.unwrap();
        assert!(req3.starts_with(&format!("POST /api/devices/{expected}/revoke HTTP/1.1")), "got: {req3}");
    }

    #[tokio::test]
    async fn workers_and_history_drift_check_decode_resiliently() {
        let (base, _h) =
            spawn_one_shot_server("200 OK", br#"{"workers":[{"id":"w1","name":"ok"},{"bad":true}]}"#).await;
        let workers = SeimeiClient::new(base, AuthMode::none()).workers().await.unwrap();
        assert_eq!(workers.len(), 1);
        assert_eq!(workers[0].id, "w1");

        let (base2, h2) = spawn_one_shot_server("200 OK", br#"{"events":[],"last":500}"#).await;
        let (resp, reload) = SeimeiClient::new(base2, AuthMode::none()).history_drift_check(100).await.unwrap();
        assert_eq!(resp.last, 500);
        assert!(reload);
        let req2 = h2.await.unwrap();
        assert!(req2.starts_with("GET /api/history?limit=0 HTTP/1.1"), "got: {req2}");
    }

    #[tokio::test]
    async fn send_and_thread_send_identify_desktop_client_headers() {
        let (base, h1) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        let req = SendRequest { text: Some("hello from pc".into()), cid: None, images: None, files: None, reply: None };
        SeimeiClient::new(base, AuthMode::none()).send(&req).await.unwrap();
        let raw1 = h1.await.unwrap().to_ascii_lowercase();
        assert!(raw1.contains("user-agent: seimei-desktop/"), "missing desktop user-agent:\n{raw1}");
        assert!(raw1.contains("x-seimei-client: desktop\r\n"), "missing X-Seimei-Client header:\n{raw1}");

        let (base2, h2) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        SeimeiClient::new(base2, AuthMode::none()).thread_send("t1", json!({"text": "hi thread"})).await.unwrap();
        let raw2 = h2.await.unwrap().to_ascii_lowercase();
        assert!(raw2.contains("user-agent: seimei-desktop/"), "missing desktop user-agent:\n{raw2}");
        assert!(raw2.contains("x-seimei-client: desktop\r\n"), "missing X-Seimei-Client header:\n{raw2}");
    }

    #[tokio::test]
    async fn panels_state_and_panel_action_match_v1_wire() {
        let (base, h1) = spawn_one_shot_server(
            "200 OK",
            br#"{"panels":[{"id":"watches","title":"Watches","icon":"watch","sections":[{"id":"time","title":"Timers","items":[{"id":"w1","title":"check build","subtitle":"seimei","badge":"Every 1h","active":true,"meta":{"group":"time","at":1700000000.0,"every":"1h","running":true},"actions":[{"id":"remove","label":"Remove"}]}]}]}]}"#,
        )
        .await;
        let panels = SeimeiClient::new(base, AuthMode::none()).panels().await.unwrap();
        assert_eq!(panels.len(), 1);
        assert_eq!(panels[0].id, "watches");
        let req1 = h1.await.unwrap();
        assert!(req1.starts_with("GET /api/panels HTTP/1.1"), "got: {req1}");

        let (base2, h2) = spawn_one_shot_server(
            "200 OK",
            br#"{"panels":[{"id":"watches","title":"Watches","icon":"watch","sections":[{"id":"time","title":"Timers","items":[{"id":"w1","title":"check build","meta":{"group":"time","every":"1h","running":false}}]}]}]}"#,
        )
        .await;
        let watches = SeimeiClient::new(base2, AuthMode::none()).watches_or_panels().await.unwrap();
        assert_eq!(watches.len(), 1);
        assert_eq!(watches[0].id, "w1");
        assert_eq!(watches[0].every.as_deref(), Some("1h"));
        let _ = h2.await.unwrap();

        let (base3, h3) = spawn_one_shot_server("200 OK", br#"{"ok":true}"#).await;
        SeimeiClient::new(base3, AuthMode::none())
            .panel_action("watches", "remove", json!({"id": "w1"}))
            .await
            .unwrap();
        let req3 = h3.await.unwrap();
        assert!(req3.starts_with("POST /api/panels/watches/remove HTTP/1.1"), "got: {req3}");
        assert!(req3.contains(r#"{"id":"w1"}"#), "got: {req3}");

        let (base4, h4) = spawn_one_shot_server(
            "200 OK",
            br#"{"state":{"connected":true,"busy":false},"harnesses":{"default":"claude","list":[]},"panels":[],"workers":[],"threads":{"list":[],"archived":0}}"#,
        )
        .await;
        let state = SeimeiClient::new(base4, AuthMode::none()).state_snapshot().await.unwrap();
        assert_eq!(state["state"]["connected"], true);
        let req4 = h4.await.unwrap();
        assert!(req4.starts_with("GET /api/state HTTP/1.1"), "got: {req4}");
    }

    async fn spawn_etag_server(
        body: &'static [u8],
        content_type: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let mut second_req = String::new();
            for i in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let matched = req.to_ascii_lowercase().contains("if-none-match: w/\"v1\"");
                let resp = if i == 1 && matched {
                    "HTTP/1.1 304 Not Modified\r\nETag: W/\"v1\"\r\nConnection: close\r\n\r\n".to_string()
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nETag: W/\"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                };
                let _ = sock.write_all(resp.as_bytes()).await;
                if !(i == 1 && matched) {
                    let _ = sock.write_all(body).await;
                }
                if i == 1 {
                    second_req = req;
                }
            }
            second_req
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn weak_etag_304_reuses_cached_json_and_local_bytes() {
        let (base, h1) = spawn_etag_server(br#"{"ok":true}"#, "application/json").await;
        let client = SeimeiClient::new(base, AuthMode::none());
        assert_eq!(client.state_snapshot().await.unwrap(), json!({"ok":true}));
        assert_eq!(client.state_snapshot().await.unwrap(), json!({"ok":true}));
        let req2 = h1.await.unwrap();
        assert!(req2.to_ascii_lowercase().contains("if-none-match: w/\"v1\""), "got: {req2}");

        let (base2, h2) = spawn_etag_server(b"thumb-bytes", "image/webp").await;
        let client2 = SeimeiClient::new(base2, AuthMode::none());
        let first = client2.get_bytes_unbounded("api/local?raw=1&w=thumb&path=%2Ftmp%2Fa.png").await.unwrap();
        let second = client2.get_bytes_unbounded("api/local?raw=1&w=thumb&path=%2Ftmp%2Fa.png").await.unwrap();
        assert_eq!(first, b"thumb-bytes");
        assert_eq!(second, b"thumb-bytes");
        let req2b = h2.await.unwrap();
        assert!(req2b.to_ascii_lowercase().contains("if-none-match: w/\"v1\""), "got: {req2b}");
    }
}

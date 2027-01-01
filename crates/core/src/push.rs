//! Phone notifications: approval cards waiting (withdrawn once decided) and the dispatcher's pings, which skip a phone with the app open.
use crate::util::OpenOptionsExt;
use crate::{
    auth::Auth,
    events::EventLog,
    util::{b64url, b64url_decode, chars, now, random_bytes, read_json, same, sha256_hex},
};
use http::HeaderMap;
use openssl::{
    bn::BigNumContext,
    derive::Deriver,
    ec::{EcGroup, EcKey, EcPoint, PointConversionForm},
    ecdsa::EcdsaSig,
    hash::MessageDigest,
    md::Md,
    nid::Nid,
    pkey::{Id, PKey, Private},
    pkey_ctx::PkeyCtx,
    sign::Signer,
};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc;
pub const LEVELS: [(&str, &str); 3] = [("silent", "quiet"), ("normal", "ping"), ("urgent", "urgent")];
const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const APNS_PROD: &str = "https://api.push.apple.com";
const APNS_SANDBOX: &str = "https://api.sandbox.push.apple.com";
const APNS_MAX_PAYLOAD: usize = 4096;
const APNS_JWT_TTL: f64 = 2700.0;
pub const MAX_PLAIN: usize = 3993;
pub type Data = Map<String, Value>;
const PUSH_TIMEOUT: Duration = Duration::from_secs(20);
const NTFY_TIMEOUT: Duration = Duration::from_secs(8);
/// Suppresses identical non-approval pushes fired back-to-back within this window.
const DEDUP_WINDOW: f64 = 10.0;
const MAX_VAPID_JWTS: usize = 256;
const STREAM_QUEUE: usize = 128;
fn level_channel(level: &str) -> &'static str {
    LEVELS.iter().find(|(l, _)| *l == level).map(|(_, c)| *c).unwrap_or("ping")
}
fn p256() -> EcGroup {
    EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).expect("P-256")
}
pub fn point(key: &EcKey<impl openssl::pkey::HasPublic>) -> Vec<u8> {
    let mut ctx = BigNumContext::new().expect("bn");
    key.public_key().to_bytes(&p256(), PointConversionForm::UNCOMPRESSED, &mut ctx).expect("point")
}
fn hkdf(salt: &[u8], ikm: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let mut ctx = PkeyCtx::new_id(Id::HKDF).expect("hkdf");
    ctx.derive_init().unwrap();
    ctx.set_hkdf_md(Md::sha256()).unwrap();
    ctx.set_hkdf_salt(salt).unwrap();
    ctx.set_hkdf_key(ikm).unwrap();
    ctx.add_hkdf_info(info).unwrap();
    let mut out = vec![0; len];
    ctx.derive(Some(&mut out)).unwrap();
    out
}
pub fn encrypt(
    data: &[u8],
    ua_public: &[u8],
    auth_secret: &[u8],
    as_private: Option<EcKey<Private>>,
    salt: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let as_private = as_private.unwrap_or_else(|| EcKey::generate(&p256()).expect("key"));
    let salt = salt.map(<[u8]>::to_vec).unwrap_or_else(|| random_bytes(16));
    let as_public = point(&as_private);
    let mut ctx = BigNumContext::new().expect("bn");
    let ua_point = EcPoint::from_bytes(&p256(), ua_public, &mut ctx).map_err(|_| "not a P-256 point")?;
    let ua_key = PKey::from_ec_key(EcKey::from_public_key(&p256(), &ua_point).map_err(|e| e.to_string())?).unwrap();
    let mine = PKey::from_ec_key(as_private).unwrap();
    let mut d = Deriver::new(&mine).map_err(|e| e.to_string())?;
    d.set_peer(&ua_key).map_err(|e| e.to_string())?;
    let ecdh = d.derive_to_vec().map_err(|e| e.to_string())?;
    let ikm = hkdf(auth_secret, &ecdh, &[b"WebPush: info\0", ua_public, &as_public].concat(), 32);
    let cek = hkdf(&salt, &ikm, b"Content-Encoding: aes128gcm\0", 16);
    let nonce = hkdf(&salt, &ikm, b"Content-Encoding: nonce\0", 12);
    let mut tag = [0u8; 16];
    let plain = [data, b"\x02"].concat();
    let sealed =
        openssl::symm::encrypt_aead(openssl::symm::Cipher::aes_128_gcm(), &cek, Some(&nonce), &[], &plain, &mut tag)
            .map_err(|e| e.to_string())?;
    let mut out = salt;
    out.extend(4096u32.to_be_bytes());
    out.push(as_public.len() as u8);
    out.extend(as_public);
    out.extend(sealed);
    out.extend(tag);
    Ok(out)
}
pub fn fit(data: &Data) -> Vec<u8> {
    let mut data = data.clone();
    let mut out = serde_json::to_vec(&data).unwrap();
    while out.len() > MAX_PLAIN {
        let Some(body) = data.get("body").and_then(Value::as_str).filter(|b| !b.is_empty()) else { break };
        let n = body.chars().count();
        let short = format!("{}…", chars(body, n * 4 / 5).trim_end());
        data.insert("body".into(), json!(short));
        out = serde_json::to_vec(&data).unwrap();
    }
    out
}
pub fn valid_endpoint_with(endpoint: &str, allow_loopback: bool) -> bool {
    let Ok(u) = url::Url::parse(endpoint) else { return false };
    match u.scheme() {
        "https" => u.host_str().is_some_and(|h| !h.is_empty()),
        "http" if allow_loopback => matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]" | "::1")),
        _ => false,
    }
}
pub fn valid_endpoint(endpoint: &str) -> bool {
    valid_endpoint_with(endpoint, cfg!(test))
}
pub fn secret_hash(secret: &str) -> String {
    sha256_hex(secret.as_bytes())
}

/// Whether an HTTP request originated from a desktop app or desktop web browser rather than a phone or unknown caller.
/// Unknown or missing headers default to false so tests and CLI callers keep notifications enabled.
pub fn is_pc_client(headers: &HeaderMap) -> bool {
    if let Some(client) = headers.get("x-seimei-client").and_then(|v| v.to_str().ok()).map(str::trim) {
        if client.eq_ignore_ascii_case("desktop") || client.eq_ignore_ascii_case("pc") {
            return true;
        }
        if client.eq_ignore_ascii_case("mobile")
            || client.eq_ignore_ascii_case("phone")
            || client.eq_ignore_ascii_case("ios")
            || client.eq_ignore_ascii_case("android")
        {
            return false;
        }
    }
    let Some(ua) = headers.get("user-agent").and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty())
    else {
        return false;
    };
    let lower = ua.to_ascii_lowercase();
    if lower.starts_with("seimei-desktop") {
        return true;
    }
    const MOBILE_MARKERS: &[&str] = &[
        "iphone",
        "ipad",
        "ipod",
        "android",
        "mobile",
        "seimei-ios",
        "seimei-android",
        "cfnetwork",
        "darwin",
        "okhttp",
        "dalvik",
    ];
    if MOBILE_MARKERS.iter().any(|m| lower.contains(m)) {
        return false;
    }
    lower.contains("mozilla/5.0")
        && (lower.contains("linux")
            || lower.contains("windows")
            || lower.contains("macintosh")
            || lower.contains("x11")
            || lower.contains("cros"))
}
enum JwtAlg {
    Rs256(PKey<Private>),
    Es256(EcKey<Private>),
}
struct JwtSigner {
    alg: JwtAlg,
    cache: Mutex<HashMap<String, (String, f64)>>,
}
impl JwtSigner {
    fn new(alg: JwtAlg) -> Self {
        JwtSigner { alg, cache: Mutex::new(HashMap::new()) }
    }
    fn sign(&self, header: &str, claims: Value, audience: &str, ttl: f64) -> String {
        let t = now();
        if let Some((jwt, exp)) = self.cache.lock().unwrap().get(audience)
            && t < exp - 3600.0
        {
            return jwt.clone();
        }
        let exp = t as i64 + ttl as i64;
        let (head, claims) = (b64url(header.as_bytes()), b64url(claims.to_string().as_bytes()));
        let input = format!("{head}.{claims}");
        let sig = match &self.alg {
            JwtAlg::Rs256(pk) => {
                let mut s = Signer::new(MessageDigest::sha256(), pk).expect("sign");
                s.sign_oneshot_to_vec(input.as_bytes()).expect("sign")
            }
            JwtAlg::Es256(key) => {
                let digest = openssl::sha::sha256(input.as_bytes());
                let sig = EcdsaSig::sign(&digest, key).expect("sign");
                [sig.r().to_vec_padded(32).unwrap(), sig.s().to_vec_padded(32).unwrap()].concat()
            }
        };
        let jwt = format!("{input}.{}", b64url(&sig));
        let mut cache = self.cache.lock().unwrap();
        cache.retain(|_, (_, e)| t < *e - 3600.0);
        if cache.len() >= MAX_VAPID_JWTS && !cache.contains_key(audience) {
            cache.clear();
        }
        cache.insert(audience.into(), (jwt.clone(), exp as f64));
        jwt
    }
}
fn send_result(res: Result<&'static str, String>, what: &str) -> &'static str {
    match res {
        Ok(out) => out,
        Err(e) => {
            eprintln!("WARNING seimei.push: {what}: {e}");
            "error"
        }
    }
}
pub struct Fcm {
    key_path: PathBuf,
    pub base: String,
    token: Mutex<(String, f64)>,
}
impl Fcm {
    pub fn new(key_path: PathBuf) -> Fcm {
        Fcm { key_path, base: "https://fcm.googleapis.com".into(), token: Mutex::new((String::new(), 0.0)) }
    }
    pub fn ready(&self) -> bool {
        self.key_path.exists()
    }
    async fn access(&self, key: &Value) -> Result<String, String> {
        {
            let t = self.token.lock().unwrap();
            if !t.0.is_empty() && now() < t.1 - 60.0 {
                return Ok(t.0.clone());
            }
        }
        let t = now() as i64;
        let field = |k: &str| key[k].as_str().map(String::from).ok_or(format!("the key has no {k}"));
        let token_uri = field("token_uri")?;
        let claims =
            json!({"iss": field("client_email")?, "scope": SCOPE, "aud": token_uri, "iat": t, "exp": t + 3600});
        let pk = PKey::private_key_from_pem(field("private_key")?.as_bytes()).map_err(|e| e.to_string())?;
        let assertion =
            JwtSigner::new(JwtAlg::Rs256(pk)).sign(r#"{"alg": "RS256", "typ": "JWT"}"#, claims, &token_uri, 3600.0);
        let r = crate::util::http_client()
            .post(&token_uri)
            .timeout(PUSH_TIMEOUT)
            .form(&[("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"), ("assertion", &assertion)])
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = r.status().as_u16();
        let body: Value = r.json().await.map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(format!("token: {status} {}", body["error"]));
        }
        let access = body["access_token"].as_str().ok_or("token: no access_token")?.to_string();
        *self.token.lock().unwrap() = (access.clone(), t as f64 + body["expires_in"].as_f64().unwrap_or(3600.0));
        Ok(access)
    }
    pub async fn send(&self, device_token: &str, data: &Data, ttl: u64) -> &'static str {
        let res: Result<&'static str, String> = async {
            let key = read_json(&self.key_path).ok_or("no service account key")?;
            let access = self.access(&key).await?;
            let msg = json!({"message": {"token": device_token, "data": data, "android": {"priority": "high", "ttl": format!("{ttl}s"), "collapse_key": data["tag"]}}});
            let url = format!("{}/v1/projects/{}/messages:send", self.base, key["project_id"].as_str().unwrap_or(""));
            let r = crate::util::http_client()
                .post(url)
                .timeout(PUSH_TIMEOUT)
                .json(&msg)
                .bearer_auth(access)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = r.status().as_u16();
            if status == 200 {
                return Ok("ok");
            }
            let body = r.text().await.unwrap_or_default();
            if status == 404 || body.contains("UNREGISTERED") {
                return Ok("gone");
            }
            Err(format!("{status} {}", chars(&body, 300)))
        }
        .await;
        send_result(res, "fcm send")
    }
}
struct ApnsConfig {
    key_id: String,
    team_id: String,
    bundle_id: String,
    key: EcKey<Private>,
}
/// Apple Push Notification service (HTTP/2 with ES256 provider JWT).
pub struct Apns {
    key_path: PathBuf,
    pub base_prod: String,
    pub base_sandbox: String,
    token: Mutex<(String, f64)>,
}
impl Apns {
    pub fn new(key_path: PathBuf) -> Apns {
        Apns {
            key_path,
            base_prod: APNS_PROD.into(),
            base_sandbox: APNS_SANDBOX.into(),
            token: Mutex::new((String::new(), 0.0)),
        }
    }
    pub fn ready(&self) -> bool {
        self.key_path.exists()
    }
    pub fn valid_token(token: &str) -> bool {
        (32..=512).contains(&token.len())
            && token.len().is_multiple_of(2)
            && token.bytes().all(|b| b.is_ascii_hexdigit())
    }
    fn load_config(&self) -> Result<ApnsConfig, String> {
        let cfg = read_json(&self.key_path).ok_or("no apns config")?;
        let field = |k: &str| {
            cfg[k]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .ok_or_else(|| format!("apns config has no {k}"))
        };
        let (key_id, team_id, bundle_id) = (field("key_id")?, field("team_id")?, field("bundle_id")?);
        let pem = if let Some(inline) = cfg["private_key"].as_str().filter(|s| !s.trim().is_empty()) {
            inline.as_bytes().to_vec()
        } else {
            let raw_path = field("key_path")?;
            let expanded = PathBuf::from(crate::paths::expand(&raw_path));
            let path = if expanded.is_absolute() {
                expanded
            } else {
                self.key_path.parent().unwrap_or_else(|| std::path::Path::new(".")).join(expanded)
            };
            std::fs::read(&path).map_err(|e| format!("read apns key {}: {e}", path.display()))?
        };
        let key = PKey::private_key_from_pem(&pem)
            .and_then(|pk| pk.ec_key())
            .map_err(|e| format!("parse apns p8 key: {e}"))?;
        Ok(ApnsConfig { key_id, team_id, bundle_id, key })
    }
    pub fn jwt(&self) -> Result<String, String> {
        let cfg = self.load_config()?;
        self.jwt_for(&cfg)
    }
    fn jwt_for(&self, cfg: &ApnsConfig) -> Result<String, String> {
        let t = now();
        {
            let cached = self.token.lock().unwrap();
            if !cached.0.is_empty() && t - cached.1 < APNS_JWT_TTL {
                return Ok(cached.0.clone());
            }
        }
        let iat = t as i64;
        let head = b64url(json!({"alg": "ES256", "kid": cfg.key_id}).to_string().as_bytes());
        let claims = b64url(json!({"iss": cfg.team_id, "iat": iat}).to_string().as_bytes());
        let input = format!("{head}.{claims}");
        let digest = openssl::sha::sha256(input.as_bytes());
        let sig = EcdsaSig::sign(&digest, &cfg.key).map_err(|e| format!("sign apns jwt: {e}"))?;
        let raw_sig = [sig.r().to_vec_padded(32).unwrap(), sig.s().to_vec_padded(32).unwrap()].concat();
        let jwt = format!("{input}.{}", b64url(&raw_sig));
        *self.token.lock().unwrap() = (jwt.clone(), t);
        Ok(jwt)
    }
    pub fn payload(data: &Data) -> Value {
        let str_field = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
        let is_cancel = str_field("cancel") == "1";
        let mut out = Map::new();
        for (k, v) in data {
            if k == "aps" {
                continue;
            }
            let s = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            out.insert(k.clone(), Value::String(s));
        }
        if is_cancel {
            out.insert("aps".into(), json!({"content-available": 1}));
            return Value::Object(out);
        }
        let kind = str_field("kind");
        let tag = str_field("tag");
        let aid = str_field("aid");
        let always = str_field("always");
        let alert_on = str_field("alert") == "1";
        let plain = str_field("plain") == "1";
        let test = str_field("test") == "1";
        let title = str_field("title");
        let mut body = str_field("body").to_string();
        let thread_id = {
            let g = str_field("group");
            if !g.is_empty() { g } else { tag }
        };
        let level = if matches!(kind, "approval" | "urgent") {
            "time-sensitive"
        } else if kind == "quiet" || !alert_on {
            "passive"
        } else {
            "active"
        };
        let category = if !aid.is_empty() {
            Some(if !always.is_empty() { "approval_always" } else { "approval" })
        } else if !plain
            && !test
            && (tag == "reply" || tag.starts_with("thread:") || matches!(kind, "ping" | "urgent" | "quiet"))
        {
            Some("reply")
        } else {
            None
        };
        let build = |out: &Map<String, Value>, body: &str| {
            let mut aps = Map::new();
            aps.insert("alert".into(), json!({"title": title, "body": body}));
            if !thread_id.is_empty() {
                aps.insert("thread-id".into(), json!(thread_id));
            }
            if let Some(cat) = category {
                aps.insert("category".into(), json!(cat));
            }
            if alert_on {
                aps.insert("sound".into(), json!("default"));
            }
            aps.insert("interruption-level".into(), json!(level));
            let mut full = out.clone();
            if full.contains_key("body") {
                full.insert("body".into(), json!(body));
            }
            full.insert("aps".into(), Value::Object(aps));
            Value::Object(full)
        };
        let mut payload = build(&out, &body);
        while serde_json::to_vec(&payload).map_or(0, |v| v.len()) > APNS_MAX_PAYLOAD && !body.is_empty() {
            let n = body.chars().count();
            if n <= 1 {
                body.clear();
            } else {
                body = format!("{}…", chars(&body, n * 4 / 5).trim_end());
            }
            payload = build(&out, &body);
        }
        payload
    }
    pub async fn send(&self, device_token: &str, sandbox: bool, data: &Data, ttl: u64) -> &'static str {
        let res: Result<&'static str, String> = async {
            if !Self::valid_token(device_token) {
                return Ok("gone");
            }
            let cfg = self.load_config()?;
            let jwt = self.jwt_for(&cfg)?;
            let payload = Self::payload(data);
            let is_cancel = data.get("cancel").and_then(Value::as_str) == Some("1");
            let base = if sandbox { &self.base_sandbox } else { &self.base_prod };
            let url = format!("{base}/3/device/{device_token}");
            let exp = if ttl == 0 { 0 } else { now() as u64 + ttl };
            let mut req = crate::util::http_client()
                .post(&url)
                .timeout(PUSH_TIMEOUT)
                .header("authorization", format!("bearer {jwt}"))
                .header("apns-topic", &cfg.bundle_id)
                .header("apns-push-type", if is_cancel { "background" } else { "alert" })
                .header("apns-priority", if is_cancel { "5" } else { "10" })
                .header("apns-expiration", exp.to_string())
                .json(&payload);
            if let Some(tag) = data.get("tag").and_then(Value::as_str).filter(|t| !t.is_empty() && t.len() <= 64) {
                req = req.header("apns-collapse-id", tag);
            }
            let r = req.send().await.map_err(|e| e.to_string())?;
            let status = r.status().as_u16();
            if status == 200 {
                return Ok("ok");
            }
            let body = r.text().await.unwrap_or_default();
            if status == 410
                || (status == 400
                    && (body.contains("BadDeviceToken")
                        || body.contains("DeviceTokenNotForTopic")
                        || body.contains("Unregistered")))
            {
                return Ok("gone");
            }
            Err(format!("{status} {}", chars(&body, 300)))
        }
        .await;
        send_result(res, "apns send")
    }
}
fn default_apns_path(fcm_key: &std::path::Path) -> PathBuf {
    if fcm_key.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) == Some("firebase")
        && let Some(root) = fcm_key.parent().and_then(|p| p.parent())
    {
        return root.join("apns/config.json");
    }
    fcm_key.with_file_name("apns.json")
}
pub struct WebPush {
    key_path: PathBuf,
    contact: String,
    key: Mutex<Option<EcKey<Private>>>,
    signer: Mutex<Option<JwtSigner>>,
    allow_loopback: bool,
}
impl WebPush {
    pub fn new(key_path: PathBuf, contact: &str) -> WebPush {
        let contact = if contact.starts_with("https:") || contact.starts_with("mailto:") {
            contact.to_string()
        } else {
            "mailto:seimei@localhost".into()
        };
        WebPush { key_path, contact, key: Mutex::new(None), signer: Mutex::new(None), allow_loopback: false }
    }
    pub fn allow_loopback(mut self) -> WebPush {
        self.allow_loopback = true;
        self
    }
    pub fn valid_endpoint(&self, endpoint: &str) -> bool {
        valid_endpoint_with(endpoint, self.allow_loopback)
    }
    pub fn key(&self) -> EcKey<Private> {
        let mut k = self.key.lock().unwrap();
        if k.is_none() {
            let pem = std::fs::read(&self.key_path).ok();
            let loaded =
                pem.as_deref().and_then(|pem| PKey::private_key_from_pem(pem).ok()).and_then(|p| p.ec_key().ok());
            if pem.is_some() && loaded.is_none() {
                eprintln!("seimei: {} does not parse; kept as .bad, and a new key is made", self.key_path.display());
                let _ = std::fs::rename(&self.key_path, self.key_path.with_extension("pem.bad"));
            }
            *k = Some(loaded.unwrap_or_else(|| {
                let fresh = EcKey::generate(&p256()).expect("key");
                let pem = PKey::from_ec_key(fresh.clone()).unwrap().private_key_to_pem_pkcs8().unwrap();
                if let Some(dir) = self.key_path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Ok(mut f) =
                    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&self.key_path)
                {
                    let _ = f.write_all(&pem);
                }
                fresh
            }));
        }
        k.clone().unwrap()
    }
    pub fn public(&self) -> String {
        b64url(&point(&self.key()))
    }
    fn jwt(&self, audience: &str) -> String {
        let mut s = self.signer.lock().unwrap();
        let signer = s.get_or_insert_with(|| JwtSigner::new(JwtAlg::Es256(self.key())));
        let t = now() as i64;
        let claims = json!({"aud": audience, "exp": t + 12 * 3600, "sub": self.contact});
        signer.sign(r#"{"typ": "JWT", "alg": "ES256"}"#, claims, audience, 12.0 * 3600.0)
    }
    pub async fn send(&self, sub: &Value, data: &Data, ttl: u64) -> &'static str {
        let res: Result<&'static str, String> = async {
            let field = |k: &str| sub[k].as_str().ok_or(format!("no {k}"));
            let endpoint = field("up")?;
            if !self.valid_endpoint(endpoint) {
                return Err("push endpoint is not allowed".into());
            }
            let body = encrypt(
                &fit(data),
                &b64url_decode(field("p256dh")?).ok_or("p256dh")?,
                &b64url_decode(field("auth")?).ok_or("auth")?,
                None,
                None,
            )?;
            let u = url::Url::parse(endpoint).map_err(|e| e.to_string())?;
            let host = u.host_str().ok_or("no host")?.trim_matches(['[', ']']).to_string();
            let port = u.port_or_known_default().unwrap_or(443);
            let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
                .await
                .map_err(|e| format!("resolve {host}: {e}"))?
                .collect();
            if addrs.is_empty() {
                return Err(format!("{host} did not resolve"));
            }
            if !self.allow_loopback && addrs.iter().any(|a| crate::util::private_ip(a.ip())) {
                return Err(format!("push endpoint {host} resolves to a private or loopback address"));
            }
            let mut builder =
                reqwest::Client::builder().timeout(PUSH_TIMEOUT).redirect(reqwest::redirect::Policy::none());
            if host.parse::<std::net::IpAddr>().is_err() {
                builder = builder.resolve_to_addrs(&host, &addrs);
            }
            let client = builder.build().map_err(|e| e.to_string())?;
            let audience = u.origin().ascii_serialization();
            let urgent = matches!(data.get("kind").and_then(Value::as_str), Some("approval" | "urgent"));
            let tag = data.get("tag").and_then(Value::as_str).unwrap_or("");
            let topic: String = b64url(&openssl::sha::sha256(tag.as_bytes())).chars().take(32).collect();
            let r = client
                .post(endpoint)
                .timeout(PUSH_TIMEOUT)
                .header("Content-Encoding", "aes128gcm")
                .header("Content-Type", "application/octet-stream")
                .header("TTL", ttl.to_string())
                .header("Urgency", if urgent { "high" } else { "normal" })
                .header("Topic", topic)
                .header("Authorization", format!("vapid t={}, k={}", self.jwt(&audience), self.public()))
                .body(body)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            match r.status().as_u16() {
                200 | 201 | 202 | 204 => Ok("ok"),
                404 | 410 => Ok("gone"),
                s => Err(format!("{s} {}", chars(&r.text().await.unwrap_or_default(), 300))),
            }
        }
        .await;
        send_result(res, "web push")
    }
}

/// `[ntfy]` in config.toml.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NtfyConfig {
    pub url: String,
    pub topic: String,
    pub token_file: Option<PathBuf>,
    pub click_url: Option<String>,
    pub enabled: bool,
}

impl NtfyConfig {
    /// Parses `[ntfy]` from config.toml; `default_click_url` is `[server] origin` when configured.
    pub fn from_toml(t: Option<&toml::Value>, default_click_url: Option<&str>) -> Result<Option<NtfyConfig>, String> {
        let Some(t) = t else { return Ok(None) };
        let enabled = t.get("enabled").and_then(|v| v.as_bool());
        if enabled == Some(false) {
            return Ok(None);
        }
        let s = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
        let raw_url = s("url");
        let raw_topic = s("topic").trim_matches('/');
        if raw_url.is_empty() && raw_topic.is_empty() && enabled.is_none() {
            return Ok(None);
        }
        if raw_url.is_empty() {
            return Err("[ntfy] url is required when ntfy is enabled".into());
        }
        if raw_topic.is_empty() {
            return Err("[ntfy] topic is required when ntfy is enabled".into());
        }
        let url = validate_http_url(raw_url).ok_or("[ntfy] url must be an http:// or https:// address")?;
        if raw_topic.contains('/')
            || raw_topic.chars().any(|c| c.is_whitespace() || c.is_control() || c == '?' || c == '#')
        {
            return Err("[ntfy] topic must be a single path segment without spaces or query characters".into());
        }
        let token_file =
            Some(s("token_file")).filter(|p| !p.is_empty()).map(|p| PathBuf::from(crate::paths::expand(p)));
        let click_url = match t.get("click_url").and_then(|v| v.as_str()) {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(
                        validate_click_url(trimmed)
                            .ok_or("[ntfy] click_url must be an http://, https://, or custom app:// URL")?,
                    )
                }
            }
            None => default_click_url.and_then(|u| validate_click_url(u.trim())),
        };
        Ok(Some(NtfyConfig {
            url: url.trim_end_matches('/').to_string(),
            topic: raw_topic.to_string(),
            token_file,
            click_url,
            enabled: true,
        }))
    }
}

/// The fields sent to an ntfy server for one notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NtfyMessage {
    pub endpoint: String,
    pub title: String,
    pub title_header: String,
    pub body: String,
    pub priority: u8,
    pub tags: String,
    pub click: Option<String>,
}

/// Outbound notifications to an ntfy topic over HTTP, for devices without a push registration.
pub struct Ntfy {
    config: Option<NtfyConfig>,
}

impl Ntfy {
    pub fn disabled() -> Ntfy {
        Ntfy { config: None }
    }

    pub fn new(config: NtfyConfig) -> Ntfy {
        if config.enabled
            && let Some(path) = &config.token_file
        {
            check_token_perms(path);
        }
        Ntfy { config: Some(config) }
    }

    pub fn from_toml(t: Option<&toml::Value>, default_click_url: Option<&str>) -> Ntfy {
        match NtfyConfig::from_toml(t, default_click_url) {
            Ok(Some(cfg)) => Ntfy::new(cfg),
            Ok(None) => Ntfy::disabled(),
            Err(e) => {
                eprintln!("WARNING seimei.push: {e}; ntfy disabled");
                Ntfy::disabled()
            }
        }
    }

    pub fn ready(&self) -> bool {
        self.config.as_ref().is_some_and(|c| c.enabled && !c.url.is_empty() && !c.topic.is_empty())
    }

    pub fn config(&self) -> Option<&NtfyConfig> {
        self.config.as_ref()
    }

    /// Maps a push payload to ntfy headers and body; returns None when disabled or for cancel take-backs.
    pub fn build_message(&self, data: &Data, brand: &str) -> Option<NtfyMessage> {
        let cfg = self.config.as_ref().filter(|c| c.enabled && !c.url.is_empty() && !c.topic.is_empty())?;
        if data.contains_key("cancel") {
            return None;
        }
        let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
        let brand = crate::brand::normalize(Some(brand));
        let raw_title = single_line(s("title").trim());
        let raw_body = s("body").trim();
        // ntfy replaces an empty HTTP body with "triggered", so a title-only ping moves the title into the body.
        let (title, body) = if raw_body.is_empty() {
            let body_text = if raw_title.is_empty() { brand.clone() } else { chars(&raw_title, 3000) };
            (brand, body_text)
        } else {
            let t = if raw_title.is_empty() {
                brand
            } else if contains_brand(&raw_title, &brand) {
                chars(&raw_title, 120)
            } else {
                chars(&format!("{brand}: {raw_title}"), 120)
            };
            (t, chars(raw_body, 3000))
        };
        let title_header = encode_header_utf8(&title);
        let click = cfg.click_url.as_deref().map(|base| ntfy_click_url(base, data));
        Some(NtfyMessage {
            endpoint: format!("{}/{}", cfg.url.trim_end_matches('/'), cfg.topic),
            title,
            title_header,
            body,
            priority: ntfy_priority(data),
            tags: ntfy_tags(data).into(),
            click,
        })
    }

    /// "ok" when ntfy accepted the notification, or "error".
    pub async fn send(&self, data: &Data, brand: &str) -> &'static str {
        let Some(cfg) = self.config.as_ref().filter(|c| c.enabled) else {
            return "error";
        };
        let Some(msg) = self.build_message(data, brand) else {
            return "ok";
        };
        let res = async {
            let mut req = crate::util::http_client()
                .post(&msg.endpoint)
                .timeout(NTFY_TIMEOUT)
                .header("Content-Type", "text/plain; charset=utf-8")
                .header("Title", &msg.title_header)
                .header("Priority", msg.priority.to_string())
                .header("Tags", &msg.tags);
            if let Some(click) = &msg.click {
                req = req.header("Click", click);
            }
            if let Some(path) = &cfg.token_file {
                let token = read_ntfy_token(path)?;
                req = req.bearer_auth(token);
            }
            // Strip the URL from transport errors so a secret topic name is never written to logs.
            let r = req.body(msg.body).send().await.map_err(|e| e.without_url().to_string())?;
            let status = r.status().as_u16();
            if (200..300).contains(&status) {
                return Ok("ok");
            }
            let body = r.text().await.unwrap_or_default();
            Err(format!("{status} {}", chars(&body, 300)))
        }
        .await;
        res.unwrap_or_else(|e: String| {
            eprintln!("WARNING seimei.push: ntfy send: {e}");
            "error"
        })
    }
}

/// Maps seimei notification kinds and alert flags to ntfy priorities (2 low, 3 default, 4 high).
pub fn ntfy_priority(data: &Data) -> u8 {
    let kind = data.get("kind").and_then(Value::as_str).unwrap_or("");
    match kind {
        "approval" | "urgent" => 4,
        "quiet" => 2,
        _ if is_zero(data.get("alert")) => 2,
        _ => 3,
    }
}

/// Maps seimei notification kinds to ntfy tag shortcodes.
pub fn ntfy_tags(data: &Data) -> &'static str {
    let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("");
    if is_one(data.get("test")) {
        return "white_check_mark,test";
    }
    match s("kind") {
        "approval" if !s("aid").is_empty() => "bell,approval",
        "approval" => "question,approval",
        "urgent" => "warning,urgent",
        "quiet" => "no_bell",
        _ if s("tag") == "reply" || s("tag").starts_with("thread:") => "speech_balloon",
        _ => "bell",
    }
}

fn is_zero(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::String(s)) if s == "0") || matches!(v, Some(Value::Number(n)) if n.as_i64() == Some(0))
}

fn is_one(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::String(s)) if s == "1") || matches!(v, Some(Value::Number(n)) if n.as_i64() == Some(1))
}

const DISALLOWED_CLICK_SCHEMES: &[&str] =
    &["javascript", "data", "file", "vbscript", "blob", "about", "mailto", "tel", "sms", "ftp", "ws", "wss"];

fn validate_http_url(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.chars().any(|c| c.is_control()) {
        return None;
    }
    let u = url::Url::parse(raw).ok()?;
    if matches!(u.scheme(), "http" | "https") && u.host().is_some() { Some(raw.to_string()) } else { None }
}

/// Validates `[ntfy] click_url`: allows `http://`, `https://`, and safe custom app deep-link schemes like `seimei://`.
fn validate_click_url(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let u = url::Url::parse(raw).ok()?;
    let scheme = u.scheme();
    if matches!(scheme, "http" | "https") {
        return u.host().is_some().then(|| raw.to_string());
    }
    if DISALLOWED_CLICK_SCHEMES.contains(&scheme) {
        return None;
    }
    // Custom app deep links must use authority syntax (e.g. `seimei://chat` or `seimei://`).
    let prefix = format!("{scheme}://");
    let bytes = raw.as_bytes();
    (bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes()))
        .then(|| raw.to_string())
}

/// Builds the per-notification ntfy Click URL, targeting a project thread when present.
fn ntfy_click_url(base: &str, data: &Data) -> String {
    let thread = data.get("thread").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let tab = data.get("tab").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let Ok(mut u) = url::Url::parse(base) else { return base.to_string() };
    let scheme = u.scheme();
    if scheme.eq_ignore_ascii_case("seimei") {
        if u.query().is_some() || u.fragment().is_some() {
            return base.to_string();
        }
        let host = u.host_str().unwrap_or("");
        if let Some(tid) = thread {
            if host.is_empty() || host.eq_ignore_ascii_case("chat") {
                let mut target = url::Url::parse("seimei://chat").expect("valid seimei url");
                target.query_pairs_mut().append_pair("thread", tid);
                return target.into();
            }
            return base.to_string();
        }
        if host.is_empty() {
            return if tab == Some("agents") { "seimei://agents".into() } else { "seimei://chat".into() };
        }
        return base.to_string();
    }
    if matches!(scheme, "http" | "https")
        && let Some(tid) = thread
        && u.fragment().is_none()
    {
        let encoded: String = url::form_urlencoded::byte_serialize(tid.as_bytes()).collect();
        u.set_fragment(Some(&format!("thread={encoded}")));
        return u.into();
    }
    base.to_string()
}

fn single_line(s: &str) -> String {
    s.chars().map(|c| if c == '\r' || c == '\n' { ' ' } else { c }).collect()
}

fn contains_brand(title: &str, brand: &str) -> bool {
    title.to_lowercase().contains(&brand.to_lowercase())
}

/// Encodes non-ASCII titles as RFC 2047 UTF-8 Base64 so HTTP header values stay valid ASCII.
fn encode_header_utf8(s: &str) -> String {
    let clean = single_line(s);
    if clean.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
        clean
    } else {
        use base64::Engine;
        format!("=?utf-8?B?{}?=", base64::engine::general_purpose::STANDARD.encode(clean.as_bytes()))
    }
}

fn check_token_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path)
            && meta.permissions().mode() & 0o077 != 0
        {
            eprintln!(
                "WARNING seimei.push: ntfy token_file {} is readable by others; chmod 600 recommended",
                path.display()
            );
        }
    }
}

/// Reads and trims a Bearer token from disk without exposing the secret in error messages.
fn read_ntfy_token(path: &Path) -> Result<String, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("token_file {}: {e}", path.display()))?;
    let tok = raw.trim().to_string();
    if tok.is_empty() {
        return Err(format!("token_file {} is empty", path.display()));
    }
    if tok.bytes().any(|b| !(0x21..=0x7E).contains(&b)) {
        return Err(format!("token_file {} contains invalid header characters", path.display()));
    }
    Ok(tok)
}

struct LiveSet<T> {
    next: u64,
    live: HashMap<String, Vec<(u64, T)>>,
    left: HashMap<String, f64>,
}
impl<T> Default for LiveSet<T> {
    fn default() -> Self {
        LiveSet { next: 0, live: HashMap::new(), left: HashMap::new() }
    }
}
impl<T> LiveSet<T> {
    fn add(&mut self, dev: &str, item: T) -> u64 {
        self.next += 1;
        let id = self.next;
        self.live.entry(dev.into()).or_default().push((id, item));
        id
    }
    fn remove(&mut self, dev: &str, id: u64) -> bool {
        let Some(v) = self.live.get_mut(dev) else { return false };
        let Some(i) = v.iter().position(|(x, _)| *x == id) else { return false };
        v.remove(i);
        if v.is_empty() {
            self.left.insert(dev.into(), now());
        }
        true
    }
    fn devices(&self) -> Vec<String> {
        self.live.iter().filter(|(_, v)| !v.is_empty()).map(|(d, _)| d.clone()).collect()
    }
}
#[derive(Default)]
pub struct Stream {
    inner: Mutex<StreamInner>,
}
#[derive(Default)]
struct StreamInner {
    live: LiveSet<mpsc::Sender<String>>,
    waiting: HashMap<String, Vec<(String, f64, Data)>>,
}
impl Stream {
    pub fn connect(&self, dev: &str) -> (u64, mpsc::Receiver<String>) {
        let mut g = self.inner.lock().unwrap();
        let (tx, rx) = mpsc::channel(STREAM_QUEUE);
        let t = now();
        for (_, exp, data) in g.waiting.remove(dev).unwrap_or_default() {
            if exp > t {
                let _ = tx.try_send(Value::Object(data).to_string());
            }
        }
        let id = g.live.add(dev, tx);
        (id, rx)
    }
    pub fn disconnect(&self, dev: &str, id: u64) {
        self.inner.lock().unwrap().live.remove(dev, id);
    }
    pub fn send(&self, dev: &str, data: &Data, ttl: u64) -> &'static str {
        let mut g = self.inner.lock().unwrap();
        let live = g.live.live.get_mut(dev).filter(|s| !s.is_empty());
        match live {
            Some(socks) => {
                let text = Value::Object(data.clone()).to_string();
                socks.retain(|(_, tx)| tx.try_send(text.clone()).is_ok());
            }
            None => {
                let tag = data.get("tag").and_then(Value::as_str).unwrap_or("").to_string();
                let w = g.waiting.entry(dev.into()).or_default();
                let t0 = now();
                w.retain(|(t, exp, _)| *t != tag && *exp > t0);
                w.push((tag, now() + ttl as f64, data.clone()));
            }
        }
        "ok"
    }
    pub fn drop_device(&self, dev: &str) {
        let mut g = self.inner.lock().unwrap();
        g.waiting.remove(dev);
        g.live.live.remove(dev);
    }
    pub fn close_all(&self) {
        self.inner.lock().unwrap().live.live.clear();
    }
    pub fn live_devices(&self) -> Vec<String> {
        self.inner.lock().unwrap().live.devices()
    }
    #[cfg(test)]
    pub fn waiting(&self, dev: &str) -> Vec<String> {
        self.inner
            .lock()
            .unwrap()
            .waiting
            .get(dev)
            .map(|w| w.iter().map(|(t, _, _)| t.clone()).collect())
            .unwrap_or_default()
    }
}
pub type Alive = Box<dyn Fn() -> bool + Send + Sync>;
pub struct Push {
    events: Arc<EventLog>,
    auth: Option<Arc<Auth>>,
    brand: String,
    pub fcm: Fcm,
    pub apns: Apns,
    pub webpush: WebPush,
    pub ntfy: Ntfy,
    pub stream: Stream,
    hooks: std::sync::OnceLock<Arc<crate::hooks::HookDispatcher>>,
    st: Mutex<State>,
    session_wake: tokio::sync::Notify,
}
#[derive(Default)]
struct State {
    live: LiveSet<Alive>,
    view: HashMap<String, String>,
    unfocused: HashSet<String>,
    no_auth_view: Option<String>,
    approvals: Vec<(String, Value)>,
    shown_approvals: Vec<String>,
    last_reply: Option<i64>,
    pings: HashMap<String, Vec<(String, String)>>,
    keyed: HashMap<String, u32>,
    /// Project threads that already sent a push during their current user turn.
    thread_pushed_turn: HashSet<String>,
    /// Whether the active Main turn originated from a PC client.
    main_turn_from_pc: bool,
    /// Project threads whose active turn originated from a PC client.
    thread_turn_from_pc: HashSet<String>,
    /// Recent non-approval push fingerprints -> timestamp, to drop back-to-back duplicates.
    recent_pushes: HashMap<(String, String, String, String), f64>,
}
impl State {
    fn is_open(&mut self, dev: &str) -> bool {
        let Some(streams) = self.live.live.get_mut(dev) else { return false };
        let had = !streams.is_empty();
        streams.retain(|(_, alive)| alive());
        if had && streams.is_empty() {
            self.live.left.insert(dev.into(), now());
        }
        !streams.is_empty() && !self.unfocused.contains(dev) && self.view.get(dev).is_none_or(|v| v != "hidden")
    }
    fn on_chat(&mut self, dev: &str) -> bool {
        self.is_open(dev) && self.view.get(dev).map(String::as_str).unwrap_or("chat") == "chat"
    }
    fn any_open(&mut self) -> bool {
        let devs: Vec<String> = self.live.live.keys().cloned().collect();
        devs.iter().any(|d| self.is_open(d))
    }
    fn any_on_chat(&mut self) -> bool {
        let devs: Vec<String> = self.live.live.keys().cloned().collect();
        devs.iter().any(|d| self.on_chat(d))
    }
}
#[derive(Clone, Copy)]
enum Only {
    Closed,
    OffChat,
    All,
}
impl Push {
    pub fn new(events: Arc<EventLog>, auth: Option<Arc<Auth>>, fcm: Fcm, webpush: WebPush) -> Arc<Push> {
        Self::with_ntfy(events, auth, fcm, webpush, Ntfy::disabled(), crate::brand::DEFAULT)
    }
    pub fn with_brand(
        events: Arc<EventLog>,
        auth: Option<Arc<Auth>>,
        fcm: Fcm,
        webpush: WebPush,
        brand: &str,
    ) -> Arc<Push> {
        let apns = Apns::new(default_apns_path(&fcm.key_path));
        Self::with_apns(events, auth, fcm, webpush, apns, brand)
    }
    pub fn with_apns(
        events: Arc<EventLog>,
        auth: Option<Arc<Auth>>,
        fcm: Fcm,
        webpush: WebPush,
        apns: Apns,
        brand: &str,
    ) -> Arc<Push> {
        Self::with_transports(events, auth, fcm, apns, webpush, Ntfy::disabled(), brand)
    }
    pub fn with_ntfy(
        events: Arc<EventLog>,
        auth: Option<Arc<Auth>>,
        fcm: Fcm,
        webpush: WebPush,
        ntfy: Ntfy,
        brand: &str,
    ) -> Arc<Push> {
        let apns = Apns::new(default_apns_path(&fcm.key_path));
        Self::with_transports(events, auth, fcm, apns, webpush, ntfy, brand)
    }
    fn with_transports(
        events: Arc<EventLog>,
        auth: Option<Arc<Auth>>,
        fcm: Fcm,
        apns: Apns,
        webpush: WebPush,
        ntfy: Ntfy,
        brand: &str,
    ) -> Arc<Push> {
        Arc::new(Push {
            events,
            auth,
            brand: crate::brand::normalize(Some(brand)),
            fcm,
            apns,
            webpush,
            ntfy,
            stream: Stream::default(),
            hooks: std::sync::OnceLock::new(),
            st: Mutex::default(),
            session_wake: tokio::sync::Notify::new(),
        })
    }
    pub fn set_hooks(&self, hooks: Arc<crate::hooks::HookDispatcher>) {
        let _ = self.hooks.set(hooks);
    }
    pub fn brand(&self) -> &str {
        &self.brand
    }
    pub fn opened(&self, dev: Option<&str>, alive: Alive) -> u64 {
        let mut s = self.st.lock().unwrap();
        match dev {
            Some(d) => {
                let id = s.live.add(d, alive);
                s.view.remove(d);
                s.unfocused.remove(d);
                s.pings.clear();
                s.keyed.clear();
                id
            }
            None => {
                s.live.next += 1;
                s.live.next
            }
        }
    }
    pub fn closed(&self, dev: Option<&str>, id: u64) {
        let Some(d) = dev else { return };
        self.st.lock().unwrap().live.remove(d, id);
    }
    pub fn shows(&self, dev: Option<&str>, view: &str) {
        let mut s = self.st.lock().unwrap();
        if let Some(d) = dev {
            s.view.insert(d.into(), view.into());
        } else {
            s.no_auth_view = Some(view.into());
        }
        drop(s);
        if view == "session" {
            self.session_wake.notify_waiters();
        }
    }
    /// Whether a device's window is focused: an unfocused desktop or browser window counts as away for pushes.
    pub fn set_focused(&self, dev: Option<&str>, focused: bool) {
        let Some(d) = dev else { return };
        let mut s = self.st.lock().unwrap();
        if focused {
            s.unfocused.remove(d);
        } else {
            s.unfocused.insert(d.into());
        }
    }
    pub fn viewing_sessions(&self, dev: Option<&str>) -> bool {
        let s = self.st.lock().unwrap();
        match dev {
            Some(d) => s.view.get(d).is_some_and(|v| v == "session"),
            None => s.no_auth_view.as_deref() == Some("session"),
        }
    }
    pub fn any_viewing_sessions(&self) -> bool {
        let s = self.st.lock().unwrap();
        s.no_auth_view.as_deref() == Some("session")
            || s.live
                .live
                .iter()
                .any(|(d, streams)| !streams.is_empty() && s.view.get(d).is_some_and(|v| v == "session"))
    }
    pub async fn wait_session_viewer(&self) {
        self.session_wake.notified().await;
    }
    pub fn is_open(&self, dev: &str) -> bool {
        self.st.lock().unwrap().is_open(dev)
    }
    /// Resets per-turn push suppression when a new user turn begins in a project thread.
    pub fn begin_thread_turn(&self, thread: &str) {
        self.begin_turn(Some(thread), false);
    }
    /// Records whether the active turn on Main (`None`) or a project thread (`Some(id)`) started from PC.
    /// Also clears per-turn duplicate suppression for a project thread.
    pub fn begin_turn(&self, thread: Option<&str>, from_pc: bool) {
        let mut s = self.st.lock().unwrap();
        match thread {
            Some(id) => {
                s.thread_pushed_turn.remove(id);
                if from_pc {
                    s.thread_turn_from_pc.insert(id.to_string());
                } else {
                    s.thread_turn_from_pc.remove(id);
                }
            }
            None => s.main_turn_from_pc = from_pc,
        }
    }
    /// Clears the active turn's PC-origin state when a turn finishes or resets.
    pub fn end_turn(&self, thread: Option<&str>) {
        let mut s = self.st.lock().unwrap();
        match thread {
            Some(id) => {
                s.thread_turn_from_pc.remove(id);
                s.thread_pushed_turn.remove(id);
            }
            None => s.main_turn_from_pc = false,
        }
    }
    /// Whether the active turn on Main (`None`) or a project thread (`Some(id)`) originated from PC.
    pub fn turn_from_pc(&self, thread: Option<&str>) -> bool {
        let s = self.st.lock().unwrap();
        match thread {
            Some(id) => s.thread_turn_from_pc.contains(id),
            None => s.main_turn_from_pc,
        }
    }
    /// Returns false when an identical non-approval push was already dispatched within `DEDUP_WINDOW`.
    fn allow_push(&self, data: &Data) -> bool {
        if data.contains_key("cancel")
            || is_one(data.get("test"))
            || data.get("kind").and_then(Value::as_str) == Some("approval")
        {
            return true;
        }
        let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let key = (s("kind"), s("tag"), s("title"), s("body"));
        let t = now();
        let mut st = self.st.lock().unwrap();
        st.recent_pushes.retain(|_, ts| t - *ts < DEDUP_WINDOW);
        if st.recent_pushes.contains_key(&key) {
            return false;
        }
        st.recent_pushes.insert(key, t);
        true
    }
    /// Phones to push to, and whether ntfy should also receive this notification.
    fn targets(&self, data: &Data, only: Only) -> (Vec<(String, Value)>, bool) {
        let devices = self.auth.as_ref().map(|a| a.push_devices()).unwrap_or_default();
        let mut s = self.st.lock().unwrap();
        let phones = devices
            .into_iter()
            .filter_map(|d| {
                let id = d["id"].as_str()?.to_string();
                let keep = match only {
                    Only::Closed => !s.is_open(&id),
                    Only::OffChat => !s.on_chat(&id),
                    Only::All => true,
                };
                keep.then(|| (id, d["push"].clone()))
            })
            .collect();
        let send_ntfy = self.ntfy.ready()
            && !data.contains_key("cancel")
            && match only {
                Only::All => true,
                Only::OffChat => !s.any_on_chat(),
                Only::Closed => !s.any_open(),
            };
        (phones, send_ntfy)
    }
    fn phones(&self, only: Only) -> Vec<(String, Value)> {
        let Some(auth) = &self.auth else { return vec![] };
        let devices = auth.push_devices();
        let mut s = self.st.lock().unwrap();
        devices
            .into_iter()
            .filter_map(|d| {
                let id = d["id"].as_str()?.to_string();
                let keep = match only {
                    Only::Closed => !s.is_open(&id),
                    Only::OffChat => !s.on_chat(&id),
                    Only::All => true,
                };
                keep.then(|| (id, d["push"].clone()))
            })
            .collect()
    }
    pub fn way(rec: &Value) -> &'static str {
        match rec {
            Value::String(_) => "fcm",
            Value::Object(o) if o.contains_key("apns") => "apns",
            Value::Object(o) if o.contains_key("up") => "up",
            _ => "ws",
        }
    }
    pub fn can_send(&self, rec: &Value) -> bool {
        match Self::way(rec) {
            "fcm" => self.fcm.ready(),
            "apns" => self.apns.ready(),
            _ => true,
        }
    }
    async fn send(self: Arc<Self>, data: Data, ttl: u64, phones: Vec<(String, Value)>, send_ntfy: bool) {
        if let Some(auth) = &self.auth {
            for dev in self.stream.live_devices() {
                if auth.device(&dev).is_none() {
                    self.stream.drop_device(&dev);
                }
            }
        }
        let data: Data = data
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    Value::String(match v {
                        Value::String(s) => s,
                        other => other.to_string(),
                    }),
                )
            })
            .collect();
        eprintln!(
            "INFO seimei.push: push {}{} to {} phone(s){}",
            data.get("kind").and_then(Value::as_str).unwrap_or(""),
            if data.contains_key("cancel") { " cancel" } else { "" },
            phones.len(),
            if send_ntfy { " + ntfy" } else { "" }
        );
        // Send to ntfy concurrently so a slow or unreachable ntfy server never blocks phone push channels.
        if send_ntfy && !data.contains_key("cancel") {
            let this = self.clone();
            let ntfy_data = data.clone();
            tokio::spawn(async move {
                this.ntfy.send(&ntfy_data, &this.brand).await;
            });
        }
        let mut futs = Vec::with_capacity(phones.len());
        for (dev, rec) in phones {
            if !self.can_send(&rec) || (dev.starts_with("b:") && data.contains_key("cancel")) {
                continue;
            }
            let (this, data) = (&self, &data);
            futs.push(async move {
                let out = match Self::way(&rec) {
                    "fcm" => this.fcm.send(rec.as_str().unwrap_or(""), data, ttl).await,
                    "apns" => {
                        let tok = rec["apns"].as_str().unwrap_or("");
                        let sandbox = rec["sandbox"].as_bool().unwrap_or(false);
                        this.apns.send(tok, sandbox, data, ttl).await
                    }
                    "up" => this.webpush.send(&rec, data, ttl).await,
                    _ => this.stream.send(&dev, data, ttl),
                };
                if out == "gone"
                    && let Some(auth) = &this.auth
                {
                    auth.set_push(&dev, None);
                }
            });
        }
        futures_util::future::join_all(futs).await;
    }
    fn dispatch(self: &Arc<Self>, data: Value, ttl: u64, phones: Vec<(String, Value)>, send_ntfy: bool) -> usize {
        let n = phones.len() + usize::from(send_ntfy);
        let Value::Object(data) = data else { return 0 };
        tokio::spawn(self.clone().send(data, ttl, phones, send_ntfy));
        n
    }
    fn fire(self: &Arc<Self>, data: Value, ttl: u64, only: Only) -> usize {
        let Value::Object(data) = data else { return 0 };
        let (phones, send_ntfy) = self.targets(&data, only);
        let n = phones.len() + usize::from(send_ntfy);
        if n > 0 && !self.allow_push(&data) {
            return 0;
        }
        if let Some(hooks) = self.hooks.get()
            && data.get("cancel").is_none()
        {
            hooks.dispatch_notify(data["kind"].as_str().unwrap_or("ping"), &Value::Object(data.clone()));
        }
        tokio::spawn(self.clone().send(data, ttl, phones, send_ntfy));
        n
    }
    pub fn to(self: &Arc<Self>, devices: &[String], data: Value, ttl: u64) -> usize {
        let phones: Vec<_> = self.phones(Only::All).into_iter().filter(|(d, _)| devices.contains(d)).collect();
        self.dispatch(data, ttl, phones, false)
    }
    pub fn test(self: &Arc<Self>, device: &str) {
        let phones: Vec<_> = self.phones(Only::All).into_iter().filter(|(d, _)| d == device).collect();
        let data = json!({"kind": "ping", "tag": "test", "title": self.brand, "body": "Notifications work.", "alert": 1, "test": 1, "tab": "chat"});
        let send_ntfy = self.ntfy.ready();
        self.dispatch(data, 300, phones, send_ntfy);
    }
    pub async fn run(self: Arc<Self>) {
        loop {
            let mut q = self.events.subscribe();
            while let Some(ev) = q.recv().await {
                self.handle(&ev);
            }
        }
    }
    pub fn handle(self: &Arc<Self>, ev: &Value) {
        if let Some(hooks) = self.hooks.get() {
            hooks.dispatch_event(ev);
        }
        let aid = ev["aid"].as_str().map(String::from);
        match ev["type"].as_str() {
            Some("assistant") if ev.get("id").is_some() => self.st.lock().unwrap().last_reply = ev["id"].as_i64(),
            Some("approval") => {
                if let Some(a) = aid {
                    let mut s = self.st.lock().unwrap();
                    s.approvals.retain(|(x, _)| *x != a);
                    s.approvals.push((a, ev.clone()));
                }
                self.approvals(ev["aid"].as_str());
            }
            Some("approval_done") => {
                let gone = {
                    let mut s = self.st.lock().unwrap();
                    let before = s.approvals.len();
                    s.approvals.retain(|(x, _)| Some(x) != aid.as_ref());
                    s.approvals.len() < before
                };
                if gone {
                    self.approvals(None);
                }
            }
            Some("approval_remind") => {
                let known = self.st.lock().unwrap().approvals.iter().any(|(x, _)| Some(x) == aid.as_ref());
                if known {
                    self.approvals(aid.as_deref());
                }
            }
            _ => {}
        }
    }
    pub fn presence(&self) -> Vec<Value> {
        let Some(auth) = &self.auth else { return vec![] };
        let devices = auth.push_devices();
        let mut s = self.st.lock().unwrap();
        devices
            .iter()
            .map(|d| {
                let dev = d["id"].as_str().unwrap_or("").to_string();
                let name = d["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or(chars(&dev, 8));
                json!({"phone": name, "open": s.is_open(&dev), "view": s.view.get(&dev).cloned().unwrap_or("chat".into()), "left": s.live.left.get(&dev)})
            })
            .collect()
    }
    fn approvals(self: &Arc<Self>, only: Option<&str>) {
        let (fresh, gone) = {
            let mut s = self.st.lock().unwrap();
            let now: Vec<String> = s.approvals.iter().map(|(a, _)| a.clone()).collect();
            let gone: Vec<String> = s.shown_approvals.iter().filter(|a| !now.contains(a)).cloned().collect();
            let fresh: Vec<Value> =
                s.approvals.iter().filter(|(a, _)| Some(a.as_str()) == only).map(|(_, v)| v.clone()).collect();
            s.shown_approvals = now;
            (fresh, gone)
        };
        for aid in gone {
            self.fire(json!({"kind": "approval", "tag": format!("approval:{aid}"), "cancel": 1}), 3600, Only::Closed);
        }
        for a in fresh {
            self.fire(approval_note(&a, &self.brand), 600, Only::Closed);
        }
    }
    pub fn ping(self: &Arc<Self>, title: &str, body: &str, level: &str, key: Option<&str>, reply: bool) -> usize {
        self.ping_for(None, title, body, level, key, reply)
    }
    /// A ping scoped to a project thread (or Main when None). Returns how many phones or ntfy targets it went to.
    pub fn ping_for(
        self: &Arc<Self>,
        thread: Option<&str>,
        title: &str,
        body: &str,
        level: &str,
        key: Option<&str>,
        reply: bool,
    ) -> usize {
        if reply && self.turn_from_pc(thread) {
            return 0;
        }
        let level = if LEVELS.iter().any(|(l, _)| *l == level) { level } else { "normal" };
        let title = chars(title.trim(), 120);
        let title = if title.is_empty() { self.brand.clone() } else { title };
        let body = chars(body.trim(), 600);
        let sound = level != "silent";
        let (tag, mut data) = if reply {
            let mut d = json!({"title": title, "body": body, "alert": sound as i32});
            if thread.is_none()
                && let Some(id) = self.st.lock().unwrap().last_reply
            {
                d["event"] = json!(id);
            }
            let tag = match thread {
                Some(tid) => format!("thread:{tid}"),
                None => "reply".to_string(),
            };
            (tag, d)
        } else if let Some(key) = key {
            let tag = format!("k:{}", chars(key.trim(), 60));
            let n = {
                let mut s = self.st.lock().unwrap();
                let n = s.keyed.entry(tag.clone()).or_insert(0);
                *n += 1;
                *n
            };
            let count = if n > 1 { format!("({n} pings)") } else { String::new() };
            let text: Vec<&str> = [body.as_str(), count.as_str()].into_iter().filter(|x| !x.is_empty()).collect();
            (
                tag,
                json!({"title": title, "body": text.join("\n"), "alert": (sound && (n == 1 || level == "urgent")) as i32}),
            )
        } else {
            let tag = level_channel(level).to_string();
            let bundle = {
                let mut s = self.st.lock().unwrap();
                let b = s.pings.entry(tag.clone()).or_default();
                if b.len() > 9 {
                    b.drain(..b.len() - 9);
                }
                b.push((title.clone(), body.clone()));
                b.clone()
            };
            let (t, b) = if bundle.len() > 1 {
                let lines: Vec<String> =
                    bundle.iter().map(|(t, b)| if b.is_empty() { t.clone() } else { format!("{t}: {b}") }).collect();
                (format!("{} from {}", bundle.len(), self.brand), lines.join("\n"))
            } else {
                (title.clone(), body.clone())
            };
            (tag, json!({"title": t, "body": chars(&b, 900), "alert": sound as i32}))
        };
        data["kind"] = json!(level_channel(level));
        data["tag"] = json!(tag);
        data["tab"] = json!("chat");
        if let Some(tid) = thread {
            data["thread"] = json!(tid);
        }
        let n = self.fire(data, 3600, if reply { Only::OffChat } else { Only::Closed });
        if reply
            && n > 0
            && let Some(tid) = thread
        {
            self.st.lock().unwrap().thread_pushed_turn.insert(tid.to_string());
        }
        n
    }
    pub fn thread(self: &Arc<Self>, id: &str, name: &str, text: &str) -> usize {
        {
            let s = self.st.lock().unwrap();
            if s.thread_pushed_turn.contains(id) || s.thread_turn_from_pc.contains(id) {
                return 0;
            }
        }
        let data = json!({"kind": level_channel("normal"), "tag": format!("thread:{id}"), "thread": id, "title": chars(name, 120), "body": chars(text.trim(), 600), "alert": 1, "tab": "chat"});
        let n = self.fire(data, 3600, Only::Closed);
        if n > 0 {
            self.st.lock().unwrap().thread_pushed_turn.insert(id.to_string());
        }
        n
    }
    pub fn stream_device(&self, authorization: &str) -> Option<String> {
        let parts: Vec<&str> = authorization.split_whitespace().collect();
        let [kind, dev, secret] = parts[..] else { return None };
        if kind != "Push" {
            return None;
        }
        let rec = self.auth.as_ref()?.device(dev)?.push?;
        let want = rec.get("ws")?.as_str()?.to_string();
        same(want.as_bytes(), secret_hash(secret).as_bytes()).then(|| dev.to_string())
    }
}
fn approval_note(a: &Value, brand: &str) -> Value {
    let who = crate::brand::who(a["who"].as_str(), brand);
    let aid = a["aid"].as_str().unwrap_or("");
    if a["action"] == "question" {
        let q = a["detail"].as_str().unwrap_or("");
        return json!({"kind": "approval", "tag": format!("approval:{aid}"), "group": "approvals", "alert": 1, "tab": "chat", "title": format!("{who} asked a question"), "body": chars(q, 300), "plain": 1});
    }
    if a["action"] == "secret" {
        let label = a["secret"]["label"].as_str().unwrap_or("");
        return json!({"kind": "approval", "tag": format!("approval:{aid}"), "group": "approvals", "alert": 1, "tab": "chat", "title": format!("{who} requested a secret"), "body": chars(label, 120), "plain": 1});
    }
    let target = a["target"].as_str().unwrap_or("");
    let detail = a["detail"].as_str().unwrap_or("");
    let whole = format!("{who} wants to {target}");
    let (title, lead) = if whole.chars().count() > 40 {
        (format!("{}…", chars(&whole, 39).trim_end()), target.to_string())
    } else {
        (whole, String::new())
    };
    let lead = if lead.starts_with("a ") || lead.starts_with("an ") { String::new() } else { lead };
    let body = match (lead.is_empty(), detail.is_empty()) {
        (true, _) => detail.to_string(),
        (false, true) => lead,
        (false, false) if detail.starts_with(&lead) => detail.to_string(),
        (false, false) => format!("{lead}\n{detail}"),
    };
    let mut data = json!({"kind": "approval", "tag": format!("approval:{aid}"), "group": "approvals", "alert": 1, "tab": "chat", "title": chars(&title, 120), "body": chars(&body, 300), "aid": aid});
    if let Some(opts) = a.get("options").and_then(Value::as_array) {
        data["perm"] = json!(1);
        if let Some(rule) = opts.iter().find(|o| o["kind"] == "rule") {
            data["always"] = rule["id"].clone();
        }
    }
    if a["action"] == "plan" {
        data["plan"] = json!(1);
    }
    data
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn push_flows() {
        let unb = |v: &Value| b64url_decode(&v.as_str().unwrap().split_whitespace().collect::<String>()).unwrap();
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/cases/webpush.json");
        let c = serde_json::from_slice::<Value>(&std::fs::read(p).unwrap()).unwrap()["rfc8291"].clone();
        let n = openssl::bn::BigNum::from_slice(&unb(&c["as_private"])).unwrap();
        let mut pt = EcPoint::new(&p256()).unwrap();
        pt.mul_generator2(&p256(), &n, &mut BigNumContext::new().unwrap()).unwrap();
        let as_private = EcKey::from_private_components(&p256(), &n, &pt).unwrap();
        let (plain, ua, auth) = (unb(&c["plain"]), unb(&c["ua_public"]), unb(&c["auth"]));
        let body = encrypt(&plain, &ua, &auth, Some(as_private), Some(&unb(&c["salt"]))).unwrap();
        assert_eq!((body[..86].to_vec(), body[86..].to_vec()), (unb(&c["header"]), unb(&c["cipher"])));
        for (u, ok) in
            [("https://ntfy.example/up", true), ("http://localhost/up", true), ("http://192.168.1.5/up", false)]
        {
            assert_eq!(valid_endpoint(u), ok, "{u}");
        }
        let s = Stream::default();
        let msg = |tag: &str| json!({"tag": tag, "title": tag}).as_object().unwrap().clone();
        s.send("W", &msg("ping"), 60);
        let (id, mut rx) = s.connect("W");
        assert_eq!(serde_json::from_str::<Value>(&rx.try_recv().unwrap()).unwrap()["tag"], "ping");
        s.disconnect("W", id);
        s.send("W", &msg("later"), 60);
        assert_eq!(s.waiting("W"), ["later"]);
        let note = approval_note(
            &json!({"aid": "a1", "action": "secret", "secret": {"label": "Token"}}),
            crate::brand::DEFAULT,
        );
        assert_eq!(note["title"], "seimei requested a secret");
        assert_eq!((note["body"].as_str(), note["plain"].as_i64()), (Some("Token"), Some(1)));
        let cmd = json!({"aid": "a2", "who": "lapdog", "action": "edit", "target": "edit ~/Development/Projects/seimei/web/chat.js", "detail": "a diff"});
        let n = approval_note(&cmd, crate::brand::DEFAULT);
        assert_eq!(n["title"], "lapdog wants to edit ~/Development/Proj…");
        assert_eq!(n["body"], "edit ~/Development/Projects/seimei/web/chat.js\na diff");
    }

    #[test]
    fn apns_jwt_and_payload_contract() {
        let dir = std::env::temp_dir().join(format!("seimei-apns-test-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let ec = EcKey::generate(&p256()).unwrap();
        let p8 = PKey::from_ec_key(ec.clone()).unwrap().private_key_to_pem_pkcs8().unwrap();
        let p8_path = dir.join("AuthKey_TEST123456.p8");
        std::fs::write(&p8_path, &p8).unwrap();
        let cfg_path = dir.join("config.json");
        std::fs::write(
            &cfg_path,
            json!({
                "key_id": "TEST123456",
                "team_id": "TEAM654321",
                "bundle_id": "io.seimei.app",
                "key_path": p8_path.display().to_string(),
            })
            .to_string(),
        )
        .unwrap();

        let apns = Apns::new(cfg_path);
        assert!(apns.ready());
        let jwt = apns.jwt().unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let head: Value = serde_json::from_slice(&b64url_decode(parts[0]).unwrap()).unwrap();
        let claims: Value = serde_json::from_slice(&b64url_decode(parts[1]).unwrap()).unwrap();
        assert_eq!((head["alg"].as_str(), head["kid"].as_str()), (Some("ES256"), Some("TEST123456")));
        assert_eq!(claims["iss"].as_str(), Some("TEAM654321"));
        assert!(claims["iat"].as_i64().unwrap() > 0);
        let raw_sig = b64url_decode(parts[2]).unwrap();
        assert_eq!(raw_sig.len(), 64);
        let r = openssl::bn::BigNum::from_slice(&raw_sig[..32]).unwrap();
        let s = openssl::bn::BigNum::from_slice(&raw_sig[32..]).unwrap();
        let sig = EcdsaSig::from_private_components(r, s).unwrap();
        let digest = openssl::sha::sha256(format!("{}.{}", parts[0], parts[1]).as_bytes());
        assert!(sig.verify(&digest, &ec).unwrap());
        assert_eq!(apns.jwt().unwrap(), jwt);

        let mut perm_data = Data::new();
        for (k, v) in [
            ("kind", "approval"),
            ("tag", "approval:a1"),
            ("group", "approvals"),
            ("alert", "1"),
            ("tab", "chat"),
            ("title", "Run command"),
            ("body", "ls -la"),
            ("aid", "a1"),
            ("perm", "1"),
            ("always", "r1"),
        ] {
            perm_data.insert(k.into(), json!(v));
        }
        let p = Apns::payload(&perm_data);
        assert_eq!(p["aps"]["category"], "approval_always");
        assert_eq!(p["aps"]["thread-id"], "approvals");
        assert_eq!(p["aps"]["sound"], "default");
        assert_eq!(p["aps"]["interruption-level"], "time-sensitive");
        assert_eq!(p["aid"], "a1");
        assert_eq!(p["always"], "r1");

        perm_data.remove("always");
        perm_data.insert("plan".into(), json!("1"));
        let p2 = Apns::payload(&perm_data);
        assert_eq!(p2["aps"]["category"], "approval");
        assert_eq!(p2["plan"], "1");

        let reply_data: Data = json!({
            "kind": "ping", "tag": "reply", "title": "seimei", "body": "Done.",
            "alert": "1", "event": "42", "tab": "chat"
        })
        .as_object()
        .unwrap()
        .clone();
        let pr = Apns::payload(&reply_data);
        assert_eq!(pr["aps"]["category"], "reply");
        assert_eq!(pr["event"], "42");

        let cancel_data: Data =
            json!({"kind": "approval", "tag": "approval:a1", "cancel": "1"}).as_object().unwrap().clone();
        let pc = Apns::payload(&cancel_data);
        assert_eq!(pc["aps"], json!({"content-available": 1}));
        assert_eq!(pc["cancel"], "1");

        let mut big = reply_data;
        big.insert("body".into(), json!("x".repeat(5000)));
        let pb = Apns::payload(&big);
        assert!(serde_json::to_vec(&pb).unwrap().len() <= APNS_MAX_PAYLOAD);

        assert!(Apns::valid_token(&"ab".repeat(32)));
        assert!(!Apns::valid_token("not-hex"));
        assert!(!Apns::valid_token("ab"));
        assert_eq!(Push::way(&json!({"apns": "ab".repeat(32), "sandbox": true})), "apns");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn apns_send_delivery_and_gone() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let dir = std::env::temp_dir().join(format!("seimei-apns-http-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let ec = EcKey::generate(&p256()).unwrap();
        let p8 = String::from_utf8(PKey::from_ec_key(ec).unwrap().private_key_to_pem_pkcs8().unwrap()).unwrap();
        let cfg_path = dir.join("config.json");
        std::fs::write(
            &cfg_path,
            json!({"key_id": "KID1", "team_id": "TEAM1", "bundle_id": "io.seimei.app", "private_key": p8}).to_string(),
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let mut seen = Vec::new();
            for status in ["200 OK", "410 Gone"] {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap();
                seen.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let resp = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
            seen
        });

        let mut apns = Apns::new(cfg_path);
        apns.base_sandbox = format!("http://{addr}");
        let tok = "0123456789abcdef".repeat(4);
        let data: Data = json!({
            "kind": "ping", "tag": "reply", "title": "seimei", "body": "hi", "alert": "1", "tab": "chat"
        })
        .as_object()
        .unwrap()
        .clone();
        assert_eq!(apns.send(&tok, true, &data, 300).await, "ok");
        assert_eq!(apns.send(&tok, true, &data, 300).await, "gone");

        let reqs = srv.await.unwrap();
        assert!(reqs[0].starts_with(&format!("POST /3/device/{tok} HTTP/1.1")));
        let low = reqs[0].to_ascii_lowercase();
        assert!(low.contains("authorization: bearer "));
        assert!(low.contains("apns-topic: io.seimei.app"));
        assert!(low.contains("apns-push-type: alert"));
        assert!(low.contains("apns-priority: 10"));
        assert!(low.contains("apns-collapse-id: reply"));
        assert!(reqs[0].contains("\"category\":\"reply\""));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_pc_client_classifies_desktop_browsers_mobile_and_unknown_headers() {
        let mk = |pairs: &[(&str, &str)]| {
            let mut h = HeaderMap::new();
            for (k, v) in pairs {
                h.insert(
                    http::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                    http::header::HeaderValue::from_str(v).unwrap(),
                );
            }
            h
        };
        assert!(is_pc_client(&mk(&[("x-seimei-client", "desktop")])));
        assert!(is_pc_client(&mk(&[("x-seimei-client", "PC")])));
        assert!(is_pc_client(&mk(&[("user-agent", "seimei-desktop/0.2.0")])));
        assert!(is_pc_client(&mk(&[("user-agent", "Seimei-Desktop/1.0")])));
        assert!(!is_pc_client(&mk(&[
            ("x-seimei-client", "mobile"),
            ("user-agent", "Mozilla/5.0 (X11; Linux x86_64) Firefox/128.0"),
        ])));
        assert!(!is_pc_client(&mk(&[("x-seimei-client", "ios")])));
        assert!(!is_pc_client(&mk(&[("x-seimei-client", "android")])));
        for ua in [
            "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0",
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15",
            "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36",
        ] {
            assert!(is_pc_client(&mk(&[("user-agent", ua)])), "expected PC for {ua}");
        }
        for ua in [
            "Seimei/1.0 CFNetwork/1496.0.7 Darwin/23.5.0",
            "Seimei-iOS/1.0",
            "Seimei-Android/1.0",
            "okhttp/4.12.0",
            "Dalvik/2.1.0 (Linux; U; Android 14; Pixel 8)",
            "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1",
            "Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1",
            "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36",
            "curl/8.5.0",
            "python-requests/2.32.0",
            "",
        ] {
            assert!(!is_pc_client(&mk(&[("user-agent", ua)])), "expected mobile/unknown for {ua}");
        }
        assert!(!is_pc_client(&HeaderMap::new()));
    }

    #[test]
    fn turn_origin_tracks_main_and_threads_independently() {
        let dir = std::env::temp_dir().join(format!("seimei-turn-origin-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("e.jsonl")).unwrap());
        let p = Push::new(events, None, Fcm::new(dir.join("none.json")), WebPush::new(dir.join("vapid.pem"), "x"));
        assert!(!p.turn_from_pc(None));
        assert!(!p.turn_from_pc(Some("t1")));
        p.begin_turn(None, true);
        assert!(p.turn_from_pc(None));
        assert!(!p.turn_from_pc(Some("t1")));
        p.begin_turn(Some("t1"), true);
        assert!(p.turn_from_pc(Some("t1")));
        assert!(!p.turn_from_pc(Some("t2")));
        p.end_turn(None);
        assert!(!p.turn_from_pc(None));
        assert!(p.turn_from_pc(Some("t1")));
        p.begin_turn(Some("t1"), false);
        assert!(!p.turn_from_pc(Some("t1")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn allow_push_drops_exact_duplicates_but_keeps_approvals_and_cancel() {
        let dir = std::env::temp_dir().join(format!("seimei-push-dedup-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("e.jsonl")).unwrap());
        let p = Push::new(events, None, Fcm::new(dir.join("none.json")), WebPush::new(dir.join("vapid.pem"), "x"));
        let mk = |v: Value| -> Data {
            let Value::Object(m) = v else { unreachable!() };
            m
        };
        let ping = mk(json!({"kind": "ping", "tag": "reply", "title": "same", "body": "exact"}));
        assert!(p.allow_push(&ping));
        assert!(!p.allow_push(&ping));
        let other = mk(json!({"kind": "ping", "tag": "reply", "title": "same", "body": "other"}));
        assert!(p.allow_push(&other));
        let approval = mk(json!({"kind": "approval", "tag": "approval:a1", "title": "same", "body": "exact"}));
        assert!(p.allow_push(&approval));
        assert!(p.allow_push(&approval));
        let cancel = mk(json!({"kind": "ping", "tag": "approval:a1", "title": "same", "body": "exact", "cancel": 1}));
        assert!(p.allow_push(&cancel));
        assert!(p.allow_push(&cancel));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ntfy_config_parses_click_url_deep_links_and_rejects_bad_values() {
        let parse = |raw: &str, origin: Option<&str>| {
            let v: toml::Value = toml::from_str(raw).unwrap();
            NtfyConfig::from_toml(Some(&v), origin)
        };
        assert_eq!(NtfyConfig::from_toml(None, Some("https://seimei.example")).unwrap(), None);
        assert_eq!(parse("", Some("https://seimei.example")).unwrap(), None);
        assert_eq!(parse("url = \"https://ntfy.sh\"\ntopic = \"alerts\"\nenabled = false\n", None).unwrap(), None);
        let cfg = parse(
            "url = \"https://ntfy.sh/\"\ntopic = \"/my-topic/\"\ntoken_file = \"~/ntfy-token\"\n",
            Some("https://seimei.example"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(cfg.url, "https://ntfy.sh");
        assert_eq!(cfg.topic, "my-topic");
        assert_eq!(cfg.click_url.as_deref(), Some("https://seimei.example"));
        assert_eq!(cfg.token_file, Some(PathBuf::from(crate::paths::expand("~/ntfy-token"))));
        assert!(cfg.enabled);
        let custom = parse(
            "url = \"https://ntfy.example\"\ntopic = \"t\"\nclick_url = \"https://app.example/chat\"\n",
            Some("https://seimei.example"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(custom.click_url.as_deref(), Some("https://app.example/chat"));
        for deep in ["seimei://", "seimei://chat", "seimei://agents", "seimei://chat?thread=t1"] {
            let parsed = parse(
                &format!("url = \"https://ntfy.example\"\ntopic = \"t\"\nclick_url = \"{deep}\"\n"),
                Some("https://seimei.example"),
            )
            .unwrap()
            .unwrap();
            assert_eq!(parsed.click_url.as_deref(), Some(deep));
        }
        let cleared =
            parse("url = \"https://ntfy.example\"\ntopic = \"t\"\nclick_url = \"\"\n", Some("https://seimei.example"))
                .unwrap()
                .unwrap();
        assert_eq!(cleared.click_url, None);
        assert!(parse("url = \"https://ntfy.sh\"\n", None).is_err());
        assert!(parse("topic = \"only-topic\"\n", None).is_err());
        assert!(parse("enabled = true\n", None).is_err());
        assert!(parse("url = \"ftp://ntfy.sh\"\ntopic = \"t\"\n", None).is_err());
        assert!(parse("url = \"https://ntfy.sh\"\ntopic = \"a/b\"\n", None).is_err());
        assert!(parse("url = \"https://ntfy.sh\"\ntopic = \"has space\"\n", None).is_err());
        for bad_click in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///etc/passwd",
            "vbscript:msgbox(1)",
            "ftp://example.com/a",
            "seimei:chat",
            "seimei://chat\\nX-Bad: 1",
            "seimei://chat with space",
        ] {
            let raw = format!("url = \"https://ntfy.sh\"\ntopic = \"t\"\nclick_url = \"{bad_click}\"\n");
            assert!(parse(&raw, None).is_err(), "must reject {bad_click}");
        }
        let bad: toml::Value = toml::from_str("url = \"not-a-url\"\ntopic = \"t\"\n").unwrap();
        assert!(!Ntfy::from_toml(Some(&bad), None).ready());
    }

    #[test]
    fn ntfy_priority_tags_and_message_formatting_with_thread_deep_links() {
        let mk = |v: Value| -> Data {
            let Value::Object(m) = v else { unreachable!() };
            m
        };
        assert_eq!(ntfy_priority(&mk(json!({"kind": "quiet", "alert": "0"}))), 2);
        assert_eq!(ntfy_priority(&mk(json!({"kind": "ping", "alert": "1"}))), 3);
        assert_eq!(ntfy_priority(&mk(json!({"kind": "ping", "alert": "0"}))), 2);
        assert_eq!(ntfy_priority(&mk(json!({"kind": "urgent", "alert": "1"}))), 4);
        assert_eq!(ntfy_priority(&mk(json!({"kind": "approval", "alert": "1", "aid": "a1"}))), 4);
        assert_eq!(ntfy_tags(&mk(json!({"kind": "ping", "test": "1"}))), "white_check_mark,test");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "approval", "aid": "a1"}))), "bell,approval");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "approval", "plain": "1"}))), "question,approval");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "urgent"}))), "warning,urgent");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "quiet"}))), "no_bell");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "ping", "tag": "reply"}))), "speech_balloon");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "ping", "tag": "thread:t1"}))), "speech_balloon");
        assert_eq!(ntfy_tags(&mk(json!({"kind": "ping", "tag": "k:build"}))), "bell");
        let ntfy = Ntfy::new(NtfyConfig {
            url: "https://ntfy.example".into(),
            topic: "alerts".into(),
            token_file: None,
            click_url: Some("https://seimei.example".into()),
            enabled: true,
        });
        assert_eq!(
            ntfy.build_message(&mk(json!({"kind": "approval", "tag": "approval:a1", "cancel": "1"})), "kuro"),
            None
        );
        let m = ntfy
            .build_message(
                &mk(json!({"kind": "ping", "title": "Build done", "body": "all green", "alert": "1"})),
                "kuro",
            )
            .unwrap();
        assert_eq!(m.endpoint, "https://ntfy.example/alerts");
        assert_eq!(m.title, "kuro: Build done");
        assert_eq!(m.title_header, "kuro: Build done");
        assert_eq!(m.body, "all green");
        assert_eq!(m.priority, 3);
        assert_eq!(m.tags, "bell");
        assert_eq!(m.click.as_deref(), Some("https://seimei.example"));
        let m = ntfy
            .build_message(
                &mk(json!({"kind": "approval", "aid": "a1", "title": "kuro wants to run", "body": "ls -la", "alert": "1"})),
                "kuro",
            )
            .unwrap();
        assert_eq!(m.title, "kuro wants to run");
        assert_eq!(m.priority, 4);
        assert_eq!(m.tags, "bell,approval");
        let m = ntfy
            .build_message(&mk(json!({"kind": "quiet", "title": "backup done", "body": "", "alert": "0"})), "kuro")
            .unwrap();
        assert_eq!((m.title.as_str(), m.body.as_str(), m.priority), ("kuro", "backup done", 2));
        let utf8 = ntfy
            .build_message(
                &mk(json!({"kind": "ping", "title": "\u{30d3}\u{30eb}\u{30c9}\u{5b8c}\u{4e86}", "body": "ok", "alert": "1"})),
                "kuro",
            )
            .unwrap();
        assert_eq!(utf8.title, "kuro: \u{30d3}\u{30eb}\u{30c9}\u{5b8c}\u{4e86}");
        assert!(utf8.title_header.starts_with("=?utf-8?B?") && utf8.title_header.ends_with("?="));
        assert!(utf8.title_header.is_ascii());
        let deep_ntfy = Ntfy::new(NtfyConfig {
            url: "https://ntfy.example".into(),
            topic: "alerts".into(),
            token_file: None,
            click_url: Some("seimei://chat".into()),
            enabled: true,
        });
        let main_m = deep_ntfy
            .build_message(&mk(json!({"kind": "ping", "title": "done", "body": "ok", "tab": "chat"})), "kuro")
            .unwrap();
        assert_eq!(main_m.click.as_deref(), Some("seimei://chat"));
        let thread_m = deep_ntfy
            .build_message(
                &mk(json!({"kind": "ping", "title": "alpha", "body": "done", "thread": "t-demo1", "tab": "chat"})),
                "kuro",
            )
            .unwrap();
        assert_eq!(thread_m.click.as_deref(), Some("seimei://chat?thread=t-demo1"));
        let bare_deep = Ntfy::new(NtfyConfig {
            url: "https://ntfy.example".into(),
            topic: "alerts".into(),
            token_file: None,
            click_url: Some("seimei://".into()),
            enabled: true,
        });
        let bare_main = bare_deep
            .build_message(&mk(json!({"kind": "ping", "title": "done", "body": "ok", "tab": "chat"})), "kuro")
            .unwrap();
        assert_eq!(bare_main.click.as_deref(), Some("seimei://chat"));
        let bare_thread = bare_deep
            .build_message(&mk(json!({"kind": "ping", "title": "alpha", "body": "done", "thread": "t1"})), "kuro")
            .unwrap();
        assert_eq!(bare_thread.click.as_deref(), Some("seimei://chat?thread=t1"));
        let web_thread = ntfy
            .build_message(&mk(json!({"kind": "ping", "title": "alpha", "body": "done", "thread": "t-demo1"})), "kuro")
            .unwrap();
        assert_eq!(web_thread.click.as_deref(), Some("https://seimei.example/#thread=t-demo1"));
    }

    #[test]
    fn opened_clears_stale_unfocused() {
        let dir = std::env::temp_dir().join(format!("seimei-push-focus-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("e.jsonl")).unwrap());
        let p = Push::new(events, None, Fcm::new(dir.join("none.json")), WebPush::new(dir.join("vapid.pem"), "x"));
        p.set_focused(Some("anon:pc"), false);
        assert!(!p.is_open("anon:pc"));
        let id = p.opened(Some("anon:pc"), Box::new(|| true));
        assert!(p.is_open("anon:pc"));
        p.set_focused(Some("anon:pc"), false);
        assert!(!p.is_open("anon:pc"));
        p.closed(Some("anon:pc"), id);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn end_turn_clears_thread_pushed_guard_and_pc_origin() {
        let dir = std::env::temp_dir().join(format!("seimei-push-endturn-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("e.jsonl")).unwrap());
        let p = Push::new(events, None, Fcm::new(dir.join("none.json")), WebPush::new(dir.join("vapid.pem"), "x"));
        p.begin_turn(Some("t1"), true);
        p.st.lock().unwrap().thread_pushed_turn.insert("t1".into());
        assert!(p.turn_from_pc(Some("t1")));
        p.end_turn(Some("t1"));
        let s = p.st.lock().unwrap();
        assert!(!s.thread_turn_from_pc.contains("t1"));
        assert!(!s.thread_pushed_turn.contains("t1"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ntfy_token_file_trims_whitespace_and_never_leaks_secret_in_errors() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("seimei-ntfy-tok-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("ntfy-token");
        {
            let mut f =
                std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&good).unwrap();
            f.write_all(b"  tk_secret_value_123 \n").unwrap();
        }
        assert_eq!(read_ntfy_token(&good).unwrap(), "tk_secret_value_123");
        let empty = dir.join("empty");
        std::fs::write(&empty, "  \n\t ").unwrap();
        assert!(read_ntfy_token(&empty).unwrap_err().contains("is empty"));
        let bad = dir.join("bad");
        std::fs::write(&bad, "tk_super_secret\nsecond_line").unwrap();
        let err = read_ntfy_token(&bad).unwrap_err();
        assert!(!err.contains("tk_super_secret"), "token must never appear in error: {err}");
        assert!(read_ntfy_token(&dir.join("missing")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

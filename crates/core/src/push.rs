//! Phone notifications: approval cards waiting (withdrawn once decided) and the dispatcher's pings, which skip a phone with the app open.
use crate::util::OpenOptionsExt;
use crate::{
    auth::Auth,
    events::EventLog,
    util::{b64url, b64url_decode, chars, now, random_bytes, read_json, same, sha256_hex},
};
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
    collections::HashMap,
    io::Write,
    path::PathBuf,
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
    pub stream: Stream,
    hooks: std::sync::OnceLock<Arc<crate::hooks::HookDispatcher>>,
    st: Mutex<State>,
    session_wake: tokio::sync::Notify,
}
#[derive(Default)]
struct State {
    live: LiveSet<Alive>,
    view: HashMap<String, String>,
    no_auth_view: Option<String>,
    approvals: Vec<(String, Value)>,
    shown_approvals: Vec<String>,
    last_reply: Option<i64>,
    pings: HashMap<String, Vec<(String, String)>>,
    keyed: HashMap<String, u32>,
}
impl State {
    fn is_open(&mut self, dev: &str) -> bool {
        let Some(streams) = self.live.live.get_mut(dev) else { return false };
        let had = !streams.is_empty();
        streams.retain(|(_, alive)| alive());
        if had && streams.is_empty() {
            self.live.left.insert(dev.into(), now());
        }
        !streams.is_empty() && self.view.get(dev).is_none_or(|v| v != "hidden")
    }
    fn on_chat(&mut self, dev: &str) -> bool {
        self.is_open(dev) && self.view.get(dev).map(String::as_str).unwrap_or("chat") == "chat"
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
        Self::with_brand(events, auth, fcm, webpush, crate::brand::DEFAULT)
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
        Arc::new(Push {
            events,
            auth,
            brand: crate::brand::normalize(Some(brand)),
            fcm,
            apns,
            webpush,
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
    async fn send(self: Arc<Self>, data: Data, ttl: u64, phones: Vec<(String, Value)>) {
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
            "INFO seimei.push: push {}{} to {} phone(s)",
            data.get("kind").and_then(Value::as_str).unwrap_or(""),
            if data.contains_key("cancel") { " cancel" } else { "" },
            phones.len()
        );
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
    fn dispatch(self: &Arc<Self>, data: Value, ttl: u64, phones: Vec<(String, Value)>) -> usize {
        let n = phones.len();
        let Value::Object(data) = data else { return 0 };
        tokio::spawn(self.clone().send(data, ttl, phones));
        n
    }
    fn fire(self: &Arc<Self>, data: Value, ttl: u64, only: Only) -> usize {
        if let Some(hooks) = self.hooks.get()
            && data.get("cancel").is_none()
        {
            hooks.dispatch_notify(data["kind"].as_str().unwrap_or("ping"), &data);
        }
        let phones = self.phones(only);
        self.dispatch(data, ttl, phones)
    }
    pub fn to(self: &Arc<Self>, devices: &[String], data: Value, ttl: u64) -> usize {
        let phones: Vec<_> = self.phones(Only::All).into_iter().filter(|(d, _)| devices.contains(d)).collect();
        self.dispatch(data, ttl, phones)
    }
    pub fn test(self: &Arc<Self>, device: &str) {
        let phones: Vec<_> = self.phones(Only::All).into_iter().filter(|(d, _)| d == device).collect();
        let data = json!({"kind": "ping", "tag": "test", "title": self.brand, "body": "Notifications work.", "alert": 1, "test": 1, "tab": "chat"});
        self.dispatch(data, 300, phones);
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
        let level = if LEVELS.iter().any(|(l, _)| *l == level) { level } else { "normal" };
        let title = chars(title.trim(), 120);
        let title = if title.is_empty() { self.brand.clone() } else { title };
        let body = chars(body.trim(), 600);
        let sound = level != "silent";
        let (tag, mut data) = if reply {
            let mut d = json!({"title": title, "body": body, "alert": sound as i32});
            if let Some(id) = self.st.lock().unwrap().last_reply {
                d["event"] = json!(id);
            }
            ("reply".to_string(), d)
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
        self.fire(data, 3600, if reply { Only::OffChat } else { Only::Closed })
    }
    pub fn thread(self: &Arc<Self>, id: &str, name: &str, text: &str) -> usize {
        let data = json!({"kind": level_channel("normal"), "tag": format!("thread:{id}"), "thread": id, "title": chars(name, 120), "body": chars(text.trim(), 600), "alert": 1, "tab": "chat"});
        self.fire(data, 3600, Only::Closed)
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
}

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
pub const MAX_PLAIN: usize = 3993;
pub type Data = Map<String, Value>;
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
const PUSH_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_VAPID_JWTS: usize = 256;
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
#[derive(Clone, Copy)]
enum Delivery {
    Ok,
    Gone,
}
impl Delivery {
    fn as_str(self) -> &'static str {
        match self {
            Delivery::Ok => "ok",
            Delivery::Gone => "gone",
        }
    }
}
fn send_result(res: Result<Delivery, String>, what: &str) -> &'static str {
    match res {
        Ok(d) => d.as_str(),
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
        let res = async { let key = read_json(&self.key_path).ok_or("no service account key")?; let access = self.access(&key).await?; let msg = json!({"message": {"token": device_token, "data": data, "android": {"priority": "high", "ttl": format!("{ttl}s"), "collapse_key": data["tag"]}}}); let url = format!("{}/v1/projects/{}/messages:send", self.base, key["project_id"].as_str().unwrap_or("")); let r = crate::util::http_client().post(url).timeout(PUSH_TIMEOUT).json(&msg).bearer_auth(access).send().await.map_err(|e| e.to_string())?;
            let status = r.status().as_u16(); if status == 200 { return Ok(Delivery::Ok); } let body = r.text().await.unwrap_or_default(); if status == 404 || body.contains("UNREGISTERED") { return Ok(Delivery::Gone); } Err(format!("{status} {}", chars(&body, 300))) }.await;
        send_result(res, "fcm send")
    }
}
pub struct WebPush {
    key_path: PathBuf,
    contact: String,
    key: Mutex<Option<EcKey<Private>>>,
    pub_key: std::sync::OnceLock<String>,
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
        WebPush {
            key_path,
            contact,
            key: Mutex::new(None),
            pub_key: std::sync::OnceLock::new(),
            signer: Mutex::new(None),
            allow_loopback: false,
        }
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
        self.pub_key.get_or_init(|| b64url(&point(&self.key()))).clone()
    }
    fn jwt(&self, audience: &str) -> String {
        let mut s = self.signer.lock().unwrap();
        let signer = s.get_or_insert_with(|| JwtSigner::new(JwtAlg::Es256(self.key())));
        let t = now() as i64;
        let claims = json!({"aud": audience, "exp": t + 12 * 3600, "sub": self.contact});
        signer.sign(r#"{"typ": "JWT", "alg": "ES256"}"#, claims, audience, 12.0 * 3600.0)
    }
    pub async fn send(&self, sub: &Value, data: &Data, ttl: u64) -> &'static str {
        let res = async {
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
                200 | 201 | 202 | 204 => Ok(Delivery::Ok),
                404 | 410 => Ok(Delivery::Gone),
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
const STREAM_QUEUE: usize = 128;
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
        Arc::new(Push {
            events,
            auth,
            brand: crate::brand::normalize(Some(brand)),
            fcm,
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
            Value::Object(o) if o.contains_key("up") => "up",
            _ => "ws",
        }
    }
    pub fn can_send(&self, rec: &Value) -> bool {
        match Self::way(rec) {
            "fcm" => self.fcm.ready(),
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
        devices.iter().map(|d| { let dev = d["id"].as_str().unwrap_or("").to_string(); let name = d["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or(chars(&dev, 8)); json!({"phone": name, "open": s.is_open(&dev), "view": s.view.get(&dev).cloned().unwrap_or("chat".into()), "left": s.live.left.get(&dev)}) }).collect()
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
    fn case() -> Value {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/cases/webpush.json");
        serde_json::from_slice::<Value>(&std::fs::read(p).unwrap()).unwrap()["rfc8291"].clone()
    }
    fn unb(v: &Value) -> Vec<u8> {
        b64url_decode(&v.as_str().unwrap().split_whitespace().collect::<String>()).unwrap()
    }
    fn private(d: &[u8]) -> EcKey<Private> {
        let group = p256();
        let n = openssl::bn::BigNum::from_slice(d).unwrap();
        let mut pt = EcPoint::new(&group).unwrap();
        pt.mul_generator2(&group, &n, &mut BigNumContext::new().unwrap()).unwrap();
        EcKey::from_private_components(&group, &n, &pt).unwrap()
    }
    fn decrypt(body: &[u8], ua: &EcKey<Private>, auth: &[u8]) -> Vec<u8> {
        let (salt, rest) = body.split_at(16);
        let idlen = rest[4] as usize;
        let as_public = &rest[5..5 + idlen];
        let sealed = &rest[5 + idlen..];
        let mut ctx = BigNumContext::new().unwrap();
        let peer =
            EcKey::from_public_key(&p256(), &EcPoint::from_bytes(&p256(), as_public, &mut ctx).unwrap()).unwrap();
        let mine = PKey::from_ec_key(ua.clone()).unwrap();
        let peer = PKey::from_ec_key(peer).unwrap();
        let mut d = Deriver::new(&mine).unwrap();
        d.set_peer(&peer).unwrap();
        let ecdh = d.derive_to_vec().unwrap();
        let ikm = hkdf(auth, &ecdh, &[&b"WebPush: info\0"[..], point(ua).as_slice(), as_public].concat(), 32);
        let cek = hkdf(salt, &ikm, b"Content-Encoding: aes128gcm\0", 16);
        let nonce = hkdf(salt, &ikm, b"Content-Encoding: nonce\0", 12);
        let (ct, tag) = sealed.split_at(sealed.len() - 16);
        let plain = openssl::symm::decrypt_aead(openssl::symm::Cipher::aes_128_gcm(), &cek, Some(&nonce), &[], ct, tag)
            .unwrap();
        plain[..plain.len() - 1].to_vec()
    }
    #[test]
    fn rfc8291_example_byte_for_byte() {
        let c = case();
        let as_private = private(&unb(&c["as_private"]));
        assert_eq!(point(&as_private), unb(&c["as_public"]));
        let ua_private = private(&unb(&c["ua_private"]));
        let body = encrypt(
            &unb(&c["plain"]),
            &unb(&c["ua_public"]),
            &unb(&c["auth"]),
            Some(as_private),
            Some(&unb(&c["salt"])),
        )
        .unwrap();
        assert_eq!(body[..86], unb(&c["header"]));
        assert_eq!(body[86..], unb(&c["cipher"]));
        assert_eq!(decrypt(&body, &ua_private, &unb(&c["auth"])), unb(&c["plain"]));
    }
    #[test]
    fn messages_fit_in_4096_bytes() {
        let mut worst = Data::new();
        for (k, v) in [("kind", "approval"), ("tag", "approval"), ("title", &"x".repeat(120)), ("aid", "a1")] {
            worst.insert(k.into(), json!(v));
        }
        worst.insert("body".into(), json!("😀".repeat(1200)));
        let out = fit(&worst);
        let read: Value = serde_json::from_slice(&out).unwrap();
        assert!(
            out.len() <= MAX_PLAIN && read["title"] == worst["title"] && read["body"].as_str().unwrap().ends_with('…')
        );
        let ua = EcKey::generate(&p256()).unwrap();
        assert!(encrypt(&out, &point(&ua), b"0123456789abcdef", None, None).unwrap().len() <= 4096);
        let mut small = Data::new();
        small.insert("body".into(), json!("hi ü"));
        assert_eq!(fit(&small), "{\"body\":\"hi ü\"}".as_bytes());
    }
    #[test]
    fn a_secret_card_is_named_but_not_answered_from_a_notification() {
        let card = json!({"type": "approval", "aid": "a1", "who": "seimei", "action": "secret", "target": "ask you for a secret", "detail": "Home Assistant token\nfor the plugin", "secret": {"name": "ha_token", "label": "Home Assistant token", "reason": "for the plugin"}});
        let note = approval_note(&card, crate::brand::DEFAULT);
        let shown = (note["title"].as_str(), note["body"].as_str(), note["plain"].as_i64());
        assert_eq!(shown, (Some("seimei requested a secret"), Some("Home Assistant token"), Some(1)));
        assert!(note.get("aid").is_none() && note.get("perm").is_none(), "{note}");
        assert_eq!(approval_note(&card, "kuro")["title"].as_str(), Some("kuro requested a secret"));
    }
    #[test]
    fn endpoints_and_ways() {
        assert!(valid_endpoint("https://ntfy.example/upX"));
        assert!(valid_endpoint("http://localhost:8080/up"));
        assert!(!valid_endpoint_with("http://localhost:8080/up", false));
        assert!(!valid_endpoint_with("http://127.0.0.1:8080/up", false));
        assert!(!valid_endpoint("http://192.168.1.5/up"));
        assert!(!valid_endpoint("ftp://x/y"));
        assert_eq!(
            [json!("t"), json!({"up": "x"}), json!({"ws": "h"})].iter().map(Push::way).collect::<Vec<_>>(),
            ["fcm", "up", "ws"]
        );
    }
    #[test]
    fn the_vapid_key_is_kept_private_and_reused() {
        let dir = std::env::temp_dir().join(format!("seimei-vapid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let w = WebPush::new(dir.join("push-vapid.pem"), "http://localhost:8417");
        let k = w.public();
        assert_eq!(b64url_decode(&k).unwrap().len(), 65);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join("push-vapid.pem")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(WebPush::new(dir.join("push-vapid.pem"), "x").public(), k);
        assert_eq!(w.contact, "mailto:seimei@localhost");
        let jwt = w.jwt("https://push.example");
        let parts: Vec<&str> = jwt.split('.').collect();
        let sig = b64url_decode(parts[2]).unwrap();
        let s = EcdsaSig::from_private_components(
            openssl::bn::BigNum::from_slice(&sig[..32]).unwrap(),
            openssl::bn::BigNum::from_slice(&sig[32..]).unwrap(),
        )
        .unwrap();
        let digest = openssl::sha::sha256(format!("{}.{}", parts[0], parts[1]).as_bytes());
        assert!(s.verify(&digest, &w.key()).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn the_stream_keeps_the_newest_per_tag_until_a_phone_connects() {
        let s = Stream::default();
        let msg = |tag: &str, title: &str| {
            let Value::Object(m) = json!({"tag": tag, "title": title}) else { unreachable!() };
            m
        };
        s.send("W", &msg("ping", "old"), 60);
        s.send("W", &msg("ping", "hi"), 60);
        s.send("W", &msg("gone", "x"), 0);
        let (id, mut rx) = s.connect("W");
        let first: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(first["title"], "hi");
        assert!(rx.try_recv().is_err(), "the expired one is not sent");
        s.send("W", &msg("approval", "now"), 60);
        assert_eq!(serde_json::from_str::<Value>(&rx.try_recv().unwrap()).unwrap()["title"], "now");
        s.disconnect("W", id);
        s.send("W", &msg("ping", "later"), 60);
        assert_eq!(s.waiting("W"), ["ping"]);
        s.drop_device("W");
        assert!(s.waiting("W").is_empty());
        s.send("W", &msg("approval:1", "x"), 0);
        s.send("W", &msg("approval:2", "y"), 60);
        assert_eq!(s.waiting("W"), ["approval:2"]);
    }
    #[tokio::test]
    async fn close_all_ends_every_open_stream() {
        let s = Stream::default();
        let (_, mut rx1) = s.connect("phone-1");
        let (_, mut rx2) = s.connect("phone-2");
        assert_eq!(s.live_devices().len(), 2);
        s.close_all();
        assert!(s.live_devices().is_empty());
        assert!(rx1.recv().await.is_none());
        assert!(rx2.recv().await.is_none());
    }
    #[test]
    fn a_vapid_key_that_does_not_parse_is_replaced_for_good() {
        let dir = std::env::temp_dir().join(format!("seimei-vapid-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("push-vapid.pem"), "-----BEGIN PRIVATE KEY-----\ncut sh").unwrap();
        let k = WebPush::new(dir.join("push-vapid.pem"), "x").public();
        assert_eq!(WebPush::new(dir.join("push-vapid.pem"), "x").public(), k, "the next start keeps it");
        assert!(std::fs::read_to_string(dir.join("push-vapid.pem.bad")).unwrap().ends_with("cut sh"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! Login: password, passkeys, cookie sessions and paired phones.
use crate::util::{
    b64url, b64url_decode, chars, hex, now, random_bytes, random_string, same, save_json, sha256_hex, token_urlsafe,
    unhex,
};
use http::HeaderMap;
use openssl::{
    hash::MessageDigest,
    nid::Nid,
    pkey::{PKey, Public},
    sign::Verifier,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Mutex, RwLock, RwLockWriteGuard},
    time::Duration,
};
use url::Url;
use webauthn_rs::prelude::*;
pub const SESSION_DAYS: f64 = 30.0;
const CHALLENGE_SECONDS: f64 = 120.0;
pub const SCRYPT: (u64, u64, u64) = (1 << 17, 8, 1);
pub const MIN_PASSWORD: usize = 8;
pub fn password_problem(pw: &str) -> Option<String> {
    (pw.chars().count() < MIN_PASSWORD).then(|| format!("use at least {MIN_PASSWORD} characters"))
}
const FREE_FAILURES: u32 = 5;
const MAX_LOCK: f64 = 15.0 * 60.0;
const PAIR_SECONDS: f64 = 5.0 * 60.0;
const CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LEN: usize = 8;
const MAX_CLAIM_FAILURES: u32 = 10;
const DEVICE_SESSION_HOURS: f64 = 12.0;
const DEVICE_LOGIN: &[u8] = b"seimei device login\n";
const REAUTH_SECONDS: f64 = 10.0 * 60.0;
pub const MAX_PENDING: usize = 1000;
pub type Alarm = Box<dyn Fn(&str, &str) + Send + Sync>;
pub struct Auth {
    path: PathBuf,
    pub origin: String,
    pub rp_id: String,
    pub brand: String,
    pub secure: bool,
    pub cookie: &'static str,
    webauthn: Option<Webauthn>,
    scrypt: (u64, u64, u64),
    inner: RwLock<Inner>,
    password_lock: tokio::sync::Mutex<()>,
    alarm: Mutex<Option<Alarm>>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    password: Option<Password>,
    sessions: BTreeMap<String, Session>,
    passkeys: Vec<Key>,
    devices: Vec<Device>,
    pairing: Vec<Code>,
    #[serde(flatten)]
    other: Map<String, Value>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Password {
    n: u64,
    r: u64,
    p: u64,
    salt: String,
    hash: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub created: f64,
    pub exp: f64,
    pub how: String,
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub push: Option<Value>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Key {
    pub id: String,
    pub public_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passkey: Option<Passkey>,
    pub sign_count: u64,
    pub name: String,
    pub created: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    pub backup_eligible: bool,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub public_key: String,
    pub created: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub push: Option<Value>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Code {
    hash: String,
    exp: f64,
}
#[derive(Default)]
struct Inner {
    data: Data,
    mtime: Option<u128>,
    known: Option<Ids>,
    failures: u32,
    locked_until: f64,
    claim_failures: u32,
    challenges: Pending<Challenge>,
    nonces: Pending<String>,
    rung: Vec<(String, String)>,
    unreadable: Option<String>,
}
enum Challenge {
    Register(PasskeyRegistration),
    Login(DiscoverableAuthentication),
}
struct Pending<T> {
    order: VecDeque<(String, T, f64)>,
}
impl<T> Default for Pending<T> {
    fn default() -> Self {
        Pending { order: VecDeque::new() }
    }
}
impl<T> Pending<T> {
    fn put(&mut self, key: String, value: T, life: f64) {
        let t = now();
        self.order.retain(|(k, _, exp)| *exp > t && *k != key);
        while self.order.len() >= MAX_PENDING {
            self.order.pop_front();
        }
        self.order.push_back((key, value, t + life));
    }
    fn take(&mut self, key: &str) -> Option<T> {
        let i = self.order.iter().position(|(k, _, _)| k == key)?;
        let (_, v, exp) = self.order.remove(i)?;
        (exp >= now()).then_some(v)
    }
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.order.len()
    }
}
#[derive(Clone, PartialEq)]
struct Ids {
    sessions: HashMap<String, (Option<String>, i64)>,
    devices: HashMap<String, String>,
    passkeys: HashMap<String, String>,
    pairing: HashSet<String>,
    password: Option<String>,
}
fn session_fp(s: &Session) -> (Option<String>, i64) {
    (s.device.clone(), s.created.floor() as i64)
}
#[derive(Debug)]
pub struct AuthError(pub String);
impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
fn err<T>(s: &str) -> Result<T, AuthError> {
    Err(AuthError(s.into()))
}
pub fn scrypt(password: &str, salt: &[u8], (n, r, p): (u64, u64, u64)) -> Vec<u8> {
    let mut out = vec![0; 32];
    openssl::pkcs5::scrypt(password.as_bytes(), salt, n, r, p, 256 << 20, &mut out).expect("scrypt");
    crate::util::trim_heap();
    out
}
fn key(token: &str) -> String {
    sha256_hex(token.as_bytes())
}
impl Inner {
    fn ids(&self) -> Ids {
        let d = &self.data;
        Ids {
            sessions: d.sessions.iter().map(|(k, s)| (k.clone(), session_fp(s))).collect(),
            devices: d.devices.iter().map(|x| (x.id.clone(), x.public_key.clone())).collect(),
            passkeys: d.passkeys.iter().map(|x| (x.id.clone(), x.public_key.clone())).collect(),
            pairing: d.pairing.iter().map(|x| x.hash.clone()).collect(),
            password: d.password.as_ref().map(|p| p.hash.clone()),
        }
    }
    fn track(&mut self, f: impl FnOnce(&mut Ids)) {
        if let Some(k) = self.known.as_mut() {
            f(k);
        }
    }
    fn device(&self, id: &str) -> Option<&Device> {
        self.data.devices.iter().find(|d| d.id == id)
    }
    fn alarm(&mut self, title: &str, text: &str) {
        self.rung.push((title.into(), text.into()));
    }
}
impl Auth {
    pub fn new(state_dir: &std::path::Path, origin: &str) -> Auth {
        Self::with_brand(state_dir, origin, crate::brand::DEFAULT)
    }
    pub fn with_brand(state_dir: &std::path::Path, origin: &str, brand: &str) -> Auth {
        let brand = crate::brand::normalize(Some(brand));
        let url = Url::parse(origin).ok();
        let rp_id = url.as_ref().and_then(|u| u.host_str()).unwrap_or("localhost").to_string();
        let webauthn = url
            .as_ref()
            .and_then(|u| WebauthnBuilder::new(&rp_id, u).ok()?.rp_name(&brand).allow_any_port(true).build().ok());
        let secure = origin.starts_with("https://");
        let a = Auth {
            path: state_dir.join("auth.json"),
            origin: origin.into(),
            rp_id,
            brand,
            secure,
            cookie: if secure { "__Host-seimei" } else { "seimei" },
            webauthn,
            scrypt: SCRYPT,
            inner: RwLock::new(Inner::default()),
            password_lock: tokio::sync::Mutex::new(()),
            alarm: Mutex::new(None),
        };
        drop(a.lock());
        a
    }
    pub fn set_alarm(&self, alarm: Alarm) {
        *self.alarm.lock().unwrap() = Some(alarm);
    }
    pub fn alarm(&self, title: &str, text: &str) {
        if let Some(a) = &*self.alarm.lock().unwrap() {
            a(title, text);
        }
    }
    fn lock(&self) -> Guard<'_> {
        let mut g = self.inner.write().unwrap();
        let mtime = self.mtime();
        if mtime != g.mtime || g.known.is_none() {
            let (bytes, was_unreadable) =
                (mtime.and_then(|_| std::fs::read(&self.path).ok()), g.unreadable.take().is_some());
            g.data = match bytes.map(|b| serde_json::from_slice(&b)) {
                Some(Ok(data)) => data,
                Some(Err(e)) => {
                    eprintln!("seimei: auth.json does not parse ({e}); seimei saves nothing over it until it does");
                    g.unreadable = Some(e.to_string());
                    Data::default()
                }
                None => Data::default(),
            };
            g.mtime = mtime;
            if g.unreadable.is_some() {
                if g.known.is_some() && !was_unreadable {
                    g.alarm(
                        "auth.json became unreadable",
                        "Something on the server corrupted auth.json. Fix it or run seimei lockdown.",
                    );
                }
            } else if g.known.is_none() {
                g.known = Some(g.ids());
            } else {
                self.tripwire(&mut g);
            }
        }
        Guard { g: Some(g), auth: self }
    }
    fn tripwire(&self, g: &mut Inner) {
        fn diff<V: PartialEq>(now: &HashMap<String, V>, known: &HashMap<String, V>) -> HashSet<String> {
            now.iter().filter(|(k, v)| known.get(*k) != Some(*v)).map(|(k, _)| k.clone()).collect()
        }
        let (now_ids, known) = (g.ids(), g.known.clone().expect("loaded"));
        let forged = [
            diff(&now_ids.sessions, &known.sessions),
            diff(&now_ids.devices, &known.devices),
            diff(&now_ids.passkeys, &known.passkeys),
        ];
        let names = [("session", "sessions"), ("device", "devices"), ("passkey", "passkeys")];
        let what: Vec<String> = forged
            .iter()
            .zip(names)
            .filter(|(f, _)| !f.is_empty())
            .map(|(f, (one, many))| format!("{} {}", f.len(), if f.len() == 1 { one } else { many }))
            .collect();
        if !what.is_empty() {
            let total: usize = forged.iter().map(HashSet::len).sum();
            let pron = if total == 1 { "it" } else { "them" };
            g.data.sessions.retain(|k, _| !forged[0].contains(k));
            g.data.devices.retain(|x| !forged[1].contains(&x.id));
            g.data.passkeys.retain(|x| !forged[2].contains(&x.id));
            self.save(g);
            g.alarm("Unauthorized login data detected", &format!("Something on the server modified login data ({}) without signing in. {} rejected {pron}. If this was not you, run seimei lockdown and review recent agent activity.", what.join(", "), self.brand));
        }
        if !now_ids.pairing.is_subset(&known.pairing) {
            g.alarm("Pairing code created on the server", "If you did not run seimei pair, run seimei lockdown.");
        }
        if now_ids.password != known.password {
            g.alarm(
                &format!("{}'s password was changed on the server", self.brand),
                "If you did not run `seimei passwd`, run `seimei lockdown`.",
            );
        }
        let mut k = now_ids;
        k.sessions.retain(|s, _| !forged[0].contains(s));
        k.devices.retain(|s, _| !forged[1].contains(s));
        k.passkeys.retain(|s, _| !forged[2].contains(s));
        g.known = Some(k);
    }
    fn save(&self, g: &mut Inner) {
        if g.unreadable.is_some() {
            return;
        }
        save_json(&self.path, &g.data);
        g.mtime = self.mtime();
    }
    fn mtime(&self) -> Option<u128> {
        std::fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_nanos())
    }
    pub fn unreadable(&self) -> Option<String> {
        self.lock().unreadable.clone()
    }
    pub fn has_password(&self) -> bool {
        self.lock().data.password.is_some()
    }
    fn write_password(&self, g: &mut Inner, salt: &[u8], params: (u64, u64, u64), digest: &[u8]) {
        let hash = hex(digest);
        g.data.password = Some(Password { n: params.0, r: params.1, p: params.2, salt: hex(salt), hash: hash.clone() });
        g.track(|k| k.password = Some(hash));
        self.save(g);
    }
    pub fn set_password(&self, password: &str) {
        let salt = random_bytes(16);
        let digest = scrypt(password, &salt, self.scrypt);
        let mut g = self.lock();
        self.write_password(&mut g, &salt, self.scrypt, &digest);
    }
    pub async fn check_password(&self, password: &str) -> (bool, u64) {
        let _one = self.password_lock.lock().await;
        let (pw, locked_until) = {
            let g = self.lock();
            (g.data.password.clone(), g.locked_until)
        };
        let t = now();
        if t < locked_until {
            return (false, (locked_until - t) as u64 + 1);
        }
        let (mut ok, mut stale) = (false, false);
        if let Some(pw) = pw {
            let params = (pw.n, pw.r, pw.p);
            let (salt, want) = (unhex(&pw.salt).unwrap_or_default(), unhex(&pw.hash).unwrap_or_default());
            let given = password.to_string();
            let digest = tokio::task::spawn_blocking(move || scrypt(&given, &salt, params)).await.unwrap_or_default();
            ok = same(&digest, &want);
            stale = params != self.scrypt;
        }
        if ok {
            self.lock().failures = 0;
            if stale {
                let (salt, params, given) = (random_bytes(16), self.scrypt, password.to_string());
                let salt_for_hash = salt.clone();
                if let Ok(digest) = tokio::task::spawn_blocking(move || scrypt(&given, &salt_for_hash, params)).await {
                    let mut g = self.lock();
                    self.write_password(&mut g, &salt, params, &digest);
                }
            }
            return (true, 0);
        }
        let failures = {
            let mut g = self.lock();
            g.failures += 1;
            g.failures
        };
        tokio::time::sleep(Duration::from_millis(500)).await;
        if failures >= FREE_FAILURES {
            let wait = (2f64.powi((failures - FREE_FAILURES) as i32) * 30.0).min(MAX_LOCK);
            self.lock().locked_until = now() + wait;
            return (false, wait as u64);
        }
        (false, 0)
    }
    pub fn new_session(&self, how: &str, agent: &str, device: Option<&str>) -> String {
        let (token, t) = (token_urlsafe(32), now());
        let life = if device.is_some() { DEVICE_SESSION_HOURS * 3600.0 } else { SESSION_DAYS * 86400.0 };
        let mut g = self.lock();
        g.data.sessions.retain(|_, s| s.exp >= t);
        let s = Session {
            created: t,
            exp: t + life,
            how: how.into(),
            agent: chars(agent, 200),
            device: device.map(String::from),
            ..Session::default()
        };
        let (k, fp) = (key(&token), session_fp(&s));
        g.track(|ids| {
            ids.sessions.insert(k.clone(), fp);
        });
        g.data.sessions.insert(k, s);
        self.save(&mut g);
        token
    }
    pub fn bearer_str(headers: &HeaderMap) -> Option<&str> {
        let t = headers.get("authorization")?.to_str().ok()?.strip_prefix("Bearer ")?.trim();
        (!t.is_empty()).then_some(t)
    }
    pub fn bearer(headers: &HeaderMap) -> Option<String> {
        Self::bearer_str(headers).map(String::from)
    }
    fn token_str<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        Self::bearer_str(headers).or_else(|| cookie_value(headers, self.cookie))
    }
    fn live_session<'a>(data: &'a Data, k: &str) -> Option<&'a Session> {
        let s = data.sessions.get(k)?;
        (s.exp > now() && !s.device.as_ref().is_some_and(|d| data.devices.iter().all(|x| x.id != *d))).then_some(s)
    }
    fn with_session<R>(&self, headers: &HeaderMap, f: impl FnOnce(&str, &Session) -> R) -> Option<R> {
        let token = self.token_str(headers)?;
        let (k, mtime) = (key(token), self.mtime());
        {
            let r = self.inner.read().unwrap();
            if mtime == r.mtime && r.known.is_some() {
                return Some(f(&k, Self::live_session(&r.data, &k)?));
            }
        }
        let g = self.lock();
        Some(f(&k, Self::live_session(&g.data, &k)?))
    }
    pub fn current(&self, headers: &HeaderMap) -> Option<Session> {
        self.with_session(headers, |_, s| s.clone())
    }
    pub fn session(&self, headers: &HeaderMap) -> bool {
        self.with_session(headers, |_, _| ()).is_some()
    }
    pub fn device_of(&self, headers: &HeaderMap) -> Option<String> {
        self.with_session(headers, |_, s| s.device.clone()).flatten()
    }
    pub fn end_session(&self, headers: &HeaderMap) {
        if let Some(token) = self.token_str(headers) {
            let k = key(token);
            let mut g = self.lock();
            if g.data.sessions.remove(&k).is_some() {
                self.save(&mut g);
            }
        }
    }
    pub fn recent(&self, headers: &HeaderMap) -> bool {
        Self::bearer_str(headers).is_none()
            && self
                .with_session(headers, |_, s| s.device.is_none() && s.created > now() - REAUTH_SECONDS)
                .unwrap_or(false)
    }
    pub fn end_all_sessions(&self) {
        let mut g = self.lock();
        g.data.sessions.clear();
        self.save(&mut g);
    }
    fn cookie_header(&self, value: &str, max_age: u64, expires: &str) -> String {
        format!(
            "{}={value};{expires} HttpOnly; Max-Age={max_age}; Path=/; SameSite=Lax{}",
            self.cookie,
            if self.secure { "; Secure" } else { "" }
        )
    }
    pub fn set_cookie(&self, token: &str) -> String {
        self.cookie_header(token, (SESSION_DAYS * 86400.0) as u64, "")
    }
    pub fn del_cookie(&self) -> String {
        self.cookie_header("\"\"", 0, " expires=Thu, 01 Jan 1970 00:00:00 GMT;")
    }
    fn webauthn(&self) -> Result<&Webauthn, AuthError> {
        self.webauthn.as_ref().ok_or_else(|| AuthError(format!("passkeys need a valid origin, not {}", self.origin)))
    }
    pub fn passkey_count(&self) -> usize {
        self.lock().data.passkeys.len()
    }
    pub fn passkeys(&self) -> Vec<Key> {
        self.lock().data.passkeys.clone()
    }
    fn json_err(e: impl std::fmt::Display) -> AuthError {
        AuthError(e.to_string())
    }
    fn challenge_from(v: &Value) -> String {
        v["challenge"].as_str().unwrap_or("").to_string()
    }
    fn store_challenge(&self, opts: &mut Value, challenge: Challenge) -> Value {
        let c = Self::challenge_from(&opts["publicKey"]);
        self.lock().challenges.put(c, challenge, CHALLENGE_SECONDS);
        opts["publicKey"].take()
    }
    pub fn register_options(&self) -> Result<Value, AuthError> {
        let w = self.webauthn()?;
        let exclude: Vec<CredentialID> = {
            let g = self.lock();
            g.data.passkeys.iter().filter_map(|k| b64url_decode(&k.id)).map(Into::into).collect()
        };
        let (opts, state) = w
            .start_passkey_registration(Uuid::from_bytes(*b"seimei-owner\0\0\0\0"), "seimei", "seimei", Some(exclude))
            .map_err(Self::json_err)?;
        let mut opts = serde_json::to_value(opts).map_err(Self::json_err)?;
        opts["publicKey"]["authenticatorSelection"] =
            json!({"residentKey": "required", "requireResidentKey": true, "userVerification": "required"});
        Ok(self.store_challenge(&mut opts, Challenge::Register(state)))
    }
    fn take_challenge(&self, credential: &Value) -> Result<Challenge, AuthError> {
        let client = b64url_decode(credential["response"]["clientDataJSON"].as_str().unwrap_or(""))
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or_default();
        self.lock()
            .challenges
            .take(&Self::challenge_from(&client))
            .ok_or_else(|| AuthError("unknown or expired challenge".into()))
    }
    pub fn register_verify(&self, credential: &Value, name: &str) -> Result<(), AuthError> {
        let w = self.webauthn()?;
        let Challenge::Register(state) = self.take_challenge(credential)? else {
            return err("unknown or expired challenge");
        };
        let reg: RegisterPublicKeyCredential = serde_json::from_value(credential.clone()).map_err(Self::json_err)?;
        let pk = w.finish_passkey_registration(&reg, &state).map_err(Self::json_err)?;
        let (id, public_key) = (b64url(pk.cred_id().as_ref()), serde_json::to_string(&pk).unwrap_or_default());
        let cred: Credential = pk.clone().into();
        let mut g = self.lock();
        g.data.passkeys.push(Key {
            id: id.clone(),
            public_key: public_key.clone(),
            passkey: Some(pk),
            sign_count: cred.counter.into(),
            name: chars(name, 100),
            created: now(),
            backup_eligible: cred.backup_eligible,
            ..Key::default()
        });
        g.track(|ids| {
            ids.passkeys.insert(id, public_key);
        });
        self.save(&mut g);
        Ok(())
    }
    pub fn login_options(&self) -> Result<Value, AuthError> {
        let w = self.webauthn()?;
        let (opts, state) = w.start_discoverable_authentication().map_err(Self::json_err)?;
        let mut opts = serde_json::to_value(opts).map_err(Self::json_err)?;
        opts["publicKey"]["userVerification"] = json!("required");
        Ok(self.store_challenge(&mut opts, Challenge::Login(state)))
    }
    pub fn login_verify(&self, credential: &Value) -> Result<(), AuthError> {
        let w = self.webauthn()?;
        let id = credential["id"].as_str().unwrap_or("").to_string();
        let rec = {
            let g = self.lock();
            g.data.passkeys.iter().find(|k| k.id == id).cloned()
        };
        let Challenge::Login(state) = self.take_challenge(credential)? else {
            return err("unknown or expired challenge");
        };
        let Some(rec) = rec else { return err("unknown passkey") };
        let pk = rec.passkey.clone().ok_or_else(|| AuthError("unreadable passkey".into()))?;
        let reg: PublicKeyCredential = serde_json::from_value(credential.clone()).map_err(Self::json_err)?;
        let res =
            w.finish_discoverable_authentication(&reg, state, &[DiscoverableKey::from(&pk)]).map_err(Self::json_err)?;
        if !res.user_verified() {
            return err("user verification is required");
        }
        let mut g = self.lock();
        if let Some(k) = g.data.passkeys.iter_mut().find(|k| k.id == id) {
            k.sign_count = res.counter().into();
            k.used = Some(now());
            k.backup_eligible |= res.backup_eligible();
        }
        self.save(&mut g);
        Ok(())
    }
    pub fn clear_passkeys(&self) {
        let mut g = self.lock();
        g.data.passkeys.clear();
        self.save(&mut g);
    }
    pub fn pair_code(&self) -> (String, f64) {
        let (t, code) = (now(), random_string(CODE_ALPHABET, CODE_LEN));
        let hash = key(&code);
        let mut g = self.lock();
        g.data.pairing.retain(|c| c.exp > t);
        g.data.pairing.push(Code { hash: hash.clone(), exp: t + PAIR_SECONDS });
        g.track(|ids| {
            ids.pairing.insert(hash);
        });
        self.save(&mut g);
        (format!("{}-{}", &code[..4], &code[4..]), t + PAIR_SECONDS)
    }
    fn public_key(b64: &str) -> Result<PKey<Public>, AuthError> {
        let bad = || AuthError("the device key must be EC P-256".into());
        let key = PKey::public_key_from_der(&b64url_decode(b64).ok_or_else(bad)?).map_err(|_| bad())?;
        if key.ec_key().map_err(|_| bad())?.group().curve_name() != Some(Nid::X9_62_PRIME256V1) {
            return Err(bad());
        }
        Ok(key)
    }
    pub fn claim(&self, code: &str, name: &str, public_key: &str) -> Result<String, AuthError> {
        let t = now();
        let code: String = code.to_uppercase().chars().filter(|c| c.is_alphanumeric()).collect();
        let mut g = self.lock();
        let mut open: Vec<Code> = g.data.pairing.iter().filter(|c| c.exp > t).cloned().collect();
        let want = key(&code);
        let Some(i) = open.iter().position(|c| same(c.hash.as_bytes(), want.as_bytes())) else {
            g.claim_failures += 1;
            if g.claim_failures >= MAX_CLAIM_FAILURES {
                g.claim_failures = 0;
                g.data.pairing.clear();
                self.save(&mut g);
            }
            return err("wrong or expired code");
        };
        Self::public_key(public_key)?;
        g.claim_failures = 0;
        let trimmed = chars(name.trim(), 60);
        let (id, name) = (token_urlsafe(12), if trimmed.is_empty() { "phone".into() } else { trimmed });
        open.remove(i);
        g.data.pairing = open;
        g.data.devices.push(Device {
            id: id.clone(),
            name,
            public_key: public_key.into(),
            created: t,
            ..Device::default()
        });
        let (dev_id, dev_pk) = (id.clone(), public_key.to_string());
        g.track(|ids| {
            ids.devices.insert(dev_id, dev_pk);
        });
        self.save(&mut g);
        Ok(id)
    }
    pub fn device(&self, id: &str) -> Option<Device> {
        self.lock().device(id).cloned()
    }
    pub fn device_challenge(&self, device: &str) -> Result<String, AuthError> {
        let mut g = self.lock();
        if g.device(device).is_none() {
            return err("unknown device");
        }
        let nonce = token_urlsafe(32);
        g.nonces.put(nonce.clone(), device.into(), CHALLENGE_SECONDS);
        Ok(nonce)
    }
    pub fn device_login(&self, device: &str, nonce: &str, signature: &str, agent: &str) -> Result<String, AuthError> {
        let (owner, rec) = {
            let mut g = self.lock();
            (g.nonces.take(nonce), g.device(device).cloned())
        };
        let (Some(owner), Some(rec)) = (owner, rec) else { return err("unknown or expired challenge") };
        if owner != device {
            return err("unknown or expired challenge");
        }
        let key = Self::public_key(&rec.public_key)?;
        let sig = b64url_decode(signature).ok_or_else(|| AuthError("bad signature".into()))?;
        let mut v = Verifier::new(MessageDigest::sha256(), &key).map_err(|_| AuthError("bad signature".into()))?;
        if !v.verify_oneshot(&sig, &[DEVICE_LOGIN, nonce.as_bytes()].concat()).unwrap_or(false) {
            return err("bad signature");
        }
        {
            let mut g = self.lock();
            if let Some(d) = g.data.devices.iter_mut().find(|d| d.id == device) {
                d.used = Some(now());
            }
        }
        Ok(self.new_session("device", agent, Some(device)))
    }
    pub fn devices(&self) -> Vec<Value> {
        let g = self.lock();
        g.data.devices.iter().map(|d| json!({"id": d.id, "name": d.name, "created": d.created, "used": d.used, "push": d.push.as_ref().is_some_and(|p| p != "")})).collect()
    }
    fn push_record(rec: Option<Value>) -> Option<Value> {
        rec.filter(|w| !w.is_null() && w != "")
    }
    pub fn set_push(&self, device: &str, rec: Option<Value>) {
        if device.starts_with("b:") {
            return self.set_browser_push(device, rec);
        }
        let mut g = self.lock();
        let mut changed = false;
        for d in g.data.devices.iter_mut() {
            let want = if d.id == device {
                rec.clone()
            } else if d.push.is_some() && d.push == rec {
                None
            } else {
                d.push.clone()
            };
            let want = Self::push_record(want);
            if d.push != want {
                d.push = want;
                changed = true;
            }
        }
        if changed {
            self.save(&mut g);
        }
    }
    pub fn mark(&self, device: &str, feature: &str) {
        let mut g = self.lock();
        let Some(d) = g.data.devices.iter_mut().find(|d| d.id == device) else { return };
        if d.other.get(feature) == Some(&Value::Bool(true)) {
            return;
        }
        d.other.insert(feature.into(), Value::Bool(true));
        self.save(&mut g);
    }
    pub fn marked(&self, feature: &str) -> Vec<String> {
        let g = self.lock();
        g.data
            .devices
            .iter()
            .filter(|d| d.other.get(feature) == Some(&Value::Bool(true)))
            .map(|d| d.id.clone())
            .collect()
    }
    pub fn push_devices(&self) -> Vec<Value> {
        let g = self.lock();
        let t = now();
        let phones = g
            .data
            .devices
            .iter()
            .filter(|d| d.push.is_some())
            .map(|d| json!({"id": d.id, "name": d.name, "push": d.push}));
        let browsers = g
            .data
            .sessions
            .iter()
            .filter(|(_, s)| s.push.is_some() && s.exp > t)
            .map(|(k, s)| json!({"id": format!("b:{k}"), "push": s.push}));
        phones.chain(browsers).collect()
    }
    pub fn browser_of(&self, headers: &HeaderMap) -> Option<String> {
        self.with_session(headers, |k, s| s.device.is_none().then(|| format!("b:{k}"))).flatten()
    }
    pub fn client_of(&self, headers: &HeaderMap) -> Option<String> {
        self.with_session(headers, |k, s| s.device.clone().unwrap_or_else(|| format!("b:{k}")))
    }
    pub fn set_browser_push(&self, browser: &str, rec: Option<Value>) {
        let Some(k) = browser.strip_prefix("b:") else { return };
        let mut g = self.lock();
        let Some(s) = g.data.sessions.get_mut(k) else { return };
        if std::mem::replace(&mut s.push, rec.clone()) != rec {
            self.save(&mut g);
        }
    }
    pub fn lockdown(&self) {
        let mut g = self.lock();
        g.data.sessions.clear();
        g.data.passkeys.clear();
        g.data.devices.clear();
        g.data.pairing.clear();
        self.save(&mut g);
    }
    pub fn revoke(&self, device: &str) -> bool {
        let mut g = self.lock();
        let before = g.data.devices.len();
        g.data.devices.retain(|d| d.id != device);
        g.data.sessions.retain(|_, s| s.device.as_deref() != Some(device));
        let gone = g.data.devices.len() < before;
        self.save(&mut g);
        gone
    }
    #[cfg(test)]
    pub fn pending(&self) -> (usize, usize) {
        let g = self.lock();
        (g.challenges.len(), g.nonces.len())
    }
}
struct Guard<'a> {
    g: Option<RwLockWriteGuard<'a, Inner>>,
    auth: &'a Auth,
}
impl std::ops::Deref for Guard<'_> {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        self.g.as_ref().unwrap()
    }
}
impl std::ops::DerefMut for Guard<'_> {
    fn deref_mut(&mut self) -> &mut Inner {
        self.g.as_mut().unwrap()
    }
}
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let rung = std::mem::take(&mut self.g.as_mut().unwrap().rung);
        self.g = None;
        for (title, text) in rung {
            self.auth.alarm(&title, &text);
        }
    }
}
fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for h in headers.get_all("cookie") {
        for part in h.to_str().ok()?.split(';') {
            if let Some((k, v)) = part.trim().split_once('=')
                && k == name
            {
                return Some(v.trim_matches('"'));
            }
        }
    }
    None
}
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    cookie_value(headers, name).map(String::from)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn auth(name: &str) -> (Auth, PathBuf) {
        let dir = std::env::temp_dir().join(format!("seimei-auth-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = Auth::new(&dir, "http://localhost:8418");
        a.scrypt = (1 << 10, 8, 1);
        a.set_password("correct horse battery");
        (a, dir)
    }
    fn headers(token: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("cookie", format!("seimei={token}").parse().unwrap());
        h
    }
    fn ec() -> (PKey<openssl::pkey::Private>, String) {
        let ec = openssl::ec::EcKey::generate(&openssl::ec::EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap())
            .unwrap();
        let k = PKey::from_ec_key(ec).unwrap();
        let public = b64url(&k.public_key_to_der().unwrap());
        (k, public)
    }
    fn alarms(a: &Auth) -> std::sync::Arc<Mutex<Vec<String>>> {
        let rung = std::sync::Arc::new(Mutex::new(vec![]));
        let r = rung.clone();
        a.set_alarm(Box::new(move |t, _| r.lock().unwrap().push(t.to_string())));
        rung
    }
    #[test]
    fn a_mark_stays_with_its_phone() {
        let (a, dir) = auth("mark");
        let (_, public) = ec();
        let (code, _) = a.pair_code();
        let watch = a.claim(&code, "watch", &public).unwrap();
        assert!(a.marked("adb").is_empty());
        a.mark(&watch, "adb");
        a.mark("nobody", "adb");
        assert_eq!(a.marked("adb"), [watch.as_str()]);
        assert_eq!(Auth::new(&dir, "http://localhost:8418").marked("adb"), [watch.as_str()]);
        a.revoke(&watch);
        assert!(a.marked("adb").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn password_sessions_and_tripwire() {
        let (a, dir) = auth("pw");
        let rung = alarms(&a);
        assert_eq!(a.check_password("correct horse battery").await, (true, 0));
        let token = a.new_session("password", "ua", None);
        assert!(a.session(&headers(&token)));
        assert!(a.recent(&headers(&token)));
        let p = dir.join("auth.json");
        let mut d: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        d["sessions"][key("forged")] = json!({"created": now(), "exp": now() + 999.0, "how": "x", "agent": ""});
        std::thread::sleep(Duration::from_millis(10));
        std::fs::write(&p, d.to_string()).unwrap();
        assert!(!a.session(&headers("forged")));
        assert_eq!(*rung.lock().unwrap(), ["Unauthorized login data detected"]);
        assert!(a.session(&headers(&token)));
        a.lockdown();
        assert!(!a.session(&headers(&token)));
        assert!(a.has_password());
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn nothing_is_saved_over_an_auth_file_that_does_not_parse() {
        let (a, dir) = auth("unreadable");
        a.pair_code();
        let good = std::fs::read_to_string(dir.join("auth.json")).unwrap();
        let broken = format!("{},", good.trim_end());
        std::fs::write(dir.join("auth.json"), &broken).unwrap();
        let a = Auth::new(&dir, "http://localhost:8418");
        assert!(a.unreadable().is_some());
        a.set_password("another good password");
        a.pair_code();
        assert_eq!(std::fs::read_to_string(dir.join("auth.json")).unwrap(), broken);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("auth.json"), &good).unwrap();
        assert!(a.unreadable().is_none());
        assert!(a.has_password());
        assert_eq!(serde_json::from_str::<Value>(&good).unwrap()["pairing"].as_array().map(Vec::len), Some(1));
        a.pair_code();
        let now: Value = serde_json::from_slice(&std::fs::read(dir.join("auth.json")).unwrap()).unwrap();
        assert_eq!(now["pairing"].as_array().map(Vec::len), Some(2));
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[tokio::test]
    async fn throttle_locks_after_free_failures() {
        let (a, dir) = auth("throttle");
        for _ in 0..4 {
            assert_eq!(a.check_password("nope").await, (false, 0));
        }
        assert_eq!(a.check_password("nope").await, (false, 30));
        assert!(!a.check_password("correct horse battery").await.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn pairing_and_device_login() {
        let (a, dir) = auth("pair");
        let (k, public) = ec();
        assert!(a.claim("AAAA-AAAA", "x", &public).is_err());
        let (code, _) = a.pair_code();
        let dev = a.claim(&code.to_lowercase(), "  Pixel  ", &public).unwrap();
        assert_eq!(a.device(&dev).unwrap().name, "Pixel");
        assert!(a.claim(&code, "again", &public).is_err(), "single use");
        let nonce = a.device_challenge(&dev).unwrap();
        let mut s = openssl::sign::Signer::new(MessageDigest::sha256(), &k).unwrap();
        let sig = s.sign_oneshot_to_vec(&[DEVICE_LOGIN, nonce.as_bytes()].concat()).unwrap();
        let token = a.device_login(&dev, &nonce, &b64url(&sig), "app").unwrap();
        assert!(a.device_login(&dev, &nonce, &b64url(&sig), "app").is_err(), "a nonce is single use");
        assert_eq!(a.device_of(&headers(&token)).as_deref(), Some(dev.as_str()));
        assert!(!a.recent(&headers(&token)), "a phone cannot pair further phones");
        assert!(a.revoke(&dev));
        assert!(!a.session(&headers(&token)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[tokio::test]
    async fn an_old_file_loads_and_keeps_its_fields() {
        let dir = std::env::temp_dir().join(format!("seimei-auth-{}-old", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (salt, t) = (random_bytes(16), now().floor());
        let hash = hex(&scrypt("correct horse battery", &salt, (1 << 10, 8, 1)));
        let mut old = json!({"password": {"n": 1024, "r": 8, "p": 1, "salt": hex(&salt), "hash": hash}, "sessions": {}, "passkeys": [{"id": "cred", "public_key": "k", "sign_count": 3, "name": "mac", "created": t, "backup_eligible": false}], "devices": [{"id": "D1", "name": "Pixel", "public_key": "pk", "created": t, "used": t, "push": {"ws": "h"}, "label": "kept"}], "pairing": [], "later": {"kept": true}});
        old["sessions"][key("web")] = json!({"created": t, "exp": t + 999.0, "how": "password", "agent": "ua", "push": {"endpoint": "e", "expirationTime": null}});
        old["sessions"][key("app")] =
            json!({"created": t, "exp": t + 999.0, "how": "device", "agent": "app", "device": "D1"});
        std::fs::write(dir.join("auth.json"), old.to_string()).unwrap();
        let mut a = Auth::new(&dir, "http://localhost:8418");
        a.scrypt = (1 << 10, 8, 1);
        assert!(a.check_password("correct horse battery").await.0);
        assert!(a.browser_of(&headers("web")).is_some());
        assert_eq!(a.device_of(&headers("app")).as_deref(), Some("D1"));
        assert_eq!(a.push_devices().len(), 2);
        a.pair_code();
        let mut back: Value = serde_json::from_slice(&std::fs::read(dir.join("auth.json")).unwrap()).unwrap();
        back["pairing"] = json!([]);
        assert_eq!(back, old);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn pending_maps_are_capped() {
        let (a, dir) = auth("cap");
        let (code, _) = a.pair_code();
        let (_, public) = ec();
        let dev = a.claim(&code, "p", &public).unwrap();
        for _ in 0..MAX_PENDING + 5 {
            a.device_challenge(&dev).unwrap();
            a.login_options().unwrap();
        }
        assert_eq!(a.pending(), (MAX_PENDING, MAX_PENDING));
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn tripwire_survives_unreadable_blip_and_catches_in_place_key_swap() {
        let (a, dir) = auth("tripwire-hardened");
        let alarms = alarms(&a);
        let (code, _) = a.pair_code();
        let (_, pk1) = ec();
        let dev = a.claim(&code, "phone", &pk1).unwrap();
        let tok = a.new_session("device", "app", Some(&dev));
        assert!(a.session(&headers(&tok)));
        alarms.lock().unwrap().clear();
        let mut raw: Value = serde_json::from_slice(&std::fs::read(dir.join("auth.json")).unwrap()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("auth.json"), "{broken json").unwrap();
        assert!(a.unreadable().is_some());
        assert!(alarms.lock().unwrap().iter().any(|t| t.contains("unreadable")));
        let forged_tok = "forged-token-after-blip";
        raw["sessions"][key(forged_tok)] =
            json!({"created": now(), "exp": now() + 3600.0, "how": "password", "agent": "x"});
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("auth.json"), raw.to_string()).unwrap();
        assert!(!a.session(&headers(forged_tok)), "forged session after unreadable blip must be rejected");
        assert!(a.session(&headers(&tok)), "legitimate pre-existing session stays valid");
        assert!(alarms.lock().unwrap().iter().any(|t| t.contains("Unauthorized")));
        alarms.lock().unwrap().clear();
        let mut raw2: Value = serde_json::from_slice(&std::fs::read(dir.join("auth.json")).unwrap()).unwrap();
        raw2["devices"][0]["public_key"] = json!("swapped-key");
        raw2["sessions"][key(&tok)]["device"] = Value::Null;
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("auth.json"), raw2.to_string()).unwrap();
        assert!(a.device(&dev).is_none(), "device with swapped public_key must be rejected");
        assert!(!a.session(&headers(&tok)), "session with mutated device field must be rejected");
        assert!(alarms.lock().unwrap().iter().any(|t| t.contains("Unauthorized")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

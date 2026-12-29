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
    path::{Path, PathBuf},
    sync::{Mutex, RwLock, RwLockWriteGuard},
    time::Duration,
};
use url::Url;
use webauthn_rs::prelude::*;
pub const SESSION_DAYS: f64 = 30.0;
const CHALLENGE_SECONDS: f64 = 120.0;
pub const SCRYPT: (u64, u64, u64) = (1 << 17, 8, 1);
pub const MIN_PASSWORD: usize = 8;
const FREE_FAILURES: u32 = 5;
const MAX_LOCK: f64 = 15.0 * 60.0;
const PAIR_SECONDS: f64 = 5.0 * 60.0;
const CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
const DEVICE_SESSION_HOURS: f64 = 12.0;
const DEVICE_LOGIN: &[u8] = b"seimei device login\n";
const REAUTH_SECONDS: f64 = 10.0 * 60.0;
pub const MAX_PENDING: usize = 1000;
pub type Alarm = Box<dyn Fn(&str, &str) + Send + Sync>;
pub fn password_problem(pw: &str) -> Option<String> {
    (pw.chars().count() < MIN_PASSWORD).then(|| format!("use at least {MIN_PASSWORD} characters"))
}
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
type Pending<T> = VecDeque<(String, T, f64)>;
fn put<T>(p: &mut Pending<T>, key: String, value: T, life: f64) {
    let t = now();
    p.retain(|(k, _, exp)| *exp > t && *k != key);
    while p.len() >= MAX_PENDING {
        p.pop_front();
    }
    p.push_back((key, value, t + life));
}
fn take<T>(p: &mut Pending<T>, key: &str) -> Option<T> {
    let i = p.iter().position(|(k, _, _)| k == key)?;
    let (_, v, exp) = p.remove(i)?;
    (exp >= now()).then_some(v)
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
    pub fn new(state_dir: &Path, origin: &str) -> Auth {
        Self::with_brand(state_dir, origin, crate::brand::DEFAULT)
    }
    pub fn with_brand(state_dir: &Path, origin: &str, brand: &str) -> Auth {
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
            g.alarm(
                "Unauthorized login data detected",
                &format!(
                    "Something on the server modified login data ({}) without signing in. {} rejected {pron}. If this was not you, run seimei lockdown and review recent agent activity.",
                    what.join(", "),
                    self.brand
                ),
            );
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
    fn stored_passkey(rec: &Key) -> Option<Passkey> {
        if let Some(pk) = &rec.passkey {
            return Some(pk.clone());
        }
        let id = b64url_decode(&rec.id)?;
        let cose = b64url_decode(&rec.public_key)?;
        let value: serde_cbor_2::Value = serde_cbor_2::from_slice(&cose).ok()?;
        let cred = Credential {
            cred_id: id.into(),
            cred: COSEKey::try_from(&value).ok()?,
            counter: rec.sign_count as u32,
            transports: None,
            user_verified: true,
            backup_eligible: rec.backup_eligible,
            backup_state: false,
            registration_policy: webauthn_rs_proto::UserVerificationPolicy::Required,
            extensions: Default::default(),
            attestation: ParsedAttestation { data: ParsedAttestationData::None, metadata: AttestationMetadata::None },
            attestation_format: AttestationFormat::None,
        };
        Some(Passkey::from(cred))
    }
    fn json_err(e: impl std::fmt::Display) -> AuthError {
        AuthError(e.to_string())
    }
    fn challenge_from(v: &Value) -> String {
        v["challenge"].as_str().unwrap_or("").to_string()
    }
    fn store_challenge(&self, opts: &mut Value, challenge: Challenge) -> Value {
        let c = Self::challenge_from(&opts["publicKey"]);
        put(&mut self.lock().challenges, c, challenge, CHALLENGE_SECONDS);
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
        take(&mut self.lock().challenges, &Self::challenge_from(&client))
            .ok_or_else(|| AuthError("unknown or expired challenge".into()))
    }
    pub fn register_verify(&self, credential: &Value, name: &str) -> Result<(), AuthError> {
        let w = self.webauthn()?;
        let Challenge::Register(state) = self.take_challenge(credential)? else {
            return err("unknown or expired challenge");
        };
        let reg: RegisterPublicKeyCredential = serde_json::from_value(credential.clone()).map_err(Self::json_err)?;
        let pk = w.finish_passkey_registration(&reg, &state).map_err(Self::json_err)?;
        let cred: Credential = pk.clone().into();
        let id = b64url(cred.cred_id.as_ref());
        let public_key =
            cbor_cose(&cred.cred).map(|c| b64url(&c)).unwrap_or_else(|| serde_json::to_string(&pk).unwrap_or_default());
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
        let pk = Self::stored_passkey(&rec).ok_or_else(|| AuthError("unreadable passkey".into()))?;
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
        let (t, code) = (now(), random_string(CODE_ALPHABET, 8));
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
            if g.claim_failures >= 10 {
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
        put(&mut g.nonces, nonce.clone(), device.into(), CHALLENGE_SECONDS);
        Ok(nonce)
    }
    pub fn device_login(&self, device: &str, nonce: &str, signature: &str, agent: &str) -> Result<String, AuthError> {
        let (owner, rec) = {
            let mut g = self.lock();
            (take(&mut g.nonces, nonce), g.device(device).cloned())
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
        g.data
            .devices
            .iter()
            .map(|d| {
                json!({"id": d.id, "name": d.name, "created": d.created, "used": d.used, "push": d.push.as_ref().is_some_and(|p| p != "")})
            })
            .collect()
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
/// A COSE key back to its CBOR bytes, in the shape py_webauthn stored (kty, alg, then the key's own fields).
fn cbor_cose(key: &COSEKey) -> Option<Vec<u8>> {
    use serde_cbor_2::Value as C;
    let alg = C::Integer(key.type_ as i128);
    let mut m = BTreeMap::new();
    match &key.key {
        COSEKeyType::EC_EC2(k) => {
            m.insert(C::Integer(1), C::Integer(2));
            m.insert(C::Integer(3), alg);
            m.insert(C::Integer(-1), C::Integer(k.curve.clone() as i128));
            m.insert(C::Integer(-2), C::Bytes(k.x.to_vec()));
            m.insert(C::Integer(-3), C::Bytes(k.y.to_vec()));
        }
        COSEKeyType::RSA(k) => {
            m.insert(C::Integer(1), C::Integer(3));
            m.insert(C::Integer(3), alg);
            m.insert(C::Integer(-1), C::Bytes(k.n.to_vec()));
            m.insert(C::Integer(-2), C::Bytes(k.e.to_vec()));
        }
        COSEKeyType::EC_OKP(k) => {
            m.insert(C::Integer(1), C::Integer(1));
            m.insert(C::Integer(3), alg);
            m.insert(C::Integer(-1), C::Integer(k.curve.clone() as i128));
            m.insert(C::Integer(-2), C::Bytes(k.x.to_vec()));
        }
    }
    serde_cbor_2::to_vec(&C::Map(m)).ok()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stored_py_webauthn_key_loads() {
        let group = openssl::ec::EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
        let ec = openssl::ec::EcKey::generate(&group).unwrap();
        let (mut bx, mut by) = (openssl::bn::BigNum::new().unwrap(), openssl::bn::BigNum::new().unwrap());
        let mut ctx = openssl::bn::BigNumContext::new().unwrap();
        ec.public_key().affine_coordinates(&group, &mut bx, &mut by, &mut ctx).unwrap();
        let (x, y) = (bx.to_vec_padded(32).unwrap(), by.to_vec_padded(32).unwrap());
        let mut cose = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        cose.extend(x);
        cose.extend([0x22, 0x58, 0x20]);
        cose.extend(y);
        let rec: Key =
            serde_json::from_value(json!({"id": b64url(b"cred"), "public_key": b64url(&cose), "sign_count": 4}))
                .unwrap();
        assert!(rec.passkey.is_none());
        let pk = Auth::stored_passkey(&rec).expect("loads");
        let cred: Credential = pk.into();
        assert_eq!(cred.counter, 4);
        let back = cbor_cose(&cred.cred).unwrap();
        assert_eq!(
            serde_cbor_2::from_slice::<serde_cbor_2::Value>(&back).unwrap(),
            serde_cbor_2::from_slice::<serde_cbor_2::Value>(&cose).unwrap()
        );
    }
    fn headers(token: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("cookie", format!("seimei={token}").parse().unwrap());
        h
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn auth_flows() {
        let dir = std::env::temp_dir().join(format!("seimei-auth-flows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = Auth::new(&dir, "http://localhost:8418");
        a.scrypt = (1 << 10, 8, 1);
        a.set_password("correct horse battery");
        let rung = std::sync::Arc::new(Mutex::new(vec![]));
        let r = rung.clone();
        a.set_alarm(Box::new(move |t, _| r.lock().unwrap().push(t.to_string())));
        assert_eq!(a.check_password("correct horse battery").await, (true, 0));
        let token = a.new_session("password", "ua", None);
        assert!(a.session(&headers(&token)) && a.recent(&headers(&token)));
        let p = dir.join("auth.json");
        let mut raw: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        raw["sessions"][key("forged")] = json!({"created": now(), "exp": now() + 999.0, "how": "x", "agent": ""});
        std::thread::sleep(Duration::from_millis(10));
        std::fs::write(&p, raw.to_string()).unwrap();
        assert!(!a.session(&headers("forged")) && a.session(&headers(&token)));
        assert_eq!(*rung.lock().unwrap(), ["Unauthorized login data detected"]);
        let group = openssl::ec::EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
        let k = PKey::from_ec_key(openssl::ec::EcKey::generate(&group).unwrap()).unwrap();
        let public = b64url(&k.public_key_to_der().unwrap());
        let (code, _) = a.pair_code();
        let dev = a.claim(&code.to_lowercase(), "  Pixel  ", &public).unwrap();
        let nonce = a.device_challenge(&dev).unwrap();
        let mut s = openssl::sign::Signer::new(MessageDigest::sha256(), &k).unwrap();
        let sig = b64url(&s.sign_oneshot_to_vec(&[DEVICE_LOGIN, nonce.as_bytes()].concat()).unwrap());
        let dt = a.device_login(&dev, &nonce, &sig, "app").unwrap();
        assert!(a.device_login(&dev, &nonce, &sig, "app").is_err(), "nonce is single use");
        assert_eq!(a.device_of(&headers(&dt)).as_deref(), Some(dev.as_str()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

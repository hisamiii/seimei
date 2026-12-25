//! Login: a password set on the server, passkeys added after the first login, cookie sessions, and paired phones running the seimei app, which sign a challenge with a key kept in the phone's keystore.
//! Fields of auth.json this side does not know survive a save (the `other` maps).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, RwLock, RwLockWriteGuard};
use std::time::Duration;

use http::HeaderMap;
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::{PKey, Public};
use openssl::sign::Verifier;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use url::Url;
use webauthn_rs::prelude::*;

use crate::util::{
    b64url, b64url_decode, chars, hex, now, random_bytes, random_string, same, save_json, sha256_hex, token_urlsafe,
    unhex,
};

/// How long a browser login lasts; a paired phone's session is shorter and renews by signing a fresh challenge.
pub const SESSION_DAYS: f64 = 30.0;
const CHALLENGE_SECONDS: f64 = 120.0;
/// OWASP's minimum: 128 MiB and a few hundred ms per check, one check at a time.
/// Older hashes keep their own parameters and are redone at the next good login.
pub const SCRYPT: (u64, u64, u64) = (1 << 17, 8, 1);
/// The throttle bounds guessing, so 8 characters are enough (tests/cases/password.json).
pub const MIN_PASSWORD: usize = 8;

/// Why a new password is refused, or None.
pub fn password_problem(pw: &str) -> Option<String> {
    (pw.chars().count() < MIN_PASSWORD).then(|| format!("use at least {MIN_PASSWORD} characters"))
}

/// Password throttle: free attempts, then a doubling lockout.
/// Passkeys are not throttled, so someone guessing the password cannot lock the owner out.
const FREE_FAILURES: u32 = 5;
const MAX_LOCK: f64 = 15.0 * 60.0;
/// Pairing codes: short enough to type, single use, a few minutes. Too many wrong codes void every open code.
const PAIR_SECONDS: f64 = 5.0 * 60.0;
const CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LEN: usize = 8;
const MAX_CLAIM_FAILURES: u32 = 10;
/// The app holds its session in memory and logs in again with the fingerprint each time it opens.
const DEVICE_SESSION_HOURS: f64 = 12.0;
const DEVICE_LOGIN: &[u8] = b"seimei device login\n";
/// Adding a passkey or pairing a phone needs a login this recent: a borrowed session cannot make itself permanent.
const REAUTH_SECONDS: f64 = 10.0 * 60.0;
/// Open passkey challenges and device nonces kept at most; past it the oldest go.
pub const MAX_PENDING: usize = 1000;

/// Called with (title, text) when auth.json changed behind the server (forged entries, a new password or pairing code); the server logs and pushes it.
pub type Alarm = Box<dyn Fn(&str, &str) + Send + Sync>;

/// The login state in auth.json: the password hash, sessions, passkeys and paired phones.
/// Every method rereads the file when it changed on disk, so the CLI commands take effect on a running server.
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
    /// One password check at a time: guesses sent in parallel would all pass the lock check before any of them counted as a failure.
    password_lock: tokio::sync::Mutex<()>,
    alarm: Mutex<Option<Alarm>>,
}

/// auth.json.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    password: Option<Password>,
    /// By the hash of their token.
    sessions: BTreeMap<String, Session>,
    passkeys: Vec<Key>,
    devices: Vec<Device>,
    /// Open pairing codes.
    pairing: Vec<Code>,
    #[serde(flatten)]
    other: Map<String, Value>,
}

/// The scrypt hash of the password and its parameters.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Password {
    n: u64,
    r: u64,
    p: u64,
    salt: String,
    hash: String,
}

/// A logged-in browser or phone.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub created: f64,
    pub exp: f64,
    /// "password", "passkey" or "device".
    pub how: String,
    pub agent: String,
    /// The paired phone it belongs to; None for a browser.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// A browser's Web Push subscription.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub push: Option<Value>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

/// A passkey as py_webauthn stored it: the credential id and its COSE public key, both base64url.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Key {
    pub id: String,
    pub public_key: String,
    pub sign_count: u64,
    pub name: String,
    pub created: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    pub backup_eligible: bool,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

/// A paired phone: its keystore key (DER, base64url) and its push record.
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

/// A pairing code: only its hash is kept.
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
    /// The tripwire: what this server made or found at startup.
    known: Option<Ids>,
    failures: u32,
    locked_until: f64,
    claim_failures: u32,
    challenges: Pending<Challenge>,
    nonces: Pending<String>,
    /// Alarms raised while the lock was held, rung after it is let go.
    rung: Vec<(String, String)>,
    /// Why auth.json does not parse: nothing is saved over it until it does.
    unreadable: Option<String>,
}

enum Challenge {
    Register(PasskeyRegistration),
    Login(DiscoverableAuthentication),
}

/// Insertion-ordered map with expiry, capped at MAX_PENDING.
struct Pending<T> {
    order: VecDeque<String>,
    items: HashMap<String, (T, f64)>,
}

impl<T> Default for Pending<T> {
    fn default() -> Self {
        Pending { order: VecDeque::new(), items: HashMap::new() }
    }
}

impl<T> Pending<T> {
    fn put(&mut self, key: String, value: T, life: f64) {
        let t = now();
        self.items.retain(|_, v| v.1 > t);
        self.order.retain(|k| self.items.contains_key(k));
        while self.items.len() >= MAX_PENDING {
            if let Some(oldest) = self.order.pop_front() {
                self.items.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.items.insert(key, (value, t + life));
    }

    fn take(&mut self, key: &str) -> Option<T> {
        self.order.retain(|k| k != key);
        let (v, exp) = self.items.remove(key)?;
        (exp >= now()).then_some(v)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

#[derive(Clone, PartialEq)]
struct Ids {
    /// Session token hash -> immutable privilege fingerprint (device id + creation second).
    sessions: HashMap<String, (Option<String>, i64)>,
    /// Paired device id -> public key.
    devices: HashMap<String, String>,
    /// Passkey credential id -> public key.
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

/// Blocks for a few hundred ms and takes 128 MiB at the default parameters: call it off the async threads.
pub fn scrypt(password: &str, salt: &[u8], (n, r, p): (u64, u64, u64)) -> Vec<u8> {
    let mut out = vec![0; 32];
    openssl::pkcs5::scrypt(password.as_bytes(), salt, n, r, p, 256 << 20, &mut out).expect("scrypt");
    crate::util::trim_heap();
    out
}

fn key(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

/// SHA-256 hex digest formatted on the stack with no heap allocation.
fn key_stack(token: &str) -> [u8; 64] {
    const TABLE: &[u8; 16] = b"0123456789abcdef";
    let hash = openssl::sha::sha256(token.as_bytes());
    let mut out = [0u8; 64];
    for (i, &b) in hash.iter().enumerate() {
        out[i * 2] = TABLE[(b >> 4) as usize];
        out[i * 2 + 1] = TABLE[(b & 0x0f) as usize];
    }
    out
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

    /// Urgent: a phone paired, a passkey added, login data forged on the server.
    pub fn set_alarm(&self, alarm: Alarm) {
        *self.alarm.lock().unwrap() = Some(alarm);
    }

    /// No-op until the server sets an alarm.
    pub fn alarm(&self, title: &str, text: &str) {
        if let Some(a) = &*self.alarm.lock().unwrap() {
            a(title, text);
        }
    }

    /// The state, fresh from disk when the CLI (passwd, logout-all, passkeys --clear) or anyone else changed it.
    fn lock(&self) -> Guard<'_> {
        let mut g = self.inner.write().unwrap();
        let mtime = self.mtime();
        if mtime != g.mtime || g.known.is_none() {
            let bytes = mtime.and_then(|_| std::fs::read(&self.path).ok());
            let was_unreadable = g.unreadable.take().is_some();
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
            // Only initialize known from a readable file; keep pre-corruption known across unreadable intervals so an invalid-JSON blip cannot disarm the tripwire.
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

    /// Drops externally forged or mutated sessions, devices and passkeys from auth.json with an urgent alarm; reports external password or pairing-code edits.
    /// A tripwire against an agent minting or altering its own login, not a security boundary (see docs/security.md).
    fn tripwire(&self, g: &mut Inner) {
        let now_ids = g.ids();
        let known = g.known.clone().expect("loaded");
        let forged_sessions: HashSet<_> = now_ids
            .sessions
            .iter()
            .filter(|(k, fp)| known.sessions.get(*k) != Some(*fp))
            .map(|(k, _)| k.clone())
            .collect();
        let forged_devices: HashSet<_> = now_ids
            .devices
            .iter()
            .filter(|(id, pk)| known.devices.get(*id) != Some(*pk))
            .map(|(id, _)| id.clone())
            .collect();
        let forged_passkeys: HashSet<_> = now_ids
            .passkeys
            .iter()
            .filter(|(id, pk)| known.passkeys.get(*id) != Some(*pk))
            .map(|(id, _)| id.clone())
            .collect();
        let mut what = vec![];
        for (n, one, many) in [
            (forged_sessions.len(), "session", "sessions"),
            (forged_devices.len(), "device", "devices"),
            (forged_passkeys.len(), "passkey", "passkeys"),
        ] {
            if n > 0 {
                what.push(format!("{n} {}", if n == 1 { one } else { many }));
            }
        }
        if !what.is_empty() {
            let total = forged_sessions.len() + forged_devices.len() + forged_passkeys.len();
            let pron = if total == 1 { "it" } else { "them" };
            g.data.sessions.retain(|k, _| !forged_sessions.contains(k));
            g.data.devices.retain(|x| !forged_devices.contains(&x.id));
            g.data.passkeys.retain(|x| !forged_passkeys.contains(&x.id));
            self.save(g);
            g.alarm(
                "Unauthorized login data detected",
                &format!(
                    "Something on the server modified login data ({}) without signing in. {} rejected {pron}. If \
                     this was not you, run seimei lockdown and review recent agent activity.",
                    what.join(", "),
                    self.brand
                ),
            );
        }
        if !now_ids.pairing.is_subset(&known.pairing) {
            g.alarm(
                "Pairing code created on the server",
                "If you did not run seimei pair, run seimei lockdown.",
            );
        }
        if now_ids.password != known.password {
            g.alarm(
                &format!("{}'s password was changed on the server", self.brand),
                "If you did not run `seimei passwd`, run `seimei lockdown`.",
            );
        }
        let mut k = now_ids;
        k.sessions.retain(|s, _| !forged_sessions.contains(s));
        k.devices.retain(|s, _| !forged_devices.contains(s));
        k.passkeys.retain(|s, _| !forged_passkeys.contains(s));
        g.known = Some(k);
    }

    fn save(&self, g: &mut Inner) {
        if g.unreadable.is_some() {
            return;
        }
        save_json(&self.path, &g.data);
        g.mtime = self.mtime();
    }

    /// When auth.json last changed, to notice a change on disk.
    fn mtime(&self) -> Option<u128> {
        let t = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok()?;
        t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_nanos())
    }

    /// Why auth.json does not parse, when it does not: logins and changes wait until it is fixed.
    pub fn unreadable(&self) -> Option<String> {
        self.lock().unreadable.clone()
    }

    pub fn has_password(&self) -> bool {
        self.lock().data.password.is_some()
    }

    // ---------- password ----------

    /// Leaves the sessions alone; `seimei passwd` ends them itself.
    pub fn set_password(&self, password: &str) {
        let salt = random_bytes(16);
        let (n, r, p) = self.scrypt;
        let hash = hex(&scrypt(password, &salt, self.scrypt));
        let mut g = self.lock();
        g.data.password = Some(Password { n, r, p, salt: hex(&salt), hash: hash.clone() });
        g.track(|k| k.password = Some(hash));
        self.save(&mut g);
    }

    /// (ok, seconds to wait before the next try).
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
        let mut ok = false;
        let mut stale = false;
        if let Some(pw) = pw {
            let params = (pw.n, pw.r, pw.p);
            let salt = unhex(&pw.salt).unwrap_or_default();
            let want = unhex(&pw.hash).unwrap_or_default();
            let given = password.to_string();
            let digest = tokio::task::spawn_blocking(move || scrypt(&given, &salt, params)).await.unwrap_or_default();
            ok = same(&digest, &want);
            stale = params != self.scrypt;
        }
        if ok {
            self.lock().failures = 0;
            if stale {
                let salt = random_bytes(16);
                let params = self.scrypt;
                let given = password.to_string();
                let salt_for_hash = salt.clone();
                if let Ok(digest) = tokio::task::spawn_blocking(move || scrypt(&given, &salt_for_hash, params)).await {
                    let hash = hex(&digest);
                    let mut g = self.lock();
                    g.data.password = Some(Password { n: params.0, r: params.1, p: params.2, salt: hex(&salt), hash: hash.clone() });
                    g.track(|k| k.password = Some(hash));
                    self.save(&mut g);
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

    // ---------- sessions ----------

    /// The token of a new session (a cookie for browsers, a bearer token for phones). Expired sessions are pruned here.
    pub fn new_session(&self, how: &str, agent: &str, device: Option<&str>) -> String {
        let token = token_urlsafe(32);
        let t = now();
        let life = if device.is_some() { DEVICE_SESSION_HOURS * 3600.0 } else { SESSION_DAYS * 86400.0 };
        let mut g = self.lock();
        g.data.sessions.retain(|_, s| s.exp >= t);
        let (how, agent, device) = (how.into(), chars(agent, 200), device.map(String::from));
        let s = Session { created: t, exp: t + life, how, agent, device, ..Session::default() };
        let k = key(&token);
        let fp = session_fp(&s);
        g.track(|ids| {
            ids.sessions.insert(k.clone(), fp);
        });
        g.data.sessions.insert(k, s);
        self.save(&mut g);
        token
    }

    /// The token of an `Authorization: Bearer` header, if any.
    pub fn bearer_str(headers: &HeaderMap) -> Option<&str> {
        let h = headers.get("authorization")?.to_str().ok()?;
        let t = h.strip_prefix("Bearer ")?.trim();
        (!t.is_empty()).then_some(t)
    }

    /// The token of an `Authorization: Bearer` header, if any.
    pub fn bearer(headers: &HeaderMap) -> Option<String> {
        Self::bearer_str(headers).map(String::from)
    }

    fn token_str<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        Self::bearer_str(headers).or_else(|| cookie_str(headers, self.cookie))
    }

    /// Looks up the request's live session under a shared read lock on the common unmodified-file path.
    fn with_session<R>(&self, headers: &HeaderMap, f: impl FnOnce(&str, &Session) -> R) -> Option<R> {
        let token = self.token_str(headers)?;
        let key_buf = key_stack(token);
        let k = std::str::from_utf8(&key_buf).ok()?;
        let mtime = self.mtime();
        {
            let r = self.inner.read().unwrap();
            if mtime == r.mtime && r.known.is_some() {
                let s = r.data.sessions.get(k)?;
                if s.exp <= now() {
                    return None;
                }
                if let Some(d) = &s.device
                    && r.device(d).is_none()
                {
                    return None;
                }
                return Some(f(k, s));
            }
        }
        let g = self.lock();
        let s = g.data.sessions.get(k)?;
        if s.exp <= now() {
            return None;
        }
        if let Some(d) = &s.device
            && g.device(d).is_none()
        {
            return None;
        }
        Some(f(k, s))
    }

    /// The session record of a request, if it is logged in.
    pub fn current(&self, headers: &HeaderMap) -> Option<Session> {
        self.with_session(headers, |_, s| s.clone())
    }

    /// True when the request carries a live session token (bearer or cookie).
    pub fn session(&self, headers: &HeaderMap) -> bool {
        self.with_session(headers, |_, _| ()).is_some()
    }

    /// The paired phone a request comes from, if any.
    pub fn device_of(&self, headers: &HeaderMap) -> Option<String> {
        self.with_session(headers, |_, s| s.device.clone()).flatten()
    }

    /// Logs out the session of this request; unknown tokens are ignored.
    pub fn end_session(&self, headers: &HeaderMap) {
        if let Some(token) = self.token_str(headers) {
            let key_buf = key_stack(token);
            let k = std::str::from_utf8(&key_buf).unwrap_or("");
            let mut g = self.lock();
            if g.data.sessions.remove(k).is_some() {
                self.save(&mut g);
            }
        }
    }

    /// A browser session that logged in within REAUTH_SECONDS: needed to add a passkey or pair a phone.
    pub fn recent(&self, headers: &HeaderMap) -> bool {
        Self::bearer_str(headers).is_none()
            && self
                .with_session(headers, |_, s| s.device.is_none() && s.created > now() - REAUTH_SECONDS)
                .unwrap_or(false)
    }

    /// Logs out every browser and phone. Passkeys and paired phones stay.
    pub fn end_all_sessions(&self) {
        let mut g = self.lock();
        g.data.sessions.clear();
        self.save(&mut g);
    }

    /// Lax, not Strict: a link tapped in another app must still arrive logged in.
    /// POSTs are guarded by the Origin check instead.
    pub fn set_cookie(&self, token: &str) -> String {
        let secure = if self.secure { "; Secure" } else { "" };
        format!(
            "{}={token}; HttpOnly; Max-Age={}; Path=/; SameSite=Lax{secure}",
            self.cookie,
            (SESSION_DAYS * 86400.0) as u64
        )
    }

    /// The same flags as the cookie: a __Host- cookie is only replaced by a Secure one.
    pub fn del_cookie(&self) -> String {
        let secure = if self.secure { "; Secure" } else { "" };
        format!(
            "{}=\"\"; expires=Thu, 01 Jan 1970 00:00:00 GMT; HttpOnly; Max-Age=0; Path=/; SameSite=Lax{secure}",
            self.cookie
        )
    }

    // ---------- passkeys ----------

    fn webauthn(&self) -> Result<&Webauthn, AuthError> {
        self.webauthn.as_ref().ok_or_else(|| AuthError(format!("passkeys need a valid origin, not {}", self.origin)))
    }

    pub fn passkey_count(&self) -> usize {
        self.lock().data.passkeys.len()
    }

    /// The stored passkeys, for the CLI's listing.
    pub fn passkeys(&self) -> Vec<Key> {
        self.lock().data.passkeys.clone()
    }

    /// A stored passkey as webauthn-rs sees it. py_webauthn never stored the backup flag, so it may only go up
    /// (allow_backup_eligible_upgrade).
    fn stored_passkey(rec: &Key) -> Option<Passkey> {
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

    /// Starts adding a passkey: the WebAuthn options for the browser. The challenge expires after two minutes.
    pub fn register_options(&self) -> Result<Value, AuthError> {
        let w = self.webauthn()?;
        let exclude: Vec<CredentialID> = {
            let g = self.lock();
            g.data.passkeys.iter().filter_map(|k| b64url_decode(&k.id)).map(Into::into).collect()
        };
        let user = Uuid::from_bytes(*b"seimei-owner\0\0\0\0");
        let (opts, state) = w
            .start_passkey_registration(user, "seimei", "seimei", Some(exclude))
            .map_err(|e| AuthError(e.to_string()))?;
        let mut opts = serde_json::to_value(opts).map_err(|e| AuthError(e.to_string()))?;
        // As before: a discoverable credential with user verification, so the login needs no user name.
        opts["publicKey"]["authenticatorSelection"] =
            json!({"residentKey": "required", "requireResidentKey": true, "userVerification": "required"});
        let challenge = opts["publicKey"]["challenge"].as_str().unwrap_or("").to_string();
        self.lock().challenges.put(challenge, Challenge::Register(state), CHALLENGE_SECONDS);
        Ok(opts["publicKey"].take())
    }

    fn take_challenge(&self, credential: &Value) -> Result<Challenge, AuthError> {
        let client = b64url_decode(credential["response"]["clientDataJSON"].as_str().unwrap_or(""))
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or_default();
        let c = client["challenge"].as_str().unwrap_or("");
        self.lock().challenges.take(c).ok_or_else(|| AuthError("unknown or expired challenge".into()))
    }

    /// Finishes adding a passkey from the browser's answer to register_options.
    pub fn register_verify(&self, credential: &Value, name: &str) -> Result<(), AuthError> {
        let w = self.webauthn()?;
        let Challenge::Register(state) = self.take_challenge(credential)? else {
            return err("unknown or expired challenge");
        };
        let reg: RegisterPublicKeyCredential =
            serde_json::from_value(credential.clone()).map_err(|e| AuthError(e.to_string()))?;
        let pk = w.finish_passkey_registration(&reg, &state).map_err(|e| AuthError(e.to_string()))?;
        let cred: Credential = pk.into();
        let cose = cbor_cose(&cred.cred).ok_or_else(|| AuthError("unsupported key type".into()))?;
        let id = b64url(cred.cred_id.as_ref());
        let public_key = b64url(&cose);
        let mut g = self.lock();
        g.data.passkeys.push(Key {
            id: id.clone(),
            public_key: public_key.clone(),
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

    /// Starts a passkey login (discoverable, user verification required). The caller makes the session after login_verify.
    pub fn login_options(&self) -> Result<Value, AuthError> {
        let w = self.webauthn()?;
        let (opts, state) = w.start_discoverable_authentication().map_err(|e| AuthError(e.to_string()))?;
        let mut opts = serde_json::to_value(opts).map_err(|e| AuthError(e.to_string()))?;
        opts["publicKey"]["userVerification"] = json!("required");
        let challenge = opts["publicKey"]["challenge"].as_str().unwrap_or("").to_string();
        self.lock().challenges.put(challenge, Challenge::Login(state), CHALLENGE_SECONDS);
        Ok(opts["publicKey"].take())
    }

    /// Checks a passkey login against its challenge and the stored key; Ok means the caller may make a session.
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
        let reg: PublicKeyCredential =
            serde_json::from_value(credential.clone()).map_err(|e| AuthError(e.to_string()))?;
        let res = w
            .finish_discoverable_authentication(&reg, state, &[DiscoverableKey::from(&pk)])
            .map_err(|e| AuthError(e.to_string()))?;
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

    // ---------- paired phones ----------

    /// A one-time code the app trades for pairing its keystore key: ("ABCD-EFGH", expiry).
    pub fn pair_code(&self) -> (String, f64) {
        let t = now();
        let code = random_string(CODE_ALPHABET, CODE_LEN);
        let mut g = self.lock();
        g.data.pairing.retain(|c| c.exp > t);
        g.data.pairing.push(Code { hash: key(&code), exp: t + PAIR_SECONDS });
        let code_hash = key(&code);
        g.track(|ids| {
            ids.pairing.insert(code_hash);
        });
        self.save(&mut g);
        (format!("{}-{}", &code[..4], &code[4..]), t + PAIR_SECONDS)
    }

    fn public_key(b64: &str) -> Result<PKey<Public>, AuthError> {
        let bad = || AuthError("the device key must be EC P-256".into());
        let key = PKey::public_key_from_der(&b64url_decode(b64).ok_or_else(bad)?).map_err(|_| bad())?;
        let ec = key.ec_key().map_err(|_| bad())?;
        if ec.group().curve_name() != Some(Nid::X9_62_PRIME256V1) {
            return Err(bad());
        }
        Ok(key)
    }

    /// Pair a phone: a valid code plus its public key gives it a device id.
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
        let id = token_urlsafe(12);
        let name = if trimmed.is_empty() { "phone".into() } else { trimmed };
        let device = Device { id: id.clone(), name, public_key: public_key.into(), created: t, ..Device::default() };
        open.remove(i);
        g.data.pairing = open;
        g.data.devices.push(device);
        let dev_id = id.clone();
        let dev_pk = public_key.to_string();
        g.track(|ids| {
            ids.devices.insert(dev_id, dev_pk);
        });
        self.save(&mut g);
        Ok(id)
    }

    pub fn device(&self, id: &str) -> Option<Device> {
        self.lock().device(id).cloned()
    }

    /// A one-time nonce the paired phone signs with its keystore key to log in.
    pub fn device_challenge(&self, device: &str) -> Result<String, AuthError> {
        let mut g = self.lock();
        if g.device(device).is_none() {
            return err("unknown device");
        }
        let nonce = token_urlsafe(32);
        g.nonces.put(nonce.clone(), device.into(), CHALLENGE_SECONDS);
        Ok(nonce)
    }

    /// Checks the phone's signature over a nonce from device_challenge and returns a new phone session token.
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
        let msg = [DEVICE_LOGIN, nonce.as_bytes()].concat();
        if !v.verify_oneshot(&sig, &msg).unwrap_or(false) {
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

    /// For the page: no keys, no push records.
    pub fn devices(&self) -> Vec<Value> {
        let g = self.lock();
        (g.data.devices.iter())
            .map(|d| {
                json!({"id": d.id, "name": d.name, "created": d.created, "used": d.used,
                       "push": d.push.as_ref().is_some_and(|p| p != "")})
            })
            .collect()
    }

    /// The phone's push record (a Firebase token, a UnifiedPush endpoint or the background connection); None stops it.
    pub fn set_push(&self, device: &str, rec: Option<Value>) {
        if device.starts_with("b:") {
            return self.set_browser_push(device, rec);
        }
        let mut g = self.lock();
        let mut changed = false;
        for d in g.data.devices.iter_mut() {
            // A phone paired again keeps its token; the old pairing must not get the same pushes twice.
            let want = if d.id == device {
                rec.clone()
            } else if d.push.is_some() && d.push == rec {
                None
            } else {
                d.push.clone()
            };
            let want = want.filter(|w| !w.is_null() && w != "");
            if d.push != want {
                d.push = want;
                changed = true;
            }
        }
        if changed {
            self.save(&mut g);
        }
    }

    /// Marks a paired phone as running one of the app's features, like "adb" for the watch's adb relay; the mark goes with the pairing.
    pub fn mark(&self, device: &str, feature: &str) {
        let mut g = self.lock();
        let Some(d) = g.data.devices.iter_mut().find(|d| d.id == device) else { return };
        if d.other.get(feature) == Some(&Value::Bool(true)) {
            return;
        }
        d.other.insert(feature.into(), Value::Bool(true));
        self.save(&mut g);
    }

    /// The paired phones marked with this feature.
    pub fn marked(&self, feature: &str) -> Vec<String> {
        let g = self.lock();
        let on = |d: &&Device| d.other.get(feature) == Some(&Value::Bool(true));
        g.data.devices.iter().filter(on).map(|d| d.id.clone()).collect()
    }

    /// Phones and browsers with a push record: a browser's id is "b:" and its session's key.
    pub fn push_devices(&self) -> Vec<Value> {
        let g = self.lock();
        let phones = (g.data.devices.iter().filter(|d| d.push.is_some()))
            .map(|d| json!({"id": d.id, "name": d.name, "push": d.push}));
        let t = now();
        let browsers = (g.data.sessions.iter())
            .filter(|(_, s)| s.push.is_some() && s.exp > t)
            .map(|(k, s)| json!({"id": format!("b:{k}"), "push": s.push}));
        phones.chain(browsers).collect()
    }

    /// The browser a request comes from ("b:" and its session's key): a logged-in session that is not a phone's.
    pub fn browser_of(&self, headers: &HeaderMap) -> Option<String> {
        self.with_session(headers, |k, s| s.device.is_none().then(|| format!("b:{k}"))).flatten()
    }

    /// The phone id or browser id ("b:<key>") of a live session in one lookup.
    pub fn client_of(&self, headers: &HeaderMap) -> Option<String> {
        self.with_session(headers, |k, s| s.device.clone().unwrap_or_else(|| format!("b:{k}")))
    }

    /// A browser's push subscription (a Web Push endpoint and keys); None stops it. It ends with the session.
    pub fn set_browser_push(&self, browser: &str, rec: Option<Value>) {
        let Some(k) = browser.strip_prefix("b:") else { return };
        let mut g = self.lock();
        let Some(s) = g.data.sessions.get_mut(k) else { return };
        let changed = std::mem::replace(&mut s.push, rec.clone()) != rec;
        if changed {
            self.save(&mut g);
        }
    }

    /// After a leak: every session ends, every passkey and phone goes. The password stays (change it with passwd).
    pub fn lockdown(&self) {
        let mut g = self.lock();
        g.data.sessions.clear();
        g.data.passkeys.clear();
        g.data.devices.clear();
        g.data.pairing.clear();
        self.save(&mut g);
    }

    /// Unpairs a phone and ends its sessions; false when no such phone was paired.
    pub fn revoke(&self, device: &str) -> bool {
        let mut g = self.lock();
        let before = g.data.devices.len();
        g.data.devices.retain(|d| d.id != device);
        g.data.sessions.retain(|_, s| s.device.as_deref() != Some(device));
        let gone = g.data.devices.len() < before;
        self.save(&mut g);
        gone
    }

    /// Open passkey challenges and device nonces, for the cap's test.
    #[cfg(test)]
    pub fn pending(&self) -> (usize, usize) {
        let g = self.lock();
        (g.challenges.len(), g.nonces.len())
    }
}

/// The lock on the state; alarms raised under it ring once it is let go.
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

/// The value of one cookie in the request's Cookie headers, borrowed from `headers`.
fn cookie_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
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

/// The value of one cookie in the request's Cookie headers.
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    cookie_str(headers, name).map(String::from)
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

    #[test]
    fn a_stored_py_webauthn_key_loads() {
        // An ES256 COSE key as py_webauthn stores it (kty 2, alg -7, crv 1, x, y).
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
        let rec = json!({"id": b64url(b"cred"), "public_key": b64url(&cose), "sign_count": 4});
        let pk = Auth::stored_passkey(&serde_json::from_value(rec).unwrap()).expect("loads");
        let cred: Credential = pk.into();
        assert_eq!(cred.counter, 4);
        let back = cbor_cose(&cred.cred).unwrap();
        assert_eq!(
            serde_cbor_2::from_slice::<serde_cbor_2::Value>(&back).unwrap(),
            serde_cbor_2::from_slice::<serde_cbor_2::Value>(&cose).unwrap()
        );
    }

    #[test]
    fn a_mark_stays_with_its_phone() {
        let (a, dir) = auth("mark");
        let ec = openssl::ec::EcKey::generate(&openssl::ec::EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap())
            .unwrap();
        let public = b64url(&PKey::from_ec_key(ec).unwrap().public_key_to_der().unwrap());
        let (code, _) = a.pair_code();
        let watch = a.claim(&code, "watch", &public).unwrap();
        assert!(a.marked("adb").is_empty());
        a.mark(&watch, "adb");
        a.mark("nobody", "adb");
        assert_eq!(a.marked("adb"), [watch.as_str()]);
        // Kept on disk, and gone with the pairing.
        assert_eq!(Auth::new(&dir, "http://localhost:8418").marked("adb"), [watch.as_str()]);
        a.revoke(&watch);
        assert!(a.marked("adb").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn password_sessions_and_tripwire() {
        let (a, dir) = auth("pw");
        let rung = std::sync::Arc::new(Mutex::new(vec![]));
        let r = rung.clone();
        a.set_alarm(Box::new(move |t, _| r.lock().unwrap().push(t.to_string())));
        assert_eq!(a.check_password("correct horse battery").await, (true, 0));
        // The test cost is below the default: the good login redid the hash at the default cost... of this Auth.
        let token = a.new_session("password", "ua", None);
        assert!(a.session(&headers(&token)));
        assert!(a.recent(&headers(&token)));
        // Forged behind our back: refused, dropped, alarmed.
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
        // A hand edit leaves a trailing comma.
        let broken = format!("{},", good.trim_end());
        std::fs::write(dir.join("auth.json"), &broken).unwrap();
        let a = Auth::new(&dir, "http://localhost:8418");
        assert!(a.unreadable().is_some());
        a.set_password("another good password");
        a.pair_code();
        assert_eq!(std::fs::read_to_string(dir.join("auth.json")).unwrap(), broken);
        // Fixed by hand: its logins load as they were, not as forged ones.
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
        let ec = openssl::ec::EcKey::generate(&openssl::ec::EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap())
            .unwrap();
        let k = PKey::from_ec_key(ec).unwrap();
        let public = b64url(&k.public_key_to_der().unwrap());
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
        // Whole seconds: serde_json may not read back the last digit of a 17-digit float.
        let (salt, t) = (random_bytes(16), now().floor());
        let hash = hex(&scrypt("correct horse battery", &salt, (1 << 10, 8, 1)));
        // As the untyped code wrote it, plus fields this side does not know.
        let mut old = json!({
            "password": {"n": 1024, "r": 8, "p": 1, "salt": hex(&salt), "hash": hash},
            "sessions": {},
            "passkeys": [{"id": "cred", "public_key": "k", "sign_count": 3, "name": "mac", "created": t,
                          "backup_eligible": false}],
            "devices": [{"id": "D1", "name": "Pixel", "public_key": "pk", "created": t, "used": t, "push": {"ws": "h"},
                         "label": "kept"}],
            "pairing": [],
            "later": {"kept": true},
        });
        old["sessions"][key("web")] = json!({"created": t, "exp": t + 999.0, "how": "password", "agent": "ua",
                                             "push": {"endpoint": "e", "expirationTime": null}});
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
        let ec = openssl::ec::EcKey::generate(&openssl::ec::EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap())
            .unwrap();
        let public = b64url(&PKey::from_ec_key(ec).unwrap().public_key_to_der().unwrap());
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
        let alarms = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let alarms_cb = alarms.clone();
        a.set_alarm(Box::new(move |title, _| alarms_cb.lock().unwrap().push(title.to_string())));

        let (code, _) = a.pair_code();
        let ec1 = openssl::ec::EcKey::generate(&openssl::ec::EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap())
            .unwrap();
        let pk1 = b64url(&PKey::from_ec_key(ec1).unwrap().public_key_to_der().unwrap());
        let dev = a.claim(&code, "phone", &pk1).unwrap();
        let tok = a.new_session("device", "app", Some(&dev));
        assert!(a.session(&headers(&tok)));
        alarms.lock().unwrap().clear();

        // Corrupting auth.json then writing valid JSON with a forged session must NOT bypass tripwire.
        let mut raw: Value = serde_json::from_slice(&std::fs::read(dir.join("auth.json")).unwrap()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("auth.json"), "{broken json").unwrap();
        assert!(a.unreadable().is_some());
        assert!(alarms.lock().unwrap().iter().any(|t| t.contains("unreadable")));

        let forged_tok = "forged-token-after-blip";
        raw["sessions"][key(forged_tok)] = json!({"created": now(), "exp": now() + 3600.0, "how": "password", "agent": "x"});
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("auth.json"), raw.to_string()).unwrap();
        assert!(!a.session(&headers(forged_tok)), "forged session after unreadable blip must be rejected");
        assert!(a.session(&headers(&tok)), "legitimate pre-existing session stays valid");
        assert!(alarms.lock().unwrap().iter().any(|t| t.contains("Unauthorized")));

        // Swapping an existing device's public_key or stripping a session's device field triggers tripwire.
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

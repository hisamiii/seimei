//! The device key, the pairing and the login that make this computer a paired seimei device.

use std::fmt;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{DerSignature, SigningKey};
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey, LineEnding};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// The server checks the signature over these bytes followed by the nonce.
pub const LOGIN: &[u8] = b"seimei device login\n";
pub const AGENT: &str = concat!("seimei-desktop/", env!("CARGO_PKG_VERSION"));
pub const DEFAULT_BRAND: &str = "seimei";
const PAIRING: &str = "seimei.json";
const KEY: &str = "device.pem";
/// A device session ends after 12 h with no refresh: log in again an hour before.
const FRESH: Duration = Duration::from_secs(11 * 3600);
const SESSION: Duration = Duration::from_secs(12 * 3600);

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub fn normalize_brand(raw: Option<&str>) -> String {
    let clean: String = raw.unwrap_or("").chars().filter(|c| !c.is_control()).collect();
    let trimmed: String = clean.trim().chars().take(60).collect();
    if trimmed.is_empty() { DEFAULT_BRAND.into() } else { trimmed }
}

/// Human-readable name for this computer when pairing without an explicit label.
pub fn host_name() -> String {
    #[cfg(target_os = "macos")]
    let name = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok();
    #[cfg(all(unix, not(target_os = "macos")))]
    let name = fs::read_to_string("/proc/sys/kernel/hostname").ok();
    name.map(|n| n.trim().chars().take(60).collect::<String>())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "computer".into())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pairing {
    pub server: String,
    pub device: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Error {
    /// The server no longer knows this device.
    Unpaired,
    Status(u16, String),
    Network(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unpaired => f.write_str("This computer was unpaired."),
            Error::Status(421, _) => f.write_str("The server's config names another origin; use that address."),
            Error::Status(code, text) if text.is_empty() => write!(f, "The server answered HTTP {code}."),
            Error::Status(_, text) => f.write_str(text),
            Error::Network(e) => write!(f, "Couldn't reach the server: {e}"),
        }
    }
}

/// The server's address as typed: https, or http on this computer only; a path prefix stays.
pub fn normalize(input: &str) -> Result<String, String> {
    let text = input.trim();
    if text.is_empty() {
        return Err("Type the server's address.".into());
    }
    let full = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    let bad = || "That isn't a server address.".to_string();
    let url = url::Url::parse(&full).map_err(|_| bad())?;
    let host = url.host_str().ok_or_else(bad)?;
    match url.scheme() {
        "https" => {}
        "http" if matches!(host, "localhost" | "127.0.0.1" | "[::1]") => {}
        "http" => return Err("Needs an https address: http works only for localhost.".into()),
        _ => return Err(bad()),
    }
    Ok(format!("{}{}", url.origin().ascii_serialization(), url.path().trim_end_matches('/')))
}

pub fn ws_url(base: &str, path: &str) -> String {
    let rest = base.strip_prefix("https://").map(|r| format!("wss://{r}"));
    let rest = rest.or_else(|| base.strip_prefix("http://").map(|r| format!("ws://{r}")));
    format!("{}/{path}", rest.unwrap_or_else(|| base.to_string()))
}

pub fn new_key() -> SigningKey {
    SigningKey::random(&mut rand_core::OsRng)
}

/// The public key as the server stores it: base64url of the SPKI DER.
pub fn public_key(key: &SigningKey) -> String {
    let der = key.verifying_key().to_public_key_der().expect("a P-256 key encodes");
    URL_SAFE_NO_PAD.encode(der.as_bytes())
}

pub fn login_message(nonce: &str) -> Vec<u8> {
    [LOGIN, nonce.as_bytes()].concat()
}

/// ECDSA P-256 with SHA-256 over the login message, DER and base64url: what the server verifies.
pub fn sign(key: &SigningKey, nonce: &str) -> String {
    let sig: DerSignature = key.sign(&login_message(nonce));
    URL_SAFE_NO_PAD.encode(sig.as_bytes())
}

pub fn load_pairing(dir: &Path) -> Option<Pairing> {
    serde_json::from_slice(&fs::read(dir.join(PAIRING)).ok()?).ok()
}

pub fn load(dir: &Path) -> Option<(Pairing, SigningKey)> {
    let pairing = load_pairing(dir)?;
    let key = SigningKey::from_pkcs8_pem(&fs::read_to_string(dir.join(KEY)).ok()?).ok()?;
    Some((pairing, key))
}

pub fn save(dir: &Path, pairing: &Pairing, key: &SigningKey) -> Result<(), String> {
    let pem = key.to_pkcs8_pem(LineEnding::LF).map_err(|e| e.to_string())?;
    write(&dir.join(KEY), pem.as_bytes(), true)?;
    let text = serde_json::to_vec_pretty(pairing).map_err(|e| e.to_string())?;
    write(&dir.join(PAIRING), &text, false)
}

pub fn forget(dir: &Path) {
    let _ = fs::remove_file(dir.join(PAIRING));
    let _ = fs::remove_file(dir.join(KEY));
}

static TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Writes a file atomically via a freshly created same-dir temp file; a private file is 0600 from creation.
pub fn write(path: &Path, bytes: &[u8], private: bool) -> Result<(), String> {
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let seq = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_name = format!(".{file_name}.{}.{seq}.tmp", std::process::id());
    let tmp = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => std::path::PathBuf::from(tmp_name),
    };
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let done = options.open(&tmp).and_then(|mut f| {
        use std::io::Write;
        f.write_all(bytes)?;
        f.sync_all()
    });
    match done.and_then(|_| fs::rename(&tmp, path)) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(format!("{}: {e}", path.display()))
        }
    }
}

/// An error with its causes: reqwest's own text alone says only "error sending request".
fn chain(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        text = format!("{text}: {c}");
        cause = c.source();
    }
    text
}

pub struct Server {
    pub base: String,
    http: reqwest::Client,
}

impl Server {
    pub fn new(base: &str) -> Server {
        let http = reqwest::Client::builder()
            .user_agent(AGENT)
            .default_headers(crate::api::desktop_default_headers())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()
            .expect("the TLS backend loads");
        Server { base: base.to_string(), http }
    }

    /// A GET, or a POST of `body`; app calls send a bearer and JSON, so they need no Origin.
    pub async fn send(&self, path: &str, token: Option<&str>, body: Option<Value>) -> Result<Value, Error> {
        let url = format!("{}/{path}", self.base);
        let mut req = match body {
            Some(body) => self.http.post(url).json(&body),
            None => self.http.get(url),
        };
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        let res = req.send().await.map_err(|e| Error::Network(chain(&e.without_url())))?;
        let code = res.status().as_u16();
        let text = res.text().await.unwrap_or_default();
        let parsed = serde_json::from_str::<Value>(&text).ok();
        if (200..300).contains(&code) {
            return Ok(parsed.unwrap_or(Value::Null));
        }
        let error = parsed.and_then(|v| v["error"].as_str().map(String::from));
        Err(Error::Status(code, error.unwrap_or_else(|| text.trim().chars().take(200).collect())))
    }

    pub async fn hello(&self) -> Result<String, String> {
        let not = || format!("{} isn't a {DEFAULT_BRAND} server.", self.base);
        match self.send("api/hello", None, None).await {
            Ok(v) if v.get("seimei").is_some() => Ok(normalize_brand(v["name"].as_str())),
            Err(e @ Error::Status(421, _)) => Err(e.to_string()),
            Ok(_) | Err(Error::Status(..)) => Err(not()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub async fn claim(&self, code: &str, name: &str, key: &SigningKey) -> Result<String, String> {
        let body = json!({"code": code, "name": name, "public_key": public_key(key)});
        match self.send("api/devices/claim", None, Some(body)).await {
            Ok(v) => v["device"].as_str().map(String::from).ok_or_else(|| "The server sent no device id.".into()),
            Err(Error::Status(401, _)) => Err("Wrong or expired code: get a new one.".into()),
            Err(Error::Status(403, _)) => {
                Err("The server refused this address. Use the one its config gives as origin.".into())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    pub async fn login(&self, device: &str, key: &SigningKey) -> Result<String, Error> {
        let nonce = match self.send("api/devices/challenge", None, Some(json!({"device": device}))).await {
            Ok(v) => v["nonce"].as_str().unwrap_or_default().to_string(),
            Err(Error::Status(401, text)) if text == "unknown device" => return Err(Error::Unpaired),
            Err(e) => return Err(e),
        };
        let body = json!({"device": device, "nonce": nonce, "signature": sign(key, &nonce)});
        let v = self.send("api/devices/login", None, Some(body)).await?;
        v["token"].as_str().map(String::from).ok_or_else(|| Error::Status(200, "The server sent no token.".into()))
    }
}

#[derive(Default)]
struct Token {
    value: String,
    at: Option<SystemTime>,
    refused: bool,
}

/// What runs after each login with the new token; the flag says the old session may have ended under the page.
pub type OnLogin = Box<dyn Fn(&str, bool) + Send + Sync>;

/// A paired device's logins. Wall-clock ages: a monotonic clock stops while the computer sleeps.
pub struct Session {
    pub pairing: Pairing,
    pub server: Server,
    key: SigningKey,
    token: tokio::sync::Mutex<Token>,
    on_login: OnLogin,
}

impl Session {
    pub fn new(pairing: Pairing, key: SigningKey, on_login: OnLogin) -> Session {
        let server = Server::new(&pairing.server);
        Session { pairing, server, key, token: Default::default(), on_login }
    }

    /// The token, after a login when there is none yet, it is 11 h old or the server refused it.
    pub async fn token(&self) -> Result<String, Error> {
        let mut t = self.token.lock().await;
        let age = t.at.map(|at| at.elapsed().unwrap_or_default());
        if age.is_some_and(|age| age < FRESH) && !t.refused {
            return Ok(t.value.clone());
        }
        let token = self.server.login(&self.pairing.device, &self.key).await?;
        let ended = t.refused || age.is_some_and(|age| age >= SESSION);
        *t = Token { value: token.clone(), at: Some(SystemTime::now()), refused: false };
        drop(t);
        (self.on_login)(&token, ended);
        Ok(token)
    }

    /// The token of the last login, without logging in; None while a login is under way.
    pub fn cached(&self) -> Option<String> {
        self.token.try_lock().ok().map(|t| t.value.clone())
    }

    /// Marks a token the server refused, unless a newer one already replaced it.
    pub async fn refused(&self, token: &str) {
        let mut t = self.token.lock().await;
        if t.value == token {
            t.refused = true;
        }
    }

    /// A POST with the bearer; a refused token gets one more login.
    pub async fn post(&self, path: &str, body: Value) -> Result<Value, Error> {
        let mut last = Error::Status(401, String::new());
        let mut body = Some(body);
        for attempt in 0..2 {
            let token = self.token().await?;
            let payload = if attempt == 0 { body.clone() } else { body.take() };
            match self.server.send(path, Some(&token), payload).await {
                Err(Error::Status(401, text)) => {
                    self.refused(&token).await;
                    last = Error::Status(401, text);
                }
                other => return other,
            }
        }
        Err(last)
    }
}

/// Opens a WebSocket of the server with an Authorization header; Host comes from the URL.
pub async fn connect(url: &str, auth: &str) -> Result<Socket, Error> {
    let mut req = url.into_client_request().map_err(|e| Error::Network(e.to_string()))?;
    let value = HeaderValue::from_str(auth).map_err(|e| Error::Network(e.to_string()))?;
    req.headers_mut().insert("authorization", value);
    req.headers_mut().insert("user-agent", HeaderValue::from_static(AGENT));
    let mut cfg = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
    cfg.max_message_size = Some(4 << 20);
    cfg.max_frame_size = Some(1 << 20);
    let open = tokio::time::timeout(
        Duration::from_secs(20),
        tokio_tungstenite::connect_async_with_config(req, Some(cfg), false),
    )
    .await;
    match open {
        Err(_) => Err(Error::Network("timed out".into())),
        Ok(Ok((ws, _))) => Ok(ws),
        Ok(Err(tokio_tungstenite::tungstenite::Error::Http(res))) => {
            Err(Error::Status(res.status().as_u16(), String::new()))
        }
        Ok(Err(e)) => Err(Error::Network(chain(&e))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Verifier;
    use p256::ecdsa::{Signature, VerifyingKey};
    use p256::pkcs8::DecodePublicKey;

    #[test]
    fn addresses() {
        let cases = [
            ("seimei.example.com", Ok("https://seimei.example.com")),
            ("  https://seimei.example.com/  ", Ok("https://seimei.example.com")),
            ("https://seimei.example.com:8443/seimei/#chat", Ok("https://seimei.example.com:8443/seimei")),
            ("https://user:pw@seimei.example.com/?a=1", Ok("https://seimei.example.com")),
            ("https://SEIMEI.example.com", Ok("https://seimei.example.com")),
            ("http://localhost:8417/", Ok("http://localhost:8417")),
            ("http://127.0.0.1:8417", Ok("http://127.0.0.1:8417")),
            ("http://[::1]:8417", Ok("http://[::1]:8417")),
            ("http://seimei.example.com", Err("Needs an https address: http works only for localhost.")),
            ("ftp://seimei.example.com", Err("That isn't a server address.")),
            ("https://", Err("That isn't a server address.")),
            ("", Err("Type the server's address.")),
        ];
        for (input, want) in cases {
            assert_eq!(normalize(input), want.map(String::from).map_err(String::from), "{input}");
        }
    }

    #[test]
    fn socket_addresses() {
        assert_eq!(ws_url("https://h.example:8443/p", "api/push/ws"), "wss://h.example:8443/p/api/push/ws");
        assert_eq!(ws_url("http://localhost:8417", "api/push/ws"), "ws://localhost:8417/api/push/ws");
    }

    #[test]
    fn login_bytes() {
        assert_eq!(login_message("n0nce-_"), b"seimei device login\nn0nce-_".to_vec());
    }

    #[test]
    fn sign_and_verify() {
        let key = new_key();
        let der = URL_SAFE_NO_PAD.decode(public_key(&key)).unwrap();
        let public = VerifyingKey::from_public_key_der(&der).unwrap();
        let sig = Signature::from_der(&URL_SAFE_NO_PAD.decode(sign(&key, "abc")).unwrap()).unwrap();
        assert!(public.verify(&login_message("abc"), &sig).is_ok());
        assert!(public.verify(&login_message("abd"), &sig).is_err());
    }

    #[test]
    fn saved_pairing() {
        let dir = std::env::temp_dir().join(format!("seimei-desktop-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let key = new_key();
        let pairing = Pairing {
            server: "https://h.example".into(),
            device: "d1".into(),
            name: "desk".into(),
            brand: Some("kuro".into()),
        };
        save(&dir, &pairing, &key).unwrap();
        let (back, back_key) = load(&dir).unwrap();
        assert_eq!(back, pairing);
        assert_eq!(public_key(&back_key), public_key(&key));
        // Older seimei.json files without a brand field still deserialize cleanly.
        let legacy: Pairing =
            serde_json::from_str(r#"{"server":"https://h.example","device":"d1","name":"desk"}"#).unwrap();
        assert_eq!(legacy.brand, None);
        assert_eq!(normalize_brand(legacy.brand.as_deref()), "seimei");
        assert_eq!(normalize_brand(Some("  kuro \n")), "kuro");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dir.join(KEY)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        forget(&dir);
        assert!(load(&dir).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn server_sends_desktop_client_header() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).await.unwrap();
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok\":true}").await;
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
        });
        let server = Server::new(&format!("http://{addr}"));
        assert_eq!(server.send("api/hello", None, None).await.unwrap()["ok"], true);
        assert!(rx.await.unwrap().to_ascii_lowercase().contains("x-seimei-client: desktop\r\n"));
    }

    #[test]
    fn error_texts() {
        assert_eq!(
            Error::Status(421, "unknown host".into()).to_string(),
            "The server's config names another origin; use that address."
        );
        assert_eq!(Error::Status(500, String::new()).to_string(), "The server answered HTTP 500.");
        assert_eq!(Error::Unpaired.to_string(), "This computer was unpaired.");
    }

    #[test]
    fn host_name_is_clean() {
        let name = host_name();
        assert!(!name.is_empty());
        assert_eq!(name, name.trim());
        assert!(name.chars().count() <= 60);
    }
}

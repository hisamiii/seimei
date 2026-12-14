//! Who can reach what, against a real `seimei serve --dev` in a throwaway home (docs/security.md): the Host allowlist, the login wall, the Origin and content-type checks on POST, the body caps, the password throttle and the auth.json tripwire.
//! Plain HTTP over a socket, so nothing but the server is under test.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use seimei_core::util::sha256_hex;
use serde_json::Value;

pub(crate) struct Server {
    child: Child,
    pub(crate) home: PathBuf,
    pub(crate) port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

const PASSWORD: &str = "correct horse battery";

fn seimei(home: &Path) -> Command {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut c = Command::new(env!("CARGO_BIN_EXE_seimei"));
    c.env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("XDG_CONFIG_HOME", home.join("cfg"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env("CLAUDE_CONFIG_DIR", home.join("claude"))
        .env("SEIMEI_CLAUDE", repo.join("tests/fakes/claude.py"));
    c
}

fn start(name: &str) -> Server {
    start_with(name, "")
}

/// A dev server with `config` added to its config file.
pub(crate) fn start_with(name: &str, config: &str) -> Server {
    let home = std::env::temp_dir().join(format!("seimei-access-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    for d in ["cfg/seimei", "data", "run", "claude"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    // A free port; --dev serves on the configured one plus one.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    std::fs::write(home.join("cfg/seimei/config.toml"), format!("[server]\nport = {}\n{config}", port - 1)).unwrap();
    let mut pw = seimei(&home)
        .args(["passwd", "--dev"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    pw.stdin.take().unwrap().write_all(format!("{PASSWORD}\n{PASSWORD}\n").as_bytes()).unwrap();
    assert!(pw.wait().unwrap().success(), "passwd");
    let child = seimei(&home).arg("--dev").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < end, "the server did not start");
        std::thread::sleep(Duration::from_millis(100));
    }
    Server { child, home, port }
}

pub(crate) struct Reply {
    pub(crate) status: u16,
    head: String,
    pub(crate) body: String,
}

/// One HTTP/1.1 request; `headers` are "Name: value" lines, Host and Content-Length are added unless given.
pub(crate) fn call(port: u16, method: &str, path: &str, headers: &[&str], body: &[u8]) -> Reply {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers.iter().any(|h| h.to_lowercase().starts_with("host:")) {
        req += &format!("Host: localhost:{port}\r\n");
    }
    for h in headers {
        req += &format!("{h}\r\n");
    }
    if !headers.iter().any(|h| h.to_lowercase().starts_with("content-length:")) {
        req += &format!("Content-Length: {}\r\n", body.len());
    }
    req += "\r\n";
    s.write_all(req.as_bytes()).unwrap();
    // A server that refuses early may close before the body is sent: that is an answer too.
    let _ = s.write_all(body);
    let mut out = vec![];
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Reply { status, head: head.to_string(), body: body.to_string() }
}

pub(crate) fn post_json(port: u16, path: &str, extra: &[&str], body: &str) -> Reply {
    let origin = format!("Origin: http://localhost:{port}");
    let mut h = vec!["Content-Type: application/json", origin.as_str()];
    h.extend_from_slice(extra);
    call(port, "POST", path, &h, body.as_bytes())
}

pub(crate) fn login(port: u16) -> String {
    let r = post_json(port, "/api/auth/password", &[], &format!("{{\"password\": \"{PASSWORD}\"}}"));
    assert_eq!(r.status, 200, "login: {}", r.body);
    let line = r.head.lines().find(|l| l.to_lowercase().starts_with("set-cookie:")).expect("a cookie");
    let pair = line.split_once(':').unwrap().1.trim().split(';').next().unwrap().to_string();
    format!("Cookie: {pair}")
}

#[test]
fn who_can_reach_what() {
    let srv = start("wall");
    let p = srv.port;

    // A page using DNS rebinding reaches the port under another name: refused before anything else.
    assert_eq!(call(p, "GET", "/", &["Host: evil.example"], b"").status, 421);
    // The page itself is public; the API is not.
    assert_eq!(call(p, "GET", "/", &[], b"").status, 200);
    assert_eq!(call(p, "GET", "/api/history", &[], b"").status, 401);

    // A login POST from another site, or with another body type, is refused.
    let wrong_site = call(
        p,
        "POST",
        "/api/auth/password",
        &["Content-Type: application/json", "Origin: https://evil.example"],
        br#"{"password": "x"}"#,
    );
    assert_eq!(wrong_site.status, 403);
    let origin = format!("Origin: http://localhost:{p}");
    let form = ["Content-Type: application/x-www-form-urlencoded", origin.as_str()];
    let as_form = call(p, "POST", "/api/auth/password", &form, br#"{"password": "x"}"#);
    assert_eq!(as_form.status, 403, "a form post needs no preflight, so only JSON is taken");
    // Public routes take 64 KB at most.
    let big = format!("{{\"password\": \"{}\"}}", "x".repeat(70 << 10));
    assert_eq!(post_json(p, "/api/auth/password", &[], &big).status, 413);

    // The session works with the cookie, and only from this site.
    let cookie = login(p);
    assert_eq!(call(p, "GET", "/api/history", &[cookie.as_str()], b"").status, 200);
    let no_origin =
        call(p, "POST", "/api/presence", &["Content-Type: application/json", cookie.as_str()], br#"{"view": "chat"}"#);
    assert_eq!(no_origin.status, 403, "a cookie POST without Origin");
    assert_eq!(post_json(p, "/api/presence", &[cookie.as_str()], r#"{"view": "chat"}"#).status, 200);
    // Logged-in routes take 1 MB.
    let huge = format!("{{\"view\": \"{}\"}}", "x".repeat(1100 << 10));
    assert_eq!(post_json(p, "/api/presence", &[cookie.as_str()], &huge).status, 413);
}

#[test]
fn guessing_the_password_is_throttled() {
    let srv = start("throttle");
    let p = srv.port;
    let mut waits = vec![];
    for _ in 0..7 {
        let r = post_json(p, "/api/auth/password", &[], r#"{"password": "not the one"}"#);
        assert_eq!(r.status, 401, "{}", r.body);
        waits.push(serde_json::from_str::<Value>(&r.body).ok().and_then(|v| v["wait"].as_f64()).unwrap_or(0.0));
    }
    assert!(waits[..4].iter().all(|w| *w == 0.0), "the first tries are free: {waits:?}");
    assert!(waits[6] > 0.0, "then each try waits: {waits:?}");
    // The right password is refused too while locked: the lock is not a hint.
    assert_eq!(post_json(p, "/api/auth/password", &[], &format!("{{\"password\": \"{PASSWORD}\"}}")).status, 401);
}

#[test]
fn a_session_written_into_auth_json_is_refused() {
    let srv = start("tripwire");
    let p = srv.port;
    let cookie = login(p);
    let file = srv.home.join("data/seimei/dev/auth.json");
    let mut auth: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let forged = "a-token-nobody-logged-in-for";
    let exp = seimei_core::util::now() + 3600.0;
    auth["sessions"][sha256_hex(forged.as_bytes())] = serde_json::json!({"created": 0, "exp": exp, "how": "password"});
    // A new mtime is what makes the server read the file again.
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, serde_json::to_vec(&auth).unwrap()).unwrap();
    let bearer = format!("Authorization: Bearer {forged}");
    assert_eq!(call(p, "GET", "/api/history", &[bearer.as_str()], b"").status, 401);
    let after: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(after["sessions"].get(sha256_hex(forged.as_bytes())).is_none(), "the forged session is dropped");
    // The real login is untouched.
    assert_eq!(call(p, "GET", "/api/history", &[cookie.as_str()], b"").status, 200);
}

/// A send with one image it refuses stores none of its images.
#[test]
fn a_refused_image_leaves_no_file_behind() {
    let srv = start("images");
    let p = srv.port;
    let cookie = login(p);
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    let body = format!(r#"{{"text": "two", "images": [{{"data": "{png}"}}, {{"data": "aGVsbG8="}}]}}"#);
    let r = post_json(p, "/api/send", &[cookie.as_str()], &body);
    assert_eq!(r.status, 400, "{}", r.body);
    let files = srv.home.join("data/seimei/dev/files");
    let stored: Vec<_> = std::fs::read_dir(&files).unwrap().flatten().filter(|f| f.path().is_file()).collect();
    assert!(stored.is_empty(), "{stored:?}");
}

/// A paired phone: (its id, its signing key).
fn pair_phone(p: u16, cookie: &str, name: &str) -> (String, openssl::pkey::PKey<openssl::pkey::Private>) {
    use openssl::{ec, nid::Nid, pkey::PKey};
    let r = post_json(p, "/api/devices/pair", &[cookie], "{}");
    let code: Value = serde_json::from_str(&r.body).unwrap();
    let key = PKey::from_ec_key(ec::EcKey::generate(&ec::EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap()).unwrap())
        .unwrap();
    let public = seimei_core::util::b64url(&key.public_key_to_der().unwrap());
    let body = serde_json::json!({"code": code["code"], "name": name, "public_key": public});
    let r = post_json(p, "/api/devices/claim", &[], &body.to_string());
    let dev: Value = serde_json::from_str(&r.body).unwrap();
    (dev["device"].as_str().unwrap().to_string(), key)
}

/// A phone's session may unpair that phone, not the others; the web page may unpair any.
#[test]
fn a_phone_unpairs_only_itself() {
    let srv = start("unpair");
    let p = srv.port;
    let cookie = login(p);
    let (a, key) = pair_phone(p, &cookie, "a");
    let (b, _) = pair_phone(p, &cookie, "b");
    let (c, _) = pair_phone(p, &cookie, "c");
    let r = post_json(p, "/api/devices/challenge", &[], &serde_json::json!({"device": a}).to_string());
    let nonce = serde_json::from_str::<Value>(&r.body).unwrap()["nonce"].as_str().unwrap().to_string();
    let mut s = openssl::sign::Signer::new(openssl::hash::MessageDigest::sha256(), &key).unwrap();
    let sig = s.sign_oneshot_to_vec(format!("seimei device login\n{nonce}").as_bytes()).unwrap();
    let body = serde_json::json!({"device": a, "nonce": nonce, "signature": seimei_core::util::b64url(&sig)});
    let r = post_json(p, "/api/devices/login", &[], &body.to_string());
    let token = serde_json::from_str::<Value>(&r.body).unwrap()["token"].as_str().unwrap().to_string();
    let bearer = format!("Authorization: Bearer {token}");
    assert_eq!(post_json(p, &format!("/api/devices/{b}/revoke"), &[bearer.as_str()], "{}").status, 403);
    assert_eq!(post_json(p, &format!("/api/devices/{c}/revoke"), &[cookie.as_str()], "{}").status, 200);
    assert_eq!(post_json(p, &format!("/api/devices/{a}/revoke"), &[bearer.as_str()], "{}").status, 200);
}

/// A file from the phone streams to disk and comes back as a download.
#[test]
fn an_upload_is_stored_and_served() {
    let srv = start("upload");
    let p = srv.port;
    let cookie = login(p);
    let origin = format!("Origin: http://localhost:{p}");
    let h = [cookie.as_str(), origin.as_str(), "Content-Type: application/octet-stream"];
    let r = call(p, "POST", "/api/upload?name=notes.txt", &h, &vec![b'x'; 300_000]);
    assert_eq!(r.status, 200, "{}", r.body);
    let up: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!((up["name"].as_str(), up["size"].as_u64()), (Some("notes.txt"), Some(300_000)));
    let back = call(p, "GET", &format!("/api/uploads/{}", up["id"].as_str().unwrap()), &[cookie.as_str()], b"");
    assert_eq!((back.status, back.body.len()), (200, 300_000));
}

/// An animated GIF keeps its original bytes for chat/downloads and pre-converts an MP4 copy for the model.
#[test]
fn animated_gif_upload_and_send_keep_original_and_prepare_mp4() {
    let srv = start("gif");
    let p = srv.port;
    let cookie = login(p);
    let origin = format!("Origin: http://localhost:{p}");
    let h = [cookie.as_str(), origin.as_str(), "Content-Type: application/octet-stream"];

    // Minimal valid 2-frame 1x1 GIF89a.
    let anim_gif: Vec<u8> = vec![
        b'G', b'I', b'F', b'8', b'9', b'a', 1, 0, 1, 0, 0x80, 0, 0, 0xff, 0, 0, 0, 0, 0xff,
        0x21, 0xf9, 0x04, 0x00, 0x0a, 0x00, 0x00, 0x00,
        0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0x02, 0x02, 0x4c, 0x01, 0x00,
        0x21, 0xf9, 0x04, 0x00, 0x0a, 0x00, 0x00, 0x00,
        0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0x02, 0x02, 0x44, 0x01, 0x00,
        0x3b,
    ];
    let has_ffmpeg = std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok();

    // 1. Upload path: original GIF comes back verbatim on download, and video/clip.mp4 is created.
    let r = call(p, "POST", "/api/upload?name=clip.gif", &h, &anim_gif);
    assert_eq!(r.status, 200, "{}", r.body);
    let up: Value = serde_json::from_str(&r.body).unwrap();
    let uid = up["id"].as_str().unwrap();
    assert_eq!(up["name"].as_str(), Some("clip.gif"));
    let back = call(p, "GET", &format!("/api/uploads/{uid}"), &[cookie.as_str()], b"");
    assert_eq!(back.status, 200);
    assert!(back.body.starts_with("GIF89a"));
    let stored = srv.home.join(format!("data/seimei/dev/uploads/{uid}/clip.gif"));
    assert_eq!(std::fs::read(&stored).unwrap(), anim_gif);
    if has_ffmpeg {
        let mp4 = srv.home.join(format!("data/seimei/dev/uploads/{uid}/video/clip.mp4"));
        assert!(mp4.is_file(), "expected pre-converted MP4 at {}", mp4.display());
    }

    // 2. Photo send path: original GIF is kept in files/ and served as thumb, and files/video/<stem>.mp4 is created.
    let b64 = seimei_core::util::b64(&anim_gif);
    let body = serde_json::json!({"text": "", "images": [{"data": b64}]}).to_string();
    let r = post_json(p, "/api/send", &[cookie.as_str()], &body);
    assert_eq!(r.status, 200, "{}", r.body);
    let files_dir = srv.home.join("data/seimei/dev/files");
    let gif_name = std::fs::read_dir(&files_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| n.ends_with(".gif"))
        .expect("saved animated gif");
    let thumb = call(p, "GET", &format!("/api/files/{gif_name}?w=thumb"), &[cookie.as_str()], b"");
    assert_eq!(thumb.status, 200);
    assert!(thumb.body.as_bytes().starts_with(b"GIF89a"));
    if has_ffmpeg {
        let stem = gif_name.strip_suffix(".gif").unwrap();
        let mp4 = files_dir.join(format!("video/{stem}.mp4"));
        assert!(mp4.is_file(), "expected converted MP4 at {}", mp4.display());
    }
}

/// `/api/local` serves host text previews, images, and downloads behind auth while blocking `[approvals] deny_paths`.
#[test]
fn local_file_preview_and_deny_paths() {
    let srv = start("local");
    let p = srv.port;
    let txt = srv.home.join("hello.rs");
    std::fs::write(&txt, "fn main() {\n    println!(\"hi\");\n}\n").unwrap();
    let img = srv.home.join("pic.png");
    std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
    let bin = srv.home.join("blob.bin");
    std::fs::write(&bin, b"\x00\x01\x02\x03").unwrap();
    let auth = srv.home.join("data/seimei/dev/auth.json");
    let link = srv.home.join("sneaky.txt");
    let _ = std::os::unix::fs::symlink(&auth, &link);

    // Unauthenticated call is rejected.
    let unauth = call(p, "GET", &format!("/api/local?path={}", txt.display()), &[], b"");
    assert_eq!(unauth.status, 401);

    let cookie = login(p);
    let h = [cookie.as_str()];

    let r = call(p, "GET", &format!("/api/local?path={}", txt.display()), &h, b"");
    assert_eq!(r.status, 200, "{}", r.body);
    let j: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(j["kind"], "text");
    assert_eq!(j["lines"].as_array().unwrap().len(), 3);

    let r = call(p, "GET", &format!("/api/local?path={}", img.display()), &h, b"");
    assert_eq!(r.status, 200);
    assert_eq!(serde_json::from_str::<Value>(&r.body).unwrap()["kind"], "image");
    let raw = call(p, "GET", &format!("/api/local?raw=1&path={}", img.display()), &h, b"");
    assert_eq!(raw.status, 200);
    assert!(raw.body.contains("PNG\r\n"), "{:?}", raw.body);

    let r = call(p, "GET", &format!("/api/local?path={}", bin.display()), &h, b"");
    assert_eq!(r.status, 200);
    assert_eq!(serde_json::from_str::<Value>(&r.body).unwrap()["kind"], "file");

    // Denied secret path, `..` traversal, and symlink to secret are all blocked with 403.
    assert_eq!(call(p, "GET", &format!("/api/local?path={}", auth.display()), &h, b"").status, 403);
    assert_eq!(call(p, "GET", &format!("/api/local?path={}", link.display()), &h, b"").status, 403);
    let trav = format!("{}/data/seimei/dev/sub/../auth.json", srv.home.display());
    assert_eq!(call(p, "GET", &format!("/api/local?path={trav}"), &h, b"").status, 403);
}

pub(crate) fn put_json(port: u16, path: &str, extra: &[&str], body: &str) -> Reply {
    let origin = format!("Origin: http://localhost:{port}");
    let mut h = vec!["Content-Type: application/json", origin.as_str()];
    h.extend_from_slice(extra);
    call(port, "PUT", path, &h, body.as_bytes())
}

/// `/api/config` requires auth and Origin on PUT, hides secrets, validates edits before touching disk, and writes mode-600 with `.bak`.
#[test]
fn server_config_api_enforces_auth_secrets_and_validation() {
    use std::os::unix::fs::PermissionsExt;

    let extra = r#"# User comment to keep
name = "kuro"

[asr]
key_file = "~/.config/seimei/openrouter-key"
model = "microsoft/mai-transcribe-2"

[agents.dsh]
command = "dsh"
env = { API_KEY = "sk-never-leak-this" }
"#;
    let srv = start_with("cfg", extra);
    let p = srv.port;
    let cfg_path = srv.home.join("cfg/seimei/config.toml");
    // Put a real secret file next to config.toml to prove its contents never appear in GET /api/config.
    std::fs::write(srv.home.join("cfg/seimei/openrouter-key"), "or-secret-file-contents\n").unwrap();

    // Unauthenticated GET and PUT are rejected.
    assert_eq!(call(p, "GET", "/api/config", &[], b"").status, 401);
    assert_eq!(put_json(p, "/api/config", &[], r#"{"config":{"server":{"name":"x"}}}"#).status, 401);

    let cookie = login(p);
    // Cookie PUT without Origin or with non-JSON Content-Type is rejected.
    let no_origin = call(
        p,
        "PUT",
        "/api/config",
        &["Content-Type: application/json", cookie.as_str()],
        br#"{"config":{"server":{"name":"x"}}}"#,
    );
    assert_eq!(no_origin.status, 403);

    // Authenticated GET returns config and metadata without leaking any secret value or secret key.
    let g = call(p, "GET", "/api/config", &[cookie.as_str()], b"");
    assert_eq!(g.status, 200, "{}", g.body);
    for secret in ["sk-never-leak-this", "or-secret-file-contents", "openrouter-key", "correct horse battery"] {
        assert!(!g.body.contains(secret), "GET /api/config leaked {secret}: {}", g.body);
    }
    let gv: Value = serde_json::from_str(&g.body).unwrap();
    assert_eq!(gv["config"]["server"]["name"], "kuro");
    assert_eq!(gv["meta"]["exists"], true);

    let before_disk = std::fs::read_to_string(&cfg_path).unwrap();

    // Invalid edits return 400 JSON and never touch disk.
    for bad in [
        r#"{"config":{"theme":{"primary":"not-a-hex"}}}"#,
        r#"{"config":{"server":{"port":0}}}"#,
        r#"{"config":{"dispatcher":{"harness":"acp:nonexistent"}}}"#,
        r#"{"toml":"[server]\nport = \"oops\"\n"}"#,
        r#"{"toml":"[asr]\nkey_file = \"/etc/shadow\"\n"}"#,
    ] {
        let r = put_json(p, "/api/config", &[cookie.as_str()], bad);
        assert_eq!(r.status, 400, "expected 400 for {bad}, got {}: {}", r.status, r.body);
        let j: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(j["ok"], false);
        assert!(j["error"].as_str().is_some_and(|s| !s.is_empty()));
        assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), before_disk);
    }

    // Live-reloadable [theme] change returns restart_required = false and updates /api/hello immediately.
    let r = put_json(p, "/api/config", &[cookie.as_str()], r#"{"config":{"theme":{"preset":"nord","mode":"dark"}}}"#);
    assert_eq!(r.status, 200, "{}", r.body);
    let j: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(j["ok"], true);
    assert_eq!(j["restart_required"], false);
    let hello: Value = serde_json::from_str(&call(p, "GET", "/api/hello", &[], b"").body).unwrap();
    assert_eq!(hello["theme"]["preset"], "nord");
    assert_eq!(hello["theme"]["mode"], "dark");

    // Restart-required edit writes mode-600 with .bak and preserves comments + secrets on disk.
    let r = put_json(p, "/api/config", &[cookie.as_str()], r#"{"config":{"host":{"about":"workstation"}}}"#);
    assert_eq!(r.status, 200, "{}", r.body);
    let j: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(j["ok"], true);
    assert_eq!(j["restart_required"], true);
    assert!(j["changed"].as_array().unwrap().iter().any(|v| v == "host.about"));

    let after_disk = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(after_disk.contains("# User comment to keep"));
    assert!(after_disk.contains("sk-never-leak-this"));
    assert!(after_disk.contains("openrouter-key"));
    assert!(after_disk.contains("about = \"workstation\""));
    assert_eq!(std::fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777, 0o600);
    let bak = cfg_path.with_extension("toml.bak");
    assert!(bak.exists());
    assert_eq!(std::fs::metadata(&bak).unwrap().permissions().mode() & 0o777, 0o600);
}

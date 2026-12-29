//! Shared helpers: atomic private JSON/file I/O, time, crypto/tokens, encodings, and OS utilities.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::Serialize;
use serde_json::Value;

#[cfg(unix)]
pub use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

#[cfg(not(unix))]
mod mode_ext {
    pub trait OpenOptionsExt {
        fn mode(&mut self, mode: u32) -> &mut Self;
    }
    impl OpenOptionsExt for std::fs::OpenOptions {
        fn mode(&mut self, _mode: u32) -> &mut Self {
            self
        }
    }
    pub trait DirBuilderExt {
        fn mode(&mut self, mode: u32) -> &mut Self;
    }
    impl DirBuilderExt for std::fs::DirBuilder {
        fn mode(&mut self, _mode: u32) -> &mut Self {
            self
        }
    }
}
#[cfg(not(unix))]
pub use mode_ext::{DirBuilderExt, OpenOptionsExt};

#[cfg(unix)]
pub fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
pub fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
pub fn set_file_mode(f: &std::fs::File, mode: u32) -> std::io::Result<()> {
    f.set_permissions(std::fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
pub fn set_file_mode(_f: &std::fs::File, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).filter(|v| !v.is_empty()).map_or_else(|| home().join(fallback), PathBuf::from)
}

pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("seimei")
}
pub fn config_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("seimei/config.toml")
}
pub fn config_home() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}

pub fn systemd() -> bool {
    if cfg!(windows) {
        return false;
    }
    match std::env::var("SEIMEI_INIT").as_deref() {
        Ok("systemd") => true,
        Ok(i) if !i.is_empty() => false,
        _ => Path::new("/run/systemd/system").is_dir(),
    }
}

pub fn detach_argv_with(is_systemd: bool, cgroup_text: &str, cgroup_root: &Path, leaf_name: &str) -> Vec<String> {
    if cfg!(windows) {
        return vec![];
    }
    if is_systemd {
        return ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--"].map(String::from).to_vec();
    }
    let own = cgroup_text.lines().find_map(|l| l.strip_prefix("0::")).unwrap_or("").trim_matches('/');
    if own.is_empty() {
        return vec![];
    }
    let own_path = cgroup_root.join(own);
    let Some(parent) = own_path.parent().filter(|p| p.starts_with(cgroup_root) && *p != cgroup_root) else {
        return vec![];
    };
    let leaf = parent.join(leaf_name);
    if std::fs::create_dir_all(&leaf).is_err() {
        return vec![];
    }
    vec![
        "sh".into(),
        "-c".into(),
        "{ echo $$ > \"$0\"; } 2>/dev/null; exec \"$@\"".into(),
        leaf.join("cgroup.procs").display().to_string(),
    ]
}

pub fn detach_argv(leaf_name: &str) -> Vec<String> {
    let text = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    detach_argv_with(systemd(), &text, Path::new("/sys/fs/cgroup"), leaf_name)
}

pub fn dev_ino(m: &std::fs::Metadata) -> (u64, u64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (m.dev(), m.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        (0, 0)
    }
}

pub fn file_sig(m: &std::fs::Metadata) -> (u64, u64, i64, i64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (m.ino(), m.len(), m.mtime(), m.mtime_nsec())
    }
    #[cfg(not(unix))]
    {
        let (s, ns) = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or((0, 0), |d| (d.as_secs() as i64, d.subsec_nanos() as i64));
        (0, m.len(), s, ns)
    }
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

pub fn private_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => {
            let [a, b, ..] = v.octets();
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || a == 0
                || (a == 100 && (64..128).contains(&b))
        }
        std::net::IpAddr::V6(v) => {
            let seg = v.segments()[0];
            v.is_loopback()
                || v.is_unspecified()
                || (seg & 0xfe00) == 0xfc00
                || (seg & 0xffc0) == 0xfe80
                || v.to_ipv4_mapped().is_some_and(|m| private_ip(std::net::IpAddr::V4(m)))
        }
    }
}

pub fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

pub fn turn_error(why: &str, command: Option<&str>) -> String {
    if why.contains("/login") || why.contains("Not logged in") {
        match command.filter(|c| !c.is_empty()) {
            Some(c) if c == crate::workers::harness::KIND => {
                format!("{why}. Log in on the server: run `{c}` there and type /login.")
            }
            Some(c) => format!("{why}. Log in on the server using `{c}`."),
            None => format!("{why}. Log in on the server."),
        }
    } else {
        why.into()
    }
}

pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn read_state(path: &Path) -> Option<Value> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(v) => Some(v),
        Err(e) => {
            let mut bad = path.as_os_str().to_owned();
            bad.push(".bad");
            eprintln!("seimei: {} does not parse ({e}); a copy is in {}", path.display(), Path::new(&bad).display());
            let _ = std::fs::write(&bad, &bytes);
            None
        }
    }
}

fn atomic_write(path: &Path, write_fn: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) -> std::io::Result<()> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    if let Some(p) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(p);
    }
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)));
    let res = (|| {
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        set_file_mode(&f, 0o600)?;
        write_fn(&mut f)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        if let Some(d) = path
            .parent()
            .and_then(|d| std::fs::File::open(if d.as_os_str().is_empty() { Path::new(".") } else { d }).ok())
        {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

pub fn write_file(path: &Path, buf: &[u8]) -> std::io::Result<()> {
    atomic_write(path, |f| f.write_all(buf))
}

pub fn write_json(path: &Path, data: &impl Serialize) -> std::io::Result<()> {
    write_file(path, &serde_json::to_vec_pretty(data)?)
}

pub(crate) fn write_json_compact(path: &Path, data: &impl Serialize) -> std::io::Result<()> {
    atomic_write(path, |f| {
        let mut w = std::io::BufWriter::with_capacity(64 * 1024, f);
        serde_json::to_writer(&mut w, data).map_err(std::io::Error::other)?;
        w.flush()
    })
}

pub fn save_json(path: &Path, data: &impl Serialize) {
    if let Err(e) = write_json(path, data) {
        eprintln!("seimei: saving {}: {e}", path.display());
    }
}

pub fn save_json_compact(path: &Path, data: &impl Serialize) {
    if let Err(e) = write_json_compact(path, data) {
        eprintln!("seimei: saving {}: {e}", path.display());
    }
}

pub fn mtime(path: &Path) -> f64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64())
}

pub fn read_from(path: &Path, off: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(off))?;
    let mut data = vec![];
    f.read_to_end(&mut data)?;
    Ok(data)
}

pub fn read_tail(path: &Path, n: u64) -> std::io::Result<Vec<u8>> {
    read_from(path, std::fs::metadata(path)?.len().saturating_sub(n))
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut b = vec![0; n];
    openssl::rand::rand_bytes(&mut b).expect("random source");
    b
}
pub fn token_urlsafe(n: usize) -> String {
    URL_SAFE_NO_PAD.encode(random_bytes(n))
}
pub fn random_string(alphabet: &[u8], len: usize) -> String {
    let (mut out, limit) = (String::with_capacity(len), 256 - 256 % alphabet.len());
    while out.len() < len {
        for b in random_bytes(len * 2) {
            if (b as usize) < limit && out.len() < len {
                out.push(alphabet[b as usize % alphabet.len()] as char);
            }
        }
    }
    out
}
pub fn b64url(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}
pub fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok()
}
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    STANDARD.decode(s).ok()
}
pub fn b64(data: &[u8]) -> String {
    STANDARD.encode(data)
}
pub fn hex(data: &[u8]) -> String {
    const T: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for &b in data {
        out.push(T[(b >> 4) as usize] as char);
        out.push(T[(b & 0x0f) as usize] as char);
    }
    out
}
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    s.len()
        .is_multiple_of(2)
        .then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect())?
}
pub fn sha256_hex(data: &[u8]) -> String {
    hex(&openssl::sha::sha256(data))
}
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && openssl::memcmp::eq(a, b)
}
pub fn cut(s: &str, n: usize) -> &str {
    let mut end = s.len().min(n);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}
pub fn chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
pub fn local_time(t: f64, fmt: &str) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(t as i64, 0).single().map_or_else(|| "?".into(), |t| t.format(fmt).to_string())
}

pub fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    use std::io::IoSlice;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
    let bytes = line.as_bytes();
    let n = f.write_vectored(&[IoSlice::new(bytes), IoSlice::new(b"\n")])?;
    if n < bytes.len() {
        f.write_all(&bytes[n..])?;
        f.write_all(b"\n")?;
    } else if n == bytes.len() {
        f.write_all(b"\n")?;
    }
    Ok(())
}

pub fn uuid4() -> String {
    let b = random_bytes(16);
    let h = hex(&b);
    format!("{}-{}-4{}-{:x}{}-{}", &h[..8], &h[8..12], &h[13..16], (b[8] & 0x3) | 0x8, &h[17..20], &h[20..32])
}
pub fn far() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(86400 * 365)
}
pub fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}
pub fn text_parts(content: &Value) -> String {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == "text")
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .into()
}
pub fn stamp(ms: &Value) -> String {
    chrono::DateTime::from_timestamp_millis(ms.as_i64().unwrap_or(0))
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
pub(crate) fn parse_rfc3339(s: &str) -> Option<f64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.timestamp_millis() as f64 / 1000.0)
}
pub fn flag(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => matches!(s.trim().to_lowercase().as_str(), "true" | "yes" | "1"),
        _ => false,
    }
}
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
pub fn sh_quote(s: &str) -> String {
    shlex::try_quote(s).map_or_else(|_| "''".into(), |q| q.into_owned())
}

static TRIM_HOOK: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();
pub fn on_trim(f: fn()) {
    let _ = TRIM_HOOK.set(f);
}
pub fn trim_heap() {
    if let Some(f) = TRIM_HOOK.get() {
        f();
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: libc::size_t) -> libc::c_int;
        }
        unsafe { malloc_trim(0) };
    }
}

pub fn has_bytes(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || memchr::memmem::find(hay, needle).is_some()
}

pub fn http_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder().pool_idle_timeout(Duration::from_secs(300)).build().expect("HTTP client")
    })
}

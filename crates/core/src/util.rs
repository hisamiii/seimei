//! Small helpers: JSON state files, time, tokens and encodings.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Mode bits exist on Unix only. On Windows these extension traits are no-ops, so the same
/// `DirBuilder::new().mode(0o700)` and `OpenOptions::new().mode(0o600)` calls compile on both.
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

/// Set a path's permission bits; a no-op on Windows, which has no mode bits.
#[cfg(unix)]
pub fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
pub fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// Set an open file's permission bits; a no-op on Windows.
#[cfg(unix)]
pub fn set_file_mode(f: &std::fs::File, mode: u32) -> std::io::Result<()> {
    f.set_permissions(std::fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
pub fn set_file_mode(_f: &std::fs::File, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use serde_json::Value;

/// seimei's own data folder: XDG_DATA_HOME/seimei. Secrets placed by the user live here.
pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("seimei")
}

pub fn config_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("seimei/config.toml")
}

/// XDG_CONFIG_HOME, or ~/.config.
pub fn config_home() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}

/// Whether systemd runs this machine (else OpenRC or another init): /run/systemd/system, the check sd_booted makes.
/// SEIMEI_INIT=systemd or =openrc says so instead.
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

/// Command prefix escaping seimei's cgroup so restarts do not kill spawned children.
/// Under systemd uses a user scope; elsewhere creates a sibling cgroup leaf and falls back to empty when not permitted.
pub fn detach_argv_with(is_systemd: bool, cgroup_text: &str, cgroup_root: &Path, leaf_name: &str) -> Vec<String> {
    // No systemd-run or cgroups on Windows: commands run as they are.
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
    let procs = leaf.join("cgroup.procs").display().to_string();
    vec!["sh".into(), "-c".into(), "{ echo $$ > \"$0\"; } 2>/dev/null; exec \"$@\"".into(), procs]
}

/// Command prefix escaping seimei's cgroup for `leaf_name`, falling back gracefully when not permitted.
pub fn detach_argv(leaf_name: &str) -> Vec<String> {
    let text = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    detach_argv_with(systemd(), &text, Path::new("/sys/fs/cgroup"), leaf_name)
}

/// The user's home folder: HOME, else USERPROFILE on Windows.
pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join(fallback),
    }
}

/// A file's (device, inode) identity on Unix; (0, 0) on Windows, where a changed file simply re-reads from the start.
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

/// Cache key of a file: (inode, length, mtime seconds, mtime nanoseconds). Windows has no inode;
/// mtime and length still tell a changed file.
pub fn file_sig(m: &std::fs::Metadata) -> (u64, u64, i64, i64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (m.ino(), m.len(), m.mtime(), m.mtime_nsec())
    }
    #[cfg(not(unix))]
    {
        let (secs, nsec) = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or((0, 0), |d| (d.as_secs() as i64, d.subsec_nanos() as i64));
        (0, m.len(), secs, nsec)
    }
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Loopback, private, link-local, shared and unspecified addresses: this machine and the networks it sits on.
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

/// Whether a program of this name is on PATH.
pub fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// A failed turn's reason for the chat. A missing-login error tells the user which CLI to log into on the server.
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
        why.to_string()
    }
}

/// None when the file is missing or not JSON: callers treat both as empty state.
pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// read_json for a state file the next save replaces: one that exists but does not parse is kept as <name>.bad first.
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

/// Atomic write, 600: state is the user's only.
pub fn write_json(path: &Path, data: &impl Serialize) -> std::io::Result<()> {
    write_file(path, &serde_json::to_vec_pretty(data)?)
}

/// Atomic compact JSON write, 600, streamed through a 64 KiB buffer for large cache files.
pub(crate) fn write_json_compact(path: &Path, data: &impl Serialize) -> std::io::Result<()> {
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{n}", std::process::id()));
    let wrote = (|| -> std::io::Result<()> {
        let f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        set_file_mode(&f, 0o600)?;
        let mut w = std::io::BufWriter::with_capacity(64 * 1024, f);
        serde_json::to_writer(&mut w, data).map_err(std::io::Error::other)?;
        w.flush()?;
        let f = w.into_inner().map_err(|e| e.into_error())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if wrote.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    wrote
}

/// Atomic write, 600: each write has its own tmp file so two writers of one file do not collide.
pub fn write_file(path: &Path, buf: &[u8]) -> std::io::Result<()> {
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{n}", std::process::id()));
    let wrote = (|| {
        // A new file only: a link planted at the tmp name is removed, not written through.
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        set_file_mode(&f, 0o600)?;
        f.write_all(buf)?;
        // Data on disk before the rename: after a crash, an unsynced rename can leave the file empty.
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        if let Some(dir) = path.parent().and_then(|d| std::fs::File::open(if d.as_os_str().is_empty() { Path::new(".") } else { d }).ok()) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if wrote.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    wrote
}

/// write_json for a state file whose save may fail without stopping anything: the error goes to the log.
pub fn save_json(path: &Path, data: &impl Serialize) {
    if let Err(e) = write_json(path, data) {
        eprintln!("seimei: saving {}: {e}", path.display());
    }
}

/// Compact atomic JSON write for large state files whose save may fail without stopping anything.
pub fn save_json_compact(path: &Path, data: &impl Serialize) {
    if let Err(e) = write_json_compact(path, data) {
        eprintln!("seimei: saving {}: {e}", path.display());
    }
}

/// When a file last changed, as a unix time; 0 when it cannot be read.
pub fn mtime(path: &Path) -> f64 {
    let t = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64())
}

/// A file's bytes from `off` to its end.
pub fn read_from(path: &Path, off: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(off))?;
    let mut data = vec![];
    f.read_to_end(&mut data)?;
    Ok(data)
}

/// A file's last `n` bytes (all of it when shorter).
pub fn read_tail(path: &Path, n: u64) -> std::io::Result<Vec<u8>> {
    read_from(path, std::fs::metadata(path)?.len().saturating_sub(n))
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut b = vec![0; n];
    openssl::rand::rand_bytes(&mut b).expect("the system's random source");
    b
}

/// `n` random bytes as unpadded base64url.
pub fn token_urlsafe(n: usize) -> String {
    URL_SAFE_NO_PAD.encode(random_bytes(n))
}

/// A uniform pick from `alphabet` per character.
pub fn random_string(alphabet: &[u8], len: usize) -> String {
    let mut out = String::with_capacity(len);
    let limit = 256 - 256 % alphabet.len();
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

/// Accepts it with or without padding.
pub fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok()
}

/// Standard base64 with padding, strict: what the page sends photos in.
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}

pub fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

pub fn hex(data: &[u8]) -> String {
    const TABLE: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for &b in data {
        out.push(TABLE[(b >> 4) as usize] as char);
        out.push(TABLE[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&openssl::sha::sha256(data))
}

/// Constant time for equal lengths.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && openssl::memcmp::eq(a, b)
}

/// At most `n` bytes of `s`, cut at a character boundary.
pub fn cut(s: &str, n: usize) -> &str {
    let mut end = s.len().min(n);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// At most `n` characters.
pub fn chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// A unix time in this machine's time zone, formatted with chrono's strftime codes ("%H:%M"); "?" when out of range.
pub fn local_time(t: f64, fmt: &str) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(t as i64, 0).single().map_or_else(|| "?".into(), |t| t.format(fmt).to_string())
}

/// Appends one line to a file, made 0600 when new.
pub fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    use std::io::{IoSlice, Write};
    let mut f = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
    let bytes = line.as_bytes();
    let nl = b"\n";
    let n = f.write_vectored(&[IoSlice::new(bytes), IoSlice::new(nl)])?;
    if n < bytes.len() {
        f.write_all(&bytes[n..])?;
        f.write_all(nl)?;
    } else if n == bytes.len() {
        f.write_all(nl)?;
    }
    Ok(())
}

/// A version 4 UUID.
pub fn uuid4() -> String {
    let b = random_bytes(16);
    let h = hex(&b);
    format!("{}-{}-4{}-{:x}{}-{}", &h[..8], &h[8..12], &h[13..16], (b[8] & 0x3) | 0x8, &h[17..20], &h[20..32])
}

/// A deadline that never comes, for a select! branch that is off.
pub fn far() -> tokio::time::Instant {
    tokio::time::Instant::now() + std::time::Duration::from_secs(86400 * 365)
}

/// A JSON value as text: a string as it is, null as nothing, anything else as JSON.
pub fn as_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// The text blocks of a message's content, joined and trimmed.
pub fn text_parts(content: &serde_json::Value) -> String {
    let parts = content.as_array().into_iter().flatten().filter(|c| c["type"] == "text");
    parts.filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// "2026-01-02T03:04:05.678Z" from unix milliseconds, as the transcripts write their times.
pub fn stamp(ms: &serde_json::Value) -> String {
    let at = chrono::DateTime::from_timestamp_millis(ms.as_i64().unwrap_or(0)).unwrap_or_default();
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Parses an RFC 3339 timestamp into Unix seconds.
pub(crate) fn parse_rfc3339(s: &str) -> Option<f64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.timestamp_millis() as f64 / 1000.0)
}

/// A yes or no from a tool call or a page: true, a non-zero number, or "true", "yes" or "1" (models send strings at times, and "false" must stay false).
pub fn flag(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        serde_json::Value::String(s) => matches!(s.trim().to_lowercase().as_str(), "true" | "yes" | "1"),
        _ => false,
    }
}

/// JSON truthiness: false, null, 0, "", [] and {} are false.
pub fn truthy(v: &serde_json::Value) -> bool {
    use serde_json::Value;
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// A shell word, quoted only when it needs to be. A NUL byte, which no shell word can hold, quotes as an empty word.
pub fn sh_quote(s: &str) -> String {
    shlex::try_quote(s).map_or_else(|_| "''".into(), |q| q.into_owned())
}

static TRIM_HOOK: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Registers an extra allocator purge callback invoked by `trim_heap` (e.g. jemalloc arena purge).
pub fn on_trim(f: fn()) {
    let _ = TRIM_HOOK.set(f);
}

/// Returns unused 4 KB pages from the allocator and glibc's C heap to the OS; a no-op elsewhere.
pub fn trim_heap() {
    if let Some(f) = TRIM_HOOK.get() {
        f();
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: libc::size_t) -> libc::c_int;
        }
        // SAFETY: malloc_trim(0) is thread-safe in glibc and releases free interior pages.
        unsafe {
            malloc_trim(0);
        }
    }
}

/// Fast substring check over raw bytes (an empty needle always matches).
pub fn has_bytes(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || memchr::memmem::find(hay, needle).is_some()
}

/// Shared lazy HTTP client: one TLS trust store across push, ASR and voice, built on first outbound request.
pub fn http_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .pool_idle_timeout(std::time::Duration::from_secs(300))
            .build()
            .expect("an HTTP client")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_error_says_where() {
        let def = crate::workers::harness::KIND;
        assert!(turn_error("Not logged in · Please run /login", Some(def)).ends_with(&format!("run `{def}` there and type /login.")));
        assert!(turn_error("Not logged in", Some("codex")).ends_with("using `codex`."));
        assert!(turn_error("Not logged in", None).ends_with("Log in on the server."));
        assert_eq!(turn_error("error_max_turns", Some(def)), "error_max_turns");
    }

    #[test]
    fn shell_words() {
        assert_eq!(sh_quote(""), "''");
        assert_eq!(sh_quote("app-tester"), "app-tester");
        assert_eq!(sh_quote("/home/me/src"), "/home/me/src");
        assert_eq!(sh_quote("shikigami x"), "'shikigami x'");
        // Read back as one word by a shell's own rules
        assert_eq!(shlex::split(&sh_quote("it's $HOME")).unwrap(), ["it's $HOME"]);
    }

    #[test]
    fn writes_private_json() {
        let dir = std::env::temp_dir().join(format!("seimei-util-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.json");
        write_json(&p, &serde_json::json!({"b": [1, 2], "a": {}})).unwrap();
        assert_eq!(read_json(&p).unwrap(), serde_json::json!({"b": [1, 2], "a": {}}));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writers_of_one_file_never_mix() {
        let dir = std::env::temp_dir().join(format!("seimei-util-mix-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("w.json");
        // Bodies of different sizes, so a mixed file is not one of them.
        let bodies: Vec<Value> = (0..4).map(|i| serde_json::json!({"n": "x".repeat(1000 * (i + 1))})).collect();
        for _ in 0..50 {
            std::thread::scope(|s| {
                for b in &bodies {
                    s.spawn(|| write_json(&p, b).unwrap());
                }
            });
            assert!(bodies.contains(&read_json(&p).expect("a whole file")));
        }
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["w.json"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_state_file_that_does_not_parse_is_kept() {
        let dir = std::env::temp_dir().join(format!("seimei-util-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.json");
        assert_eq!(read_state(&p), None);
        std::fs::write(&p, "[1,").unwrap();
        assert_eq!(read_state(&p), None);
        assert_eq!(std::fs::read_to_string(dir.join("s.json.bad")).unwrap(), "[1,");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tokens_and_codes() {
        assert_eq!(token_urlsafe(32).len(), 43);
        let c = random_string(b"23456789ABCDEFGHJKMNPQRSTVWXYZ", 8);
        assert!(c.len() == 8 && c.bytes().all(|b| b"23456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&b)));
        assert_eq!(unhex(&hex(b"\x00\xffa")).unwrap(), b"\x00\xffa");
        assert_eq!(b64url_decode("YQ==").unwrap(), b"a");
    }

    #[cfg(unix)]
    #[test]
    fn detach_argv_handles_systemd_sibling_cgroup_and_fallback() {
        let dir = std::env::temp_dir().join(format!("seimei-detach-{}", uuid4()));
        let seimei_cg = dir.join("user.slice/seimei");
        std::fs::create_dir_all(&seimei_cg).unwrap();

        let sd = detach_argv_with(true, "0::/user.slice/seimei\n", &dir, "seimei-sessions");
        assert_eq!(sd, vec!["systemd-run", "--user", "--scope", "--quiet", "--collect", "--"]);

        let openrc = detach_argv_with(false, "0::/user.slice/seimei\n", &dir, "seimei-sessions");
        assert_eq!(openrc.len(), 4, "{openrc:?}");
        assert_eq!(openrc[0], "sh");
        assert!(openrc[3].ends_with("user.slice/seimei-sessions/cgroup.procs"), "{openrc:?}");
        assert!(dir.join("user.slice/seimei-sessions").is_dir());

        // Missing or root-only cgroup falls back gracefully to an empty prefix.
        assert!(detach_argv_with(false, "", &dir, "seimei-sessions").is_empty());
        assert!(detach_argv_with(false, "0::/\n", &dir, "seimei-sessions").is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

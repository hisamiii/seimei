//! `seimei update [--check]`: replaces this binary from a newer signed GitHub release.
//! Trusted comment binds version and asset name so older signed releases cannot replay.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

const REPO: &str = match option_env!("SEIMEI_UPDATE_REPO") {
    Some(r) => r,
    None => "hisamiii/seimei",
};
const KEY: Option<&str> = option_env!("SEIMEI_UPDATE_KEY");
const MAX_BYTES: u64 = 256 << 20;
pub const MARKER: &str = "update-restart";

pub fn asset() -> String {
    format!("seimei-{}-linux", std::env::consts::ARCH)
}
pub fn trusted(version: &str, asset: &str) -> String {
    format!("seimei {version} {asset}")
}
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| v.split('.').map(|p| p.parse::<u64>().ok()).collect::<Option<Vec<_>>>();
    matches!((parts(a), parts(b)), (Some(a), Some(b)) if a > b)
}

pub fn verify(key: &str, data: &[u8], sig: &str, version: &str, asset: &str) -> Result<(), String> {
    use minisign_verify::{PublicKey, Signature};
    let pk = PublicKey::decode(key)
        .or_else(|_| PublicKey::from_base64(key.trim()))
        .map_err(|e| format!("the update key: {e}"))?;
    let s = Signature::decode(sig).map_err(|e| format!("the signature: {e}"))?;
    pk.verify(data, &s, false).map_err(|e| format!("the signature does not match: {e}"))?;
    let want = trusted(version, asset);
    if s.trusted_comment() != want {
        return Err(format!("the signature is for \"{}\", not \"{want}\"", s.trusted_comment()));
    }
    Ok(())
}

pub fn install(exe: &Path, data: &[u8], version: &str) -> Result<(), String> {
    let name = exe.file_name().and_then(|n| n.to_str()).ok_or("no binary name")?;
    let (new, old) = (exe.with_file_name(format!("{name}.new")), exe.with_file_name(format!("{name}.old")));
    let err = |w: &str, p: &Path, e: std::io::Error| format!("{w} {}: {e}", p.display());
    std::fs::write(&new, data).map_err(|e| err("writing", &new, e))?;
    seimei_core::util::set_mode(&new, 0o755).map_err(|e| err("chmod", &new, e))?;
    let says = std::process::Command::new(&new)
        .arg("version")
        .output()
        .map_err(|e| err("running", &new, e))
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    if says.as_deref() != Ok(&format!("seimei {version}")) {
        let _ = std::fs::remove_file(&new);
        return Err(format!("the new binary does not run as seimei {version}: {}", says.unwrap_or_else(|e| e)));
    }
    std::fs::copy(exe, &old).map_err(|e| err("keeping", &old, e))?;
    std::fs::rename(&new, exe).map_err(|e| err("replacing", exe, e))?;
    Ok(())
}

fn get(http: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>, String> {
    let r = http.get(url).send().and_then(|r| r.error_for_status()).map_err(|e| format!("{url}: {e}"))?;
    let mut body = Vec::new();
    r.take(MAX_BYTES + 1).read_to_end(&mut body).map_err(|e| format!("{url}: {e}"))?;
    if body.len() as u64 > MAX_BYTES {
        return Err(format!("{url}: larger than {} MB", MAX_BYTES >> 20));
    }
    Ok(body)
}

pub fn run(check: bool, state: &Path) {
    if let Err(msg) = run_inner(check, state) {
        eprintln!("seimei: {msg}");
        std::process::exit(1);
    }
}

fn run_inner(check: bool, state: &Path) -> Result<(), String> {
    let key = KEY
        .map(String::from)
        .or_else(|| cfg!(debug_assertions).then(|| std::env::var("SEIMEI_UPDATE_KEY").ok()).flatten())
        .ok_or("this build has no update key: it was built from source, so update it the way it was built")?;
    let api = std::env::var("SEIMEI_UPDATE_URL").unwrap_or_else(|_| "https://api.github.com".into());
    let http = reqwest::blocking::Client::builder()
        .user_agent(concat!("seimei/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| format!("http: {e}"))?;
    let latest: Value = serde_json::from_slice(&get(&http, &format!("{api}/repos/{REPO}/releases/latest"))?)
        .map_err(|e| format!("the release list: {e}"))?;
    let tag = latest["tag_name"].as_str().unwrap_or("");
    let (version, mine) = (tag.strip_prefix('v').unwrap_or(tag), env!("CARGO_PKG_VERSION"));
    if !newer(version, mine) {
        println!("seimei {mine} is up to date (latest release: {})", if tag.is_empty() { "none" } else { tag });
        return Ok(());
    }
    let file = asset();
    let find_url = |name: &str| {
        latest["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["name"] == name)
            .and_then(|a| a["browser_download_url"].as_str())
            .map(String::from)
            .ok_or_else(|| format!("release {tag} has no {name}"))
    };
    let (bin_url, sig_url) = (find_url(&file)?, find_url(&format!("{file}.minisig"))?);
    if check {
        println!("seimei {version} is out (this is {mine}): `seimei update` installs it");
        return Ok(());
    }
    let (sig, data) = (get(&http, &sig_url)?, get(&http, &bin_url)?);
    verify(&key, &data, &String::from_utf8_lossy(&sig), version, &file)
        .map_err(|e| format!("not installing {file} {version}: {e}"))?;
    let exe = std::env::current_exe().map_err(|e| format!("this binary: {e}"))?;
    install(&exe, &data, version)?;
    let _ = std::fs::write(state.join(MARKER), version);
    println!("seimei {version} is in place of {mine} (the old one is {}.old).", exe.display());
    println!("A running server restarts on it once no turn runs.");
    Ok(())
}

pub async fn restart_when_idle(state: PathBuf, idle: impl Fn() -> bool, before: impl AsyncFn(&str)) {
    let marker = state.join(MARKER);
    loop {
        tokio::time::sleep(Duration::from_secs(20)).await;
        if !marker.exists() || !idle() {
            continue;
        }
        let version = std::fs::read_to_string(&marker).unwrap_or_default();
        let _ = std::fs::remove_file(&marker);
        eprintln!("seimei: restarting on the updated binary ({})", version.trim());
        before(version.trim()).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        std::process::exit(75);
    }
}

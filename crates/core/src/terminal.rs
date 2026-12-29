//! Kitty remote control for inspecting and typing into user terminal sessions.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use regex::Regex;
use serde_json::{Value, json};

use crate::util::{chars, data_dir, sha256_hex};

const REOPEN: &str = "This session's kitty was started before remote control was on. Close that kitty window (all \
                      its tabs) and resume the session in a new one to reply from here.";
const NO_RC: &str = "kitty remote control isn't set up on the server (`seimei setup` offers it)";

fn re(p: &str) -> Regex {
    Regex::new(p).expect("a valid pattern")
}

static SGR: LazyLock<Regex> = LazyLock::new(|| re(r"\x1b\[([0-9;:]*)m"));
static ESC: LazyLock<Regex> =
    LazyLock::new(|| re(r"\x1b(\[[0-9;:?]*[A-Za-z]|\][^\x07\x1b]*(\x07|\x1b\\)|[()][A-Z0-9])"));
static RULE: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*[─━]{8,}"));
static DASHES: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*╌{8,}"));
static DIALOG: LazyLock<Regex> =
    LazyLock::new(|| re(r"Enter to (select|confirm)|Esc to cancel|Do you want to (proceed|make this edit|create)"));
static SURVEY: LazyLock<Regex> = LazyLock::new(|| re(r"\b1: Bad\s+2: Fine\s+3: Good\s+0: Dismiss"));
static SELECT: LazyLock<Regex> = LazyLock::new(|| re(r"Enter to select · ↑/↓ to navigate"));
static CHECKBOX: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*[☐☒✔]\s"));
static PROMPT: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*❯"));
static OPTION: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*(?:❯\s*)?(\d+)\.\s+(.*)$"));
static WANT: LazyLock<Regex> = LazyLock::new(|| re(r"Do you want to (proceed|make this edit|create)"));

#[derive(Clone)]
pub struct Window {
    to: String,
    key: String,
    id: String,
}

fn password() -> Option<String> {
    password_in(&data_dir())
}

pub(crate) fn password_in(data: &Path) -> Option<String> {
    static PW: LazyLock<Regex> = LazyLock::new(|| re(r#"remote_control_password\s+"([^"]+)""#));
    type PwCache = HashMap<PathBuf, (Option<(SystemTime, u64)>, Option<String>)>;
    static CACHE: LazyLock<Mutex<PwCache>> = LazyLock::new(Default::default);
    let path = data.join("kitty-rc.conf");
    let sig = std::fs::metadata(&path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    if let Some((prev, val)) = CACHE.lock().unwrap().get(&path)
        && *prev == sig
    {
        return val.clone();
    }
    let val =
        sig.and_then(|_| std::fs::read_to_string(&path).ok()).and_then(|t| PW.captures(&t).map(|c| c[1].to_string()));
    let mut cache = CACHE.lock().unwrap();
    if cache.len() >= 16 {
        cache.clear();
    }
    cache.insert(path, (sig, val.clone()));
    val
}

pub fn window(pid: i64) -> Result<Window, String> {
    let env = crate::procfs::environ(pid).ok_or_else(|| "The session is gone.".to_string())?;
    let Some(id) = env.get("KITTY_WINDOW_ID") else {
        return Err("This session doesn't run in a kitty window".into());
    };
    let to = env.get("KITTY_LISTEN_ON").map(String::as_str).unwrap_or("");
    let key = env.get("KITTY_PUBLIC_KEY").map(String::as_str).unwrap_or("");
    match to.strip_prefix("unix:") {
        Some(sock) if !key.is_empty() && Path::new(sock).exists() => {
            Ok(Window { to: to.into(), key: key.into(), id: id.clone() })
        }
        _ => Err(REOPEN.into()),
    }
}

fn title(w: &Window) -> Result<String, String> {
    let out = run(w, "ls", &[], None, Duration::from_secs(10))?;
    let tree: Value = serde_json::from_str(&out).map_err(|_| "kitty sent no window list".to_string())?;
    let id = w.id.parse::<i64>().ok();
    tree.as_array()
        .into_iter()
        .flatten()
        .flat_map(|o| o["tabs"].as_array().into_iter().flatten())
        .flat_map(|t| t["windows"].as_array().into_iter().flatten())
        .find(|x| x["id"].as_i64().is_some() && x["id"].as_i64() == id)
        .map(|x| x["title"].as_str().unwrap_or("").to_string())
        .ok_or_else(|| "The window is gone.".to_string())
}

fn titled(title: &str, name: &str) -> bool {
    let rest = title.trim_start_matches(|c: char| !c.is_alphanumeric()).trim_end();
    !name.trim().is_empty() && rest == name.trim()
}

pub fn shows(pid: i64, name: &str) -> bool {
    let Ok(w) = window(pid) else { return false };
    title(&w).is_ok_and(|t| titled(&t, name))
        || run(&w, "get-text", &[], None, Duration::from_secs(10))
            .is_ok_and(|s| ruled(&s).is_some_and(|r| r == name.trim()))
}

fn ruled(screen: &str) -> Option<String> {
    let flat: Vec<String> = rows(screen, 30).iter().map(|r| plain(r)).collect();
    let at = (0..flat.len()).rev().find(|&i| i > 0 && PROMPT.is_match(&flat[i]) && RULE.is_match(&flat[i - 1]))?;
    let name = flat[at - 1].trim().trim_matches(['─', '━']).trim();
    (!name.is_empty()).then(|| name.to_string())
}

pub fn showing(pid: i64) -> Vec<String> {
    type SeenMap = HashMap<i64, (Instant, Vec<String>)>;
    static SEEN: LazyLock<Mutex<SeenMap>> = LazyLock::new(Default::default);
    if let Some((at, t)) = SEEN.lock().unwrap().get(&pid)
        && at.elapsed() < Duration::from_secs(12)
    {
        return t.clone();
    }
    let read = |w: &Window| {
        let t = title(w).ok()?.trim_start_matches(|c: char| !c.is_alphanumeric()).trim_end().to_string();
        let s = run(w, "get-text", &[], None, Duration::from_secs(10)).ok()?;
        Some([Some(t), ruled(&s)].into_iter().flatten().filter(|n| !n.is_empty()).collect())
    };
    let t: Vec<String> = window(pid).ok().filter(|_| password().is_some()).and_then(|w| read(&w)).unwrap_or_default();
    let mut seen = SEEN.lock().unwrap();
    seen.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(60));
    seen.insert(pid, (Instant::now(), t.clone()));
    t
}

pub fn reachable(pid: i64) -> Option<String> {
    match window(pid) {
        Err(e) => Some(e),
        Ok(_) if password().is_none() => Some(NO_RC.into()),
        Ok(_) => None,
    }
}

pub fn screen_of(pid: i64) -> i64 {
    let mut at = pid;
    for _ in 0..8 {
        if crate::procfs::env_var(at, "KITTY_WINDOW_ID").is_some() {
            return at;
        }
        match crate::procfs::stat(at) {
            Some(s) if s.ppid > 1 => at = s.ppid,
            _ => break,
        }
    }
    pid
}

fn run(w: &Window, cmd: &str, args: &[&str], data: Option<&str>, limit: Duration) -> Result<String, String> {
    let pw = password().ok_or(NO_RC)?;
    let mut c = Command::new("kitten");
    // Options before positional keys so kitty does not treat --match as typed keys.
    c.args(["@", "--to", &w.to, "--password-env", "KITTY_RC_PASSWORD", cmd, "--match", &format!("id:{}", w.id)]);
    if data.is_some() {
        c.arg("--stdin");
    }
    c.args(args)
        .env("KITTY_PUBLIC_KEY", &w.key)
        .env("KITTY_RC_PASSWORD", pw)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("kitty: {e}"))?;
    if let (Some(d), Some(mut input)) = (data, child.stdin.take()) {
        let d = d.to_string();
        std::thread::spawn(move || _ = input.write_all(d.as_bytes()));
    }
    child.stdin.take();
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = vec![];
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let end = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("kitty didn't answer".into());
            }
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if !status.success() {
        return Err(format!("kitty refused: {}", chars(String::from_utf8_lossy(&err).trim(), 200)));
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

async fn rc(w: &Window, cmd: &str, args: &[&str], data: Option<&str>) -> Result<String, String> {
    let (w, cmd, data) = (w.clone(), cmd.to_string(), data.map(String::from));
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    tokio::task::spawn_blocking(move || {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run(&w, &cmd, &refs, data.as_deref(), Duration::from_secs(15))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub fn screen_sync(pid: i64) -> Result<String, String> {
    run(&window(pid)?, "get-text", &[], None, Duration::from_secs(10))
        .map_err(|e| if e.starts_with("kitty refused") { "kitty refused.".into() } else { e })
}

fn plain(line: &str) -> String {
    ESC.replace_all(line, "").into_owned()
}

fn rows(text: &str, n: usize) -> Vec<&str> {
    let all: Vec<&str> = text.split(['\n', '\r']).filter(|r| !plain(r).trim().is_empty()).collect();
    all[all.len().saturating_sub(n)..].to_vec()
}

fn bright(line: &str) -> String {
    let (mut out, mut faint, mut pos) = (String::new(), false, 0);
    for m in SGR.captures_iter(line) {
        let whole = m.get(0).unwrap();
        if !faint {
            out.push_str(&line[pos..whole.start()]);
        }
        let mut codes: Vec<&str> = m[1].split([';', ':']).filter(|c| !c.is_empty()).collect();
        if codes.is_empty() {
            codes.push("0");
        }
        for (i, c) in codes.iter().enumerate() {
            if matches!(*c, "0" | "22" | "39") {
                faint = false;
            }
            let next = |k: usize| codes.get(i + k).copied();
            let grey = next(2).and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| (240..=248).contains(&n));
            if *c == "2" || *c == "90" || (*c == "38" && next(1) == Some("5") && (next(2) == Some("8") || grey)) {
                faint = true;
            }
        }
        pos = whole.end();
    }
    if !faint {
        out.push_str(&line[pos..]);
    }
    plain(&out)
}

pub fn dialog(text: &str) -> bool {
    rows(text, 30).iter().any(|r| DIALOG.is_match(&plain(r)))
}

pub fn survey(text: &str) -> bool {
    rows(text, 12).iter().any(|r| SURVEY.is_match(&plain(r)))
}

pub fn draft(ansi: &str) -> String {
    let rs = rows(ansi, 30);
    let flat: Vec<String> = rs.iter().map(|r| plain(r)).collect();
    let Some(at) = (0..flat.len()).rev().find(|&i| i > 0 && PROMPT.is_match(&flat[i]) && RULE.is_match(&flat[i - 1]))
    else {
        return String::new();
    };
    let mut typed = vec![];
    for i in at..rs.len() {
        if i > at && RULE.is_match(&flat[i]) {
            break;
        }
        typed.push(PROMPT.replace(&bright(rs[i]), "").trim().to_string());
    }
    typed.into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ")
}

fn question_rows(text: &str) -> Option<Vec<String>> {
    let rs: Vec<String> =
        rows(text, 30).iter().map(|r| plain(r).trim_end().to_string()).filter(|r| !r.trim().is_empty()).collect();
    if rs.is_empty() || !rs[rs.len().saturating_sub(4)..].iter().any(|r| SELECT.is_match(r)) {
        return None;
    }
    let head = (0..rs.len()).rev().find(|&i| CHECKBOX.is_match(&rs[i]))?;
    Some(rs[head..].to_vec())
}

pub fn question(text: &str) -> Option<Value> {
    static BOX: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*[☐☒✔]\s*"));
    static OTHER: LazyLock<Regex> = LazyLock::new(|| re(r"^Type something\.?$"));
    let rs = question_rows(text)?;
    let header = BOX.replace(&rs[0], "").trim().to_string();
    let (mut said, mut options, mut other): (Vec<String>, Vec<Value>, Option<i64>) = (vec![], vec![], None);
    for r in &rs[1..] {
        if RULE.is_match(r) || r.contains("Enter to select") {
            break;
        }
        if let Some(m) = OPTION.captures(r) {
            let label = m[2].trim().to_string();
            if OTHER.is_match(&label) {
                other = m[1].parse().ok();
            } else {
                options.push(json!({"label": label, "description": ""}));
            }
        } else if other.is_none() && !options.is_empty() {
            let o = options.last_mut().unwrap();
            o["description"] = json!(format!("{} {}", o["description"].as_str().unwrap_or(""), r.trim()).trim());
        } else if other.is_none() {
            said.push(r.trim().to_string());
        }
    }
    let q = said.join(" ").trim().to_string();
    if q.is_empty() || options.is_empty() {
        return None;
    }
    let labels: Vec<&str> = options.iter().map(|o| o["label"].as_str().unwrap_or("")).collect();
    let key = sha256_hex(format!("{q}\n{}", labels.join("\n")).as_bytes());
    Some(
        json!({"tool_id": format!("screen:{}", &key[..16]), "since": null, "answerable": true, "other": other, "questions": [{"question": q, "header": header, "multiSelect": false, "options": options}]}),
    )
}

pub fn permission(text: &str) -> Option<String> {
    static ASIDE: LazyLock<Regex> = LazyLock::new(|| re(r"^(Tip:|auto mode|mode\b)"));
    let rs: Vec<String> = rows(text, 40).iter().map(|r| plain(r).trim_end().to_string()).collect();
    if !rs[rs.len().saturating_sub(12)..].iter().any(|r| WANT.is_match(r)) {
        return None;
    }
    let top = (0..rs.len()).rev().find(|&i| RULE.is_match(&rs[i]))?;
    let title = rs.get(top + 1)?.trim().to_string();
    let dashes: Vec<usize> = (top + 1..rs.len()).filter(|&i| DASHES.is_match(&rs[i])).collect();
    let end = rs.iter().position(|r| r.contains("Do you want to")).unwrap_or(rs.len());
    let stop = dashes.first().copied().unwrap_or(end);
    let head: Vec<&str> = rs
        .get(top + 2..stop)
        .unwrap_or(&[])
        .iter()
        .map(|r| r.trim())
        .filter(|r| !r.is_empty() && !ASIDE.is_match(r) && !r.contains("choose \"switch to"))
        .collect();
    let boxed = match dashes.as_slice() {
        [a, b, ..] => rs[a + 1..*b].iter().map(|r| r.trim()).collect::<Vec<_>>().join(" "),
        _ => String::new(),
    };
    let body = if title.to_lowercase().contains("command") && !boxed.is_empty() {
        boxed
    } else if !head.is_empty() {
        head.join(" ")
    } else {
        boxed
    };
    Some(if body.is_empty() { title } else { format!("{title}: {body}") })
}

pub fn visible(text: &str, question: &str, n: i64, label: &str) -> bool {
    static SPACES: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));
    let Some(rs) = question_rows(text) else { return false };
    let block = SPACES.replace_all(&rs.join(" "), " ").into_owned();
    let q = chars(SPACES.replace_all(question, " ").trim(), 60);
    let option = re(&format!(r"(^|\s)(❯ )?{n}\. {}", regex::escape(&chars(label.trim(), 40))));
    block.contains(&q) && option.is_match(&block)
}

async fn type_text(w: &Window, text: &str, submit: &[&str]) -> Result<(), String> {
    let lines: Vec<&str> = text.split('\n').collect();
    for (i, line) in lines.iter().enumerate() {
        let cs: Vec<char> = line.chars().collect();
        for piece in cs.chunks(200) {
            rc(w, "send-text", &[], Some(&piece.iter().collect::<String>())).await?;
        }
        if i + 1 < lines.len() {
            rc(w, "send-key", &["shift+enter"], None).await?;
        }
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    for k in submit {
        rc(w, "send-key", &[k], None).await?;
    }
    Ok(())
}

async fn check_named(w: &Window, name: &str, screen: &str) -> Result<(), String> {
    let w2 = w.clone();
    let t = tokio::task::spawn_blocking(move || title(&w2)).await.map_err(|e| e.to_string())??;
    if !titled(&t, name) && ruled(screen).is_none_or(|r| r != name.trim()) {
        return Err("The session's terminal shows something else right now.".into());
    }
    Ok(())
}

pub async fn key(w: &Window, key: &str) -> Result<(), String> {
    rc(w, "send-key", &[key], None).await.map(|_| ())
}

pub async fn interrupt(pid: i64, named: Option<&str>) -> Result<(), String> {
    let w = window(pid)?;
    if let Some(name) = named {
        let now = rc(&w, "get-text", &["--ansi"], None).await?;
        check_named(&w, name, &now).await?;
    }
    key(&w, "escape").await
}

pub async fn text(w: &Window, data: &str) -> Result<(), String> {
    rc(w, "send-text", &[], Some(data)).await.map(|_| ())
}

pub async fn type_message(pid: i64, text: &str, named: Option<&str>) -> Result<(), String> {
    let w = window(pid)?;
    let mut now = rc(&w, "get-text", &["--ansi"], None).await?;
    if let Some(name) = named {
        check_named(&w, name, &now).await?;
    }
    if survey(&now) {
        rc(&w, "send-text", &[], Some("0")).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        now = rc(&w, "get-text", &["--ansi"], None).await?;
        if survey(&now) {
            return Err("The session shows a rating prompt on the server; dismiss it there first.".into());
        }
    }
    if dialog(&now) {
        return Err("The session shows a prompt on the server right now; answer that first.".into());
    }
    if !draft(&now).is_empty() {
        return Err("There is unsent text at the session's prompt on the server; send or clear it there first.".into());
    }
    type_text(&w, text, &["ctrl+x", "ctrl+s"]).await
}

pub async fn type_plain(pid: i64, text: &str, again: &[&str]) -> Result<(), String> {
    let w = window(pid)?;
    type_text(&w, text, &["enter"]).await?;
    for k in again {
        tokio::time::sleep(Duration::from_millis(300)).await;
        rc(&w, "send-key", &[k], None).await?;
    }
    Ok(())
}

pub async fn answer(pid: i64, question: &str, n: i64, label: &str) -> Result<(), String> {
    let w = window(pid)?;
    if !visible(&rc(&w, "get-text", &[], None).await?, question, n, label) {
        return Err("That question isn't on the session's screen any more".into());
    }
    rc(&w, "send-text", &[], Some(&n.to_string())).await.map(|_| ())
}

pub async fn answer_text(pid: i64, question: &str, other: i64, text: &str) -> Result<(), String> {
    let w = window(pid)?;
    if !visible(&rc(&w, "get-text", &[], None).await?, question, other, "Type something") {
        return Err("That question isn't on the session's screen any more".into());
    }
    rc(&w, "send-text", &[], Some(&other.to_string())).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    type_text(&w, text, &["enter"]).await
}

//! Out-of-band secrets written straight to `<state>/secrets/<name>` (mode 0600); values never enter chat or model context.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use crate::approvals::{Approvals, new_id};
use crate::events::EventLog;
use crate::tools::text;
use crate::util::{
    DirBuilderExt, as_text, chars, flag, local_time, now, read_state, set_mode, sh_quote, write_file, write_json,
};

pub const MAX_BYTES: usize = 16 << 10;
const MAX_NAME: usize = 40;

#[cfg(unix)]
fn check_dir_mode(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    m.mode() & 0o777 == 0o700
}
#[cfg(not(unix))]
fn check_dir_mode(_m: &std::fs::Metadata) -> bool {
    true
}

#[cfg(unix)]
fn nlink(m: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.nlink()
}
#[cfg(not(unix))]
fn nlink(_m: &std::fs::Metadata) -> u64 {
    1
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    Gone,
    Bad(String),
    Failed(String),
}

struct Open {
    name: String,
    label: String,
    multiline: bool,
    given: Option<Result<(), String>>,
}

pub struct Secrets {
    dir: PathBuf,
    index: Mutex<PathBuf>,
    events: Arc<EventLog>,
    approvals: Arc<Approvals>,
    open: Mutex<HashMap<String, Open>>,
}

pub fn check_name(name: &str) -> Result<(), String> {
    let ok = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-';
    if name.is_empty() || name.len() > MAX_NAME || !name.bytes().all(ok) {
        return Err(format!("a secret's name is 1 to {MAX_NAME} of a-z, 0-9, _ and -"));
    }
    Ok(())
}

pub fn clean(value: &str, multiline: bool) -> Result<String, String> {
    let value = if multiline { value.replace("\r\n", "\n") } else { value.into() };
    let body = value.trim_end_matches(['\r', '\n']);
    if body.trim().is_empty() {
        return Err("The secret is empty.".into());
    }
    if body.contains('\0') {
        return Err("The secret holds a NUL character.".into());
    }
    if !multiline && body.contains(['\r', '\n']) {
        return Err("A one-line secret holds no line break.".into());
    }
    let out = if multiline { format!("{body}\n") } else { body.into() };
    if out.len() > MAX_BYTES {
        return Err(format!("The secret is larger than {} KB.", MAX_BYTES >> 10));
    }
    Ok(out)
}

fn line(v: &Value, n: usize) -> String {
    chars(&as_text(v).split_whitespace().collect::<Vec<_>>().join(" "), n)
}

struct Forget<'a>(&'a Mutex<HashMap<String, Open>>, &'a str);
impl Drop for Forget<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(self.1);
    }
}

impl Secrets {
    pub fn new(state: &Path, events: Arc<EventLog>, approvals: Arc<Approvals>) -> Self {
        Self {
            dir: state.join("secrets"),
            index: Mutex::new(state.join("secrets.json")),
            events,
            approvals,
            open: Mutex::default(),
        }
    }

    fn folder(&self) -> Result<(), String> {
        if std::fs::symlink_metadata(&self.dir).is_err() {
            let _ = std::fs::DirBuilder::new().mode(0o700).create(&self.dir);
        }
        let m = std::fs::symlink_metadata(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(format!("{} is not a plain folder", self.dir.display()));
        }
        if !check_dir_mode(&m) {
            set_mode(&self.dir, 0o700).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn target(&self, name: &str) -> Result<PathBuf, String> {
        check_name(name)?;
        let path = self.dir.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() || !m.is_file() || nlink(&m) != 1 => {
                Err(format!("{} is a link or not a plain file, so seimei leaves it alone", path.display()))
            }
            _ => Ok(path),
        }
    }

    pub fn is_open(&self, aid: &str) -> bool {
        self.open.lock().unwrap().contains_key(aid)
    }

    pub async fn tool(&self, a: &Value) -> Value {
        if flag(&a["list"]) {
            let all = self.list();
            if all.is_empty() {
                return text("No secrets given yet.", false);
            }
            let mut lines = vec!["Secrets given so far (their values are never shown):".to_string()];
            for s in &all {
                let lbl = as_text(&s["label"]);
                let lbl = if lbl.is_empty() { String::new() } else { format!(" ({lbl})") };
                let at = local_time(s["t"].as_f64().unwrap_or(0.0), "%Y-%m-%d %H:%M");
                lines.push(format!("- {}{lbl}, given {at}: {}", as_text(&s["name"]), as_text(&s["path"])));
            }
            return text(&lines.join("\n"), false);
        }
        let name = as_text(&a["name"]).trim().to_string();
        let (label, reason) = (line(&a["label"], 80), line(&a["reason"], 300));
        if label.is_empty() || reason.is_empty() {
            return text("Not asked: the card needs a label and a reason.", true);
        }
        let multiline = flag(&a["multiline"]);
        let path = match self.folder().and_then(|_| self.target(&name)) {
            Ok(p) => p,
            Err(e) => return text(&format!("Not asked: {e}."), true),
        };
        let (replaces, aid) = (path.exists(), new_id());
        {
            let mut cards = self.open.lock().unwrap();
            if cards.values().any(|o| o.name == name) {
                return text(&format!("Not asked: a card for {name} is open already."), true);
            }
            cards.insert(aid.clone(), Open { name: name.clone(), label: label.clone(), multiline, given: None });
        }
        let _forget = Forget(&self.open, &aid);
        let mut detail = format!("{label}\n{reason}");
        if replaces {
            detail += &format!("\nIt replaces the secret given before as {name}.");
        }
        let what = json!({"action": "secret", "target": "ask you for a secret", "detail": detail,
            "secret": {"name": name, "label": label, "reason": reason, "multiline": multiline, "replaces": replaces}});
        let wait = *self.approvals.wait.lock().unwrap();
        let answer = self.approvals.card_as(aid.clone(), what, "seimei", None, Some(wait), None).await;
        let given = self.open.lock().unwrap().remove(&aid).and_then(|o| o.given);
        match (answer.outcome, given) {
            (_, Some(Ok(()))) => text(&saved(&path, replaces), false),
            (_, Some(Err(e))) => text(&format!("The user gave it, but seimei could not save it: {e}"), true),
            ("denied", _) => text("Not given: the user refused the card.", false),
            ("expired", _) => text("Not given: the card expired with no answer.", false),
            (outcome, _) => text(&format!("Not given: the card was {outcome}."), false),
        }
    }

    pub fn give(&self, aid: &str, value: &str, by: &str) -> Result<(), Refused> {
        let mut open = self.open.lock().unwrap();
        let Some(o) = open.get_mut(aid).filter(|o| o.given.is_none()) else { return Err(Refused::Gone) };
        let value = clean(value, o.multiline).map_err(Refused::Bad)?;
        let path = self.folder().and_then(|_| self.target(&o.name)).map_err(Refused::Failed)?;
        if !self.approvals.decide(aid, true, None, None) {
            return Err(Refused::Gone);
        }
        let saved = write_file(&path, value.as_bytes()).map_err(|e| format!("{}: {e}", path.display()));
        o.given = Some(saved.clone());
        if let Err(e) = saved {
            eprintln!("seimei: could not save secret {}: {e}", o.name);
            let _ = self.events.add(json!({"type": "system", "text": format!("Could not save secret {}.", o.name)}));
            return Err(Refused::Failed(e));
        }
        let mut rec = json!({"label": o.label, "t": now()});
        if !by.is_empty() {
            rec["by"] = json!(by);
        }
        self.edit(|idx| _ = idx.insert(o.name.clone(), rec));
        let from = if by.is_empty() { String::new() } else { format!(" via {by}") };
        let _ = self.events.add(json!({"type": "system", "text": format!("Saved secret {}{from}.", o.name)}));
        Ok(())
    }

    pub fn list(&self) -> Vec<Value> {
        let idx = read_state(&self.index.lock().unwrap()).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let mut out = vec![];
        for e in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if check_name(&name).is_err() || !e.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let rec = idx.get(&name).cloned().unwrap_or_default();
            let t = rec.get("t").cloned().unwrap_or_else(|| json!(crate::util::mtime(&e.path())));
            out.push(json!({"name": name, "label": rec.get("label").cloned().unwrap_or(json!("")), "t": t,
                "by": rec.get("by").cloned().unwrap_or(json!("")), "path": e.path().display().to_string()}));
        }
        out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        out
    }

    pub fn delete(&self, name: &str, by: &str) -> Result<bool, String> {
        check_name(name)?;
        match std::fs::symlink_metadata(&self.dir) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
                return Err(format!("{} is not a plain folder", self.dir.display()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(format!("{}: {e}", self.dir.display())),
        }
        let gone = match std::fs::remove_file(self.dir.join(name)) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(e.to_string()),
        };
        let mut had = false;
        self.edit(|idx| had = idx.remove(name).is_some());
        if gone || had {
            let from = if by.is_empty() { String::new() } else { format!(" via {by}") };
            let _ = self.events.add(json!({"type": "system", "text": format!("Deleted secret {name}{from}.")}));
        }
        Ok(gone || had)
    }

    fn edit(&self, f: impl FnOnce(&mut Map<String, Value>)) {
        let path = self.index.lock().unwrap();
        let mut idx = read_state(&path).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        f(&mut idx);
        if let Err(e) = write_json(&path, &idx) {
            eprintln!("seimei: saving {}: {e}", path.display());
        }
    }
}

fn saved(path: &Path, replaced: bool) -> String {
    let p = path.display();
    let q = sh_quote(&p.to_string());
    let what = if replaced { "Replaced; the new value is in" } else { "Given and saved in" };
    format!(
        "{what} {p} (mode 600). Use the path, never the value. Best, let the program read the file itself: a plugin's \
         *_file setting (token_file = \"{p}\"), or a program's stdin or file option (cmd < {q}, --password-stdin). \
         Otherwise put it in an environment variable the program reads: TOKEN=\"$(cat {q})\" cmd. Never put the value \
         in a command's arguments, where ps shows it to every local user, and never print it, echo it or read it with \
         a tool whose output you see: that puts it in the chat."
    )
}

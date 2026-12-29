//! Secrets the user types into a card: an API token, a password, a key (docs/security.md).
//! The value goes from the client to a file under the state folder in its own POST, never through the chat, the event log or the model; the agent gets only the file's path.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

/// Whether a folder's mode is exactly 700 (Unix); Windows has no mode bits.
#[cfg(unix)]
fn private_mode(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    m.mode() & 0o777 == 0o700
}
#[cfg(not(unix))]
fn private_mode(_m: &std::fs::Metadata) -> bool {
    true
}

/// Hard-link count; Windows files may carry several links and the check is Unix-only.
#[cfg(unix)]
fn link_count(m: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.nlink()
}
#[cfg(not(unix))]
fn link_count(_m: &std::fs::Metadata) -> u64 {
    1
}

use crate::approvals::{Approvals, new_id};
use crate::events::EventLog;
use crate::tools::text;
use crate::util::{DirBuilderExt, as_text, chars, flag, local_time, now, read_state, set_mode, sh_quote, write_file, write_json};

/// A value's size cap, in bytes.
pub const MAX_BYTES: usize = 16 << 10;
const MAX_NAME: usize = 40;
const MAX_LABEL: usize = 80;
const MAX_REASON: usize = 300;

/// Why a value was not taken.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// No open secret card has this id: unknown, answered, refused or expired.
    Gone,
    /// The value itself: empty, too large, or a line break in a one-line secret.
    Bad(String),
    /// It could not be saved.
    Failed(String),
}

/// An open secret card: the name its value is saved under.
struct Open {
    name: String,
    label: String,
    multiline: bool,
    /// Set by give: Ok once the value is saved, Err when saving it failed.
    given: Option<Result<(), String>>,
}

pub struct Secrets {
    /// secrets/ in the state folder (700): one file (600) for each value.
    dir: PathBuf,
    /// secrets.json: each one's label, when it was given and from where; never a value.
    index: Mutex<PathBuf>,
    events: Arc<EventLog>,
    approvals: Arc<Approvals>,
    /// The open secret cards, by card id.
    open: Mutex<HashMap<String, Open>>,
}

/// A secret's name: 1 to 40 of a-z, 0-9, _ and -, so it is one plain file name.
pub fn check_name(name: &str) -> Result<(), String> {
    let good = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-';
    if name.is_empty() || name.len() > MAX_NAME || !name.bytes().all(good) {
        return Err(format!("a secret's name is 1 to {MAX_NAME} of a-z, 0-9, _ and -"));
    }
    Ok(())
}

/// The value as it is saved: a one-line secret loses its trailing line break, a multiline one (a PEM key) ends in exactly one.
pub fn clean(value: &str, multiline: bool) -> Result<String, String> {
    let value = if multiline { value.replace("\r\n", "\n") } else { value.to_string() };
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
    let out = if multiline { format!("{body}\n") } else { body.to_string() };
    if out.len() > MAX_BYTES {
        return Err(format!("The secret is larger than {} KB.", MAX_BYTES >> 10));
    }
    Ok(out)
}

/// One line of the agent's text for the card, cut to n characters.
fn line(v: &Value, n: usize) -> String {
    chars(&as_text(v).split_whitespace().collect::<Vec<_>>().join(" "), n)
}

/// Removes an open card however its tool call ends, also when the call is dropped.
struct Forget<'a> {
    open: &'a Mutex<HashMap<String, Open>>,
    aid: &'a str,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        self.open.lock().unwrap().remove(self.aid);
    }
}

impl Secrets {
    pub fn new(state: &Path, events: Arc<EventLog>, approvals: Arc<Approvals>) -> Secrets {
        Secrets {
            dir: state.join("secrets"),
            index: Mutex::new(state.join("secrets.json")),
            events,
            approvals,
            open: Mutex::default(),
        }
    }

    /// The secrets folder, made 700 when missing; Err when it is a link or not a folder.
    fn folder(&self) -> Result<(), String> {
        if std::fs::symlink_metadata(&self.dir).is_err() {
            let _ = std::fs::DirBuilder::new().mode(0o700).create(&self.dir);
        }
        let m = std::fs::symlink_metadata(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(format!("{} is not a plain folder", self.dir.display()));
        }
        if !private_mode(&m) {
            set_mode(&self.dir, 0o700).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Where a name's value goes. Err when something else is there: a link of either kind, a folder.
    fn target(&self, name: &str) -> Result<PathBuf, String> {
        check_name(name)?;
        let path = self.dir.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() || !m.is_file() || link_count(&m) != 1 => {
                Err(format!("{} is a link or not a plain file, so seimei leaves it alone", path.display()))
            }
            _ => Ok(path),
        }
    }

    /// Whether this card id is an open secret card: only its own POST answers it with a value.
    pub fn is_open(&self, aid: &str) -> bool {
        self.open.lock().unwrap().contains_key(aid)
    }

    /// The secret tool: list them, or ask with a card and wait for the value, a refusal or the expiry.
    pub async fn tool(&self, a: &Value) -> Value {
        if flag(&a["list"]) {
            return self.listing();
        }
        let name = as_text(&a["name"]).trim().to_string();
        let (label, reason) = (line(&a["label"], MAX_LABEL), line(&a["reason"], MAX_REASON));
        if label.is_empty() || reason.is_empty() {
            return text("Not asked: the card needs a label and a reason.", true);
        }
        let multiline = flag(&a["multiline"]);
        let path = match self.folder().and_then(|_| self.target(&name)) {
            Ok(p) => p,
            Err(e) => return text(&format!("Not asked: {e}."), true),
        };
        let replaces = path.exists();
        let aid = new_id();
        let open = Open { name: name.clone(), label: label.clone(), multiline, given: None };
        // In the list before the card shows: a quick answer must find it.
        // One card per name: two would both say new, and the second would overwrite the first.
        {
            let mut cards = self.open.lock().unwrap();
            if cards.values().any(|o| o.name == name) {
                return text(&format!("Not asked: a card for {name} is open already."), true);
            }
            cards.insert(aid.clone(), open);
        }
        let _forget = Forget { open: &self.open, aid: &aid };
        let mut detail = format!("{label}\n{reason}");
        if replaces {
            detail += &format!("\nIt replaces the secret given before as {name}.");
        }
        let what = json!({"action": "secret", "target": "ask you for a secret", "detail": detail,
            "secret": {"name": name, "label": label, "reason": reason, "multiline": multiline, "replaces": replaces}});
        let wait = *self.approvals.wait.lock().unwrap();
        let answer = self.approvals.card_as(aid.clone(), what, "seimei", None, Some(wait), None).await;
        let given = self.open.lock().unwrap().remove(&aid).and_then(|o| o.given);
        // What was saved decides: a value that came at the instant the card expired is still saved.
        match (answer.outcome, given) {
            (_, Some(Ok(()))) => text(&saved(&path, replaces), false),
            (_, Some(Err(e))) => text(&format!("The user gave it, but seimei could not save it: {e}"), true),
            ("denied", _) => text("Not given: the user refused the card.", false),
            ("expired", _) => text("Not given: the card expired with no answer.", false),
            (outcome, _) => text(&format!("Not given: the card was {outcome}."), false),
        }
    }

    /// The user's value for an open card, from its own POST: saved, then the card ends as given.
    /// `by` names the device it came from, for the chat; "" when there is no login.
    pub fn give(&self, aid: &str, value: &str, by: &str) -> Result<(), Refused> {
        let mut open = self.open.lock().unwrap();
        let Some(o) = open.get_mut(aid).filter(|o| o.given.is_none()) else { return Err(Refused::Gone) };
        let value = clean(value, o.multiline).map_err(Refused::Bad)?;
        let path = self.folder().and_then(|_| self.target(&o.name)).map_err(Refused::Failed)?;
        // The card is answered before anything is written: an expiry or a refusal can no longer end it.
        if !self.approvals.decide(aid, true, None, None) {
            return Err(Refused::Gone);
        }
        let saved = write_file(&path, value.as_bytes()).map_err(|e| format!("{}: {e}", path.display()));
        o.given = Some(saved.clone());
        if let Err(e) = saved {
            eprintln!("seimei: could not save secret {}: {e}", o.name);
            // The card already ends as given, so the chat says it was not saved.
            let _ = self.events.add(json!({"type": "system", "text": format!("Could not save secret {}.", o.name)}));
            return Err(Refused::Failed(e));
        }
        let mut rec = json!({"label": o.label, "t": now()});
        if !by.is_empty() {
            rec["by"] = json!(by);
        }
        self.edit(|index| _ = index.insert(o.name.clone(), rec));
        let from = if by.is_empty() { String::new() } else { format!(" via {by}") };
        let _ = self.events.add(json!({"type": "system", "text": format!("Saved secret {}{from}.", o.name)}));
        Ok(())
    }

    /// Each secret given so far, by name: its label, when and from where, and its path; never a value.
    /// A file with no record (put there by hand) shows by name and time only.
    pub fn list(&self) -> Vec<Value> {
        let index = self.read();
        let mut out = vec![];
        for e in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if check_name(&name).is_err() || !e.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let rec = index.get(&name).cloned().unwrap_or_default();
            let t = rec.get("t").cloned().unwrap_or_else(|| json!(crate::util::mtime(&e.path())));
            out.push(json!({"name": name, "label": rec.get("label").cloned().unwrap_or(json!("")), "t": t,
                "by": rec.get("by").cloned().unwrap_or(json!("")), "path": e.path().display().to_string()}));
        }
        out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        out
    }

    /// Deletes a secret's file and its record; false when there was none.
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
        self.edit(|index| had = index.remove(name).is_some());
        if gone || had {
            let from = if by.is_empty() { String::new() } else { format!(" via {by}") };
            let _ = self.events.add(json!({"type": "system", "text": format!("Deleted secret {name}{from}.")}));
        }
        Ok(gone || had)
    }

    fn read(&self) -> Map<String, Value> {
        let index = self.index.lock().unwrap();
        read_state(&index).and_then(|v| v.as_object().cloned()).unwrap_or_default()
    }

    /// Changes secrets.json under its lock.
    fn edit(&self, f: impl FnOnce(&mut Map<String, Value>)) {
        let path = self.index.lock().unwrap();
        let mut index = read_state(&path).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        f(&mut index);
        if let Err(e) = write_json(&path, &index) {
            eprintln!("seimei: saving {}: {e}", path.display());
        }
    }

    /// The list for the agent: names, labels, times and paths.
    fn listing(&self) -> Value {
        let all = self.list();
        if all.is_empty() {
            return text("No secrets given yet.", false);
        }
        let mut lines = vec!["Secrets given so far (their values are never shown):".to_string()];
        for s in &all {
            let label = as_text(&s["label"]);
            let label = if label.is_empty() { String::new() } else { format!(" ({label})") };
            let at = local_time(s["t"].as_f64().unwrap_or(0.0), "%Y-%m-%d %H:%M");
            lines.push(format!("- {}{label}, given {at}: {}", as_text(&s["name"]), as_text(&s["path"])));
        }
        text(&lines.join("\n"), false)
    }
}

/// What the agent gets once the value is saved: where it is and how to use it without seeing it.
/// A command's arguments show in ps to every local user, so the value never goes there.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_advice_quotes_the_path_and_keeps_the_value_out_of_arguments() {
        let said = saved(Path::new("/home/a b/secrets/x"), false);
        assert!(
            said.contains("cmd < '/home/a b/secrets/x'") && said.contains("TOKEN=\"$(cat '/home/a b/secrets/x')\" cmd"),
            "{said}"
        );
        assert!(said.contains("ps shows it"), "{said}");
    }

    #[test]
    fn names_are_plain_file_names() {
        for good in ["ha_token", "pbs-key", "a", "x1"] {
            assert_eq!(check_name(good), Ok(()), "{good}");
        }
        let long = "a".repeat(41);
        for bad in ["", "Ha", "a/b", "..", ".", "a.b", "a b", "\u{43a}\u{43b}\u{44e}\u{447}", long.as_str()] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_value_keeps_its_text_and_loses_only_a_trailing_line_break() {
        assert_eq!(clean(" tok en \n", false).unwrap(), " tok en ");
        assert_eq!(clean("tok\r\n", false).unwrap(), "tok");
        assert!(clean("a\nb", false).is_err());
        assert!(clean("\n \n", false).is_err());
        assert!(clean("a\0b", false).is_err());
        let pem = "-----BEGIN KEY-----\r\nabc\r\n-----END KEY-----";
        assert_eq!(clean(pem, true).unwrap(), "-----BEGIN KEY-----\nabc\n-----END KEY-----\n");
        assert_eq!(clean("a\nb\n\n\n", true).unwrap(), "a\nb\n");
        assert_eq!(clean(&"x".repeat(MAX_BYTES), false).unwrap().len(), MAX_BYTES);
        assert!(clean(&"x".repeat(MAX_BYTES + 1), false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn delete_refuses_symlinked_dir_and_skips_missing_dir() {
        let base = std::env::temp_dir().join(format!("seimei-secrets-del-{}", crate::util::uuid4()));
        let state = base.join("state");
        let outside = base.join("outside");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let target = outside.join("tok");
        std::fs::write(&target, "keep").unwrap();

        let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
        let approvals = Arc::new(Approvals::new(events.clone()));
        let secrets = Secrets::new(&state, events, approvals);

        // Missing secrets/ returns Ok(false) without creating the directory.
        assert_eq!(secrets.delete("tok", ""), Ok(false));
        assert!(std::fs::symlink_metadata(state.join("secrets")).is_err());

        // A symlinked secrets/ directory is refused and the outside file stays intact.
        std::os::unix::fs::symlink(&outside, state.join("secrets")).unwrap();
        let err = secrets.delete("tok", "").unwrap_err();
        assert!(err.contains("not a plain folder"), "{err}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");

        let _ = std::fs::remove_dir_all(&base);
    }
}

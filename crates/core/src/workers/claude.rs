//! The Claude Code adapter: config layout, CLI flags, pricing table, daemon/peer IPC, and hooks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use regex::Regex;
pub use seimei_proto::peer::Delivery;
use seimei_proto::{HookMatcher, daemon, peer};
use serde_json::{Value, json};

use crate::paths::home;
use crate::util::{chars, read_tail, uuid4};

pub const KIND: &str = "claude";
pub const TITLE: &str = "Claude";
pub const NAME: &str = "Claude Code";
pub const STOP_CMD: &str = "claude stop";
pub const DAEMON_NAME: &str = "Claude Code's daemon";
pub const TESTED: (u32, u32) = (2, 1);
pub const OFF_TOOLS: [&str; 11] = [
    "Workflow",
    "NotebookEdit",
    "CronCreate",
    "CronDelete",
    "CronList",
    "RemoteTrigger",
    "PushNotification",
    "DesignSync",
    "EnterWorktree",
    "ExitWorktree",
    "ScheduleWakeup",
];
pub const WORKER_OFF: [&str; 3] = ["AskUserQuestion", "SendMessage", "ListAgents"];
pub const DISPATCHER_OFF: [&str; 2] = ["Agent", "LSP"];
pub const TODO_TOOLS: [&str; 2] = ["TaskCreate", "TaskUpdate"];
pub const SETTING_SOURCES: [&str; 3] = ["user", "project", "local"];
pub const EFFORT_SET: [&str; 2] = ["Set effort level", "Effort level"];
pub const NO_CONNECTORS: (&str, &str) = ("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
pub const CLEAN_ENV: [&str; 9] = [
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_BRIDGE_SESSION_ID",
    "CLAUDE_JOB_DIR",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "LD_PRELOAD",
];
const RELAYED: &str = "the user, via seimei";

/// USD per million tokens: input, 5m cache write, 1h cache write, cache read, output. Longest prefix wins.
pub const PRICES_CHECKED: &str = "2026-11-09";
pub const PRICES: [(&str, [f64; 5]); 21] = [
    ("claude-fable-5-2", [8.0, 10.0, 16.0, 0.2, 40.0]),
    ("claude-fable-5-1", [10.0, 12.5, 20.0, 0.25, 50.0]),
    ("claude-mythos-5-1", [10.0, 12.5, 20.0, 0.25, 50.0]),
    ("claude-fable-5", [10.0, 12.5, 20.0, 1.0, 50.0]),
    ("claude-mythos-5", [10.0, 12.5, 20.0, 1.0, 50.0]),
    ("claude-opus-5-5", [4.0, 5.0, 8.0, 0.2, 20.0]),
    ("claude-opus-5", [5.0, 6.25, 10.0, 0.5, 25.0]),
    ("claude-opus-4-8", [5.0, 6.25, 10.0, 0.5, 25.0]),
    ("claude-opus-4-7", [5.0, 6.25, 10.0, 0.5, 25.0]),
    ("claude-opus-4-6", [5.0, 6.25, 10.0, 0.5, 25.0]),
    ("claude-opus-4-5", [5.0, 6.25, 10.0, 0.5, 25.0]),
    ("claude-opus-4-1", [15.0, 18.75, 30.0, 1.5, 75.0]),
    ("claude-opus-4", [15.0, 18.75, 30.0, 1.5, 75.0]),
    ("claude-sonnet-5-5", [2.0, 2.5, 4.0, 0.1, 10.0]),
    ("claude-sonnet-5", [2.0, 2.5, 4.0, 0.2, 10.0]),
    ("claude-sonnet-4-6", [3.0, 3.75, 6.0, 0.3, 15.0]),
    ("claude-sonnet-4-5", [3.0, 3.75, 6.0, 0.3, 15.0]),
    ("claude-sonnet-4", [3.0, 3.75, 6.0, 0.3, 15.0]),
    ("claude-haiku-5-5", [0.1, 0.125, 0.2, 0.01, 0.5]),
    ("claude-haiku-4-5", [1.0, 1.25, 2.0, 0.1, 5.0]),
    ("claude-haiku-3-5", [0.8, 1.0, 1.6, 0.08, 4.0]),
];
pub const LONG: (&str, u64, [f64; 5]) = ("claude-haiku-5-5", 100_000, [0.5, 0.625, 1.0, 0.05, 2.5]);
pub const FAST: [(&str, f64, f64); 4] = [
    ("claude-fable-5-2", 16.0, 80.0),
    ("claude-opus-5-5", 8.0, 40.0),
    ("claude-opus-5", 10.0, 50.0),
    ("claude-opus-4-8", 10.0, 50.0),
];

static WRAPPER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\S*\b(ba|z|fi|da)?sh -c .*shell-snapshots/").unwrap());
static EVAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)eval '(.*)' < /dev/null").unwrap());
static LSP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(^|/)(clangd|pyright|pyright-langserver|pylsp|basedpyright|rust-analyzer|gopls|tsserver|typescript-language-server|jdtls|lua-language-server|\S*-language-server|\S*-lsp)(\s|$)").unwrap()
});
static TASK_OUTPUT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/tmp/claude-\d+/[^/]+/[0-9a-f-]+/tasks/[\w-]+\.output$").unwrap());

pub fn model_name(short: &str) -> String {
    format!("claude-{short}")
}
pub fn is_model(model: &str) -> bool {
    model.starts_with("claude-")
}
pub fn config_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map_or_else(|| home().join(".claude"), PathBuf::from)
}
pub fn projects_dir() -> PathBuf {
    config_dir().join("projects")
}
pub fn registry_dir() -> PathBuf {
    config_dir().join("sessions")
}
pub fn jobs_dir() -> PathBuf {
    config_dir().join("jobs")
}
pub fn is_task_output(path: &str) -> bool {
    TASK_OUTPUT.is_match(path)
}
pub fn is_wrapper(cmd: &str) -> bool {
    WRAPPER.is_match(cmd)
}
pub fn is_language_server(cmd: &str) -> bool {
    LSP.is_match(cmd)
}
pub fn background(s: &Value) -> bool {
    !s["job"].is_null() && s["job"] != "" && s["job"] != false
}
pub fn effort_command(effort: &str) -> String {
    format!("/effort {effort}")
}
pub fn resume_argv(session_id: String) -> Vec<String> {
    vec![seimei_proto::Options::default().cli_path().display().to_string(), "--resume".into(), session_id]
}

pub fn strip_env(c: &mut Command) {
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("CLAUDE") {
            c.env_remove(k);
        }
    }
}

pub fn inbox(rec: &Value, address: &str) -> Option<PathBuf> {
    let path = PathBuf::from(address.strip_prefix("uds:")?);
    (rec["peerProtocol"].as_i64() == Some(peer::PROTOCOL) && path.exists()).then_some(path)
}

pub async fn relay(inbox: &Path, mode: &str, text: &str) -> std::io::Result<Delivery> {
    peer::send(inbox, RELAYED, mode, &uuid4(), text).await
}

pub fn relayed(text: &str) -> Option<String> {
    let open = text.find("<cross-session-message ")?;
    let tag = &text[open..open + text[open..].find('>')?];
    if !tag.contains(&format!("from-name=\"{RELAYED}\"")) {
        return None;
    }
    let body = &text[open + tag.len() + 1..];
    Some(body.split("</cross-session-message>").next().unwrap_or(body).trim().into())
}

pub fn forked_from(pid: i64) -> Option<String> {
    let args = crate::procfs::cmdline(pid);
    (!args.is_empty()).then(|| fork_origin(&args)).flatten()
}

pub fn attach_clients() -> Vec<i64> {
    crate::procfs::pids()
        .into_iter()
        .filter(|&pid| {
            let args = crate::procfs::cmdline(pid);
            let exe = args.first().map(String::as_str).unwrap_or("");
            (exe.ends_with("/claude") || exe == "claude") && args.get(1).map(String::as_str) == Some("attach")
        })
        .collect()
}

pub fn fork_origin(args: &[String]) -> Option<String> {
    if !args.iter().any(|a| a == "--fork-session") {
        return None;
    }
    let resumed = match args.iter().position(|a| a == "--resume" || a == "-r") {
        Some(i) => args.get(i + 1)?.clone(),
        None => args.iter().find_map(|a| a.strip_prefix("--resume=").map(String::from))?,
    };
    let stem = Path::new(&resumed).file_stem()?.to_string_lossy().into_owned();
    Some(stem).filter(|s| s.len() >= 8 && !s.starts_with('-'))
}

pub fn held_note(rec: &Value) -> String {
    match rec["jobId"].as_str().filter(|j| rec["kind"] == "bg" && !j.is_empty()) {
        Some(job) => format!("It waits for your OK in the session: claude attach {job} opens it in a terminal."),
        None => "It waits for your OK in the session's terminal.".into(),
    }
}

fn daemon_of(job: &str) -> Option<PathBuf> {
    let uid = crate::sys::uid();
    let bases = [std::env::temp_dir(), PathBuf::from("/tmp")].map(|t| t.join(format!("cc-daemon-{uid}")));
    bases
        .iter()
        .filter_map(|b| std::fs::read_dir(b).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|d| ["pty", "rv"].iter().any(|k| d.join(k).join(format!("{job}.sock")).exists()))
        .map(|d| d.join("control.sock"))
        .find(|c| c.exists())
}

pub fn job_reachable(rec: &Value) -> bool {
    rec["jobId"].as_str().is_some_and(|j| rec["kind"] == "bg" && !j.is_empty() && daemon_of(j).is_some())
        && config_dir().join("daemon").join("control.key").exists()
}

pub async fn reply_to_job(rec: &Value, text: &str) -> Result<(), String> {
    let job = rec["jobId"].as_str().filter(|j| rec["kind"] == "bg" && !j.is_empty()).ok_or("not a background job")?;
    let control = daemon_of(job).ok_or("no daemon runs the job")?;
    let key = std::fs::read_to_string(config_dir().join("daemon").join("control.key")).map_err(|e| e.to_string())?;
    for _ in 0..10 {
        match daemon::reply(&control, key.trim(), job, text).await.map_err(|e| e.to_string())? {
            Ok(()) => return Ok(()),
            Err(r) if r.passing() => tokio::time::sleep(Duration::from_millis(300)).await,
            Err(r) => return Err(format!("{} ({})", r.error, r.code)),
        }
    }
    Err("the job is still starting".into())
}

pub fn transcript_path(session: &str, cwd: &str) -> PathBuf {
    let folder: String = cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    projects_dir().join(folder).join(format!("{session}.jsonl"))
}

type TranscriptCache = HashMap<(PathBuf, String, String), (PathBuf, SystemTime, u64)>;
static TRANSCRIPT_CACHE: LazyLock<Mutex<TranscriptCache>> = LazyLock::new(Default::default);

pub fn evict_idle() {
    let mut cache = TRANSCRIPT_CACHE.lock().unwrap();
    cache.clear();
    cache.shrink_to_fit();
}

pub fn transcript(session: &str, cwd: &str) -> Option<PathBuf> {
    let projects = projects_dir();
    let key = (projects.clone(), session.into(), cwd.into());
    if let Some((path, mtime, len)) = TRANSCRIPT_CACHE.lock().unwrap().get(&key).cloned()
        && let Ok(meta) = std::fs::metadata(&path)
        && meta.len() == len
        && meta.modified().ok() == Some(mtime)
    {
        return Some(path);
    }
    let mut sid = session.to_string();
    for _ in 0..8 {
        let mut path = transcript_path(&sid, cwd);
        if !path.exists() {
            let name = format!("{sid}.jsonl");
            path = std::fs::read_dir(&projects).ok()?.flatten().map(|d| d.path().join(&name)).find(|p| p.exists())?;
        }
        let tail = read_tail(&path, 4096).ok()?;
        let next = memchr::memmem::find(&tail, b"continued-in").and_then(|_| {
            tail.split(|&b| b == b'\n').rev().take(3).find_map(|line| {
                let row: Value = serde_json::from_slice(line).ok()?;
                (row["type"] == "continued-in")
                    .then(|| row["continuedInSessionId"].as_str().map(String::from))
                    .flatten()
            })
        });
        match next {
            Some(n) => sid = n,
            None => {
                if let Ok(meta) = std::fs::metadata(&path)
                    && let Ok(mtime) = meta.modified()
                {
                    let mut cache = TRANSCRIPT_CACHE.lock().unwrap();
                    if cache.len() >= 128 {
                        cache.clear();
                    }
                    cache.insert(key, (path.clone(), mtime, meta.len()));
                }
                return Some(path);
            }
        }
    }
    None
}

pub fn typed_turns(out: &mut Vec<String>) {
    let Ok(dirs) = std::fs::read_dir(projects_dir()) else { return };
    for f in dirs.flatten().filter_map(|d| std::fs::read_dir(d.path()).ok()).flatten().flatten() {
        let p = f.path();
        if p.extension().is_none_or(|e| e != "jsonl") {
            continue;
        }
        let Ok(text) = std::fs::read(&p) else { continue };
        for line in String::from_utf8_lossy(&text).lines() {
            if !line.contains("\"type\":\"user\"")
                || line.contains("\"toolUseResult\"")
                || line.contains("\"tool_result\"")
            {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            if v["type"] != "user" || v["isMeta"] == true || v["isSidechain"] == true || v["isCompactSummary"] == true {
                continue;
            }
            match &v["message"]["content"] {
                Value::String(s) => out.push(s.clone()),
                Value::Array(blocks) => out.push(
                    blocks
                        .iter()
                        .filter(|b| b["type"] == "text")
                        .filter_map(|b| b["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
                _ => {}
            }
        }
    }
}

pub fn waiting_text(w: Option<&str>) -> String {
    match w.filter(|w| !w.is_empty()) {
        None => "Waiting on the server".into(),
        Some("dialog open") => "A dialog is open on the server".into(),
        Some("input needed") => "Input on the server".into(),
        Some("sandbox request") => "A sandboxed command wants network access".into(),
        Some("goal proposal") => "Proposed a session goal".into(),
        Some(w) => format!("Waiting on the server: {w}"),
    }
}

pub fn job_command(cmd: &str) -> String {
    match EVAL.captures(cmd) {
        Some(m) if WRAPPER.is_match(cmd) => m[1].replace("'\\''", "'"),
        _ => cmd.into(),
    }
}

pub fn stop_job(job: &str) -> String {
    let mut c = Command::new(seimei_proto::Options::default().cli_path());
    c.args(["stop", job]).current_dir("/");
    for k in CLEAN_ENV {
        c.env_remove(k);
    }
    let out = match c.output() {
        Ok(o) => o,
        Err(e) => return e.to_string(),
    };
    if out.status.success() {
        return String::new();
    }
    let said =
        chars(String::from_utf8_lossy(if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).trim(), 300);
    if said.is_empty() { format!("exit {}", out.status.code().unwrap_or(-1)) } else { said }
}

pub fn version() -> Option<String> {
    let out = Command::new(seimei_proto::Options::default().cli_path())
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    String::from_utf8_lossy(&out.stdout).split_whitespace().next().map(String::from)
}

pub fn worker_env(subagents: &str, compact_at: Option<f64>) -> Vec<(String, String)> {
    let mut env = vec![
        (NO_CONNECTORS.0.into(), NO_CONNECTORS.1.into()),
        ("CLAUDE_CODE_DISABLE_AUTO_MEMORY".into(), "1".into()),
        ("CLAUDE_CODE_SUBAGENT_MODEL".into(), subagents.into()),
        ("CLAUDE_CODE_ENABLE_TODO_TOOLS".into(), "1".into()),
    ];
    if let Some(cap) = compact_at {
        env.push(("CLAUDE_CODE_AUTO_COMPACT_WINDOW".into(), format!("{}", cap as i64)));
    }
    env
}

pub fn dispatcher_env(compact_window: i64) -> Vec<(String, String)> {
    vec![
        (NO_CONNECTORS.0.into(), NO_CONNECTORS.1.into()),
        ("CLAUDE_CODE_AUTO_COMPACT_WINDOW".into(), compact_window.to_string()),
    ]
}

pub fn hooks(after: &[&str]) -> Vec<(String, Vec<HookMatcher>)> {
    let h = |id: &str| HookMatcher { matcher: None, callbacks: vec![id.into()], timeout: None };
    vec![
        ("PostToolUseFailure".into(), vec![h("failed")]),
        ("PostToolUse".into(), after.iter().map(|id| h(id)).collect()),
    ]
}

pub fn deny_rules(paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .flat_map(|p| {
            let p = match p.strip_suffix('/') {
                Some(dir) => format!("{dir}/**"),
                None if Path::new(p).is_dir() => format!("{p}/**"),
                None => p.clone(),
            };
            ["Read", "Edit"].map(move |tool| format!("{tool}(/{p})"))
        })
        .collect()
}

pub fn settings(deny: &[String], compact: Option<&Path>) -> String {
    let mut s = json!({"permissions": {"deny": deny_rules(deny)}});
    if let Some(path) = compact {
        let quoted = shlex::try_quote(&path.display().to_string()).map(|q| q.into_owned()).unwrap_or_default();
        s["hooks"] = json!({"PreCompact": [{"hooks": [{"type": "command", "command": format!("cat {quoted}")}]}]});
    }
    s.to_string()
}

pub fn after_tool_context(text: &str) -> Value {
    json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": text}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_is_the_command_inside_the_snapshot_wrapper() {
        let wrapped = "/bin/bash -c source /home/me/.claude/shell-snapshots/snapshot-bash-1.sh && eval 'cargo test -p x' < /dev/null && pwd -P >| /tmp/cwd";
        assert_eq!(job_command(wrapped), "cargo test -p x");
        let quoted = "bash -c x shell-snapshots/s.sh; eval 'echo '\\''hi'\\''' < /dev/null";
        assert_eq!(job_command(quoted), "echo 'hi'");
        assert_eq!(job_command("python3 server.py"), "python3 server.py", "a plain command stays");
    }

    #[test]
    fn denied_paths_become_read_and_edit_rules() {
        let rules = deny_rules(&["/d/auth.json".into(), "/d/signing/".into()]);
        assert_eq!(
            rules,
            ["Read(//d/auth.json)", "Edit(//d/auth.json)", "Read(//d/signing/**)", "Edit(//d/signing/**)"]
        );
        let s: Value = serde_json::from_str(&settings(&["/d/unlock".into()], None)).unwrap();
        assert_eq!(s, json!({"permissions": {"deny": ["Read(//d/unlock)", "Edit(//d/unlock)"]}}));
    }

    #[test]
    fn a_moved_job_names_the_session_it_continues() {
        let args = |a: &str| a.split(' ').map(String::from).collect::<Vec<_>>();
        let moved = "claude --session-id j1 --fork-session --resume /home/u/.claude/projects/-home-u/5a47f31e-7887-411b-a4ea-680352fd7444.jsonl --reply-on-resume";
        assert_eq!(fork_origin(&args(moved)).as_deref(), Some("5a47f31e-7887-411b-a4ea-680352fd7444"));
        assert_eq!(
            fork_origin(&args("claude --fork-session --resume=5a47f31e-7887")).as_deref(),
            Some("5a47f31e-7887")
        );
        assert_eq!(fork_origin(&args("claude --resume 5a47f31e-7887")), None, "a resume that is no fork");
        assert_eq!(fork_origin(&args("claude --session-id j1 --resume j1")), None, "a respawned job");
        assert_eq!(fork_origin(&args("claude --fork-session --resume")), None);
    }

    #[test]
    fn waits_read_short() {
        assert_eq!(waiting_text(Some("dialog open")), "A dialog is open on the server");
        assert_eq!(waiting_text(Some("")), "Waiting on the server");
        assert_eq!(waiting_text(Some("something new")), "Waiting on the server: something new");
    }
}

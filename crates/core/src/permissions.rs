//! Permission modes, deny_paths enforcement, and permission/question approval cards.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use seimei_proto::{Permission, PermissionRequest};
use serde_json::{Map, Value, json};

use crate::approvals::Approvals;

pub const MODES: [&str; 6] = ["default", "acceptEdits", "plan", "auto", "dontAsk", "bypassPermissions"];
pub const WORKER_PERMISSIONS: [&str; 3] = ["auto", "bypass", "ask"];
pub const DISPATCHER_WAIT: u64 = 1800;
pub const REMIND: u64 = 1800;

pub(crate) const SECRETS: [&str; 9] = [
    "auth.json",
    "unlock",
    "push-vapid.pem",
    "push-vapid.pem.bad",
    "kitty-rc.conf",
    "signing/",
    "firebase/",
    "secrets/",
    "mcp/",
];

const RUNNERS: [&str; 40] = [
    "python", "python3", "node", "bash", "sh", "zsh", "fish", "dash", "perl", "ruby", "php", "deno", "bun", "lua",
    "env", "sudo", "doas", "eval", "exec", "xargs", "curl", "wget", "npx", "bunx", "uvx", "pipx", "uv", "npm", "pnpm",
    "yarn", "make", "just", "cargo", "go", "docker", "podman", "git", "find", "awk", "sed",
];

pub fn from_worker_permission(setting: &str) -> Option<&'static str> {
    match setting {
        "auto" => Some("auto"),
        "bypass" => Some("bypassPermissions"),
        "ask" => Some("default"),
        _ => None,
    }
}

pub fn worker_mode(workers: Option<&toml::Table>, approvals: &toml::Table) -> String {
    if let Some(raw) = workers.and_then(|w| w.get("permissions")).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        return from_worker_permission(raw)
            .unwrap_or_else(|| {
                eprintln!("WARNING seimei.permissions: [workers] permissions = {raw:?} invalid; using auto");
                "auto"
            })
            .into();
    }
    if approvals.contains_key("shikigami") { configured(approvals, "shikigami") } else { "auto".into() }
}

pub fn worker_permission_label(workers: Option<&toml::Table>, approvals: &toml::Table) -> &'static str {
    match worker_mode(workers, approvals).as_str() {
        "bypassPermissions" => "bypass",
        "auto" => "auto",
        _ => "ask",
    }
}

pub fn rank(mode: &str) -> Option<u8> {
    Some(match mode {
        "plan" | "dontAsk" => 0,
        "default" => 1,
        "acceptEdits" => 2,
        "auto" => 3,
        "bypassPermissions" => 4,
        _ => return None,
    })
}

pub fn within(mode: &str, ceiling: &str) -> bool {
    rank(mode).is_some_and(|r| r <= rank(ceiling).unwrap_or(1))
}

pub fn label(mode: &str) -> &'static str {
    match mode {
        "default" => "Ask first",
        "acceptEdits" => "Allow edits",
        "plan" => "Plan first",
        "auto" => "Auto",
        "dontAsk" => "Allowed only",
        "bypassPermissions" => "Bypass",
        _ => "",
    }
}

pub fn configured(cfg: &toml::Table, key: &str) -> String {
    match cfg.get(key) {
        None => "default".into(),
        Some(toml::Value::String(v)) if MODES.contains(&v.as_str()) => v.clone(),
        Some(v) => {
            eprintln!("WARNING seimei.permissions: [approvals] {key} = {v} invalid; using default");
            "default".into()
        }
    }
}

pub fn deny_paths(cfg: &toml::Table) -> Vec<String> {
    let data = crate::util::data_dir();
    let mut out: Vec<String> =
        [data.clone(), data.join("dev")].iter().flat_map(|d| SECRETS.map(|s| format!("{}/{s}", d.display()))).collect();
    if let Some(v) = cfg.get("deny_paths") {
        if let Some(arr) = v.as_array() {
            for p in arr {
                if let Some(p) = p.as_str().map(crate::paths::expand)
                    && p.starts_with('/')
                    && !out.contains(&p)
                {
                    out.push(p);
                }
            }
        } else {
            eprintln!("WARNING seimei.permissions: [approvals] deny_paths is not a list");
        }
    }
    out
}

pub(crate) fn lexical_clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

fn canonicalize_deepest(path: &Path) -> Option<PathBuf> {
    if let Ok(c) = std::fs::canonicalize(path) {
        return Some(c);
    }
    let (mut tail, mut cur) = (Vec::new(), path);
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        cur = cur.parent()?;
        if let Ok(mut base) = std::fs::canonicalize(cur) {
            for part in tail.into_iter().rev() {
                base.push(part);
            }
            return Some(base);
        }
    }
    None
}

fn matches_denied(cand: &Path, denied: &[String]) -> bool {
    let hit = |rule: &str, is_dir: bool| {
        let cr = lexical_clean(Path::new(rule));
        if is_dir || Path::new(rule).is_dir() { cand == cr || cand.starts_with(&cr) } else { cand == cr }
    };
    denied.iter().any(|d| {
        let (is_dir, base) = (d.ends_with('/'), d.strip_suffix('/').unwrap_or(d));
        hit(base, is_dir)
            || canonicalize_deepest(Path::new(base)).is_some_and(|c| hit(&c.to_string_lossy(), is_dir || c.is_dir()))
    })
}

pub fn path_denied(path: &Path, denied: &[String]) -> bool {
    if denied.is_empty() {
        return false;
    }
    let clean = lexical_clean(path);
    matches_denied(&clean, denied) || canonicalize_deepest(&clean).is_some_and(|c| matches_denied(&c, denied))
}

pub struct Rule<'a> {
    pub tool: &'a str,
    pub content: Option<&'a str>,
}

pub fn broad(r: &Rule) -> bool {
    let Some(c) = r.content.filter(|c| !c.is_empty()) else { return true };
    if matches!(c.trim(), "*" | ":*") {
        return true;
    }
    let Some(head) = c.strip_suffix(":*").filter(|_| r.tool == "Bash") else { return false };
    let words: Vec<&str> = head.split_whitespace().collect();
    !words.is_empty()
        && RUNNERS.contains(&words[0])
        && (words.len() == 1 || (words.len() == 2 && ["run", "exec", "x", "-c", "-e"].contains(&words[1])))
}

pub fn options(tool: &str, suggestions: &[Value], ceiling: &str) -> (Vec<Value>, Map<String, Value>) {
    if tool == "ExitPlanMode" {
        let go = if ceiling != "plan" { ceiling } else { "default" };
        let mut updates = Map::new();
        updates.insert("once".into(), json!([{"type": "setMode", "destination": "session", "mode": go}]));
        return (
            vec![
                json!({"id": "once", "label": "Go ahead", "kind": "once"}),
                json!({"id": "deny", "label": "Keep planning", "kind": "deny"}),
            ],
            updates,
        );
    }
    let mut opts = vec![json!({"id": "once", "label": "Allow", "kind": "once"})];
    let mut updates = Map::new();
    for (i, s) in suggestions.iter().enumerate() {
        let id = format!("s{i}");
        let dest = s.get("destination").and_then(Value::as_str).filter(|d| !d.is_empty());
        let w = match dest.unwrap_or("session") {
            "localSettings" => "in this project",
            "projectSettings" => "in this project (shared)",
            "userSettings" => "everywhere",
            "session" => "for this session",
            _ => "",
        };
        let kind = s.get("type").and_then(Value::as_str).unwrap_or("");
        let list: Vec<Rule> = s["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| Rule { tool: r["toolName"].as_str().unwrap_or(""), content: r["ruleContent"].as_str() })
            .collect();
        if kind == "addRules" && s.get("behavior").and_then(Value::as_str) == Some("allow") && !list.is_empty() {
            let shown = list
                .iter()
                .map(|r| match r.content.filter(|c| !c.is_empty()) {
                    Some(c) if r.tool == "Bash" => c.into(),
                    Some(c) => format!("{}({c})", r.tool),
                    None => r.tool.into(),
                })
                .collect::<Vec<String>>()
                .join(", ");
            let label = if dest != Some("session") {
                format!("Always allow {shown} {w}")
            } else {
                format!("Allow {shown} {w}")
            };
            let mut o = json!({"id": id, "label": label, "kind": "rule", "where": w, "rule": shown});
            if list.iter().any(broad) {
                o["broad"] = true.into();
            }
            opts.push(o);
        } else if kind == "addDirectories"
            && let Some(dirs) = s.get("directories").and_then(Value::as_array).filter(|d| !d.is_empty())
        {
            let dirs: Vec<&str> = dirs.iter().filter_map(Value::as_str).collect();
            opts.push(json!({"id": id, "label": format!("Allow {} {w}", dirs.join(", ")), "kind": "dir", "where": w}));
        } else if kind == "setMode"
            && let Some(mode) = s.get("mode").and_then(Value::as_str).filter(|m| MODES.contains(m))
        {
            opts.push(json!({"id": id, "label": format!("{} {w}", label(mode)), "kind": "mode", "where": w}));
        } else {
            continue;
        }
        updates.insert(id, json!([s]));
    }
    opts.push(json!({"id": "deny", "label": "Deny", "kind": "deny"}));
    (opts, updates)
}

fn diff(path: &str, old: &str, new: &str) -> String {
    let text = similar::TextDiff::from_lines(old, new);
    let mut out = vec![];
    for (i, hunk) in text.unified_diff().context_radius(2).iter_hunks().enumerate() {
        if i > 0 {
            out.push("…".into());
        }
        for c in hunk.iter_changes() {
            let sign = match c.tag() {
                similar::ChangeTag::Delete => '-',
                similar::ChangeTag::Insert => '+',
                similar::ChangeTag::Equal => ' ',
            };
            out.push(format!("{sign}{}", c.value().trim_end_matches('\n')));
        }
    }
    format!("{path}\n\n{}", out.join("\n"))
}

pub fn describe(tool: &str, inp: &Value, reason: Option<&str>) -> Value {
    let s = |k: &str| crate::util::as_text(&inp[k]);
    let path = ["file_path", "notebook_path", "path"].iter().map(|k| s(k)).find(|p| !p.is_empty()).unwrap_or_default();
    let card = |a: &str, t: &str, d: String| json!({"action": a, "target": t, "detail": d});
    let pretty = || match inp.as_object() {
        Some(o) if !o.is_empty() => o
            .iter()
            .map(|(k, v)| format!("{k}: {}", v.as_str().map_or_else(|| v.to_string(), String::from)))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => serde_json::to_string_pretty(inp).unwrap_or_default(),
    };
    match tool {
        "Bash" => card("command", "run a command", s("command")),
        "Write" => card("edit", "write a file", format!("{path}\n\n{}", s("content"))),
        "Edit" => card("edit", "edit a file", diff(&path, &s("old_string"), &s("new_string"))),
        "MultiEdit" => {
            let parts: Vec<String> = inp["edits"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| {
                    diff("", e["old_string"].as_str().unwrap_or(""), e["new_string"].as_str().unwrap_or(""))
                        .trim()
                        .into()
                })
                .collect();
            card("edit", "edit a file", format!("{path}\n\n{}", parts.join("\n\n")))
        }
        "Read" | "Glob" | "Grep" => {
            let what = if path.is_empty() { s("pattern") } else { path };
            card(
                "read",
                if reason.is_some_and(|r| r.contains("outside")) { "read outside its folder" } else { "read files" },
                what,
            )
        }
        "WebFetch" => card("web", "fetch a web page", s("url")),
        "WebSearch" => card("web", "search the web", s("query")),
        "ExitPlanMode" => card("plan", "start on its plan", s("plan")),
        _ => match tool.strip_prefix("mcp__") {
            Some(rest) => {
                let (srv, name) = rest.split_once("__").unwrap_or((rest, ""));
                let clean = name.replace('_', " ");
                let tgt = if clean.is_empty() { format!("use {srv}") } else { format!("use {srv}: {clean}") };
                card("tool", &tgt, pretty())
            }
            None => card("tool", &format!("use {tool}"), pretty()),
        },
    }
}

pub struct Decided {
    pub permission: Permission,
    pub mode: Option<String>,
}

fn deny(message: &str) -> Decided {
    Decided { permission: Permission::Deny { message: message.into(), interrupt: false }, mode: None }
}

pub async fn can_use(
    approvals: &Approvals,
    who: &str,
    worker: Option<&str>,
    req: &PermissionRequest,
    ceiling: &str,
    mode: &str,
    waiting: Option<&(dyn Fn(Option<String>) + Send + Sync)>,
) -> Decided {
    let tool = req.tool_name.as_str();
    if tool == "AskUserQuestion" {
        return match worker {
            Some(_) => deny("Ask the user with mcp__shikigami__ask instead, then end your turn."),
            None => ask(approvals, who, &req.input).await,
        };
    }
    if mode == "bypassPermissions" {
        let why = req.decision_reason.as_deref().unwrap_or("a safety check");
        return deny(&format!(
            "The harness blocked this even in bypass mode: {why}. Nobody was asked. Write the command so it can be \
             checked (for example, no rm inside a shell -c script)."
        ));
    }
    let mut card = describe(tool, &req.input, req.decision_reason.as_deref());
    let (opts, updates) = options(tool, &req.suggestions, ceiling);
    let (detail, target) =
        (card["detail"].as_str().unwrap_or("").to_string(), card["target"].as_str().unwrap_or("").to_string());
    (card["tool"], card["options"]) = (json!(tool), json!(opts));
    if let Some(d) = req.description.as_deref().filter(|d| !d.is_empty() && *d != detail) {
        card["sub"] = json!(d);
    }
    if let Some(r) = &req.decision_reason {
        card["reason"] = json!(r);
    }
    if req.agent_id.is_some() {
        card["subagent"] = json!(true);
    }
    if let Some(w) = waiting {
        w(Some(format!("wants to {target}: {}", crate::util::chars(&detail, 200))));
    }
    let (wait, remind) = match worker {
        Some(_) => (None, Some(Duration::from_secs(REMIND))),
        None => (Some(Duration::from_secs(DISPATCHER_WAIT)), None),
    };
    let answer = approvals.card(card, who, worker, wait, remind).await;
    if let Some(w) = waiting {
        w(None);
    }
    let note = answer.note.as_deref().map(|n| format!(" They said: {n}")).unwrap_or_default();
    match answer.outcome {
        "approved" => {
            let chosen = updates.get(answer.option.as_deref().unwrap_or("once")).and_then(Value::as_array).cloned();
            let mode = chosen
                .iter()
                .flatten()
                .find(|u| u["type"] == "setMode")
                .and_then(|u| u["mode"].as_str().map(String::from));
            Decided {
                permission: Permission::Allow {
                    updated_input: None,
                    updated_permissions: chosen.filter(|c| !c.is_empty()),
                },
                mode,
            }
        }
        "expired" => {
            deny("The user did not answer within 30 minutes, so it was denied. Ask them in chat before trying again.")
        }
        _ if answer.option.as_deref() == Some("chat") => deny(
            "The user wrote in the chat instead of answering the card, so it was denied. Their message follows; go by it.",
        ),
        _ if tool == "ExitPlanMode" => deny(&format!("The user wants you to keep planning.{note}")),
        _ => deny(&format!("The user denied this on their phone.{note}")),
    }
}

pub(crate) async fn ask(approvals: &Approvals, who: &str, input: &Value) -> Decided {
    let mut answers = Map::new();
    for q in input["questions"].as_array().into_iter().flatten() {
        let text = q["question"].as_str().unwrap_or("").to_string();
        let mut opts: Vec<Value> = q["options"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, o)| {
                let mut c = json!({"id": format!("c{i}"), "label": o["label"], "kind": "choice"});
                if let Some(d) = o["description"].as_str().filter(|d| !d.is_empty()) {
                    c["sub"] = json!(d);
                }
                c
            })
            .collect();
        opts.push(json!({"id": "deny", "label": "Skip", "kind": "deny"}));
        let mut card = json!({"action": "question", "target": "ask you", "detail": text, "tool": "AskUserQuestion", "options": opts});
        if let Some(h) = q["header"].as_str().filter(|h| !h.is_empty()) {
            card["sub"] = json!(h);
        }
        let answer = approvals.card(card, who, None, Some(Duration::from_secs(DISPATCHER_WAIT)), None).await;
        let picked = (answer.outcome == "approved")
            .then(|| {
                answer
                    .option
                    .as_deref()
                    .and_then(|id| id.strip_prefix('c')?.parse::<usize>().ok())
                    .and_then(|i| q["options"][i]["label"].as_str().map(String::from))
            })
            .flatten()
            .or_else(|| answer.note.clone().filter(|_| answer.outcome == "approved"));
        match picked {
            Some(a) => {
                answers.insert(text, json!(a));
            }
            None if answer.option.as_deref() == Some("chat") => {
                return deny(
                    "The user wrote in the chat instead of answering the question, so it was skipped. Their message follows; go by it.",
                );
            }
            None if answer.outcome == "expired" => {
                return deny("The user did not answer within 30 minutes. Ask again in the chat when it matters.");
            }
            None => return deny("The user skipped the question. Go on without it, or ask in the chat."),
        }
    }
    let mut updated = input.clone();
    updated["answers"] = Value::Object(answers);
    Decided { permission: Permission::Allow { updated_input: Some(updated), updated_permissions: None }, mode: None }
}

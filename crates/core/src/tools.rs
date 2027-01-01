//! In-process MCP tools for the dispatcher, shikigami workers, and user sessions.

use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use serde_json::{Map, Value, json};

use crate::adopt::{Adopter, Wish};
use crate::archive::ENDED;
use crate::artifacts::Artifacts;
use crate::cost::Cost;
use crate::events::EventLog;
use crate::files::Files;
use crate::metrics::WorkerEvents;
use crate::paths::{expand, home};
use crate::permissions;
use crate::push::Push;
use crate::secrets::Secrets;
use crate::sessions;
use crate::tasks::Board;
use crate::uploads::Uploads;
use crate::usage::Usage;
use crate::util::{as_text, chars, flag, now};
use crate::watches::{self, Watches};
use crate::workers::{
    ARRIVAL_COHORT, EFFORTS, MODELS, NewThread, Pool, Quote, Summon, first_line, normalize_arrival, stoppable,
};

pub(crate) const MAX_RUNNING: usize = 5;
pub const PEEK_FULL_MAX: usize = 128 * 1024;
pub const HANDOFF_SUMMARY_MAX: usize = 1500;
pub const HANDOFF_FILES_MAX: usize = 20;
const PEEK_MAX: usize = 4000;
const BRIEF_SOFT_MAX: usize = 4500;
const FRESHNESS_CTX_THRESHOLD: i64 = 200_000;
const EDIT_TOOLS: [&str; 12] = [
    "edit",
    "write",
    "write_file",
    "edit_file",
    "multiedit",
    "notebookedit",
    "replace_file_content",
    "multi_replace_file_content",
    "write_to_file",
    "create_file",
    "apply_patch",
    "patch",
];

pub(crate) static SERVER: LazyLock<Value> = LazyLock::new(|| {
    let mut v: Value = serde_json::from_str(include_str!("../data/tools.json")).expect("valid tools.json");
    let media: Vec<Value> = v["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| matches!(t["name"].as_str(), Some("show_image" | "send_file" | "show_artifact")))
        .cloned()
        .collect();
    for key in ["shikigami", "session"] {
        let tag = v[key]
            .as_object_mut()
            .and_then(|o| o.shift_remove("inherit_media"))
            .and_then(|s| s.as_str().map(String::from));
        let Some(tag) = tag else { continue };
        let extra: Vec<Value> = media
            .iter()
            .map(|t| {
                let mut t = t.clone();
                if let Some(o) = t.as_object_mut() {
                    o.shift_remove("_meta");
                    if let Some(d) = o.get("description").and_then(Value::as_str) {
                        o.insert("description".into(), json!(format!("{d} ({tag})")));
                    }
                }
                t
            })
            .collect();
        if let Some(arr) = v[key]["tools"].as_array_mut() {
            let at = arr.len().min(2);
            arr.splice(at..at, extra);
        }
    }
    v
});

pub fn text(t: &str, error: bool) -> Value {
    json!({"content": [{"type": "text", "text": t}], "isError": error})
}

pub async fn serve<F, Fut>(spec: &Value, message: Value, call: F) -> Option<Value>
where
    F: FnOnce(String, Value) -> Fut,
    Fut: Future<Output = Value>,
{
    let id = message.get("id")?.clone();
    let method = message["method"].as_str().unwrap_or("");
    let res = match method {
        "initialize" => {
            let mut r = spec["initialize"].clone();
            if let Some(ver) = message["params"]["protocolVersion"].as_str() {
                r["protocolVersion"] = json!(ver);
            }
            r
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": spec["tools"]}),
        "tools/call" => {
            let name = as_text(&message["params"]["name"]);
            let args = message["params"].get("arguments").cloned().unwrap_or_else(|| json!({}));
            call(name, args).await
        }
        _ => {
            return Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Method '{method}' not found")}}),
            );
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": res}))
}

pub fn shikigami_spec(has_peers: bool) -> Value {
    let mut s = SERVER["shikigami"].clone();
    if !has_peers && let Some(arr) = s["tools"].as_array_mut() {
        arr.retain(|t| t["name"] != "message_peer");
    }
    s
}

pub fn workspace_spec(pool: &Pool) -> Value {
    let groups = pool.plugins.names();
    let agents = pool.agent_names();
    let reg = pool.registry();
    let mut agent_models = vec![];
    for id in &agents {
        if let Some(a) = pool.agent(id) {
            for m in a.models {
                if !agent_models.contains(&m) {
                    agent_models.push(m);
                }
            }
        }
    }
    let def_acp = pool.default_harness().and_then(|h| pool.agent(h));
    let drop_ec = def_acp.as_ref().is_some_and(|a| !a.models.is_empty());
    let is_agy = def_acp.as_ref().is_some_and(|a| crate::agy::is_binary(Path::new(&a.command)));
    let summon = summon_spec_with(&groups, &agents, &agent_models, &reg.ids(), drop_ec, is_agy);
    let wanted = ["workers", "peek", "message", "stop", "archive"];
    let mut tools = vec![summon];
    if let Some(arr) = SERVER["tools"].as_array() {
        for t in arr {
            if let Some(n) = t["name"].as_str()
                && wanted.contains(&n)
            {
                tools.push(t.clone());
            }
        }
    }
    json!({
        "initialize": SERVER["shikigami"]["initialize"].clone(),
        "tools": tools,
    })
}

fn str_list(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => vec![s.trim().into()],
        Value::Array(a) => {
            a.iter().filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)).collect()
        }
        _ => vec![],
    }
}

fn merge_batch_item(top: &Value, item: &Value) -> Value {
    let mut out = item.as_object().cloned().unwrap_or_default();
    let Some(t) = top.as_object() else { return Value::Object(out) };
    let inherit = [
        "cwd",
        "model",
        "effort",
        "context",
        "subagent_model",
        "project",
        "mode",
        "harness",
        "account",
        "quiet",
        "ephemeral",
        "timeout_mins",
        "workspace",
        "workspace_id",
        "tools",
    ];
    for k in inherit {
        let missing = out.get(k).is_none_or(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()));
        if missing && let Some(v) = t.get(k).filter(|v| !v.is_null()) {
            out.insert(k.into(), v.clone());
        }
    }
    Value::Object(out)
}

fn parse_summon_item(
    pool: &Pool,
    a: &Value,
    forced_workspace: Option<&str>,
    cohort_override: Option<String>,
    arrival_override: Option<String>,
    cohort_timeout_secs: Option<f64>,
    cohort_fail_fast: bool,
) -> Result<(Summon, usize), String> {
    let harness = a["harness"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let eff_h = harness.as_deref().or_else(|| pool.default_harness());
    let agent = eff_h.and_then(|h| pool.agent(h));
    let prob = summon_problem_for(a, agent.as_ref().map(|a| a.models.as_slice()));
    if !prob.is_empty() {
        return Err(prob);
    }
    let timeout_mins = match a.get("timeout_mins").filter(|v| !v.is_null()) {
        Some(v) => match v.as_u64().filter(|&n| n >= 1) {
            Some(n) => Some(n as u32),
            None => return Err("timeout_mins must be >= 1".into()),
        },
        None => None,
    };
    let max_peer_turns = match a.get("max_peer_turns").filter(|v| !v.is_null()) {
        Some(v) => match v.as_u64().filter(|&n| (1..=20).contains(&n)) {
            Some(n) => Some(n as u32),
            None => return Err("max_peer_turns must be between 1 and 20".into()),
        },
        None => None,
    };
    let lock = a["lock"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let after = str_list(&a["after"]);
    let task = as_text(&a["task"]);
    let brief_len = task.chars().count();
    let workspace_id = forced_workspace.map(String::from).or_else(|| {
        a["workspace"]
            .as_str()
            .or_else(|| a["workspace_id"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    });
    let cohort =
        cohort_override.or_else(|| a["cohort"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from));
    let arrival = arrival_override.or_else(|| {
        let wait_all = flag(&a["wait_all"]);
        if a["arrival"].as_str().is_some_and(|s| !s.trim().is_empty()) || wait_all {
            normalize_arrival(a["arrival"].as_str(), wait_all).ok().map(String::from)
        } else {
            None
        }
    });
    if a["arrival"].as_str().is_some_and(|s| !s.trim().is_empty()) {
        normalize_arrival(a["arrival"].as_str(), flag(&a["wait_all"]))?;
    }
    let req = Summon {
        name: as_text(&a["name"]),
        task,
        cwd: as_text(&a["cwd"]),
        model: as_text(&a["model"]),
        effort: a["effort"].as_str().filter(|s| !s.is_empty()).map(String::from),
        context: as_text(&a["context"]),
        subagents: as_text(&a["subagent_model"]),
        tools: a["tools"]
            .as_array()
            .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default(),
        harness,
        account: a["account"].as_str().filter(|s| !s.is_empty()).map(String::from),
        parent_id: a["parent_id"].as_str().filter(|s| !s.is_empty()).map(String::from),
        thread_id: a["thread_id"].as_str().filter(|s| !s.is_empty()).map(String::from),
        project: a["project"].as_str().filter(|s| !s.is_empty()).map(String::from),
        link: a["task_id"].as_str().filter(|s| !s.is_empty()).map(String::from),
        mode: a["mode"].as_str().filter(|s| !s.is_empty()).map(String::from),
        worktree: a["worktree"].as_str().filter(|s| !s.is_empty()).map(String::from),
        base_ref: a["base_ref"].as_str().filter(|s| !s.is_empty()).map(String::from),
        quiet: flag(&a["quiet"]),
        ephemeral: flag(&a["ephemeral"]),
        timeout_mins,
        handoff_from: a["handoff_from"].as_str().filter(|s| !s.is_empty()).map(String::from),
        role: a["role"].as_str().filter(|s| !s.is_empty()).map(String::from),
        can_message: str_list(&a["can_message"]),
        max_peer_turns,
        lock,
        after,
        after_handoff: a.get("after_handoff").and_then(Value::as_bool),
        workspace_id,
        cohort,
        arrival,
        cohort_timeout_secs,
        cohort_fail_fast,
    };
    Ok((req, brief_len))
}

pub(crate) async fn call_summon_with(
    pool: &Pool,
    usage: Option<&Usage>,
    a: &Value,
    forced_workspace: Option<&str>,
) -> Value {
    let cohort_timeout_secs = match a.get("cohort_timeout_mins").filter(|v| !v.is_null()) {
        Some(v) => match v.as_u64().filter(|&n| n >= 1) {
            Some(n) => Some(n as f64 * 60.0),
            None => return text("cohort_timeout_mins must be >= 1", true),
        },
        None => None,
    };
    let fail_fast = flag(&a["fail_fast"]);
    let confirmed = flag(&a["confirmed"]);
    if let Some(batch) = a.get("batch").and_then(Value::as_array) {
        if batch.is_empty() {
            return text("summon: batch must contain at least one shikigami.", true);
        }
        let arrival = match normalize_arrival(a["arrival"].as_str(), flag(&a["wait_all"])) {
            Ok(x) => x,
            Err(e) => return text(&format!("summon: {e}"), true),
        };
        let cohort_name = a["cohort"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let top_ws = forced_workspace.map(String::from).or_else(|| {
            a["workspace"]
                .as_str()
                .or_else(|| a["workspace_id"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
        });
        let mut reqs = Vec::with_capacity(batch.len());
        let mut active_adds = 0usize;
        for (i, raw) in batch.iter().enumerate() {
            let merged = merge_batch_item(a, raw);
            let (req, _) =
                match parse_summon_item(pool, &merged, forced_workspace, None, None, cohort_timeout_secs, fail_fast) {
                    Ok(x) => x,
                    Err(e) => return text(&format!("batch[{i}]: {e}"), true),
                };
            if !pool.will_queue(req.lock.as_deref(), &req.after) {
                active_adds += 1;
            }
            reqs.push(req);
        }
        if active_adds > 0 && pool.running() + active_adds > MAX_RUNNING && !confirmed {
            return text(
                &format!(
                    "Running {} + {active_adds} new shikigami exceeds limit {MAX_RUNNING}. Ask the user before passing confirmed=true.",
                    pool.running()
                ),
                true,
            );
        }
        let (cohort_id, workers) =
            match pool.summon_batch(reqs, cohort_name, arrival, top_ws, cohort_timeout_secs, fail_fast).await {
                Ok(x) => x,
                Err(e) => return text(&e, true),
            };
        let mut lines = vec![];
        let mut head = format!("Summoned batch of {} shikigami", workers.len());
        if let Some(cid) = &cohort_id {
            head.push_str(&format!(" (cohort: {cid}, arrival: {arrival})"));
        }
        head.push(':');
        lines.push(head);
        for w in &workers {
            let r = w.rec();
            let mut item = format!("- {} ({}) [{}] in {} on {}", r.name, r.id, r.state, r.cwd, r.model);
            if let Some((tid, _)) = pool.current(&r.id) {
                item.push_str(&format!(", board {tid}"));
            }
            if let Some(ws_id) = &r.workspace_id {
                item.push_str(&format!(", project {ws_id}"));
            }
            lines.push(item);
        }
        return text(&lines.join("\n"), false);
    }

    let arrival = match normalize_arrival(a["arrival"].as_str(), flag(&a["wait_all"])) {
        Ok(x) => x,
        Err(e) => return text(&format!("summon: {e}"), true),
    };
    let explicit_arrival = a["arrival"].as_str().is_some_and(|s| !s.trim().is_empty()) || flag(&a["wait_all"]);
    let cohort_override = match a["cohort"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => Some(c.to_string()),
        None if explicit_arrival && arrival == ARRIVAL_COHORT => {
            Some(format!("cohort-{}", crate::util::hex(&crate::util::random_bytes(3))))
        }
        None => None,
    };
    let (req, brief_len) = match parse_summon_item(
        pool,
        a,
        forced_workspace,
        cohort_override,
        explicit_arrival.then(|| arrival.to_string()),
        cohort_timeout_secs,
        fail_fast,
    ) {
        Ok(x) => x,
        Err(e) => return text(&e, true),
    };
    if !pool.will_queue(req.lock.as_deref(), &req.after) && pool.running() >= MAX_RUNNING && !confirmed {
        return text(
            &format!(
                "Already {} shikigami running (limit {MAX_RUNNING}). Ask the user before passing confirmed=true.",
                pool.running()
            ),
            true,
        );
    }
    let w = match pool.summon(req).await {
        Ok(w) => w,
        Err(e) => return text(&e, true),
    };
    let r = w.rec();
    let verb = if r.state == "queued" { "Queued" } else { "Summoned" };
    let eff = r.effort.as_deref().unwrap_or("default");
    let cap = if r.context_cap.is_empty() { "default" } else { r.context_cap.as_str() };
    let sub = if r.subagents.is_empty() { String::new() } else { format!(", subagents on {}", r.subagents) };
    let mut out = format!(
        "{verb} {} ({}) in {} on {}, effort {eff}, mode {}, context {cap}{sub}.",
        r.name,
        r.id,
        r.cwd,
        r.model,
        r.mode.as_deref().unwrap_or(&pool.mode)
    );
    if let Some(ws_id) = &r.workspace_id {
        out.push_str(&format!(" Project: {ws_id}."));
    }
    if let Some(c) = &r.cohort {
        let arr = r.arrival.as_deref().unwrap_or("each");
        out.push_str(&format!(" Cohort: {c} ({arr})."));
    }
    if let Some(l) = &r.lock {
        out.push_str(&format!(" Lock: {l}."));
    }
    if !r.after.is_empty() {
        out.push_str(&format!(" After: {}.", r.after.join(", ")));
    }
    if let Some(role) = &r.role {
        out.push_str(&format!(" Role: {role}."));
    }
    if r.quiet {
        out.push_str(" Quiet.");
    }
    if r.ephemeral {
        out.push_str(" Ephemeral.");
    }
    if let Some(m) = r.timeout_mins {
        out.push_str(&format!(" Timeout: {m}m."));
    }
    if !r.can_message.is_empty() {
        out.push_str(&format!(" Peers: {}.", r.can_message.join(", ")));
    }
    if let Some(wt) = &r.worktree {
        out.push_str(&format!(" in its own worktree on branch {} ({}).", wt.branch, wt.path));
    }
    if let Some((tid, title)) = pool.current(&r.id) {
        out.push_str(&format!(" Board: {tid} ({title})."));
    }
    if brief_len > BRIEF_SOFT_MAX {
        out.push_str(&format!("\nHeads up: brief is {brief_len} chars (over {BRIEF_SOFT_MAX}); keep briefs focused."));
    }
    let home_s = home().display().to_string();
    if r.cwd != home_s {
        let others: Vec<String> = pool
            .writers(&r.cwd)
            .into_iter()
            .filter(|o| o.id != r.id)
            .map(|o| format!("{} ({})", o.name(), o.id))
            .collect();
        if !others.is_empty() {
            out.push_str(&format!("\nHeads up: other active shikigami in the same checkout: {}.", others.join(", ")));
        }
    }
    if let Some(u) = usage
        && let Some(q) = u.quota_heads_up(&pool.harness_key(r.harness.as_deref()), &r.model)
    {
        out.push_str(&format!("\n{q}"));
    }
    text(&out, false)
}

fn effort_guide(quick: Option<&str>) -> String {
    let lookups = quick
        .filter(|q| !q.is_empty())
        .map_or_else(|| "low for lookups".into(), |q| format!("low (or the {q} model) for lookups"));
    format!(
        "reasoning effort, picked per task: {lookups}; medium for mockups, CSS and config; high for research, kernels and risky or delicate work; xhigh or max only for escalations or tasks seimei judges very important, never for long iterative work"
    )
}

fn summon_spec_with(
    groups: &[String],
    agents: &[String],
    agent_models: &[String],
    harness_ids: &[String],
    drop_ec: bool,
    is_agy: bool,
) -> Value {
    let mut t = SERVER["tools"]
        .as_array()
        .and_then(|a| a.iter().find(|t| t["name"] == "summon"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let plan = crate::plan::get();
    let mut all_models: Vec<String> = MODELS.iter().map(|s| (*s).into()).collect();
    for m in agent_models {
        if !all_models.contains(m) {
            all_models.push(m.clone());
        }
    }
    if drop_ec && let Some(req) = t["inputSchema"]["required"].as_array_mut() {
        req.retain(|x| !matches!(x.as_str(), Some("effort" | "context")));
    }
    let props = &mut t["inputSchema"]["properties"];
    if drop_ec {
        let guide = if is_agy {
            "model for this task: high for ML/kernel/forensics/adversarial gates, medium for routine fixes/docs/config/scouts, low for quick lookups; never xhigh on visual or iterative work"
        } else {
            "model for this task"
        };
        props["model"]["enum"] = json!(all_models);
        props["model"]["description"] = json!(format!("{guide} ({})", agent_models.join(", ")));
        if let Some(sub) = props["subagent_model"].as_object_mut() {
            sub.shift_remove("default");
            sub.shift_remove("enum");
            sub.insert(
                "description".into(),
                json!("optional subagent model override; omit on ACP agents so subagents inherit the harness model"),
            );
        }
    } else {
        if !agent_models.is_empty() {
            props["model"]["enum"] = json!(all_models);
            props["model"]["description"] = json!(format!("{}; {}", plan.model_guide(), agent_models.join(", ")));
        } else {
            props["model"]["description"] = json!(plan.model_guide());
        }
        props["subagent_model"]["default"] = json!(plan.quick);
    }
    props["effort"]["description"] = json!(effort_guide((!drop_ec).then_some(plan.quick.as_str())));
    props["context"]["enum"] = json!(plan.contexts());
    props["context"]["description"] = json!(plan.context_guide());
    if !groups.is_empty() {
        props["tools"] = json!({"type": "array", "items": {"type": "string", "enum": groups}, "description": "plugin tool groups to grant it, with the same cards and rules as yours (their prompt sections come along); default none. Grant only what the task needs."});
    }
    if !agents.is_empty() {
        let mut ids: Vec<String> = if harness_ids.is_empty() {
            std::iter::once(crate::workers::harness::KIND.to_string()).chain(agents.iter().cloned()).collect()
        } else {
            harness_ids.to_vec()
        };
        ids.dedup();
        props["harness"] = json!({"type": "string", "enum": ids, "description": "Harness to run this shikigami on."});
    }
    t
}

pub(crate) fn safe_worker_log(state: &Path, key: &str) -> Option<PathBuf> {
    let k = key.trim();
    if k.is_empty() || k.len() > 64 || !k.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
        return None;
    }
    let p = state.join("workers").join(format!("{k}.jsonl"));
    p.is_file().then_some(p)
}

pub fn edited_files_from_log(path: &Path, limit: usize) -> (Vec<String>, usize) {
    let Ok(raw) = std::fs::read_to_string(path) else { return (vec![], 0) };
    let (mut kept, mut seen, mut extra) = (vec![], HashSet::new(), 0);
    for line in raw.lines() {
        let Ok(ev) = serde_json::from_str::<Value>(line) else { continue };
        if ev["type"] != "tool" {
            continue;
        }
        let name = ev["name"].as_str().unwrap_or("").to_ascii_lowercase();
        let sum = ev["summary"].as_str().unwrap_or("").trim();
        if EDIT_TOOLS.contains(&name.as_str()) && !sum.is_empty() && seen.insert(sum.to_string()) {
            if kept.len() < limit {
                kept.push(sum.to_string());
            } else {
                extra += 1;
            }
        }
    }
    (kept, extra)
}

pub fn format_handoff(name: &str, id: &str, summary: Option<&str>, files: &[String], extra_files: usize) -> String {
    let body = match summary.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if s.chars().count() > HANDOFF_SUMMARY_MAX => format!("{}...", chars(s, HANDOFF_SUMMARY_MAX)),
        Some(s) => s.to_string(),
        None => "(no summary recorded)".into(),
    };
    let mut out = format!("## Handoff from {name} ({id})\nFinal summary:\n{body}");
    if !files.is_empty() {
        out.push_str("\n\nFiles edited/written:\n");
        for f in files {
            out.push_str(&format!("- {f}\n"));
        }
        if extra_files > 0 {
            out.push_str(&format!("- (+{extra_files} more)\n"));
        }
        out.pop();
    }
    out
}

fn is_404_error(s: &str) -> bool {
    s.chars().count() <= 400 && {
        let u = s.to_ascii_uppercase();
        u.contains("NOT_FOUND") && u.contains("404")
    }
}

pub fn peek_log_last_assistant(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let end = f.metadata().ok()?.len();
    let (mut best, mut fallback) = (None, None);
    let _ = crate::events::visit_lines_rev(&mut f, 0, end, |line| {
        let Ok(ev) = serde_json::from_slice::<Value>(line) else { return true };
        if ev["type"] == "assistant"
            && let Some(t) = ev["text"].as_str().map(str::trim).filter(|s| !s.is_empty())
        {
            if is_404_error(t) {
                if fallback.is_none() {
                    fallback = Some(t.to_string());
                }
            } else {
                best = Some(t.to_string());
                return false;
            }
        }
        true
    });
    best.or(fallback)
}

fn format_peek_event(ev: &Value) -> Option<String> {
    match ev["type"].as_str() {
        Some("user") => Some(format!("[user] {}", chars(&as_text(&ev["text"]), 1500))),
        Some("assistant") => Some(format!("[assistant] {}", chars(&as_text(&ev["text"]), 1500))),
        Some("tool") => Some(format!("[tool] {}: {}", as_text(&ev["name"]), as_text(&ev["summary"]))),
        Some("tool_result") if ev["error"] == true => {
            Some(format!("[tool error] {}", chars(&as_text(&ev["text"]), 300)))
        }
        _ => None,
    }
}

pub fn peek_log_recent(path: &Path, count: usize) -> Vec<String> {
    let Ok(mut f) = std::fs::File::open(path) else { return vec![] };
    let Ok(meta) = f.metadata() else { return vec![] };
    let mut lines = vec![];
    let _ = crate::events::visit_lines_rev(&mut f, 0, meta.len(), |raw| {
        if let Ok(ev) = serde_json::from_slice::<Value>(raw)
            && let Some(line) = format_peek_event(&ev)
        {
            lines.push(line);
        }
        lines.len() < count
    });
    lines.reverse();
    lines
}

pub fn summon_problem(a: &Value) -> String {
    summon_problem_for(a, None)
}

fn summon_problem_for(a: &Value, agent_models: Option<&[String]>) -> String {
    let plan = crate::plan::get();
    let given = |k: &str| match &a[k] {
        Value::Null | Value::Bool(false) => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.trim().is_empty(),
        _ => true,
    };
    let picks: &[&str] =
        if agent_models.is_some() { &["cwd", "model"] } else { &["cwd", "model", "effort", "context"] };
    let missing: Vec<&str> = picks.iter().copied().filter(|k| !given(k)).collect();
    if !missing.is_empty() {
        let models = agent_models.map_or_else(|| plan.model_guide(), |ms| ms.join(", "));
        return format!(
            "summon needs {}: pick {} for this task, there are no defaults. cwd: the project folder (~ only for home tasks). model: {models}. effort: {}. context: {}.",
            missing.join(", "),
            if missing.len() == 1 { "it" } else { "each" },
            effort_guide(agent_models.is_none().then_some(plan.quick.as_str())),
            plan.context_guide()
        );
    }
    let (contexts, show) = (plan.contexts(), |v: &Value| match v {
        Value::String(s) => format!("'{s}'"),
        v => v.to_string(),
    });
    if let Some(ms) = agent_models {
        if !ms.is_empty() && !a["model"].as_str().is_some_and(|v| ms.iter().any(|m| m == v)) {
            return format!("summon: model must be one of {}, not {}.", ms.join(", "), show(&a["model"]));
        }
        if given("effort") && !a["effort"].as_str().is_some_and(|v| EFFORTS.contains(&v)) {
            return format!("summon: effort must be one of {}.", EFFORTS.join(", "));
        }
        if given("context") && !a["context"].as_str().is_some_and(|v| contexts.contains(&v)) {
            return format!("summon: context must be one of {}.", contexts.join(", "));
        }
        return String::new();
    }
    for (k, choices) in [("model", &MODELS[..]), ("effort", &EFFORTS[..]), ("context", &contexts[..])] {
        if !a[k].as_str().is_some_and(|v| choices.contains(&v)) {
            return format!("summon: {k} must be one of {}, not {}.", choices.join(", "), show(&a[k]));
        }
    }
    String::new()
}

pub fn check_allowed_path(raw: &str, denied: &[String], require_abs: bool) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("path is required".into());
    }
    let expanded = PathBuf::from(expand(raw));
    if require_abs && !expanded.is_absolute() {
        return Err("path must be absolute".into());
    }
    if permissions::path_denied(&expanded, denied) {
        return Err("that path is denied".into());
    }
    if let Ok(canon) = std::fs::canonicalize(&expanded)
        && permissions::path_denied(&canon, denied)
    {
        return Err("that path is denied".into());
    }
    Ok(expanded)
}

pub fn share(
    events: &EventLog,
    files: &Files,
    uploads: &Uploads,
    denied: &[String],
    tool: &str,
    a: &Value,
    from: &Map<String, Value>,
) -> Value {
    let path = match check_allowed_path(&as_text(&a["path"]), denied, false) {
        Ok(p) => p,
        Err(e) => return text(&e, true),
    };
    let caption = chars(&as_text(&a["caption"]), 300);
    if tool == "show_image" {
        let Ok(meta) = std::fs::metadata(&path) else { return text("file not found", true) };
        if meta.len() > crate::files::MAX_BYTES as u64 {
            return text("image exceeds 20 MB limit", true);
        }
        let Ok(data) = std::fs::read(&path) else { return text("could not read image", true) };
        let (name, _) = match files.save(&data) {
            Ok(n) => n,
            Err(e) => return text(&format!("could not save image: {e}"), true),
        };
        let mut ev = json!({"type": "image", "file": name, "caption": caption});
        if let Some(o) = ev.as_object_mut() {
            o.extend(from.clone());
        }
        let _ = events.add(ev);
        return text("Shown to the user.", false);
    }
    let saved = match uploads.add(&path, None) {
        Ok(f) => f,
        Err(e) => return text(&e, true),
    };
    let mut ev = json!({"type": "file", "file": saved["id"], "name": saved["name"], "size": saved["size"], "kind": saved["kind"], "caption": caption});
    if let Some(o) = ev.as_object_mut() {
        o.extend(from.clone());
    }
    let _ = events.add(ev);
    text(&format!("Sent {} to the user.", as_text(&saved["name"])), false)
}

pub fn share_artifact(
    events: &EventLog,
    artifacts: &Artifacts,
    denied: &[String],
    a: &Value,
    from: &Map<String, Value>,
) -> Value {
    let title = chars(as_text(&a["title"]).trim(), 200);
    if title.is_empty() {
        return text("title is required", true);
    }
    let kind = as_text(&a["kind"]);
    if !matches!(kind.as_str(), "html" | "svg") {
        return text("kind must be html or svg", true);
    }
    let (content, path) = (a["content"].as_str(), a["path"].as_str().map(str::trim).filter(|s| !s.is_empty()));
    let body = match (content, path) {
        (Some(c), None) => c.to_string(),
        (None, Some(p)) => {
            let checked = match check_allowed_path(p, denied, true) {
                Ok(p) => p,
                Err(e) => return text(&e, true),
            };
            match std::fs::read_to_string(&checked) {
                Ok(s) => s,
                Err(e) => return text(&format!("could not read {}: {e}", checked.display()), true),
            }
        }
        _ => return text("pass either content or path, not both", true),
    };
    let (aid, kind, size) = match artifacts.save(&kind, body.as_bytes()) {
        Ok(s) => s,
        Err(e) => return text(&e, true),
    };
    let mut ev = json!({"type": "artifact", "artifact": aid, "title": title, "kind": kind, "size": size, "url": format!("/api/artifacts/{aid}")});
    if let Some(o) = ev.as_object_mut() {
        o.extend(from.clone());
    }
    let _ = events.add(ev);
    text(&format!("Shown artifact \"{title}\" to the user."), false)
}

pub fn capped(head: &str, lines: &[String], full: &str) -> String {
    let (mut kept, mut used, mut cut) = (vec![], head.chars().count() + 1, false);
    for l in lines.iter().rev() {
        let len = l.chars().count() + 1;
        if used + len <= PEEK_MAX {
            kept.push(l.clone());
            used += len;
        } else {
            if kept.is_empty() && PEEK_MAX > used + 200 {
                let room = PEEK_MAX - used - 4;
                let tail: String = l.chars().skip(l.chars().count().saturating_sub(room)).collect();
                kept.push(format!("... {tail}"));
            }
            cut = true;
            break;
        }
    }
    kept.reverse();
    let mut out = String::from(head);
    if cut {
        out.push_str(&format!("\n[... older lines left out; all of it is in {full}]"));
    }
    for l in kept {
        out.push('\n');
        out.push_str(&l);
    }
    out
}

pub fn whole(head: &str, last: Option<&str>, full: &str) -> String {
    whole_window(head, last, full, None, None)
}

pub fn whole_window(
    head: &str,
    last: Option<&str>,
    full: &str,
    offset: Option<usize>,
    tail_chars: Option<usize>,
) -> String {
    let Some(last) = last else { return format!("{head}\nIt has sent no message yet.") };
    let total = last.chars().count();
    if let Some(tail) = tail_chars.filter(|&n| n > 0) {
        let take = tail.min(PEEK_FULL_MAX);
        let start = total.saturating_sub(take);
        let slice: String = last.chars().skip(start).collect();
        return if start == 0 {
            format!("{head}\nIts last message, in full:\n{slice}")
        } else {
            format!(
                "{head}\nIts last message (tail {take} of {total} chars):\n[... {start} earlier characters omitted; pass offset=0 or read {full}]\n{slice}"
            )
        };
    }
    let start = offset.unwrap_or(0);
    if start > 0 && start >= total {
        return format!(
            "{head}\nIts last message has {total} characters (offset {start} is past the end; all of it is in {full})."
        );
    }
    let end = start.saturating_add(PEEK_FULL_MAX).min(total);
    let slice: String = last.chars().skip(start).take(end - start).collect();
    let mut out = if start == 0 {
        format!("{head}\nIts last message, in full:\n{slice}")
    } else {
        format!("{head}\nIts last message (chars {start}..{end} of {total}):\n{slice}")
    };
    if end < total {
        let more = total - end;
        let tail_hint = if start == 0 {
            format!("all of it is in {full}")
        } else {
            format!("pass offset={end} for more, or read {full}")
        };
        out.push_str(&format!("\n[... {more} more characters left out; {tail_hint}]"));
    }
    out
}

fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => format!("{}{}", f.to_uppercase(), c.as_str()),
        None => String::new(),
    }
}

pub struct Tools {
    pub events: Arc<EventLog>,
    pub files: Arc<Files>,
    pub uploads: Arc<Uploads>,
    pub artifacts: Arc<Artifacts>,
    pub board: Arc<Mutex<Board>>,
    pub usage: Arc<Usage>,
    pub cost: Arc<Cost>,
    pub push: Arc<Push>,
    pub pool: Arc<Pool>,
    pub worker_events: Arc<WorkerEvents>,
    pub adopter: Arc<Adopter>,
    pub watches: Arc<Watches>,
    pub ask: bool,
    pub offer: AtomicBool,
    pub line: Arc<crate::voice::Line>,
    pub secrets: Arc<Secrets>,
}

impl Tools {
    fn spec(&self) -> Value {
        let mut s = SERVER.clone();
        let groups = self.pool.plugins.names();
        let agents = self.pool.agent_names();
        let reg = self.pool.registry();
        let mut agent_models = vec![];
        for id in &agents {
            if let Some(a) = self.pool.agent(id) {
                for m in a.models {
                    if !agent_models.contains(&m) {
                        agent_models.push(m);
                    }
                }
            }
        }
        let def_acp = self.pool.default_harness().and_then(|h| self.pool.agent(h));
        let drop_ec = def_acp.as_ref().is_some_and(|a| !a.models.is_empty());
        let is_agy = def_acp.as_ref().is_some_and(|a| crate::agy::is_binary(Path::new(&a.command)));
        let any_acct = agents.iter().any(|id| self.pool.agent(id).is_some_and(|a| a.account_command.is_some()));
        let mut summon = summon_spec_with(&groups, &agents, &agent_models, &reg.ids(), drop_ec, is_agy);
        if any_acct {
            summon["inputSchema"]["properties"]["account"] =
                json!({"type": "string", "description": "Account name for the harness pool helper."});
        }
        if let Some(arr) = s["tools"].as_array_mut() {
            if !self.ask {
                arr.retain(|t| t["name"] != "ask");
            }
            for t in arr.iter_mut() {
                match t["name"].as_str() {
                    Some("summon") => *t = summon.clone(),
                    Some("tune") if !agent_models.is_empty() => {
                        let mut ms: Vec<String> = MODELS.iter().map(|m| (*m).into()).collect();
                        for m in &agent_models {
                            if !ms.contains(m) {
                                ms.push(m.clone());
                            }
                        }
                        t["inputSchema"]["properties"]["model"]["enum"] = json!(ms);
                    }
                    Some("adopt") => {
                        t["inputSchema"]["properties"]["context"]["enum"] = json!(crate::plan::get().contexts());
                    }
                    Some("watch") => {
                        let all: Vec<&str> = self.watches.triggers().into_iter().map(|(t, _)| t).collect();
                        if all.len() > watches::TRIGGERS.len() {
                            t["inputSchema"]["properties"]["trigger"]["enum"] = json!(all);
                            if all.contains(&"queue_wait")
                                && let Some(d) = t["inputSchema"]["properties"]["target"]["description"].as_str()
                            {
                                t["inputSchema"]["properties"]["target"]["description"] =
                                    json!(format!("{d}; minutes for queue_wait"));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        s
    }

    pub async fn handle(self: Arc<Self>, message: Value) -> Option<Value> {
        let spec = self.spec();
        serve(&spec, message, |name, args| async move { self.call(&name, &args).await }).await
    }

    pub fn lookup(&self, name: &str, _a: &Value) -> Value {
        match name {
            "board" => text(&self.board.lock().unwrap().text(false), false),
            "shikigami" => self.tool_workers(&json!({})),
            "sessions" => self.tool_sessions(),
            _ => text(&format!("{name} is not a lookup"), true),
        }
    }

    pub fn offer_on(&self, quote: Option<&str>) -> Result<(), String> {
        let target = if let Some(q) = quote.map(str::trim).filter(|s| !s.is_empty()) {
            let needle = q.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
            self.events
                .before(None, 3000)
                .into_iter()
                .rev()
                .find(|e| {
                    e["type"] == "assistant"
                        && e["lane"] != "t"
                        && e["text"]
                            .as_str()
                            .unwrap_or("")
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .to_lowercase()
                            .contains(&needle)
                })
                .ok_or_else(|| "no matching reply found".to_string())?
        } else {
            self.events
                .before(None, 200)
                .into_iter()
                .rev()
                .find(|e| e["type"] == "assistant" && e["lane"] != "t")
                .ok_or_else(|| "no assistant reply to attach offer to".to_string())?
        };
        let _ = self.events.add(json!({"type": "offer", "re": target["id"], "lane": "c"}));
        Ok(())
    }

    async fn call(self: Arc<Self>, name: &str, a: &Value) -> Value {
        match name {
            "summon" => self.tool_summon(a).await,
            "message" => self.tool_message(a).await,
            "stop" => self.tool_stop(a).await,
            "archive" => self.tool_archive(a).await,
            "tune" => self.tool_tune(a).await,
            "session_message" => self.tool_session_message(a).await,
            "usage" => {
                let _ = self.usage.refresh_agy(60.0).await;
                let _ = self.usage.refresh_vibe(60.0).await;
                let me = self.clone();
                tokio::task::spawn_blocking(move || {
                    text(&me.usage.report(Some(&me.cost), &me.pool.own_sessions()), false)
                })
                .await
                .unwrap_or_else(|e| text(&e.to_string(), true))
            }
            "adopt" => self.tool_adopt(a).await,
            "release" => self.tool_release(a).await,
            "secret" => self.secrets.tool(a).await,
            "threads" => self.tool_threads(a).await,
            "ask" => self.tool_ask(a).await,
            "recall" => self.tool_recall(a).await,
            "restart" => self.tool_restart(a),
            "worktrees" => self.tool_worktrees(a).await,
            _ => {
                let (me, name, a) = (self.clone(), name.to_string(), a.clone());
                tokio::task::spawn_blocking(move || me.call_sync(&name, &a))
                    .await
                    .unwrap_or_else(|e| text(&e.to_string(), true))
            }
        }
    }

    fn call_sync(&self, name: &str, a: &Value) -> Value {
        match name {
            "workers" => self.tool_workers(a),
            "peek" => self.tool_peek(a),
            "show_image" | "send_file" => {
                share(&self.events, &self.files, &self.uploads, &self.pool.denied(), name, a, &Map::new())
            }
            "show_artifact" => share_artifact(&self.events, &self.artifacts, &self.pool.denied(), a, &Map::new()),
            "sessions" => self.tool_sessions(),
            "session_peek" => self.tool_session_peek(a),
            "session_spawn" => self.tool_session_spawn(a),
            "session_close" => self.tool_session_close(a),
            "alias" => self.tool_alias(a),
            "end_call" | "mute_call" | "unmute_call" => self.tool_call_ctl(name, a),
            "notify" => self.tool_notify(a),
            "presence" => self.tool_presence(),
            "watch" => self.tool_watch(a),
            "tasks" => {
                let (msg, err) = self.board.lock().unwrap().tool(a);
                text(&msg, err)
            }
            _ => text(&format!("Unknown tool: {name}"), true),
        }
    }

    fn str_list(v: &Value) -> Vec<String> {
        match v {
            Value::String(s) if !s.trim().is_empty() => vec![s.trim().into()],
            Value::Array(a) => {
                a.iter().filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)).collect()
            }
            _ => vec![],
        }
    }

    async fn tool_summon(&self, a: &Value) -> Value {
        call_summon_with(&self.pool, Some(&self.usage), a, None).await
    }

    fn tool_workers(&self, a: &Value) -> Value {
        if flag(&a["metrics"]) {
            let only = a["worker"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let rows = self.pool.metrics(&self.cost, &self.worker_events, only);
            return text(&crate::metrics::text(&rows), false);
        }
        let ws_filter = a["workspace"]
            .as_str()
            .or_else(|| a["workspace_id"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|k| self.pool.thread(k).map_or_else(|| k.to_string(), |t| t.id.clone()));
        let cohort_filter = a["cohort"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let matches_filters = |r: &Value| {
            let ws_ok = ws_filter.as_deref().is_none_or(|ws| r["workspace_id"].as_str() == Some(ws));
            let c_ok = cohort_filter.is_none_or(|c| r["cohort"].as_str().is_some_and(|rc| rc.eq_ignore_ascii_case(c)));
            ws_ok && c_ok
        };
        if flag(&a["archived"]) {
            let rows: Vec<Value> =
                self.pool.archived_list(50).iter().map(|r| self.pool.info(r)).filter(matches_filters).collect();
            if rows.is_empty() {
                return text("No archived shikigami.", false);
            }
            return text(&rows.iter().map(Self::fmt_worker_row).collect::<Vec<_>>().join("\n"), false);
        }
        let rows: Vec<Value> = self.pool.listing()["list"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["archived"] != true && matches_filters(r))
            .cloned()
            .collect();
        if rows.is_empty() {
            return text("No shikigami in the last day.", false);
        }
        text(&rows.iter().map(Self::fmt_worker_row).collect::<Vec<_>>().join("\n"), false)
    }

    fn fmt_worker_row(r: &Value) -> String {
        let mut s = format!(
            "{} ({}): {}, {}, in {}",
            as_text(&r["name"]),
            as_text(&r["id"]),
            as_text(&r["state"]),
            sessions::ago(r["updated"].as_f64().unwrap_or(0.0)),
            as_text(&r["cwd"])
        );
        if let Some(br) = r["worktree"]["branch"].as_str().filter(|b| !b.is_empty()) {
            let repo = r["worktree"]["repo"].as_str().unwrap_or("");
            if repo.is_empty() {
                s.push_str(&format!(" (worktree on {br})"));
            } else {
                s.push_str(&format!(" (worktree on {br} of {repo})"));
            }
        }
        if let Some(ws) = r["workspace_name"].as_str().or_else(|| r["workspace_id"].as_str()).filter(|x| !x.is_empty())
        {
            s.push_str(&format!(", project {ws}"));
        }
        if let Some(c) = r["cohort"].as_str().filter(|x| !x.is_empty()) {
            s.push_str(&format!(", cohort {c}"));
        }
        if let Some(l) = r["lock"].as_str().filter(|l| !l.is_empty()) {
            s.push_str(&format!(", lock {l}"));
        }
        if let Some(arr) = r["after"].as_array().filter(|a| !a.is_empty()) {
            let ids: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
            s.push_str(&format!(", after [{}]", ids.join(", ")));
        }
        if r["quiet"] == true {
            s.push_str(", quiet");
        }
        if r["ephemeral"] == true {
            s.push_str(", ephemeral");
        }
        if let Some(b) = r["blocked"].as_str().filter(|b| !b.is_empty()) {
            s.push_str(&format!(": blocked ({b})"));
        } else if let Some(sum) = r["summary"].as_str().filter(|x| !x.is_empty()) {
            s.push_str(&format!(": {}", first_line(sum, 160)));
        }
        s
    }

    fn tool_peek(&self, a: &Value) -> Value {
        let do_flush = flag(&a["flush"]);
        if let Some(cid) = a["cohort"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let Some(c) = self.pool.cohort(cid) else {
                return text(&format!("No cohort named \"{cid}\"."), true);
            };
            if do_flush
                && !c.settled
                && let Some(sum) = self.pool.flush_cohort(&c.id, "peek")
            {
                return text(&sum, false);
            }
            let mut lines = vec![format!(
                "Cohort \"{}\" (arrival: {}, settled: {}, {} member(s)):",
                c.id,
                c.arrival,
                c.settled,
                c.members.len()
            )];
            for wid in &c.members {
                if let Some(w) = self.pool.get(wid) {
                    let r = w.rec();
                    lines.push(format!("- {} ({}) [{}]: {}", r.name, r.id, r.state, first_line(&r.summary, 160)));
                } else {
                    lines.push(format!("- {wid} [missing]"));
                }
            }
            return text(&lines.join("\n"), false);
        }
        let key = as_text(&a["worker"]);
        let (full, count, offset, tail_chars) = (
            flag(&a["full"]),
            a["count"].as_u64().unwrap_or(30).clamp(1, 200) as usize,
            a["offset"].as_u64().map(|n| n as usize),
            a["tail_chars"].as_u64().filter(|&n| n >= 1).map(|n| n as usize),
        );
        if let Some(w) = self.pool.find(&key) {
            if do_flush && let Some(cid) = self.pool.cohort_holds_worker(&w.id) {
                self.pool.flush_cohort(&cid, "peek");
            }
            let r = w.rec();
            let path = self.pool.state().join("workers").join(format!("{}.jsonl", w.id));
            let head = format!("{} ({}) [{}] in {}", r.name, r.id, r.state, r.cwd);
            if full {
                let last = w
                    .log
                    .before(None, 200)
                    .into_iter()
                    .rev()
                    .find_map(|e| {
                        (e["type"] == "assistant")
                            .then(|| {
                                e["text"]
                                    .as_str()
                                    .filter(|s| !s.trim().is_empty() && !is_404_error(s.trim()))
                                    .map(String::from)
                            })
                            .flatten()
                    })
                    .or_else(|| peek_log_last_assistant(&path))
                    .or_else(|| (!r.result.is_empty()).then(|| r.result.clone()));
                return text(
                    &whole_window(&head, last.as_deref(), &path.display().to_string(), offset, tail_chars),
                    false,
                );
            }
            let mut lines: Vec<String> =
                w.log.before(None, count * 4).iter().filter_map(|e| format_peek_event(e)).collect();
            if lines.is_empty() {
                lines = peek_log_recent(&path, count);
            } else if lines.len() > count {
                lines.drain(..lines.len() - count);
            }
            return text(&capped(&head, &lines, &path.display().to_string()), false);
        }
        let Some(path) = safe_worker_log(self.pool.state(), &key) else {
            return text(&format!("No shikigami named \"{key}\"."), true);
        };
        let head = format!("Archived log {key}");
        if full {
            let last = peek_log_last_assistant(&path);
            text(&whole_window(&head, last.as_deref(), &path.display().to_string(), offset, tail_chars), false)
        } else {
            text(&capped(&head, &peek_log_recent(&path, count), &path.display().to_string()), false)
        }
    }

    async fn tool_message(&self, a: &Value) -> Value {
        let msg = as_text(&a["text"]);
        if msg.trim().is_empty() {
            return text("text is required", true);
        }
        let (single, batch) =
            (a["worker"].as_str().map(str::trim).filter(|s| !s.is_empty()), Self::str_list(&a["workers"]));
        let (task_id, rotate, confirmed) =
            (a["task_id"].as_str().map(str::trim).filter(|s| !s.is_empty()), flag(&a["rotate"]), flag(&a["confirmed"]));
        if !batch.is_empty() {
            if task_id.is_some() || rotate {
                return text("task_id and rotate are only supported for a single worker", true);
            }
            let (mut out, mut seen, mut ok_n, mut had_err) = (vec![], HashSet::new(), 0, false);
            for k in batch {
                let Some(w) = self.pool.find(&k) else {
                    out.push(format!("{k}: no such shikigami"));
                    had_err = true;
                    continue;
                };
                if !seen.insert(w.id.clone()) {
                    continue;
                }
                match self.send_one(&w, &msg, false).await {
                    Ok(fresh) => {
                        ok_n += 1;
                        let note = fresh.map(|f| format!(" ({f})")).unwrap_or_default();
                        out.push(format!("{}: sent{note}", w.name()));
                    }
                    Err(e) => {
                        had_err = true;
                        out.push(format!("{}: {e}", w.name()));
                    }
                }
            }
            return text(&out.join("\n"), ok_n == 0 && had_err);
        }
        let Some(k) = single else { return text("worker or workers is required", true) };
        let Some(w) = self.pool.find(k) else { return text(&format!("No shikigami named \"{k}\"."), true) };
        if rotate {
            return match self.pool.rotate(&w, msg, task_id, MAX_RUNNING, confirmed).await {
                Ok(fresh) => text(
                    &format!(
                        "Rotated {} ({}) -> fresh {} ({}) in {} with handoff.",
                        w.name(),
                        w.id,
                        fresh.name(),
                        fresh.id,
                        fresh.rec().cwd
                    ),
                    false,
                ),
                Err(e) => text(&e, true),
            };
        }
        let mut board_note = String::new();
        if let Some(tid) = task_id {
            match self.board.lock().unwrap().give(&w.id, "seimei", tid) {
                Ok(t) => board_note = format!(" {} {} runs on it.", t.id, t.title),
                Err(e) => return text(&e.to_string(), true),
            }
        }
        match self.send_one(&w, &msg, task_id.is_some()).await {
            Ok(fresh) => {
                let f = fresh.map(|n| format!("\n\n{n}")).unwrap_or_default();
                text(&format!("Sent to {}.{board_note}{f}", w.name()), false)
            }
            Err(e) => text(&e, true),
        }
    }

    async fn send_one(
        &self,
        w: &Arc<crate::workers::Worker>,
        msg: &str,
        switching: bool,
    ) -> Result<Option<String>, String> {
        let was_asking = w.state() == "asking";
        let (ctx, compactions) = w.freshness_stats();
        w.send(msg, None, vec![]).await?;
        if was_asking {
            let _ = self
                .events
                .add(json!({"type": "worker", "event": "settled", "worker": w.id, "name": w.name(), "by": "seimei"}));
        }
        let fresh = if (switching && (ctx > FRESHNESS_CTX_THRESHOLD || compactions >= 1)) || compactions >= 3 {
            Some(format!(
                "Heads up: {} has {compactions} compactions and {}k context used; consider rotate=true for a fresh session.",
                w.name(),
                ctx / 1000
            ))
        } else {
            None
        };
        Ok(fresh)
    }

    async fn tool_stop(&self, a: &Value) -> Value {
        if let Some(cid) = a["cohort"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let Some(c) = self.pool.cohort(cid) else {
                return text(&format!("No cohort named \"{cid}\"."), true);
            };
            let mut stopped = vec![];
            for wid in &c.members {
                if let Some(w) = self.pool.get(wid) {
                    let st = w.state();
                    if stoppable(&st) {
                        w.stop().await;
                        stopped.push(format!("{}: stopping", w.name()));
                    } else {
                        stopped.push(format!("{}: not running ({st})", w.name()));
                    }
                }
            }
            self.pool.flush_cohort(&c.id, "stop");
            return text(&format!("Cohort \"{}\":\n{}", c.id, stopped.join("\n")), false);
        }
        let keys = if let Some(s) = a["worker"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            vec![s.to_string()]
        } else {
            Self::str_list(&a["workers"])
        };
        if keys.is_empty() {
            return text("worker, workers, or cohort is required", true);
        }
        if keys.len() == 1 && a["workers"].is_null() {
            let Some(w) = self.pool.find(&keys[0]) else {
                return text(&format!("No shikigami named \"{}\".", keys[0]), true);
            };
            let st = w.state();
            if !stoppable(&st) {
                return text(&format!("{} is not running ({st}).", w.name()), false);
            }
            w.stop().await;
            if let Some(cid) = self.pool.cohort_holds_worker(&w.id) {
                self.pool.flush_cohort(&cid, "stop");
            }
            return text(&format!("Stopping {}.", w.name()), false);
        }
        let (mut out, mut seen, mut cohorts_to_flush) = (vec![], HashSet::new(), HashSet::new());
        for k in keys {
            let Some(w) = self.pool.find(&k) else {
                out.push(format!("{k}: no such shikigami"));
                continue;
            };
            if !seen.insert(w.id.clone()) {
                continue;
            }
            let st = w.state();
            if stoppable(&st) {
                w.stop().await;
                if let Some(cid) = self.pool.cohort_holds_worker(&w.id) {
                    cohorts_to_flush.insert(cid);
                }
                out.push(format!("{}: stopping", w.name()));
            } else {
                out.push(format!("{}: not running ({st})", w.name()));
            }
        }
        for cid in cohorts_to_flush {
            self.pool.flush_cohort(&cid, "stop");
        }
        text(&out.join("\n"), false)
    }

    async fn tool_archive(&self, a: &Value) -> Value {
        let ws_key = a["workspace"].as_str().or_else(|| a["thread"].as_str()).map(str::trim).filter(|s| !s.is_empty());
        if let Some(wk) = ws_key {
            let Some(w) = self.pool.thread(wk) else {
                return text(&format!("No project named \"{wk}\"."), true);
            };
            let post_summary = a.get("summary").and_then(Value::as_bool).unwrap_or(true);
            let custom = a["summary_text"].as_str();
            return match self.pool.archive_workspace(&w, true, post_summary, custom) {
                Ok(Some(_)) => text(
                    &format!("Archived project \"{}\" ({}) and posted summary to main chat.", w.name(), w.id),
                    false,
                ),
                Ok(None) => text(&format!("Archived project \"{}\" ({}).", w.name(), w.id), false),
                Err(e) => text(&e.to_string(), true),
            };
        }
        let key = as_text(&a["worker"]);
        if key.trim().is_empty() {
            return text("worker or project is required", true);
        }
        let Some(w) = self.pool.find(&key) else {
            if let Some(ws) = self.pool.thread(&key) {
                let post_summary = a.get("summary").and_then(Value::as_bool).unwrap_or(true);
                let custom = a["summary_text"].as_str();
                return match self.pool.archive_workspace(&ws, true, post_summary, custom) {
                    Ok(Some(_)) => text(
                        &format!("Archived project \"{}\" ({}) and posted summary to main chat.", ws.name(), ws.id),
                        false,
                    ),
                    Ok(None) => text(&format!("Archived project \"{}\" ({}).", ws.name(), ws.id), false),
                    Err(e) => text(&e.to_string(), true),
                };
            }
            return text(&format!("No shikigami or project named \"{key}\"."), true);
        };
        let st = w.state();
        if !ENDED.contains(&st.as_str()) {
            return text(&format!("Not archived: {} has not ended ({st}); stop it first.", w.name()), true);
        }
        let mut wt_note = String::new();
        if flag(&a["remove_worktree"]) {
            match self.pool.remove_worktree(&w, flag(&a["force"])).await {
                Ok(msg) => wt_note = format!(" {}.", upper_first(&msg)),
                Err(e) => return text(&e, true),
            }
        } else if w.rec().worktree.as_ref().is_some_and(|wt| !wt.removed) {
            wt_note = " Its worktree stays on disk.".into();
        }
        if let Err(e) = self.pool.set_archived(&w, true) {
            return text(&e.to_string(), true);
        }
        text(&format!("Archived {}.{wt_note}", w.name()), false)
    }

    async fn tool_tune(&self, a: &Value) -> Value {
        let key = as_text(&a["worker"]);
        let Some(w) = self.pool.find(&key) else { return text(&format!("No shikigami named \"{key}\"."), true) };
        let eff = a["effort"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let model = a["model"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let quiet = a.get("quiet").and_then(Value::as_bool);
        match w.tune(eff, model, quiet, "seimei").await {
            Ok(changed) if changed.is_empty() => text(&format!("{} already runs like that.", w.name()), false),
            Ok(changed) => {
                let next = if w.effort_pending() { " (the effort from its next turn)" } else { "" };
                text(&format!("{}: {}{next}.", w.name(), changed.join(", ")), false)
            }
            Err(e) => text(&e, true),
        }
    }

    fn tool_sessions(&self) -> Value {
        let rows = sessions::all(&self.pool.own_sessions());
        if rows.is_empty() {
            return text("No running sessions.", false);
        }
        let h = home().display().to_string();
        let has_send = !self.pool.is_acp_dispatcher();
        let lines: Vec<String> = rows
            .iter()
            .map(|s| {
                let cwd = s.cwd.strip_prefix(&h).map_or_else(|| s.cwd.clone(), |r| format!("~{r}"));
                let alias = self.pool.aliases.of(s).map(|a| format!(" (alias {a})")).unwrap_or_default();
                let mode = sessions::transcript_of(&s.rec)
                    .and_then(|p| sessions::mode_of(&p))
                    .map(|m| format!(", mode {m}"))
                    .unwrap_or_default();
                let moved = if s.moved() { format!(", moved from pid {}", s.origin_pid) } else { String::new() };
                format!(
                    "\"{}\"{alias} [{}]: {}, since {}, active {}, {}{mode}{moved}, in {cwd} - {}",
                    s.name,
                    s.pid_text(),
                    s.status,
                    sessions::ago(s.since),
                    sessions::ago(s.active),
                    s.kind,
                    s.send_hint(has_send)
                )
            })
            .collect();
        text(&lines.join("\n"), false)
    }

    fn tool_session_peek(&self, a: &Value) -> Value {
        let key = as_text(&a["session"]);
        let count = a["count"].as_u64().unwrap_or(3).clamp(1, 20) as usize;
        let Some(s) = sessions::find_any(&key, &self.pool.own_sessions(), Some(&self.pool.aliases)) else {
            return text(&format!("No session named \"{key}\"."), true);
        };
        let (peek, full) = if let Some(src) = sessions::source_for(&s) {
            match src.peek(&s, count) {
                Ok(p) => (p, s.pid_text()),
                Err(e) => return text(&e, true),
            }
        } else {
            let Some(path) = sessions::transcript_of(&s.rec) else {
                return text(&format!("{} has no transcript yet.", s.name), false);
            };
            (sessions::peek(&path, count), path.display().to_string())
        };
        let mut lines = vec![];
        for q in peek["questions"].as_array().into_iter().flatten() {
            lines.push(format!("[question] {}", q["questions"][0]["question"].as_str().unwrap_or("")));
        }
        for c in peek["open_calls"].as_array().into_iter().flatten() {
            lines.push(format!("[open] {}: {}", as_text(&c["tool"]), as_text(&c["what"])));
        }
        let mut msgs: Vec<(String, &str, String)> = vec![];
        for (role, key) in [("user", "user"), ("assistant", "assistant")] {
            for item in peek[key].as_array().into_iter().flatten() {
                msgs.push((as_text(&item[0]), role, as_text(&item[1])));
            }
        }
        msgs.sort_by(|a, b| a.0.cmp(&b.0));
        for (ts, role, body) in msgs {
            let hh = ts.get(11..19).unwrap_or(&ts);
            lines.push(format!("[{role} {hh}] {body}"));
        }
        text(&capped(&format!("{} [{}] ({})", s.name, s.pid_text(), s.status), &lines, &full), false)
    }

    async fn tool_session_message(&self, a: &Value) -> Value {
        let (key, body) = (as_text(&a["session"]), as_text(&a["text"]));
        if body.trim().is_empty() {
            return text("text is required", true);
        }
        let (pool, k) = (self.pool.clone(), key.clone());
        let found =
            tokio::task::spawn_blocking(move || sessions::find_any(&k, &pool.own_sessions(), Some(&pool.aliases)))
                .await
                .ok()
                .flatten();
        let Some(s) = found else { return text(&format!("No session named \"{key}\"."), true) };
        let Some(src) = sessions::source_for(&s) else {
            return text(
                &format!("{} is a default harness session; use SendMessage to {}.", s.name, s.address()),
                true,
            );
        };
        match src.send(&s, &body).await {
            Ok(out) => match out.note {
                Some(note) => text(&format!("Sent to {}, {note}.", s.name), false),
                None => text(&format!("Typed into {}'s window and sent.", s.name), false),
            },
            Err(e) => text(&e, true),
        }
    }

    fn tool_session_spawn(&self, a: &Value) -> Value {
        let cwd = match check_allowed_path(&as_text(&a["cwd"]), &self.pool.denied(), false) {
            Ok(p) if p.is_dir() => p.display().to_string(),
            Ok(p) => return text(&format!("{} is not a directory", p.display()), true),
            Err(e) => return text(&e, true),
        };
        let opt = |k: &str| a[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let spec = sessions::SpawnSpec {
            cwd: cwd.clone(),
            harness: opt("harness"),
            model: opt("model"),
            effort: opt("effort"),
            title: opt("title"),
            prompt: opt("prompt"),
        };
        let title = spec.title.clone().unwrap_or_else(|| {
            Path::new(&cwd).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "session".into())
        });
        let agents = self.pool.agents_map();
        let inner = match sessions::build_spawn_argv(
            &spec,
            &seimei_proto::Options::default().cli_path().display().to_string(),
            &agents,
        ) {
            Ok(v) => v,
            Err(e) => return text(&e, true),
        };
        let detach = crate::util::detach_argv("seimei-sessions");
        let cmd = match sessions::build_terminal_cmd(self.pool.terminal(), &cwd, &title, &inner, &detach) {
            Ok(v) => v,
            Err(e) => return text(&e, true),
        };
        match sessions::spawn_detached_argv(&cmd, &cwd) {
            Ok(pid) => {
                let cgroup = if detach.is_empty() { "" } else { ", outside seimei's cgroup" };
                text(&format!("Spawned session \"{title}\" in {cwd} (pid {pid}{cgroup})."), false)
            }
            Err(e) => text(&e, true),
        }
    }

    fn tool_session_close(&self, a: &Value) -> Value {
        let key = as_text(&a["session"]);
        let own = self.pool.own_sessions();
        let Some(s) = sessions::find_any(&key, &own, Some(&self.pool.aliases)) else {
            return text(&format!("No session named \"{key}\"."), true);
        };
        if own.contains_key(&s.session_id) {
            return text("cannot close seimei's own session", true);
        }
        let pid = match sessions::close_target_pid(&s) {
            Ok(p) => p,
            Err(e) => return text(&e, true),
        };
        match sessions::terminate_session_pid(pid, flag(&a["force"])) {
            Ok(how) => text(&format!("Closed session \"{}\" (pid {pid}): {how}.", s.name), false),
            Err(e) => text(&e, true),
        }
    }

    fn tool_alias(&self, a: &Value) -> Value {
        let (alias, sess) = (as_text(&a["alias"]).trim().to_string(), as_text(&a["session"]).trim().to_string());
        let rows = sessions::all(&self.pool.own_sessions());
        if alias.is_empty() && sess.is_empty() {
            let lines: Vec<String> = self
                .pool
                .aliases
                .all()
                .into_iter()
                .map(|a| match self.pool.aliases.resolve(&a, &rows) {
                    Some(s) => format!("{a} = \"{}\" [{}]", s.name, s.pid_text()),
                    None => format!("{a} = (offline)"),
                })
                .collect();
            return text(if lines.is_empty() { "No aliases yet.".into() } else { lines.join("\n") }.as_str(), false);
        }
        if sess.is_empty() {
            return if self.pool.aliases.remove(&alias) {
                text(&format!("Removed {alias}."), false)
            } else {
                text(&format!("No alias {alias}."), true)
            };
        }
        let Some(s) = sessions::find_any(&sess, &self.pool.own_sessions(), Some(&self.pool.aliases)) else {
            return text(&format!("No session named \"{sess}\"."), true);
        };
        if alias.is_empty() {
            if let Some(old) = self.pool.aliases.of(&s) {
                self.pool.aliases.remove(&old);
            }
            return text(&format!("Removed alias for {}.", s.name), false);
        }
        if alias.len() > 32 || !alias.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')) {
            return text("alias must be 1..32 chars of letters, digits, _, ., -", true);
        }
        self.pool.aliases.set(&alias, &s);
        let has_send = !self.pool.is_acp_dispatcher();
        text(&format!("{alias} = \"{}\" [{}], {}.", s.name, s.pid_text(), s.send_hint(has_send)), false)
    }

    async fn tool_adopt(&self, a: &Value) -> Value {
        let ctx = as_text(&a["context"]);
        if !ctx.is_empty() && !crate::plan::get().contexts().contains(&ctx.as_str()) {
            return text(&format!("context must be one of {}", crate::plan::get().contexts().join(", ")), true);
        }
        let wish = Wish {
            name: as_text(&a["name"]),
            model: as_text(&a["model"]),
            effort: as_text(&a["effort"]),
            context: ctx,
            close_window: flag(&a["close_window"]),
            project: as_text(&a["project"]),
            task_id: as_text(&a["task_id"]),
        };
        let when = a["when"].as_str().unwrap_or("idle");
        match self.adopter.request(&as_text(&a["session"]), when, wish).await {
            Ok(msg) => text(&upper_first(&msg), false),
            Err(e) => text(&format!("Adopting failed: {e}"), true),
        }
    }

    async fn tool_release(&self, a: &Value) -> Value {
        let key = as_text(&a["worker"]);
        let Some(w) = self.pool.find(&key) else { return text(&format!("No shikigami named \"{key}\"."), true) };
        match self.adopter.release(&w, true).await {
            Ok(msg) => text(&upper_first(&msg), false),
            Err(e) => text(&format!("Releasing failed: {e}"), true),
        }
    }

    fn tool_call_ctl(&self, name: &str, a: &Value) -> Value {
        if !self.line.on() {
            return text("No voice call is active.", true);
        }
        match name {
            "end_call" => {
                self.events.flash(json!({"type": "call", "do": "hang up", "seconds": null}));
                text("Hanging up the voice call.", false)
            }
            "unmute_call" => {
                self.events.flash(json!({"type": "call", "do": "unmute", "seconds": null}));
                text("Unmuted the voice call.", false)
            }
            _ => {
                let secs = match a.get("seconds").filter(|v| !v.is_null()) {
                    Some(v) => match v.as_f64().filter(|n| n.is_finite() && (1.0..=3600.0).contains(n)) {
                        Some(n) => Some(n),
                        None => return text("seconds must be between 1 and 3600", true),
                    },
                    None => None,
                };
                self.events.flash(json!({"type": "call", "do": "mute", "seconds": secs}));
                text(
                    &secs.map_or_else(
                        || "Muted the voice call.".into(),
                        |s| format!("Muted the voice call for {} s.", s.round() as i64),
                    ),
                    false,
                )
            }
        }
    }

    fn tool_notify(&self, a: &Value) -> Value {
        let title = as_text(&a["title"]);
        if title.trim().is_empty() {
            return text("title is required", true);
        }
        let level = a["level"].as_str().unwrap_or("normal");
        let key = a["key"].as_str().filter(|s| !s.is_empty());
        let reply = flag(&a["reply"]);
        let pc_suppressed = reply && self.push.turn_from_pc(None);
        let n = self.push.ping(&title, &as_text(&a["body"]), level, key, reply);
        if n > 0 {
            text(&format!("Sent to {n} phone(s)."), false)
        } else if pc_suppressed {
            text("Not sent (0 phone(s)): suppressed because the user sent this message from PC.", false)
        } else {
            text("Not sent: no paired phone with notifications.", false)
        }
    }

    fn tool_presence(&self) -> Value {
        let list = self.push.presence();
        if list.is_empty() {
            return text("No paired phone with notifications.", false);
        }
        let lines: Vec<String> = list
            .into_iter()
            .map(|p| {
                let phone = as_text(&p["phone"]);
                if p["open"] == true {
                    format!("{phone}: open on {}", as_text(&p["view"]))
                } else {
                    let left = p["left"].as_f64().map(sessions::ago).unwrap_or_else(|| "a while ago".into());
                    format!("{phone}: closed (left {left})")
                }
            })
            .collect();
        text(&lines.join("\n"), false)
    }

    fn tool_watch(&self, a: &Value) -> Value {
        match a["action"].as_str().unwrap_or("") {
            "list" => {
                let rules = self.watches.rules();
                if rules.is_empty() {
                    return text("No active watch rules.", false);
                }
                let at = now();
                let lines: Vec<String> = rules
                    .iter()
                    .map(|r| format!("{}: {}", as_text(&r["id"]), watches::Watches::wake_line(r, at)))
                    .collect();
                text(&lines.join("\n"), false)
            }
            "remove" => {
                let id = as_text(&a["id"]);
                if self.watches.remove(&id) {
                    text(&format!("Removed {id}."), false)
                } else {
                    text(&format!("No watch {id}."), true)
                }
            }
            "after_restart" => {
                let note = as_text(&a["note"]);
                match watches::save_after_restart_note(self.pool.state(), &note) {
                    Ok(_) => text("Saved one-shot after_restart note for the next startup.", false),
                    Err(e) => text(&e.to_string(), true),
                }
            }
            "add" => {
                let trigger = as_text(&a["trigger"]);
                let mut target = a["target"].as_str().unwrap_or("*").trim().to_string();
                if target.is_empty() {
                    target = "*".into();
                }
                let mut session = Value::Null;
                if trigger == "after_reboot"
                    && let Some(s) = a["session"].as_str().filter(|s| !s.is_empty())
                    && let Some(found) = sessions::find(s, &self.pool.own_sessions(), Some(&self.pool.aliases))
                {
                    session = json!({"id": found.session_id, "name": found.name, "cwd": found.cwd, "message": as_text(&a["message"])});
                }
                let mut shikigami = vec![];
                if trigger == "shikigami_all_done" {
                    for k in target.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if let Some(w) = self.pool.find(k) {
                            shikigami.push((w.id.clone(), w.name(), w.state()));
                        } else {
                            return text(&format!("Could not add: no shikigami \"{k}\"."), true);
                        }
                    }
                    target = shikigami.iter().map(|(id, _, _)| id.as_str()).collect::<Vec<_>>().join(",");
                }
                let nr = watches::NewRule {
                    trigger: trigger.clone(),
                    target,
                    title: as_text(&a["title"]),
                    body: as_text(&a["body"]),
                    level: a["level"].as_str().unwrap_or("normal").into(),
                    key: a.get("key").cloned().unwrap_or(Value::Null),
                    reply: flag(&a["reply"]),
                    hours: a["hours"].as_f64().unwrap_or(watches::DEFAULT_HOURS),
                    repeat: flag(&a["repeat"]),
                    note: as_text(&a["note"]),
                    every: as_text(&a["every"]),
                    session,
                    by: "seimei".into(),
                    shikigami,
                    bundle: flag(&a["bundle"]),
                };
                match self.watches.add(nr) {
                    Ok(rule) => {
                        let id = as_text(&rule["id"]);
                        if rule["fired"] == true {
                            text(
                                &format!(
                                    "Added {id}: {} - they have all ended already, so it fired now.",
                                    watches::Watches::wake_line(&rule, now())
                                ),
                                false,
                            )
                        } else if watches::WAKES.contains(&trigger.as_str()) {
                            text(&format!("Added {id}: {}", watches::Watches::wake_line(&rule, now())), false)
                        } else {
                            text(
                                &format!(
                                    "Added {id}: {} on {} -> {}",
                                    trigger,
                                    as_text(&rule["target"]),
                                    as_text(&rule["title"])
                                ),
                                false,
                            )
                        }
                    }
                    Err(e) => text(&e, true),
                }
            }
            other => text(&format!("Unknown watch action: {other}"), true),
        }
    }

    async fn tool_threads(&self, a: &Value) -> Value {
        match a["action"].as_str().unwrap_or("") {
            "list" => {
                let (mut live, mut arch) = (vec![], vec![]);
                for w in self.pool.threads() {
                    let r = w.rec();
                    let nw = self.pool.workspace_workers(&r.id).len();
                    let ws_tag = if nw > 0 { format!(", {nw} shikigami") } else { String::new() };
                    let line =
                        format!("{} \"{}\" [{}{ws_tag}]: {}", r.id, r.name, r.state, first_line(&r.summary, 120));
                    if self.pool.archive.thread(&r) {
                        arch.push(line);
                    } else {
                        live.push(line);
                    }
                }
                if live.is_empty() && arch.is_empty() {
                    return text("No projects.", false);
                }
                let mut out = live;
                if !arch.is_empty() {
                    out.push("Archived:".into());
                    out.extend(arch.into_iter().take(20));
                }
                text(&out.join("\n"), false)
            }
            "read" => {
                let k = as_text(&a["thread"]);
                let Some(w) = self.pool.thread(&k) else { return text(&format!("No project \"{k}\"."), true) };
                text(&self.pool.thread_transcript(&w), false)
            }
            "send" => {
                let (k, body) = (as_text(&a["thread"]), as_text(&a["text"]));
                let Some(w) = self.pool.thread(&k) else { return text(&format!("No project \"{k}\"."), true) };
                match self.pool.thread_say(&w, &body, None, vec![], true, Map::new()).await {
                    Ok(()) => text(&format!("Sent to project \"{}\".", w.name()), false),
                    Err(e) => text(&e, true),
                }
            }
            "start" => {
                let body = as_text(&a["text"]);
                let quote = a["quote"].as_str().map(str::trim).filter(|q| q.chars().count() >= 3).and_then(|q| {
                    let needle = q.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
                    self.events
                        .before(None, 3000)
                        .into_iter()
                        .rev()
                        .find(|e| {
                            e["type"] == "assistant"
                                && e["lane"] != "t"
                                && e["text"]
                                    .as_str()
                                    .unwrap_or("")
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                                    .to_lowercase()
                                    .contains(&needle)
                        })
                        .map(|e| Quote { id: e["id"].as_i64().unwrap_or(0), text: as_text(&e["text"]) })
                });
                match self
                    .pool
                    .start_thread(NewThread {
                        text: body,
                        shown: None,
                        files: vec![],
                        quote,
                        by_seimei: true,
                        ..NewThread::default()
                    })
                    .await
                {
                    Ok(w) => text(&format!("Started the project \"{}\" ({}).", w.name(), w.id), false),
                    Err(e) => text(&e, true),
                }
            }
            "fork" => {
                let title = a["title"].as_str().or_else(|| a["name"].as_str());
                let body = a["text"].as_str();
                let limit = a["limit"].as_u64().map(|n| n as usize);
                match self.pool.fork_workspace(title, body, &self.events, limit, true).await {
                    Ok(w) => {
                        let n = w.with_rec(|r| r.thread.as_ref().and_then(|t| t.forked_count).unwrap_or(0));
                        text(&format!("Forked project \"{}\" ({}) with {n} recent message(s).", w.name(), w.id), false)
                    }
                    Err(e) => text(&e, true),
                }
            }
            "archive" => {
                let k = as_text(&a["thread"]);
                let Some(w) = self.pool.thread(&k) else { return text(&format!("No project \"{k}\"."), true) };
                let post_summary = a.get("summary").and_then(Value::as_bool).unwrap_or(true);
                let custom = a["summary_text"].as_str();
                match self.pool.archive_workspace(&w, true, post_summary, custom) {
                    Ok(Some(_)) => text(
                        &format!("Archived project \"{}\" ({}) and posted summary to main chat.", w.name(), w.id),
                        false,
                    ),
                    Ok(None) => text(&format!("Archived project \"{}\" ({}).", w.name(), w.id), false),
                    Err(e) => text(&e.to_string(), true),
                }
            }
            "offer" => {
                let q = a["quote"].as_str().map(str::trim).filter(|s| !s.is_empty());
                if q.is_none() {
                    self.offer.store(true, Ordering::SeqCst);
                    return text("Will offer a project on this reply.", false);
                }
                match self.offer_on(q) {
                    Ok(()) => text("Offered a project on that reply.", false),
                    Err(e) => text(&e, true),
                }
            }
            other => text(&format!("Unknown threads action: {other}"), true),
        }
    }

    async fn tool_ask(&self, a: &Value) -> Value {
        let q = as_text(&a["question"]);
        if q.trim().is_empty() {
            return text("question is required", true);
        }
        let opts = a["options"].as_array().cloned().unwrap_or_default();
        if opts.is_empty() {
            return text("options is required", true);
        }
        let header = as_text(&a["header"]);
        let input = json!({"questions": [{"question": q, "header": header, "options": opts}]});
        match permissions::ask(&self.pool.approvals, "seimei", &input).await.permission {
            seimei_proto::Permission::Allow { updated_input: Some(u), .. } => {
                text(&format!("The user picked: {}", as_text(&u["answers"][&q])), false)
            }
            seimei_proto::Permission::Allow { .. } => text("Answered.", false),
            seimei_proto::Permission::Deny { message, .. } => text(&message, false),
        }
    }

    async fn tool_recall(&self, a: &Value) -> Value {
        let q = as_text(&a["q"]);
        if q.trim().is_empty() {
            return text("q is required", true);
        }
        let scope = a["scope"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let limit = a["limit"].as_u64().unwrap_or(crate::memory::DEFAULT_LIMIT as u64).clamp(1, 25) as usize;
        let state = self.pool.state().to_path_buf();
        tokio::task::spawn_blocking(move || match crate::memory::search(&state, &q, scope.as_deref(), limit) {
            Ok(hits) => text(&crate::memory::format_hits(&hits), false),
            Err(e) => text(&e, true),
        })
        .await
        .unwrap_or_else(|e| text(&e.to_string(), true))
    }

    fn tool_restart(&self, a: &Value) -> Value {
        let force = flag(&a["force"]);
        let active: Vec<String> = self
            .pool
            .all()
            .into_iter()
            .filter(|w| !w.is_thread() && stoppable(&w.state()))
            .map(|w| format!("{} ({})", w.name(), w.id))
            .collect();
        if !active.is_empty() && !force {
            return text(
                &format!("Active shikigami running ({}); wait for them or pass force=true.", active.join(", ")),
                true,
            );
        }
        if self.pool.restart_pending.swap(true, Ordering::SeqCst) {
            return text("Restart is already scheduled once this turn ends.", false);
        }
        let note = a["note"].as_str().map(str::trim).filter(|s| !s.is_empty());
        if let Some(n) = note
            && let Err(e) = watches::save_after_restart_note(self.pool.state(), n)
        {
            self.pool.restart_pending.store(false, Ordering::SeqCst);
            return text(&e.to_string(), true);
        }
        if let Some(f) = self.pool.on_restart.get() {
            f();
        }
        let mut msg = "Restart scheduled: seimei will restart once this turn finishes.".to_string();
        if note.is_some() {
            msg.push_str(" Saved after_restart note.");
        }
        if !active.is_empty() {
            msg.push_str(&format!(" Active shikigami ({}) will be resumed after restart.", active.join(", ")));
        }
        text(&msg, false)
    }

    async fn tool_worktrees(&self, a: &Value) -> Value {
        let action = a["action"].as_str().unwrap_or("list");
        let target = a["target"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let into = a["into"].as_str().map(str::trim).filter(|s| !s.is_empty());
        match action {
            "list" => {
                let items = self.pool.list_worktrees(into, target).await;
                text(&crate::workers::worktree::format_list(&items), false)
            }
            "prune" => {
                let (pruned, skipped, errors) = self
                    .pool
                    .prune_worktrees(into, target, flag(&a["force"]), flag(&a["dry_run"]), flag(&a["delete_branch"]))
                    .await;
                if pruned.is_empty() && skipped.is_empty() && errors.is_empty() {
                    return text("No matching seimei worktrees found.", false);
                }
                let mut lines = vec![];
                for p in &pruned {
                    lines.push(format!("pruned: {p}"));
                }
                for (k, r) in &skipped {
                    lines.push(format!("skipped: {k} ({r})"));
                }
                for (k, e) in &errors {
                    lines.push(format!("error: {k}: {e}"));
                }
                let err = !errors.is_empty() || (pruned.is_empty() && target.is_some() && !skipped.is_empty());
                text(&lines.join("\n"), err)
            }
            other => text(&format!("Unknown worktrees action: {other}"), true),
        }
    }
}

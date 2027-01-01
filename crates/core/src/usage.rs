pub mod jsonl;
use crate::agy::{self, QuotaPoll};
use crate::cost::{Cost, Spend};
use crate::events::EventLog;
use crate::sessions::Own;
use crate::usage_cache::{
    CommandUsage, CommandUsageRunner, CommandWindow, DEFAULT_USAGE_CMD_TIMEOUT, DEFAULT_USAGE_CMD_TTL, HarnessCache,
    HarnessRollup, SessionSummary, UsageCommandSpec, default_vibe_home, default_vibe_pool_dir, is_vibe_binary,
};
use crate::util::{append_line, local_time, now, parse_rfc3339, read_json, save_json};
use crate::vibe;
use crate::workers::{Agent, harness};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Notify;
const CODEX_KIND: &str = "codex";
const VIBE_QUOTA_TIMEOUT: Duration = Duration::from_secs(15);
const FLAGGED_MIN_TOKENS: u64 = 100_000;
const FLAGGED_HIT_THRESHOLD: f64 = 0.75;
const WARN_AT: [f64; 2] = [0.8, 0.95];
const FIVE: f64 = 5.0 * 3600.0;
const WEEK: f64 = 7.0 * 86400.0;
const TOP: usize = 10;
const AGY_POLL: Duration = Duration::from_secs(300);
pub const AGY_MIN_GAP: f64 = 120.0;
const AGY_PRIOR_CAP: usize = 64;
const WINDOWS: [(&str, &str, f64); 5] = [
    ("five_hour", "5-hour", FIVE),
    ("seven_day", "Weekly", WEEK),
    ("seven_day_opus", "Weekly (Opus)", WEEK),
    ("seven_day_sonnet", "Weekly (Sonnet)", WEEK),
    ("seven_day_oauth_apps", "Weekly (OAuth)", WEEK),
];
const PROVIDERS: [(&str, bool, Option<&str>); 4] = [
    (harness::KIND, true, None),
    (agy::KIND, false, Some(agy::KIND)),
    (CODEX_KIND, false, Some(CODEX_KIND)),
    (vibe::KIND, false, Some(vibe::KIND)),
];
#[derive(Clone, Debug, Serialize, Deserialize)]
struct AgyCacheState {
    #[serde(flatten)]
    step: agy::StepUsage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prior_totals: Vec<u64>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Warned {
    resets_at: Option<f64>,
    at: Vec<f64>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct HarnessUsage {
    windows: Map<String, Value>,
    accounts: Vec<Value>,
    history: BTreeMap<String, f64>,
    warned: BTreeMap<String, Warned>,
    source: Value,
    status: Value,
    updated: Option<f64>,
    error: Option<String>,
    error_at: Option<f64>,
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pool_summary: Option<Value>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct UsageDoc {
    by_harness: BTreeMap<String, HarnessUsage>,
    today: Value,
    seen: Map<String, Value>,
    agy_cache: BTreeMap<String, AgyCacheState>,
}
fn push_agy_prior(prior: &mut Vec<u64>, prev_total: u64, cur_total: u64) {
    if cur_total == 0 {
        return;
    }
    if prev_total >= 4_000 && cur_total * 2 < prev_total {
        prior.clear();
    }
    if prior.len() >= AGY_PRIOR_CAP {
        prior.remove(0);
    }
    prior.push(cur_total);
}
fn title_words(raw: &str) -> String {
    let out: Vec<String> = raw
        .split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect();
    if out.is_empty() { raw.to_string() } else { out.join(" ") }
}
fn name(key: &str) -> String {
    if let Some(w) = WINDOWS.iter().find(|w| w.0 == key) {
        return w.1.to_string();
    }
    if let Some(r) = key.strip_prefix("seven_day_").filter(|r| !r.is_empty()) {
        return format!("Weekly ({})", title_words(r));
    }
    if let Some(r) = key.strip_prefix("five_hour_").filter(|r| !r.is_empty()) {
        return format!("5-hour ({})", title_words(r));
    }
    title_words(key)
}
fn window_label(key: &str, w: &Value) -> String {
    w["label"].as_str().filter(|s| !s.is_empty()).map_or_else(|| name(key), String::from)
}
pub fn pct(used: f64) -> String {
    format!("{:.2}", used * 100.0)
}
fn today() -> String {
    Local::now().date_naive().to_string()
}
pub fn harness_key(setting: Option<&str>, agents: Option<&BTreeMap<String, Agent>>) -> String {
    crate::harness::HarnessRegistry::build(agents, None, None).usage_key(setting)
}
pub fn harness_title(key: &str) -> String {
    crate::harness::label_for(key, None)
}
fn peak(history: &mut BTreeMap<String, f64>, resets: f64, used: f64) {
    let k = (resets as i64).to_string();
    let best = history.get(&k).copied().unwrap_or(0.0).max(used);
    history.insert(k, best);
    let mut keys: Vec<i64> = history.keys().filter_map(|k| k.parse().ok()).collect();
    keys.sort();
    for old in keys.iter().take(keys.len().saturating_sub(60)) {
        history.remove(&old.to_string());
    }
}
fn entry_label<'a>(slot: &'a str, v: &'a Value) -> &'a str {
    v["label"].as_str().filter(|s| !s.is_empty()).unwrap_or(slot)
}
fn entry_harness(v: &Value) -> &str {
    v["harness"].as_str().filter(|s| !s.is_empty()).unwrap_or(harness::KIND)
}
fn session_slot(sessions: &Map<String, Value>, label: &str, key: &str) -> String {
    if let Some((k, _)) = sessions.iter().find(|(k, v)| entry_label(k, v) == label && entry_harness(v) == key) {
        return k.clone();
    }
    if !sessions.contains_key(label) {
        return label.to_string();
    }
    format!("{label} ({key})")
}
fn owner(label: &str) -> (String, &'static str) {
    if let Some(n) = label.strip_prefix("shikigami ") {
        return (n.into(), "shikigami");
    }
    if let Some(n) = label.strip_prefix("side thread ") {
        return (n.into(), "thread");
    }
    ("seimei".into(), "seimei")
}
struct Row {
    harness: String,
    id: String,
    name: String,
    who: &'static str,
    usd: Option<f64>,
    spend: Spend,
}
impl Row {
    fn json(&self) -> Value {
        let s = &self.spend;
        let hit_pct = cache_hit_pct(s);
        let c_tone = tone_lo(hit_pct, 55.0, 75.0);
        json!({
            "harness": self.harness, "id": self.id, "name": self.name, "who": self.who,
            "usd": self.usd.map(|u| (u * 100.0).round() / 100.0), "calls": s.calls, "input": s.input,
            "output": s.output, "cache_read": s.cache_read, "cache_write": s.cache_write,
            "display_model": "", "cache_hit_pct": hit_pct, "cache_pct": fmt_rate_pct(hit_pct),
            "cache_tone": c_tone, "role_label": session_role_label(self.who, "idle", c_tone),
        })
    }
    fn total_in(&self) -> u64 {
        self.spend.input + self.spend.cache_read + self.spend.cache_write
    }
}
#[derive(Clone, Default)]
pub struct SessionMeta {
    pub worker_id: Option<String>,
    pub thread_id: Option<String>,
    pub state: String,
    pub model: String,
    pub effort: String,
    pub context: String,
    pub cwd: String,
    pub wall_sec: f64,
    pub busy_sec: f64,
    pub reopened: bool,
    pub followups: usize,
    pub followups_seimei: usize,
    pub followups_user: usize,
    pub asks: usize,
}
/// How to query Vibe's live quota via an `account_command` helper or the default Vibe login.
#[derive(Clone, Debug)]
pub struct VibeQuotaPoll {
    pub account_command: Option<PathBuf>,
    pub pool_dir: PathBuf,
    pub vibe_home: PathBuf,
    pub env: Vec<(String, String)>,
}

/// Resolve Vibe quota polling when a Vibe agent is configured or local Vibe/pool directories exist.
pub fn vibe_quota_config(agents: &BTreeMap<String, Agent>) -> Option<VibeQuotaPoll> {
    let pool_dir = default_vibe_pool_dir();
    let vibe_home = default_vibe_home();
    for (name, agent) in agents {
        if name == vibe::KIND || is_vibe_binary(Path::new(&agent.command)) {
            return Some(VibeQuotaPoll {
                account_command: agent.account_command.as_deref().map(PathBuf::from),
                pool_dir,
                vibe_home,
                env: agent.env.clone(),
            });
        }
    }
    if vibe_home.is_dir() || pool_dir.is_dir() {
        return Some(VibeQuotaPoll { account_command: None, pool_dir, vibe_home, env: vec![] });
    }
    None
}

fn r2_pct(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn fmt_vibe_account_detail(
    weekly_pct: Option<f64>,
    limited: bool,
    payg: bool,
    known: bool,
    needs_login: bool,
) -> String {
    let mut parts = Vec::new();
    if needs_login {
        parts.push("Needs login".into());
    } else if !known {
        parts.push("No quota reading yet".into());
    } else if limited {
        parts.push("Limit reached".into());
    } else if let Some(wp) = weekly_pct {
        if wp >= 100.0 && !payg {
            parts.push("Weekly limit reached".into());
        } else {
            parts.push(format!("Weekly {wp:.1}%"));
        }
    }
    if payg && !needs_login {
        parts.push("Pay-as-you-go".into());
    }
    parts.join(" · ")
}

fn find_vibe_window(row: &Value, name: &str, at: f64) -> Option<(f64, Option<f64>)> {
    for w in row["windows"].as_array()? {
        if w["name"].as_str() != Some(name) {
            continue;
        }
        let pct = w["usage_percentage"].as_f64()?;
        let resets_at = w["resets_at"].as_str().and_then(parse_rfc3339).filter(|&t| t > 0.0);
        if resets_at.is_some_and(|r| r <= at) {
            continue;
        }
        return Some((pct, resets_at));
    }
    None
}

/// Parse an `account_command status --json` payload into `windows`, status, and aggregate `pool_summary`.
pub fn parse_vibe_pool_status(raw: &Value) -> Option<(Map<String, Value>, String, Value)> {
    parse_vibe_pool_inner(raw, true)
}

fn parse_vibe_pool_inner(raw: &Value, include_accounts_pool: bool) -> Option<(Map<String, Value>, String, Value)> {
    let accounts = raw["accounts"].as_array()?;
    if accounts.is_empty() {
        return None;
    }
    let active = raw["active"].as_object();
    let at = now();
    let (mut total_limit, mut total_used, mut total_remaining) = (0.0f64, 0.0f64, 0.0f64);
    let (mut known_pct_sum, mut known_pct_n) = (0.0f64, 0u64);
    let (mut week_pct_sum, mut week_pct_n) = (0.0f64, 0u64);
    let mut active_procs = 0u64;
    let (mut next_future_reset, mut next_any_reset, mut next_week_reset): (Option<f64>, Option<f64>, Option<f64>) =
        (None, None, None);
    let (mut all_exhausted, mut any_known) = (true, false);
    let (mut acct_rows, mut acct_windows) = (Vec::with_capacity(accounts.len()), Vec::with_capacity(accounts.len()));
    for row in accounts {
        let Some(name) = row["name"].as_str().filter(|s| !s.is_empty()) else { continue };
        let used_pct = row["usage_percentage"].as_f64();
        let known = row["known"].as_bool().unwrap_or(used_pct.is_some());
        let limit = row["initial_budget"].as_f64().filter(|&v| v > 0.0);
        let used = used_pct.and_then(|p| limit.map(|l| (l * (p / 100.0)).max(0.0)));
        let remaining = used_pct.and_then(|p| limit.map(|l| (l * (1.0 - p / 100.0).max(0.0)).max(0.0)));
        let resets_at = row["reset_at"].as_str().and_then(parse_rfc3339).filter(|&t| t > 0.0);
        let payg = row["payg_enabled"].as_bool().or_else(|| row["vibe_payg_enabled"].as_bool()).unwrap_or(false);
        let plan_name = row["plan_name"].as_str().unwrap_or("").to_string();
        let live_procs = active.and_then(|m| m.get(name)).and_then(Value::as_u64).unwrap_or(0);
        let age_s = row["age_s"].as_f64();
        let limited_until = row["limited_until"].as_f64().filter(|&t| t > at);
        let needs_login = row["needs_login"].as_bool().unwrap_or(false);
        let weekly = find_vibe_window(row, "week", at);
        let weekly_pct = weekly.map(|(p, _)| p);
        let weekly_reset = weekly.and_then(|(_, r)| r);
        active_procs += live_procs;
        let acct_exhausted = needs_login
            || limited_until.is_some()
            || used_pct.is_some_and(|p| p >= 100.0 && !payg)
            || weekly_pct.is_some_and(|p| p >= 100.0 && !payg);
        if let Some(p) = used_pct {
            any_known = true;
            known_pct_sum += p.clamp(0.0, 100.0);
            known_pct_n += 1;
        }
        if let Some(wp) = weekly_pct {
            any_known = true;
            week_pct_sum += wp.clamp(0.0, 100.0);
            week_pct_n += 1;
            if let Some(r) = weekly_reset {
                next_week_reset = Some(next_week_reset.map_or(r, |cur| cur.min(r)));
            }
        }
        if known && !acct_exhausted {
            all_exhausted = false;
        }
        if let (Some(u), Some(l), Some(rem)) = (used, limit, remaining) {
            total_used += u;
            total_limit += l;
            total_remaining += rem;
        }
        if let Some(r) = resets_at {
            next_any_reset = Some(next_any_reset.map_or(r, |cur| cur.min(r)));
            if r > at {
                next_future_reset = Some(next_future_reset.map_or(r, |cur| cur.min(r)));
            }
        }
        let util = used_pct.map_or(0.0, |p| (p / 100.0).clamp(0.0, 1.0));
        let detail = fmt_vibe_account_detail(weekly_pct, limited_until.is_some(), payg, known, needs_login);
        acct_rows.push(json!({
            "name": name, "known": known, "needs_login": needs_login,
            "used_pct": used_pct.map(r2_pct), "weekly_pct": weekly_pct.map(r2_pct),
            "used": used.map(r2_pct), "limit": limit.map(r2_pct), "remaining": remaining.map(r2_pct),
            "resets_at": resets_at, "weekly_resets_at": weekly_reset,
            "payg": payg, "live_procs": live_procs, "plan_name": plan_name,
            "age_s": age_s, "limited_until": limited_until,
        }));
        acct_windows.push((
            format!("account_{name}"),
            json!({
                "label": name, "group": "Accounts", "window": "monthly", "utilization": util,
                "resets_at": if weekly_pct.is_some_and(|p| p >= 100.0 && !payg) { weekly_reset.or(resets_at) } else { resets_at },
                "used": used.map(r2_pct), "limit": limit.map(r2_pct), "remaining": remaining.map(r2_pct),
                "payg": payg, "live_procs": live_procs, "plan_name": plan_name,
                "known": known, "needs_login": needs_login, "detail": detail,
            }),
        ));
    }
    if acct_rows.is_empty() {
        return None;
    }
    let overall_used_pct = if total_limit > 0.0 {
        (total_used / total_limit * 100.0).clamp(0.0, 100.0)
    } else if known_pct_n > 0 {
        (known_pct_sum / known_pct_n as f64).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let next_reset = next_future_reset.or(next_any_reset);
    let status = if any_known && all_exhausted { "rejected" } else { "allowed" };
    let mut primary_detail_parts = Vec::new();
    if acct_rows.len() > 1 {
        primary_detail_parts.push(format!("{} accounts", acct_rows.len()));
    } else if acct_rows[0]["payg"].as_bool().unwrap_or(false) {
        primary_detail_parts.push("Pay-as-you-go".into());
    }
    let agg_detail = primary_detail_parts.join(" · ");
    let mut windows = Map::new();
    if week_pct_n > 0 {
        let overall_week_pct = (week_pct_sum / week_pct_n as f64).clamp(0.0, 100.0);
        windows.insert(
            "seven_day".into(),
            json!({
                "label": "Vibe weekly", "group": "Vibe", "window": "weekly",
                "utilization": (overall_week_pct / 100.0).clamp(0.0, 1.0),
                "resets_at": next_week_reset, "active_procs": active_procs,
                "account_count": acct_rows.len(), "detail": agg_detail,
            }),
        );
    }
    windows.insert(
        "monthly".into(),
        json!({
            "label": "Vibe monthly", "group": "Vibe", "window": "monthly",
            "utilization": (overall_used_pct / 100.0).clamp(0.0, 1.0),
            "resets_at": next_reset,
            "used": (total_limit > 0.0).then(|| r2_pct(total_used)),
            "limit": (total_limit > 0.0).then(|| r2_pct(total_limit)),
            "remaining": (total_limit > 0.0).then(|| r2_pct(total_remaining)),
            "active_procs": active_procs, "account_count": acct_rows.len(),
            "detail": if week_pct_n == 0 { agg_detail } else { String::new() },
        }),
    );
    if include_accounts_pool {
        for (k, w) in acct_windows {
            windows.insert(k, w);
        }
    }
    let summary = json!({
        "total_used": (total_limit > 0.0).then(|| r2_pct(total_used)),
        "total_limit": (total_limit > 0.0).then(|| r2_pct(total_limit)),
        "total_remaining": (total_limit > 0.0).then(|| r2_pct(total_remaining)),
        "overall_used_pct": r2_pct(overall_used_pct),
        "overall_week_pct": (week_pct_n > 0).then(|| r2_pct(week_pct_sum / week_pct_n as f64)),
        "next_reset": next_reset, "next_week_reset": next_week_reset,
        "active_procs": active_procs, "account_count": acct_rows.len(), "accounts": acct_rows,
    });
    Some((windows, status.into(), summary))
}

/// Parse a single default-login billing read into `windows`, status, and `pool_summary`.
pub fn parse_vibe_single_account(raw: &Value) -> Option<(Map<String, Value>, String, Value)> {
    raw["usage_percentage"].as_f64()?;
    let mut row = raw.as_object()?.clone();
    row.insert("name".into(), json!("default"));
    row.insert("known".into(), json!(true));
    parse_vibe_pool_inner(&json!({"accounts": [Value::Object(row)], "active": {}}), false)
}

fn enrolled_vibe_accounts(pool_dir: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(pool_dir.join("accounts.json")) else { return vec![] };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return vec![] };
    let mut names: Vec<String> = v["accounts"].as_object().into_iter().flatten().map(|(k, _)| k.clone()).collect();
    names.sort();
    names
}

fn read_vibe_pool_cache(pool_dir: &Path, names: &[String]) -> Option<(Map<String, Value>, String, Value)> {
    let text = std::fs::read_to_string(pool_dir.join("usage-cache.json")).ok()?;
    let cache = serde_json::from_str::<Value>(&text).ok()?;
    let at = now();
    let mut rows = Vec::with_capacity(names.len());
    for name in names {
        if let Some(entry) = cache.get(name).and_then(Value::as_object) {
            let mut row = entry.clone();
            row.insert("name".into(), json!(name));
            row.insert("known".into(), json!(entry.contains_key("usage_percentage")));
            if let Some(f) = entry.get("fetched_at").and_then(Value::as_f64) {
                row.insert("age_s".into(), json!(((at - f).max(0.0) * 10.0).round() / 10.0));
            }
            rows.push(Value::Object(row));
        } else {
            rows.push(json!({"name": name, "known": false}));
        }
    }
    parse_vibe_pool_status(&json!({"accounts": rows, "active": {}}))
}

fn find_vibe_python() -> Option<PathBuf> {
    if let Ok(py) = std::env::var("VIBE_PYTHON")
        && !py.is_empty()
    {
        let p = PathBuf::from(crate::paths::expand(&py));
        if p.is_file() {
            return Some(p);
        }
    }
    let tools = PathBuf::from(crate::paths::expand("~/.local/share/uv/tools"));
    let mut matches: Vec<PathBuf> = std::fs::read_dir(tools)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("mistral-vibe") {
                let p = e.path().join("bin/python");
                p.is_file().then_some(p)
            } else {
                None
            }
        })
        .collect();
    matches.sort();
    matches.into_iter().next()
}

/// Query Vibe's live quota via an enrolled account pool helper or read-only default login check.
pub async fn fetch_vibe_quota(cfg: &VibeQuotaPoll) -> Result<Option<(Map<String, Value>, String, Value)>, String> {
    let names = enrolled_vibe_accounts(&cfg.pool_dir);
    if !names.is_empty() {
        if let Some(ref script) = cfg.account_command
            && script.is_file()
        {
            let mut cmd = tokio::process::Command::new(script);
            cmd.args(["--pool", &cfg.pool_dir.to_string_lossy(), "status", "--refresh", "--json"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            for (k, v) in &cfg.env {
                cmd.env(k, v);
            }
            if let Ok(Ok(out)) = tokio::time::timeout(VIBE_QUOTA_TIMEOUT, cmd.output()).await
                && out.status.success()
                && let Ok(v) = serde_json::from_slice::<Value>(&out.stdout)
                && let Some(parsed) = parse_vibe_pool_status(&v)
            {
                return Ok(Some(parsed));
            }
        }
        return Ok(read_vibe_pool_cache(&cfg.pool_dir, &names));
    }
    if !cfg.vibe_home.is_dir() {
        return Ok(None);
    }
    let Some(python) = find_vibe_python() else { return Ok(None) };
    // Read-only billing query; never modifies VIBE_HOME or prints tokens.
    const SCRIPT: &str = r#"import asyncio, json, os
async def main():
    from vibe.app_server._billing import HttpBillingGateway
    from vibe.core.platform_auth._mistral import default_platform_credentials
    creds = default_platform_credentials("MISTRAL_API_KEY")
    res = await HttpBillingGateway().read(
        api_base=os.environ.get("VIBE_POOL_API_BASE", "https://api.mistral.ai/v1"),
        credentials=creds,
        with_budget=True,
    )
    out = {}
    if res.subscription is not None:
        out["plan_name"] = res.subscription.plan_name
        out["vibe_payg_enabled"] = res.subscription.vibe_payg_enabled
    if res.budget is not None and res.budget.vibe_budget is not None:
        b = res.budget.vibe_budget
        out["usage_percentage"] = b.usage_percentage
        if b.included is not None:
            out["included"] = b.included
        if b.initial_budget is not None:
            out["initial_budget"] = b.initial_budget
        out["reset_at"] = b.reset_at
        out["payg_enabled"] = b.payg_enabled
        if b.windows:
            out["windows"] = [
                {"name": w.name, "usage_percentage": w.usage_percentage, "resets_at": w.resets_at}
                for w in b.windows
            ]
    print(json.dumps(out))
asyncio.run(main())"#;
    let mut cmd = tokio::process::Command::new(&python);
    cmd.args(["-c", SCRIPT])
        .env("VIBE_HOME", &cfg.vibe_home)
        .env("VIBE_CLI_OIDC_ENABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in &cfg.env {
        cmd.env(k, v);
    }
    let out = match tokio::time::timeout(VIBE_QUOTA_TIMEOUT, cmd.output()).await {
        Ok(Ok(o)) if o.status.success() => o,
        _ => return Ok(None),
    };
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else { return Ok(None) };
    Ok(parse_vibe_single_account(&v))
}

enum QuotaPoller {
    Agy { poll: QuotaPoll, last: tokio::sync::Mutex<f64>, dirty: AtomicBool },
    Vibe { poll: VibeQuotaPoll, last: tokio::sync::Mutex<f64>, dirty: AtomicBool },
    Command(Arc<CommandUsageRunner>),
}
impl QuotaPoller {
    fn key(&self) -> &str {
        match self {
            QuotaPoller::Agy { .. } => agy::KIND,
            QuotaPoller::Vibe { .. } => vibe::KIND,
            QuotaPoller::Command(r) => &r.spec.key,
        }
    }
    fn min_tick(&self) -> Duration {
        match self {
            QuotaPoller::Agy { .. } | QuotaPoller::Vibe { .. } => AGY_POLL,
            QuotaPoller::Command(r) => r.spec.ttl.max(Duration::from_secs(30)),
        }
    }
    fn mark_dirty(&self) {
        match self {
            QuotaPoller::Agy { dirty, .. } | QuotaPoller::Vibe { dirty, .. } => dirty.store(true, Ordering::Release),
            QuotaPoller::Command(_) => {}
        }
    }
    async fn fetch_agy_if_due(&self, min_age: f64) -> Result<Option<(Map<String, Value>, String)>, String> {
        let QuotaPoller::Agy { poll, last, dirty } = self else { return Ok(None) };
        let mut last = last.lock().await;
        if min_age > 0.0 && *last > 0.0 && now() - *last < min_age {
            return Ok(None);
        }
        let was_dirty = dirty.swap(false, Ordering::AcqRel);
        match agy::fetch_quota(poll).await {
            Ok(res) => {
                *last = now();
                Ok(Some(res))
            }
            Err(e) => {
                if was_dirty {
                    dirty.store(true, Ordering::Release);
                }
                Err(e)
            }
        }
    }
    async fn fetch_vibe_if_due(&self, min_age: f64) -> Result<Option<(Map<String, Value>, String, Value)>, String> {
        let QuotaPoller::Vibe { poll, last, dirty } = self else { return Ok(None) };
        let mut last = last.lock().await;
        if min_age > 0.0 && *last > 0.0 && now() - *last < min_age {
            return Ok(None);
        }
        let was_dirty = dirty.swap(false, Ordering::AcqRel);
        match fetch_vibe_quota(poll).await {
            Ok(res) => {
                *last = now();
                Ok(res)
            }
            Err(e) => {
                if was_dirty {
                    dirty.store(true, Ordering::Release);
                }
                Err(e)
            }
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct UsageConfig {
    pub active_harnesses: Vec<String>,
    pub custom_titles: HashMap<String, String>,
    pub commands: Vec<UsageCommandSpec>,
}
#[allow(clippy::too_many_arguments)]
fn add_command(
    all: &mut BTreeMap<String, UsageCommandSpec>,
    titles: &mut HashMap<String, String>,
    custom_active: &mut Vec<String>,
    key: String,
    label: Option<String>,
    argv: Vec<String>,
    timeout: Duration,
    ttl: Duration,
    custom: bool,
) {
    if let Some(l) = &label {
        titles.insert(key.clone(), l.clone());
    }
    all.insert(key.clone(), UsageCommandSpec { key: key.clone(), label, argv, timeout, ttl });
    if custom {
        custom_active.push(key);
    }
}
pub fn usage_config_from(
    dispatcher_harness: &str,
    worker_harness: Option<&str>,
    agents: &BTreeMap<String, Agent>,
    usage_tbl: Option<&toml::Table>,
) -> UsageConfig {
    let reg = crate::harness::HarnessRegistry::build(Some(agents), worker_harness, None);
    let secs = |t: Option<&toml::Table>, k: &str, def: Duration| -> Duration {
        t.and_then(|u| u.get(k))
            .and_then(|v| v.as_integer())
            .filter(|&n| n > 0)
            .map(|n| Duration::from_secs(n as u64))
            .unwrap_or(def)
    };
    let default_timeout = secs(usage_tbl, "timeout_secs", DEFAULT_USAGE_CMD_TIMEOUT);
    let default_ttl = secs(usage_tbl, "ttl_secs", DEFAULT_USAGE_CMD_TTL);
    let (mut all_commands, mut custom_titles, mut custom_active) = (BTreeMap::new(), HashMap::new(), Vec::new());
    for entry in reg.entries() {
        if entry.is_builtin() {
            continue;
        }
        if let Some(a) = &entry.agent {
            if let Some(label) = &a.label {
                custom_titles.insert(entry.usage_key.clone(), label.clone());
            }
            if let Some(argv) = &entry.usage_command
                && entry.capabilities.usage
            {
                add_command(
                    &mut all_commands,
                    &mut custom_titles,
                    &mut custom_active,
                    entry.usage_key.clone(),
                    a.label.clone(),
                    argv.clone(),
                    a.usage_timeout_secs.map(Duration::from_secs).unwrap_or(default_timeout),
                    a.usage_ttl_secs.map(Duration::from_secs).unwrap_or(default_ttl),
                    false,
                );
            }
        }
    }
    if let Some(custom_tbl) = usage_tbl.and_then(|u| u.get("custom")).and_then(|v| v.as_table()) {
        for (name, val) in custom_tbl {
            let Some(sub) = val.as_table() else { continue };
            if !sub.get("usage").or_else(|| sub.get("enabled")).and_then(|v| v.as_bool()).unwrap_or(true) {
                continue;
            }
            let Some(cmd_val) = sub.get("usage_command").or_else(|| sub.get("command")) else { continue };
            let argv = match crate::config::parse_command_argv(cmd_val) {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("seimei: [usage.custom.{name}] usage_command ignored: {e}");
                    continue;
                }
            };
            let label =
                sub.get("label").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
            add_command(
                &mut all_commands,
                &mut custom_titles,
                &mut custom_active,
                name.clone(),
                label,
                argv,
                secs(Some(sub), "timeout_secs", default_timeout),
                secs(Some(sub), "ttl_secs", default_ttl),
                true,
            );
        }
    }
    let mut active: Vec<String> = Vec::new();
    let mut push_unique = |k: String| {
        if !k.is_empty() && !active.iter().any(|existing| existing == &k) {
            active.push(k);
        }
    };
    if let Some(explicit) = usage_tbl.and_then(|u| u.get("harnesses")).and_then(|v| v.as_array()) {
        for item in explicit {
            if let Some(raw) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                push_unique(reg.usage_key(Some(raw)));
            }
        }
    } else {
        let allowed_setting = |setting: &str| -> Option<String> {
            if reg.get(setting).is_some_and(|e| !e.capabilities.usage) {
                return None;
            }
            Some(reg.usage_key(Some(setting)))
        };
        if let Some(k) = allowed_setting(dispatcher_harness) {
            push_unique(k);
        }
        if let Some(wh) = worker_harness
            && let Some(k) = allowed_setting(wh)
        {
            push_unique(k);
        }
        for entry in reg.entries().iter().filter(|e| !e.is_builtin() && e.capabilities.usage) {
            push_unique(entry.usage_key.clone());
        }
        for cname in custom_active {
            push_unique(cname);
        }
    }
    let commands: Vec<UsageCommandSpec> = active.iter().filter_map(|k| all_commands.get(k).cloned()).collect();
    UsageConfig { active_harnesses: active, custom_titles, commands }
}
pub struct Usage {
    path: PathBuf,
    log: PathBuf,
    events: Option<Arc<EventLog>>,
    data: Mutex<UsageDoc>,
    primary: OnceLock<String>,
    active: OnceLock<Vec<String>>,
    titles: Mutex<HashMap<String, String>>,
    pollers: Mutex<Vec<Arc<QuotaPoller>>>,
    wake: Arc<Notify>,
    caches: BTreeMap<&'static str, Mutex<HarnessCache>>,
}
pub const QUOTA_HEADS_UP: f64 = 0.75;
type HarnessWindow = (&'static str, bool, f64, bool, Option<f64>, HarnessRollup);
fn annotate_window(wkey: &str, w: &mut Value, at: f64) {
    if w["resets_at"].as_f64().is_some_and(|r| r > 0.0 && r <= at) {
        w["utilization"] = json!(0.0);
        w["stale"] = json!(true);
    }
    if let Some(used) = w["utilization"].as_f64() {
        let span = window_span_sec(wkey, w);
        w["tone"] = json!(tone_hi(used, 0.8, 0.9));
        w["span_sec"] = json!(span as u64);
        w["projection"] =
            burn_projection(used, w["resets_at"].as_f64().unwrap_or(0.0), span, at).unwrap_or(Value::Null);
    }
}
fn model_matches_window(model: &str, wkey: &str, w: &Value) -> bool {
    let m = model.to_ascii_lowercase();
    let tag = format!(
        "{} {} {}",
        wkey.to_ascii_lowercase(),
        w["group"].as_str().unwrap_or("").to_ascii_lowercase(),
        w["label"].as_str().unwrap_or("").to_ascii_lowercase()
    );
    if tag.contains("gemini") {
        return m.contains("gemini")
            || (!m.contains("opus")
                && !m.contains("sonnet")
                && !m.contains("haiku")
                && !m.contains("fable")
                && !m.contains("gpt"));
    }
    if tag.contains("3p") {
        return !m.contains("gemini");
    }
    if tag.contains("opus") {
        return m.contains("opus") || m.contains("fable");
    }
    if tag.contains("sonnet") {
        return m.contains("sonnet");
    }
    true
}
impl Usage {
    pub fn new(state: &Path, events: Option<Arc<EventLog>>) -> Usage {
        let path = state.join("usage.json");
        let mut v = read_json(&path).filter(Value::is_object).unwrap_or_else(|| json!({}));
        Usage::migrate(&mut v);
        let data: UsageDoc = serde_json::from_value(v).unwrap_or_default();
        let mut caches = BTreeMap::new();
        caches.insert(agy::KIND, Mutex::new(HarnessCache::agy(state.join("agy-usage-cache.json"))));
        caches.insert(CODEX_KIND, Mutex::new(HarnessCache::codex(state.join("codex-usage-cache.json"))));
        caches.insert(vibe::KIND, Mutex::new(HarnessCache::vibe(state.join("vibe-usage-cache.json"))));
        Usage {
            path,
            log: state.join("rate-limits.jsonl"),
            events,
            data: Mutex::new(data),
            primary: OnceLock::new(),
            active: OnceLock::new(),
            titles: Mutex::new(HashMap::new()),
            pollers: Mutex::new(Vec::new()),
            wake: Arc::new(Notify::new()),
            caches,
        }
    }
    pub fn evict_idle(&self) {
        for cache in self.caches.values() {
            cache.lock().unwrap().evict_idle();
        }
    }
    fn migrate(d: &mut Value) {
        if d["by_harness"].is_object() {
            return;
        }
        let key = if d["source"] == agy::KIND { agy::KIND } else { harness::KIND };
        let mut h = Map::new();
        let m = d.as_object_mut().expect("usage.json is an object");
        for k in ["windows", "status", "updated", "source", "history", "warned"] {
            if let Some(v) = m.shift_remove(k) {
                h.insert(k.into(), v);
            }
        }
        let read = h.get("windows").and_then(Value::as_object).is_some_and(|w| !w.is_empty());
        d["by_harness"] = if read { json!({key: h}) } else { json!({}) };
    }
    pub fn set_primary(&self, key: &str) {
        let _ = self.primary.set(key.into());
    }
    pub fn configure(&self, cfg: UsageConfig) {
        let _ = self.active.set(cfg.active_harnesses);
        if !cfg.custom_titles.is_empty() {
            let mut titles = self.titles.lock().unwrap();
            for (k, v) in cfg.custom_titles {
                titles.insert(k, v);
            }
        }
        let mut pollers = self.pollers.lock().unwrap();
        pollers.retain(|p| !matches!(p.as_ref(), QuotaPoller::Command(_)));
        for spec in cfg.commands {
            pollers.push(Arc::new(QuotaPoller::Command(Arc::new(CommandUsageRunner::new(spec)))));
        }
    }
    pub fn is_harness_active(&self, key: &str) -> bool {
        match self.active.get() {
            Some(list) => list.iter().any(|k| k == key),
            None => true,
        }
    }
    pub fn has_command(&self, key: &str) -> bool {
        self.pollers.lock().unwrap().iter().any(|p| matches!(p.as_ref(), QuotaPoller::Command(r) if r.spec.key == key))
    }
    fn display_title(&self, key: &str, h: &HarnessUsage) -> String {
        if let Some(t) = h.title.as_deref().filter(|s| !s.is_empty()) {
            return t.to_string();
        }
        if let Some(t) = self.titles.lock().unwrap().get(key) {
            return t.clone();
        }
        harness_title(key)
    }
    pub fn enable_agy(&self, cfg: QuotaPoll) {
        let mut pollers = self.pollers.lock().unwrap();
        if pollers.iter().any(|p| matches!(p.as_ref(), QuotaPoller::Agy { .. })) {
            return;
        }
        pollers.push(Arc::new(QuotaPoller::Agy {
            poll: cfg,
            last: tokio::sync::Mutex::new(0.0),
            dirty: AtomicBool::new(true),
        }));
    }
    pub fn enable_vibe(&self, cfg: VibeQuotaPoll) {
        let mut pollers = self.pollers.lock().unwrap();
        if pollers.iter().any(|p| matches!(p.as_ref(), QuotaPoller::Vibe { .. })) {
            return;
        }
        pollers.push(Arc::new(QuotaPoller::Vibe {
            poll: cfg,
            last: tokio::sync::Mutex::new(0.0),
            dirty: AtomicBool::new(true),
        }));
    }
    pub fn nudge(&self) {
        let pollers = self.pollers.lock().unwrap();
        if pollers.is_empty() {
            return;
        }
        for p in pollers.iter() {
            p.mark_dirty();
        }
        self.wake.notify_one();
    }
    pub async fn refresh_agy(&self, min_age: f64) -> Result<bool, String> {
        let poller =
            self.pollers.lock().unwrap().iter().find(|p| matches!(p.as_ref(), QuotaPoller::Agy { .. })).cloned();
        let Some(p) = poller else { return Ok(false) };
        let Some((windows, status)) = p.fetch_agy_if_due(min_age).await? else { return Ok(false) };
        self.set_windows(agy::KIND, windows, &status, agy::KIND);
        Ok(true)
    }
    pub async fn refresh_vibe(&self, min_age: f64) -> Result<bool, String> {
        let poller =
            self.pollers.lock().unwrap().iter().find(|p| matches!(p.as_ref(), QuotaPoller::Vibe { .. })).cloned();
        let Some(p) = poller else { return Ok(false) };
        let Some((windows, status, summary)) = p.fetch_vibe_if_due(min_age).await? else { return Ok(false) };
        self.record_windows(vibe::KIND, windows, vibe::KIND, &status, vibe::KIND, |h| {
            h.pool_summary = Some(summary);
        });
        Ok(true)
    }
    async fn poll_one(&self, p: &QuotaPoller, min_age: f64, only_dirty: bool, force: bool) {
        match p {
            QuotaPoller::Agy { dirty, .. } => {
                if only_dirty && !dirty.load(Ordering::Acquire) {
                    return;
                }
                match p.fetch_agy_if_due(min_age).await {
                    Ok(Some((w, st))) => self.set_windows(agy::KIND, w, &st, agy::KIND),
                    Ok(None) => {}
                    Err(e) => eprintln!("seimei: usage: {e}"),
                }
            }
            QuotaPoller::Vibe { dirty, .. } => {
                if only_dirty && !dirty.load(Ordering::Acquire) {
                    return;
                }
                match p.fetch_vibe_if_due(min_age).await {
                    Ok(Some((w, st, summary))) => {
                        self.record_windows(vibe::KIND, w, vibe::KIND, &st, vibe::KIND, |h| {
                            h.pool_summary = Some(summary);
                        })
                    }
                    Ok(None) => {}
                    Err(e) => eprintln!("seimei: usage: {e}"),
                }
            }
            QuotaPoller::Command(r) => match r.fetch_if_due(force).await {
                Ok(Some(cu)) => self.set_command_usage(p.key(), cu),
                Ok(None) => {}
                Err(e) => {
                    eprintln!("seimei: usage ({}): {e}", p.key());
                    self.set_command_error(p.key(), &e);
                }
            },
        }
    }
    pub async fn refresh_commands(&self, force: bool) {
        let pollers: Vec<Arc<QuotaPoller>> = self
            .pollers
            .lock()
            .unwrap()
            .iter()
            .filter(|p| matches!(p.as_ref(), QuotaPoller::Command(_)))
            .cloned()
            .collect();
        if pollers.is_empty() {
            return;
        }
        futures_util::future::join_all(
            pollers.iter().map(|p| async move { self.poll_one(p, 0.0, false, force).await }),
        )
        .await;
    }
    pub fn set_command_usage(&self, key: &str, cu: CommandUsage) {
        let win_obj = |w: &CommandWindow, idx: usize, include_key: bool| -> Value {
            let mut obj = Map::new();
            if include_key {
                obj.insert("key".into(), json!(w.key));
            }
            obj.insert("label".into(), json!(w.name));
            obj.insert("utilization".into(), json!(w.utilization));
            if let Some(r) = w.resets_at {
                obj.insert("resets_at".into(), json!(r));
            }
            if let Some(d) = &w.detail {
                obj.insert("detail".into(), json!(d));
            }
            if let Some(g) = &w.group {
                obj.insert("group".into(), json!(g));
            }
            obj.insert("order".into(), json!(idx));
            Value::Object(obj)
        };
        let windows: Map<String, Value> =
            cu.windows.iter().enumerate().map(|(i, w)| (w.key.clone(), win_obj(w, i, false))).collect();
        let accounts: Vec<Value> = cu
            .accounts
            .iter()
            .map(|acct| {
                let mut a = Map::new();
                a.insert("name".into(), json!(acct.name));
                if let Some(d) = &acct.detail {
                    a.insert("detail".into(), json!(d));
                }
                a.insert(
                    "windows".into(),
                    Value::Array(acct.windows.iter().enumerate().map(|(i, w)| win_obj(w, i, true)).collect()),
                );
                Value::Object(a)
            })
            .collect();
        if let Some(label) = &cu.label {
            self.titles.lock().unwrap().insert(key.to_string(), label.clone());
        }
        self.record_windows(key, windows, "command", "allowed", "command", |h| {
            if let Some(label) = cu.label {
                h.title = Some(label);
            }
            h.accounts = accounts;
            h.error = None;
            h.error_at = None;
        });
    }
    pub fn set_command_error(&self, key: &str, err: &str) {
        let mut d = self.data.lock().unwrap();
        let h = Usage::entry(&mut d, key);
        h.source = json!("command");
        h.error = Some(err.to_string());
        h.error_at = Some(now());
        self.flush_locked(d);
    }
    pub async fn poll_loop(self: Arc<Self>) {
        let pollers = self.pollers.lock().unwrap().clone();
        if pollers.is_empty() {
            return;
        }
        let tick = pollers.iter().map(|p| p.min_tick()).min().unwrap_or(AGY_POLL);
        let run_all = |this: Arc<Self>, pollers: Vec<Arc<QuotaPoller>>, only_dirty: bool, min_age: f64| async move {
            futures_util::future::join_all(pollers.iter().map(|p| {
                let this = this.clone();
                let p = p.clone();
                async move { this.poll_one(&p, min_age, only_dirty, false).await }
            }))
            .await;
        };
        run_all(self.clone(), pollers.clone(), false, 0.0).await;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(tick) => run_all(self.clone(), pollers.clone(), true, AGY_MIN_GAP).await,
                _ = self.wake.notified() => run_all(self.clone(), pollers.clone(), false, AGY_MIN_GAP).await,
            }
        }
    }
    fn roll(d: &mut UsageDoc) {
        if d.today["date"] != today() {
            d.today = json!({"date": today(), "sessions": {}});
        }
    }
    fn entry<'a>(d: &'a mut UsageDoc, key: &str) -> &'a mut HarnessUsage {
        d.by_harness.entry(key.to_string()).or_default()
    }
    fn main_key(&self, d: &UsageDoc) -> Option<String> {
        let has_data = |h: &HarnessUsage| !h.windows.is_empty() || !h.accounts.is_empty();
        let primary = self.primary.get().map_or(harness::KIND, String::as_str);
        if self.is_harness_active(primary) && d.by_harness.get(primary).is_some_and(has_data) {
            return Some(primary.into());
        }
        if let Some(active) = self.active.get() {
            if let Some(k) = active.iter().find(|k| d.by_harness.get(k.as_str()).is_some_and(has_data)) {
                return Some(k.clone());
            }
            return active.iter().find(|k| self.has_command(k)).cloned();
        }
        d.by_harness
            .iter()
            .filter(|(_, h)| has_data(h))
            .max_by(|a, b| a.1.updated.unwrap_or(0.0).total_cmp(&b.1.updated.unwrap_or(0.0)))
            .map(|(k, _)| k.clone())
    }
    fn snap(&self, d: &mut UsageDoc) -> Value {
        Usage::roll(d);
        let at = now();
        let main = self.main_key(d);
        let primary = self.primary.get().map_or(harness::KIND, String::as_str);
        let keys: Vec<String> = if let Some(active) = self.active.get() {
            active.clone()
        } else {
            let mut ks: Vec<String> = main.iter().cloned().collect();
            ks.extend(d.by_harness.keys().filter(|k| main.as_ref() != Some(*k)).cloned());
            ks
        };
        let mut by = Map::new();
        for k in keys {
            let Some(h) = d.by_harness.get(&k) else { continue };
            let mut windows = h.windows.clone();
            let (has_windows, has_accounts) = (!windows.is_empty(), !h.accounts.is_empty());
            let has_error = h.error.as_deref().is_some_and(|e| !e.is_empty());
            let is_cmd = self.has_command(&k);
            if !has_windows && !has_accounts && !has_error && !is_cmd {
                continue;
            }
            if self.active.get().is_none() && k != primary && main.as_deref() != Some(k.as_str()) && has_windows {
                let all_expired = windows.values().all(|w| w["resets_at"].as_f64().is_some_and(|r| r > 0.0 && r <= at));
                if all_expired && !h.updated.is_some_and(|u| u > at - 86400.0) {
                    continue;
                }
            }
            for (wkey, w) in windows.iter_mut() {
                annotate_window(wkey, w, at);
            }
            let pools = group_quota_pools(&windows);
            let accounts: Vec<Value> = h
                .accounts
                .iter()
                .cloned()
                .map(|mut acct| {
                    if let Some(awins) = acct["windows"].as_array_mut() {
                        for w in awins.iter_mut() {
                            let wkey = w["key"].as_str().unwrap_or("").to_string();
                            annotate_window(&wkey, w, at);
                        }
                    }
                    acct
                })
                .collect();
            let has_wk = windows.get("seven_day").and_then(|w| w["resets_at"].as_f64()).is_some_and(|r| r > 0.0);
            let source = if is_cmd && h.source.is_null() { json!("command") } else { h.source.clone() };
            let mut entry = json!({
                "title": self.display_title(&k, h), "source": source, "windows": windows, "status": h.status,
                "updated": h.updated.map_or(Value::Null, |u| json!(u)), "pools": pools, "week_label": week_label(has_wk),
                "accounts": accounts, "error": if has_error { h.error.clone() } else { None }, "error_at": if has_error { h.error_at } else { None },
            });
            if let Some(ps) = &h.pool_summary {
                entry["pool_summary"] = ps.clone();
            }
            by.insert(k, entry);
        }
        let order: Vec<String> = self.active.get().cloned().unwrap_or_else(|| by.keys().cloned().collect());
        let top = main
            .as_ref()
            .and_then(|k| by.get(k))
            .cloned()
            .unwrap_or_else(|| json!({"windows": {}, "pools": [], "week_label": "7 days"}));
        json!({"type": "usage", "harness": main, "order": order, "source": top["source"], "windows": top["windows"], "pools": top["pools"], "accounts": top.get("accounts").cloned().unwrap_or(Value::Null), "error": top.get("error").cloned().unwrap_or(Value::Null), "week_label": top["week_label"], "status": top["status"], "updated": top["updated"], "by_harness": by, "today": d.today})
    }
    pub fn snapshot(&self) -> Value {
        self.snap(&mut self.data.lock().unwrap())
    }
    pub fn week_resets(&self) -> Option<f64> {
        self.week_resets_for(harness::KIND)
    }
    pub fn week_resets_for(&self, key: &str) -> Option<f64> {
        let d = self.data.lock().unwrap();
        d.by_harness.get(key)?.windows.get("seven_day")?["resets_at"].as_f64().filter(|&r| r > 0.0)
    }
    pub fn week_utilization_for(&self, key: &str) -> Option<f64> {
        let d = self.data.lock().unwrap();
        let w = d.by_harness.get(key)?.windows.get("seven_day")?;
        let util = w["utilization"].as_f64()?;
        if w["resets_at"].as_f64().is_some_and(|r| r > 0.0 && r <= now()) {
            return Some(0.0);
        }
        Some(util)
    }
    pub fn quota_heads_up(&self, harness_key: &str, model: &str) -> Option<String> {
        self.quota_heads_up_at(harness_key, model, now())
    }
    pub fn quota_heads_up_at(&self, harness_key: &str, model: &str, at: f64) -> Option<String> {
        let d = self.data.lock().unwrap();
        let windows = &d.by_harness.get(harness_key)?.windows;
        let mut hits = vec![];
        for (wkey, w) in windows {
            let Some(used) = w["utilization"].as_f64() else { continue };
            if used < QUOTA_HEADS_UP {
                continue;
            }
            let resets = w["resets_at"].as_f64().filter(|&r| r > 0.0);
            if resets.is_some_and(|r| r <= at) || !model_matches_window(model, wkey, w) {
                continue;
            }
            let label = window_label(wkey, w);
            let reset_part = resets.map_or_else(String::new, |r| format!(" (resets {})", local_time(r, "%a %H:%M")));
            hits.push(format!("{label} window {}% used{reset_part}", pct(used)));
        }
        if hits.is_empty() { None } else { Some(format!("Quota heads-up: {}.", hits.join(", "))) }
    }
    pub fn extra_sessions(&self, agy_root: &Path, codex_root: &Path, vibe_roots: &[PathBuf]) -> HashMap<String, Spend> {
        let mut out: HashMap<String, Spend> = HashMap::new();
        for (key, root) in [(agy::KIND, agy_root), (CODEX_KIND, codex_root)] {
            if let Some(cache) = self.caches.get(key) {
                for (sid, s) in cache.lock().unwrap().all_sessions(root) {
                    out.entry(sid).or_default().merge(&s);
                }
            }
        }
        if !vibe_roots.is_empty()
            && let Some(cache) = self.caches.get(vibe::KIND)
        {
            for (sid, s) in cache.lock().unwrap().all_sessions_many(vibe_roots) {
                out.entry(sid).or_default().merge(&s);
            }
        }
        out
    }
    fn flush_locked(&self, mut d: std::sync::MutexGuard<'_, UsageDoc>) {
        let snap = self.events.as_ref().map(|_| self.snap(&mut d));
        let copy = d.clone();
        drop(d);
        save_json(&self.path, &copy);
        if let (Some(ev), Some(s)) = (&self.events, snap) {
            ev.flash(s);
        }
    }
    fn log_line(&self, line: &Value) {
        if let Err(e) = append_line(&self.log, &line.to_string()) {
            eprintln!("seimei: usage: {}: {e}", self.log.display());
        }
    }
    fn warn_label(d: &UsageDoc, key: &str, label: String) -> String {
        if d.by_harness.keys().any(|k| k != key) { format!("{} {label}", harness_title(key)) } else { label }
    }
    fn note_windows(&self, d: &mut UsageDoc, key: &str, windows: &Map<String, Value>) {
        for (wkey, w) in windows {
            let Some(used) = w["utilization"].as_f64() else { continue };
            let resets = w["resets_at"].as_f64().filter(|&r| r > 0.0);
            if let Some(r) = resets.filter(|_| wkey == "five_hour") {
                peak(&mut Usage::entry(d, key).history, r, used);
            }
            let label = Usage::warn_label(d, key, window_label(wkey, w));
            self.warn(d, key, wkey, &label, used, resets);
        }
    }
    fn record_windows(
        &self,
        key: &str,
        windows: Map<String, Value>,
        source: &str,
        status: &str,
        from: &str,
        extra: impl FnOnce(&mut HarnessUsage),
    ) {
        let line = json!({"t": (now() * 10.0).round() / 10.0, "from": from, "harness": key, "status": status, "windows": windows});
        self.log_line(&line);
        let mut d = self.data.lock().unwrap();
        self.note_windows(&mut d, key, &windows);
        let h = Usage::entry(&mut d, key);
        h.windows = windows;
        extra(h);
        h.source = json!(source);
        h.status = json!(status);
        h.updated = Some(now());
        self.flush_locked(d);
    }
    pub fn set_windows(&self, key: &str, windows: Map<String, Value>, status: &str, from: &str) {
        self.record_windows(key, windows, key, status, from, |_| {});
    }
    pub fn limit(&self, raw: &Value, key: &str, from: &str, session: &str) {
        let line =
            json!({"t": (now() * 10.0).round() / 10.0, "from": from, "harness": key, "session": session, "info": raw});
        self.log_line(&line);
        let mut d = self.data.lock().unwrap();
        let mut windows = raw["unifiedWindows"].as_object().cloned().unwrap_or_default();
        if windows.is_empty()
            && let Some(kind) = raw["rateLimitType"].as_str().filter(|k| !k.is_empty())
            && !raw["utilization"].is_null()
        {
            windows.insert(kind.into(), json!({"utilization": raw["utilization"], "resetsAt": raw["resetsAt"]}));
        }
        for (wkey, w) in windows {
            let Some(used) = w["utilization"].as_f64() else { continue };
            let resets = w["resetsAt"].as_f64();
            {
                let h = Usage::entry(&mut d, key);
                h.windows.insert(wkey.clone(), json!({"utilization": w["utilization"], "resets_at": w["resetsAt"]}));
                if let Some(r) = resets.filter(|_| wkey == "five_hour") {
                    peak(&mut h.history, r, used);
                }
            }
            let label = Usage::warn_label(&d, key, name(&wkey));
            self.warn(&mut d, key, &wkey, &label, used, resets);
        }
        let h = Usage::entry(&mut d, key);
        h.source = Value::Null;
        h.status = raw["status"].clone();
        h.updated = Some(now());
        self.flush_locked(d);
    }
    fn warn(&self, d: &mut UsageDoc, key: &str, wkey: &str, label: &str, used: f64, resets: Option<f64>) {
        let h = Usage::entry(d, key);
        let mut warned = h.warned.get(wkey).cloned().unwrap_or_default();
        if warned.resets_at != resets {
            warned = Warned { resets_at: resets, at: Vec::new() };
        }
        let new: Vec<f64> = WARN_AT.iter().copied().filter(|&l| used >= l && !warned.at.contains(&l)).collect();
        if !new.is_empty() {
            warned.at.extend(new.iter().copied());
            let when = resets.map_or_else(|| "later".into(), |r| local_time(r, "%H:%M"));
            let text = format!("{label} {:.0}% used, resets {when}.", used * 100.0);
            let clock = resets.map_or_else(|| json!([]), |r| json!([[r, when]]));
            if let Some(ev) = &self.events {
                let _ = ev.add(json!({"type": "system", "level": "warn", "text": text, "clock": clock}));
            }
        }
        h.warned.insert(wkey.to_string(), warned);
    }
    pub fn turn(&self, label: &str, key: &str, session: &str, model_usage: Option<&Value>, fresh: bool) {
        let Some(models) = model_usage.and_then(Value::as_object).filter(|m| !m.is_empty()) else { return };
        let fields = [
            ("input", "inputTokens"),
            ("output", "outputTokens"),
            ("cache_read", "cacheReadInputTokens"),
            ("cache_write", "cacheCreationInputTokens"),
        ];
        let totals: Map<String, Value> = fields
            .iter()
            .map(|(k, f)| (k.to_string(), json!(models.values().map(|m| m[f].as_i64().unwrap_or(0)).sum::<i64>())))
            .collect();
        let mut d = self.data.lock().unwrap();
        let base = d.seen.shift_remove(session).or(fresh.then(|| json!({})));
        d.seen.insert(session.into(), Value::Object(totals.clone()));
        cap_map(&mut d.seen, 300);
        let Some(base) = base else {
            let copy = d.clone();
            drop(d);
            save_json(&self.path, &copy);
            return;
        };
        let mut turn: Vec<(String, i64)> =
            totals.iter().map(|(k, v)| (k.clone(), v.as_i64().unwrap_or(0) - base[k].as_i64().unwrap_or(0))).collect();
        if turn.iter().any(|t| t.1 < 0) {
            turn = totals.iter().map(|(k, v)| (k.clone(), v.as_i64().unwrap_or(0))).collect();
        }
        Usage::roll(&mut d);
        let slot = {
            let sessions = d.today["sessions"].as_object().expect("today.sessions is an object");
            session_slot(sessions, label, key)
        };
        let s = &mut d.today["sessions"][&slot];
        if !s.is_object() {
            *s = json!({"turns": 0, "input": 0, "output": 0, "cache_read": 0, "cache_write": 0});
        }
        if slot != label {
            s["label"] = json!(label);
        }
        s["harness"] = json!(key);
        s["turns"] = json!(s["turns"].as_i64().unwrap_or(0) + 1);
        for (k, v) in turn {
            s[&k] = json!(s[&k].as_i64().unwrap_or(0) + v);
        }
        self.flush_locked(d);
    }
    pub fn on_session_resume(&self, harness: &str, session: &str) {
        if harness == agy::KIND {
            self.seed_agy_cache(None, session);
        }
    }
    pub fn check_prompt_cache(&self, harness: &str, session: &str) -> Vec<String> {
        if harness == agy::KIND { self.check_agy_cache(None, session) } else { vec![] }
    }
    pub fn seed_agy_cache(&self, root: Option<&Path>, session: &str) {
        if session.is_empty() || self.data.lock().unwrap().agy_cache.contains_key(session) {
            return;
        }
        let steps = agy::read_step_usage(root, session, None);
        let Some(last) = steps.last().cloned() else { return };
        let mut prior_totals = vec![];
        let mut prev_total = 0u64;
        for s in &steps {
            let total = s.input_tokens + s.cache_read_tokens;
            push_agy_prior(&mut prior_totals, prev_total, total);
            if total > 0 {
                prev_total = total;
            }
        }
        let mut d = self.data.lock().unwrap();
        if d.agy_cache.contains_key(session) {
            return;
        }
        d.agy_cache.insert(session.into(), AgyCacheState { step: last, prior_totals });
        cap_btree(&mut d.agy_cache, 300);
        let copy = d.clone();
        drop(d);
        save_json(&self.path, &copy);
    }
    pub fn check_agy_cache(&self, root: Option<&Path>, session: &str) -> Vec<String> {
        if session.is_empty() {
            return vec![];
        }
        let prev_state: Option<AgyCacheState> = self.data.lock().unwrap().agy_cache.get(session).cloned();
        let after = prev_state.as_ref().map(|p| p.step.step_index);
        let steps = agy::read_step_usage(root, session, after);
        if steps.is_empty() {
            return vec![];
        }
        let mut prior_totals = prev_state.as_ref().map(|p| p.prior_totals.clone()).unwrap_or_default();
        if let Some(p) = prev_state.as_ref() {
            let pt = p.step.input_tokens + p.step.cache_read_tokens;
            if pt > 0 && prior_totals.last().copied() != Some(pt) {
                push_agy_prior(&mut prior_totals, 0, pt);
            }
        }
        let mut notices = vec![];
        for (i, cur) in steps.iter().enumerate() {
            let p = if i == 0 { prev_state.as_ref().map(|s| &s.step) } else { Some(&steps[i - 1]) };
            if let Some(p) = p
                && let Some(msg) = agy::cache_invalidation_notice(p, cur, steps.get(i + 1), &prior_totals)
            {
                notices.push(msg);
            }
            let prev_total = p.map_or(0, |s| s.input_tokens + s.cache_read_tokens);
            push_agy_prior(&mut prior_totals, prev_total, cur.input_tokens + cur.cache_read_tokens);
        }
        if let Some(last) = steps.last().cloned() {
            let mut d = self.data.lock().unwrap();
            d.agy_cache.insert(session.into(), AgyCacheState { step: last, prior_totals });
            cap_btree(&mut d.agy_cache, 300);
            save_json(&self.path, &*d);
        }
        notices
    }
    fn harness_week_window(&self, key: &str, at: f64) -> (f64, bool, Option<f64>) {
        let resets = self.week_resets_for(key).filter(|&r| r > at);
        let util = self.week_utilization_for(key);
        match resets {
            Some(r) => (r - WEEK, true, util),
            None => (at - WEEK, false, None),
        }
    }
    fn harness_rollups(
        &self,
        cost: &Cost,
        agy_root: &Path,
        codex_root: &Path,
        vibe_roots: &[PathBuf],
        at: f64,
        day: f64,
    ) -> Vec<HarnessWindow> {
        let keys: Vec<&'static str> = match self.active.get() {
            Some(active) => active.iter().filter_map(|k| PROVIDERS.iter().find(|p| p.0 == k).map(|p| p.0)).collect(),
            None => PROVIDERS.iter().map(|p| p.0).collect(),
        };
        keys.into_iter()
            .map(|key| {
                let (_, explicit_ttl, cache) = PROVIDERS.iter().find(|p| p.0 == key).unwrap();
                let (week, has_wk, wk_util) = self.harness_week_window(key, at);
                let rollup = match *cache {
                    None => {
                        cost.refresh();
                        cost.rollup(day, week)
                    }
                    Some(agy::KIND) => self
                        .caches
                        .get(agy::KIND)
                        .map(|c| c.lock().unwrap().rollup(agy_root, day, week))
                        .unwrap_or_default(),
                    Some(vibe::KIND) => {
                        if vibe_roots.is_empty() {
                            HarnessRollup::default()
                        } else {
                            self.caches
                                .get(vibe::KIND)
                                .map(|c| c.lock().unwrap().rollup_many(vibe_roots, day, week))
                                .unwrap_or_default()
                        }
                    }
                    Some(_) => {
                        if codex_root.as_os_str().is_empty() {
                            HarnessRollup::default()
                        } else {
                            self.caches
                                .get(CODEX_KIND)
                                .map(|c| c.lock().unwrap().rollup(codex_root, day, week))
                                .unwrap_or_default()
                        }
                    }
                };
                (key, *explicit_ttl, week, has_wk, wk_util, rollup)
            })
            .collect()
    }
    pub fn today(&self, cost: &Cost, agy_root: &Path, own: &Own) -> Value {
        self.today_enriched(cost, agy_root, Path::new(""), &[], own, &HashMap::new())
    }
    pub fn today_enriched(
        &self,
        cost: &Cost,
        agy_root: &Path,
        codex_root: &Path,
        vibe_roots: &[PathBuf],
        own: &Own,
        meta: &HashMap<String, SessionMeta>,
    ) -> Value {
        self.today_enriched_with(cost, agy_root, codex_root, vibe_roots, own, |_| meta.clone())
    }
    pub fn today_enriched_with(
        &self,
        cost: &Cost,
        agy_root: &Path,
        codex_root: &Path,
        vibe_roots: &[PathBuf],
        own: &Own,
        meta_for: impl FnOnce(&HashSet<String>) -> HashMap<String, SessionMeta>,
    ) -> Value {
        let at = now();
        let day = crate::cost::day_start(at);
        let rollups = self.harness_rollups(cost, agy_root, codex_root, vibe_roots, at, day);
        let mut wanted = HashSet::new();
        for h in &rollups {
            for s in h.5.sessions_day.iter().chain(h.5.sessions_week.iter()) {
                wanted.insert(s.sid.clone());
            }
        }
        let meta = &meta_for(&wanted);
        let mut rows = vec![];
        for (key, _, _, _, _, rollup) in &rollups {
            let agy = (*key == agy::KIND).then_some(agy_root);
            push_summary_rows(key, &rollup.sessions_day, own, agy, &mut rows);
        }
        self.collect_other_today(&mut rows);
        rows.sort_by_key(|r| std::cmp::Reverse(r.spend.output));
        let main = self.main_key(&self.data.lock().unwrap());
        let mut harnesses = Map::new();
        if let Some(m) = main.as_ref().filter(|m| rows.iter().any(|r| &r.harness == *m)) {
            harnesses.insert(m.clone(), Value::Null);
        }
        for r in &rows {
            let h = harnesses.entry(r.harness.clone()).or_insert(Value::Null);
            if h.is_null() {
                *h = json!({"title": harness_title(&r.harness), "sessions": 0, "usd": null, "calls": 0, "input": 0, "output": 0, "cache_read": 0, "cache_write": 0});
            }
            let bump = |h: &mut Value, k: &str, by: u64| h[k] = json!(h[k].as_u64().unwrap_or(0) + by);
            bump(h, "sessions", 1);
            bump(h, "calls", r.spend.calls);
            bump(h, "input", r.spend.input);
            bump(h, "output", r.spend.output);
            bump(h, "cache_read", r.spend.cache_read);
            bump(h, "cache_write", r.spend.cache_write);
            if let Some(u) = r.usd {
                h["usd"] = json!(((h["usd"].as_f64().unwrap_or(0.0) + u) * 100.0).round() / 100.0);
            }
        }
        let mut by_harness = Map::new();
        for (key, _, week, has_wk, wk_util, rollup) in &rollups {
            if !rollup.has_data() {
                continue;
            }
            let wk_usd: f64 = rollup.week_models.values().map(|s| s.usd).sum();
            let proj_full = projected_full_week(wk_usd, *wk_util);
            let agy = (*key == agy::KIND).then_some(agy_root);
            let wlabel = week_label(*has_wk);
            let (day_rows, day_split) = enrich_sessions(key, &rollup.sessions_day, own, agy, meta, proj_full, "today");
            let (week_rows, week_split) =
                enrich_sessions(key, &rollup.sessions_week, own, agy, meta, proj_full, &wlabel.to_lowercase());
            by_harness.insert((*key).into(), json!({"title": harness_title(key), "day_start": day, "week_start": week, "has_weekly_quota": has_wk, "week_label": wlabel, "day": day_rows, "week": week_rows, "day_split": day_split, "week_split": week_split}));
        }
        let sessions: Vec<Value> = rows.iter().map(Row::json).collect();
        let order: Vec<String> = self.active.get().cloned().unwrap_or_else(|| by_harness.keys().cloned().collect());
        json!({"type": "usage_today", "day_start": day, "order": order, "harnesses": harnesses, "sessions": sessions, "by_harness": by_harness})
    }
    pub fn cost_all(
        &self,
        cost: &Cost,
        agy_root: &Path,
        codex_root: &Path,
        vibe_roots: &[PathBuf],
        own: &Own,
    ) -> Value {
        let at = now();
        let day = crate::cost::day_start(at);
        let rollups = self.harness_rollups(cost, agy_root, codex_root, vibe_roots, at, day);
        let mut doc = if let Some((_, _, week, has_wk, _, rollup)) = rollups.iter().find(|h| h.0 == harness::KIND) {
            cost.summary_from(rollup, day, *week, *has_wk)
        } else {
            json!({"harness": null, "day_start": day, "all": {"usd": 0.0, "messages": 0, "input": 0, "output": 0, "cache_read": 0, "cache_write": 0}})
        };
        let mut by_harness = Map::new();
        for (key, explicit_ttl, week, has_wk, wk_util, rollup) in &rollups {
            if !rollup.has_data() {
                continue;
            }
            let agy = (*key == agy::KIND).then_some(agy_root);
            by_harness.insert(
                (*key).into(),
                rollup_cost_json(key, *explicit_ttl, *week, *has_wk, *wk_util, rollup, day, own, agy),
            );
        }
        let order: Vec<String> = self.active.get().cloned().unwrap_or_else(|| by_harness.keys().cloned().collect());
        doc["order"] = json!(order);
        doc["by_harness"] = Value::Object(by_harness);
        doc
    }
    fn today_rows(&self, cost: &Cost, agy_root: &Path, own: &Own) -> Vec<Row> {
        let day = crate::cost::day_start(now());
        let mut rows = vec![];
        if self.is_harness_active(harness::KIND) {
            cost.refresh();
            push_summary_rows(harness::KIND, &cost.rollup(day, day).sessions_day, own, None, &mut rows);
        }
        if self.is_harness_active(agy::KIND)
            && let Some(cache) = self.caches.get(agy::KIND)
        {
            push_summary_rows(
                agy::KIND,
                &cache.lock().unwrap().rollup(agy_root, day, day).sessions_day,
                own,
                Some(agy_root),
                &mut rows,
            );
        }
        let vibe_roots = crate::usage_cache::default_vibe_roots();
        if self.is_harness_active(vibe::KIND)
            && !vibe_roots.is_empty()
            && let Some(cache) = self.caches.get(vibe::KIND)
        {
            push_summary_rows(
                vibe::KIND,
                &cache.lock().unwrap().rollup_many(&vibe_roots, day, day).sessions_day,
                own,
                None,
                &mut rows,
            );
        }
        self.collect_other_today(&mut rows);
        rows.sort_by_key(|r| std::cmp::Reverse(r.spend.output));
        rows
    }
    fn collect_other_today(&self, rows: &mut Vec<Row>) {
        let today = self.snapshot()["today"]["sessions"].clone();
        for (slot, t) in today.as_object().into_iter().flatten() {
            let key = entry_harness(t);
            if !self.is_harness_active(key)
                || key == harness::KIND
                || key == agy::KIND
                || rows.iter().any(|r| r.harness == key)
            {
                continue;
            }
            let n = |k: &str| t[k].as_u64().unwrap_or(0);
            let spend = Spend {
                calls: n("turns"),
                input: n("input"),
                output: n("output"),
                cache_read: n("cache_read"),
                cache_write: n("cache_write"),
                ..Spend::default()
            };
            let (name, who) = owner(entry_label(slot, t));
            rows.push(Row { harness: key.into(), id: String::new(), name, who, usd: None, spend });
        }
    }
    pub fn report(&self, cost: Option<&Cost>, own: &Own) -> String {
        let snap = self.snapshot();
        let by = snap["by_harness"].as_object().cloned().unwrap_or_default();
        let several = by.len() > 1;
        let mut lines = vec![];
        for (key, h) in &by {
            let title =
                h["title"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| harness_title(key));
            if several {
                lines.push(format!("{title} quota:"));
            }
            if let Some(err) = h["error"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("Error: {err}"));
            }
            for (wkey, w) in h["windows"].as_object().into_iter().flatten() {
                let label = window_label(wkey, w);
                let stale = if w["stale"] == true { " (reset since the last reading)" } else { "" };
                let used = pct(w["utilization"].as_f64().unwrap_or(0.0));
                let reset_part = w["resets_at"]
                    .as_f64()
                    .filter(|&r| r > 0.0)
                    .map_or_else(String::new, |r| format!(", resets {}", local_time(r, "%a %H:%M")));
                let detail_part =
                    w["detail"].as_str().filter(|s| !s.is_empty()).map_or_else(String::new, |d| format!(" ({d})"));
                lines.push(format!("{label} window: {used}% used{reset_part}{detail_part}{stale}"));
            }
            for acct in h["accounts"].as_array().into_iter().flatten() {
                let aname = acct["name"].as_str().unwrap_or("account");
                let parts: Vec<String> = acct["windows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|w| {
                        let wlabel = w["label"].as_str().unwrap_or("window");
                        let used = pct(w["utilization"].as_f64().unwrap_or(0.0));
                        match w["detail"].as_str().filter(|s| !s.is_empty()) {
                            Some(d) => format!("{wlabel} {used}% ({d})"),
                            None => format!("{wlabel} {used}%"),
                        }
                    })
                    .collect();
                if !parts.is_empty() {
                    lines.push(format!("  {aname}: {}", parts.join(", ")));
                }
            }
            match h["updated"].as_f64() {
                Some(t) if h["source"].is_string() => {
                    lines.push(format!("Last reading {} ({title} quota).", local_time(t, "%H:%M")))
                }
                Some(t) => {
                    lines.push(format!("Last reading {} (readings come with session turns).", local_time(t, "%H:%M")))
                }
                None => {}
            }
        }
        if by.is_empty() {
            lines.push("No reading yet; one arrives with the next session start or limit change.".into());
        }
        let mut sessions: Vec<(&String, &Value)> =
            snap["today"]["sessions"].as_object().into_iter().flatten().collect();
        if !sessions.is_empty() {
            let mixed = sessions.iter().any(|(_, s)| entry_harness(s) != entry_harness(sessions[0].1));
            lines.push("Today, tokens per seimei session (output / input incl. cache):".into());
            let n = |s: &Value, k: &str| s[k].as_i64().unwrap_or(0);
            sessions.sort_by_key(|(_, s)| -n(s, "output"));
            for (slot, s) in sessions {
                let total_in = n(s, "input") + n(s, "cache_read") + n(s, "cache_write");
                let turns = n(s, "turns");
                let label = entry_label(slot, s);
                let on = if mixed { format!(" on {}", harness_title(entry_harness(s))) } else { String::new() };
                lines.push(format!(
                    "- {label}{on}: {} / {} over {turns} turn{}",
                    thousands(n(s, "output")),
                    thousands(total_in),
                    if turns == 1 { "" } else { "s" }
                ));
            }
        }
        if let Some(c) = cost {
            let rows = self.today_rows(c, &agy::default_root(), own);
            lines.extend(Usage::per_harness(&rows));
            if by.contains_key(harness::KIND) || rows.iter().any(|r| r.harness == harness::KIND) {
                lines.extend(self.spend(c, own));
            }
        }
        lines.join("\n")
    }
    fn per_harness(rows: &[Row]) -> Vec<String> {
        if rows.is_empty() {
            return vec![];
        }
        let mut keys: Vec<&str> = vec![];
        for r in rows {
            if !keys.contains(&r.harness.as_str()) {
                keys.push(&r.harness);
            }
        }
        let mut lines = vec![
            String::new(),
            "Today on this server per harness, seimei's sessions and your own (output / input incl. cache):".into(),
        ];
        for key in &keys {
            let of: Vec<&Row> = rows.iter().filter(|r| r.harness == *key).collect();
            let out: u64 = of.iter().map(|r| r.spend.output).sum();
            let total_in: u64 = of.iter().map(|r| r.total_in()).sum();
            let usd = of.iter().filter_map(|r| r.usd).reduce(|a, b| a + b);
            let usd = usd.map_or_else(String::new, |u| format!(", ${u:.2} at API prices"));
            let n = of.len();
            lines.push(format!(
                "- {}: {n} session{}, {} / {}{usd}",
                harness_title(key),
                if n == 1 { "" } else { "s" },
                k(out as f64),
                k(total_in as f64)
            ));
        }
        for key in keys.iter().filter(|k| **k != harness::KIND) {
            lines.push(format!("{} sessions today (output / input incl. cache / calls):", harness_title(key)));
            let of: Vec<&Row> = rows.iter().filter(|r| r.harness == *key).collect();
            for r in of.iter().take(TOP) {
                lines.push(format!(
                    "- {} [{}]: {} / {} / {}",
                    r.name,
                    r.who,
                    k(r.spend.output as f64),
                    k(r.total_in() as f64),
                    r.spend.calls
                ));
            }
            if of.len() > TOP {
                lines.push(format!("- {} more", of.len() - TOP));
            }
        }
        lines
    }
    fn spend(&self, c: &Cost, names: &HashMap<String, String>) -> Vec<String> {
        c.refresh();
        let at = now();
        let hm = |t: f64| local_time(t, "%H:%M");
        let mut lines = vec![
            String::new(),
            format!("{} at API prices (this server only, each API call counted once):", harness::TITLE),
        ];
        let (five, history) = {
            let d = self.data.lock().unwrap();
            let h = d.by_harness.get(harness::KIND);
            (
                h.and_then(|h| h.windows.get("five_hour")).cloned().unwrap_or(Value::Null),
                h.map(|h| h.history.clone()).unwrap_or_default(),
            )
        };
        let start = five["resets_at"].as_f64().filter(|&r| r > at).map(|r| r - FIVE);
        let mut windows: Vec<(String, f64, f64, f64)> = vec![];
        if let Some(s) = start {
            windows.push(("This window".into(), s, at, five["utilization"].as_f64().unwrap_or(0.0)));
        }
        let mut ends: Vec<(i64, f64)> = history.iter().filter_map(|(k, v)| Some((k.parse().ok()?, *v))).collect();
        ends.sort_by_key(|e| std::cmp::Reverse(e.0));
        for (end, used) in ends {
            let end = end as f64;
            if end <= at && windows.len() < 7 {
                windows.push((format!("{}-{}", hm(end - FIVE), hm(end)), end - FIVE, end, used));
            }
        }
        for (label, a, b, used) in windows {
            let usd: f64 = c.sessions(a, b).values().map(|s| s.usd).sum();
            let per = if used >= 0.02 { format!(", ${:.2} per 1%", usd / (used * 100.0)) } else { String::new() };
            lines.push(format!("- {label}: ${usd:.2} for {}% of the 5-hour window{per}", pct(used)));
        }
        let day = crate::cost::day_start(at);
        let since = start.map(|s| (format!("Per session since this window began ({})", hm(s)), s));
        for (label, a) in since.into_iter().chain([("Per session today".to_string(), day)]) {
            let mut rows: Vec<(String, Spend)> = c.sessions(a, f64::INFINITY).into_iter().collect();
            if rows.is_empty() {
                continue;
            }
            rows.sort_by(|x, y| y.1.usd.total_cmp(&x.1.usd));
            lines.push(format!(
                "{label}: $ / calls / output, cache read, cache write, input / average context per call"
            ));
            for (sid, s) in rows.iter().take(TOP) {
                lines.push(format!(
                    "- {}: ${:.2} / {} / {}, {}, {}, {} / {}",
                    session_name(c, sid, names),
                    s.usd,
                    s.calls,
                    k(s.output as f64),
                    k(s.cache_read as f64),
                    k(s.cache_write as f64),
                    k(s.input as f64),
                    k(s.context as f64 / s.calls.max(1) as f64)
                ));
            }
            if rows.len() > TOP {
                let rest: f64 = rows[TOP..].iter().map(|r| r.1.usd).sum();
                lines.push(format!("- {} more: ${rest:.2}", rows.len() - TOP));
            }
        }
        lines
    }
}
fn cap_btree<T>(map: &mut BTreeMap<String, T>, max: usize) {
    while map.len() > max {
        let Some(first) = map.keys().next().cloned() else { break };
        map.remove(&first);
    }
}
fn cap_map(map: &mut Map<String, Value>, max: usize) {
    while map.len() > max {
        let Some(first) = map.keys().next().cloned() else { break };
        map.shift_remove(&first);
    }
}
fn external_session_name(sid: &str, title: Option<&str>, cwd: Option<&str>, fallback_q: bool) -> String {
    let short: String = sid.chars().take(8).collect();
    if let Some(t) = title.filter(|t| !t.is_empty()) {
        return format!("{t} ({short})");
    }
    let folder =
        cwd.and_then(|c| Path::new(c).file_name().map(|n| n.to_string_lossy().into_owned())).filter(|f| !f.is_empty());
    match folder {
        Some(f) => format!("{f} ({short})"),
        None if fallback_q => format!("Unnamed ({short})"),
        None => short,
    }
}
fn session_name(c: &Cost, sid: &str, names: &HashMap<String, String>) -> String {
    if let Some(n) = names.get(sid) {
        return n.clone();
    }
    external_session_name(sid, c.title(sid).as_deref(), c.folder(sid).as_deref(), true)
}
fn session_owner(harness_key: &str, s: &SessionSummary, own: &Own, agy_root: Option<&Path>) -> (String, &'static str) {
    if let Some(label) = own.get(&s.sid) {
        return owner(label);
    }
    let agy_title = if s.title.is_empty() { agy_root.and_then(|r| agy::annotation_title(r, &s.sid)) } else { None };
    let title = if !s.title.is_empty() { Some(s.title.as_str()) } else { agy_title.as_deref() };
    (external_session_name(&s.sid, title, Some(s.cwd.as_str()), harness_key == harness::KIND), "yours")
}
fn push_summary_rows(
    harness_key: &str,
    sessions: &[SessionSummary],
    own: &Own,
    agy_root: Option<&Path>,
    rows: &mut Vec<Row>,
) {
    for s in sessions {
        let (name, who) = session_owner(harness_key, s, own, agy_root);
        rows.push(Row {
            harness: harness_key.into(),
            id: s.sid.clone(),
            name,
            who,
            usd: Some(s.spend.usd),
            spend: s.spend.clone(),
        });
    }
}
fn projected_full_week(usd_week: f64, weekly_util: Option<f64>) -> Option<f64> {
    let u = weekly_util?;
    (u >= 0.05 && usd_week > 0.0).then_some(usd_week / u)
}
fn yield_json(usd_week: f64, weekly_util: Option<f64>) -> Value {
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let at_100 = projected_full_week(usd_week, weekly_util).map(r2);
    let per_pct = weekly_util.filter(|&u| u >= 0.05).map(|u| r2(usd_week / (u * 100.0)));
    json!({"usd_week": r2(usd_week), "weekly_utilization": weekly_util, "at_100_pct": at_100, "per_pct": per_pct})
}
fn cache_hit_pct(s: &Spend) -> f64 {
    let total_in = s.input + s.cache_read + s.cache_write;
    if total_in == 0 {
        return 100.0;
    }
    ((s.cache_read as f64 / total_in as f64) * 1000.0).round() / 10.0
}
#[allow(clippy::too_many_arguments)]
fn rollup_cost_json(
    key: &str,
    explicit_ttl: bool,
    week: f64,
    has_wk: bool,
    wk_util: Option<f64>,
    rollup: &HarnessRollup,
    day: f64,
    own: &Own,
    agy_root: Option<&Path>,
) -> Value {
    let (day_j, _) = period_json_enriched(&rollup.day_models);
    let (week_j, wk_usd) = period_json_enriched(&rollup.week_models);
    let (all_j, _) = period_json_enriched(&rollup.all_models);
    let flagged_day = flagged_sessions(key, &rollup.sessions_day, own, agy_root);
    let flagged_week = flagged_sessions(key, &rollup.sessions_week, own, agy_root);
    json!({
        "title": harness_title(key), "day_start": day, "week_start": week, "has_weekly_quota": has_wk,
        "week_label": week_label(has_wk), "first_ts": rollup.first_ts,
        "prices_checked": if explicit_ttl { crate::cost::PRICES_CHECKED } else { HarnessRollup::prices_checked() },
        "estimated": !explicit_ttl, "weekly_utilization": wk_util, "yield": yield_json(wk_usd, wk_util),
        "day": day_j, "week": week_j, "all": all_j,
        "cache": {"ttl_kind": if explicit_ttl { "explicit" } else { "lru" }, "day": cache_json_enriched(&rollup.cache_day, explicit_ttl, flagged_day), "week": cache_json_enriched(&rollup.cache_week, explicit_ttl, flagged_week)},
    })
}
fn enrich_sessions(
    harness_key: &str,
    sessions: &[SessionSummary],
    own: &Own,
    agy_root: Option<&Path>,
    meta: &HashMap<String, SessionMeta>,
    proj_full: Option<f64>,
    scope_label: &str,
) -> (Vec<Value>, Value) {
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let r1 = |x: f64| (x * 10.0).round() / 10.0;
    let (mut total_usd, mut yours_usd) = (0.0, 0.0);
    let owners: Vec<(String, &'static str)> = sessions
        .iter()
        .map(|s| {
            let own_info = session_owner(harness_key, s, own, agy_root);
            let u = r2(s.spend.usd);
            total_usd += u;
            if own_info.1 == "yours" {
                yours_usd += u;
            }
            own_info
        })
        .collect();
    let mut out: Vec<Value> = sessions.iter().zip(owners).map(|(s, (name, who))| {
        let d = meta.get(&s.sid).cloned().unwrap_or_default();
        let state = match d.state.as_str() { "starting" | "running" => "working", "" => "idle", other => other };
        let model = if d.model.is_empty() { s.model.clone() } else { d.model.clone() };
        let effort = if d.effort.is_empty() { s.effort.clone() } else { d.effort.clone() };
        let cwd = if d.cwd.is_empty() { s.cwd.clone() } else { d.cwd.clone() };
        let wall_sec = if d.wall_sec > 0.0 { d.wall_sec } else { (s.last_ts - s.first_ts).max(0.0) }.round();
        let busy_sec = d.busy_sec.round();
        let (followups, by_seimei, by_user, asks) = (d.followups, d.followups_seimei, d.followups_user, d.asks);
        let usd = r2(s.spend.usd);
        let hit_pct = cache_hit_pct(&s.spend);
        let c_tone = tone_lo(hit_pct, 55.0, 75.0);
        let weekly_share = proj_full.filter(|&p| p > 0.0 && s.spend.usd > 0.0).map(|p| r1((s.spend.usd / p) * 100.0));
        let mut share_parts = Vec::new();
        if let Some(w) = weekly_share.filter(|&w| w > 0.0) {
            let wf = if w < 10.0 { format!("{w:.1}") } else { format!("{}", w.round() as i64) };
            share_parts.push(format!("~{wf}% weekly"));
        }
        if total_usd > 0.0 {
            let sh = ((usd / total_usd) * 100.0).round().max(1.0) as i64;
            share_parts.push(format!("{sh}% {scope_label}"));
        }
        let time_text = if wall_sec > 0.0 || busy_sec > 0.0 { if busy_sec > 0.0 { format!("{}, busy {}", fmt_dur(wall_sec), fmt_dur(busy_sec)) } else { fmt_dur(wall_sec) } } else { String::new() };
        json!({
            "harness": harness_key, "id": s.sid, "name": name, "who": who, "worker_id": d.worker_id, "thread_id": d.thread_id,
            "state": state, "model": model, "display_model": fmt_model(&model), "short_model": short_model(&model), "effort": effort, "context": d.context, "cwd": cwd,
            "source": (who == "yours").then_some("Terminal session"), "wall_sec": wall_sec, "busy_sec": busy_sec, "time_text": time_text, "reopened": d.reopened, "followups": followups,
            "followups_by": {"seimei": by_seimei, "user": by_user}, "asks": asks, "reopened_text": reopened_text(who, followups, by_seimei, by_user, asks),
            "calls": s.spend.calls, "input": s.spend.input, "cache_read": s.spend.cache_read, "cache_write": s.spend.cache_write, "output": s.spend.output,
            "tokens": {"input": s.spend.input, "cache_read": s.spend.cache_read, "cache_write": s.spend.cache_write, "output": s.spend.output},
            "usd": usd, "cache_hit_pct": hit_pct, "cache_pct": fmt_rate_pct(hit_pct), "cache_tone": c_tone, "role_label": session_role_label(who, state, c_tone), "weekly_quota_share_pct": weekly_share, "share_text": share_parts.join(", "),
        })
    }).collect();
    out.sort_by(|a, b| {
        let (au, bu) = (a["usd"].as_f64().unwrap_or(0.0), b["usd"].as_f64().unwrap_or(0.0));
        bu.total_cmp(&au).then_with(|| {
            let tok = |v: &Value| {
                v["output"].as_u64().unwrap_or(0)
                    + v["input"].as_u64().unwrap_or(0)
                    + v["cache_read"].as_u64().unwrap_or(0)
                    + v["cache_write"].as_u64().unwrap_or(0)
            };
            tok(b).cmp(&tok(a))
        })
    });
    (out, json!({"yours_usd": r2(yours_usd), "agents_usd": r2((total_usd - yours_usd).max(0.0))}))
}
fn flagged_sessions(harness_key: &str, sessions: &[SessionSummary], own: &Own, agy_root: Option<&Path>) -> Vec<Value> {
    let mut items = vec![];
    for s in sessions {
        let total_in = s.spend.input + s.spend.cache_read + s.spend.cache_write;
        if total_in < FLAGGED_MIN_TOKENS {
            continue;
        }
        let hit = s.spend.cache_read as f64 / total_in as f64;
        if hit < FLAGGED_HIT_THRESHOLD {
            let (name, _) = session_owner(harness_key, s, own, agy_root);
            items.push((s.sid.clone(), name, s.model.clone(), hit, total_in));
        }
    }
    items.sort_by(|a, b| a.3.total_cmp(&b.3));
    items.into_iter().map(|(id, name, model, hit_rate, total_in)| {
        let pct_val = hit_rate * 100.0;
        json!({"id": id, "name": name, "model": model, "display_model": fmt_model(&model), "hit_rate": (hit_rate * 10000.0).round() / 10000.0, "cache_pct": fmt_rate_pct(pct_val), "cache_tone": tone_lo(pct_val, 55.0, 75.0), "total_in": total_in})
    }).collect()
}
fn week_label(has_wk: bool) -> &'static str {
    if has_wk { "Quota week" } else { "7 days" }
}
fn tone_hi(v: f64, warn: f64, bad: f64) -> &'static str {
    if v >= bad {
        "bad"
    } else if v >= warn {
        "warn"
    } else {
        "ok"
    }
}
fn tone_lo(v: f64, bad: f64, warn: f64) -> &'static str {
    if v < bad {
        "bad"
    } else if v < warn {
        "warn"
    } else {
        "ok"
    }
}
fn fmt_rate_pct(pct_val: f64) -> String {
    if !pct_val.is_finite() || pct_val <= 0.0 {
        return "0%".into();
    }
    let tenths = (pct_val.min(100.0) * 10.0).round() as i64;
    if tenths <= 0 {
        "0%".into()
    } else if tenths >= 1000 {
        "100%".into()
    } else {
        format!("{:.1}%", tenths as f64 / 10.0)
    }
}
fn fmt_dur(sec: f64) -> String {
    let s = sec.max(0.0);
    if s < 60.0 {
        return format!("{}s", (s.round() as i64).max(1));
    }
    let mins = (s / 60.0).round() as i64;
    if mins < 60 {
        return format!("{mins}m");
    }
    let (hrs, rem_m) = (mins / 60, mins % 60);
    if hrs < 48 {
        return if rem_m > 0 && hrs < 12 { format!("{hrs}h {rem_m}m") } else { format!("{hrs}h") };
    }
    let (days, rem_h) = (hrs / 24, hrs % 24);
    if rem_h > 0 { format!("{days}d {rem_h}h") } else { format!("{days}d") }
}
fn fmt_model(raw: &str) -> String {
    let mut s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    if let Some((h, r)) = s.split_once('-')
        && !h.is_empty()
        && h.bytes().all(|b| b.is_ascii_alphabetic())
        && ["opus", "sonnet", "haiku", "fable", "mythos"].iter().any(|f| r.to_ascii_lowercase().starts_with(f))
    {
        s = r;
    }
    if let Some((h, t)) = s.rsplit_once('-')
        && matches!(t.to_ascii_lowercase().as_str(), "high" | "medium" | "low" | "minimal")
    {
        s = h;
    }
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let spaced = match s.rsplit_once('-') {
        Some((h, t)) if digits(t) => match h.rsplit_once('-') {
            Some((p, m)) if digits(m) => format!("{p} {m}.{t}"),
            _ => format!("{h} {t}"),
        },
        _ => s.to_string(),
    };
    if spaced.len() >= 4 && spaced[..4].eq_ignore_ascii_case("gpt-") {
        let words: Vec<String> = spaced[4..]
            .replace('-', " ")
            .split(' ')
            .map(|w| match w.to_ascii_lowercase().as_str() {
                "oss" => "OSS".into(),
                "codex" => "Codex".into(),
                "mini" => "Mini".into(),
                "nano" => "Nano".into(),
                "luna" => "Luna".into(),
                _ if w.len() > 1
                    && w.as_bytes()[w.len() - 1].eq_ignore_ascii_case(&b'b')
                    && digits(&w[..w.len() - 1]) =>
                {
                    w.to_ascii_uppercase()
                }
                _ => w.to_string(),
            })
            .collect();
        return format!("GPT-{}", words.join(" "));
    }
    spaced
        .replace('-', " ")
        .split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}
fn short_model(raw: &str) -> String {
    let full = fmt_model(raw);
    let low = full.to_ascii_lowercase();
    if low.starts_with("gemini ") && low.ends_with(" flash") {
        return "Flash".into();
    }
    if low.starts_with("gpt-") && low.ends_with(" codex mini") {
        return "Mini".into();
    }
    if !(low.starts_with("opus") || low.starts_with("gemini") || low.starts_with("gpt"))
        && let Some((head, tail)) = full.rsplit_once(' ')
        && tail.bytes().any(|b| b.is_ascii_digit())
        && tail.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return head.to_string();
    }
    full
}
fn short_pool_name(group: &str) -> String {
    let mut s = group.trim();
    if let Some((head, tail)) = s.rsplit_once(' ')
        && tail.eq_ignore_ascii_case("models")
    {
        s = head.trim_end();
    }
    s.split_whitespace().map(|w| if w.eq_ignore_ascii_case("and") { "&" } else { w }).collect::<Vec<_>>().join(" ")
}
fn window_span_sec(key: &str, w: &Value) -> f64 {
    if let Some(spec) = WINDOWS.iter().find(|s| s.0 == key) {
        return spec.2;
    }
    match w["window"].as_str().unwrap_or("") {
        "5h" => FIVE,
        "weekly" => WEEK,
        _ if key.starts_with("five_hour_") => FIVE,
        _ if key.starts_with("seven_day_") => WEEK,
        _ => 0.0,
    }
}
fn card_window_label(key: &str, w: &Value, pool_name: &str) -> String {
    if let Some(spec) = WINDOWS.iter().find(|s| s.0 == key) {
        return spec.1.to_string();
    }
    match w["window"].as_str().unwrap_or("") {
        "5h" => "5-hour".into(),
        "weekly" => "Weekly".into(),
        _ => {
            let raw = w["label"].as_str().filter(|s| !s.is_empty()).map_or_else(|| name(key), String::from);
            if !pool_name.is_empty()
                && raw.get(..pool_name.len()).is_some_and(|p| p.eq_ignore_ascii_case(pool_name))
                && raw.as_bytes().get(pool_name.len()) == Some(&b' ')
            {
                raw[pool_name.len() + 1..].to_string()
            } else {
                raw
            }
        }
    }
}
fn burn_projection(used: f64, resets_at: f64, span_sec: f64, at: f64) -> Option<Value> {
    if resets_at <= at || span_sec <= 0.0 {
        return None;
    }
    let elapsed = (1.0 - (resets_at - at) / span_sec).clamp(0.0, 1.0);
    if used < 0.02 || elapsed < 0.08 {
        return None;
    }
    let at_reset = used / elapsed;
    if at_reset >= 1.0 {
        let rate = used / (elapsed * span_sec);
        let eta = if rate > 0.0 { (1.0 - used).max(0.0) / rate } else { 0.0 };
        let tone = if used >= 0.9 || eta < 3600.0 { "bad" } else { "warn" };
        Some(json!({"text": format!("Hits limit in ~{}", fmt_dur(eta)), "tone": tone}))
    } else {
        Some(json!({"text": format!("~{}% by reset", (at_reset * 100.0).round() as i64), "tone": "ok"}))
    }
}
fn group_quota_pools(windows: &Map<String, Value>) -> Vec<Value> {
    let mut groups: Vec<(String, Vec<(String, &Value)>)> = Vec::new();
    for (k, w) in windows.iter().filter(|(_, w)| w["utilization"].as_f64().is_some()) {
        let g = short_pool_name(w["group"].as_str().unwrap_or(""));
        if let Some((_, list)) = groups.iter_mut().find(|(name, _)| *name == g) {
            list.push((k.clone(), w));
        } else {
            groups.push((g, vec![(k.clone(), w)]));
        }
    }
    if groups.is_empty() {
        return Vec::new();
    }
    let multi = groups.len() > 1;
    let primary_idx = groups.iter().position(|(_, l)| l.iter().any(|(k, _)| k == "five_hour")).unwrap_or(0);
    let build = |g: String, mut list: Vec<(String, &Value)>, is_primary: bool| {
        if list.iter().any(|(_, w)| w["order"].as_u64().is_some()) {
            list.sort_by_key(|(_, w)| w["order"].as_u64().unwrap_or(u64::MAX));
        } else {
            list.sort_by_key(|(k, w)| match (k.as_str(), w["window"].as_str().unwrap_or("")) {
                ("five_hour", _) | (_, "5h") => 0u8,
                ("seven_day", _) | (_, "weekly") => 1,
                _ => 2,
            });
        }
        let name = if is_primary {
            if multi && !g.is_empty() { g } else { String::new() }
        } else if g.is_empty() {
            "Other".into()
        } else {
            g
        };
        let wins: Vec<Value> = list
            .into_iter()
            .map(|(k, w)| {
                let mut obj = Map::new();
                obj.insert("key".into(), json!(k));
                obj.insert("label".into(), json!(card_window_label(&k, w, &name)));
                obj.insert("utilization".into(), w["utilization"].clone());
                obj.insert("resets_at".into(), w["resets_at"].clone());
                obj.insert("stale".into(), json!(w["stale"].as_bool().unwrap_or(false)));
                obj.insert("tone".into(), w["tone"].clone());
                obj.insert("span_sec".into(), w["span_sec"].clone());
                obj.insert("projection".into(), w["projection"].clone());
                if let Some(detail) = w["detail"].as_str().filter(|s| !s.is_empty()) {
                    obj.insert("detail".into(), json!(detail));
                }
                Value::Object(obj)
            })
            .collect();
        json!({"name": name, "primary": is_primary, "windows": wins})
    };
    let mut pools = Vec::with_capacity(groups.len());
    let (pg, plist) = groups.remove(primary_idx);
    pools.push(build(pg, plist, true));
    pools.extend(groups.into_iter().map(|(g, list)| build(g, list, false)));
    pools
}
fn session_role_label(who: &str, state: &str, cache_tone: &str) -> Option<&'static str> {
    let role = match state {
        "working" => Some("working"),
        "asking" => Some("needs you"),
        _ => match who {
            "seimei" => None,
            "yours" => Some("yours"),
            "thread" => Some("side thread"),
            _ => Some("shikigami"),
        },
    };
    if cache_tone != "ok" && role == Some("shikigami") { None } else { role }
}
fn reopened_text(who: &str, followups: usize, by_seimei: usize, by_user: usize, asks: usize) -> String {
    if who != "shikigami" {
        return String::new();
    }
    let from: Vec<String> = [(by_seimei, "seimei"), (by_user, "you")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, who)| format!("{n} {who}"))
        .collect();
    let mut parts = vec![];
    if followups > 0 {
        let count = if followups == 1 { "Once".into() } else { format!("{followups} times") };
        parts.push(if from.is_empty() { count } else { format!("{count} ({})", from.join(", ")) });
    }
    if asks > 0 {
        parts.push(format!("{asks} {}", if asks == 1 { "question" } else { "questions" }));
    }
    if parts.is_empty() { "Never".into() } else { parts.join(", ") }
}
fn period_json_enriched(models: &HashMap<String, Spend>) -> (Value, f64) {
    let mut v = HarnessRollup::period_json(models);
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let total_usd = v["usd"].as_f64().unwrap_or(0.0);
    let denom = if total_usd > 0.0 { total_usd } else { 1.0 };
    let mut rows: Vec<(&String, &Spend)> = models.iter().collect();
    rows.sort_by(|a, b| {
        b.1.usd
            .total_cmp(&a.1.usd)
            .then_with(|| (b.1.output + b.1.input + b.1.cache_read).cmp(&(a.1.output + a.1.input + a.1.cache_read)))
    });
    let (mut out_tok, mut in_tok) = (0u64, 0u64);
    let mut model_list = Vec::with_capacity(rows.len());
    let mut split_parts = Vec::with_capacity(rows.len());
    for (id, s) in rows {
        out_tok += s.output;
        in_tok += s.input + s.cache_read + s.cache_write;
        let u = r2(s.usd);
        let share_pct = ((u / denom) * 100.0).round() as i64;
        let (disp, short) = (fmt_model(id), short_model(id));
        split_parts.push(format!("{share_pct}% {short}"));
        model_list.push(json!({"id": id, "display_model": disp, "short_model": short, "share_pct": share_pct, "usd": u, "input": s.input, "cache_read": s.cache_read, "cache_write": s.cache_write, "output": s.output, "total_tokens": s.input + s.cache_read + s.cache_write + s.output}));
    }
    let obj = v.as_object_mut().unwrap();
    obj.insert("total_tokens".into(), json!(out_tok + in_tok));
    obj.insert("output_tokens".into(), json!(out_tok));
    obj.insert("input_tokens".into(), json!(in_tok));
    obj.insert("model_split".into(), json!(if model_list.len() > 1 { split_parts.join(", ") } else { String::new() }));
    obj.insert("model_list".into(), json!(model_list));
    (v, total_usd)
}
fn ttl_display_json(
    explicit: bool,
    explicit_sec: Option<u64>,
    med: Option<f64>,
    min_m: Option<f64>,
    max_h: Option<f64>,
) -> Value {
    if explicit {
        let (val, note) = match explicit_sec.unwrap_or(0) {
            3600.. => ("1h", "From 1h cache writes"),
            1.. => ("5m", "From 5m cache writes"),
            0 => ("None", "No cache writes yet"),
        };
        return json!({"label": "TTL", "val": val, "note": note});
    }
    let val = match (med, max_h) {
        (Some(m), _) => format!("~{} median", fmt_dur(m)),
        (None, Some(h)) => format!(">{}", fmt_dur(h)),
        (None, None) => "Measuring".into(),
    };
    let note = match (min_m, max_h) {
        (Some(m), Some(h)) => {
            let (lo, hi) = (m.min(h), m.max(h));
            if lo == hi {
                format!("{} observed", fmt_dur(lo))
            } else {
                format!("{} to {} range", fmt_dur(lo), fmt_dur(hi))
            }
        }
        (None, Some(h)) => format!("Survived up to {}", fmt_dur(h)),
        (Some(m), None) => format!("Missed after {}", fmt_dur(m)),
        (None, None) => "Not enough data yet".into(),
    };
    json!({"label": "TTL (LRU)", "val": val, "note": note})
}
fn cache_json_enriched(agg: &crate::cost::CacheAgg, explicit_ttl: bool, flagged: Vec<Value>) -> Value {
    let mut c = agg.to_json(explicit_ttl, flagged);
    let total_in = agg.input + agg.cache_read + agg.cache_write;
    let hit_pct = if total_in > 0 { agg.cache_read as f64 / total_in as f64 * 100.0 } else { 0.0 };
    let hero_tone = if agg.continuing_turns > 0 || hit_pct > 0.0 { tone_lo(hit_pct, 60.0, 80.0) } else { "ok" };
    let inv_pct =
        if agg.continuing_turns > 0 { agg.rebuilds as f64 / agg.continuing_turns as f64 * 100.0 } else { 0.0 };
    let inv_tone = tone_hi(inv_pct, 10.0, 20.0);
    let first = if explicit_ttl { ("ttl", "TTL", agg.ttl) } else { ("idle", "idle", agg.idle) };
    let mid_tone = if agg.mid_context >= 10 { if hero_tone == "bad" { "bad" } else { "warn" } } else { "" };
    let hot_mid = inv_tone != "ok" && agg.mid_context >= 10;
    let summary = if hot_mid {
        format!("{} mid-context", agg.mid_context)
    } else {
        format!("{} {}", agg.rebuilds, if agg.rebuilds == 1 { "rebuild" } else { "rebuilds" })
    };
    let ttl_display = ttl_display_json(
        explicit_ttl,
        c["explicit_ttl_sec"].as_u64(),
        c["observed_median_sec"].as_f64(),
        c["min_miss_sec"].as_f64(),
        c["max_hit_sec"].as_f64(),
    );
    let obj = c.as_object_mut().unwrap();
    obj.insert("hit_pct".into(), json!(fmt_rate_pct(hit_pct)));
    obj.insert("cache_tone".into(), json!(hero_tone));
    obj.insert("invalidation_pct".into(), json!(fmt_rate_pct(inv_pct)));
    obj.insert("invalidation_tone".into(), json!(inv_tone));
    obj.insert("ttl_display".into(), ttl_display);
    obj.insert(
        "cause_list".into(),
        json!([
            {"key": first.0, "label": first.1, "count": first.2, "tone": ""},
            {"key": "mid", "label": "mid-context", "count": agg.mid_context, "tone": mid_tone},
            {"key": "compact", "label": "compact", "count": agg.compact, "tone": ""},
            {"key": "evict", "label": "eviction", "count": agg.eviction, "tone": ""},
        ]),
    );
    obj.insert("invalidation_summary".into(), json!({"text": summary, "hot": hot_mid}));
    c
}
pub(crate) fn k(n: f64) -> String {
    if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.0}k", n / 1e3)
    } else {
        format!("{}", n.round())
    }
}
fn thousands(n: i64) -> String {
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("seimei-usage-{tag}-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    #[test]
    fn windows_report_turn_and_migration() {
        let d = temp("core");
        let u = Usage::new(&d, None);
        u.limit(
            &json!({"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.42, "resetsAt": 1995880000}),
            harness::KIND,
            "seimei",
            "s1",
        );
        u.turn("seimei", harness::KIND, "sess", Some(&json!({"m": {"inputTokens": 100, "outputTokens": 50, "cacheReadInputTokens": 0, "cacheCreationInputTokens": 0}})), true);
        let snap = u.snapshot();
        assert_eq!(snap["by_harness"][harness::KIND]["windows"]["five_hour"]["utilization"], 0.42);
        assert!(u.report(None, &HashMap::new()).contains("42.00% used"));
        let d2 = temp("old");
        std::fs::write(d2.join("usage.json"), json!({"source": "agy", "status": "allowed", "updated": 1990000000.0, "windows": {"five_hour": {"utilization": 0.2, "resets_at": 1995886204.0}}, "history": {}, "warned": {}, "seen": {}}).to_string()).unwrap();
        let u2 = Usage::new(&d2, None);
        assert_eq!(u2.snapshot()["by_harness"]["agy"]["windows"]["five_hour"]["utilization"], 0.2);
    }
    #[test]
    fn formatting_and_config() {
        for (raw, full, short) in [
            ("vendor-opus-4-6-high", "Opus 4.6", "Opus 4.6"),
            ("gemini-2.5-flash", "Gemini 2.5 Flash", "Flash"),
            ("gpt-5.3-codex-mini", "GPT-5.3 Codex Mini", "Mini"),
        ] {
            assert_eq!((fmt_model(raw), short_model(raw)), (full.into(), short.into()));
        }
        let agents = BTreeMap::from([(
            "alpha".into(),
            Agent { command: "alpha-acp".into(), usage: true, ..Default::default() },
        )]);
        let tbl: toml::Table =
            toml::from_str("[custom.billing]\nlabel = \"Cloud Budget\"\nusage_command = [\"/bin/echo\", \"{}\"]\n")
                .unwrap();
        let cfg = usage_config_from("claude", Some("acp:alpha"), &agents, Some(&tbl));
        assert_eq!(
            (cfg.active_harnesses, cfg.custom_titles.get("billing").map(String::as_str), cfg.commands.len()),
            (vec!["claude".into(), "alpha".into(), "billing".into()], Some("Cloud Budget"), 1)
        );
    }
    #[test]
    fn vibe_pool_status_and_single_account_parse() {
        let raw = json!({
            "accounts": [
                {"name": "a1", "usage_percentage": 40.0, "initial_budget": 100.0, "payg_enabled": false,
                 "windows": [{"name": "week", "usage_percentage": 25.0, "resets_at": "2099-01-01T00:00:00Z"}]},
                {"name": "a2", "usage_percentage": 60.0, "initial_budget": 100.0, "payg_enabled": true}
            ],
            "active": {"a1": 1}
        });
        let (wins, status, summary) = parse_vibe_pool_status(&raw).expect("parses pool");
        assert_eq!(status, "allowed");
        assert_eq!(wins["monthly"]["utilization"], 0.5);
        assert_eq!(wins["seven_day"]["utilization"], 0.25);
        assert!(wins.contains_key("account_a1") && wins.contains_key("account_a2"));
        assert_eq!(summary["account_count"], 2);
        let single = parse_vibe_single_account(&json!({"usage_percentage": 35.0, "initial_budget": 50.0})).unwrap();
        assert_eq!(single.1, "allowed");
        assert_eq!(single.0["monthly"]["utilization"], 0.35);
        assert!(!single.0.contains_key("account_default"));
    }
}

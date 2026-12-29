//! Account usage: each harness's rolling windows as it reports them, today's tokens per session, and
//! (with cost.rs) what each session spent at API prices and what 1% of the 5-hour window costs, now and before.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::Local;
use serde_json::{Map, Value, json};
use tokio::sync::Notify;

use crate::agy::{self, QuotaPoll};
use crate::cost::{Cost, Spend};
use crate::events::EventLog;
use crate::sessions::Own;
use crate::usage_cache::{
    CommandUsage, CommandUsageRunner, DEFAULT_USAGE_CMD_TIMEOUT, DEFAULT_USAGE_CMD_TTL, HarnessCache, HarnessRollup,
    SessionSummary, UsageCommandSpec,
};
use crate::util::{append_line, local_time, now, read_json, save_json};
use crate::workers::{Agent, harness};

const CODEX_KIND: &str = "codex";
const FLAGGED_MIN_TOKENS: u64 = 100_000;
const FLAGGED_HIT_THRESHOLD: f64 = 0.75;

const NAMES: [(&str, &str); 5] = [
    ("five_hour", "5-hour"),
    ("seven_day", "Weekly"),
    ("seven_day_opus", "Weekly (Opus)"),
    ("seven_day_sonnet", "Weekly (Sonnet)"),
    ("seven_day_oauth_apps", "Weekly (OAuth)"),
];
const WARN_AT: [f64; 2] = [0.8, 0.95];
const FIVE: f64 = 5.0 * 3600.0;
const TOP: usize = 10;
const AGY_POLL: Duration = Duration::from_secs(300);
pub const AGY_MIN_GAP: f64 = 120.0;
const AGY_PRIOR_CAP: usize = 64;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct AgyCacheState {
    #[serde(flatten)]
    step: agy::StepUsage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prior_totals: Vec<u64>,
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
    let mut out = Vec::new();
    for part in raw.split('_').filter(|p| !p.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_uppercase().chain(chars).collect::<String>());
        }
    }
    if out.is_empty() { raw.to_string() } else { out.join(" ") }
}

fn name(key: &str) -> String {
    if let Some((_, label)) = NAMES.iter().find(|(k, _)| *k == key) {
        return (*label).to_string();
    }
    if let Some(rest) = key.strip_prefix("seven_day_").filter(|r| !r.is_empty()) {
        return format!("Weekly ({})", title_words(rest));
    }
    if let Some(rest) = key.strip_prefix("five_hour_").filter(|r| !r.is_empty()) {
        return format!("5-hour ({})", title_words(rest));
    }
    title_words(key)
}

fn window_label(key: &str, w: &Value) -> String {
    if let Some(l) = w["label"].as_str().filter(|s| !s.is_empty()) {
        return l.to_string();
    }
    name(key)
}

/// Format a utilization fraction (0.0..=1.0) as a percentage with two decimal places.
pub fn pct(used: f64) -> String {
    format!("{:.2}", used * 100.0)
}

fn today() -> String {
    Local::now().date_naive().to_string()
}

/// The usage.json key a harness setting's readings go under: an ACP agent's name, `agy` for any agent that runs it, else the built-in harness.
pub fn harness_key(setting: Option<&str>, agents: Option<&BTreeMap<String, Agent>>) -> String {
    let Some(name) = setting.and_then(|h| h.strip_prefix("acp:")) else { return harness::KIND.into() };
    if agents.and_then(|a| a.get(name)).is_some_and(|a| agy::is_binary(Path::new(&a.command))) {
        return agy::KIND.into();
    }
    name.into()
}

/// How the Usage tab and the usage tool name a harness.
pub fn harness_title(key: &str) -> String {
    match key {
        agy::KIND => agy::TITLE.into(),
        harness::KIND => harness::TITLE.into(),
        _ => {
            let mut c = key.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    }
}

/// The highest share used in each 5-hour window, by its reset time; the last 60 windows.
fn peak(history: &mut Value, resets: f64, used: f64) {
    let h = history.as_object_mut().expect("history is an object");
    let k = (resets as i64).to_string();
    let best = h.get(&k).and_then(Value::as_f64).unwrap_or(0.0).max(used);
    h.insert(k, json!(best));
    let mut keys: Vec<i64> = h.keys().filter_map(|k| k.parse().ok()).collect();
    keys.sort();
    for old in keys.iter().take(keys.len().saturating_sub(60)) {
        h.remove(&old.to_string());
    }
}

fn entry_label<'a>(slot: &'a str, v: &'a Value) -> &'a str {
    v["label"].as_str().filter(|s| !s.is_empty()).unwrap_or(slot)
}

fn entry_harness(v: &Value) -> &str {
    v["harness"].as_str().filter(|s| !s.is_empty()).unwrap_or(harness::KIND)
}

/// Picks the `today.sessions` key for `(label, harness)`, keeping plain `label` when uncontested.
fn session_slot(sessions: &Map<String, Value>, label: &str, key: &str) -> String {
    if let Some((k, _)) = sessions.iter().find(|(k, v)| entry_label(k, v) == label && entry_harness(v) == key) {
        return k.clone();
    }
    if !sessions.contains_key(label) {
        return label.to_string();
    }
    format!("{label} ({key})")
}

/// Who a session is, from seimei's label for it: its name and "seimei", "shikigami" or "thread".
fn owner(label: &str) -> (String, &'static str) {
    if let Some(n) = label.strip_prefix("shikigami ") {
        return (n.into(), "shikigami");
    }
    if let Some(n) = label.strip_prefix("side thread ") {
        return (n.into(), "thread");
    }
    ("seimei".into(), "seimei")
}

/// One session's tokens today. who: "seimei", "shikigami", "thread", or "yours" for the user's own.
struct Row {
    harness: String,
    id: String,
    name: String,
    who: &'static str,
    /// At API prices, for a harness with a price table.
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

/// Metadata about a seimei-managed session (shikigami, side thread, or dispatcher) for Usage enrichment.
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

/// Antigravity quota polling and persistent transcript tally state.
struct AgyState {
    poll: OnceLock<QuotaPoll>,
    last: tokio::sync::Mutex<f64>,
    dirty: AtomicBool,
    wake: Arc<Notify>,
    tally: Mutex<HarnessCache>,
}

impl AgyState {
    fn new(state: &Path) -> AgyState {
        AgyState {
            poll: OnceLock::new(),
            last: tokio::sync::Mutex::new(0.0),
            dirty: AtomicBool::new(true),
            wake: Arc::new(Notify::new()),
            tally: Mutex::new(HarnessCache::agy(state.join("agy-usage-cache.json"))),
        }
    }

    fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
    }

    async fn fetch_if_due(&self, min_age: f64) -> Result<Option<(Map<String, Value>, String)>, String> {
        let Some(cfg) = self.poll.get() else { return Ok(None) };
        let mut last = self.last.lock().await;
        if min_age > 0.0 && *last > 0.0 && now() - *last < min_age {
            return Ok(None);
        }
        let was_dirty = self.dirty.swap(false, Ordering::AcqRel);
        match agy::fetch_quota(cfg).await {
            Ok(res) => {
                *last = now();
                Ok(Some(res))
            }
            Err(e) => {
                if was_dirty {
                    self.dirty.store(true, Ordering::Release);
                }
                Err(e)
            }
        }
    }
}

/// Config-derived usage settings: ordered active harnesses, custom display titles, and external usage_command hooks.
#[derive(Clone, Debug, Default)]
pub struct UsageConfig {
    pub active_harnesses: Vec<String>,
    pub custom_titles: HashMap<String, String>,
    pub commands: Vec<UsageCommandSpec>,
}

/// Derives active usage harnesses and external `usage_command` specs from `config.toml`.
/// By default, active harnesses come from `[dispatcher].harness`, `[workers].harness`, `[agents.*]` (unless `usage = false`), and `[usage.custom.*]`.
/// When `[usage] harnesses = [...]` is set, it overrides both membership and display order.
pub fn usage_config_from(
    dispatcher_harness: &str,
    worker_harness: Option<&str>,
    agents: &BTreeMap<String, Agent>,
    usage_tbl: Option<&toml::Table>,
) -> UsageConfig {
    let default_timeout = usage_tbl
        .and_then(|u| u.get("timeout_secs"))
        .and_then(|v| v.as_integer())
        .filter(|&n| n > 0)
        .map(|n| Duration::from_secs(n as u64))
        .unwrap_or(DEFAULT_USAGE_CMD_TIMEOUT);
    let default_ttl = usage_tbl
        .and_then(|u| u.get("ttl_secs"))
        .and_then(|v| v.as_integer())
        .filter(|&n| n > 0)
        .map(|n| Duration::from_secs(n as u64))
        .unwrap_or(DEFAULT_USAGE_CMD_TTL);

    let mut all_commands: BTreeMap<String, UsageCommandSpec> = BTreeMap::new();
    let mut custom_titles: HashMap<String, String> = HashMap::new();
    let mut custom_active: Vec<String> = Vec::new();

    // Agent-scoped usage_command hooks.
    for (name, agent) in agents {
        let key = harness_key(Some(&format!("acp:{name}")), Some(agents));
        if let Some(argv) = &agent.usage_command
            && agent.usage
        {
            all_commands.insert(
                key.clone(),
                UsageCommandSpec {
                    key,
                    label: None,
                    argv: argv.clone(),
                    timeout: agent.usage_timeout_secs.map(Duration::from_secs).unwrap_or(default_timeout),
                    ttl: agent.usage_ttl_secs.map(Duration::from_secs).unwrap_or(default_ttl),
                },
            );
        }
    }

    // Custom [usage.custom.<name>] hooks.
    if let Some(custom_tbl) = usage_tbl.and_then(|u| u.get("custom")).and_then(|v| v.as_table()) {
        for (name, val) in custom_tbl {
            let Some(sub) = val.as_table() else { continue };
            let enabled = sub
                .get("usage")
                .or_else(|| sub.get("enabled"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if !enabled {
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
            let label = sub
                .get("label")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);
            if let Some(l) = &label {
                custom_titles.insert(name.clone(), l.clone());
            }
            let timeout = sub
                .get("timeout_secs")
                .and_then(|v| v.as_integer())
                .filter(|&n| n > 0)
                .map(|n| Duration::from_secs(n as u64))
                .unwrap_or(default_timeout);
            let ttl = sub
                .get("ttl_secs")
                .and_then(|v| v.as_integer())
                .filter(|&n| n > 0)
                .map(|n| Duration::from_secs(n as u64))
                .unwrap_or(default_ttl);
            all_commands.insert(name.clone(), UsageCommandSpec { key: name.clone(), label, argv, timeout, ttl });
            custom_active.push(name.clone());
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
            let Some(raw) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else { continue };
            let key = if raw.starts_with("acp:") {
                harness_key(Some(raw), Some(agents))
            } else if agents.get(raw).is_some_and(|a| agy::is_binary(Path::new(&a.command))) {
                agy::KIND.into()
            } else {
                raw.to_string()
            };
            push_unique(key);
        }
    } else {
        let allowed_setting = |setting: &str| -> Option<String> {
            if let Some(aname) = setting.strip_prefix("acp:")
                && agents.get(aname).is_some_and(|a| !a.usage)
            {
                return None;
            }
            Some(harness_key(Some(setting), Some(agents)))
        };
        if let Some(k) = allowed_setting(dispatcher_harness) {
            push_unique(k);
        }
        if let Some(wh) = worker_harness
            && let Some(k) = allowed_setting(wh)
        {
            push_unique(k);
        }
        for (name, agent) in agents {
            if agent.usage {
                push_unique(harness_key(Some(&format!("acp:{name}")), Some(agents)));
            }
        }
        for cname in custom_active {
            push_unique(cname);
        }
    }

    let commands: Vec<UsageCommandSpec> = active
        .iter()
        .filter_map(|k| all_commands.get(k).cloned())
        .collect();

    UsageConfig { active_harnesses: active, custom_titles, commands }
}

/// usage.json: per harness, its windows as last read, the warnings given and the 5-hour history; and today's tokens per session.
/// Each harness keeps its own windows: one harness's reading never replaces another's.
pub struct Usage {
    path: PathBuf,
    /// rate-limits.jsonl: every reading as it came, with its time, harness and session, so the windows' course can be shown.
    log: PathBuf,
    events: Option<Arc<EventLog>>,
    data: Mutex<Value>,
    /// The dispatcher's harness: the top-level windows older clients read are its own.
    primary: OnceLock<String>,
    /// Ordered list of active harnesses derived from config (or `[usage] harnesses`). Unset in standalone unit tests.
    active: OnceLock<Vec<String>>,
    /// Configured or command-reported custom titles by harness key.
    titles: Mutex<HashMap<String, String>>,
    /// External `usage_command` runners, one per configured command source.
    commands: OnceLock<Vec<Arc<CommandUsageRunner>>>,
    cmd_wake: Arc<Notify>,
    agy: AgyState,
    codex: Mutex<HarnessCache>,
}

/// Cached quota threshold above which `summon` appends an inline non-blocking heads-up.
pub const QUOTA_HEADS_UP: f64 = 0.75;

fn model_matches_window(model: &str, wkey: &str, w: &Value) -> bool {
    let m = model.to_ascii_lowercase();
    let tag = format!(
        "{} {} {}",
        wkey.to_ascii_lowercase(),
        w["group"].as_str().unwrap_or("").to_ascii_lowercase(),
        w["label"].as_str().unwrap_or("").to_ascii_lowercase()
    );
    if tag.contains("gemini") {
        return m.contains("gemini") || (!m.contains("opus") && !m.contains("sonnet") && !m.contains("haiku") && !m.contains("fable") && !m.contains("gpt"));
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
        let mut data = read_json(&path).filter(Value::is_object).unwrap_or_else(|| json!({}));
        Usage::migrate(&mut data);
        // seen: the running totals the harness last reported per session, which give each turn's share.
        for k in ["by_harness", "seen", "agy_cache"] {
            if !data[k].is_object() {
                data[k] = json!({});
            }
        }
        Usage {
            path,
            log: state.join("rate-limits.jsonl"),
            events,
            data: Mutex::new(data),
            primary: OnceLock::new(),
            active: OnceLock::new(),
            titles: Mutex::new(HashMap::new()),
            commands: OnceLock::new(),
            cmd_wake: Arc::new(Notify::new()),
            agy: AgyState::new(state),
            codex: Mutex::new(HarnessCache::codex(state.join("codex-usage-cache.json"))),
        }
    }

    /// Drop idle in-memory transcript caches for non-default harnesses.
    pub fn evict_idle(&self) {
        self.agy.tally.lock().unwrap().evict_idle();
        self.codex.lock().unwrap().evict_idle();
    }

    /// An older usage.json held one harness's windows at the top level: they move under that harness.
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

    /// Set the dispatcher's harness key (see `harness_key`); without one, the built-in harness is the primary.
    pub fn set_primary(&self, key: &str) {
        let _ = self.primary.set(key.into());
    }

    /// Apply config-driven active harnesses, custom display titles, and external `usage_command` hooks.
    pub fn configure(&self, cfg: UsageConfig) {
        let _ = self.active.set(cfg.active_harnesses);
        if !cfg.custom_titles.is_empty() {
            let mut titles = self.titles.lock().unwrap();
            for (k, v) in cfg.custom_titles {
                titles.insert(k, v);
            }
        }
        let runners: Vec<Arc<CommandUsageRunner>> =
            cfg.commands.into_iter().map(|spec| Arc::new(CommandUsageRunner::new(spec))).collect();
        let _ = self.commands.set(runners);
    }

    /// Whether `key` is included in the configured active harnesses (defaults to true when unconfigured).
    pub fn is_harness_active(&self, key: &str) -> bool {
        match self.active.get() {
            Some(list) => list.iter().any(|k| k == key),
            None => true,
        }
    }

    /// Whether `key` is backed by a configured external `usage_command`.
    pub fn has_command(&self, key: &str) -> bool {
        self.commands.get().is_some_and(|list| list.iter().any(|r| r.spec.key == key))
    }

    fn display_title(&self, key: &str, h: &Value) -> String {
        if let Some(t) = h["title"].as_str().filter(|s| !s.is_empty()) {
            return t.to_string();
        }
        if let Some(t) = self.titles.lock().unwrap().get(key) {
            return t.clone();
        }
        harness_title(key)
    }

    /// Enable Antigravity quota polling via `agy -p /usage --output-format json`.
    pub fn enable_agy(&self, cfg: QuotaPoll) {
        let _ = self.agy.poll.set(cfg);
    }

    /// Ask any polled harness quota tracker to refresh soon (debounced by `AGY_MIN_GAP` / command TTL).
    pub fn nudge(&self) {
        if self.agy.poll.get().is_some() {
            self.agy.dirty.store(true, Ordering::Release);
            self.agy.wake.notify_one();
        }
        if self.commands.get().is_some_and(|c| !c.is_empty()) {
            self.cmd_wake.notify_one();
        }
    }

    /// Refresh Antigravity quota if configured and older than `min_age` seconds; returns whether a fresh reading landed.
    pub async fn refresh_agy(&self, min_age: f64) -> Result<bool, String> {
        let Some((windows, status)) = self.agy.fetch_if_due(min_age).await? else { return Ok(false) };
        self.set_windows(agy::KIND, windows, &status, agy::KIND);
        Ok(true)
    }

    /// Refresh all configured external `usage_command` sources concurrently with failure isolation.
    pub async fn refresh_commands(&self, force: bool) {
        let Some(runners) = self.commands.get() else { return };
        if runners.is_empty() {
            return;
        }
        let futs = runners.iter().map(|runner| async move {
            let key = runner.spec.key.clone();
            match runner.fetch_if_due(force).await {
                Ok(Some(cu)) => self.set_command_usage(&key, cu),
                Ok(None) => {}
                Err(e) => {
                    eprintln!("seimei: usage ({key}): {e}");
                    self.set_command_error(&key, &e);
                }
            }
        });
        futures_util::future::join_all(futs).await;
    }

    /// Store one external `usage_command` snapshot (windows + optional per-account rows) and clear any prior error.
    pub fn set_command_usage(&self, key: &str, cu: CommandUsage) {
        let mut windows = Map::new();
        for (idx, w) in cu.windows.iter().enumerate() {
            let mut obj = Map::new();
            obj.insert("label".into(), json!(w.name));
            obj.insert("utilization".into(), json!(w.utilization));
            if let Some(r) = w.resets_at {
                obj.insert("resets_at".into(), json!(r));
            }
            if let Some(detail) = &w.detail {
                obj.insert("detail".into(), json!(detail));
            }
            if let Some(group) = &w.group {
                obj.insert("group".into(), json!(group));
            }
            obj.insert("order".into(), json!(idx));
            windows.insert(w.key.clone(), Value::Object(obj));
        }
        let accounts: Vec<Value> = cu
            .accounts
            .iter()
            .map(|acct| {
                let awins: Vec<Value> = acct
                    .windows
                    .iter()
                    .enumerate()
                    .map(|(idx, w)| {
                        let mut obj = Map::new();
                        obj.insert("key".into(), json!(w.key));
                        obj.insert("label".into(), json!(w.name));
                        obj.insert("utilization".into(), json!(w.utilization));
                        if let Some(r) = w.resets_at {
                            obj.insert("resets_at".into(), json!(r));
                        }
                        if let Some(detail) = &w.detail {
                            obj.insert("detail".into(), json!(detail));
                        }
                        obj.insert("order".into(), json!(idx));
                        Value::Object(obj)
                    })
                    .collect();
                let mut aobj = Map::new();
                aobj.insert("name".into(), json!(acct.name));
                if let Some(detail) = &acct.detail {
                    aobj.insert("detail".into(), json!(detail));
                }
                aobj.insert("windows".into(), Value::Array(awins));
                Value::Object(aobj)
            })
            .collect();

        if let Some(label) = &cu.label {
            self.titles.lock().unwrap().insert(key.to_string(), label.clone());
        }

        let line = json!({"t": (now() * 10.0).round() / 10.0, "from": "command", "harness": key, "status": "allowed", "windows": windows});
        if let Err(e) = append_line(&self.log, &line.to_string()) {
            eprintln!("seimei: usage: {}: {e}", self.log.display());
        }

        let mut d = self.data.lock().unwrap();
        Usage::entry(&mut d, key)["windows"] = Value::Object(windows.clone());
        for (wkey, w) in &windows {
            let Some(used) = w["utilization"].as_f64() else { continue };
            let resets = w["resets_at"].as_f64().filter(|&r| r > 0.0);
            if let Some(r) = resets.filter(|_| wkey == "five_hour") {
                peak(&mut Usage::entry(&mut d, key)["history"], r, used);
            }
            let label = Usage::warn_label(&d, key, window_label(wkey, w));
            self.warn(&mut d, key, wkey, &label, used, resets);
        }
        let h = Usage::entry(&mut d, key);
        if let Some(label) = cu.label {
            h["title"] = json!(label);
        }
        if accounts.is_empty() {
            h.as_object_mut().map(|m| m.shift_remove("accounts"));
        } else {
            h["accounts"] = Value::Array(accounts);
        }
        if let Some(m) = h.as_object_mut() {
            m.shift_remove("error");
            m.shift_remove("error_at");
        }
        h["source"] = json!("command");
        h["status"] = json!("allowed");
        h["updated"] = json!(now());
        self.flush_locked(d);
    }

    /// Record a command hook failure without clobbering any previously cached reading for `key`.
    pub fn set_command_error(&self, key: &str, err: &str) {
        let mut d = self.data.lock().unwrap();
        let h = Usage::entry(&mut d, key);
        h["source"] = json!("command");
        h["error"] = json!(err);
        h["error_at"] = json!(now());
        self.flush_locked(d);
    }

    /// Background task: poll Antigravity and configured external `usage_command` sources on startup, periodically, and on nudge.
    pub async fn poll_loop(self: Arc<Self>) {
        let has_agy = self.agy.poll.get().is_some();
        let has_cmds = self.commands.get().is_some_and(|c| !c.is_empty());
        if !has_agy && !has_cmds {
            return;
        }
        let cmd_tick = self
            .commands
            .get()
            .and_then(|list| list.iter().map(|r| r.spec.ttl).min())
            .map(|d| d.max(Duration::from_secs(30)))
            .unwrap_or(AGY_POLL);
        let tick = if has_agy { AGY_POLL.min(cmd_tick) } else { cmd_tick };

        if has_agy && let Err(e) = self.refresh_agy(0.0).await {
            eprintln!("seimei: usage: {e}");
        }
        if has_cmds {
            self.refresh_commands(false).await;
        }
        loop {
            tokio::select! {
                _ = tokio::time::sleep(tick) => {
                    if has_agy && self.agy.is_dirty()
                        && let Err(e) = self.refresh_agy(AGY_MIN_GAP).await
                    {
                        eprintln!("seimei: usage: {e}");
                    }
                    if has_cmds {
                        self.refresh_commands(false).await;
                    }
                }
                _ = self.agy.wake.notified(), if has_agy => {
                    if let Err(e) = self.refresh_agy(AGY_MIN_GAP).await {
                        eprintln!("seimei: usage: {e}");
                    }
                }
                _ = self.cmd_wake.notified(), if has_cmds => {
                    self.refresh_commands(false).await;
                }
            }
        }
    }

    fn roll(d: &mut Value) {
        if d["today"]["date"] != today() {
            d["today"] = json!({"date": today(), "sessions": {}});
        }
    }

    /// One harness's entry in usage.json, made on first use.
    fn entry<'a>(d: &'a mut Value, key: &str) -> &'a mut Value {
        let h = &mut d["by_harness"][key];
        for k in ["windows", "history", "warned"] {
            if !h[k].is_object() {
                h[k] = json!({});
            }
        }
        h
    }

    /// The harness the top-level windows show: the primary once it has a reading, else the first active or most recently read one.
    fn main_key(&self, d: &Value) -> Option<String> {
        let by = d["by_harness"].as_object()?;
        let has_data = |h: &Value| {
            h["windows"].as_object().is_some_and(|w| !w.is_empty())
                || h["accounts"].as_array().is_some_and(|a| !a.is_empty())
        };
        let primary = self.primary.get().map_or(harness::KIND, String::as_str);
        if self.is_harness_active(primary) && by.get(primary).is_some_and(has_data) {
            return Some(primary.into());
        }
        if let Some(active) = self.active.get() {
            if let Some(k) = active.iter().find(|k| by.get(k.as_str()).is_some_and(has_data)) {
                return Some(k.clone());
            }
            if let Some(k) = active.iter().find(|k| self.has_command(k)) {
                return Some(k.clone());
            }
            return None;
        }
        let updated = |h: &Value| h["updated"].as_f64().unwrap_or(0.0);
        by.iter()
            .filter(|(_, h)| has_data(h))
            .max_by(|a, b| updated(a.1).total_cmp(&updated(b.1)))
            .map(|(k, _)| k.clone())
    }

    fn snap(&self, d: &mut Value) -> Value {
        Usage::roll(d);
        let at = now();
        let main = self.main_key(d);
        let primary = self.primary.get().map_or(harness::KIND, String::as_str);
        let keys: Vec<String> = if let Some(active) = self.active.get() {
            active.clone()
        } else {
            let mut ks: Vec<String> = main.iter().cloned().collect();
            ks.extend(
                d["by_harness"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.keys())
                    .filter(|k| main.as_ref() != Some(k))
                    .cloned(),
            );
            ks
        };
        let mut by = Map::new();
        for k in keys {
            let h = &d["by_harness"][&k];
            let mut windows = h["windows"].clone();
            if !windows.is_object() {
                windows = json!({});
            }
            let has_windows = windows.as_object().is_some_and(|w| !w.is_empty());
            let raw_accounts = h["accounts"].as_array().cloned().unwrap_or_default();
            let has_accounts = !raw_accounts.is_empty();
            let has_error = h["error"].as_str().is_some_and(|e| !e.is_empty());
            let is_cmd = self.has_command(&k);
            if !has_windows && !has_accounts && !has_error && !is_cmd {
                continue;
            }
            // Hide an unconfigured/legacy non-primary harness whose every window has expired and whose reading is over a day old.
            if self.active.get().is_none() && k != primary && main.as_deref() != Some(k.as_str()) && has_windows {
                let mut all_expired = true;
                for w in windows.as_object().into_iter().flat_map(|m| m.values()) {
                    match w["resets_at"].as_f64() {
                        Some(r) if r > 0.0 && r <= at => {}
                        _ => {
                            all_expired = false;
                            break;
                        }
                    }
                }
                if all_expired && !h["updated"].as_f64().is_some_and(|u| u > at - 86400.0) {
                    continue;
                }
            }
            // A window past its reset has started over; the next reading fills it in.
            for (wkey, w) in windows.as_object_mut().into_iter().flat_map(|m| m.iter_mut()) {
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
            let pools = group_quota_pools(windows.as_object().expect("windows is an object"));
            let accounts: Vec<Value> = raw_accounts
                .into_iter()
                .map(|mut acct| {
                    if let Some(awins) = acct["windows"].as_array_mut() {
                        for w in awins.iter_mut() {
                            let wkey = w["key"].as_str().unwrap_or("").to_string();
                            if w["resets_at"].as_f64().is_some_and(|r| r > 0.0 && r <= at) {
                                w["utilization"] = json!(0.0);
                                w["stale"] = json!(true);
                            }
                            if let Some(used) = w["utilization"].as_f64() {
                                let span = window_span_sec(&wkey, w);
                                w["tone"] = json!(tone_hi(used, 0.8, 0.9));
                                w["span_sec"] = json!(span as u64);
                                w["projection"] =
                                    burn_projection(used, w["resets_at"].as_f64().unwrap_or(0.0), span, at)
                                        .unwrap_or(Value::Null);
                            }
                        }
                    }
                    acct
                })
                .collect();
            let has_wk = windows["seven_day"]["resets_at"].as_f64().is_some_and(|r| r > 0.0);
            let title = self.display_title(&k, h);
            let mut entry = Map::new();
            entry.insert("title".into(), json!(title));
            entry.insert("source".into(), if is_cmd && h["source"].is_null() { json!("command") } else { h["source"].clone() });
            entry.insert("windows".into(), windows);
            entry.insert("status".into(), h["status"].clone());
            entry.insert("updated".into(), h["updated"].clone());
            entry.insert("pools".into(), json!(pools));
            entry.insert("week_label".into(), json!(week_label(has_wk)));
            if !accounts.is_empty() {
                entry.insert("accounts".into(), Value::Array(accounts));
            }
            if has_error {
                entry.insert("error".into(), h["error"].clone());
                entry.insert("error_at".into(), h["error_at"].clone());
            }
            by.insert(k, Value::Object(entry));
        }
        let order: Vec<String> = if let Some(active) = self.active.get() {
            active.clone()
        } else {
            by.keys().cloned().collect()
        };
        let top = main
            .as_ref()
            .and_then(|k| by.get(k))
            .cloned()
            .unwrap_or_else(|| json!({"windows": {}, "pools": [], "week_label": "7 days"}));
        json!({
            "type": "usage",
            "harness": main,
            "order": order,
            "source": top["source"],
            "windows": top["windows"],
            "pools": top["pools"],
            "accounts": top.get("accounts").cloned().unwrap_or(Value::Null),
            "error": top.get("error").cloned().unwrap_or(Value::Null),
            "week_label": top["week_label"],
            "status": top["status"],
            "updated": top["updated"],
            "by_harness": by,
            "today": d["today"],
        })
    }

    /// The Usage tab's view.
    pub fn snapshot(&self) -> Value {
        self.snap(&mut self.data.lock().unwrap())
    }

    /// The built-in harness's weekly reset, for the cost summary's week.
    pub fn week_resets(&self) -> Option<f64> {
        self.week_resets_for(harness::KIND)
    }

    /// One harness's active weekly reset timestamp, when known.
    pub fn week_resets_for(&self, key: &str) -> Option<f64> {
        let d = self.data.lock().unwrap();
        d["by_harness"][key]["windows"]["seven_day"]["resets_at"].as_f64().filter(|&r| r > 0.0)
    }

    /// One harness's weekly quota utilization fraction, when active and not past reset.
    pub fn week_utilization_for(&self, key: &str) -> Option<f64> {
        let d = self.data.lock().unwrap();
        let w = &d["by_harness"][key]["windows"]["seven_day"];
        let util = w["utilization"].as_f64()?;
        let at = now();
        if w["resets_at"].as_f64().is_some_and(|r| r > 0.0 && r <= at) {
            return Some(0.0);
        }
        Some(util)
    }

    /// Non-blocking inline quota heads-up from already-cached windows when any matching active window is >= 75% used.
    pub fn quota_heads_up(&self, harness_key: &str, model: &str) -> Option<String> {
        self.quota_heads_up_at(harness_key, model, now())
    }

    /// Like `quota_heads_up`, with an explicit timestamp for deterministic tests.
    pub fn quota_heads_up_at(&self, harness_key: &str, model: &str, at: f64) -> Option<String> {
        let d = self.data.lock().unwrap();
        let windows = d["by_harness"][harness_key]["windows"].as_object()?;
        let mut hits = vec![];
        for (wkey, w) in windows {
            let Some(used) = w["utilization"].as_f64() else { continue };
            if used < QUOTA_HEADS_UP {
                continue;
            }
            let resets = w["resets_at"].as_f64().filter(|&r| r > 0.0);
            if resets.is_some_and(|r| r <= at) {
                continue;
            }
            if !model_matches_window(model, wkey, w) {
                continue;
            }
            let label = window_label(wkey, w);
            let reset_part = match resets {
                Some(r) => format!(" (resets {})", local_time(r, "%a %H:%M")),
                None => String::new(),
            };
            hits.push(format!("{label} window {}% used{reset_part}", pct(used)));
        }
        if hits.is_empty() { None } else { Some(format!("Quota heads-up: {}.", hits.join(", "))) }
    }

    /// All-time spend per session id across non-default harnesses (Antigravity and Codex).
    pub fn extra_sessions(&self, agy_root: &Path, codex_root: &Path) -> HashMap<String, Spend> {
        let mut out = self.agy.tally.lock().unwrap().all_sessions(agy_root);
        for (sid, s) in self.codex.lock().unwrap().all_sessions(codex_root) {
            out.entry(sid).or_default().merge(&s);
        }
        out
    }

    /// Releases the `data` lock before performing disk `fsync` and SSE flash.
    fn flush_locked(&self, mut d: std::sync::MutexGuard<'_, Value>) {
        let snap = self.events.as_ref().map(|_| self.snap(&mut d));
        let copy = d.clone();
        drop(d);
        save_json(&self.path, &copy);
        if let (Some(ev), Some(s)) = (&self.events, snap) {
            ev.flash(s);
        }
    }

    /// A window's label for a warning: with the harness's name when another harness has readings too.
    fn warn_label(d: &Value, key: &str, label: String) -> String {
        let others = d["by_harness"].as_object().is_some_and(|m| m.keys().any(|k| k != key));
        if others { format!("{} {label}", harness_title(key)) } else { label }
    }

    /// Replace one harness's windows from a complete provider snapshot (e.g. Antigravity's `/usage`).
    pub fn set_windows(&self, key: &str, windows: Map<String, Value>, status: &str, from: &str) {
        let line = json!({"t": (now() * 10.0).round() / 10.0, "from": from, "harness": key, "status": status, "windows": windows});
        if let Err(e) = append_line(&self.log, &line.to_string()) {
            eprintln!("seimei: usage: {}: {e}", self.log.display());
        }
        let mut d = self.data.lock().unwrap();
        Usage::entry(&mut d, key)["windows"] = Value::Object(windows.clone());
        for (wkey, w) in &windows {
            let Some(used) = w["utilization"].as_f64() else { continue };
            let resets = w["resets_at"].as_f64().filter(|&r| r > 0.0);
            if let Some(r) = resets.filter(|_| wkey == "five_hour") {
                peak(&mut Usage::entry(&mut d, key)["history"], r, used);
            }
            let label = Usage::warn_label(&d, key, window_label(wkey, w));
            self.warn(&mut d, key, wkey, &label, used, resets);
        }
        let h = Usage::entry(&mut d, key);
        h["source"] = json!(key);
        h["status"] = json!(status);
        h["updated"] = json!(now());
        self.flush_locked(d);
    }

    /// From a rate-limit event of one harness (from: the dispatcher, "seimei", or a shikigami's name; session: its session id): every window's share used and its reset.
    /// Each reading is also appended to rate-limits.jsonl.
    pub fn limit(&self, raw: &Value, key: &str, from: &str, session: &str) {
        let line =
            json!({"t": (now() * 10.0).round() / 10.0, "from": from, "harness": key, "session": session, "info": raw});
        if let Err(e) = append_line(&self.log, &line.to_string()) {
            eprintln!("seimei: usage: {}: {e}", self.log.display());
        }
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
            let h = Usage::entry(&mut d, key);
            h["windows"][&wkey] = json!({"utilization": w["utilization"], "resets_at": w["resetsAt"]});
            if let Some(r) = resets.filter(|_| wkey == "five_hour") {
                peak(&mut h["history"], r, used);
            }
            let label = Usage::warn_label(&d, key, name(&wkey));
            self.warn(&mut d, key, &wkey, &label, used, resets);
        }
        let h = Usage::entry(&mut d, key);
        h["source"] = Value::Null;
        h["status"] = raw["status"].clone();
        h["updated"] = json!(now());
        self.flush_locked(d);
    }

    /// One chat note per threshold per window period.
    fn warn(&self, d: &mut Value, key: &str, wkey: &str, label: &str, used: f64, resets: Option<f64>) {
        let h = Usage::entry(d, key);
        let mut warned = h["warned"][wkey].clone();
        if warned["resets_at"].as_f64() != resets || !warned["at"].is_array() {
            warned = json!({"resets_at": resets, "at": []});
        }
        let at = warned["at"].as_array_mut().expect("an array");
        let new: Vec<f64> =
            WARN_AT.iter().copied().filter(|&l| used >= l && !at.iter().any(|a| a.as_f64() == Some(l))).collect();
        if !new.is_empty() {
            at.extend(new.iter().map(|l| json!(l)));
            let when = resets.map_or_else(|| "later".into(), |r| local_time(r, "%H:%M"));
            let text = format!("{label} {:.0}% used, resets {when}.", used * 100.0);
            let clock = resets.map_or_else(|| json!([]), |r| json!([[r, when]]));
            if let Some(ev) = &self.events {
                let _ = ev.add(json!({"type": "system", "level": "warn", "text": text, "clock": clock}));
            }
        }
        h["warned"][wkey] = warned;
    }

    /// Add one finished turn's tokens to today's tally. key: the session's harness (see `harness_key`).
    /// A session seen for the first time only counts when it is fresh; otherwise its totals hold history from before seimei watched it.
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
        let seen = d["seen"].as_object_mut().expect("seen is an object");
        let base = seen.shift_remove(session).or(fresh.then(|| json!({})));
        seen.insert(session.into(), Value::Object(totals.clone()));
        cap_map(seen, 300);
        let Some(base) = base else {
            let copy = d.clone();
            drop(d);
            save_json(&self.path, &copy);
            return;
        };
        let mut turn: Vec<(String, i64)> =
            totals.iter().map(|(k, v)| (k.clone(), v.as_i64().unwrap_or(0) - base[k].as_i64().unwrap_or(0))).collect();
        if turn.iter().any(|t| t.1 < 0) {
            // The totals were reset, e.g. by /clear.
            turn = totals.iter().map(|(k, v)| (k.clone(), v.as_i64().unwrap_or(0))).collect();
        }
        Usage::roll(&mut d);
        let slot = {
            let sessions = d["today"]["sessions"].as_object().expect("today.sessions is an object");
            session_slot(sessions, label, key)
        };
        let s = &mut d["today"]["sessions"][&slot];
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

    /// Seed any harness-specific prompt-cache tracker when resuming a session.
    pub fn on_session_resume(&self, harness: &str, session: &str) {
        if harness == agy::KIND {
            self.seed_agy_cache(None, session);
        }
    }

    /// Return any harness-specific prompt-cache invalidation notices after a turn.
    pub fn check_prompt_cache(&self, harness: &str, session: &str) -> Vec<String> {
        if harness == agy::KIND { self.check_agy_cache(None, session) } else { vec![] }
    }

    /// Seed the cache tracker for a resumed Antigravity session if not yet tracked, so historical steps do not spam.
    pub fn seed_agy_cache(&self, root: Option<&Path>, session: &str) {
        if session.is_empty() {
            return;
        }
        if self.data.lock().unwrap()["agy_cache"].get(session).is_some() {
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
        let Ok(val) = serde_json::to_value(AgyCacheState { step: last, prior_totals }) else { return };
        let mut d = self.data.lock().unwrap();
        let cache = d["agy_cache"].as_object_mut().expect("agy_cache is an object");
        if cache.contains_key(session) {
            return;
        }
        cache.insert(session.into(), val);
        cap_map(cache, 300);
        let copy = d.clone();
        drop(d);
        save_json(&self.path, &copy);
    }

    /// Check new `PLANNER_RESPONSE` steps for an Antigravity session and return any prompt cache invalidation notices.
    pub fn check_agy_cache(&self, root: Option<&Path>, session: &str) -> Vec<String> {
        if session.is_empty() {
            return vec![];
        }
        let prev_state: Option<AgyCacheState> = {
            let d = self.data.lock().unwrap();
            d["agy_cache"].get(session).and_then(|v| serde_json::from_value(v.clone()).ok())
        };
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
            let cur_total = cur.input_tokens + cur.cache_read_tokens;
            push_agy_prior(&mut prior_totals, prev_total, cur_total);
        }
        if let Some(last) = steps.last().cloned()
            && let Ok(val) = serde_json::to_value(AgyCacheState { step: last, prior_totals })
        {
            let mut d = self.data.lock().unwrap();
            let cache = d["agy_cache"].as_object_mut().expect("agy_cache is an object");
            cache.shift_remove(session);
            cache.insert(session.into(), val);
            cap_map(cache, 300);
            save_json(&self.path, &*d);
        }
        notices
    }

    /// Every session's tokens today, largest output first: seimei's and the user's own, from each active harness's transcripts on this server.
    /// A harness with no transcripts here counts from the turns seimei saw. agy_root: Antigravity's data folder. Blocking: it reads files.
    fn today_rows(&self, cost: &Cost, agy_root: &Path, own: &Own) -> Vec<Row> {
        let day = crate::cost::day_start(now());
        let mut rows = vec![];
        if self.is_harness_active(harness::KIND) {
            cost.refresh();
            push_summary_rows(harness::KIND, &cost.rollup(day, day).sessions_day, own, None, &mut rows);
        }
        if self.is_harness_active(agy::KIND) {
            push_summary_rows(
                agy::KIND,
                &self.agy.tally.lock().unwrap().rollup(agy_root, day, day).sessions_day,
                own,
                Some(agy_root),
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

    fn harness_week_window(&self, key: &str, at: f64) -> (f64, bool, Option<f64>) {
        let resets = self.week_resets_for(key).filter(|&r| r > at);
        let util = self.week_utilization_for(key);
        match resets {
            Some(r) => (r - 7.0 * 86400.0, true, util),
            None => (at - 7.0 * 86400.0, false, None),
        }
    }

    /// Collect rollups and weekly window metadata for configured active transcript-backed harnesses.
    fn harness_rollups(
        &self,
        cost: &Cost,
        agy_root: &Path,
        codex_root: &Path,
        at: f64,
        day: f64,
    ) -> Vec<HarnessWindow> {
        let make = |key: &'static str, explicit_ttl: bool, rollup: HarnessRollup| {
            let (week, has_wk, wk_util) = self.harness_week_window(key, at);
            HarnessWindow { key, week, has_wk, wk_util, explicit_ttl, rollup }
        };
        let keys: Vec<&'static str> = if let Some(active) = self.active.get() {
            active
                .iter()
                .filter_map(|k| match k.as_str() {
                    k if k == harness::KIND => Some(harness::KIND),
                    k if k == agy::KIND => Some(agy::KIND),
                    CODEX_KIND => Some(CODEX_KIND),
                    _ => None,
                })
                .collect()
        } else {
            vec![harness::KIND, agy::KIND, CODEX_KIND]
        };
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            let (wk, _, _) = self.harness_week_window(key, at);
            match key {
                k if k == harness::KIND => {
                    cost.refresh();
                    out.push(make(harness::KIND, true, cost.rollup(day, wk)));
                }
                k if k == agy::KIND => {
                    out.push(make(agy::KIND, false, self.agy.tally.lock().unwrap().rollup(agy_root, day, wk)));
                }
                CODEX_KIND => {
                    let codex_rollup = if codex_root.as_os_str().is_empty() {
                        HarnessRollup::default()
                    } else {
                        self.codex.lock().unwrap().rollup(codex_root, day, wk)
                    };
                    out.push(make(CODEX_KIND, false, codex_rollup));
                }
                _ => {}
            }
        }
        out
    }

    /// Today per harness and per session, for the Usage tab. own: seimei's sessions by id. Blocking: it reads files.
    pub fn today(&self, cost: &Cost, agy_root: &Path, own: &Own) -> Value {
        self.today_enriched(cost, agy_root, Path::new(""), own, &HashMap::new())
    }

    /// Enriched day and week session payloads per harness, keeping top-level today fields for older clients.
    pub fn today_enriched(
        &self,
        cost: &Cost,
        agy_root: &Path,
        codex_root: &Path,
        own: &Own,
        meta: &HashMap<String, SessionMeta>,
    ) -> Value {
        self.today_enriched_with(cost, agy_root, codex_root, own, |_| meta.clone())
    }

    /// Like `today_enriched`, computing `SessionMeta` only for session IDs present in the day/week rollups.
    pub fn today_enriched_with(
        &self,
        cost: &Cost,
        agy_root: &Path,
        codex_root: &Path,
        own: &Own,
        meta_for: impl FnOnce(&std::collections::HashSet<String>) -> HashMap<String, SessionMeta>,
    ) -> Value {
        let at = now();
        let day = crate::cost::day_start(at);
        let rollups = self.harness_rollups(cost, agy_root, codex_root, at, day);
        let mut wanted = std::collections::HashSet::new();
        for h in &rollups {
            for s in h.rollup.sessions_day.iter().chain(h.rollup.sessions_week.iter()) {
                wanted.insert(s.sid.clone());
            }
        }
        let meta = &meta_for(&wanted);

        // Top-level rows for backward compatibility with older clients.
        let mut rows = vec![];
        for h in &rollups {
            let agy = (h.key == agy::KIND).then_some(agy_root);
            push_summary_rows(h.key, &h.rollup.sessions_day, own, agy, &mut rows);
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
                *h = json!({"title": harness_title(&r.harness), "sessions": 0, "usd": null, "calls": 0,
                    "input": 0, "output": 0, "cache_read": 0, "cache_write": 0});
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

        // Enriched per-harness day and week session lists.
        let mut by_harness = Map::new();
        for h in &rollups {
            if !h.rollup.has_data() {
                continue;
            }
            let wk_usd: f64 = h.rollup.week_models.values().map(|s| s.usd).sum();
            let proj_full = projected_full_week(wk_usd, h.wk_util);
            let agy = (h.key == agy::KIND).then_some(agy_root);
            let wlabel = week_label(h.has_wk);
            let (day_rows, day_split) =
                enrich_sessions(h.key, &h.rollup.sessions_day, own, agy, meta, proj_full, "today");
            let (week_rows, week_split) =
                enrich_sessions(h.key, &h.rollup.sessions_week, own, agy, meta, proj_full, &wlabel.to_lowercase());
            by_harness.insert(
                h.key.into(),
                json!({
                    "title": harness_title(h.key),
                    "day_start": day,
                    "week_start": h.week,
                    "has_weekly_quota": h.has_wk,
                    "week_label": wlabel,
                    "day": day_rows,
                    "week": week_rows,
                    "day_split": day_split,
                    "week_split": week_split,
                }),
            );
        }

        let sessions: Vec<Value> = rows.iter().map(Row::json).collect();
        let order: Vec<String> = self
            .active
            .get()
            .cloned()
            .unwrap_or_else(|| by_harness.keys().cloned().collect());
        json!({
            "type": "usage_today",
            "day_start": day,
            "order": order,
            "harnesses": harnesses,
            "sessions": sessions,
            "by_harness": by_harness,
        })
    }

    /// Multi-harness API-equivalent cost and cache telemetry payload for `/api/cost`.
    /// Preserves top-level built-in fields for older clients and adds `by_harness` for all active harnesses.
    pub fn cost_all(&self, cost: &Cost, agy_root: &Path, codex_root: &Path, own: &Own) -> Value {
        let at = now();
        let day = crate::cost::day_start(at);
        let rollups = self.harness_rollups(cost, agy_root, codex_root, at, day);
        let mut doc = if let Some(builtin) = rollups.iter().find(|h| h.key == harness::KIND) {
            cost.summary_from(&builtin.rollup, day, builtin.week, builtin.has_wk)
        } else {
            json!({
                "harness": null,
                "day_start": day,
                "all": {"usd": 0.0, "messages": 0, "input": 0, "output": 0, "cache_read": 0, "cache_write": 0},
            })
        };
        let mut by_harness = Map::new();
        for h in &rollups {
            if !h.rollup.has_data() {
                continue;
            }
            let agy = (h.key == agy::KIND).then_some(agy_root);
            by_harness.insert(h.key.into(), rollup_cost_json(h, day, own, agy));
        }
        let order: Vec<String> = self
            .active
            .get()
            .cloned()
            .unwrap_or_else(|| by_harness.keys().cloned().collect());
        doc["order"] = json!(order);
        doc["by_harness"] = Value::Object(by_harness);
        doc
    }

    /// Plain text for the dispatcher's usage tool. own: seimei's sessions by id, to name them.
    pub fn report(&self, cost: Option<&Cost>, own: &Own) -> String {
        let snap = self.snapshot();
        let by = snap["by_harness"].as_object().cloned().unwrap_or_default();
        let several = by.len() > 1;
        let mut lines = vec![];
        for (key, h) in &by {
            let title = h["title"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| harness_title(key));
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
                let reset_part = match w["resets_at"].as_f64().filter(|&r| r > 0.0) {
                    Some(r) => format!(", resets {}", local_time(r, "%a %H:%M")),
                    None => String::new(),
                };
                let detail_part = match w["detail"].as_str().filter(|s| !s.is_empty()) {
                    Some(d) => format!(" ({d})"),
                    None => String::new(),
                };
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

    /// Today's totals per harness, then the sessions of each harness the API-price lines below leave out.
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

    /// What each session spent this window and today, and the price of 1% of the 5-hour window.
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
            let h = &d["by_harness"][harness::KIND];
            (h["windows"]["five_hour"].clone(), h["history"].clone())
        };
        let start = five["resets_at"].as_f64().filter(|&r| r > at).map(|r| r - FIVE);
        let mut windows: Vec<(String, f64, f64, f64)> = vec![];
        if let Some(s) = start {
            windows.push(("This window".into(), s, at, five["utilization"].as_f64().unwrap_or(0.0)));
        }
        let mut ends: Vec<(i64, f64)> = (history.as_object().into_iter().flatten())
            .filter_map(|(k, v)| Some((k.parse().ok()?, v.as_f64().unwrap_or(0.0))))
            .collect();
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
            let mut rows: Vec<(String, crate::cost::Spend)> = c.sessions(a, f64::INFINITY).into_iter().collect();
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
    (u >= 0.05 && usd_week > 0.0).then(|| usd_week / u)
}

fn yield_json(usd_week: f64, weekly_util: Option<f64>) -> Value {
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let at_100 = projected_full_week(usd_week, weekly_util).map(r2);
    let per_pct = weekly_util.filter(|&u| u >= 0.05).map(|u| r2(usd_week / (u * 100.0)));
    json!({
        "usd_week": r2(usd_week),
        "weekly_utilization": weekly_util,
        "at_100_pct": at_100,
        "per_pct": per_pct,
    })
}

fn cache_hit_pct(s: &Spend) -> f64 {
    let total_in = s.input + s.cache_read + s.cache_write;
    if total_in == 0 {
        return 100.0;
    }
    ((s.cache_read as f64 / total_in as f64) * 1000.0).round() / 10.0
}

fn cap_map(map: &mut Map<String, Value>, max: usize) {
    while map.len() > max {
        let Some(first) = map.keys().next().cloned() else { break };
        map.shift_remove(&first);
    }
}

struct HarnessWindow {
    key: &'static str,
    week: f64,
    has_wk: bool,
    wk_util: Option<f64>,
    explicit_ttl: bool,
    rollup: HarnessRollup,
}

fn rollup_cost_json(h: &HarnessWindow, day: f64, own: &Own, agy_root: Option<&Path>) -> Value {
    let day_j = enrich_period_json(HarnessRollup::period_json(&h.rollup.day_models));
    let week_j = enrich_period_json(HarnessRollup::period_json(&h.rollup.week_models));
    let all_j = enrich_period_json(HarnessRollup::period_json(&h.rollup.all_models));
    let wk_usd = week_j["usd"].as_f64().unwrap_or(0.0);
    let flagged_day = flagged_sessions(h.key, &h.rollup.sessions_day, own, agy_root);
    let flagged_week = flagged_sessions(h.key, &h.rollup.sessions_week, own, agy_root);
    json!({
        "title": harness_title(h.key),
        "day_start": day,
        "week_start": h.week,
        "has_weekly_quota": h.has_wk,
        "week_label": week_label(h.has_wk),
        "first_ts": h.rollup.first_ts,
        "prices_checked": if h.explicit_ttl { crate::cost::PRICES_CHECKED } else { HarnessRollup::prices_checked() },
        "estimated": !h.explicit_ttl,
        "weekly_utilization": h.wk_util,
        "yield": yield_json(wk_usd, h.wk_util),
        "day": day_j,
        "week": week_j,
        "all": all_j,
        "cache": {
            "ttl_kind": if h.explicit_ttl { "explicit" } else { "lru" },
            "day": enrich_cache_json(h.rollup.cache_day.to_json(h.explicit_ttl, flagged_day)),
            "week": enrich_cache_json(h.rollup.cache_week.to_json(h.explicit_ttl, flagged_week)),
        },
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
    let mut total_usd = 0.0;
    let mut yours_usd = 0.0;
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
    let mut out: Vec<Value> = sessions
        .iter()
        .zip(owners)
        .map(|(s, (name, who))| {
            let m = meta.get(&s.sid);
            let state = m
                .map(|m| match m.state.as_str() {
                    "starting" | "running" => "working".to_string(),
                    "" => "idle".to_string(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "idle".to_string());
            let model = m.filter(|m| !m.model.is_empty()).map_or_else(|| s.model.clone(), |m| m.model.clone());
            let effort = m.filter(|m| !m.effort.is_empty()).map_or_else(|| s.effort.clone(), |m| m.effort.clone());
            let cwd = m.filter(|m| !m.cwd.is_empty()).map_or_else(|| s.cwd.clone(), |m| m.cwd.clone());
            let wall_sec = m
                .filter(|m| m.wall_sec > 0.0)
                .map_or_else(|| (s.last_ts - s.first_ts).max(0.0), |m| m.wall_sec)
                .round();
            let busy_sec = m.map_or(0.0, |m| m.busy_sec).round();
            let followups = m.map_or(0, |m| m.followups);
            let by_seimei = m.map_or(0, |m| m.followups_seimei);
            let by_user = m.map_or(0, |m| m.followups_user);
            let asks = m.map_or(0, |m| m.asks);
            let usd = r2(s.spend.usd);
            let hit_pct = cache_hit_pct(&s.spend);
            let c_tone = tone_lo(hit_pct, 55.0, 75.0);
            let weekly_share =
                proj_full.filter(|&p| p > 0.0 && s.spend.usd > 0.0).map(|p| r1((s.spend.usd / p) * 100.0));
            let mut share_parts = Vec::new();
            if let Some(w) = weekly_share.filter(|&w| w > 0.0) {
                let wf = if w < 10.0 { format!("{w:.1}") } else { format!("{}", w.round() as i64) };
                share_parts.push(format!("~{wf}% weekly"));
            }
            if total_usd > 0.0 {
                let sh = ((usd / total_usd) * 100.0).round().max(1.0) as i64;
                share_parts.push(format!("{sh}% {scope_label}"));
            }
            let time_text = if wall_sec > 0.0 || busy_sec > 0.0 {
                if busy_sec > 0.0 {
                    format!("{}, busy {}", fmt_dur(wall_sec), fmt_dur(busy_sec))
                } else {
                    fmt_dur(wall_sec)
                }
            } else {
                String::new()
            };
            json!({
                "harness": harness_key,
                "id": s.sid,
                "name": name,
                "who": who,
                "worker_id": m.and_then(|m| m.worker_id.clone()),
                "thread_id": m.and_then(|m| m.thread_id.clone()),
                "state": state,
                "model": model,
                "display_model": fmt_model(&model),
                "short_model": short_model(&model),
                "effort": effort,
                "context": m.map_or_else(String::new, |m| m.context.clone()),
                "cwd": cwd,
                "source": (who == "yours").then_some("Terminal session"),
                "wall_sec": wall_sec,
                "busy_sec": busy_sec,
                "time_text": time_text,
                "reopened": m.is_some_and(|m| m.reopened),
                "followups": followups,
                "followups_by": {
                    "seimei": by_seimei,
                    "user": by_user,
                },
                "asks": asks,
                "reopened_text": reopened_text(who, followups, by_seimei, by_user, asks),
                "calls": s.spend.calls,
                "input": s.spend.input,
                "cache_read": s.spend.cache_read,
                "cache_write": s.spend.cache_write,
                "output": s.spend.output,
                "tokens": {
                    "input": s.spend.input,
                    "cache_read": s.spend.cache_read,
                    "cache_write": s.spend.cache_write,
                    "output": s.spend.output,
                },
                "usd": usd,
                "cache_hit_pct": hit_pct,
                "cache_pct": fmt_rate_pct(hit_pct),
                "cache_tone": c_tone,
                "role_label": session_role_label(who, &state, c_tone),
                "weekly_quota_share_pct": weekly_share,
                "share_text": share_parts.join(", "),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        let au = a["usd"].as_f64().unwrap_or(0.0);
        let bu = b["usd"].as_f64().unwrap_or(0.0);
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
    let split = json!({
        "yours_usd": r2(yours_usd),
        "agents_usd": r2((total_usd - yours_usd).max(0.0)),
    });
    (out, split)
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
    items
        .into_iter()
        .map(|(id, name, model, hit_rate, total_in)| {
            let pct_val = hit_rate * 100.0;
            json!({
                "id": id,
                "name": name,
                "model": model,
                "display_model": fmt_model(&model),
                "hit_rate": (hit_rate * 10000.0).round() / 10000.0,
                "cache_pct": fmt_rate_pct(pct_val),
                "cache_tone": tone_lo(pct_val, 55.0, 75.0),
                "total_in": total_in,
            })
        })
        .collect()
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

/// Format a raw model id into a human-readable product name.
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
    match (key, w["window"].as_str().unwrap_or("")) {
        ("five_hour", _) | (_, "5h") => FIVE,
        ("seven_day", _) | (_, "weekly") => 7.0 * 86400.0,
        (k, _) if k.starts_with("five_hour_") => FIVE,
        (k, _) if k.starts_with("seven_day_") => 7.0 * 86400.0,
        _ => 0.0,
    }
}

fn card_window_label(key: &str, w: &Value, pool_name: &str) -> String {
    match (key, w["window"].as_str().unwrap_or("")) {
        ("five_hour", _) | (_, "5h") => "5-hour".into(),
        ("seven_day", _) | (_, "weekly") => "Weekly".into(),
        _ => {
            let raw = match w["label"].as_str().filter(|s| !s.is_empty()) {
                Some(l) => l.to_string(),
                None => name(key),
            };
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
        let has_explicit_order = list.iter().any(|(_, w)| w["order"].as_u64().is_some());
        if has_explicit_order {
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
    if parts.is_empty() {
        return "Never".into();
    }
    parts.join(", ")
}

fn enrich_period_json(mut period: Value) -> Value {
    let total_usd = period["usd"].as_f64().unwrap_or(0.0);
    let denom = if total_usd > 0.0 { total_usd } else { 1.0 };
    let mut rows: Vec<(String, f64, u64, u64, u64, u64)> = period["models"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(id, m)| {
            let u = |k: &str| m[k].as_u64().unwrap_or(0);
            (id.clone(), m["usd"].as_f64().unwrap_or(0.0), u("input"), u("cache_read"), u("cache_write"), u("output"))
        })
        .collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| (b.5 + b.2 + b.3).cmp(&(a.5 + a.2 + a.3))));
    let (mut out_tok, mut in_tok) = (0u64, 0u64);
    let mut model_list = Vec::with_capacity(rows.len());
    let mut split_parts = Vec::with_capacity(rows.len());
    for (id, usd, inp, cr, cw, out) in rows {
        out_tok += out;
        in_tok += inp + cr + cw;
        let share_pct = ((usd / denom) * 100.0).round() as i64;
        let (disp, short) = (fmt_model(&id), short_model(&id));
        split_parts.push(format!("{share_pct}% {short}"));
        model_list.push(json!({
            "id": id, "display_model": disp, "short_model": short, "share_pct": share_pct,
            "usd": usd, "input": inp, "cache_read": cr, "cache_write": cw, "output": out,
            "total_tokens": inp + cr + cw + out,
        }));
    }
    period["total_tokens"] = json!(out_tok + in_tok);
    period["output_tokens"] = json!(out_tok);
    period["input_tokens"] = json!(in_tok);
    period["model_split"] = json!(if model_list.len() > 1 { split_parts.join(", ") } else { String::new() });
    period["model_list"] = Value::Array(model_list);
    period
}

fn ttl_display_json(c: &Value) -> Value {
    if c["ttl_kind"] == "explicit" {
        let sec = c["explicit_ttl_sec"].as_u64().unwrap_or(0);
        let (val, note) = match sec {
            3600.. => ("1h", "From 1h cache writes"),
            1.. => ("5m", "From 5m cache writes"),
            0 => ("None", "No cache writes yet"),
        };
        return json!({"label": "TTL", "val": val, "note": note});
    }
    let (med, min_m, max_h) =
        (c["observed_median_sec"].as_f64(), c["min_miss_sec"].as_f64(), c["max_hit_sec"].as_f64());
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

fn enrich_cache_json(mut c: Value) -> Value {
    let hit_pct = c["hit_rate"].as_f64().unwrap_or(0.0) * 100.0;
    let hero_tone = if c["continuing_turns"].as_u64().unwrap_or(0) > 0 || hit_pct > 0.0 {
        tone_lo(hit_pct, 60.0, 80.0)
    } else {
        "ok"
    };
    let inv_pct = c["invalidation_rate"].as_f64().unwrap_or(0.0) * 100.0;
    let inv_tone = tone_hi(inv_pct, 10.0, 20.0);
    let rebuilds = c["rebuilds"].as_u64().unwrap_or(0);
    let causes = &c["causes"];
    let first = if c["ttl_kind"] == "explicit" {
        ("ttl", "TTL", causes["ttl"].as_u64().unwrap_or(0))
    } else {
        ("idle", "idle", causes["idle"].as_u64().unwrap_or(0))
    };
    let mid = causes["mid_context"].as_u64().unwrap_or(0);
    let mid_tone = if mid >= 10 { if hero_tone == "bad" { "bad" } else { "warn" } } else { "" };
    let hot_mid = inv_tone != "ok" && mid >= 10;
    let summary = if hot_mid {
        format!("{mid} mid-context")
    } else {
        format!("{rebuilds} {}", if rebuilds == 1 { "rebuild" } else { "rebuilds" })
    };
    let cause_list = json!([
        {"key": first.0, "label": first.1, "count": first.2, "tone": ""},
        {"key": "mid", "label": "mid-context", "count": mid, "tone": mid_tone},
        {"key": "compact", "label": "compact", "count": causes["compact"].as_u64().unwrap_or(0), "tone": ""},
        {"key": "evict", "label": "eviction", "count": causes["eviction"].as_u64().unwrap_or(0), "tone": ""},
    ]);
    c["hit_pct"] = json!(fmt_rate_pct(hit_pct));
    c["cache_tone"] = json!(hero_tone);
    c["invalidation_pct"] = json!(fmt_rate_pct(inv_pct));
    c["invalidation_tone"] = json!(inv_tone);
    c["ttl_display"] = ttl_display_json(&c);
    c["cause_list"] = cause_list;
    c["invalidation_summary"] = json!({"text": summary, "hot": hot_mid});
    c
}

/// A token count, short: 1.2M, 340k, 512.
pub(crate) fn k(n: f64) -> String {
    if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.0}k", n / 1e3)
    } else {
        format!("{}", n.round())
    }
}

/// 1234567 as 1,234,567.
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

    #[test]
    fn every_reading_is_logged() {
        let dir = std::env::temp_dir().join(format!("seimei-usage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let u = Usage::new(&dir, None);
        let r = json!({"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.42, "resetsAt": 1793030000});
        u.limit(&r, harness::KIND, "seimei", "s1");
        u.limit(&r, harness::KIND, "dev", "s2");
        let lines: Vec<Value> = std::fs::read_to_string(dir.join("rate-limits.jsonl"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[1]["from"].as_str(), lines[1]["session"].as_str()), (Some("dev"), Some("s2")));
        assert_eq!(lines[1]["harness"], harness::KIND);
        assert_eq!(lines[0]["info"]["utilization"], 0.42);
        assert!(lines[0]["t"].as_f64().unwrap() > 1.7e9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_windows_replaces_its_own_windows_and_reports_two_decimals() {
        let dir = std::env::temp_dir().join(format!("seimei-usage-agy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let u = Usage::new(&dir, None);
        u.set_primary(agy::KIND);
        // An earlier snapshot's window goes once a full provider snapshot lands.
        let mut old = Map::new();
        old.insert("seven_day_overage_included".into(), json!({"utilization": 0.06, "resets_at": 1795100400.0}));
        u.set_windows(agy::KIND, old, "allowed", "agy");

        let mut windows = Map::new();
        windows.insert(
            "five_hour".into(),
            json!({"label": "Gemini 5-hour", "utilization": 0.0563901, "resets_at": 1995886204.0}),
        );
        windows.insert(
            "seven_day".into(),
            json!({"label": "Gemini Weekly", "utilization": 0.0155317, "resets_at": 1996473004.0}),
        );
        windows.insert("3p-5h".into(), json!({"label": "3P 5-hour", "utilization": 0.0, "resets_at": null}));
        u.set_windows(agy::KIND, windows, "allowed", "agy");

        let snap = u.snapshot();
        assert_eq!(snap["source"], "agy");
        assert_eq!(snap["harness"], "agy");
        assert!(snap["windows"].get("seven_day_overage_included").is_none());
        let report = u.report(None, &HashMap::new());
        assert!(report.contains("Gemini 5-hour window: 5.64% used, resets "), "{report}");
        assert!(report.contains("Gemini Weekly window: 1.55% used, resets "), "{report}");
        assert!(report.contains("3P 5-hour window: 0.00% used\n"), "{report}");
        assert!(report.contains("(Antigravity quota)."), "{report}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn quota(five: f64, week: f64) -> Map<String, Value> {
        let mut w = Map::new();
        w.insert("five_hour".into(), json!({"label": "Gemini 5-hour", "utilization": five, "resets_at": 1995886204.0}));
        w.insert("seven_day".into(), json!({"label": "Gemini Weekly", "utilization": week, "resets_at": 1996473004.0}));
        w
    }

    #[test]
    fn a_rate_limit_event_never_overwrites_another_harness() {
        let dir = std::env::temp_dir().join(format!("seimei-usage-split-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let u = Usage::new(&dir, None);
        u.set_primary(agy::KIND);
        u.set_windows(agy::KIND, quota(0.05, 0.015), "allowed", "agy");
        let five =
            json!({"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.42, "resetsAt": 1995880000});
        let week =
            json!({"status": "allowed", "rateLimitType": "seven_day", "utilization": 0.73, "resetsAt": 1996470000});
        u.limit(&five, harness::KIND, "dev", "s1");
        u.limit(&week, harness::KIND, "dev", "s1");

        let check = |snap: &Value| {
            // The top level is the primary harness's, for clients that read one set of windows.
            assert_eq!(snap["harness"], "agy");
            assert_eq!(snap["windows"]["five_hour"]["utilization"], 0.05);
            assert_eq!(snap["windows"]["seven_day"]["utilization"], 0.015);
            let by = &snap["by_harness"];
            assert_eq!(by["agy"]["windows"]["seven_day"]["utilization"], 0.015);
            assert_eq!(by["agy"]["title"], "Antigravity");
            assert_eq!(by["agy"]["source"], "agy");
            assert_eq!(by[harness::KIND]["windows"]["five_hour"]["utilization"], 0.42);
            assert_eq!(by[harness::KIND]["windows"]["seven_day"]["utilization"], 0.73);
            assert_eq!(by[harness::KIND]["title"], harness::TITLE);
            assert_eq!(by.as_object().unwrap().keys().next().map(String::as_str), Some("agy"));
        };
        let snap = u.snapshot();
        check(&snap);
        // Both harnesses serialize and read back as they were.
        let text = serde_json::to_string(&snap).unwrap();
        check(&serde_json::from_str(&text).unwrap());
        let again = Usage::new(&dir, None);
        again.set_primary(agy::KIND);
        check(&again.snapshot());

        // A new Antigravity snapshot leaves the other harness alone.
        u.set_windows(agy::KIND, quota(0.1, 0.02), "allowed", "agy");
        let snap = u.snapshot();
        assert_eq!(snap["windows"]["five_hour"]["utilization"], 0.1);
        assert_eq!(snap["by_harness"][harness::KIND]["windows"]["seven_day"]["utilization"], 0.73);

        let report = u.report(None, &HashMap::new());
        assert!(report.contains("Antigravity quota:\nGemini 5-hour window: 10.00% used"), "{report}");
        assert!(report.contains(&format!("{} quota:\n5-hour window: 42.00% used", harness::TITLE)), "{report}");
        assert!(report.contains("Weekly window: 73.00% used"), "{report}");
        assert!(report.contains("Gemini Weekly window: 2.00% used"), "{report}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_top_level_falls_back_to_the_harness_read_last() {
        let dir = std::env::temp_dir().join(format!("seimei-usage-main-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let u = Usage::new(&dir, None);
        // The built-in harness is the primary but has no reading yet.
        u.set_windows(agy::KIND, quota(0.3, 0.1), "allowed", "agy");
        assert_eq!(u.snapshot()["harness"], "agy");
        assert_eq!(u.snapshot()["windows"]["five_hour"]["utilization"], 0.3);
        let five =
            json!({"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.5, "resetsAt": 1995880000});
        u.limit(&five, harness::KIND, "seimei", "s1");
        assert_eq!(u.snapshot()["harness"], harness::KIND);
        assert_eq!(u.snapshot()["windows"]["five_hour"]["utilization"], 0.5);
        assert_eq!(u.week_resets(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_older_usage_file_moves_under_its_harness() {
        let dir = std::env::temp_dir().join(format!("seimei-usage-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = json!({
            "source": "agy", "status": "allowed", "updated": 1990000000.0,
            "windows": {"five_hour": {"utilization": 0.2, "resets_at": 1995886204.0}},
            "history": {"1995886204": 0.2}, "warned": {}, "seen": {},
        });
        std::fs::write(dir.join("usage.json"), old.to_string()).unwrap();
        let u = Usage::new(&dir, None);
        let snap = u.snapshot();
        assert_eq!(snap["by_harness"]["agy"]["windows"]["five_hour"]["utilization"], 0.2);
        assert_eq!(snap["windows"]["five_hour"]["utilization"], 0.2);
        assert!(u.data.lock().unwrap().get("windows").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn harness_keys_follow_the_setting() {
        let mut agents = BTreeMap::new();
        let agent = |cmd: &str| Agent { command: cmd.into(), ..Agent::default() };
        agents.insert("gem".to_string(), agent("/usr/bin/agy"));
        agents.insert("codex".to_string(), agent("codex-acp"));
        assert_eq!(harness_key(None, Some(&agents)), harness::KIND);
        assert_eq!(harness_key(Some(harness::KIND), Some(&agents)), harness::KIND);
        assert_eq!(harness_key(Some("acp:gem"), Some(&agents)), "agy");
        assert_eq!(harness_key(Some("acp:codex"), Some(&agents)), "codex");
        assert_eq!(harness_key(Some("acp:gone"), None), "gone");
        assert_eq!(harness_title("codex"), "Codex");
    }

    #[test]
    fn today_counts_every_session_by_harness() {
        let base = std::env::temp_dir().join(format!("seimei-usage-today-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (state, projects, agy_root) = (base.join("state"), base.join("projects/p"), base.join("agy"));
        for d in [&state, &projects] {
            std::fs::create_dir_all(d).unwrap();
        }
        let t = chrono::Utc::now().to_rfc3339();
        let msg = |sid: &str, id: &str, out: u64| {
            json!({"sessionId": sid, "timestamp": t, "message": {"id": id, "model": "claude-haiku-4-5",
                "usage": {"input_tokens": 1000, "output_tokens": out, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}}})
            .to_string()
        };
        std::fs::write(projects.join("mine.jsonl"), msg("mine", "m1", 500) + "\n").unwrap();
        std::fs::write(projects.join("dev.jsonl"), msg("dev-sid", "m2", 900) + "\n").unwrap();
        let transcript = agy_root.join("brain/gsid/.system_generated/logs/transcript.jsonl");
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let step = |idx: u64, out: u64| {
            json!({"step_index": idx, "type": "PLANNER_RESPONSE", "created_at": t, "model": "gemini-4-neon-low",
                "input_tokens": 300, "cache_read_tokens": 2000, "output_tokens": out})
            .to_string()
        };
        // Step 2 is written twice: it counts once, with its last line.
        let old = json!({"step_index": 0, "type": "PLANNER_RESPONSE", "created_at": "2001-01-01T00:00:00Z", "input_tokens": 9, "output_tokens": 9});
        let lines = [old.to_string(), step(1, 40), step(2, 10), step(2, 60)];
        std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();

        let u = Usage::new(&state, None);
        let codex = json!({"m": {"inputTokens": 50, "outputTokens": 70, "cacheReadInputTokens": 0, "cacheCreationInputTokens": 0}});
        u.turn("shikigami cx", "codex", "c1", Some(&codex), true);
        let cost = Cost::new(&base.join("projects"));
        let own: Own = [("dev-sid".to_string(), "shikigami dev".to_string())].into();
        let v = u.today(&cost, &agy_root, &own);
        let rows = v["sessions"].as_array().unwrap();
        let row = |id: &str| rows.iter().find(|r| r["id"] == id).unwrap().clone();
        assert_eq!((row("dev-sid")["who"].as_str(), row("dev-sid")["name"].as_str()), (Some("shikigami"), Some("dev")));
        assert_eq!(row("mine")["who"], "yours");
        assert_eq!(row("mine")["harness"], harness::KIND);
        let g = row("gsid");
        assert_eq!((g["harness"].as_str(), g["who"].as_str()), (Some("agy"), Some("yours")));
        assert_eq!(
            (g["calls"].as_u64(), g["output"].as_u64(), g["cache_read"].as_u64()),
            (Some(2), Some(100), Some(4000))
        );
        assert!(g["usd"].as_f64().is_some());
        let cx = rows.iter().find(|r| r["harness"] == "codex").unwrap();
        assert_eq!(
            (cx["name"].as_str(), cx["who"].as_str(), cx["output"].as_u64()),
            (Some("cx"), Some("shikigami"), Some(70))
        );
        let h = &v["harnesses"];
        assert_eq!((h[harness::KIND]["sessions"].as_u64(), h[harness::KIND]["output"].as_u64()), (Some(2), Some(1400)));
        assert!(h[harness::KIND]["usd"].as_f64().unwrap() > 0.0);
        assert_eq!(h["agy"]["title"], "Antigravity");
        assert_eq!(h["agy"]["output"], 100);
        assert_eq!(h["codex"]["output"], 70);

        let mut lines = vec![];
        lines.extend(Usage::per_harness(&u.today_rows(&cost, &agy_root, &own)));
        let text = lines.join("\n");
        assert!(text.contains(&format!("- {}: 2 sessions, 1k / 2k, $", harness::TITLE)), "{text}");
        assert!(text.contains("- Antigravity: 1 session, 100 / 5k, $"), "{text}");
        assert!(
            text.contains(
                "Antigravity sessions today (output / input incl. cache / calls):\n- gsid [yours]: 100 / 5k / 2"
            ),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn agy_cache_tracking_is_idempotent_and_survives_restart() {
        let base = std::env::temp_dir().join(format!("seimei-agy-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let state = base.join("state");
        let root = base.join("agy");
        let sid = "s-cache-1";
        let transcript = root.join("brain").join(sid).join(".system_generated/logs/transcript.jsonl");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();

        let step = |idx, inp, cache, model: &str, ts: &str| {
            json!({
                "step_index": idx,
                "type": "PLANNER_RESPONSE",
                "model": model,
                "created_at": ts,
                "input_tokens": inp,
                "cache_read_tokens": cache,
                "output_tokens": 100
            })
            .to_string()
        };

        // Cold start + historical bust before seimei started watching: seeding skips it.
        let mut lines = vec![
            step(1, 80_000, 0, "gemini-4-neon-high", "2026-11-28T12:00:00Z"),
            step(2, 82_000, 0, "gemini-4-neon-high", "2026-11-28T12:05:00Z"),
        ];
        std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();

        let u = Usage::new(&state, None);
        u.seed_agy_cache(Some(&root), sid);
        assert!(u.check_agy_cache(Some(&root), sid).is_empty());

        // Multi-step turn: normal step then full bust.
        lines.push(step(3, 2_000, 82_000, "gemini-4-neon-high", "2026-11-28T12:05:10Z"));
        lines.push(step(4, 85_000, 0, "gemini-4-neon-high", "2026-11-28T12:12:10Z"));
        std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();

        let notices = u.check_agy_cache(Some(&root), sid);
        assert_eq!(notices, vec!["Prompt cache reset: 84k to 0 cached (85k uncached, 7 min gap, idle expiry)."]);
        // Re-scanning without new steps never double-emits.
        assert!(u.check_agy_cache(Some(&root), sid).is_empty());

        // Simulate seimei restart: reload Usage from disk, call seed_agy_cache, then bust on the very next turn.
        let u2 = Usage::new(&state, None);
        u2.seed_agy_cache(Some(&root), sid);
        lines.push(step(5, 86_000, 0, "gemini-4-hydrogen-medium", "2026-11-28T12:13:00Z"));
        std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
        let after_restart = u2.check_agy_cache(Some(&root), sid);
        assert_eq!(
            after_restart,
            vec![
                "Prompt cache reset: 85k to 0 cached (86k uncached, 50 s gap, model gemini-4-neon-high -> \
                 gemini-4-hydrogen-medium)."
            ]
        );

        // Multi-step turn with a 1-step transient upstream miss followed by an immediate rebound.
        lines.push(step(6, 2_000, 86_000, "gemini-4-hydrogen-medium", "2026-11-28T12:13:10Z"));
        lines.push(step(7, 90_000, 0, "gemini-4-hydrogen-medium", "2026-11-28T12:13:20Z"));
        lines.push(step(8, 2_000, 88_000, "gemini-4-hydrogen-medium", "2026-11-28T12:13:30Z"));
        std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
        let transient = u2.check_agy_cache(Some(&root), sid);
        assert_eq!(
            transient,
            vec!["Prompt cache reset: 88k to 0 cached (90k uncached, 10 s gap, temporary upstream miss)."]
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn switching_harness_mid_day_keeps_per_harness_tallies_separate() {
        let base = std::env::temp_dir().join(format!("seimei-usage-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (state, projects, agy_root) = (base.join("state"), base.join("projects"), base.join("agy"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&projects).unwrap();

        let u = Usage::new(&state, None);
        let tok = |inp: i64, out: i64| json!({"m": {"inputTokens": inp, "outputTokens": out, "cacheReadInputTokens": 0, "cacheCreationInputTokens": 0}});
        // Dispatcher runs on built-in harness, then switches to codex, then has another turn on each.
        u.turn("seimei", harness::KIND, "s-builtin", Some(&tok(100, 500)), true);
        u.turn("seimei", "codex", "s-codex", Some(&tok(20, 80)), true);
        u.turn("seimei", "codex", "s-codex", Some(&tok(40, 140)), true);
        u.turn("seimei", harness::KIND, "s-builtin", Some(&tok(150, 700)), true);

        let snap = u.snapshot();
        let sessions = snap["today"]["sessions"].as_object().unwrap();
        assert_eq!(sessions.len(), 2);
        assert_eq!(
            (sessions["seimei"]["harness"].as_str(), sessions["seimei"]["output"].as_i64()),
            (Some(harness::KIND), Some(700))
        );
        assert_eq!(
            (sessions["seimei (codex)"]["harness"].as_str(), sessions["seimei (codex)"]["output"].as_i64()),
            (Some("codex"), Some(140))
        );

        // today() attributes only the 140 codex output tokens to codex, never the 700 built-in tokens.
        let cost = Cost::new(&projects);
        let v = u.today(&cost, &agy_root, &HashMap::new());
        assert_eq!(v["harnesses"]["codex"]["output"], 140);
        assert_eq!(v["harnesses"]["codex"]["calls"], 2);
        let report = u.report(None, &HashMap::new());
        assert!(report.contains(&format!("- seimei on {}: 700 / 150 over 2 turns", harness::TITLE)), "{report}");
        assert!(report.contains("- seimei on Codex: 140 / 40 over 2 turns"), "{report}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn cost_all_and_today_enriched_cover_weekly_rollups_yield_and_flagged_sessions() {
        let base = std::env::temp_dir().join(format!("seimei-usage-v6-{}", crate::util::uuid4()));
        let _ = std::fs::remove_dir_all(&base);
        let (state, projects, agy_root, codex_root) =
            (base.join("state"), base.join("projects"), base.join("agy"), base.join("codex"));
        for d in [&state, &projects, &agy_root, &codex_root] {
            std::fs::create_dir_all(d).unwrap();
        }
        let at = now();
        let ts_day = chrono::DateTime::from_timestamp((at - 120.0) as i64, 0).unwrap().to_rfc3339();
        let ts_day2 = chrono::DateTime::from_timestamp((at - 60.0) as i64, 0).unwrap().to_rfc3339();
        let ts_wk = chrono::DateTime::from_timestamp((at - 2.0 * 86400.0) as i64, 0).unwrap().to_rfc3339();

        // Healthy Antigravity session (week + today) + degraded Antigravity session (today, 50% hit rate).
        let healthy = agy_root.join("brain/s-good/.system_generated/logs/transcript.jsonl");
        let bad = agy_root.join("brain/s-bad/.system_generated/logs/transcript.jsonl");
        std::fs::create_dir_all(healthy.parent().unwrap()).unwrap();
        std::fs::create_dir_all(bad.parent().unwrap()).unwrap();
        let agy_step = |idx: u64, ts: &str, inp: u64, cr: u64, out: u64| {
            json!({
                "step_index": idx, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
                "created_at": ts, "input_tokens": inp, "cache_read_tokens": cr, "output_tokens": out
            })
            .to_string()
        };
        std::fs::write(
            &healthy,
            [agy_step(1, &ts_wk, 100_000, 900_000, 50_000), agy_step(2, &ts_day, 10_000, 190_000, 20_000)].join("\n")
                + "\n",
        )
        .unwrap();
        std::fs::write(
            &bad,
            [agy_step(1, &ts_day, 100_000, 0, 10_000), agy_step(2, &ts_day2, 100_000, 100_000, 10_000)].join("\n")
                + "\n",
        )
        .unwrap();

        let u = Usage::new(&state, None);
        let mut wins = Map::new();
        wins.insert(
            "five_hour".into(),
            json!({"label": "Gemini 5-hour", "utilization": 0.2, "resets_at": at + 3600.0}),
        );
        wins.insert(
            "seven_day".into(),
            json!({"label": "Gemini Weekly", "utilization": 0.25, "resets_at": at + 4.0 * 86400.0}),
        );
        u.set_windows(agy::KIND, wins, "allowed", agy::KIND);

        let cost = Cost::new(&projects);
        let own: Own = [("s-bad".to_string(), "shikigami bad-worker".to_string())].into();
        let mut meta = HashMap::new();
        meta.insert(
            "s-bad".to_string(),
            SessionMeta {
                worker_id: Some("w-1".into()),
                state: "running".into(),
                model: "gemini-4-neon-high".into(),
                effort: "high".into(),
                context: "1M".into(),
                cwd: "/tmp/proj".into(),
                wall_sec: 600.0,
                busy_sec: 500.0,
                ..SessionMeta::default()
            },
        );

        let c = u.cost_all(&cost, &agy_root, &codex_root, &own);
        let agy_c = &c["by_harness"]["agy"];
        assert_eq!(agy_c["has_weekly_quota"], true);
        assert_eq!(agy_c["week_label"], "Quota week");
        assert!(agy_c["week"]["usd"].as_f64().unwrap() > agy_c["day"]["usd"].as_f64().unwrap());
        assert_eq!(agy_c["week"]["model_list"][0]["display_model"], "Gemini 4 Neon");
        assert!(agy_c["week"]["total_tokens"].as_u64().unwrap() > 0);
        assert_eq!(agy_c["cache"]["day"]["ttl_display"]["label"], "TTL (LRU)");
        assert_eq!(agy_c["cache"]["day"]["cause_list"].as_array().unwrap().len(), 4);
        let wk_usd = agy_c["week"]["usd"].as_f64().unwrap();
        // Weekly util is 0.25 -> at_100_pct ~= 4 * wk_usd.
        let at100 = agy_c["yield"]["at_100_pct"].as_f64().unwrap();
        assert!((at100 - wk_usd * 4.0).abs() < 0.05, "at100={at100} wk={wk_usd}");
        let flagged_day = agy_c["cache"]["day"]["flagged_sessions"].as_array().unwrap();
        assert_eq!(flagged_day.len(), 1);
        assert_eq!(flagged_day[0]["id"], "s-bad");
        assert_eq!(flagged_day[0]["name"], "bad-worker");
        assert_eq!(flagged_day[0]["display_model"], "Gemini 4 Neon");
        assert_eq!(flagged_day[0]["cache_tone"], "bad");
        assert_eq!(flagged_day[0]["cache_pct"], "33.3%");

        let t = u.today_enriched(&cost, &agy_root, &codex_root, &own, &meta);
        assert_eq!(t["by_harness"]["agy"]["week_label"], "Quota week");
        let day_rows = t["by_harness"]["agy"]["day"].as_array().unwrap();
        assert_eq!(day_rows.len(), 2);
        let wrow = day_rows.iter().find(|r| r["id"] == "s-bad").unwrap();
        assert_eq!(wrow["worker_id"], "w-1");
        assert_eq!(wrow["state"], "working");
        assert_eq!(wrow["display_model"], "Gemini 4 Neon");
        assert_eq!(wrow["role_label"], "working");
        assert_eq!(wrow["cache_tone"], "bad");
        assert_eq!(wrow["cache_pct"], "33.3%");
        assert_eq!(wrow["reopened_text"], "Never");
        assert_eq!(wrow["time_text"], "10m, busy 8m");
        assert!(wrow["share_text"].as_str().unwrap().contains("today"));
        assert!(wrow["cache_hit_pct"].as_f64().unwrap() < 40.0);
        assert!(wrow["weekly_quota_share_pct"].as_f64().unwrap() > 0.0);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn derived_analytics_format_models_pools_projections_and_cache_ttl() {
        assert_eq!(fmt_model("vendor-opus-4-6-high"), "Opus 4.6");
        assert_eq!(fmt_model("acme-sonnet-4"), "Sonnet 4");
        assert_eq!(fmt_model("gemini-2.5-flash"), "Gemini 2.5 Flash");
        assert_eq!(fmt_model("gpt-5.3-codex-mini"), "GPT-5.3 Codex Mini");
        assert_eq!(fmt_model("gpt-oss-120b"), "GPT-OSS 120B");
        assert_eq!(short_model("vendor-opus-4-6"), "Opus 4.6");
        assert_eq!(short_model("acme-sonnet-4-6"), "Sonnet");
        assert_eq!(short_model("gemini-2.5-flash"), "Flash");
        assert_eq!(short_model("gpt-5.3-codex-mini"), "Mini");
        assert_eq!(short_pool_name("Third-party and GPT models"), "Third-party & GPT");

        assert_eq!(fmt_rate_pct(0.0), "0%");
        assert_eq!(fmt_rate_pct(87.34), "87.3%");
        assert_eq!(fmt_rate_pct(100.0), "100%");
        assert_eq!(reopened_text("shikigami", 0, 0, 0, 1), "1 question");
        assert_eq!(reopened_text("shikigami", 2, 1, 1, 0), "2 times (1 seimei, 1 you)");
        assert_eq!(reopened_text("yours", 1, 1, 0, 0), "");

        // Burn projections: quiet when early, steady % when under 100%, warn/bad when pacing over 100%.
        let at = 1_800_000_000.0;
        assert!(burn_projection(0.01, at + 3600.0, FIVE, at).is_none());
        let ok_p = burn_projection(0.25, at + 9000.0, FIVE, at).unwrap();
        assert_eq!((ok_p["text"].as_str(), ok_p["tone"].as_str()), (Some("~50% by reset"), Some("ok")));
        let warn_p = burn_projection(0.6, at + 9000.0, FIVE, at).unwrap();
        assert_eq!((warn_p["text"].as_str(), warn_p["tone"].as_str()), (Some("Hits limit in ~1h 40m"), Some("warn")));
        let bad_p = burn_projection(0.92, at + 9000.0, FIVE, at).unwrap();
        assert_eq!(bad_p["tone"], "bad");

        // Multi-pool grouping puts the five_hour pool first and strips pool prefix from custom labels.
        let dir = std::env::temp_dir().join(format!("seimei-usage-pools-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let u = Usage::new(&dir, None);
        let mut wins = Map::new();
        wins.insert("3p-weekly".into(), json!({"label": "Third-party & GPT Weekly", "group": "Third-party and GPT models", "window": "weekly", "utilization": 0.1, "resets_at": at + 86400.0}));
        wins.insert("3p-5h".into(), json!({"label": "Third-party & GPT 5-hour", "group": "Third-party and GPT models", "window": "5h", "utilization": 0.4, "resets_at": at + 3600.0}));
        wins.insert("seven_day".into(), json!({"label": "Gemini Weekly", "group": "Gemini Models", "window": "weekly", "utilization": 0.2, "resets_at": at + 86400.0}));
        wins.insert("five_hour".into(), json!({"label": "Gemini 5-hour", "group": "Gemini Models", "window": "5h", "utilization": 0.85, "resets_at": at + 3600.0}));
        u.set_windows(agy::KIND, wins, "allowed", agy::KIND);
        let snap = u.snapshot();
        let pools = snap["pools"].as_array().unwrap();
        assert_eq!(pools.len(), 2);
        assert_eq!((pools[0]["name"].as_str(), pools[0]["primary"].as_bool()), (Some("Gemini"), Some(true)));
        assert_eq!(pools[0]["windows"][0]["label"], "5-hour");
        assert_eq!(pools[0]["windows"][0]["tone"], "warn");
        assert_eq!(pools[0]["windows"][1]["label"], "Weekly");
        assert_eq!(
            (pools[1]["name"].as_str(), pools[1]["primary"].as_bool()),
            (Some("Third-party & GPT"), Some(false))
        );
        assert_eq!(pools[1]["windows"][0]["label"], "5-hour");
        let _ = std::fs::remove_dir_all(&dir);

        // TTL display covers explicit and LRU modes.
        assert_eq!(ttl_display_json(&json!({"ttl_kind": "explicit", "explicit_ttl_sec": 3600}))["val"], "1h");
        assert_eq!(ttl_display_json(&json!({"ttl_kind": "explicit", "explicit_ttl_sec": 300}))["val"], "5m");
        let lru = ttl_display_json(
            &json!({"ttl_kind": "lru", "observed_median_sec": 420.0, "min_miss_sec": 300.0, "max_hit_sec": 600.0}),
        );
        assert_eq!(
            (lru["label"].as_str(), lru["val"].as_str(), lru["note"].as_str()),
            (Some("TTL (LRU)"), Some("~7m median"), Some("5m to 10m range"))
        );
    }

    #[tokio::test]
    async fn agy_dirty_flag_gates_idle_polling_and_nudges() {
        let dir = std::env::temp_dir().join(format!("seimei-usage-dirty-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-agy.sh");
        let payload = json!({"command": {"data": {"groups": [{
            "name": "Gemini Models",
            "buckets": [{"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.9, "reset_time": "2030-01-01T00:00:00Z"}]
        }]}}});
        std::fs::write(&script, format!("#!/bin/sh\nprintf '%s\\n' '{}'\n", payload)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let u = Usage::new(&dir, None);
        u.enable_agy(QuotaPoll { command: script, env: vec![], primary_model: "gemini-4-neon-high".into() });
        assert!(u.agy.is_dirty());
        assert!(u.refresh_agy(0.0).await.unwrap());
        assert!(!u.agy.is_dirty());

        // Nudge marks dirty; calling refresh_agy within AGY_MIN_GAP skips the fetch and keeps dirty set.
        u.nudge();
        assert!(u.agy.is_dirty());
        assert!(!u.refresh_agy(AGY_MIN_GAP).await.unwrap());
        assert!(u.agy.is_dirty());

        // Explicit refresh with 0s min_age succeeds and clears dirty again.
        assert!(u.refresh_agy(0.0).await.unwrap());
        assert!(!u.agy.is_dirty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_keys_humanize_in_labels_pools_and_reports() {
        assert_eq!(name("five_hour"), "5-hour");
        assert_eq!(name("seven_day"), "Weekly");
        assert_eq!(name("seven_day_opus"), "Weekly (Opus)");
        assert_eq!(name("seven_day_sonnet"), "Weekly (Sonnet)");
        assert_eq!(name("seven_day_oauth_apps"), "Weekly (OAuth)");
        assert_eq!(name("seven_day_overage_included"), "Weekly (Overage Included)");
        assert_eq!(name("five_hour_burst"), "5-hour (Burst)");
        assert_eq!(name("extra_usage_tier"), "Extra Usage Tier");

        let dir = std::env::temp_dir().join(format!("seimei-usage-labels-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let u = Usage::new(&dir, None);
        let at = now();
        let ev = json!({
            "status": "allowed",
            "unifiedWindows": {
                "five_hour": {"utilization": 0.25, "resetsAt": at + 3600.0},
                "seven_day": {"utilization": 0.40, "resetsAt": at + 4.0 * 86400.0},
                "seven_day_opus": {"utilization": 0.15, "resetsAt": at + 4.0 * 86400.0},
                "seven_day_sonnet": {"utilization": 0.10, "resetsAt": at + 4.0 * 86400.0},
                "seven_day_oauth_apps": {"utilization": 0.05, "resetsAt": at + 4.0 * 86400.0},
                "custom_window_key": {"utilization": 0.02, "resetsAt": at + 86400.0},
            }
        });
        u.limit(&ev, harness::KIND, "seimei", "s1");

        let snap = u.snapshot();
        let wins = snap["pools"][0]["windows"].as_array().unwrap();
        let label_for =
            |k: &str| wins.iter().find(|w| w["key"] == k).and_then(|w| w["label"].as_str()).unwrap().to_string();
        assert_eq!(label_for("five_hour"), "5-hour");
        assert_eq!(label_for("seven_day"), "Weekly");
        assert_eq!(label_for("seven_day_opus"), "Weekly (Opus)");
        assert_eq!(label_for("seven_day_sonnet"), "Weekly (Sonnet)");
        assert_eq!(label_for("seven_day_oauth_apps"), "Weekly (OAuth)");
        assert_eq!(label_for("custom_window_key"), "Custom Window Key");

        let report = u.report(None, &HashMap::new());
        assert!(report.contains("Weekly (Opus) window: 15.00% used"), "{report}");
        assert!(report.contains("Weekly (Sonnet) window: 10.00% used"), "{report}");
        assert!(report.contains("Weekly (OAuth) window: 5.00% used"), "{report}");
        assert!(report.contains("Custom Window Key window: 2.00% used"), "{report}");
        assert!(!report.contains("seven_day_opus"), "{report}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quota_heads_up_reads_cached_windows_non_blocking_and_filters_by_model() {
        let dir = std::env::temp_dir().join(format!("seimei-quota-hu-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let u = Usage::new(&dir, None);
        let at = 1_800_000_000.0;

        // No cached windows -> None.
        assert_eq!(u.quota_heads_up_at(harness::KIND, "sonnet", at), None);

        // Below 75% -> None; expired window past reset -> None; active Opus >= 75% warns Opus only.
        let mut wins = Map::new();
        wins.insert("five_hour".into(), json!({"label": "5-hour", "utilization": 0.60, "resets_at": at + 3600.0}));
        wins.insert("seven_day".into(), json!({"label": "Weekly", "utilization": 0.90, "resets_at": at - 60.0}));
        wins.insert("seven_day_opus".into(), json!({"label": "Weekly (Opus)", "utilization": 0.82, "resets_at": at + 86400.0}));
        u.set_windows(harness::KIND, wins, "allowed", "test");

        assert_eq!(u.quota_heads_up_at(harness::KIND, "sonnet", at), None);
        let opus = u.quota_heads_up_at(harness::KIND, "opus", at).expect("opus heads-up");
        assert!(opus.starts_with("Quota heads-up:") && opus.contains("Weekly (Opus) window 82.00% used"), "{opus}");

        // Multi-pool harness filters Gemini vs 3P pools cleanly.
        let mut agy_wins = Map::new();
        agy_wins.insert("five_hour".into(), json!({"label": "Gemini 5-hour", "group": "Gemini", "utilization": 0.88, "resets_at": at + 3600.0}));
        agy_wins.insert("3p-5h".into(), json!({"label": "3P 5-hour", "group": "3P", "utilization": 0.40, "resets_at": at + 3600.0}));
        u.set_windows("agy", agy_wins, "allowed", "test");
        assert!(u.quota_heads_up_at("agy", "gemini-pro", at).is_some());
        assert_eq!(u.quota_heads_up_at("agy", "opus", at), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snap_omits_stale_non_primary_harnesses() {
        let dir = std::env::temp_dir().join(format!("seimei-usage-stale-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = crate::util::now();
        let old = at - 90000.0; // 25h ago
        let expired = at - 3600.0; // reset an hour ago
        let live = at + 3600.0; // resets in an hour
        let doc = json!({
            "by_harness": {
                "agy": {
                    "windows": {
                        "five_hour": {"label": "Gemini 5-hour", "utilization": 0.2, "resets_at": live},
                        "seven_day": {"label": "Gemini Weekly", "utilization": 0.1, "resets_at": live},
                    },
                    "source": "agy", "status": "allowed", "updated": at,
                    "history": {}, "warned": {},
                },
                "claude": {
                    "windows": {
                        "five_hour": {"label": "5-hour", "utilization": 0.5, "resets_at": expired},
                        "seven_day": {"label": "Weekly", "utilization": 0.3, "resets_at": expired},
                    },
                    "source": "claude", "status": "allowed", "updated": old,
                    "history": {}, "warned": {},
                },
            },
        });
        std::fs::write(dir.join("usage.json"), doc.to_string()).unwrap();
        let u = Usage::new(&dir, None);
        u.set_primary(agy::KIND);
        let snap = u.snapshot();
        let by = snap["by_harness"].as_object().unwrap();
        // The active primary harness is kept.
        assert!(by.contains_key("agy"), "agy missing: {by:?}");
        // The stale non-primary harness (all windows past reset, reading > 24h old) is omitted.
        assert!(!by.contains_key("claude"), "claude should be hidden: {by:?}");
        // The report also stops printing it.
        let report = u.report(None, &HashMap::new());
        assert!(!report.contains("claude"), "report still shows claude: {report}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snap_keeps_active_harness_with_all_pools_including_zero_pct_null_resets() {
        let dir = std::env::temp_dir().join(format!("seimei-usage-pools-keep-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = crate::util::now();
        let live = at + 3600.0;
        let doc = json!({
            "by_harness": {
                "agy": {
                    "windows": {
                        "five_hour": {"label": "Gemini 5-hour", "group": "Gemini", "utilization": 0.2, "resets_at": live},
                        "seven_day": {"label": "Gemini Weekly", "group": "Gemini", "utilization": 0.1, "resets_at": live},
                        "3p-5h": {"label": "3P 5-hour", "group": "3P", "utilization": 0.0, "resets_at": null},
                        "3p-weekly": {"label": "3P Weekly", "group": "3P", "utilization": 0.0, "resets_at": null},
                    },
                    "source": "agy", "status": "allowed", "updated": at,
                    "history": {}, "warned": {},
                },
            },
        });
        std::fs::write(dir.join("usage.json"), doc.to_string()).unwrap();
        let u = Usage::new(&dir, None);
        u.set_primary(agy::KIND);
        let snap = u.snapshot();
        let wins = snap["by_harness"]["agy"]["windows"].as_object().unwrap();
        // All four windows survive, including the 0% 3p pools with null resets_at.
        assert_eq!(wins.len(), 4, "windows: {wins:?}");
        assert!(wins.contains_key("3p-5h"), "3p-5h hidden: {wins:?}");
        assert!(wins.contains_key("3p-weekly"), "3p-weekly hidden: {wins:?}");
        assert_eq!(wins["3p-5h"]["utilization"], 0.0);
        assert_eq!(wins["3p-5h"]["stale"], Value::Null);
        // The pools grouping also keeps the 3P pool visible.
        let pools = snap["by_harness"]["agy"]["pools"].as_array().unwrap();
        let names: Vec<&str> = pools.iter().filter_map(|p| p["name"].as_str()).collect();
        assert!(names.contains(&"3P"), "3P pool missing: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snap_always_keeps_primary_harness_even_when_stale() {
        let dir = std::env::temp_dir().join(format!("seimei-usage-primary-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = crate::util::now();
        let old = at - 90000.0; // 25h ago
        let expired = at - 3600.0; // reset an hour ago
        let doc = json!({
            "by_harness": {
                "agy": {
                    "windows": {
                        "five_hour": {"label": "Gemini 5-hour", "utilization": 0.0, "resets_at": expired},
                        "seven_day": {"label": "Gemini Weekly", "utilization": 0.0, "resets_at": expired},
                    },
                    "source": "agy", "status": "allowed", "updated": old,
                    "history": {}, "warned": {},
                },
                "codex": {
                    "windows": {
                        "five_hour": {"label": "5-hour", "utilization": 0.3, "resets_at": at + 3600.0},
                    },
                    "source": "codex", "status": "allowed", "updated": at,
                    "history": {}, "warned": {},
                },
            },
        });
        std::fs::write(dir.join("usage.json"), doc.to_string()).unwrap();
        let u = Usage::new(&dir, None);
        u.set_primary(agy::KIND);
        let snap = u.snapshot();
        let by = snap["by_harness"].as_object().unwrap();
        // The primary harness is kept even though all its windows expired and its reading is old.
        assert!(by.contains_key("agy"), "primary agy hidden: {by:?}");
        // Its windows are marked stale.
        assert_eq!(by["agy"]["windows"]["five_hour"]["stale"], true);
        // The other active harness is kept too.
        assert!(by.contains_key("codex"), "codex missing: {by:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_driven_harnesses_derive_opt_out_and_override_order() {
        let mut agents = BTreeMap::new();
        agents.insert("alpha".into(), Agent { command: "alpha-acp".into(), usage: true, ..Agent::default() });
        agents.insert("silent".into(), Agent { command: "silent-acp".into(), usage: false, ..Agent::default() });
        agents.insert(
            "custom_agent".into(),
            Agent {
                command: "ca-acp".into(),
                usage: true,
                usage_command: Some(vec!["/bin/true".into()]),
                ..Agent::default()
            },
        );
        let usage_tbl: toml::Table = toml::from_str(
            r#"
            [custom.billing]
            label = "Cloud Budget"
            usage_command = ["/bin/echo", "{}"]
            "#,
        )
        .unwrap();

        // Default derivation: dispatcher + worker + non-opted-out agents + custom sources.
        let cfg = usage_config_from("claude", Some("acp:alpha"), &agents, Some(&usage_tbl));
        assert_eq!(cfg.active_harnesses, vec!["claude", "alpha", "custom_agent", "billing"]);
        assert!(!cfg.active_harnesses.contains(&"silent".to_string()));
        assert_eq!(cfg.custom_titles.get("billing").map(String::as_str), Some("Cloud Budget"));
        assert_eq!(cfg.commands.len(), 2);

        // Explicit `[usage] harnesses = [...]` overrides both membership and order.
        let override_tbl: toml::Table = toml::from_str(
            r#"
            harnesses = ["billing", "acp:alpha"]
            [custom.billing]
            usage_command = ["/bin/echo", "{}"]
            "#,
        )
        .unwrap();
        let cfg2 = usage_config_from("claude", None, &agents, Some(&override_tbl));
        assert_eq!(cfg2.active_harnesses, vec!["billing", "alpha"]);
        assert_eq!(cfg2.commands.len(), 1);
        assert_eq!(cfg2.commands[0].key, "billing");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn usage_command_hook_multi_window_accounts_ttl_and_failure_isolation() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("seimei-usage-cmd-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let ok_script = dir.join("ok.sh");
        let bad_script = dir.join("bad.sh");
        let count_file = dir.join("runs.txt");

        std::fs::write(
            &ok_script,
            format!(
                r#"#!/bin/sh
echo x >> "{}"
cat <<'EOF'
{{
  "label": "Acme API",
  "windows": [
    {{ "name": "5-hour", "pct": 12.5, "resets_at": "2030-01-01T05:00:00Z", "detail": "25 / 200 req" }},
    {{ "name": "Weekly", "pct": 34.5, "resets_at": "2030-01-07T00:00:00Z", "detail": "$34.50 / $100" }},
    {{ "name": "Monthly Budget", "pct": 82.0, "detail": "$82 / $100" }}
  ],
  "accounts": [
    {{
      "name": "primary",
      "detail": "active",
      "windows": [
        {{ "name": "5-hour", "pct": 10.0, "detail": "20 / 200" }},
        {{ "name": "Weekly", "pct": 40.0 }}
      ]
    }}
  ]
}}
EOF
"#,
                count_file.display()
            ),
        )
        .unwrap();
        std::fs::write(&bad_script, "#!/bin/sh\necho 'auth expired' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&ok_script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&bad_script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let usage_tbl: toml::Table = toml::from_str(&format!(
            r#"
            harnesses = ["acme", "broken"]
            ttl_secs = 60
            [custom.acme]
            usage_command = ["{}"]
            [custom.broken]
            usage_command = "{}"
            "#,
            ok_script.display(),
            bad_script.display()
        ))
        .unwrap();

        let u = Usage::new(&dir, None);
        // Seed a stale legacy harness in usage.json; config must exclude it.
        u.set_windows("legacy_unused", Map::from_iter([("five_hour".into(), json!({"utilization": 0.5}))]), "allowed", "test");
        let cfg = usage_config_from("claude", None, &BTreeMap::new(), Some(&usage_tbl));
        u.configure(cfg);

        // First refresh runs both scripts concurrently; broken fails without affecting acme.
        u.refresh_commands(false).await;
        let snap = u.snapshot();
        assert_eq!(snap["order"], json!(["acme", "broken"]));
        let by = snap["by_harness"].as_object().unwrap();
        assert!(!by.contains_key("legacy_unused"), "unconfigured harness leaked: {by:?}");
        assert_eq!(by["acme"]["title"], "Acme API");
        assert!(by["acme"].get("error").is_none());
        let wins = by["acme"]["pools"][0]["windows"].as_array().unwrap();
        assert_eq!(wins.len(), 3);
        assert_eq!(wins[0]["label"], "5-hour");
        assert_eq!(wins[0]["detail"], "25 / 200 req");
        assert_eq!(wins[1]["label"], "Weekly");
        assert!((wins[1]["utilization"].as_f64().unwrap() - 0.345).abs() < 1e-6);
        assert_eq!(wins[2]["label"], "Monthly Budget");
        assert_eq!(wins[2]["tone"], "warn");
        let accts = by["acme"]["accounts"].as_array().unwrap();
        assert_eq!(accts.len(), 1);
        assert_eq!(accts[0]["name"], "primary");
        assert_eq!(accts[0]["windows"].as_array().unwrap().len(), 2);

        // Broken source reports isolated error without failing snapshot.
        assert!(by["broken"]["error"].as_str().unwrap_or("").contains("auth expired"));

        // Second non-forced refresh hits TTL cache and does not re-execute ok.sh.
        u.refresh_commands(false).await;
        let runs = std::fs::read_to_string(&count_file).unwrap().lines().count();
        assert_eq!(runs, 1, "TTL cache should avoid redundant execution");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

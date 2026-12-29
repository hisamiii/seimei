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

/// The usage.json key a harness setting's readings go under, delegated to `HarnessRegistry`.
pub fn harness_key(setting: Option<&str>, agents: Option<&BTreeMap<String, Agent>>) -> String {
    crate::harness::HarnessRegistry::build(agents, None, None).usage_key(setting)
}

/// How the Usage tab and the usage tool name a harness.
pub fn harness_title(key: &str) -> String {
    crate::harness::label_for(key, None)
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

/// Generic polled quota source managed by `Usage`'s unified poll loop.
enum QuotaPoller {
    Agy {
        poll: QuotaPoll,
        last: tokio::sync::Mutex<f64>,
        dirty: AtomicBool,
    },
    Command(Arc<CommandUsageRunner>),
}

impl QuotaPoller {
    fn key(&self) -> &str {
        match self {
            QuotaPoller::Agy { .. } => agy::KIND,
            QuotaPoller::Command(r) => &r.spec.key,
        }
    }

    fn min_tick(&self) -> Duration {
        match self {
            QuotaPoller::Agy { .. } => AGY_POLL,
            QuotaPoller::Command(r) => r.spec.ttl.max(Duration::from_secs(30)),
        }
    }

    fn mark_dirty(&self) {
        if let QuotaPoller::Agy { dirty, .. } = self {
            dirty.store(true, Ordering::Release);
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
}

/// Config-derived usage settings: ordered active harnesses, custom display titles, and external usage_command hooks.
#[derive(Clone, Debug, Default)]
pub struct UsageConfig {
    pub active_harnesses: Vec<String>,
    pub custom_titles: HashMap<String, String>,
    pub commands: Vec<UsageCommandSpec>,
}

/// Derives active usage harnesses and external `usage_command` specs from `HarnessRegistry` and `config.toml`.
/// By default, active harnesses come from `[dispatcher].harness`, `[workers].harness`, `[agents.*]` (unless `usage = false`), and `[usage.custom.*]`.
/// When `[usage] harnesses = [...]` is set, it overrides both membership and display order.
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

    let mut all_commands: BTreeMap<String, UsageCommandSpec> = BTreeMap::new();
    let mut custom_titles: HashMap<String, String> = HashMap::new();
    let mut custom_active: Vec<String> = Vec::new();

    // Registry-driven usage_command hooks (and explicit custom labels).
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
                all_commands.insert(
                    entry.usage_key.clone(),
                    UsageCommandSpec {
                        key: entry.usage_key.clone(),
                        label: a.label.clone(),
                        argv: argv.clone(),
                        timeout: a.usage_timeout_secs.map(Duration::from_secs).unwrap_or(default_timeout),
                        ttl: a.usage_ttl_secs.map(Duration::from_secs).unwrap_or(default_ttl),
                    },
                );
            }
        }
    }

    // Custom [usage.custom.<name>] hooks.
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
            let label = sub.get("label").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
            if let Some(l) = &label {
                custom_titles.insert(name.clone(), l.clone());
            }
            let timeout = secs(Some(sub), "timeout_secs", default_timeout);
            let ttl = secs(Some(sub), "ttl_secs", default_ttl);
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
    /// Unified polled quota sources (built-in pollers and external `usage_command` runners).
    pollers: Mutex<Vec<Arc<QuotaPoller>>>,
    wake: Arc<Notify>,
    /// Persistent transcript caches for non-default harnesses, keyed by harness id.
    caches: BTreeMap<&'static str, Mutex<HarnessCache>>,
}

/// Cached quota threshold above which `summon` appends an inline non-blocking heads-up.
pub const QUOTA_HEADS_UP: f64 = 0.75;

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
        let mut caches = BTreeMap::new();
        caches.insert(agy::KIND, Mutex::new(HarnessCache::agy(state.join("agy-usage-cache.json"))));
        caches.insert(CODEX_KIND, Mutex::new(HarnessCache::codex(state.join("codex-usage-cache.json"))));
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

    /// Drop idle in-memory transcript caches for non-default harnesses.
    pub fn evict_idle(&self) {
        for cache in self.caches.values() {
            cache.lock().unwrap().evict_idle();
        }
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
        let mut pollers = self.pollers.lock().unwrap();
        pollers.retain(|p| !matches!(p.as_ref(), QuotaPoller::Command(_)));
        for spec in cfg.commands {
            pollers.push(Arc::new(QuotaPoller::Command(Arc::new(CommandUsageRunner::new(spec)))));
        }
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
        self.pollers
            .lock()
            .unwrap()
            .iter()
            .any(|p| matches!(p.as_ref(), QuotaPoller::Command(r) if r.spec.key == key))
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

    #[cfg(test)]
    fn is_agy_dirty(&self) -> bool {
        self.pollers.lock().unwrap().iter().any(|p| match p.as_ref() {
            QuotaPoller::Agy { dirty, .. } => dirty.load(Ordering::Acquire),
            _ => false,
        })
    }

    /// Ask all polled harness quota sources to refresh soon (debounced by min gap / TTL).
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

    /// Refresh Antigravity quota if configured and older than `min_age` seconds; returns whether a fresh reading landed.
    pub async fn refresh_agy(&self, min_age: f64) -> Result<bool, String> {
        let poller = self
            .pollers
            .lock()
            .unwrap()
            .iter()
            .find(|p| matches!(p.as_ref(), QuotaPoller::Agy { .. }))
            .cloned();
        let Some(p) = poller else { return Ok(false) };
        let Some((windows, status)) = p.fetch_agy_if_due(min_age).await? else { return Ok(false) };
        self.set_windows(agy::KIND, windows, &status, agy::KIND);
        Ok(true)
    }

    /// Refresh all configured external `usage_command` sources concurrently with failure isolation.
    pub async fn refresh_commands(&self, force: bool) {
        let runners: Vec<Arc<CommandUsageRunner>> = self
            .pollers
            .lock()
            .unwrap()
            .iter()
            .filter_map(|p| match p.as_ref() {
                QuotaPoller::Command(r) => Some(r.clone()),
                _ => None,
            })
            .collect();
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
        let win_obj = |w: &crate::usage_cache::CommandWindow, idx: usize, include_key: bool| -> Value {
            let mut obj = Map::new();
            if include_key {
                obj.insert("key".into(), json!(w.key));
            }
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
            Value::Object(obj)
        };
        let windows: Map<String, Value> =
            cu.windows.iter().enumerate().map(|(i, w)| (w.key.clone(), win_obj(w, i, false))).collect();
        let accounts: Vec<Value> = cu
            .accounts
            .iter()
            .map(|acct| {
                let mut aobj = Map::new();
                aobj.insert("name".into(), json!(acct.name));
                if let Some(detail) = &acct.detail {
                    aobj.insert("detail".into(), json!(detail));
                }
                let awins: Vec<Value> = acct.windows.iter().enumerate().map(|(i, w)| win_obj(w, i, true)).collect();
                aobj.insert("windows".into(), Value::Array(awins));
                Value::Object(aobj)
            })
            .collect();
        if let Some(label) = &cu.label {
            self.titles.lock().unwrap().insert(key.to_string(), label.clone());
        }
        self.record_windows(key, windows, "command", "allowed", "command", |h| {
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
        });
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

    /// Background task: poll all registered quota sources on startup, periodically, and on nudge.
    pub async fn poll_loop(self: Arc<Self>) {
        let pollers = self.pollers.lock().unwrap().clone();
        if pollers.is_empty() {
            return;
        }
        let tick = pollers.iter().map(|p| p.min_tick()).min().unwrap_or(AGY_POLL);
        let run_all = |only_dirty: bool, min_age: f64| {
            let this = self.clone();
            let pollers = pollers.clone();
            async move {
                let futs = pollers.iter().map(|p| {
                    let this = this.clone();
                    let p = p.clone();
                    async move {
                        match p.as_ref() {
                            QuotaPoller::Agy { dirty, .. } => {
                                if only_dirty && !dirty.load(Ordering::Acquire) {
                                    return;
                                }
                                match p.fetch_agy_if_due(min_age).await {
                                    Ok(Some((w, st))) => this.set_windows(agy::KIND, w, &st, agy::KIND),
                                    Ok(None) => {}
                                    Err(e) => eprintln!("seimei: usage: {e}"),
                                }
                            }
                            QuotaPoller::Command(r) => match r.fetch_if_due(false).await {
                                Ok(Some(cu)) => this.set_command_usage(p.key(), cu),
                                Ok(None) => {}
                                Err(e) => {
                                    eprintln!("seimei: usage ({}): {e}", p.key());
                                    this.set_command_error(p.key(), &e);
                                }
                            },
                        }
                    }
                });
                futures_util::future::join_all(futs).await;
            }
        };
        run_all(false, 0.0).await;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(tick) => run_all(true, AGY_MIN_GAP).await,
                _ = self.wake.notified() => run_all(false, AGY_MIN_GAP).await,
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
                annotate_window(wkey, w, at);
            }
            let pools = group_quota_pools(windows.as_object().expect("windows is an object"));
            let accounts: Vec<Value> = raw_accounts
                .into_iter()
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
        let mut out: HashMap<String, Spend> = HashMap::new();
        for (key, root) in [(agy::KIND, agy_root), (CODEX_KIND, codex_root)] {
            if let Some(cache) = self.caches.get(key) {
                for (sid, s) in cache.lock().unwrap().all_sessions(root) {
                    out.entry(sid).or_default().merge(&s);
                }
            }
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

    fn record_windows(
        &self,
        key: &str,
        windows: Map<String, Value>,
        source: &str,
        status: &str,
        from: &str,
        extra: impl FnOnce(&mut Value),
    ) {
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
        extra(h);
        h["source"] = json!(source);
        h["status"] = json!(status);
        h["updated"] = json!(now());
        self.flush_locked(d);
    }

    /// Replace one harness's windows from a complete provider snapshot (e.g. Antigravity's `/usage`).
    pub fn set_windows(&self, key: &str, windows: Map<String, Value>, status: &str, from: &str) {
        self.record_windows(key, windows, key, status, from, |_| {});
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
                    let r = self
                        .caches
                        .get(agy::KIND)
                        .map(|c| c.lock().unwrap().rollup(agy_root, day, wk))
                        .unwrap_or_default();
                    out.push(make(agy::KIND, false, r));
                }
                CODEX_KIND => {
                    let codex_rollup = if codex_root.as_os_str().is_empty() {
                        HarnessRollup::default()
                    } else {
                        self.caches
                            .get(CODEX_KIND)
                            .map(|c| c.lock().unwrap().rollup(codex_root, day, wk))
                            .unwrap_or_default()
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
    let (day_j, _) = period_json_enriched(&h.rollup.day_models);
    let (week_j, wk_usd) = period_json_enriched(&h.rollup.week_models);
    let (all_j, _) = period_json_enriched(&h.rollup.all_models);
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
            "day": cache_json_enriched(&h.rollup.cache_day, h.explicit_ttl, flagged_day),
            "week": cache_json_enriched(&h.rollup.cache_week, h.explicit_ttl, flagged_week),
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

fn period_json_enriched(models: &HashMap<String, Spend>) -> (Value, f64) {
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let (mut usd_raw, mut messages, mut out_tok, mut in_tok) = (0.0, 0u64, 0u64, 0u64);
    let (mut map, mut unpriced) = (Map::new(), Vec::new());
    let mut rows: Vec<(&String, &Spend)> = models.iter().collect();
    rows.sort_by(|a, b| {
        b.1.usd.total_cmp(&a.1.usd).then_with(|| {
            (b.1.output + b.1.input + b.1.cache_read).cmp(&(a.1.output + a.1.input + a.1.cache_read))
        })
    });
    for (id, s) in &rows {
        usd_raw += s.usd;
        messages += s.calls;
        out_tok += s.output;
        in_tok += s.input + s.cache_read + s.cache_write;
        if !crate::cost::is_priced(id) {
            unpriced.push((*id).clone());
        }
        map.insert(
            (*id).clone(),
            json!({"usd": r2(s.usd), "messages": s.calls, "input": s.input, "cache_write": s.cache_write, "cache_read": s.cache_read, "output": s.output}),
        );
    }
    unpriced.sort();
    let total_usd = r2(usd_raw);
    let denom = if total_usd > 0.0 { total_usd } else { 1.0 };
    let mut model_list = Vec::with_capacity(rows.len());
    let mut split_parts = Vec::with_capacity(rows.len());
    for (id, s) in rows {
        let u = r2(s.usd);
        let share_pct = ((u / denom) * 100.0).round() as i64;
        let (disp, short) = (fmt_model(id), short_model(id));
        split_parts.push(format!("{share_pct}% {short}"));
        model_list.push(json!({
            "id": id, "display_model": disp, "short_model": short, "share_pct": share_pct,
            "usd": u, "input": s.input, "cache_read": s.cache_read, "cache_write": s.cache_write, "output": s.output,
            "total_tokens": s.input + s.cache_read + s.cache_write + s.output,
        }));
    }
    let v = json!({
        "usd": total_usd, "messages": messages, "models": map, "unpriced": unpriced,
        "total_tokens": out_tok + in_tok, "output_tokens": out_tok, "input_tokens": in_tok,
        "model_split": if model_list.len() > 1 { split_parts.join(", ") } else { String::new() },
        "model_list": model_list,
    });
    (v, total_usd)
}

fn ttl_display_json(explicit: bool, explicit_sec: Option<u64>, med: Option<f64>, min_m: Option<f64>, max_h: Option<f64>) -> Value {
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
            if lo == hi { format!("{} observed", fmt_dur(lo)) } else { format!("{} to {} range", fmt_dur(lo), fmt_dur(hi)) }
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
    let inv_pct = if agg.continuing_turns > 0 { agg.rebuilds as f64 / agg.continuing_turns as f64 * 100.0 } else { 0.0 };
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

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let d = std::env::temp_dir().join(format!("seimei-usage-{tag}-{}", crate::util::uuid4()));
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn quota(five: f64, week: f64) -> Map<String, Value> {
        Map::from_iter([
            ("five_hour".into(), json!({"label": "Gemini 5-hour", "utilization": five, "resets_at": 1995886204.0})),
            ("seven_day".into(), json!({"label": "Gemini Weekly", "utilization": week, "resets_at": 1996473004.0})),
        ])
    }

    fn agy_step(idx: u64, ts: &str, model: &str, inp: u64, cr: u64, out: u64) -> String {
        json!({"step_index": idx, "type": "PLANNER_RESPONSE", "model": model, "created_at": ts,
            "input_tokens": inp, "cache_read_tokens": cr, "output_tokens": out}).to_string()
    }

    #[test]
    fn rate_limits_harnesses_migration_and_primary_selection() {
        let d = TempDir::new("core");
        let u = Usage::new(&d.0, None);
        let r = json!({"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.42, "resetsAt": 1995880000});
        u.limit(&r, harness::KIND, "seimei", "s1");
        u.limit(&r, harness::KIND, "dev", "s2");
        let lines: Vec<Value> = std::fs::read_to_string(d.0.join("rate-limits.jsonl")).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!((lines.len(), lines[1]["from"].as_str(), lines[1]["session"].as_str(), lines[0]["info"]["utilization"].as_f64()), (2, Some("dev"), Some("s2"), Some(0.42)));

        // set_windows replaces prior provider windows; rate_limit never overwrites another harness.
        u.set_primary(agy::KIND);
        u.set_windows(agy::KIND, Map::from_iter([("seven_day_overage_included".into(), json!({"utilization": 0.06, "resets_at": 1795100400.0}))]), "allowed", "agy");
        let mut wins = quota(0.0563901, 0.0155317);
        wins.insert("3p-5h".into(), json!({"label": "3P 5-hour", "utilization": 0.0, "resets_at": null}));
        u.set_windows(agy::KIND, wins, "allowed", "agy");
        u.limit(&json!({"status": "allowed", "rateLimitType": "seven_day", "utilization": 0.73, "resetsAt": 1996470000}), harness::KIND, "dev", "s1");

        let snap = u.snapshot();
        assert!(snap["windows"].get("seven_day_overage_included").is_none());
        assert_eq!((snap["harness"].as_str(), snap["by_harness"][harness::KIND]["windows"]["five_hour"]["utilization"].as_f64(), snap["by_harness"][harness::KIND]["windows"]["seven_day"]["utilization"].as_f64()), (Some("agy"), Some(0.42), Some(0.73)));
        let reloaded = Usage::new(&d.0, None);
        reloaded.set_primary(agy::KIND);
        assert_eq!(reloaded.snapshot()["by_harness"]["agy"]["windows"]["seven_day"]["utilization"], 0.0155317);
        let rep = u.report(None, &HashMap::new());
        assert!(rep.contains("Gemini 5-hour window: 5.64% used") && rep.contains("3P 5-hour window: 0.00% used\n") && rep.contains("Weekly window: 73.00% used"), "{rep}");

        // Fallback to last-read harness and migration of legacy usage.json.
        let d2 = TempDir::new("old");
        std::fs::write(d2.0.join("usage.json"), json!({"source": "agy", "status": "allowed", "updated": 1990000000.0, "windows": {"five_hour": {"utilization": 0.2, "resets_at": 1995886204.0}}, "history": {"1995886204": 0.2}, "warned": {}, "seen": {}}).to_string()).unwrap();
        let u2 = Usage::new(&d2.0, None);
        assert_eq!(u2.snapshot()["by_harness"]["agy"]["windows"]["five_hour"]["utilization"], 0.2);
        assert!(u2.data.lock().unwrap().get("windows").is_none());
        u2.limit(&r, harness::KIND, "seimei", "s1");
        assert_eq!((u2.snapshot()["harness"].as_str(), u2.week_resets()), (Some(harness::KIND), None));

        // harness_key resolution.
        let agents = BTreeMap::from([("gem".into(), Agent { command: "/usr/bin/agy".into(), ..Default::default() }), ("codex".into(), Agent { command: "codex-acp".into(), ..Default::default() })]);
        assert_eq!((harness_key(None, Some(&agents)), harness_key(Some("acp:gem"), Some(&agents)), harness_key(Some("acp:codex"), Some(&agents)), harness_title("codex")), (harness::KIND.into(), "agy".into(), "codex".into(), "Codex".into()));
    }

    #[test]
    fn today_counts_every_session_and_keeps_harness_tallies_separate() {
        let d = TempDir::new("today");
        let (state, projects, agy_root) = (d.0.join("state"), d.0.join("projects/p"), d.0.join("agy"));
        for p in [&state, &projects] { std::fs::create_dir_all(p).unwrap(); }
        let t = chrono::Utc::now().to_rfc3339();
        let msg = |sid: &str, id: &str, out: u64| json!({"sessionId": sid, "timestamp": t, "message": {"id": id, "model": "claude-haiku-4-5", "usage": {"input_tokens": 1000, "output_tokens": out, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}}}).to_string();
        std::fs::write(projects.join("mine.jsonl"), msg("mine", "m1", 500) + "\n").unwrap();
        std::fs::write(projects.join("dev.jsonl"), msg("dev-sid", "m2", 900) + "\n").unwrap();
        let tr = agy_root.join("brain/gsid/.system_generated/logs/transcript.jsonl");
        std::fs::create_dir_all(tr.parent().unwrap()).unwrap();
        std::fs::write(&tr, [agy_step(0, "2001-01-01T00:00:00Z", "gemini-4-neon-low", 9, 0, 9), agy_step(1, &t, "gemini-4-neon-low", 300, 2000, 40), agy_step(2, &t, "gemini-4-neon-low", 300, 2000, 10), agy_step(2, &t, "gemini-4-neon-low", 300, 2000, 60)].join("\n") + "\n").unwrap();

        let u = Usage::new(&state, None);
        let tok = |inp: i64, out: i64| json!({"m": {"inputTokens": inp, "outputTokens": out, "cacheReadInputTokens": 0, "cacheCreationInputTokens": 0}});
        u.turn("seimei", harness::KIND, "s-builtin", Some(&tok(100, 500)), true);
        u.turn("seimei", "codex", "s-codex", Some(&tok(20, 80)), true);
        u.turn("seimei", "codex", "s-codex", Some(&tok(40, 140)), true);
        u.turn("seimei", harness::KIND, "s-builtin", Some(&tok(150, 700)), true);

        let cost = Cost::new(&d.0.join("projects"));
        let own: Own = [("dev-sid".into(), "shikigami dev".into())].into();
        let v = u.today(&cost, &agy_root, &own);
        let rows = v["sessions"].as_array().unwrap();
        let row = |id: &str| rows.iter().find(|r| r["id"] == id).unwrap();
        assert_eq!((row("dev-sid")["who"].as_str(), row("mine")["who"].as_str(), row("gsid")["calls"].as_u64(), row("gsid")["output"].as_u64()), (Some("shikigami"), Some("yours"), Some(2), Some(100)));
        assert_eq!((v["harnesses"][harness::KIND]["output"].as_u64(), v["harnesses"]["agy"]["output"].as_u64(), v["harnesses"]["codex"]["output"].as_u64()), (Some(1400), Some(100), Some(140)));
        let rep = u.report(None, &HashMap::new());
        assert!(rep.contains(&format!("- seimei on {}: 700 / 150 over 2 turns", harness::TITLE)) && rep.contains("- seimei on Codex: 140 / 40 over 2 turns"));
        let ph = Usage::per_harness(&u.today_rows(&cost, &agy_root, &own)).join("\n");
        assert!(ph.contains("- Antigravity: 1 session, 100 / 5k, $") && ph.contains("- gsid [yours]: 100 / 5k / 2"));
    }

    #[test]
    fn agy_cache_tracking_is_idempotent_and_survives_restart() {
        let d = TempDir::new("agy-cache");
        let (state, root, sid) = (d.0.join("state"), d.0.join("agy"), "s-cache-1");
        let tr = root.join("brain").join(sid).join(".system_generated/logs/transcript.jsonl");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(tr.parent().unwrap()).unwrap();
        let mut lines = vec![agy_step(1, "2026-11-28T12:00:00Z", "gemini-4-neon-high", 80_000, 0, 100), agy_step(2, "2026-11-28T12:05:00Z", "gemini-4-neon-high", 82_000, 0, 100)];
        std::fs::write(&tr, lines.join("\n") + "\n").unwrap();

        let u = Usage::new(&state, None);
        u.seed_agy_cache(Some(&root), sid);
        assert!(u.check_agy_cache(Some(&root), sid).is_empty());

        lines.extend([agy_step(3, "2026-11-28T12:05:10Z", "gemini-4-neon-high", 2_000, 82_000, 100), agy_step(4, "2026-11-28T12:12:10Z", "gemini-4-neon-high", 85_000, 0, 100)]);
        std::fs::write(&tr, lines.join("\n") + "\n").unwrap();
        assert_eq!(u.check_agy_cache(Some(&root), sid), vec!["Prompt cache reset: 84k to 0 cached (85k uncached, 7 min gap, idle expiry)."]);
        assert!(u.check_agy_cache(Some(&root), sid).is_empty());

        let u2 = Usage::new(&state, None);
        u2.seed_agy_cache(Some(&root), sid);
        lines.push(agy_step(5, "2026-11-28T12:13:00Z", "gemini-4-hydrogen-medium", 86_000, 0, 100));
        std::fs::write(&tr, lines.join("\n") + "\n").unwrap();
        assert_eq!(u2.check_agy_cache(Some(&root), sid), vec!["Prompt cache reset: 85k to 0 cached (86k uncached, 50 s gap, model gemini-4-neon-high -> gemini-4-hydrogen-medium)."]);

        lines.extend([agy_step(6, "2026-11-28T12:13:10Z", "gemini-4-hydrogen-medium", 2_000, 86_000, 100), agy_step(7, "2026-11-28T12:13:20Z", "gemini-4-hydrogen-medium", 90_000, 0, 100), agy_step(8, "2026-11-28T12:13:30Z", "gemini-4-hydrogen-medium", 2_000, 88_000, 100)]);
        std::fs::write(&tr, lines.join("\n") + "\n").unwrap();
        assert_eq!(u2.check_agy_cache(Some(&root), sid), vec!["Prompt cache reset: 88k to 0 cached (90k uncached, 10 s gap, temporary upstream miss)."]);
    }

    #[test]
    fn cost_all_and_today_enriched_cover_weekly_rollups_yield_and_flagged_sessions() {
        let d = TempDir::new("v6");
        let (state, projects, agy_root, codex_root) = (d.0.join("state"), d.0.join("projects"), d.0.join("agy"), d.0.join("codex"));
        for p in [&state, &projects, &agy_root, &codex_root] { std::fs::create_dir_all(p).unwrap(); }
        let at = now();
        let ts = |delta: f64| chrono::DateTime::from_timestamp((at - delta) as i64, 0).unwrap().to_rfc3339();
        for (sid, lines) in [
            ("s-good", vec![agy_step(1, &ts(2.0 * 86400.0), "gemini-4-neon-high", 100_000, 900_000, 50_000), agy_step(2, &ts(120.0), "gemini-4-neon-high", 10_000, 190_000, 20_000)]),
            ("s-bad", vec![agy_step(1, &ts(120.0), "gemini-4-neon-high", 100_000, 0, 10_000), agy_step(2, &ts(60.0), "gemini-4-neon-high", 100_000, 100_000, 10_000)]),
        ] {
            let p = agy_root.join(format!("brain/{sid}/.system_generated/logs/transcript.jsonl"));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        }
        let u = Usage::new(&state, None);
        u.set_windows(agy::KIND, Map::from_iter([
            ("five_hour".into(), json!({"label": "Gemini 5-hour", "utilization": 0.2, "resets_at": at + 3600.0})),
            ("seven_day".into(), json!({"label": "Gemini Weekly", "utilization": 0.25, "resets_at": at + 4.0 * 86400.0})),
        ]), "allowed", agy::KIND);

        let cost = Cost::new(&projects);
        let own: Own = [("s-bad".into(), "shikigami bad-worker".into())].into();
        let meta = HashMap::from([("s-bad".into(), SessionMeta { worker_id: Some("w-1".into()), state: "running".into(), model: "gemini-4-neon-high".into(), effort: "high".into(), context: "1M".into(), cwd: "/tmp/proj".into(), wall_sec: 600.0, busy_sec: 500.0, ..Default::default() })]);

        let c = u.cost_all(&cost, &agy_root, &codex_root, &own);
        let agy_c = &c["by_harness"]["agy"];
        assert_eq!((&agy_c["has_weekly_quota"], &agy_c["week_label"], &agy_c["week"]["model_list"][0]["display_model"]), (&json!(true), &json!("Quota week"), &json!("Gemini 4 Neon")));
        assert_eq!((&agy_c["cache"]["day"]["ttl_display"]["label"], agy_c["cache"]["day"]["cause_list"].as_array().unwrap().len()), (&json!("TTL (LRU)"), 4));
        let wk_usd = agy_c["week"]["usd"].as_f64().unwrap();
        assert!((agy_c["yield"]["at_100_pct"].as_f64().unwrap() - wk_usd * 4.0).abs() < 0.05);
        let fl = &agy_c["cache"]["day"]["flagged_sessions"][0];
        assert_eq!((&fl["id"], &fl["name"], &fl["cache_tone"], &fl["cache_pct"]), (&json!("s-bad"), &json!("bad-worker"), &json!("bad"), &json!("33.3%")));

        let t = u.today_enriched(&cost, &agy_root, &codex_root, &own, &meta);
        let wrow = t["by_harness"]["agy"]["day"].as_array().unwrap().iter().find(|r| r["id"] == "s-bad").unwrap();
        assert_eq!((&wrow["worker_id"], &wrow["state"], &wrow["role_label"], &wrow["time_text"], &wrow["reopened_text"]), (&json!("w-1"), &json!("working"), &json!("working"), &json!("10m, busy 8m"), &json!("Never")));
        assert!(wrow["share_text"].as_str().unwrap().contains("today") && wrow["weekly_quota_share_pct"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn analytics_formatting_pools_labels_heads_up_and_staleness() {
        for (raw, full, short) in [("vendor-opus-4-6-high", "Opus 4.6", "Opus 4.6"), ("acme-sonnet-4-6", "Sonnet 4.6", "Sonnet"), ("gemini-2.5-flash", "Gemini 2.5 Flash", "Flash"), ("gpt-5.3-codex-mini", "GPT-5.3 Codex Mini", "Mini"), ("gpt-oss-120b", "GPT-OSS 120B", "GPT-OSS 120B")] {
            assert_eq!((fmt_model(raw), short_model(raw)), (full.into(), short.into()));
        }
        assert_eq!((short_pool_name("Third-party and GPT models"), fmt_rate_pct(87.34), reopened_text("shikigami", 2, 1, 1, 0), reopened_text("yours", 1, 1, 0, 0)), ("Third-party & GPT".into(), "87.3%".into(), "2 times (1 seimei, 1 you)".into(), "".into()));
        for (k, want) in [("five_hour", "5-hour"), ("seven_day", "Weekly"), ("seven_day_opus", "Weekly (Opus)"), ("seven_day_oauth_apps", "Weekly (OAuth)"), ("five_hour_burst", "5-hour (Burst)"), ("extra_usage_tier", "Extra Usage Tier")] {
            assert_eq!(name(k), want);
        }
        let at = 1_800_000_000.0;
        assert!(burn_projection(0.01, at + 3600.0, FIVE, at).is_none());
        assert_eq!(burn_projection(0.25, at + 9000.0, FIVE, at).unwrap()["tone"], "ok");
        assert_eq!(burn_projection(0.60, at + 9000.0, FIVE, at).unwrap()["tone"], "warn");
        assert_eq!(burn_projection(0.92, at + 9000.0, FIVE, at).unwrap()["tone"], "bad");
        assert_eq!(ttl_display_json(true, Some(3600), None, None, None)["val"], "1h");
        assert_eq!(ttl_display_json(false, None, Some(420.0), Some(300.0), Some(600.0))["val"], "~7m median");

        // Multi-pool grouping, zero-pct null-reset preservation, quota heads-up, and stale harness filtering.
        let d = TempDir::new("pools");
        let now_t = now();
        let u = Usage::new(&d.0, None);
        u.set_primary(agy::KIND);
        u.set_windows(agy::KIND, Map::from_iter([
            ("3p-weekly".into(), json!({"label": "Third-party & GPT Weekly", "group": "Third-party and GPT models", "window": "weekly", "utilization": 0.0, "resets_at": null})),
            ("3p-5h".into(), json!({"label": "Third-party & GPT 5-hour", "group": "Third-party and GPT models", "window": "5h", "utilization": 0.4, "resets_at": now_t + 3600.0})),
            ("seven_day".into(), json!({"label": "Gemini Weekly", "group": "Gemini Models", "window": "weekly", "utilization": 0.2, "resets_at": now_t + 86400.0})),
            ("five_hour".into(), json!({"label": "Gemini 5-hour", "group": "Gemini Models", "window": "5h", "utilization": 0.85, "resets_at": now_t + 3600.0})),
        ]), "allowed", agy::KIND);
        let snap = u.snapshot();
        assert_eq!((&snap["pools"][0]["name"], &snap["pools"][0]["windows"][0]["tone"], &snap["pools"][1]["name"], snap["by_harness"]["agy"]["windows"].as_object().unwrap().len()), (&json!("Gemini"), &json!("warn"), &json!("Third-party & GPT"), 4));
        assert!(u.quota_heads_up_at("agy", "gemini-pro", now_t).is_some() && u.quota_heads_up_at("agy", "opus", now_t).is_none());

        // Stale non-primary omitted, stale primary kept and marked stale.
        let d2 = TempDir::new("stale");
        let (old, expired, live) = (now_t - 90000.0, now_t - 3600.0, now_t + 3600.0);
        std::fs::write(d2.0.join("usage.json"), json!({"by_harness": {
            "agy": {"windows": {"five_hour": {"label": "Gemini 5-hour", "utilization": 0.0, "resets_at": expired}}, "source": "agy", "status": "allowed", "updated": old, "history": {}, "warned": {}},
            "claude": {"windows": {"five_hour": {"label": "5-hour", "utilization": 0.5, "resets_at": expired}}, "source": "claude", "status": "allowed", "updated": old, "history": {}, "warned": {}},
            "codex": {"windows": {"five_hour": {"label": "5-hour", "utilization": 0.3, "resets_at": live}}, "source": "codex", "status": "allowed", "updated": now_t, "history": {}, "warned": {}},
        }}).to_string()).unwrap();
        let u2 = Usage::new(&d2.0, None);
        u2.set_primary(agy::KIND);
        let by = u2.snapshot()["by_harness"].as_object().unwrap().clone();
        assert!(by.contains_key("agy") && by["agy"]["windows"]["five_hour"]["stale"] == true && by.contains_key("codex") && !by.contains_key("claude"));
    }

    #[tokio::test]
    async fn agy_dirty_flag_gates_idle_polling_and_nudges() {
        let d = TempDir::new("dirty");
        let script = d.0.join("fake-agy.sh");
        let payload = json!({"command": {"data": {"groups": [{"name": "Gemini Models", "buckets": [{"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.9, "reset_time": "2030-01-01T00:00:00Z"}]}]}}});
        std::fs::write(&script, format!("#!/bin/sh\nprintf '%s\\n' '{payload}'\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let u = Usage::new(&d.0, None);
        u.enable_agy(QuotaPoll { command: script, env: vec![], primary_model: "gemini-4-neon-high".into() });
        assert!(u.is_agy_dirty() && u.refresh_agy(0.0).await.unwrap() && !u.is_agy_dirty());
        u.nudge();
        assert!(u.is_agy_dirty() && !u.refresh_agy(AGY_MIN_GAP).await.unwrap() && u.is_agy_dirty());
        assert!(u.refresh_agy(0.0).await.unwrap() && !u.is_agy_dirty());
    }

    #[test]
    fn config_driven_harnesses_derive_opt_out_and_override_order() {
        let agents = BTreeMap::from([
            ("alpha".into(), Agent { command: "alpha-acp".into(), usage: true, ..Default::default() }),
            ("silent".into(), Agent { command: "silent-acp".into(), usage: false, ..Default::default() }),
            ("custom_agent".into(), Agent { command: "ca-acp".into(), usage: true, usage_command: Some(vec!["/bin/true".into()]), ..Default::default() }),
        ]);
        let tbl: toml::Table = toml::from_str("[custom.billing]\nlabel = \"Cloud Budget\"\nusage_command = [\"/bin/echo\", \"{}\"]\n").unwrap();
        let cfg = usage_config_from("claude", Some("acp:alpha"), &agents, Some(&tbl));
        assert_eq!((cfg.active_harnesses, cfg.custom_titles.get("billing").map(String::as_str), cfg.commands.len()), (vec!["claude".into(), "alpha".into(), "custom_agent".into(), "billing".into()], Some("Cloud Budget"), 2));

        let ov: toml::Table = toml::from_str("harnesses = [\"billing\", \"acp:alpha\"]\n[custom.billing]\nusage_command = [\"/bin/echo\", \"{}\"]\n").unwrap();
        let cfg2 = usage_config_from("claude", None, &agents, Some(&ov));
        assert_eq!((cfg2.active_harnesses, cfg2.commands.len()), (vec!["billing".into(), "alpha".into()], 1));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn usage_command_hook_multi_window_accounts_ttl_and_failure_isolation() {
        use std::os::unix::fs::PermissionsExt;
        let d = TempDir::new("cmd");
        let (ok_s, bad_s, cnt) = (d.0.join("ok.sh"), d.0.join("bad.sh"), d.0.join("runs.txt"));
        std::fs::write(&ok_s, format!("#!/bin/sh\necho x >> \"{}\"\ncat <<'EOF'\n{{\"label\":\"Acme API\",\"windows\":[{{\"name\":\"5-hour\",\"pct\":12.5,\"resets_at\":\"2030-01-01T05:00:00Z\",\"detail\":\"25 / 200 req\"}},{{\"name\":\"Weekly\",\"pct\":34.5,\"resets_at\":\"2030-01-07T00:00:00Z\"}},{{\"name\":\"Monthly Budget\",\"pct\":82.0}}],\"accounts\":[{{\"name\":\"primary\",\"windows\":[{{\"name\":\"5-hour\",\"pct\":10.0}},{{\"name\":\"Weekly\",\"pct\":40.0}}]}}]}}\nEOF\n", cnt.display())).unwrap();
        std::fs::write(&bad_s, "#!/bin/sh\necho 'auth expired' >&2\nexit 1\n").unwrap();
        for p in [&ok_s, &bad_s] { std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap(); }

        let tbl: toml::Table = toml::from_str(&format!("harnesses = [\"acme\", \"broken\"]\nttl_secs = 60\n[custom.acme]\nusage_command = [\"{}\"]\n[custom.broken]\nusage_command = \"{}\"\n", ok_s.display(), bad_s.display())).unwrap();
        let u = Usage::new(&d.0, None);
        u.set_windows("legacy_unused", Map::from_iter([("five_hour".into(), json!({"utilization": 0.5}))]), "allowed", "test");
        u.configure(usage_config_from("claude", None, &BTreeMap::new(), Some(&tbl)));
        u.refresh_commands(false).await;

        let snap = u.snapshot();
        let by = snap["by_harness"].as_object().unwrap();
        assert_eq!(snap["order"], json!(["acme", "broken"]));
        assert!(!by.contains_key("legacy_unused") && by["acme"]["title"] == "Acme API" && by["acme"]["pools"][0]["windows"].as_array().unwrap().len() == 3);
        assert_eq!(by["acme"]["accounts"][0]["windows"].as_array().unwrap().len(), 2);
        assert!(by["broken"]["error"].as_str().unwrap_or("").contains("auth expired"));
        u.refresh_commands(false).await;
        assert_eq!(std::fs::read_to_string(&cnt).unwrap().lines().count(), 1);
    }
}

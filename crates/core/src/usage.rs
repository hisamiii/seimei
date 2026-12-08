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
use crate::usage_cache::{AgyUsageCache, CodexUsageCache, HarnessRollup, SessionSummary};
use crate::util::{append_line, local_time, now, read_json, save_json};
use crate::workers::{Agent, harness};

const CODEX_KIND: &str = "codex";
const FLAGGED_MIN_TOKENS: u64 = 100_000;
const FLAGGED_HIT_THRESHOLD: f64 = 0.75;

const NAMES: [(&str, &str); 2] = [("five_hour", "5-hour"), ("seven_day", "Weekly")];
const WARN_AT: [f64; 2] = [0.8, 0.95];
const FIVE: f64 = 5.0 * 3600.0;
const TOP: usize = 10;
const AGY_POLL: Duration = Duration::from_secs(300);
pub const AGY_MIN_GAP: f64 = 120.0;

fn name(key: &str) -> &str {
    NAMES.iter().find(|n| n.0 == key).map_or(key, |n| n.1)
}

fn window_label(key: &str, w: &Value) -> String {
    if let Some(l) = w["label"].as_str().filter(|s| !s.is_empty()) {
        return l.to_string();
    }
    name(key).to_string()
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
        json!({
            "harness": self.harness, "id": self.id, "name": self.name, "who": self.who,
            "usd": self.usd.map(|u| (u * 100.0).round() / 100.0), "calls": s.calls, "input": s.input,
            "output": s.output, "cache_read": s.cache_read, "cache_write": s.cache_write,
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
    tally: Mutex<AgyUsageCache>,
}

impl AgyState {
    fn new(state: &Path) -> AgyState {
        AgyState {
            poll: OnceLock::new(),
            last: tokio::sync::Mutex::new(0.0),
            dirty: AtomicBool::new(true),
            wake: Arc::new(Notify::new()),
            tally: Mutex::new(AgyUsageCache::open(state.join("agy-usage-cache.json"))),
        }
    }

    fn enable(&self, cfg: QuotaPoll) {
        let _ = self.poll.set(cfg);
    }

    fn enabled(&self) -> bool {
        self.poll.get().is_some()
    }

    fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
    }

    fn nudge(&self) {
        if self.enabled() {
            self.dirty.store(true, Ordering::Release);
            self.wake.notify_one();
        }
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

    fn today(&self, root: &Path, day: f64) -> Vec<(String, Spend)> {
        self.tally.lock().unwrap().since(root, day)
    }

    fn rollup(&self, root: &Path, day: f64, week: f64) -> HarnessRollup {
        self.tally.lock().unwrap().rollup(root, day, week)
    }

    fn all_sessions(&self, root: &Path) -> HashMap<String, Spend> {
        self.tally.lock().unwrap().all_sessions(root)
    }

    fn evict_idle(&self) {
        self.tally.lock().unwrap().evict_idle();
    }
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
    agy: AgyState,
    codex: Mutex<CodexUsageCache>,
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
            agy: AgyState::new(state),
            codex: Mutex::new(CodexUsageCache::open(state.join("codex-usage-cache.json"))),
        }
    }

    /// Drop idle in-memory transcript caches for non-default harnesses.
    pub fn evict_idle(&self) {
        self.agy.evict_idle();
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

    /// Enable Antigravity quota polling via `agy -p /usage --output-format json`.
    pub fn enable_agy(&self, cfg: QuotaPoll) {
        self.agy.enable(cfg);
    }

    /// Ask any polled harness quota tracker to refresh soon (debounced by `AGY_MIN_GAP`).
    pub fn nudge(&self) {
        self.agy.nudge();
    }

    /// Refresh Antigravity quota if configured and older than `min_age` seconds; returns whether a fresh reading landed.
    pub async fn refresh_agy(&self, min_age: f64) -> Result<bool, String> {
        let Some((windows, status)) = self.agy.fetch_if_due(min_age).await? else { return Ok(false) };
        self.set_windows(agy::KIND, windows, &status, agy::KIND);
        Ok(true)
    }

    /// Background task: poll Antigravity quota on startup, periodically, and after turns end.
    pub async fn poll_loop(self: Arc<Self>) {
        if !self.agy.enabled() {
            return;
        }
        if let Err(e) = self.refresh_agy(0.0).await {
            eprintln!("seimei: usage: {e}");
        }
        loop {
            tokio::select! {
                _ = tokio::time::sleep(AGY_POLL) => {
                    if !self.agy.is_dirty() {
                        continue;
                    }
                }
                _ = self.agy.wake.notified() => {}
            }
            if let Err(e) = self.refresh_agy(AGY_MIN_GAP).await {
                eprintln!("seimei: usage: {e}");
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

    /// The harness the top-level windows show: the primary once it has a reading, else the one read last.
    fn main_key(&self, d: &Value) -> Option<String> {
        let by = d["by_harness"].as_object()?;
        let read = |h: &Value| h["windows"].as_object().is_some_and(|w| !w.is_empty());
        let primary = self.primary.get().map_or(harness::KIND, String::as_str);
        if by.get(primary).is_some_and(read) {
            return Some(primary.into());
        }
        let updated = |h: &Value| h["updated"].as_f64().unwrap_or(0.0);
        by.iter().filter(|(_, h)| read(h)).max_by(|a, b| updated(a.1).total_cmp(&updated(b.1))).map(|(k, _)| k.clone())
    }

    fn snap(&self, d: &mut Value) -> Value {
        Usage::roll(d);
        let at = now();
        let main = self.main_key(d);
        let mut keys: Vec<String> = main.iter().cloned().collect();
        keys.extend(
            d["by_harness"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys())
                .filter(|k| main.as_ref() != Some(k))
                .cloned(),
        );
        let mut by = Map::new();
        for k in keys {
            let h = &d["by_harness"][&k];
            let mut windows = h["windows"].clone();
            if windows.as_object().is_none_or(|w| w.is_empty()) {
                continue;
            }
            // A window past its reset has started over; the next reading fills it in.
            for w in windows.as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
                if w["resets_at"].as_f64().is_some_and(|r| r > 0.0 && r <= at) {
                    w["utilization"] = json!(0.0);
                    w["stale"] = json!(true);
                }
            }
            let title = harness_title(&k);
            by.insert(
                k,
                json!({"title": title, "source": h["source"], "windows": windows, "status": h["status"], "updated": h["updated"]}),
            );
        }
        let top = main.as_ref().and_then(|k| by.get(k)).cloned().unwrap_or_else(|| json!({"windows": {}}));
        json!({
            "type": "usage",
            "harness": main,
            "source": top["source"],
            "windows": top["windows"],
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

    /// All-time spend per session id across non-default harnesses (Antigravity and Codex).
    pub fn extra_sessions(&self, agy_root: &Path, codex_root: &Path) -> HashMap<String, Spend> {
        let mut out = self.agy.all_sessions(agy_root);
        for (sid, s) in self.codex.lock().unwrap().all_sessions(codex_root) {
            out.entry(sid).or_default().merge(&s);
        }
        out
    }

    fn changed(&self, d: &mut Value) {
        save_json(&self.path, d);
        if let Some(ev) = &self.events {
            ev.flash(self.snap(d));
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
        self.changed(&mut d);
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
            let label = Usage::warn_label(&d, key, name(&wkey).to_string());
            self.warn(&mut d, key, &wkey, &label, used, resets);
        }
        let h = Usage::entry(&mut d, key);
        h["source"] = Value::Null;
        h["status"] = raw["status"].clone();
        h["updated"] = json!(now());
        self.changed(&mut d);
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
            let text = format!("{label} {}% used, resets {when}", pct(used));
            let clock = resets.map_or_else(|| json!([]), |r| json!([[r, when]]));
            if let Some(ev) = &self.events {
                ev.add(json!({"type": "system", "level": "warn", "text": text, "clock": clock}));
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
        while seen.len() > 300 {
            let Some(first) = seen.keys().next().cloned() else { break };
            seen.shift_remove(&first);
        }
        let Some(base) = base else {
            save_json(&self.path, &*d);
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
        self.changed(&mut d);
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
        let Some(last) = agy::last_step_usage(root, session) else { return };
        let Ok(val) = serde_json::to_value(last) else { return };
        let mut d = self.data.lock().unwrap();
        let cache = d["agy_cache"].as_object_mut().expect("agy_cache is an object");
        if cache.contains_key(session) {
            return;
        }
        cache.insert(session.into(), val);
        while cache.len() > 300 {
            let Some(first) = cache.keys().next().cloned() else { break };
            cache.shift_remove(&first);
        }
        save_json(&self.path, &*d);
    }

    /// Check new `PLANNER_RESPONSE` steps for an Antigravity session and return any prompt cache invalidation notices.
    pub fn check_agy_cache(&self, root: Option<&Path>, session: &str) -> Vec<String> {
        if session.is_empty() {
            return vec![];
        }
        let prev: Option<agy::StepUsage> = {
            let d = self.data.lock().unwrap();
            d["agy_cache"].get(session).and_then(|v| serde_json::from_value(v.clone()).ok())
        };
        let after = prev.as_ref().map(|p| p.step_index);
        let steps = agy::read_step_usage(root, session, after);
        if steps.is_empty() {
            return vec![];
        }
        let mut notices = vec![];
        for (i, cur) in steps.iter().enumerate() {
            let p = if i == 0 { prev.as_ref() } else { Some(&steps[i - 1]) };
            if let Some(p) = p
                && let Some(msg) = agy::cache_invalidation_notice(p, cur, steps.get(i + 1))
            {
                notices.push(msg);
            }
        }
        if let Some(last) = steps.last()
            && let Ok(val) = serde_json::to_value(last)
        {
            let mut d = self.data.lock().unwrap();
            let cache = d["agy_cache"].as_object_mut().expect("agy_cache is an object");
            cache.shift_remove(session);
            cache.insert(session.into(), val);
            while cache.len() > 300 {
                let Some(first) = cache.keys().next().cloned() else { break };
                cache.shift_remove(&first);
            }
            save_json(&self.path, &*d);
        }
        notices
    }

    /// Every session's tokens today, largest output first: seimei's and the user's own, from each harness's transcripts on this server.
    /// A harness with no transcripts here counts from the turns seimei saw. agy_root: Antigravity's data folder. Blocking: it reads files.
    fn today_rows(&self, cost: &Cost, agy_root: &Path, own: &Own) -> Vec<Row> {
        let day = crate::cost::day_start(now());
        let mut rows = vec![];
        self.collect_builtin_today(cost, day, own, &mut rows);
        self.collect_agy_today(agy_root, day, own, &mut rows);
        self.collect_other_today(&mut rows);
        rows.sort_by_key(|r| std::cmp::Reverse(r.spend.output));
        rows
    }

    fn collect_builtin_today(&self, cost: &Cost, day: f64, own: &Own, rows: &mut Vec<Row>) {
        cost.refresh();
        for (sid, s) in cost.sessions(day, f64::INFINITY) {
            let (name, who) = own.get(&sid).map_or_else(|| (session_name(cost, &sid, own), "yours"), |l| owner(l));
            rows.push(Row { harness: harness::KIND.into(), id: sid, name, who, usd: Some(s.usd), spend: s });
        }
    }

    fn collect_agy_today(&self, agy_root: &Path, day: f64, own: &Own, rows: &mut Vec<Row>) {
        for (sid, s) in self.agy.today(agy_root, day) {
            let (name, who) = agy_session_owner(agy_root, &sid, own);
            rows.push(Row { harness: agy::KIND.into(), id: sid, name, who, usd: Some(s.usd), spend: s });
        }
    }

    fn collect_other_today(&self, rows: &mut Vec<Row>) {
        let today = self.snapshot()["today"]["sessions"].clone();
        for (slot, t) in today.as_object().into_iter().flatten() {
            let key = entry_harness(t);
            if key == harness::KIND || key == agy::KIND {
                continue;
            }
            if rows.iter().any(|r| r.harness == key) {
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
        let at = now();
        let day = crate::cost::day_start(at);
        cost.refresh();

        let (builtin_week, builtin_has_wk, builtin_wk_util) = self.harness_week_window(harness::KIND, at);
        let (agy_week, agy_has_wk, agy_wk_util) = self.harness_week_window(agy::KIND, at);
        let (codex_week, codex_has_wk, codex_wk_util) = self.harness_week_window(CODEX_KIND, at);

        let agy_rollup = self.agy.rollup(agy_root, day, agy_week);
        let codex_rollup = if codex_root.as_os_str().is_empty() {
            HarnessRollup::default()
        } else {
            self.codex.lock().unwrap().rollup(codex_root, day, codex_week)
        };

        // Top-level rows for backward compatibility with older clients.
        let builtin_day_map = cost.sessions(day, f64::INFINITY);
        let mut rows = vec![];
        for (sid, s) in &builtin_day_map {
            let (name, who) = own.get(sid).map_or_else(|| (session_name(cost, sid, own), "yours"), |l| owner(l));
            rows.push(Row { harness: harness::KIND.into(), id: sid.clone(), name, who, usd: Some(s.usd), spend: s.clone() });
        }
        for s in &agy_rollup.sessions_day {
            let (name, who) = agy_session_owner(agy_root, &s.sid, own);
            rows.push(Row {
                harness: agy::KIND.into(),
                id: s.sid.clone(),
                name,
                who,
                usd: Some(s.spend.usd),
                spend: s.spend.clone(),
            });
        }
        for s in &codex_rollup.sessions_day {
            let (name, who) = codex_session_owner(s, own);
            rows.push(Row {
                harness: CODEX_KIND.into(),
                id: s.sid.clone(),
                name,
                who,
                usd: Some(s.spend.usd),
                spend: s.spend.clone(),
            });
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

        // 1. Antigravity
        if agy_rollup.has_data() {
            let wk_usd: f64 = agy_rollup.week_models.values().map(|s| s.usd).sum();
            let proj_full = projected_full_week(wk_usd, agy_wk_util);
            let day_list = enrich_transcript_sessions(agy::KIND, &agy_rollup.sessions_day, agy_root, own, meta, proj_full);
            let week_list = enrich_transcript_sessions(agy::KIND, &agy_rollup.sessions_week, agy_root, own, meta, proj_full);
            by_harness.insert(
                agy::KIND.into(),
                json!({
                    "title": harness_title(agy::KIND),
                    "day_start": day,
                    "week_start": agy_week,
                    "has_weekly_quota": agy_has_wk,
                    "day": day_list,
                    "week": week_list,
                }),
            );
        }

        // 2. Built-in harness
        let builtin_week_map = cost.sessions(builtin_week, f64::INFINITY);
        if !builtin_day_map.is_empty() || !builtin_week_map.is_empty() || cost.first_ts().is_some() {
            let wk_usd: f64 = builtin_week_map.values().map(|s| s.usd).sum();
            let proj_full = projected_full_week(wk_usd, builtin_wk_util);
            let day_list = enrich_builtin_sessions(cost, &builtin_day_map, own, meta, proj_full);
            let week_list = enrich_builtin_sessions(cost, &builtin_week_map, own, meta, proj_full);
            by_harness.insert(
                harness::KIND.into(),
                json!({
                    "title": harness_title(harness::KIND),
                    "day_start": day,
                    "week_start": builtin_week,
                    "has_weekly_quota": builtin_has_wk,
                    "day": day_list,
                    "week": week_list,
                }),
            );
        }

        // 3. Codex
        if codex_rollup.has_data() {
            let wk_usd: f64 = codex_rollup.week_models.values().map(|s| s.usd).sum();
            let proj_full = projected_full_week(wk_usd, codex_wk_util);
            let day_list = enrich_codex_sessions(&codex_rollup.sessions_day, own, meta, proj_full);
            let week_list = enrich_codex_sessions(&codex_rollup.sessions_week, own, meta, proj_full);
            by_harness.insert(
                CODEX_KIND.into(),
                json!({
                    "title": harness_title(CODEX_KIND),
                    "day_start": day,
                    "week_start": codex_week,
                    "has_weekly_quota": codex_has_wk,
                    "day": day_list,
                    "week": week_list,
                }),
            );
        }

        let sessions: Vec<Value> = rows.iter().map(Row::json).collect();
        json!({
            "type": "usage_today",
            "day_start": day,
            "harnesses": harnesses,
            "sessions": sessions,
            "by_harness": by_harness,
        })
    }

    /// Multi-harness API-equivalent cost and cache telemetry payload for `/api/cost`.
    /// Preserves top-level built-in fields for older clients and adds `by_harness` for all harnesses.
    pub fn cost_all(&self, cost: &Cost, agy_root: &Path, codex_root: &Path, own: &Own) -> Value {
        let at = now();
        let day = crate::cost::day_start(at);
        cost.refresh();

        let mut doc = cost.summary(self.week_resets());
        let mut by_harness = Map::new();

        // 1. Built-in harness
        let (b_week, b_has_wk, b_wk_util) = self.harness_week_window(harness::KIND, at);
        if doc["all"]["messages"].as_u64().unwrap_or(0) > 0 {
            let b_day_sess = cost.sessions(day, f64::INFINITY);
            let b_wk_sess = cost.sessions(b_week, f64::INFINITY);
            let flagged_day = flagged_builtin(cost, &b_day_sess, own);
            let flagged_week = flagged_builtin(cost, &b_wk_sess, own);
            let cache_day = cost.cache_summary(day).to_json(true, flagged_day);
            let cache_week = cost.cache_summary(b_week).to_json(true, flagged_week);
            let wk_usd = doc["week"]["usd"].as_f64().unwrap_or(0.0);
            by_harness.insert(
                harness::KIND.into(),
                json!({
                    "title": harness_title(harness::KIND),
                    "day_start": day,
                    "week_start": b_week,
                    "has_weekly_quota": b_has_wk,
                    "first_ts": cost.first_ts(),
                    "prices_checked": crate::cost::PRICES_CHECKED,
                    "estimated": false,
                    "weekly_utilization": b_wk_util,
                    "yield": yield_json(wk_usd, b_wk_util),
                    "day": doc["day"],
                    "week": doc["week"],
                    "all": doc["all"],
                    "cache": {
                        "ttl_kind": "explicit",
                        "day": cache_day,
                        "week": cache_week,
                    },
                }),
            );
        }

        // 2. Antigravity
        let (a_week, a_has_wk, a_wk_util) = self.harness_week_window(agy::KIND, at);
        let agy_rollup = self.agy.rollup(agy_root, day, a_week);
        if agy_rollup.has_data() {
            let day_j = HarnessRollup::period_json(&agy_rollup.day_models);
            let week_j = HarnessRollup::period_json(&agy_rollup.week_models);
            let all_j = HarnessRollup::period_json(&agy_rollup.all_models);
            let wk_usd = week_j["usd"].as_f64().unwrap_or(0.0);
            let flagged_day = flagged_agy(&agy_rollup.sessions_day, agy_root, own);
            let flagged_week = flagged_agy(&agy_rollup.sessions_week, agy_root, own);
            by_harness.insert(
                agy::KIND.into(),
                json!({
                    "title": harness_title(agy::KIND),
                    "day_start": day,
                    "week_start": a_week,
                    "has_weekly_quota": a_has_wk,
                    "first_ts": agy_rollup.first_ts,
                    "prices_checked": HarnessRollup::prices_checked(),
                    "estimated": true,
                    "weekly_utilization": a_wk_util,
                    "yield": yield_json(wk_usd, a_wk_util),
                    "day": day_j,
                    "week": week_j,
                    "all": all_j,
                    "cache": {
                        "ttl_kind": "lru",
                        "day": agy_rollup.cache_day.to_json(false, flagged_day),
                        "week": agy_rollup.cache_week.to_json(false, flagged_week),
                    },
                }),
            );
        }

        // 3. Codex
        if !codex_root.as_os_str().is_empty() {
            let (c_week, c_has_wk, c_wk_util) = self.harness_week_window(CODEX_KIND, at);
            let codex_rollup = self.codex.lock().unwrap().rollup(codex_root, day, c_week);
            if codex_rollup.has_data() {
                let day_j = HarnessRollup::period_json(&codex_rollup.day_models);
                let week_j = HarnessRollup::period_json(&codex_rollup.week_models);
                let all_j = HarnessRollup::period_json(&codex_rollup.all_models);
                let wk_usd = week_j["usd"].as_f64().unwrap_or(0.0);
                let flagged_day = flagged_codex(&codex_rollup.sessions_day, own);
                let flagged_week = flagged_codex(&codex_rollup.sessions_week, own);
                by_harness.insert(
                    CODEX_KIND.into(),
                    json!({
                        "title": harness_title(CODEX_KIND),
                        "day_start": day,
                        "week_start": c_week,
                        "has_weekly_quota": c_has_wk,
                        "first_ts": codex_rollup.first_ts,
                        "prices_checked": HarnessRollup::prices_checked(),
                        "estimated": true,
                        "weekly_utilization": c_wk_util,
                        "yield": yield_json(wk_usd, c_wk_util),
                        "day": day_j,
                        "week": week_j,
                        "all": all_j,
                        "cache": {
                            "ttl_kind": "lru",
                            "day": codex_rollup.cache_day.to_json(false, flagged_day),
                            "week": codex_rollup.cache_week.to_json(false, flagged_week),
                        },
                    }),
                );
            }
        }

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
            let title = harness_title(key);
            if several {
                lines.push(format!("{title} quota:"));
            }
            for (wkey, w) in h["windows"].as_object().into_iter().flatten() {
                let label = window_label(wkey, w);
                let stale = if w["stale"] == true { " (reset since the last reading)" } else { "" };
                let used = pct(w["utilization"].as_f64().unwrap_or(0.0));
                let reset_part = match w["resets_at"].as_f64().filter(|&r| r > 0.0) {
                    Some(r) => format!(", resets {}", local_time(r, "%a %H:%M")),
                    None => String::new(),
                };
                lines.push(format!("{label} window: {used}% used{reset_part}{stale}"));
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

fn session_name(c: &Cost, sid: &str, names: &HashMap<String, String>) -> String {
    if let Some(n) = names.get(sid) {
        return n.clone();
    }
    let short: String = sid.chars().take(8).collect();
    if let Some(t) = c.title(sid) {
        return format!("{t} ({short})");
    }
    let folder = c.folder(sid).and_then(|f| Path::new(&f).file_name().map(|n| n.to_string_lossy().into_owned()));
    format!("{} ({short})", folder.filter(|f| !f.is_empty()).unwrap_or_else(|| "?".into()))
}

fn agy_session_owner(agy_root: &Path, sid: &str, own: &Own) -> (String, &'static str) {
    own.get(sid).map_or_else(
        || {
            let short: String = sid.chars().take(8).collect();
            (
                agy::annotation_title(agy_root, sid).map_or_else(|| short.clone(), |t| format!("{t} ({short})")),
                "yours",
            )
        },
        |l| owner(l),
    )
}

fn codex_session_owner(s: &SessionSummary, own: &Own) -> (String, &'static str) {
    own.get(&s.sid).map_or_else(
        || {
            let short: String = s.sid.chars().take(8).collect();
            let folder = Path::new(&s.cwd).file_name().map(|n| n.to_string_lossy().into_owned());
            let name = match folder.filter(|f| !f.is_empty()) {
                Some(f) => format!("{f} ({short})"),
                None => short,
            };
            (name, "yours")
        },
        |l| owner(l),
    )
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

#[allow(clippy::too_many_arguments)]
fn enrich_session_json(
    harness: &str,
    sid: &str,
    name: String,
    who: &'static str,
    spend: &Spend,
    model_fallback: String,
    effort_fallback: String,
    cwd_fallback: String,
    wall_fallback: f64,
    meta: Option<&SessionMeta>,
    proj_full: Option<f64>,
) -> Value {
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let r1 = |x: f64| (x * 10.0).round() / 10.0;
    let state = meta
        .map(|m| match m.state.as_str() {
            "starting" | "running" => "working".to_string(),
            "" => "idle".to_string(),
            other => other.to_string(),
        })
        .unwrap_or_else(|| "idle".to_string());
    let model = meta.filter(|m| !m.model.is_empty()).map_or(model_fallback, |m| m.model.clone());
    let effort = meta.filter(|m| !m.effort.is_empty()).map_or(effort_fallback, |m| m.effort.clone());
    let context = meta.map_or_else(String::new, |m| m.context.clone());
    let cwd = meta.filter(|m| !m.cwd.is_empty()).map_or(cwd_fallback, |m| m.cwd.clone());
    let wall_sec = meta.filter(|m| m.wall_sec > 0.0).map_or(wall_fallback, |m| m.wall_sec);
    let busy_sec = meta.map_or(0.0, |m| m.busy_sec);
    let weekly_share = proj_full.filter(|&p| p > 0.0 && spend.usd > 0.0).map(|p| r1((spend.usd / p) * 100.0));
    json!({
        "harness": harness,
        "id": sid,
        "name": name,
        "who": who,
        "worker_id": meta.and_then(|m| m.worker_id.clone()),
        "thread_id": meta.and_then(|m| m.thread_id.clone()),
        "state": state,
        "model": model,
        "effort": effort,
        "context": context,
        "cwd": cwd,
        "source": (who == "yours").then_some("Terminal session"),
        "wall_sec": wall_sec.round(),
        "busy_sec": busy_sec.round(),
        "reopened": meta.is_some_and(|m| m.reopened),
        "followups": meta.map_or(0, |m| m.followups),
        "followups_by": {
            "seimei": meta.map_or(0, |m| m.followups_seimei),
            "user": meta.map_or(0, |m| m.followups_user),
        },
        "asks": meta.map_or(0, |m| m.asks),
        "calls": spend.calls,
        "input": spend.input,
        "cache_read": spend.cache_read,
        "cache_write": spend.cache_write,
        "output": spend.output,
        "tokens": {
            "input": spend.input,
            "cache_read": spend.cache_read,
            "cache_write": spend.cache_write,
            "output": spend.output,
        },
        "usd": r2(spend.usd),
        "cache_hit_pct": cache_hit_pct(spend),
        "weekly_quota_share_pct": weekly_share,
    })
}

fn sort_session_values(list: &mut [Value]) {
    list.sort_by(|a, b| {
        let au = a["usd"].as_f64().unwrap_or(0.0);
        let bu = b["usd"].as_f64().unwrap_or(0.0);
        bu.total_cmp(&au).then_with(|| {
            let at = a["output"].as_u64().unwrap_or(0)
                + a["input"].as_u64().unwrap_or(0)
                + a["cache_read"].as_u64().unwrap_or(0)
                + a["cache_write"].as_u64().unwrap_or(0);
            let bt = b["output"].as_u64().unwrap_or(0)
                + b["input"].as_u64().unwrap_or(0)
                + b["cache_read"].as_u64().unwrap_or(0)
                + b["cache_write"].as_u64().unwrap_or(0);
            bt.cmp(&at)
        })
    });
}

fn enrich_builtin_sessions(
    cost: &Cost,
    sessions: &HashMap<String, Spend>,
    own: &Own,
    meta: &HashMap<String, SessionMeta>,
    proj_full: Option<f64>,
) -> Vec<Value> {
    let mut out: Vec<Value> = sessions
        .iter()
        .map(|(sid, spend)| {
            let (name, who) = own.get(sid).map_or_else(|| (session_name(cost, sid, own), "yours"), |l| owner(l));
            let model = cost.model(sid).unwrap_or_default();
            let cwd = cost.folder(sid).unwrap_or_default();
            let wall = cost.span(sid).map_or(0.0, |(a, b)| (b - a).max(0.0));
            enrich_session_json(
                harness::KIND,
                sid,
                name,
                who,
                spend,
                model,
                String::new(),
                cwd,
                wall,
                meta.get(sid),
                proj_full,
            )
        })
        .collect();
    sort_session_values(&mut out);
    out
}

fn enrich_transcript_sessions(
    harness_key: &str,
    sessions: &[SessionSummary],
    agy_root: &Path,
    own: &Own,
    meta: &HashMap<String, SessionMeta>,
    proj_full: Option<f64>,
) -> Vec<Value> {
    let mut out: Vec<Value> = sessions
        .iter()
        .map(|s| {
            let (name, who) = agy_session_owner(agy_root, &s.sid, own);
            let wall = (s.last_ts - s.first_ts).max(0.0);
            enrich_session_json(
                harness_key,
                &s.sid,
                name,
                who,
                &s.spend,
                s.model.clone(),
                s.effort.clone(),
                s.cwd.clone(),
                wall,
                meta.get(&s.sid),
                proj_full,
            )
        })
        .collect();
    sort_session_values(&mut out);
    out
}

fn enrich_codex_sessions(
    sessions: &[SessionSummary],
    own: &Own,
    meta: &HashMap<String, SessionMeta>,
    proj_full: Option<f64>,
) -> Vec<Value> {
    let mut out: Vec<Value> = sessions
        .iter()
        .map(|s| {
            let (name, who) = codex_session_owner(s, own);
            let wall = (s.last_ts - s.first_ts).max(0.0);
            enrich_session_json(
                CODEX_KIND,
                &s.sid,
                name,
                who,
                &s.spend,
                s.model.clone(),
                s.effort.clone(),
                s.cwd.clone(),
                wall,
                meta.get(&s.sid),
                proj_full,
            )
        })
        .collect();
    sort_session_values(&mut out);
    out
}

fn build_flagged(mut items: Vec<(String, String, String, f64, u64)>) -> Vec<Value> {
    items.sort_by(|a, b| a.3.total_cmp(&b.3));
    items
        .into_iter()
        .map(|(id, name, model, hit_rate, total_in)| {
            json!({
                "id": id,
                "name": name,
                "model": model,
                "hit_rate": (hit_rate * 10000.0).round() / 10000.0,
                "total_in": total_in,
            })
        })
        .collect()
}

fn flagged_builtin(cost: &Cost, sessions: &HashMap<String, Spend>, own: &Own) -> Vec<Value> {
    let mut items = vec![];
    for (sid, s) in sessions {
        let total_in = s.input + s.cache_read + s.cache_write;
        if total_in < FLAGGED_MIN_TOKENS {
            continue;
        }
        let hit = s.cache_read as f64 / total_in as f64;
        if hit < FLAGGED_HIT_THRESHOLD {
            let (name, _) = own.get(sid).map_or_else(|| (session_name(cost, sid, own), "yours"), |l| owner(l));
            items.push((sid.clone(), name, cost.model(sid).unwrap_or_default(), hit, total_in));
        }
    }
    build_flagged(items)
}

fn flagged_agy(sessions: &[SessionSummary], agy_root: &Path, own: &Own) -> Vec<Value> {
    let mut items = vec![];
    for s in sessions {
        let total_in = s.spend.input + s.spend.cache_read + s.spend.cache_write;
        if total_in < FLAGGED_MIN_TOKENS {
            continue;
        }
        let hit = s.spend.cache_read as f64 / total_in as f64;
        if hit < FLAGGED_HIT_THRESHOLD {
            let (name, _) = agy_session_owner(agy_root, &s.sid, own);
            items.push((s.sid.clone(), name, s.model.clone(), hit, total_in));
        }
    }
    build_flagged(items)
}

fn flagged_codex(sessions: &[SessionSummary], own: &Own) -> Vec<Value> {
    let mut items = vec![];
    for s in sessions {
        let total_in = s.spend.input + s.spend.cache_read + s.spend.cache_write;
        if total_in < FLAGGED_MIN_TOKENS {
            continue;
        }
        let hit = s.spend.cache_read as f64 / total_in as f64;
        if hit < FLAGGED_HIT_THRESHOLD {
            let (name, _) = codex_session_owner(s, own);
            items.push((s.sid.clone(), name, s.model.clone(), hit, total_in));
        }
    }
    build_flagged(items)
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
        assert_eq!(notices, vec!["cache invalidated: 84k -> 0 cached (85k uncached, 7 min gap, idle expiry)"]);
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
                "cache invalidated: 85k -> 0 cached (86k uncached, 50 s gap, model gemini-4-neon-high -> \
                 gemini-4-hydrogen-medium)"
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
            vec![
                "cache invalidated: 88k -> 0 cached (90k uncached, 10 s gap) (1-step upstream miss, rebuilt)"
            ]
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
        let tok = |inp: i64, out: i64| {
            json!({"m": {"inputTokens": inp, "outputTokens": out, "cacheReadInputTokens": 0, "cacheCreationInputTokens": 0}})
        };
        // Dispatcher runs on built-in harness, then switches to codex, then has another turn on each.
        u.turn("seimei", harness::KIND, "s-builtin", Some(&tok(100, 500)), true);
        u.turn("seimei", "codex", "s-codex", Some(&tok(20, 80)), true);
        u.turn("seimei", "codex", "s-codex", Some(&tok(40, 140)), true);
        u.turn("seimei", harness::KIND, "s-builtin", Some(&tok(150, 700)), true);

        let snap = u.snapshot();
        let sessions = snap["today"]["sessions"].as_object().unwrap();
        assert_eq!(sessions.len(), 2);
        assert_eq!((sessions["seimei"]["harness"].as_str(), sessions["seimei"]["output"].as_i64()), (Some(harness::KIND), Some(700)));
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
            [
                agy_step(1, &ts_wk, 100_000, 900_000, 50_000),
                agy_step(2, &ts_day, 10_000, 190_000, 20_000),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();
        std::fs::write(
            &bad,
            [
                agy_step(1, &ts_day, 100_000, 0, 10_000),
                agy_step(2, &ts_day2, 100_000, 100_000, 10_000),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();

        let u = Usage::new(&state, None);
        let mut wins = Map::new();
        wins.insert("five_hour".into(), json!({"label": "Gemini 5-hour", "utilization": 0.2, "resets_at": at + 3600.0}));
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
        assert!(agy_c["week"]["usd"].as_f64().unwrap() > agy_c["day"]["usd"].as_f64().unwrap());
        let wk_usd = agy_c["week"]["usd"].as_f64().unwrap();
        // Weekly util is 0.25 -> at_100_pct ~= 4 * wk_usd.
        let at100 = agy_c["yield"]["at_100_pct"].as_f64().unwrap();
        assert!((at100 - wk_usd * 4.0).abs() < 0.05, "at100={at100} wk={wk_usd}");
        let flagged_day = agy_c["cache"]["day"]["flagged_sessions"].as_array().unwrap();
        assert_eq!(flagged_day.len(), 1);
        assert_eq!(flagged_day[0]["id"], "s-bad");
        assert_eq!(flagged_day[0]["name"], "bad-worker");

        let t = u.today_enriched(&cost, &agy_root, &codex_root, &own, &meta);
        let day_rows = t["by_harness"]["agy"]["day"].as_array().unwrap();
        assert_eq!(day_rows.len(), 2);
        let wrow = day_rows.iter().find(|r| r["id"] == "s-bad").unwrap();
        assert_eq!(wrow["worker_id"], "w-1");
        assert_eq!(wrow["state"], "working");
        assert!(wrow["cache_hit_pct"].as_f64().unwrap() < 40.0);
        assert!(wrow["weekly_quota_share_pct"].as_f64().unwrap() > 0.0);

        let _ = std::fs::remove_dir_all(&base);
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
}

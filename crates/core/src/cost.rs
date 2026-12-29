use crate::usage::jsonl::scan_jsonl;
use crate::usage_cache::{HarnessRollup, ParsedFile, SessionInfo, TranscriptCache, collect_jsonl};
use crate::util::{now, parse_rfc3339};
use crate::workers::harness::{FAST, LONG};
pub use crate::workers::harness::{PRICES, PRICES_CHECKED};
use chrono::{Datelike, Local, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
pub const EXTRA_PRICES_CHECKED: &str = "2026-12-23";
const EXTRA: &[(&[&str], [f64; 5])] = &[
    (&["gemini-4-neon"], [3.0, 3.0, 3.0, 0.15, 15.0]),
    (&["gemini-4-helium", "gemini-helium"], [1.5, 1.5, 1.5, 0.075, 7.5]),
    (&["gemini-4-hydrogen"], [0.5, 0.5, 0.5, 0.05, 3.0]),
    (&["gemini-4-pro", "gemini-3.5-pro", "gemini-3.1-pro", "gemini-3-pro"], [2.0, 2.0, 2.0, 0.2, 12.0]),
    (
        &["gemini-4-flash", "gemini-3.8-flash", "gemini-3.5-flash", "gemini-3-flash", "gemini-2.5-flash"],
        [0.3, 0.3, 0.3, 0.03, 2.5],
    ),
    (&["gemini-2.5-pro"], [1.25, 1.25, 1.25, 0.125, 10.0]),
    (&["gemini-2.5-flash-lite"], [0.1, 0.1, 0.1, 0.01, 0.4]),
    (&["gpt-5.6-luna", "gpt-5.3-codex", "gpt-5.2-codex", "gpt-5.2"], [1.75, 1.75, 1.75, 0.175, 14.0]),
    (&["gpt-5.4"], [2.5, 2.5, 2.5, 0.25, 15.0]),
    (&["gpt-5.3-codex-mini", "gpt-5.1-codex-mini", "gpt-5-mini"], [0.25, 0.25, 0.25, 0.025, 2.0]),
    (&["gpt-5.1-codex", "gpt-5-codex", "gpt-5"], [1.25, 1.25, 1.25, 0.125, 10.0]),
    (&["gpt-5-nano"], [0.05, 0.05, 0.05, 0.005, 0.4]),
    (&["o4-mini", "o3-mini"], [1.1, 1.1, 1.1, 0.275, 4.4]),
    (&["o3", "gpt-4.1"], [2.0, 2.0, 2.0, 0.5, 8.0]),
    (&["gpt-4.1-mini"], [0.4, 0.4, 0.4, 0.1, 1.6]),
    (&["gpt-oss-120b"], [0.15, 0.15, 0.15, 0.015, 0.6]),
    (&["mistral-5-0-flash", "mistral-5-flash", "mistral-flash-5-0"], [0.21, 0.21, 0.21, 0.025, 0.6]),
    (&["mistral-5-0-nano", "mistral-5-nano", "mistral-nano-5-0"], [0.105, 0.105, 0.105, 0.0125, 0.3]),
    (&["mistral-large-4"], [2.0, 2.0, 2.0, 0.2, 6.0]),
    (&["mistral-medium", "mistral-vibe-cli", "devstral-medium", "devstral"], [0.4, 0.4, 0.4, 0.04, 2.0]),
    (&["devstral-small"], [0.1, 0.1, 0.1, 0.01, 0.3]),
];
const US_ONLY: f64 = 1.1;
const WEB_SEARCH: f64 = 10.0 / 1000.0;
const RESCAN: f64 = 10.0;
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    write_5m: Option<u64>,
    write_1h: u64,
    fast: bool,
    us: bool,
    web: u64,
}
impl Tokens {
    pub fn from_json(u: &Value) -> Tokens {
        let n = |v: &Value| v.as_u64().unwrap_or(0);
        let s = &u["cache_creation"];
        Tokens {
            input: n(&u["input_tokens"]),
            output: n(&u["output_tokens"]),
            cache_read: n(&u["cache_read_input_tokens"]),
            cache_write: n(&u["cache_creation_input_tokens"]),
            write_5m: s["ephemeral_5m_input_tokens"].as_u64(),
            write_1h: n(&s["ephemeral_1h_input_tokens"]),
            fast: u["speed"] == "fast",
            us: u["inference_geo"] == "us",
            web: n(&u["server_tool_use"]["web_search_requests"]),
        }
    }
    pub fn context(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }
    pub fn basic(input: u64, output: u64, cache_read: u64, cache_write: u64) -> Tokens {
        Tokens { input, output, cache_read, cache_write, ..Tokens::default() }
    }
}
fn model_match(model: &str, key: &str) -> bool {
    let (mb, kb) = (model.as_bytes(), key.as_bytes());
    mb.len() >= kb.len()
        && mb[..kb.len()].eq_ignore_ascii_case(kb)
        && mb.get(kb.len()).is_none_or(|&b| !b.is_ascii_digit() && b != b'.')
}
pub fn price_for(model: &str) -> Option<(&'static str, [f64; 5])> {
    let direct = PRICES.iter().filter(|(k, _)| model_match(model, k)).map(|(k, p)| (*k, *p));
    let extra =
        EXTRA.iter().flat_map(|(names, p)| names.iter().map(move |n| (*n, *p))).filter(|(k, _)| model_match(model, k));
    direct.chain(extra).max_by_key(|(k, _)| k.len())
}
pub fn is_priced(key: &str) -> bool {
    PRICES.iter().any(|(k, _)| *k == key) || EXTRA.iter().any(|(names, _)| names.contains(&key))
}
fn effective_prices(model: &str, u: &Tokens) -> Option<(&'static str, [f64; 5])> {
    let (key, mut p) = price_for(model)?;
    let w5 = u.write_5m.unwrap_or(u.cache_write);
    if key == LONG.0 && u.input + u.cache_read + w5 + u.write_1h > LONG.1 {
        p = LONG.2;
    }
    if u.fast
        && let Some(&(_, fin, fout)) = FAST.iter().find(|f| f.0 == key)
    {
        p = [fin, fin * p[1] / p[0], fin * p[2] / p[0], fin * p[3] / p[0], fout];
    }
    Some((key, p))
}
pub fn cost(model: &str, u: &Tokens) -> (f64, Option<&'static str>) {
    let Some((key, p)) = effective_prices(model, u) else { return (0.0, None) };
    let w5 = u.write_5m.unwrap_or(u.cache_write);
    let mut usd = [u.input, w5, u.write_1h, u.cache_read, u.output]
        .iter()
        .zip(p)
        .map(|(&n, price)| n as f64 * price)
        .sum::<f64>()
        / 1e6;
    if u.us {
        usd *= US_ONLY;
    }
    (usd + u.web as f64 * WEB_SEARCH, Some(key))
}
pub fn cache_saved_usd(model: &str, u: &Tokens) -> f64 {
    if u.cache_read == 0 {
        return 0.0;
    }
    let Some((_, p)) = effective_prices(model, u) else { return 0.0 };
    let saved = (p[0] - p[3]).max(0.0) * u.cache_read as f64 / 1e6;
    if u.us { saved * US_ONLY } else { saved }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheTurn {
    pub t: f64,
    pub model: String,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub write_1h: u64,
    pub write_5m: u64,
    pub output: u64,
    pub compacted: bool,
    pub usd: f64,
    pub sid: String,
    pub msg_id: String,
}
impl CacheTurn {
    pub(crate) fn tokens(&self) -> Tokens {
        Tokens {
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            write_5m: (self.write_5m > 0 || self.write_1h > 0).then_some(self.write_5m),
            write_1h: self.write_1h,
            ..Tokens::default()
        }
    }
    pub(crate) fn spend_cost(&self) -> (f64, String, Tokens) {
        let tok = self.tokens();
        let (computed, key) = cost(&self.model, &tok);
        (if self.usd > 0.0 { self.usd } else { computed }, key.unwrap_or(&self.model).to_string(), tok)
    }
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheAgg {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub write_1h: u64,
    pub write_5m: u64,
    pub saved_usd: f64,
    pub continuing_turns: u64,
    pub rebuilds: u64,
    pub ttl: u64,
    pub idle: u64,
    pub mid_context: u64,
    pub compact: u64,
    pub eviction: u64,
    pub survival: Vec<(u32, bool)>,
}
impl CacheAgg {
    pub fn merge(&mut self, o: &CacheAgg) {
        for (a, b) in [
            (&mut self.input, o.input),
            (&mut self.cache_read, o.cache_read),
            (&mut self.cache_write, o.cache_write),
            (&mut self.write_1h, o.write_1h),
            (&mut self.write_5m, o.write_5m),
            (&mut self.continuing_turns, o.continuing_turns),
            (&mut self.rebuilds, o.rebuilds),
            (&mut self.ttl, o.ttl),
            (&mut self.idle, o.idle),
            (&mut self.mid_context, o.mid_context),
            (&mut self.compact, o.compact),
            (&mut self.eviction, o.eviction),
        ] {
            *a += b;
        }
        self.saved_usd += o.saved_usd;
        self.survival.extend_from_slice(&o.survival);
        if self.survival.len() > 2000 {
            let drop = self.survival.len() - 2000;
            self.survival.drain(..drop);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.input == 0 && self.cache_read == 0 && self.cache_write == 0 && self.continuing_turns == 0
    }
    pub fn to_json(&self, explicit_ttl: bool, flagged: Vec<Value>) -> Value {
        let total_in = self.input + self.cache_read + self.cache_write;
        let hit_rate = if total_in > 0 { self.cache_read as f64 / total_in as f64 } else { 0.0 };
        let inv_rate =
            if self.continuing_turns > 0 { self.rebuilds as f64 / self.continuing_turns as f64 } else { 0.0 };
        let (ttl_kind, explicit_ttl_sec, observed_median_sec, min_miss_sec, max_hit_sec) = if explicit_ttl {
            let sec = if self.write_1h > 0 && self.write_1h >= self.write_5m {
                Some(3600u64)
            } else if self.write_5m > 0 || self.cache_write > 0 {
                Some(300u64)
            } else {
                None
            };
            ("explicit", sec, None, None, None)
        } else {
            let (med, min_m, max_h) = pava_survival(&self.survival);
            ("lru", None, med, min_m, max_h)
        };
        let r2 = |x: f64| (x * 100.0).round() / 100.0;
        let r4 = |x: f64| (x * 10000.0).round() / 10000.0;
        json!({
            "ttl_kind": ttl_kind, "hit_rate": r4(hit_rate), "saved_usd": r2(self.saved_usd),
            "continuing_turns": self.continuing_turns, "rebuilds": self.rebuilds, "invalidation_rate": r4(inv_rate),
            "explicit_ttl_sec": explicit_ttl_sec, "observed_median_sec": observed_median_sec.map(f64::round),
            "min_miss_sec": min_miss_sec.map(f64::round), "max_hit_sec": max_hit_sec.map(f64::round),
            "causes": {"ttl": self.ttl, "idle": self.idle, "mid_context": self.mid_context, "compact": self.compact, "eviction": self.eviction},
            "flagged_sessions": flagged,
        })
    }
}
pub fn pava_survival(obs: &[(u32, bool)]) -> (Option<f64>, Option<f64>, Option<f64>) {
    if obs.is_empty() {
        return (None, None, None);
    }
    let mut s = obs.to_vec();
    s.sort_unstable_by_key(|&(g, _)| g);
    let max_hit = s.iter().rev().find(|&&(_, h)| h).map(|&(g, _)| g as f64);
    let min_miss =
        s.iter().find(|&&(g, h)| !h && g >= 60).or_else(|| s.iter().find(|&&(_, h)| !h)).map(|&(g, _)| g as f64);
    let median = match (max_hit, min_miss) {
        (Some(h), Some(m)) if m - h <= h.max(600.0) => Some((h + m) / 2.0),
        (Some(_), None) => max_hit,
        _ => None,
    };
    (median, min_miss, max_hit)
}
fn record_turn(prev: Option<&CacheTurn>, cur: &CacheTurn, explicit_ttl: bool, out: &mut CacheAgg) {
    let total_in = cur.input + cur.cache_read + cur.cache_write;
    let tok = cur.tokens();
    out.input += cur.input;
    out.cache_read += cur.cache_read;
    out.cache_write += cur.cache_write;
    out.write_1h += cur.write_1h;
    out.write_5m += cur.write_5m;
    out.saved_usd += cache_saved_usd(&cur.model, &tok);
    let Some(p) = prev else { return };
    let prev_total = p.input + p.cache_read + p.cache_write;
    if prev_total < 4_000 || total_in == 0 {
        return;
    }
    out.continuing_turns += 1;
    let gap = (cur.t - p.t).max(0.0);
    let same_model = p.model.is_empty() || cur.model.is_empty() || p.model == cur.model;
    if cur.compacted || total_in * 2 < prev_total {
        if cur.cache_read < (prev_total as f64 * 0.75) as u64 && cur.input + cur.cache_write > 2_000 {
            out.rebuilds += 1;
            out.compact += 1;
        }
        return;
    }
    if !same_model {
        if cur.cache_read < (prev_total as f64 * 0.9) as u64 && cur.input + cur.cache_write > 2_000 {
            out.rebuilds += 1;
            out.eviction += 1;
        }
        return;
    }
    if cur.cache_read >= (prev_total as f64 * 0.9) as u64 || prev_total.saturating_sub(cur.cache_read) <= 4_096 {
        if !explicit_ttl && (1.0..=86_400.0).contains(&gap) {
            out.survival.push((gap.round() as u32, true));
        }
        return;
    }
    out.rebuilds += 1;
    if total_in.saturating_add(2049) < prev_total {
        out.mid_context += 1;
    } else if explicit_ttl && gap >= if p.write_1h > 0 || cur.write_1h > 0 { 3420.0 } else { 285.0 } {
        out.ttl += 1;
    } else if !explicit_ttl && gap >= 300.0 {
        out.survival.push((gap.round() as u32, false));
        out.idle += 1;
    } else {
        if !explicit_ttl && (1.0..=86_400.0).contains(&gap) {
            out.survival.push((gap.round() as u32, false));
        }
        out.eviction += 1;
    }
}
pub fn fold_turns_since(turns: &[CacheTurn], start: f64, explicit_ttl: bool, out: &mut CacheAgg) {
    let mut prev: Option<&CacheTurn> = None;
    for cur in turns.iter().filter(|c| !(c.input == 0 && c.cache_read == 0 && c.cache_write == 0 && c.output == 0)) {
        if cur.t >= start {
            record_turn(prev, cur, explicit_ttl, out);
        }
        prev = Some(cur);
    }
}
pub fn day_start(at: f64) -> f64 {
    local(Local.timestamp_opt(at as i64, 0).single().map_or_else(|| Local::now().date_naive(), |t| t.date_naive()), 0)
}
fn local(day: chrono::NaiveDate, hour: u32) -> f64 {
    let t = day.and_hms_opt(hour, 0, 0).expect("a valid hour");
    Local.from_local_datetime(&t).earliest().map_or(0.0, |t| t.timestamp() as f64)
}
pub fn week_start(at: f64, resets_at: Option<f64>) -> f64 {
    if let Some(r) = resets_at.filter(|&r| r > at) {
        return r - 7.0 * 86400.0;
    }
    let today =
        Local.timestamp_opt(at as i64, 0).single().map_or_else(|| Local::now().date_naive(), |t| t.date_naive());
    let back = (today.weekday().num_days_from_monday() + 7 - 3) % 7;
    let thursday = today - chrono::Days::new(back as u64);
    let t = local(thursday, 17);
    if t <= at { t } else { local(thursday - chrono::Days::new(7), 17) }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Spend {
    pub usd: f64,
    pub calls: u64,
    pub context: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}
impl Spend {
    pub(crate) fn add(&mut self, usd: f64, u: &Tokens) {
        self.usd += usd;
        self.calls += 1;
        self.context += u.context();
        self.input += u.input;
        self.output += u.output;
        self.cache_read += u.cache_read;
        self.cache_write += u.cache_write;
    }
    pub(crate) fn merge(&mut self, o: &Spend) {
        self.usd += o.usd;
        self.calls += o.calls;
        self.context += o.context;
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
    }
}
struct CostInner {
    cache: TranscriptCache,
    scanned: f64,
}
pub struct Cost {
    root: PathBuf,
    state: Mutex<CostInner>,
}
impl Cost {
    fn open(projects: &Path, cache_path: Option<PathBuf>) -> Cost {
        Cost {
            root: projects.to_path_buf(),
            state: Mutex::new(CostInner { cache: TranscriptCache::open(cache_path, true, true), scanned: 0.0 }),
        }
    }
    pub fn new(projects: &Path) -> Cost {
        Cost::open(projects, None)
    }
    pub fn with_cache(projects: &Path, cache_path: PathBuf) -> Cost {
        Cost::open(projects, Some(cache_path))
    }
    pub fn evict_idle(&self) {
        self.state.lock().unwrap().cache.evict_idle();
    }
    pub fn refresh(&self) {
        let mut st = self.state.lock().unwrap();
        if now() - st.scanned < RESCAN {
            return;
        }
        let mut paths = vec![];
        collect_jsonl(&self.root, &mut paths);
        st.cache.sync(paths, parse_builtin_transcript);
        st.scanned = now();
    }
    pub fn sessions(&self, start: f64, end: f64) -> HashMap<String, Spend> {
        self.state.lock().unwrap().cache.sessions_in(start, end)
    }
    pub fn title(&self, session: &str) -> Option<String> {
        self.state.lock().unwrap().cache.session_info(session).map(|i| i.title).filter(|s| !s.is_empty())
    }
    pub fn folder(&self, session: &str) -> Option<String> {
        self.state.lock().unwrap().cache.session_info(session).map(|i| i.cwd).filter(|s| !s.is_empty())
    }
    pub fn rollup(&self, day: f64, week: f64) -> HarnessRollup {
        self.state.lock().unwrap().cache.rollup(day, week)
    }
    pub fn summary_from(&self, rollup: &HarnessRollup, day: f64, week: f64, has_weekly_quota: bool) -> Value {
        let scanned = self.state.lock().unwrap().scanned;
        json!({
            "type": "cost", "harness": crate::workers::harness::KIND, "day_start": day, "week_start": week,
            "has_weekly_quota": has_weekly_quota, "first_ts": rollup.first_ts, "prices_checked": PRICES_CHECKED,
            "scanned": scanned,
            "note": format!("{} on this server only; other machines on the account are not included.", crate::workers::harness::TITLE),
            "day": HarnessRollup::period_json(&rollup.day_models),
            "week": HarnessRollup::period_json(&rollup.week_models),
            "all": HarnessRollup::period_json(&rollup.all_models),
        })
    }
    pub fn summary(&self, resets_at: Option<f64>) -> Value {
        let at = now();
        let (day, week) = (day_start(at), week_start(at, resets_at));
        let rollup = self.rollup(day, week);
        self.summary_from(&rollup, day, week, resets_at.is_some())
    }
}
fn parse_builtin_transcript(path: &Path, stem: &str) -> ParsedFile {
    let mut sessions: HashMap<String, SessionInfo> = HashMap::new();
    let mut compacts: HashMap<String, Vec<f64>> = HashMap::new();
    let mut turns: Vec<CacheTurn> = vec![];
    let mut index: HashMap<String, usize> = HashMap::new();
    let _ = scan_jsonl(
        path,
        0,
        &[b"\"usage\"", b"\"custom-title\"", b"\"agent-name\"", b"\"compact_boundary\""],
        |d, _| {
            let sid = d["sessionId"].as_str().unwrap_or(stem);
            let ty = d["type"].as_str().unwrap_or("");
            if ty == "system" && d["subtype"] == "compact_boundary" {
                let t = d["timestamp"].as_str().and_then(parse_rfc3339).unwrap_or(0.0);
                if t > 0.0 {
                    compacts.entry(sid.to_string()).or_default().push(t);
                }
                return;
            }
            if matches!(ty, "custom-title" | "agent-name") {
                if let Some(title) =
                    [&d["customTitle"], &d["agentName"]].iter().find_map(|v| v.as_str().filter(|t| !t.is_empty()))
                {
                    sessions.entry(sid.to_string()).or_default().title = title.to_string();
                }
                return;
            }
            let m = &d["message"];
            let Some(id) = m["id"].as_str().filter(|i| !i.is_empty()) else { return };
            let Some(u) = m.get("usage").filter(|u| u.is_object()) else { return };
            let model = m["model"].as_str().unwrap_or("");
            if model.starts_with('<') {
                return;
            }
            let tokens = Tokens::from_json(u);
            let t = d["timestamp"].as_str().and_then(parse_rfc3339).unwrap_or(0.0);
            if let Some(cwd) = d["cwd"].as_str().filter(|c| !c.is_empty()) {
                let info = sessions.entry(sid.to_string()).or_default();
                if info.cwd.is_empty() {
                    info.cwd = cwd.to_string();
                }
            }
            let turn = CacheTurn {
                t,
                model: model.to_string(),
                input: tokens.input,
                cache_read: tokens.cache_read,
                cache_write: tokens.cache_write,
                write_1h: tokens.write_1h,
                write_5m: tokens.write_5m.unwrap_or(if tokens.write_1h == 0 { tokens.cache_write } else { 0 }),
                output: tokens.output,
                usd: cost(model, &tokens).0,
                sid: sid.to_string(),
                msg_id: id.to_string(),
                ..CacheTurn::default()
            };
            if let Some(&i) = index.get(id) {
                if turns[i].output >= turn.output {
                    return;
                }
                turns[i] = turn;
            } else {
                index.insert(id.to_string(), turns.len());
                turns.push(turn);
            }
        },
    );
    turns.sort_by(|a, b| a.t.total_cmp(&b.t));
    let mut prev: HashMap<String, f64> = HashMap::new();
    for turn in &mut turns {
        if let Some(&pt) = prev.get(&turn.sid) {
            turn.compacted = compacts.get(&turn.sid).is_some_and(|cs| cs.iter().any(|&ct| ct >= pt && ct <= turn.t));
        }
        prev.insert(turn.sid.clone(), turn.t);
    }
    ParsedFile { sid: stem.to_string(), sessions, turns }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pricing_and_pava() {
        let tok = Tokens::basic(1_000_000, 500_000, 2_000_000, 0);
        for (model, key, usd, saved) in [
            ("gemini-4-neon-high", Some("gemini-4-neon"), 10.8, 5.7),
            ("gpt-5.3-codex", Some("gpt-5.3-codex"), 9.1, 3.15),
            ("gpt-5.9-unpriced", None, 0.0, 0.0),
        ] {
            let (u, k) = cost(model, &tok);
            assert_eq!(k, key, "{model}");
            assert!((u - usd).abs() < 1e-6 && (cache_saved_usd(model, &tok) - saved).abs() < 1e-6, "{model}");
        }
        assert_eq!(pava_survival(&[(60, true), (300, true), (420, false)]), (Some(360.0), Some(420.0), Some(300.0)));
        let mut agg = CacheAgg::default();
        fold_turns_since(
            &[
                CacheTurn {
                    t: 1.0,
                    model: "gemini-4-neon-high".into(),
                    input: 50_000,
                    output: 100,
                    ..CacheTurn::default()
                },
                CacheTurn {
                    t: 61.0,
                    model: "gemini-4-neon-high".into(),
                    input: 2_000,
                    cache_read: 50_000,
                    output: 100,
                    ..CacheTurn::default()
                },
            ],
            0.0,
            false,
            &mut agg,
        );
        assert_eq!(agg.continuing_turns, 1);
    }
}

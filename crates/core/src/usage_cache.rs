//! Persistent disk caches for Antigravity and Codex transcript token, cost and cache telemetry.
//! Keyed by (inode, length, mtime) so unchanged transcripts skip re-parsing across restarts and date boundaries.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::cost::{
    CacheAgg, CacheTurn, EXTRA_PRICES_CHECKED, Spend, Tokens, build_hourly_cache, cost, fold_turns_since, is_priced,
};
use crate::util::now;

const CACHE_VERSION: u32 = 2;
const RETAIN_RAW: f64 = 86400.0;
const RETAIN_BUCKETS: f64 = 14.0 * 86400.0;
const BUCKET_SECS: i64 = 3600;
const IDLE_EVICT: Duration = Duration::from_secs(120);

/// One session's aggregated spend and metadata over a queried period.
#[derive(Clone, Default)]
pub struct SessionSummary {
    pub sid: String,
    pub spend: Spend,
    pub model: String,
    pub effort: String,
    pub cwd: String,
    pub first_ts: f64,
    pub last_ts: f64,
}

/// Multi-period cost and cache aggregates computed from a transcript cache.
#[derive(Clone, Default)]
pub struct HarnessRollup {
    pub first_ts: Option<f64>,
    pub day_models: HashMap<String, Spend>,
    pub week_models: HashMap<String, Spend>,
    pub all_models: HashMap<String, Spend>,
    pub cache_day: CacheAgg,
    pub cache_week: CacheAgg,
    pub sessions_day: Vec<SessionSummary>,
    pub sessions_week: Vec<SessionSummary>,
}

impl HarnessRollup {
    pub fn has_data(&self) -> bool {
        !self.all_models.is_empty()
    }

    pub fn period_json(models: &HashMap<String, Spend>) -> Value {
        let round = |x: f64| (x * 100.0).round() / 100.0;
        let mut usd = 0.0;
        let mut messages = 0u64;
        let mut map = Map::new();
        let mut unpriced: Vec<String> = vec![];
        for (model, s) in models {
            usd += s.usd;
            messages += s.calls;
            if !is_priced(model) {
                unpriced.push(model.clone());
            }
            map.insert(
                model.clone(),
                json!({
                    "usd": round(s.usd),
                    "messages": s.calls,
                    "input": s.input,
                    "cache_write": s.cache_write,
                    "cache_read": s.cache_read,
                    "output": s.output,
                }),
            );
        }
        unpriced.sort();
        json!({"usd": round(usd), "messages": messages, "models": map, "unpriced": unpriced})
    }

    pub fn prices_checked() -> &'static str {
        EXTRA_PRICES_CHECKED
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Entry {
    sid: String,
    ino: u64,
    len: u64,
    mtime: i64,
    #[serde(default)]
    mtime_nsec: i64,
    #[serde(default)]
    first_ts: f64,
    #[serde(default)]
    last_ts: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    effort: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    cwd: String,
    all_spend: Spend,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    all_by_model: HashMap<String, Spend>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hourly_by_model: Vec<(i64, String, Spend)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hourly_cache: Vec<(i64, CacheAgg)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prev_before_recent: Option<CacheTurn>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent_turns: Vec<CacheTurn>,
}

impl Entry {
    fn from_turns(
        sid: String,
        meta: (u64, u64, i64, i64),
        effort: String,
        cwd: String,
        turns: Vec<CacheTurn>,
        at: f64,
    ) -> Entry {
        let cutoff_raw = at - RETAIN_RAW;
        let cutoff_buckets = at - RETAIN_BUCKETS;
        let mut first_ts = 0.0_f64;
        let mut last_ts = 0.0_f64;
        let mut last_model = String::new();
        let mut all_spend = Spend::default();
        let mut all_by_model: HashMap<String, Spend> = HashMap::new();
        let mut hourly_map: HashMap<(i64, String), Spend> = HashMap::new();
        let mut prev_before_recent: Option<CacheTurn> = None;
        let mut recent_turns = Vec::new();

        for turn in &turns {
            if turn.t > 0.0 {
                first_ts = if first_ts == 0.0 { turn.t } else { first_ts.min(turn.t) };
                last_ts = last_ts.max(turn.t);
            }
            if !turn.model.is_empty() {
                last_model = turn.model.clone();
            }
            let tok = Tokens::basic(turn.input, turn.output, turn.cache_read, turn.cache_write);
            let (usd, key) = cost(&turn.model, &tok);
            let mkey = key.unwrap_or(&turn.model).to_string();
            all_spend.add(usd, &tok);
            all_by_model.entry(mkey.clone()).or_default().add(usd, &tok);
            if turn.t >= cutoff_raw {
                recent_turns.push(turn.clone());
            } else {
                prev_before_recent = Some(turn.clone());
                if turn.t >= cutoff_buckets {
                    let hour = (turn.t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
                    hourly_map.entry((hour, mkey)).or_default().add(usd, &tok);
                }
            }
        }

        let hourly_cache = build_hourly_cache(&turns, cutoff_buckets, cutoff_raw, false);
        let mut hourly_by_model: Vec<(i64, String, Spend)> =
            hourly_map.into_iter().map(|((h, m), s)| (h, m, s)).collect();
        hourly_by_model.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));

        Entry {
            sid,
            ino: meta.0,
            len: meta.1,
            mtime: meta.2,
            mtime_nsec: meta.3,
            first_ts,
            last_ts,
            model: last_model,
            effort,
            cwd,
            all_spend,
            all_by_model,
            hourly_by_model,
            hourly_cache,
            prev_before_recent,
            recent_turns,
        }
    }

    fn spend_since(&self, start: f64) -> Spend {
        if start <= 0.0 {
            return self.all_spend.clone();
        }
        let mut out = Spend::default();
        for (hour, _, spend) in &self.hourly_by_model {
            if (*hour as f64) >= start {
                out.merge(spend);
            }
        }
        for turn in &self.recent_turns {
            if turn.t >= start {
                let tok = Tokens::basic(turn.input, turn.output, turn.cache_read, turn.cache_write);
                let (usd, _) = cost(&turn.model, &tok);
                out.add(usd, &tok);
            }
        }
        out
    }

    fn add_models_since(&self, start: f64, out: &mut HashMap<String, Spend>) {
        if start <= 0.0 {
            for (m, s) in &self.all_by_model {
                out.entry(m.clone()).or_default().merge(s);
            }
            return;
        }
        for (hour, m, s) in &self.hourly_by_model {
            if (*hour as f64) >= start {
                out.entry(m.clone()).or_default().merge(s);
            }
        }
        for turn in &self.recent_turns {
            if turn.t >= start {
                let tok = Tokens::basic(turn.input, turn.output, turn.cache_read, turn.cache_write);
                let (usd, key) = cost(&turn.model, &tok);
                let mkey = key.unwrap_or(&turn.model).to_string();
                out.entry(mkey).or_default().add(usd, &tok);
            }
        }
    }

    fn add_cache_since(&self, start: f64, out: &mut CacheAgg) {
        for (hour, agg) in &self.hourly_cache {
            if (*hour as f64) >= start {
                out.merge(agg);
            }
        }
        if !self.recent_turns.is_empty() {
            if let Some(prev) = &self.prev_before_recent {
                let mut turns = Vec::with_capacity(self.recent_turns.len() + 1);
                turns.push(prev.clone());
                turns.extend_from_slice(&self.recent_turns);
                fold_turns_since(&turns, start, false, out);
            } else {
                fold_turns_since(&self.recent_turns, start, false, out);
            }
        }
    }

    fn summary_if_active(&self, start: f64) -> Option<SessionSummary> {
        let spend = self.spend_since(start);
        if spend.calls == 0 {
            return None;
        }
        Some(SessionSummary {
            sid: self.sid.clone(),
            spend,
            model: self.model.clone(),
            effort: self.effort.clone(),
            cwd: self.cwd.clone(),
            first_ts: self.first_ts,
            last_ts: self.last_ts,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    files: HashMap<PathBuf, Entry>,
}

#[derive(Serialize)]
struct CacheFileRef<'a> {
    version: u32,
    files: &'a HashMap<PathBuf, Entry>,
}

fn has_bytes(hay: &[u8], needle: &[u8]) -> bool {
    memchr::memmem::find(hay, needle).is_some()
}

fn load_cache(path: &Path) -> Option<CacheFile> {
    let file = File::open(path).ok()?;
    let cache: CacheFile = serde_json::from_reader(BufReader::new(file)).ok()?;
    (cache.version == CACHE_VERSION).then_some(cache)
}

fn save_cache(path: &Path, files: &HashMap<PathBuf, Entry>) {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    let n = WRITES.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{n}", std::process::id()));
    let cache = CacheFileRef { version: CACHE_VERSION, files };
    let wrote = (|| -> std::io::Result<()> {
        let f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        let mut w = std::io::BufWriter::with_capacity(64 * 1024, f);
        serde_json::to_writer(&mut w, &cache).map_err(std::io::Error::other)?;
        w.flush()?;
        let f = w.into_inner().map_err(|e| e.into_error())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if wrote.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

type FileSig = (u64, u64, i64, i64);
type ParseFn = fn(&Path, &str, FileSig, f64) -> Entry;

/// Shared lazy disk cache keyed by transcript path and `(ino, len, mtime, mtime_nsec)`.
struct TranscriptCache {
    path: PathBuf,
    files: Option<HashMap<PathBuf, Entry>>,
    last_used: Option<Instant>,
    #[cfg(test)]
    scans: usize,
}

impl TranscriptCache {
    fn open(path: PathBuf) -> TranscriptCache {
        TranscriptCache {
            path,
            files: None,
            last_used: None,
            #[cfg(test)]
            scans: 0,
        }
    }

    fn ensure_loaded(&mut self) -> &mut HashMap<PathBuf, Entry> {
        self.last_used = Some(Instant::now());
        if self.files.is_none() {
            let loaded = load_cache(&self.path).map(|c| c.files).unwrap_or_default();
            self.files = Some(loaded);
        }
        self.files.as_mut().unwrap()
    }

    fn evict_idle(&mut self) {
        if self.files.is_some() && self.last_used.is_some_and(|t| t.elapsed() >= IDLE_EVICT) {
            self.files = None;
            self.last_used = None;
        }
    }

    fn sync(&mut self, paths: Vec<(PathBuf, String)>, parse: ParseFn) {
        let at = now();
        let cache_path = self.path.clone();
        let files = self.ensure_loaded();
        let prev_count = files.len();
        let mut next = HashMap::with_capacity(paths.len());
        let mut dirty = false;
        let mut scanned = 0usize;

        for (path, sid) in paths {
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let sig = (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec());
            let entry = match files.remove(&path) {
                Some(c) if (c.ino, c.len, c.mtime, c.mtime_nsec) == sig => c,
                _ => {
                    dirty = true;
                    scanned += 1;
                    parse(&path, &sid, sig, at)
                }
            };
            next.insert(path, entry);
        }
        if !files.is_empty() || next.len() != prev_count {
            dirty = true;
        }
        *files = next;
        if dirty {
            save_cache(&cache_path, files);
        }
        #[cfg(test)]
        {
            self.scans += scanned;
        }
        let _ = scanned;
    }

    fn rollup(&self, day: f64, week: f64) -> HarnessRollup {
        let mut out = HarnessRollup::default();
        let Some(files) = self.files.as_ref() else { return out };
        for entry in files.values() {
            if entry.all_spend.calls == 0 {
                continue;
            }
            if entry.first_ts > 0.0 {
                out.first_ts = Some(out.first_ts.map_or(entry.first_ts, |a| a.min(entry.first_ts)));
            }
            entry.add_models_since(0.0, &mut out.all_models);
            entry.add_models_since(week, &mut out.week_models);
            entry.add_models_since(day, &mut out.day_models);
            entry.add_cache_since(week, &mut out.cache_week);
            entry.add_cache_since(day, &mut out.cache_day);
            if let Some(s) = entry.summary_if_active(day) {
                out.sessions_day.push(s);
            }
            if let Some(s) = entry.summary_if_active(week) {
                out.sessions_week.push(s);
            }
        }
        out
    }

    fn all_sessions(&self) -> HashMap<String, Spend> {
        let mut out: HashMap<String, Spend> = HashMap::new();
        let Some(files) = self.files.as_ref() else { return out };
        for entry in files.values() {
            if entry.all_spend.calls > 0 {
                out.entry(entry.sid.clone()).or_default().merge(&entry.all_spend);
            }
        }
        out
    }
}

/// Persistent per-transcript cache for Antigravity brain logs.
pub struct AgyUsageCache {
    inner: TranscriptCache,
}

impl AgyUsageCache {
    /// Defer loading cached transcript summaries from `path` until the first query.
    pub fn open(path: PathBuf) -> AgyUsageCache {
        AgyUsageCache { inner: TranscriptCache::open(path) }
    }

    pub fn evict_idle(&mut self) {
        self.inner.evict_idle();
    }

    fn sync_root(&mut self, root: &Path) {
        let mut paths = vec![];
        for e in std::fs::read_dir(root.join("brain")).into_iter().flatten().flatten() {
            let sid = e.file_name().to_string_lossy().into_owned();
            let path = root.join("brain").join(&sid).join(".system_generated/logs/transcript.jsonl");
            if path.is_file() {
                paths.push((path, sid));
            }
        }
        self.inner.sync(paths, parse_agy_transcript);
    }

    /// Every session under `root` with steps since `start`, reusing cached entries when `(ino, len, mtime)` matches.
    pub fn since(&mut self, root: &Path, start: f64) -> Vec<(String, Spend)> {
        self.sync_root(root);
        let Some(files) = self.inner.files.as_ref() else { return vec![] };
        let mut out = vec![];
        for entry in files.values() {
            let spend = entry.spend_since(start);
            if spend.calls > 0 {
                out.push((entry.sid.clone(), spend));
            }
        }
        out
    }

    /// Multi-period cost, session, and cache rollups under `root`.
    pub fn rollup(&mut self, root: &Path, day: f64, week: f64) -> HarnessRollup {
        self.sync_root(root);
        self.inner.rollup(day, week)
    }

    /// All-time spend per session id under `root`.
    pub fn all_sessions(&mut self, root: &Path) -> HashMap<String, Spend> {
        self.sync_root(root);
        self.inner.all_sessions()
    }
}

#[derive(Deserialize)]
struct PlannerLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    created_at: Option<String>,
    step_index: Option<u64>,
    model: Option<String>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
}

fn agy_effort_from_model(model: &str) -> String {
    for suffix in ["-high", "-medium", "-low", "-minimal"] {
        if model.ends_with(suffix) {
            return suffix[1..].to_string();
        }
    }
    String::new()
}

fn parse_agy_transcript(path: &Path, sid: &str, sig: (u64, u64, i64, i64), at: f64) -> Entry {
    let Ok(file) = File::open(path) else {
        return Entry { sid: sid.to_string(), ino: sig.0, len: sig.1, mtime: sig.2, mtime_nsec: sig.3, ..Entry::default() };
    };
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut steps: BTreeMap<u64, CacheTurn> = BTreeMap::new();
    let mut checkpoints: Vec<u64> = Vec::new();
    let mut i = 0u64;
    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
        if n == 0 {
            break;
        }
        let idx = i;
        i += 1;
        let is_planner = has_bytes(&buf, b"\"PLANNER_RESPONSE\"");
        let is_ckpt = !is_planner && has_bytes(&buf, b"\"CHECKPOINT\"");
        if !is_planner && !is_ckpt {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<PlannerLine>(buf.trim_ascii()) else { continue };
        match v.kind.as_deref() {
            Some("CHECKPOINT") => {
                if let Some(si) = v.step_index {
                    checkpoints.push(si);
                }
            }
            Some("PLANNER_RESPONSE") => {
                let input = v.input_tokens.unwrap_or(0);
                let output = v.output_tokens.unwrap_or(0);
                let cache_read = v.cache_read_tokens.unwrap_or(0);
                if input == 0 && output == 0 && cache_read == 0 {
                    continue;
                }
                let t = v
                    .created_at
                    .as_deref()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map_or(0.0, |dt| dt.timestamp_millis() as f64 / 1000.0);
                let key = v.step_index.unwrap_or(u64::MAX - idx);
                steps.insert(
                    key,
                    CacheTurn {
                        t,
                        model: v.model.unwrap_or_default(),
                        input,
                        cache_read,
                        cache_write: 0,
                        write_1h: 0,
                        write_5m: 0,
                        output,
                        compacted: false,
                    },
                );
            }
            _ => {}
        }
    }
    let mut prev_key: Option<u64> = None;
    let mut turns = Vec::with_capacity(steps.len());
    for (key, mut turn) in steps {
        if let Some(pk) = prev_key
            && checkpoints.iter().any(|&c| c > pk && c < key)
        {
            turn.compacted = true;
        }
        prev_key = Some(key);
        turns.push(turn);
    }
    let effort = turns.iter().rev().find(|t| !t.model.is_empty()).map(|t| agy_effort_from_model(&t.model)).unwrap_or_default();
    Entry::from_turns(sid.to_string(), sig, effort, String::new(), turns, at)
}

/// Default Codex home directory (`$CODEX_HOME`, else `~/.codex`).
pub fn default_codex_root() -> PathBuf {
    if let Ok(dir) = std::env::var("CODEX_HOME")
        && !dir.is_empty()
    {
        return PathBuf::from(crate::paths::expand(&dir));
    }
    PathBuf::from(crate::paths::expand("~/.codex"))
}

fn collect_jsonl(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => collect_jsonl(&p, out),
            Ok(t) if t.is_file() && p.extension().is_some_and(|x| x == "jsonl") => {
                let stem = p.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
                out.push((p, stem));
            }
            _ => {}
        }
    }
}

/// Persistent per-transcript cache for Codex session JSONL logs under `<codex_home>/sessions`.
pub struct CodexUsageCache {
    inner: TranscriptCache,
}

impl CodexUsageCache {
    pub fn open(path: PathBuf) -> CodexUsageCache {
        CodexUsageCache { inner: TranscriptCache::open(path) }
    }

    pub fn evict_idle(&mut self) {
        self.inner.evict_idle();
    }

    fn sync_root(&mut self, root: &Path) {
        let mut paths = vec![];
        let sessions = root.join("sessions");
        if sessions.is_dir() {
            collect_jsonl(&sessions, &mut paths);
        }
        self.inner.sync(paths, parse_codex_transcript);
    }

    pub fn rollup(&mut self, root: &Path, day: f64, week: f64) -> HarnessRollup {
        self.sync_root(root);
        self.inner.rollup(day, week)
    }

    pub fn all_sessions(&mut self, root: &Path) -> HashMap<String, Spend> {
        self.sync_root(root);
        self.inner.all_sessions()
    }
}

fn parse_codex_transcript(path: &Path, fallback_sid: &str, sig: (u64, u64, i64, i64), at: f64) -> Entry {
    let Ok(file) = File::open(path) else {
        return Entry {
            sid: fallback_sid.to_string(),
            ino: sig.0,
            len: sig.1,
            mtime: sig.2,
            mtime_nsec: sig.3,
            ..Entry::default()
        };
    };
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut sid = fallback_sid.to_string();
    let mut model = String::new();
    let mut effort = String::new();
    let mut cwd = String::new();
    let mut turns: Vec<CacheTurn> = Vec::new();
    let mut prev_tot: Option<(u64, u64, u64, u64, u64)> = None;
    let mut compacted = false;

    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
        if n == 0 {
            break;
        }
        let want = has_bytes(&buf, b"\"token_count\"")
            || has_bytes(&buf, b"\"turn_context\"")
            || has_bytes(&buf, b"\"session_meta\"")
            || has_bytes(&buf, b"\"compacted\"")
            || has_bytes(&buf, b"\"context_compacted\"");
        if !want {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(buf.trim_ascii()) else { continue };
        let kind = v["type"].as_str().unwrap_or("");
        let p = &v["payload"];
        match kind {
            "session_meta" => {
                if let Some(id) = p["id"].as_str().or_else(|| p["session_id"].as_str()).filter(|s| !s.is_empty()) {
                    sid = id.to_string();
                }
                if let Some(c) = p["cwd"].as_str().filter(|s| !s.is_empty()) {
                    cwd = c.to_string();
                }
            }
            "turn_context" => {
                if let Some(m) = p["model"].as_str().filter(|s| !s.is_empty()) {
                    model = m.to_string();
                }
                if let Some(e) = p["effort"].as_str().filter(|s| !s.is_empty()) {
                    effort = e.to_string();
                }
                if let Some(c) = p["cwd"].as_str().filter(|s| !s.is_empty()) {
                    cwd = c.to_string();
                }
            }
            "compacted" => compacted = true,
            "event_msg" => {
                let ptype = p["type"].as_str().unwrap_or("");
                if ptype == "context_compacted" {
                    compacted = true;
                    continue;
                }
                if ptype != "token_count" {
                    continue;
                }
                let info = &p["info"];
                let tot = &info["total_token_usage"];
                let last = &info["last_token_usage"];
                let (d_in_all, d_cached, d_write, d_out) = if tot.is_object() {
                    let t_total = tot["total_tokens"].as_u64().unwrap_or(0);
                    let t_in = tot["input_tokens"].as_u64().unwrap_or(0);
                    let t_cached = tot["cached_input_tokens"].as_u64().unwrap_or(0);
                    let t_write = tot["cache_write_input_tokens"].as_u64().unwrap_or(0);
                    let t_out = tot["output_tokens"].as_u64().unwrap_or(0);
                    if let Some(prev) = prev_tot {
                        if t_total <= prev.0 {
                            continue;
                        }
                        let delta = (
                            t_in.saturating_sub(prev.1),
                            t_cached.saturating_sub(prev.2),
                            t_write.saturating_sub(prev.3),
                            t_out.saturating_sub(prev.4),
                        );
                        prev_tot = Some((t_total, t_in, t_cached, t_write, t_out));
                        delta
                    } else {
                        prev_tot = Some((t_total, t_in, t_cached, t_write, t_out));
                        (t_in, t_cached, t_write, t_out)
                    }
                } else if last.is_object() {
                    (
                        last["input_tokens"].as_u64().unwrap_or(0),
                        last["cached_input_tokens"].as_u64().unwrap_or(0),
                        last["cache_write_input_tokens"].as_u64().unwrap_or(0),
                        last["output_tokens"].as_u64().unwrap_or(0),
                    )
                } else {
                    continue;
                };
                if d_in_all == 0 && d_cached == 0 && d_write == 0 && d_out == 0 {
                    continue;
                }
                // Codex `input_tokens` includes `cached_input_tokens`.
                let uncached_in = d_in_all.saturating_sub(d_cached);
                let t = v["timestamp"]
                    .as_str()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map_or(0.0, |dt| dt.timestamp_millis() as f64 / 1000.0);
                turns.push(CacheTurn {
                    t,
                    model: model.clone(),
                    input: uncached_in,
                    cache_read: d_cached,
                    cache_write: d_write,
                    write_1h: 0,
                    write_5m: 0,
                    output: d_out,
                    compacted: std::mem::take(&mut compacted),
                });
            }
            _ => {}
        }
    }

    Entry::from_turns(sid, sig, effort, cwd, turns, at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn persists_across_restarts_and_invalidates_on_change() {
        let base = std::env::temp_dir().join(format!("seimei-agy-usage-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("agy");
        let cache_path = base.join("state/agy-usage-cache.json");
        let transcript = root.join("brain/s1/.system_generated/logs/transcript.jsonl");
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();

        let now_rfc = chrono::Utc::now().to_rfc3339();
        let day = crate::cost::day_start(crate::util::now());
        let step = |idx: u64, out: u64| {
            json!({
                "step_index": idx,
                "type": "PLANNER_RESPONSE",
                "model": "gemini-4-neon-high",
                "created_at": now_rfc,
                "input_tokens": 100,
                "cache_read_tokens": 500,
                "output_tokens": out
            })
            .to_string()
        };
        std::fs::write(&transcript, format!("{}\n{}\n", step(1, 20), step(1, 50))).unwrap();

        let mut c = AgyUsageCache::open(cache_path.clone());
        let rows = c.since(&root, day);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].1.calls, rows[0].1.output, rows[0].1.cache_read), (1, 50, 500));
        assert!(rows[0].1.usd > 0.0);
        assert_eq!(c.inner.scans, 1);
        assert_eq!(std::fs::metadata(&cache_path).unwrap().permissions().mode() & 0o777, 0o600);

        // Second call hits in-memory cache without re-scanning.
        let rows = c.since(&root, day);
        assert_eq!(rows[0].1.output, 50);
        assert_eq!(c.inner.scans, 1);

        // Reload from disk (simulated restart): skips scanning unchanged transcript.
        let mut c2 = AgyUsageCache::open(cache_path.clone());
        let rows = c2.since(&root, day);
        assert_eq!(rows[0].1.output, 50);
        assert_eq!(c2.inner.scans, 0);

        // Appending a new step invalidates the entry and updates the cache on disk.
        std::fs::write(&transcript, format!("{}\n{}\n", step(1, 50), step(2, 75))).unwrap();
        let rows = c2.since(&root, day);
        assert_eq!((rows[0].1.calls, rows[0].1.output), (2, 125));
        assert_eq!(c2.inner.scans, 1);

        // Corrupt cache file falls back cleanly to rescanning.
        std::fs::write(&cache_path, "{broken").unwrap();
        let mut c3 = AgyUsageCache::open(cache_path.clone());
        let rows = c3.since(&root, day);
        assert_eq!(rows[0].1.output, 125);
        assert_eq!(c3.inner.scans, 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn codex_cache_dedupes_totals_subtracts_cached_input_and_prices_models() {
        let base = std::env::temp_dir().join(format!("seimei-codex-usage-cache-{}", crate::util::uuid4()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("codex");
        let cache_path = base.join("state/codex-usage-cache.json");
        let log_path = root.join("sessions/2026/11/29/rollout-1.jsonl");
        std::fs::create_dir_all(log_path.parent().unwrap()).unwrap();

        let at = crate::util::now();
        let ts1 = chrono::DateTime::from_timestamp((at - 120.0) as i64, 0).unwrap().to_rfc3339();
        let ts2 = chrono::DateTime::from_timestamp((at - 60.0) as i64, 0).unwrap().to_rfc3339();
        let lines = [
            json!({"timestamp": ts1, "type": "session_meta", "payload": {"id": "cx-1", "cwd": "/tmp/work"}}).to_string(),
            json!({"timestamp": ts1, "type": "turn_context", "payload": {"model": "gpt-5.3-codex", "effort": "high"}}).to_string(),
            json!({"timestamp": ts1, "type": "event_msg", "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {"input_tokens": 20_000, "cached_input_tokens": 0, "cache_write_input_tokens": 0, "output_tokens": 500, "total_tokens": 20_500},
                    "last_token_usage": {"input_tokens": 20_000, "cached_input_tokens": 0, "cache_write_input_tokens": 0, "output_tokens": 500, "total_tokens": 20_500}
                }
            }}).to_string(),
            // Duplicate total_tokens must be ignored.
            json!({"timestamp": ts1, "type": "event_msg", "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {"input_tokens": 20_000, "cached_input_tokens": 0, "cache_write_input_tokens": 0, "output_tokens": 500, "total_tokens": 20_500}
                }
            }}).to_string(),
            // Second step: 22k input including 19k cached -> 3k uncached input, 19k cache read, 300 output.
            json!({"timestamp": ts2, "type": "event_msg", "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {"input_tokens": 42_000, "cached_input_tokens": 19_000, "cache_write_input_tokens": 0, "output_tokens": 800, "total_tokens": 42_800}
                }
            }}).to_string(),
        ];
        std::fs::write(&log_path, lines.join("\n") + "\n").unwrap();

        let day = crate::cost::day_start(at);
        let mut cache = CodexUsageCache::open(cache_path);
        let r = cache.rollup(&root, day, at - 7.0 * 86400.0);
        assert_eq!(r.sessions_day.len(), 1);
        let s = &r.sessions_day[0];
        assert_eq!(s.sid, "cx-1");
        assert_eq!(s.model, "gpt-5.3-codex");
        assert_eq!(s.effort, "high");
        assert_eq!((s.spend.calls, s.spend.input, s.spend.cache_read, s.spend.output), (2, 23_000, 19_000, 800));
        assert!(s.spend.usd > 0.0);
        assert_eq!(r.cache_day.continuing_turns, 1);
        assert_eq!(r.cache_day.rebuilds, 0);

        let _ = std::fs::remove_dir_all(&base);
    }
}

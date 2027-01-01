use crate::agy::{PlannerEvent, parse_planner_line};
use crate::cost::{CacheAgg, CacheTurn, EXTRA_PRICES_CHECKED, Spend, fold_turns_since, is_priced};
use crate::usage::jsonl::{JsonlTail, scan_jsonl};
use crate::util::{now, parse_rfc3339, write_json_compact};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
const CACHE_VERSION: u32 = 6;
pub(crate) const IDLE_EVICT: Duration = Duration::from_secs(120);
const SAVE_COOLDOWN: Duration = Duration::from_secs(60);
const HARNESS_RESCAN: Duration = Duration::from_secs(10);
const RETAIN: f64 = 60.0 * 86400.0;
#[derive(Clone, Default)]
pub struct SessionSummary {
    pub sid: String,
    pub spend: Spend,
    pub title: String,
    pub model: String,
    pub effort: String,
    pub cwd: String,
    pub first_ts: f64,
    pub last_ts: f64,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SessionInfo {
    pub title: String,
    pub model: String,
    pub effort: String,
    pub cwd: String,
    pub first_ts: f64,
    pub last_ts: f64,
}
impl SessionInfo {
    fn note_ts(&mut self, t: f64) {
        if t > 0.0 {
            self.first_ts = if self.first_ts == 0.0 { t } else { self.first_ts.min(t) };
            self.last_ts = self.last_ts.max(t);
        }
    }
    fn merge(&mut self, o: &SessionInfo) {
        for (d, s) in [(&mut self.title, &o.title), (&mut self.model, &o.model), (&mut self.effort, &o.effort)] {
            if !s.is_empty() {
                *d = s.clone();
            }
        }
        if self.cwd.is_empty() && !o.cwd.is_empty() {
            self.cwd = o.cwd.clone();
        }
        self.note_ts(o.first_ts);
        self.note_ts(o.last_ts);
    }
}
pub(crate) struct ParsedFile {
    pub sid: String,
    pub sessions: HashMap<String, SessionInfo>,
    pub turns: Vec<CacheTurn>,
}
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
        let (mut usd, mut messages) = (0.0, 0u64);
        let (mut map, mut unpriced) = (Map::new(), Vec::new());
        for (model, s) in models {
            usd += s.usd;
            messages += s.calls;
            if !is_priced(model) {
                unpriced.push(model.clone());
            }
            map.insert(model.clone(), json!({"usd": round(s.usd), "messages": s.calls, "input": s.input, "cache_write": s.cache_write, "cache_read": s.cache_read, "output": s.output}));
        }
        unpriced.sort();
        json!({"usd": round(usd), "messages": messages, "models": map, "unpriced": unpriced})
    }
    pub fn prices_checked() -> &'static str {
        EXTRA_PRICES_CHECKED
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Entry {
    sid: String,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
    first_ts: f64,
    sessions: HashMap<String, SessionInfo>,
    recent_turns: Vec<CacheTurn>,
}
impl Entry {
    fn resolve_sid<'a>(&'a self, key: &'a str) -> &'a str {
        if key.is_empty() { &self.sid } else { key }
    }
    fn append_turns(&mut self, turns: Vec<CacheTurn>) {
        for mut turn in turns {
            let sid = if turn.sid.is_empty() { self.sid.clone() } else { turn.sid.clone() };
            if turn.t > 0.0 {
                self.first_ts = if self.first_ts == 0.0 { turn.t } else { self.first_ts.min(turn.t) };
            }
            let info = self.sessions.entry(sid.clone()).or_default();
            info.note_ts(turn.t);
            if !turn.model.is_empty() {
                info.model = turn.model.clone();
            }
            turn.sid = if sid == self.sid { String::new() } else { sid };
            self.recent_turns.push(turn);
        }
    }
    fn add_models_since(&self, start: f64, out: &mut HashMap<String, Spend>) {
        for turn in &self.recent_turns {
            if turn.t >= start {
                let (usd, mkey, tok) = turn.spend_cost();
                out.entry(mkey).or_default().add(usd, &tok);
            }
        }
    }
    fn add_sessions_in(&self, start: f64, end: f64, out: &mut HashMap<String, Spend>) {
        for turn in &self.recent_turns {
            if start <= turn.t && turn.t < end {
                let (usd, _, tok) = turn.spend_cost();
                out.entry(self.resolve_sid(&turn.sid).to_string()).or_default().add(usd, &tok);
            }
        }
    }
}
#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    files: HashMap<PathBuf, Entry>,
}
fn load_cache(path: &Path) -> Option<CacheFile> {
    let cache: CacheFile = serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(path).ok()?)).ok()?;
    (cache.version == CACHE_VERSION).then_some(cache)
}
fn save_cache(path: &Path, files: &HashMap<PathBuf, Entry>) -> bool {
    write_json_compact(path, &CacheFile { version: CACHE_VERSION, files: files.clone() }).is_ok()
}
pub(crate) type FileSig = (u64, u64, i64, i64);
pub(crate) type ParseFileFn = fn(&Path, &str) -> ParsedFile;
pub(crate) struct TranscriptCache {
    path: Option<PathBuf>,
    explicit_ttl: bool,
    dedupe: bool,
    pub(crate) files: Option<HashMap<PathBuf, Entry>>,
    pub(crate) last_used: Option<Instant>,
    pub(crate) last_save: Option<Instant>,
    pub(crate) dirty: bool,
}
impl Drop for TranscriptCache {
    fn drop(&mut self) {
        if self.dirty
            && let (Some(path), Some(files)) = (self.path.as_deref(), self.files.as_ref())
        {
            let _ = save_cache(path, files);
            self.dirty = false;
        }
    }
}
impl TranscriptCache {
    pub(crate) fn open(path: Option<PathBuf>, explicit_ttl: bool, dedupe: bool) -> TranscriptCache {
        TranscriptCache { path, explicit_ttl, dedupe, files: None, last_used: None, last_save: None, dirty: false }
    }
    fn ensure_loaded(&mut self) -> &mut HashMap<PathBuf, Entry> {
        self.last_used = Some(Instant::now());
        if self.files.is_none() {
            self.files = Some(self.path.as_deref().and_then(load_cache).map(|c| c.files).unwrap_or_default());
            self.dirty = false;
        }
        self.files.as_mut().unwrap()
    }
    pub(crate) fn evict_idle(&mut self) {
        self.evict_if_idle(IDLE_EVICT);
    }
    pub(crate) fn evict_if_idle(&mut self, max_idle: Duration) {
        let Some(ref path) = self.path else { return };
        if self.files.is_none() || self.last_used.is_some_and(|t| t.elapsed() < max_idle) {
            return;
        }
        if self.dirty {
            if !save_cache(path, self.files.as_ref().unwrap()) {
                return;
            }
            self.dirty = false;
            self.last_save = Some(Instant::now());
        }
        self.files = None;
        self.last_used = None;
    }
    pub(crate) fn sync(&mut self, paths: Vec<(PathBuf, String)>, parse: ParseFileFn) {
        let cutoff = now() - RETAIN;
        let dedupe = self.dedupe;
        let mut disk: Vec<(PathBuf, String, FileSig)> = paths
            .into_iter()
            .filter_map(|(path, sid)| {
                let sig = crate::util::file_sig(&std::fs::metadata(&path).ok()?);
                Some((path, sid, sig))
            })
            .collect();
        if dedupe {
            disk.sort_by(|a, b| (a.2.2, a.2.3).cmp(&(b.2.2, b.2.3)).then_with(|| a.0.cmp(&b.0)));
        }
        let files = self.ensure_loaded();
        let prev_count = files.len();
        let mut kept: HashMap<PathBuf, Entry> = HashMap::with_capacity(disk.len());
        let mut changed = 0usize;
        for (path, sid, sig) in disk {
            match files.remove(&path) {
                Some(c) if (c.ino, c.len, c.mtime, c.mtime_nsec) == sig => {
                    kept.insert(path, c);
                }
                _ => {
                    changed += 1;
                    let parsed = parse(&path, &sid);
                    let mut entry = Entry {
                        sid: parsed.sid,
                        ino: sig.0,
                        len: sig.1,
                        mtime: sig.2,
                        mtime_nsec: sig.3,
                        sessions: parsed.sessions,
                        ..Entry::default()
                    };
                    entry.append_turns(parsed.turns);
                    kept.insert(path, entry);
                }
            }
        }
        let mut dirty = !files.is_empty() || changed > 0 || kept.len() != prev_count;
        for entry in kept.values_mut() {
            let before = entry.recent_turns.len();
            entry.recent_turns.retain(|t| t.t >= cutoff);
            if entry.recent_turns.len() != before {
                dirty = true;
            }
        }
        if dedupe {
            let mut best: HashMap<String, (PathBuf, u64)> = HashMap::new();
            for (path, e) in &kept {
                for t in &e.recent_turns {
                    if t.msg_id.is_empty() {
                        continue;
                    }
                    let slot = best.entry(t.msg_id.clone()).or_insert((path.clone(), t.output));
                    if t.output > slot.1 {
                        *slot = (path.clone(), t.output);
                    }
                }
            }
            for (path, e) in kept.iter_mut() {
                let before = e.recent_turns.len();
                e.recent_turns.retain(|t| t.msg_id.is_empty() || best.get(&t.msg_id).is_some_and(|(p, _)| p == path));
                if e.recent_turns.len() != before {
                    dirty = true;
                }
            }
        }
        *files = kept;
        if dirty || self.dirty {
            let save_due = self.last_save.is_none_or(|t| t.elapsed() >= SAVE_COOLDOWN);
            if save_due && let Some(p) = self.path.as_deref() {
                if save_cache(p, self.files.as_ref().unwrap()) {
                    self.dirty = false;
                    self.last_save = Some(Instant::now());
                } else {
                    self.dirty = true;
                }
            } else {
                self.dirty = true;
            }
        }
    }
    pub(crate) fn sessions_in(&mut self, start: f64, end: f64) -> HashMap<String, Spend> {
        let mut out = HashMap::new();
        for entry in self.ensure_loaded().values() {
            entry.add_sessions_in(start, end, &mut out);
        }
        out
    }
    pub(crate) fn session_info(&mut self, sid: &str) -> Option<SessionInfo> {
        let mut out: Option<SessionInfo> = None;
        for info in self.ensure_loaded().values().filter_map(|e| e.sessions.get(sid)) {
            match &mut out {
                Some(acc) => acc.merge(info),
                None => out = Some(info.clone()),
            }
        }
        out
    }
    fn cache_since(&self, start: f64) -> CacheAgg {
        let mut by_sid: HashMap<&str, Vec<&CacheTurn>> = HashMap::new();
        for entry in self.files.as_ref().into_iter().flatten().map(|(_, e)| e) {
            for turn in &entry.recent_turns {
                if turn.t >= start {
                    by_sid.entry(entry.resolve_sid(&turn.sid)).or_default().push(turn);
                }
            }
        }
        let mut agg = CacheAgg::default();
        for (_, mut refs) in by_sid {
            refs.sort_by(|a, b| a.t.total_cmp(&b.t));
            let turns: Vec<CacheTurn> = refs.into_iter().cloned().collect();
            fold_turns_since(&turns, start, self.explicit_ttl, &mut agg);
        }
        agg
    }
    pub(crate) fn rollup(&mut self, day: f64, week: f64) -> HarnessRollup {
        let files = self.ensure_loaded();
        let mut out = HarnessRollup::default();
        let (mut day_spend, mut week_spend) = (HashMap::new(), HashMap::new());
        let mut info_by_sid: HashMap<String, SessionInfo> = HashMap::new();
        for entry in files.values() {
            if entry.first_ts > 0.0 {
                out.first_ts = Some(out.first_ts.map_or(entry.first_ts, |a| a.min(entry.first_ts)));
            }
            entry.add_models_since(0.0, &mut out.all_models);
            entry.add_models_since(week, &mut out.week_models);
            entry.add_models_since(day, &mut out.day_models);
            entry.add_sessions_in(day, f64::INFINITY, &mut day_spend);
            entry.add_sessions_in(week, f64::INFINITY, &mut week_spend);
            for (sid, info) in &entry.sessions {
                info_by_sid.entry(sid.clone()).and_modify(|acc| acc.merge(info)).or_insert_with(|| info.clone());
            }
        }
        out.cache_day = self.cache_since(day);
        out.cache_week = self.cache_since(week);
        let to_summaries = |map: HashMap<String, Spend>| -> Vec<SessionSummary> {
            map.into_iter()
                .filter(|(_, s)| s.calls > 0)
                .map(|(sid, spend)| {
                    let info = info_by_sid.get(&sid).cloned().unwrap_or_default();
                    SessionSummary {
                        sid,
                        spend,
                        title: info.title,
                        model: info.model,
                        effort: info.effort,
                        cwd: info.cwd,
                        first_ts: info.first_ts,
                        last_ts: info.last_ts,
                    }
                })
                .collect()
        };
        out.sessions_day = to_summaries(day_spend);
        out.sessions_week = to_summaries(week_spend);
        out
    }
}
pub(crate) fn collect_jsonl(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => collect_jsonl(&p, out),
            Ok(t) if t.is_file() && p.extension().is_some_and(|x| x == "jsonl") => {
                out.push((p.clone(), p.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default()));
            }
            _ => {}
        }
    }
}
pub struct HarnessCache {
    inner: TranscriptCache,
    collect: fn(&Path) -> Vec<(PathBuf, String)>,
    parse: ParseFileFn,
    last_sync: Option<Instant>,
    last_root: Option<PathBuf>,
    last_roots: Option<Vec<PathBuf>>,
    rescan: Duration,
}
impl HarnessCache {
    pub fn agy(path: PathBuf) -> HarnessCache {
        HarnessCache {
            inner: TranscriptCache::open(Some(path), false, false),
            collect: collect_agy,
            parse: parse_agy_transcript,
            last_sync: None,
            last_root: None,
            last_roots: None,
            rescan: HARNESS_RESCAN,
        }
    }
    pub fn codex(path: PathBuf) -> HarnessCache {
        HarnessCache {
            inner: TranscriptCache::open(Some(path), false, false),
            collect: collect_codex,
            parse: parse_codex_transcript,
            last_sync: None,
            last_root: None,
            last_roots: None,
            rescan: HARNESS_RESCAN,
        }
    }
    pub fn vibe(path: PathBuf) -> HarnessCache {
        HarnessCache {
            inner: TranscriptCache::open(Some(path), false, false),
            collect: collect_vibe,
            parse: parse_vibe_transcript,
            last_sync: None,
            last_root: None,
            last_roots: None,
            rescan: HARNESS_RESCAN,
        }
    }
    pub fn evict_idle(&mut self) {
        self.inner.evict_idle();
        if self.inner.files.is_none() {
            self.last_sync = None;
        }
    }
    fn sync_root(&mut self, root: &Path) {
        if self.last_root.as_deref() == Some(root)
            && self.last_sync.is_some_and(|t| t.elapsed() < self.rescan)
            && self.inner.files.is_some()
        {
            return;
        }
        self.inner.sync((self.collect)(root), self.parse);
        self.last_sync = Some(Instant::now());
        self.last_root = Some(root.to_path_buf());
        self.last_roots = None;
    }
    fn sync_roots(&mut self, roots: &[PathBuf]) {
        if self.last_roots.as_deref() == Some(roots)
            && self.last_sync.is_some_and(|t| t.elapsed() < self.rescan)
            && self.inner.files.is_some()
        {
            return;
        }
        let mut paths = Vec::new();
        for root in roots {
            paths.extend((self.collect)(root));
        }
        self.inner.sync(paths, self.parse);
        self.last_sync = Some(Instant::now());
        self.last_root = None;
        self.last_roots = Some(roots.to_vec());
    }
    pub fn rollup(&mut self, root: &Path, day: f64, week: f64) -> HarnessRollup {
        self.sync_root(root);
        self.inner.rollup(day, week)
    }
    pub fn rollup_many(&mut self, roots: &[PathBuf], day: f64, week: f64) -> HarnessRollup {
        self.sync_roots(roots);
        self.inner.rollup(day, week)
    }
    pub fn all_sessions(&mut self, root: &Path) -> HashMap<String, Spend> {
        self.sync_root(root);
        self.inner.sessions_in(0.0, f64::INFINITY)
    }
    pub fn all_sessions_many(&mut self, roots: &[PathBuf]) -> HashMap<String, Spend> {
        self.sync_roots(roots);
        self.inner.sessions_in(0.0, f64::INFINITY)
    }
}
fn collect_agy(root: &Path) -> Vec<(PathBuf, String)> {
    let mut paths = vec![];
    for e in std::fs::read_dir(root.join("brain")).into_iter().flatten().flatten() {
        let sid = e.file_name().to_string_lossy().into_owned();
        let path = root.join("brain").join(&sid).join(".system_generated/logs/transcript.jsonl");
        if path.is_file() {
            paths.push((path, sid));
        }
    }
    paths
}
fn collect_codex(root: &Path) -> Vec<(PathBuf, String)> {
    let mut paths = vec![];
    let sessions = root.join("sessions");
    if sessions.is_dir() {
        collect_jsonl(&sessions, &mut paths);
    }
    paths
}
fn agy_effort_from_model(model: &str) -> String {
    ["-high", "-medium", "-low", "-minimal"]
        .into_iter()
        .find_map(|s| model.ends_with(s).then(|| s[1..].to_string()))
        .unwrap_or_default()
}
fn parse_agy_transcript(path: &Path, sid: &str) -> ParsedFile {
    let mut steps = BTreeMap::new();
    let mut checkpoints = Vec::new();
    if let Some(mut tail) = JsonlTail::open(path, 0) {
        let mut idx = 0u64;
        while let Some((line, _)) = tail.next_line() {
            let i = idx;
            idx += 1;
            match parse_planner_line(line) {
                Some(PlannerEvent::Checkpoint { step_index: Some(si) }) => checkpoints.push(si),
                Some(PlannerEvent::Response { step_index, model, created_at, input, output, cache_read }) => {
                    steps.insert(
                        step_index.unwrap_or(u64::MAX - i),
                        CacheTurn {
                            t: parse_rfc3339(&created_at).unwrap_or(0.0),
                            model,
                            input,
                            cache_read,
                            output,
                            ..CacheTurn::default()
                        },
                    );
                }
                _ => {}
            }
        }
    }
    let mut prev_key: Option<u64> = None;
    let mut turns = Vec::with_capacity(steps.len());
    for (key, mut turn) in steps {
        if prev_key.is_some_and(|pk| checkpoints.iter().any(|&c| c > pk && c < key)) {
            turn.compacted = true;
        }
        prev_key = Some(key);
        turns.push(turn);
    }
    let effort =
        turns.iter().rev().find(|t| !t.model.is_empty()).map(|t| agy_effort_from_model(&t.model)).unwrap_or_default();
    let mut sessions = HashMap::new();
    if !effort.is_empty() {
        sessions.insert(sid.to_string(), SessionInfo { effort, ..SessionInfo::default() });
    }
    ParsedFile { sid: sid.to_string(), sessions, turns }
}
pub fn default_codex_root() -> PathBuf {
    if let Ok(dir) = std::env::var("CODEX_HOME")
        && !dir.is_empty()
    {
        return PathBuf::from(crate::paths::expand(&dir));
    }
    PathBuf::from(crate::paths::expand("~/.codex"))
}
fn codex_tok4(v: &Value) -> [u64; 4] {
    [
        v["input_tokens"].as_u64().unwrap_or(0),
        v["cached_input_tokens"].as_u64().unwrap_or(0),
        v["cache_write_input_tokens"].as_u64().unwrap_or(0),
        v["output_tokens"].as_u64().unwrap_or(0),
    ]
}
fn parse_codex_transcript(path: &Path, fallback_sid: &str) -> ParsedFile {
    let mut sid = fallback_sid.to_string();
    let (mut model, mut effort, mut cwd) = (String::new(), String::new(), String::new());
    let mut prev_tot: Option<(u64, [u64; 4])> = None;
    let mut compacted = false;
    let mut turns = Vec::new();
    let non_empty = |p: &Value, k: &str| p[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let _ = scan_jsonl(
        path,
        0,
        &[b"\"token_count\"", b"\"turn_context\"", b"\"session_meta\"", b"\"compacted\"", b"\"context_compacted\""],
        |v, _| {
            let p = &v["payload"];
            match v["type"].as_str().unwrap_or("") {
                "session_meta" => {
                    if let Some(id) = non_empty(p, "id").or_else(|| non_empty(p, "session_id")) {
                        sid = id;
                    }
                    if let Some(c) = non_empty(p, "cwd") {
                        cwd = c;
                    }
                }
                "turn_context" => {
                    if let Some(m) = non_empty(p, "model") {
                        model = m;
                    }
                    if let Some(e) = non_empty(p, "effort") {
                        effort = e;
                    }
                    if let Some(c) = non_empty(p, "cwd") {
                        cwd = c;
                    }
                }
                "compacted" => compacted = true,
                "event_msg" => match p["type"].as_str().unwrap_or("") {
                    "context_compacted" => compacted = true,
                    "token_count" => {
                        let (tot, last) = (&p["info"]["total_token_usage"], &p["info"]["last_token_usage"]);
                        let [d_in_all, d_cached, d_write, d_out] = if tot.is_object() {
                            let t_total = tot["total_tokens"].as_u64().unwrap_or(0);
                            let cur = codex_tok4(tot);
                            let delta = match prev_tot {
                                Some((pt, _)) if t_total <= pt => return,
                                Some((_, prev)) => std::array::from_fn(|i| cur[i].saturating_sub(prev[i])),
                                None => cur,
                            };
                            prev_tot = Some((t_total, cur));
                            delta
                        } else if last.is_object() {
                            codex_tok4(last)
                        } else {
                            return;
                        };
                        if d_in_all == 0 && d_cached == 0 && d_write == 0 && d_out == 0 {
                            return;
                        }
                        let t = v["timestamp"].as_str().and_then(parse_rfc3339).unwrap_or(0.0);
                        turns.push(CacheTurn {
                            t,
                            model: model.clone(),
                            input: d_in_all.saturating_sub(d_cached),
                            cache_read: d_cached,
                            cache_write: d_write,
                            output: d_out,
                            compacted: std::mem::take(&mut compacted),
                            ..CacheTurn::default()
                        });
                    }
                    _ => {}
                },
                _ => {}
            }
        },
    );
    let mut sessions = HashMap::new();
    if !effort.is_empty() || !cwd.is_empty() || !model.is_empty() {
        sessions.insert(sid.clone(), SessionInfo { model, effort, cwd, ..SessionInfo::default() });
    }
    ParsedFile { sid, sessions, turns }
}
pub fn is_vibe_binary(program: &Path) -> bool {
    program.file_name().and_then(|n| n.to_str()).is_some_and(|n| n == "vibe" || n.starts_with("vibe-"))
}
pub fn default_vibe_home() -> PathBuf {
    if let Ok(dir) = std::env::var("VIBE_HOME")
        && !dir.is_empty()
    {
        return PathBuf::from(crate::paths::expand(&dir));
    }
    PathBuf::from(crate::paths::expand("~/.vibe"))
}
pub fn default_vibe_pool_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SEIMEI_VIBE_POOL")
        && !dir.is_empty()
    {
        return PathBuf::from(crate::paths::expand(&dir));
    }
    if let Ok(data) = std::env::var("XDG_DATA_HOME")
        && !data.is_empty()
    {
        return PathBuf::from(crate::paths::expand(&data)).join("seimei/vibe-accounts");
    }
    PathBuf::from(crate::paths::expand("~/.local/share/seimei/vibe-accounts"))
}
pub fn vibe_roots(vibe_home: &Path, pool_dir: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if !vibe_home.as_os_str().is_empty() && vibe_home.is_dir() {
        roots.push(vibe_home.to_path_buf());
    }
    if !pool_dir.as_os_str().is_empty()
        && let Ok(rd) = std::fs::read_dir(pool_dir)
    {
        let mut extras: Vec<PathBuf> =
            rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p.join("logs/session").is_dir()).collect();
        extras.sort();
        for p in extras {
            if !roots.contains(&p) {
                roots.push(p);
            }
        }
    }
    roots
}
pub fn default_vibe_roots() -> Vec<PathBuf> {
    vibe_roots(&default_vibe_home(), &default_vibe_pool_dir())
}
fn collect_vibe(root: &Path) -> Vec<(PathBuf, String)> {
    let mut paths = vec![];
    let unified = root.join("logs/session/unified");
    for e in std::fs::read_dir(&unified).into_iter().flatten().flatten() {
        if !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let sid = e.file_name().to_string_lossy().into_owned();
        let dir = e.path();
        let summary = dir.join("listing-summary.json");
        if summary.is_file() {
            paths.push((summary, sid));
            continue;
        }
        let mut journals: Vec<PathBuf> = std::fs::read_dir(dir.join("journal"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|je| je.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "jsonl"))
            .collect();
        journals.sort();
        for j in journals {
            paths.push((j, sid.clone()));
        }
    }
    paths
}
fn vibe_ms_to_sec(v: &Value) -> f64 {
    match v.as_f64() {
        Some(n) if n > 1e12 => n / 1000.0,
        Some(n) if n > 0.0 => n,
        _ => 0.0,
    }
}
fn parse_vibe_summary(path: &Path, fallback_sid: &str) -> ParsedFile {
    let Ok(file) = std::fs::File::open(path) else {
        return ParsedFile { sid: fallback_sid.to_string(), sessions: HashMap::new(), turns: vec![] };
    };
    let Ok(v) = serde_json::from_reader::<_, Value>(std::io::BufReader::new(file)) else {
        return ParsedFile { sid: fallback_sid.to_string(), sessions: HashMap::new(), turns: vec![] };
    };
    let (entry, sess, meta) = (&v["entry"], &v["entry"]["session"], &v["entry"]["metadata"]);
    let sid = entry["session_id"]
        .as_str()
        .or_else(|| sess["id"].as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_sid)
        .to_string();
    let title = sess["title"].as_str().unwrap_or("").to_string();
    let cwd = meta["cwd"].as_str().or_else(|| meta["origin_cwd"].as_str()).unwrap_or("").to_string();
    let model = meta["active_model"].as_str().unwrap_or("").to_string();
    let effort = meta["reasoning_effort"].as_str().unwrap_or("").to_string();
    let created = vibe_ms_to_sec(&sess["createdAt"]);
    let updated = vibe_ms_to_sec(&sess["updatedAt"]);
    let t = if updated > 0.0 { updated } else { created };
    let tu = &sess["tokenUsage"];
    let in_all = tu["inputTokens"].as_u64().unwrap_or(0);
    let cached = tu["cachedInputTokens"].as_u64().unwrap_or(0);
    let out = tu["outputTokens"].as_u64().unwrap_or(0);
    let mut turns = Vec::new();
    if in_all > 0 || cached > 0 || out > 0 {
        turns.push(CacheTurn {
            t,
            model: model.clone(),
            input: in_all.saturating_sub(cached),
            cache_read: cached,
            cache_write: 0,
            output: out,
            ..CacheTurn::default()
        });
    }
    let mut sessions = HashMap::new();
    sessions.insert(
        sid.clone(),
        SessionInfo {
            title,
            model,
            effort,
            cwd,
            first_ts: if created > 0.0 { created } else { t },
            last_ts: if updated > 0.0 { updated } else { t },
        },
    );
    ParsedFile { sid, sessions, turns }
}
fn parse_vibe_transcript(path: &Path, fallback_sid: &str) -> ParsedFile {
    if path.file_name().and_then(|n| n.to_str()) == Some("listing-summary.json") {
        return parse_vibe_summary(path, fallback_sid);
    }
    let mut sid = fallback_sid.to_string();
    let (mut title, mut model, mut effort, mut cwd) = (String::new(), String::new(), String::new(), String::new());
    let (mut first_ts, mut last_ts) = (0.0f64, 0.0f64);
    if let Some(meta_path) = path.parent().and_then(Path::parent).map(|d| d.join("meta.json"))
        && let Ok(mf) = std::fs::File::open(meta_path)
        && let Ok(m) = serde_json::from_reader::<_, Value>(std::io::BufReader::new(mf))
    {
        if let Some(id) = m["session_id"].as_str().filter(|s| !s.is_empty()) {
            sid = id.to_string();
        }
        if let Some(t) = m["title"].as_str() {
            title = t.to_string();
        }
        if let Some(c) = m["environment"]["working_directory"].as_str().or_else(|| m["origin_directory"].as_str()) {
            cwd = c.to_string();
        }
        if let Some(mo) = m["config"]["active_model"].as_str().or_else(|| m["config"]["model_name"].as_str()) {
            model = mo.to_string();
        }
        if let Some(st) = m["start_time"].as_str().and_then(parse_rfc3339) {
            first_ts = st;
        }
        if let Some(et) = m["end_time"].as_str().and_then(parse_rfc3339) {
            last_ts = et;
        }
    }
    let mut turns: Vec<CacheTurn> = Vec::new();
    let mut cur_t = if last_ts > 0.0 { last_ts } else { first_ts };
    let _ = scan_jsonl(path, 0, &[b"\"action_result\"", b"\"projection_delta\""], |v, _| {
        match v["type"].as_str().unwrap_or("") {
            "projection_delta" => {
                let comp = &v["payload"]["session_api"]["agent_config"]["completion"];
                if let Some(m) = comp["model"].as_str().filter(|s| !s.is_empty()) {
                    model = m.to_string();
                }
                if let Some(e) = comp["reasoning_effort"].as_str().filter(|s| !s.is_empty()) {
                    effort = e.to_string();
                }
                for d in v["payload"]["delta"].as_array().into_iter().flatten() {
                    let s = &d["state"]["session"];
                    if let Some(ti) = s["title"].as_str().filter(|x| !x.is_empty()) {
                        title = ti.to_string();
                    }
                    let u = vibe_ms_to_sec(&s["updatedAt"]);
                    if u > 0.0 {
                        cur_t = u;
                        last_ts = last_ts.max(u);
                        if first_ts == 0.0 {
                            first_ts = u;
                        }
                        if let Some(last) = turns.last_mut()
                            && last.t == 0.0
                        {
                            last.t = u;
                        }
                    }
                    let c = vibe_ms_to_sec(&s["createdAt"]);
                    if c > 0.0 && (first_ts == 0.0 || c < first_ts) {
                        first_ts = c;
                    }
                }
            }
            "action_result" => {
                let u = &v["payload"]["result"]["result"]["usage"];
                if !u.is_object() {
                    return;
                }
                let in_all = u["input_tokens"].as_u64().unwrap_or(0);
                let cached = u["cached_input_tokens"].as_u64().unwrap_or(0);
                let write = u["cache_write_tokens"].as_u64().unwrap_or(0);
                let out = u["output_tokens"].as_u64().unwrap_or(0);
                if in_all == 0 && cached == 0 && write == 0 && out == 0 {
                    return;
                }
                turns.push(CacheTurn {
                    t: cur_t,
                    model: model.clone(),
                    input: in_all.saturating_sub(cached),
                    cache_read: cached,
                    cache_write: write,
                    output: out,
                    ..CacheTurn::default()
                });
            }
            _ => {}
        }
    });
    let mut sessions = HashMap::new();
    if !title.is_empty() || !model.is_empty() || !effort.is_empty() || !cwd.is_empty() || first_ts > 0.0 {
        sessions.insert(sid.clone(), SessionInfo { title, model, effort, cwd, first_ts, last_ts });
    }
    ParsedFile { sid, sessions, turns }
}
pub const DEFAULT_USAGE_CMD_TIMEOUT: Duration = Duration::from_secs(20);
pub const DEFAULT_USAGE_CMD_TTL: Duration = Duration::from_secs(120);
#[derive(Clone, Debug)]
pub struct UsageCommandSpec {
    pub key: String,
    pub label: Option<String>,
    pub argv: Vec<String>,
    pub timeout: Duration,
    pub ttl: Duration,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CommandWindow {
    pub key: String,
    pub name: String,
    pub utilization: f64,
    pub resets_at: Option<f64>,
    pub detail: Option<String>,
    pub group: Option<String>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CommandAccount {
    pub name: String,
    pub detail: Option<String>,
    pub windows: Vec<CommandWindow>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CommandUsage {
    pub label: Option<String>,
    pub windows: Vec<CommandWindow>,
    pub accounts: Vec<CommandAccount>,
}
fn window_key_slug(raw: &str, idx: usize, used: &mut HashSet<String>) -> String {
    let mut slug = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('_') && !slug.is_empty() {
            slug.push('_');
        }
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    if slug.is_empty() {
        slug = format!("window_{idx}");
    }
    let mut candidate = slug.clone();
    let mut n = 2usize;
    while !used.insert(candidate.clone()) {
        candidate = format!("{slug}_{n}");
        n += 1;
    }
    candidate
}
fn clean_opt(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
fn resets_at(v: &Value) -> Result<Option<f64>, String> {
    let num = |f: f64| (f.is_finite() && f > 0.0).then_some(if f > 1e12 { f / 1000.0 } else { f });
    match v {
        Value::Null => Ok(None),
        Value::Number(n) => n.as_f64().map(num).ok_or_else(|| "resets_at must be a finite number".into()),
        Value::String(s) if s.trim().is_empty() => Ok(None),
        Value::String(s) => {
            let t = s.trim();
            parse_rfc3339(t)
                .map(Some)
                .or_else(|| t.parse::<f64>().ok().map(num))
                .ok_or_else(|| format!("invalid resets_at timestamp {t:?}"))
        }
        _ => Err("resets_at must be an RFC3339 string or unix timestamp".into()),
    }
}
fn convert_windows(raw: Option<&Vec<Value>>, ctx: &str) -> Result<Vec<CommandWindow>, String> {
    let mut used = HashSet::new();
    raw.into_iter()
        .flatten()
        .enumerate()
        .map(|(idx, w)| {
            let name = w["name"].as_str().map(str::trim).unwrap_or("");
            if name.is_empty() {
                return Err(format!("{ctx}[{idx}].name must be a non-empty string"));
            }
            let Some(pct) = w["pct"].as_f64().filter(|p| p.is_finite()) else {
                return Err(format!("{ctx}[{idx}].pct must be a finite number (0-100)"));
            };
            let text = |k: &str| w[k].as_str().map(String::from);
            Ok(CommandWindow {
                key: window_key_slug(name, idx, &mut used),
                name: name.to_string(),
                utilization: (pct / 100.0).clamp(0.0, 1.0),
                resets_at: resets_at(&w["resets_at"])?,
                detail: clean_opt(text("detail")),
                group: clean_opt(text("group")),
            })
        })
        .collect()
}
pub fn parse_command_usage(raw: &str) -> Result<CommandUsage, String> {
    let doc: Value = serde_json::from_str(raw.trim()).map_err(|e| format!("invalid JSON: {e}"))?;
    if let Some(err) = doc["error"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Err(err.to_string());
    }
    let windows = convert_windows(doc["windows"].as_array(), "windows")?;
    let mut accounts = Vec::new();
    for (idx, a) in doc["accounts"].as_array().into_iter().flatten().enumerate() {
        let name = a["name"].as_str().map(str::trim).unwrap_or("");
        if name.is_empty() {
            return Err(format!("accounts[{idx}].name must be a non-empty string"));
        }
        let awins = convert_windows(a["windows"].as_array(), &format!("accounts[{idx}].windows"))?;
        accounts.push(CommandAccount {
            name: name.to_string(),
            detail: clean_opt(a["detail"].as_str().map(String::from)),
            windows: awins,
        });
    }
    if windows.is_empty() && accounts.is_empty() {
        return Err("payload must include at least one window or account".into());
    }
    Ok(CommandUsage { label: clean_opt(doc["label"].as_str().map(String::from)), windows, accounts })
}
pub struct CommandUsageRunner {
    pub spec: UsageCommandSpec,
    last_fetch: tokio::sync::Mutex<f64>,
}
impl CommandUsageRunner {
    pub fn new(spec: UsageCommandSpec) -> Self {
        CommandUsageRunner { spec, last_fetch: tokio::sync::Mutex::new(0.0) }
    }
    pub async fn fetch_if_due(&self, force: bool) -> Result<Option<CommandUsage>, String> {
        let mut last = self.last_fetch.lock().await;
        let elapsed = now() - *last;
        if !force && *last > 0.0 && elapsed < self.spec.ttl.as_secs_f64() {
            return Ok(None);
        }
        if force && *last > 0.0 && elapsed < 2.0 {
            return Ok(None);
        }
        let res = run_usage_command(&self.spec.argv, self.spec.timeout).await;
        *last = now();
        res.map(Some)
    }
}
async fn run_usage_command(argv: &[String], timeout: Duration) -> Result<CommandUsage, String> {
    let Some((prog, args)) = argv.split_first() else { return Err("usage_command is empty".into()) };
    let mut cmd = tokio::process::Command::new(prog);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| format!("usage_command timed out after {}s", timeout.as_secs()))?
        .map_err(|e| format!("could not run usage_command {prog:?}: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let detail = if stderr.is_empty() { format!("exit {}", out.status) } else { stderr };
        return Err(format!("usage_command failed: {detail}"));
    }
    parse_command_usage(&String::from_utf8_lossy(&out.stdout))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_and_command_parse() {
        let base = std::env::temp_dir().join(format!("seimei-uc-{}", crate::util::uuid4()));
        let (root, cache_path) = (base.join("agy"), base.join("cache.json"));
        let tr = root.join("brain/s1/.system_generated/logs/transcript.jsonl");
        std::fs::create_dir_all(tr.parent().unwrap()).unwrap();
        let ts = chrono::Utc::now().to_rfc3339();
        let step = |out: u64| {
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high", "created_at": ts, "input_tokens": 100, "cache_read_tokens": 500, "output_tokens": out}).to_string()
        };
        std::fs::write(&tr, format!("{}\n{}\n", step(20), step(50))).unwrap();
        let day = crate::cost::day_start(crate::util::now());
        let mut c = HarnessCache::agy(cache_path.clone());
        let r = c.rollup(&root, day, day);
        assert_eq!(
            (r.sessions_day[0].spend.calls, r.sessions_day[0].spend.output, r.sessions_day[0].spend.cache_read),
            (1, 50, 500)
        );
        let cmd = parse_command_usage(r#"{"label":"Acme","windows":[{"name":"5-hour","pct":12.5,"resets_at":1893456000}],"accounts":[{"name":"primary","windows":[{"name":"Weekly","pct":40}]}]}"#).unwrap();
        assert_eq!(
            (cmd.windows[0].key.as_str(), cmd.windows[0].utilization, cmd.accounts[0].windows[0].key.as_str()),
            ("5_hour", 0.125, "weekly")
        );
        assert!(parse_command_usage(r#"{"error":"nope"}"#).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
    #[test]
    fn vibe_cache_parses_summary_and_journal_fallback_and_roundtrips() {
        let base = std::env::temp_dir().join(format!("seimei-vibe-uc-{}", crate::util::uuid4()));
        let (home, pool_acct, cache_path) = (base.join("vibe"), base.join("pool/acct1"), base.join("vibe-cache.json"));
        let at = crate::util::now();
        let (ms_start, ms_end) = (((at - 180.0) * 1000.0) as u64, ((at - 60.0) * 1000.0) as u64);
        let s1_dir = home.join("logs/session/unified/vs-1");
        std::fs::create_dir_all(&s1_dir).unwrap();
        std::fs::write(
            s1_dir.join("listing-summary.json"),
            json!({
                "entry": {
                    "session_id": "vs-1",
                    "session": {
                        "id": "vs-1",
                        "title": "Audit Build",
                        "createdAt": ms_start,
                        "updatedAt": ms_end,
                        "tokenUsage": {"inputTokens": 200_000, "cachedInputTokens": 180_000, "outputTokens": 4_000}
                    },
                    "metadata": {"cwd": "/tmp/proj", "active_model": "mistral-5-0-flash", "reasoning_effort": "high"}
                }
            })
            .to_string(),
        )
        .unwrap();
        let s2_dir = pool_acct.join("logs/session/unified/vs-2");
        std::fs::create_dir_all(s2_dir.join("journal")).unwrap();
        let j_lines = [
            json!({
                "type": "projection_delta",
                "payload": {
                    "session_api": {"agent_config": {"completion": {"model": "mistral-5-0-nano", "reasoning_effort": "max"}}},
                    "delta": [{"state": {"session": {"title": "Pool Task", "createdAt": ms_start, "updatedAt": ms_end}}}]
                }
            })
            .to_string(),
            json!({
                "type": "action_result",
                "payload": {"result": {"result": {"usage": {"input_tokens": 50_000, "cached_input_tokens": 40_000, "output_tokens": 1_000}}}}
            })
            .to_string(),
            "{truncated".to_string(),
        ];
        std::fs::write(s2_dir.join("journal/0001.jsonl"), j_lines.join("\n") + "\n").unwrap();
        let day = crate::cost::day_start(at);
        let roots = vec![home, pool_acct];
        let mut c = HarnessCache::vibe(cache_path.clone());
        let r = c.rollup_many(&roots, day, at - 7.0 * 86400.0);
        assert_eq!(r.sessions_day.len(), 2);
        let s1 = r.sessions_day.iter().find(|s| s.sid == "vs-1").unwrap();
        assert_eq!(
            (s1.title.as_str(), s1.model.as_str(), s1.effort.as_str(), s1.cwd.as_str()),
            ("Audit Build", "mistral-5-0-flash", "high", "/tmp/proj")
        );
        assert_eq!((s1.spend.input, s1.spend.cache_read, s1.spend.output), (20_000, 180_000, 4_000));
        assert!(s1.spend.usd > 0.0);
        let s2 = r.sessions_day.iter().find(|s| s.sid == "vs-2").unwrap();
        assert_eq!(
            (s2.title.as_str(), s2.model.as_str(), s2.effort.as_str()),
            ("Pool Task", "mistral-5-0-nano", "max")
        );
        assert_eq!((s2.spend.input, s2.spend.cache_read, s2.spend.output), (10_000, 40_000, 1_000));
        let mut c2 = HarnessCache::vibe(cache_path);
        let r2 = c2.rollup_many(&roots, day, at - 7.0 * 86400.0);
        assert_eq!(r2.sessions_day.len(), 2);
        let _ = std::fs::remove_dir_all(&base);
    }
}

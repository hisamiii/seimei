//! Persistent disk caches for agent transcript token, cost and cache telemetry across all harnesses.
//! Keyed by (inode, length, mtime) so unchanged transcripts skip re-parsing across restarts and date boundaries.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::agy::{PlannerEvent, parse_planner_line};
use crate::cost::{
    CacheAgg, CacheTurn, EXTRA_PRICES_CHECKED, Spend, build_hourly_cache_with_prev, fold_turns_with_prev, is_priced,
};
use crate::util::{has_bytes, now, parse_rfc3339, write_json_compact};

const CACHE_VERSION: u32 = 6;
pub(crate) const RETAIN_RAW: f64 = 86400.0;
pub(crate) const RETAIN_BUCKETS: f64 = 14.0 * 86400.0;
/// Age out folded message-id hashes after 60 days (and cap per-entry) so `folded_ids` never grows unbounded.
pub(crate) const RETAIN_FOLDED: f64 = 60.0 * 86400.0;
const MAX_FOLDED_IDS: usize = 4096;
pub(crate) const BUCKET_SECS: i64 = 3600;
pub(crate) const IDLE_EVICT: Duration = Duration::from_secs(120);
/// Minimum interval between disk writes of a transcript cache file (dirty data also flushes on idle eviction and Drop).
const SAVE_COOLDOWN: Duration = Duration::from_secs(60);
/// Minimum interval between filesystem walks in `HarnessCache::sync_root`.
const HARNESS_RESCAN: Duration = Duration::from_secs(10);

/// One session's aggregated spend and metadata over a queried period.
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

/// Per-session metadata extracted from one transcript file.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct SessionInfo {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(default)]
    pub first_ts: f64,
    #[serde(default)]
    pub last_ts: f64,
}

impl SessionInfo {
    fn note_ts(&mut self, t: f64) {
        if t > 0.0 {
            self.first_ts = if self.first_ts == 0.0 { t } else { self.first_ts.min(t) };
            self.last_ts = self.last_ts.max(t);
        }
    }

    fn merge(&mut self, other: &SessionInfo) {
        for (dst, src) in [(&mut self.title, &other.title), (&mut self.model, &other.model), (&mut self.effort, &other.effort)] {
            if !src.is_empty() {
                *dst = src.clone();
            }
        }
        if self.cwd.is_empty() && !other.cwd.is_empty() {
            self.cwd = other.cwd.clone();
        }
        self.note_ts(other.first_ts);
        self.note_ts(other.last_ts);
    }
}

/// Parsed output of one transcript file ready to be folded into the 3-tier cache.
pub(crate) struct ParsedFile {
    pub sid: String,
    pub sessions: HashMap<String, SessionInfo>,
    pub turns: Vec<CacheTurn>,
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
        let (mut usd, mut messages) = (0.0, 0u64);
        let (mut map, mut unpriced) = (Map::new(), Vec::new());
        for (model, s) in models {
            usd += s.usd;
            messages += s.calls;
            if !is_priced(model) {
                unpriced.push(model.clone());
            }
            map.insert(
                model.clone(),
                json!({
                    "usd": round(s.usd), "messages": s.calls, "input": s.input,
                    "cache_write": s.cache_write, "cache_read": s.cache_read, "output": s.output,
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

fn hash_id(id: &str) -> u64 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

fn merge_cache_buckets(target: &mut Vec<(i64, CacheAgg)>, added: Vec<(i64, CacheAgg)>) {
    for (hour, agg) in added {
        if let Some((_, existing)) = target.iter_mut().find(|(h, _)| *h == hour) {
            existing.merge(&agg);
        } else {
            target.push((hour, agg));
        }
    }
    target.sort_by_key(|(h, _)| *h);
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Entry {
    sid: String,
    ino: u64,
    len: u64,
    mtime: i64,
    #[serde(default)]
    mtime_nsec: i64,
    #[serde(default)]
    first_ts: f64,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    sessions: HashMap<String, SessionInfo>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    older_by_model: HashMap<String, Spend>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    older_by_session: HashMap<String, Spend>,
    /// Hourly spend buckets in `[cutoff_buckets, cutoff_raw)`: `(hour, sid_or_empty, model_key, spend)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) hourly: Vec<(i64, String, String, Spend)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hourly_cache: Vec<(i64, CacheAgg)>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    prev_before_recent: HashMap<String, CacheTurn>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) recent_turns: Vec<CacheTurn>,
    /// Folded message-id hashes with their hourly bucket timestamp so entries age out past `RETAIN_BUCKETS`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) folded_ids: Vec<(i64, u64)>,
    /// Last parsed byte offset and Codex cumulative token watermark for incremental tail parsing.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    byte_offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codex_prev: Option<(u64, [u64; 4])>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    codex_model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    codex_effort: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    codex_cwd: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    codex_compacted: bool,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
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

    fn from_parsed(
        parsed: ParsedFile,
        sig: FileSig,
        cutoff_raw: f64,
        cutoff_buckets: f64,
        explicit_ttl: bool,
        dedupe: bool,
    ) -> Entry {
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
        entry.evict(cutoff_raw, cutoff_buckets, explicit_ttl, dedupe);
        entry
    }

    fn evict(&mut self, cutoff_raw: f64, cutoff_buckets: f64, explicit_ttl: bool, dedupe: bool) -> bool {
        let mut changed = false;
        let mut evicted_by_sid: HashMap<String, Vec<CacheTurn>> = HashMap::new();
        let mut kept_recent = Vec::with_capacity(self.recent_turns.len());
        let mut hourly_added: HashMap<(i64, String, String), Spend> = HashMap::new();

        for turn in self.recent_turns.drain(..) {
            if turn.t < cutoff_raw {
                changed = true;
                if dedupe && !turn.msg_id.is_empty() && turn.t >= cutoff_buckets - (RETAIN_FOLDED - RETAIN_BUCKETS) {
                    let hour = (turn.t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
                    self.folded_ids.push((hour, hash_id(&turn.msg_id)));
                }
                let (usd, mkey, tok) = turn.spend_cost();
                if turn.t >= cutoff_buckets {
                    let hour = (turn.t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
                    hourly_added.entry((hour, turn.sid.clone(), mkey)).or_default().add(usd, &tok);
                } else {
                    self.older_by_model.entry(mkey).or_default().add(usd, &tok);
                    self.older_by_session.entry(turn.sid.clone()).or_default().add(usd, &tok);
                }
                evicted_by_sid.entry(turn.sid.clone()).or_default().push(turn);
            } else {
                kept_recent.push(turn);
            }
        }
        self.recent_turns = kept_recent;

        for ((h, s, m), sp) in hourly_added {
            if let Some(b) = self.hourly.iter_mut().find(|b| b.0 == h && b.1 == s && b.2 == m) {
                b.3.merge(&sp);
            } else {
                self.hourly.push((h, s, m, sp));
            }
        }
        for (skey, turns) in evicted_by_sid {
            let buckets = build_hourly_cache_with_prev(
                self.prev_before_recent.get(&skey),
                &turns,
                cutoff_buckets,
                cutoff_raw,
                explicit_ttl,
            );
            merge_cache_buckets(&mut self.hourly_cache, buckets);
            if let Some(last) = turns.into_iter().last() {
                self.prev_before_recent.insert(skey, last);
            }
        }

        let mut kept_hourly = Vec::with_capacity(self.hourly.len());
        for (h, s, m, sp) in self.hourly.drain(..) {
            if (h as f64) < cutoff_buckets {
                changed = true;
                self.older_by_model.entry(m).or_default().merge(&sp);
                self.older_by_session.entry(s).or_default().merge(&sp);
            } else {
                kept_hourly.push((h, s, m, sp));
            }
        }
        kept_hourly.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        self.hourly = kept_hourly;

        let before_cb = self.hourly_cache.len();
        self.hourly_cache.retain(|(h, _)| (*h as f64) >= cutoff_buckets);
        let cutoff_folded = cutoff_buckets - (RETAIN_FOLDED - RETAIN_BUCKETS);
        let before_fi = self.folded_ids.len();
        self.folded_ids.retain(|(h, _)| (*h as f64) >= cutoff_folded);
        if self.folded_ids.len() > MAX_FOLDED_IDS {
            let drop = self.folded_ids.len() - MAX_FOLDED_IDS;
            self.folded_ids.drain(..drop);
        }
        changed || self.hourly_cache.len() != before_cb || self.folded_ids.len() != before_fi
    }

    fn add_models_since(&self, start: f64, out: &mut HashMap<String, Spend>) {
        if start <= 0.0 {
            for (m, s) in &self.older_by_model {
                out.entry(m.clone()).or_default().merge(s);
            }
        }
        for (hour, _, m, s) in &self.hourly {
            if (*hour as f64) >= start {
                out.entry(m.clone()).or_default().merge(s);
            }
        }
        for turn in &self.recent_turns {
            if turn.t >= start {
                let (usd, mkey, tok) = turn.spend_cost();
                out.entry(mkey).or_default().add(usd, &tok);
            }
        }
    }

    fn add_sessions_in(&self, start: f64, end: f64, out: &mut HashMap<String, Spend>) {
        if start <= 0.0 && end.is_infinite() && end.is_sign_positive() {
            for (skey, sp) in &self.older_by_session {
                out.entry(self.resolve_sid(skey).to_string()).or_default().merge(sp);
            }
        }
        for (hour, skey, _, sp) in &self.hourly {
            let t = *hour as f64;
            if start <= t && t < end {
                out.entry(self.resolve_sid(skey).to_string()).or_default().merge(sp);
            }
        }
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

#[derive(Serialize)]
struct CacheFileRef<'a> {
    version: u32,
    files: &'a HashMap<PathBuf, Entry>,
}

fn load_cache(path: &Path) -> Option<CacheFile> {
    let cache: CacheFile = serde_json::from_reader(BufReader::new(File::open(path).ok()?)).ok()?;
    (cache.version == CACHE_VERSION).then_some(cache)
}

fn save_cache(path: &Path, files: &HashMap<PathBuf, Entry>) -> bool {
    write_json_compact(path, &CacheFileRef { version: CACHE_VERSION, files }).is_ok()
}

#[cfg(test)]
pub(crate) fn has_valid_cache(path: &Path) -> bool {
    load_cache(path).is_some()
}

pub(crate) type FileSig = (u64, u64, i64, i64);
pub(crate) type ParseFileFn = fn(&Path, &str) -> ParsedFile;

/// Shared lazy 3-tier disk cache keyed by transcript path and `(ino, len, mtime, mtime_nsec)`.
pub(crate) struct TranscriptCache {
    path: Option<PathBuf>,
    explicit_ttl: bool,
    dedupe: bool,
    pub(crate) files: Option<HashMap<PathBuf, Entry>>,
    pub(crate) last_used: Option<Instant>,
    pub(crate) last_save: Option<Instant>,
    pub(crate) dirty: bool,
    #[cfg(test)]
    scans: usize,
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
        TranscriptCache {
            path,
            explicit_ttl,
            dedupe,
            files: None,
            last_used: None,
            last_save: None,
            dirty: false,
            #[cfg(test)]
            scans: 0,
        }
    }

    fn ensure_loaded(&mut self) -> &mut HashMap<PathBuf, Entry> {
        self.last_used = Some(Instant::now());
        if self.files.is_none() {
            let loaded = self.path.as_deref().and_then(load_cache).map(|c| c.files).unwrap_or_default();
            self.files = Some(loaded);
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
        self.sync_with(paths, parse, None);
    }

    fn sync_with(
        &mut self,
        paths: Vec<(PathBuf, String)>,
        parse: ParseFileFn,
        delta: Option<fn(&Path, &mut Entry) -> bool>,
    ) {
        let at = now();
        let (cutoff_raw, cutoff_buckets) = (at - RETAIN_RAW, at - RETAIN_BUCKETS);
        let (explicit_ttl, dedupe, cache_path) = (self.explicit_ttl, self.dedupe, self.path.clone());

        let mut disk: Vec<(PathBuf, String, FileSig)> = paths
            .into_iter()
            .filter_map(|(path, sid)| {
                let m = std::fs::metadata(&path).ok()?;
                Some((path, sid, crate::util::file_sig(&m)))
            })
            .collect();
        if dedupe {
            disk.sort_by(|a, b| (a.2.2, a.2.3).cmp(&(b.2.2, b.2.3)).then_with(|| a.0.cmp(&b.0)));
        }

        let files = self.ensure_loaded();
        let prev_count = files.len();
        let mut kept: HashMap<PathBuf, Entry> = HashMap::with_capacity(disk.len());
        let mut changed = Vec::new();
        let mut delta_scanned = 0usize;
        for (path, sid, sig) in disk {
            match files.remove(&path) {
                Some(c) if (c.ino, c.len, c.mtime, c.mtime_nsec) == sig => {
                    kept.insert(path, c);
                }
                Some(mut c) if !dedupe && c.ino == sig.0 && sig.1 > c.len && c.byte_offset > 0 && delta.is_some() => {
                    if delta.unwrap()(&path, &mut c) {
                        c.len = sig.1;
                        c.mtime = sig.2;
                        c.mtime_nsec = sig.3;
                        c.evict(cutoff_raw, cutoff_buckets, explicit_ttl, dedupe);
                        kept.insert(path, c);
                        delta_scanned += 1;
                    } else {
                        changed.push((path, sid, sig));
                    }
                }
                _ => changed.push((path, sid, sig)),
            }
        }
        let mut dirty = !files.is_empty() || !changed.is_empty() || delta_scanned > 0 || kept.len() != prev_count;
        let scanned = changed.len() + delta_scanned;

        let (mut seen_folded, mut live_best) = (HashSet::new(), HashMap::new());
        if dedupe && !changed.is_empty() {
            for (p, e) in &kept {
                seen_folded.extend(e.folded_ids.iter().map(|(_, h)| *h));
                for t in &e.recent_turns {
                    if !t.msg_id.is_empty() {
                        live_best.insert(t.msg_id.clone(), (p.clone(), t.output));
                    }
                }
            }
        }

        for (path, sid, sig) in changed {
            let mut parsed = parse(&path, &sid);
            if dedupe {
                parsed.turns.retain(|turn| {
                    if turn.msg_id.is_empty() {
                        return true;
                    }
                    let h = hash_id(&turn.msg_id);
                    if seen_folded.contains(&h) {
                        return false;
                    }
                    if turn.t < cutoff_raw {
                        if live_best.contains_key(&turn.msg_id) {
                            return false;
                        }
                        seen_folded.insert(h);
                        return true;
                    }
                    if let Some((prev_path, prev_out)) = live_best.get(&turn.msg_id) {
                        if *prev_out >= turn.output {
                            return false;
                        }
                        if let Some(pe) = kept.get_mut(&prev_path.clone()) {
                            pe.recent_turns.retain(|t| t.msg_id != turn.msg_id);
                        }
                    }
                    live_best.insert(turn.msg_id.clone(), (path.clone(), turn.output));
                    true
                });
            }
            let mut entry = Entry::from_parsed(parsed, sig, cutoff_raw, cutoff_buckets, explicit_ttl, dedupe);
            if delta.is_some() {
                // Capture incremental Codex cursor watermark when performing a full parse.
                seed_codex_cursor(&path, &mut entry);
            }
            kept.insert(path, entry);
        }

        for entry in kept.values_mut() {
            if entry.evict(cutoff_raw, cutoff_buckets, explicit_ttl, dedupe) {
                dirty = true;
            }
        }
        *files = kept;

        if dirty || self.dirty {
            let save_due = self.last_save.is_none_or(|t| t.elapsed() >= SAVE_COOLDOWN);
            if save_due && let Some(p) = cache_path.as_deref() {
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
        #[cfg(test)]
        {
            self.scans += scanned;
        }
        let _ = scanned;
    }

    pub(crate) fn sessions_in(&mut self, start: f64, end: f64) -> HashMap<String, Spend> {
        let files = self.ensure_loaded();
        let mut out = HashMap::new();
        for entry in files.values() {
            entry.add_sessions_in(start, end, &mut out);
        }
        out
    }

    pub(crate) fn session_info(&mut self, sid: &str) -> Option<SessionInfo> {
        let files = self.ensure_loaded();
        let mut out: Option<SessionInfo> = None;
        for info in files.values().filter_map(|e| e.sessions.get(sid)) {
            match &mut out {
                Some(acc) => acc.merge(info),
                None => out = Some(info.clone()),
            }
        }
        out
    }

    pub(crate) fn rollup(&mut self, day: f64, week: f64) -> HarnessRollup {
        let explicit_ttl = self.explicit_ttl;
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
        out.cache_day = cache_since_files(files, day, explicit_ttl);
        out.cache_week = cache_since_files(files, week, explicit_ttl);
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

    #[cfg(test)]
    pub(crate) fn force_evict_and_save(&mut self, cutoff_raw: f64, cutoff_buckets: f64) {
        let (exp, ded, path) = (self.explicit_ttl, self.dedupe, self.path.clone());
        if let Some(files) = self.files.as_mut() {
            for e in files.values_mut() {
                e.evict(cutoff_raw, cutoff_buckets, exp, ded);
            }
            if let Some(ref p) = path {
                save_cache(p, files);
            }
        }
    }
}

fn cache_since_files(files: &HashMap<PathBuf, Entry>, start: f64, explicit_ttl: bool) -> CacheAgg {
    let mut agg = CacheAgg::default();
    let mut by_sid: HashMap<&str, (Option<&CacheTurn>, Vec<&CacheTurn>, usize)> = HashMap::new();
    for entry in files.values() {
        for (hour, b) in &entry.hourly_cache {
            if (*hour as f64) >= start {
                agg.merge(b);
            }
        }
        for (skey, prev) in &entry.prev_before_recent {
            let slot = by_sid.entry(entry.resolve_sid(skey)).or_insert((None, Vec::new(), 0));
            if slot.0.is_none_or(|old| prev.t > old.t) {
                slot.0 = Some(prev);
            }
        }
        let mut touched = HashSet::new();
        for turn in &entry.recent_turns {
            let sid = entry.resolve_sid(&turn.sid);
            let slot = by_sid.entry(sid).or_insert((None, Vec::new(), 0));
            if touched.insert(sid) {
                slot.2 += 1;
            }
            slot.1.push(turn);
        }
    }
    for (_, (seed, mut refs, sources)) in by_sid {
        if refs.is_empty() {
            continue;
        }
        if sources > 1 {
            refs.sort_by(|a, b| a.t.total_cmp(&b.t));
        }
        let turns: Vec<CacheTurn> = refs.into_iter().cloned().collect();
        fold_turns_with_prev(seed, &turns, start, explicit_ttl, &mut agg);
    }
    agg
}

/// Recursively collect every `.jsonl` file under `dir` with its filename stem as fallback session id.
pub(crate) fn collect_jsonl(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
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

/// Persistent per-transcript cache for one non-default harness (Antigravity or Codex).
pub struct HarnessCache {
    inner: TranscriptCache,
    collect: fn(&Path) -> Vec<(PathBuf, String)>,
    parse: ParseFileFn,
    delta: Option<fn(&Path, &mut Entry) -> bool>,
    last_sync: Option<Instant>,
    last_root: Option<PathBuf>,
    rescan: Duration,
}

impl HarnessCache {
    pub fn agy(path: PathBuf) -> HarnessCache {
        HarnessCache {
            inner: TranscriptCache::open(Some(path), false, false),
            collect: collect_agy,
            parse: parse_agy_transcript,
            delta: None,
            last_sync: None,
            last_root: None,
            rescan: HARNESS_RESCAN,
        }
    }

    pub fn codex(path: PathBuf) -> HarnessCache {
        HarnessCache {
            inner: TranscriptCache::open(Some(path), false, false),
            collect: collect_codex,
            parse: parse_codex_transcript,
            delta: Some(parse_codex_delta),
            last_sync: None,
            last_root: None,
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
        self.inner.sync_with((self.collect)(root), self.parse, self.delta);
        self.last_sync = Some(Instant::now());
        self.last_root = Some(root.to_path_buf());
    }

    pub fn rollup(&mut self, root: &Path, day: f64, week: f64) -> HarnessRollup {
        self.sync_root(root);
        self.inner.rollup(day, week)
    }

    pub fn all_sessions(&mut self, root: &Path) -> HashMap<String, Spend> {
        self.sync_root(root);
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
    let Ok(file) = File::open(path) else {
        return ParsedFile { sid: sid.to_string(), sessions: HashMap::new(), turns: vec![] };
    };
    let (mut reader, mut buf) = (BufReader::new(file), Vec::new());
    let (mut steps, mut checkpoints, mut i) = (BTreeMap::new(), Vec::new(), 0u64);
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf).unwrap_or(0) == 0 {
            break;
        }
        let idx = i;
        i += 1;
        match parse_planner_line(&buf) {
            Some(PlannerEvent::Checkpoint { step_index: Some(si) }) => checkpoints.push(si),
            Some(PlannerEvent::Response { step_index, model, created_at, input, output, cache_read }) => {
                let t = parse_rfc3339(&created_at).unwrap_or(0.0);
                steps.insert(
                    step_index.unwrap_or(u64::MAX - idx),
                    CacheTurn { t, model, input, cache_read, output, ..CacheTurn::default() },
                );
            }
            _ => {}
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
    let effort = turns.iter().rev().find(|t| !t.model.is_empty()).map(|t| agy_effort_from_model(&t.model)).unwrap_or_default();
    let mut sessions = HashMap::new();
    if !effort.is_empty() {
        sessions.insert(sid.to_string(), SessionInfo { effort, ..SessionInfo::default() });
    }
    ParsedFile { sid: sid.to_string(), sessions, turns }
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

fn codex_tok4(v: &Value) -> [u64; 4] {
    [
        v["input_tokens"].as_u64().unwrap_or(0),
        v["cached_input_tokens"].as_u64().unwrap_or(0),
        v["cache_write_input_tokens"].as_u64().unwrap_or(0),
        v["output_tokens"].as_u64().unwrap_or(0),
    ]
}

#[derive(Default)]
struct CodexCursor {
    sid: String,
    model: String,
    effort: String,
    cwd: String,
    prev_tot: Option<(u64, [u64; 4])>,
    compacted: bool,
}

fn parse_codex_from(path: &Path, start_offset: u64, st: &mut CodexCursor) -> Option<(Vec<CacheTurn>, u64)> {
    let mut file = File::open(path).ok()?;
    if start_offset > 0 && file.seek(SeekFrom::Start(start_offset)).is_err() {
        return None;
    }
    let (mut reader, mut buf) = (BufReader::new(file), Vec::new());
    let mut offset = start_offset;
    let mut turns = Vec::new();

    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).unwrap_or(0);
        if n == 0 || !buf.ends_with(b"\n") {
            break;
        }
        offset += n as u64;
        if ![b"\"token_count\"".as_slice(), b"\"turn_context\"", b"\"session_meta\"", b"\"compacted\"", b"\"context_compacted\""]
            .into_iter()
            .any(|needle| has_bytes(&buf, needle))
        {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(buf.trim_ascii()) else { continue };
        let p = &v["payload"];
        let non_empty = |k: &str| p[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        match v["type"].as_str().unwrap_or("") {
            "session_meta" => {
                if let Some(id) = non_empty("id").or_else(|| non_empty("session_id")) {
                    st.sid = id;
                }
                if let Some(c) = non_empty("cwd") {
                    st.cwd = c;
                }
            }
            "turn_context" => {
                if let Some(m) = non_empty("model") {
                    st.model = m;
                }
                if let Some(e) = non_empty("effort") {
                    st.effort = e;
                }
                if let Some(c) = non_empty("cwd") {
                    st.cwd = c;
                }
            }
            "compacted" => st.compacted = true,
            "event_msg" => match p["type"].as_str().unwrap_or("") {
                "context_compacted" => st.compacted = true,
                "token_count" => {
                    let (tot, last) = (&p["info"]["total_token_usage"], &p["info"]["last_token_usage"]);
                    let [d_in_all, d_cached, d_write, d_out] = if tot.is_object() {
                        let t_total = tot["total_tokens"].as_u64().unwrap_or(0);
                        let cur = codex_tok4(tot);
                        let delta = match st.prev_tot {
                            Some((pt, _)) if t_total <= pt => continue,
                            Some((_, prev)) => std::array::from_fn(|i| cur[i].saturating_sub(prev[i])),
                            None => cur,
                        };
                        st.prev_tot = Some((t_total, cur));
                        delta
                    } else if last.is_object() {
                        codex_tok4(last)
                    } else {
                        continue;
                    };
                    if d_in_all == 0 && d_cached == 0 && d_write == 0 && d_out == 0 {
                        continue;
                    }
                    // Codex `input_tokens` includes `cached_input_tokens`.
                    let t = v["timestamp"].as_str().and_then(parse_rfc3339).unwrap_or(0.0);
                    turns.push(CacheTurn {
                        t,
                        model: st.model.clone(),
                        input: d_in_all.saturating_sub(d_cached),
                        cache_read: d_cached,
                        cache_write: d_write,
                        output: d_out,
                        compacted: std::mem::take(&mut st.compacted),
                        ..CacheTurn::default()
                    });
                }
                _ => {}
            },
            _ => {}
        }
    }
    Some((turns, offset))
}

fn seed_codex_cursor(path: &Path, entry: &mut Entry) {
    let mut st = CodexCursor { sid: entry.sid.clone(), ..CodexCursor::default() };
    if let Some((_, offset)) = parse_codex_from(path, 0, &mut st) {
        entry.byte_offset = offset;
        entry.codex_prev = st.prev_tot;
        entry.codex_model = st.model;
        entry.codex_effort = st.effort;
        entry.codex_cwd = st.cwd;
        entry.codex_compacted = st.compacted;
    }
}

fn parse_codex_delta(path: &Path, entry: &mut Entry) -> bool {
    let mut st = CodexCursor {
        sid: std::mem::take(&mut entry.sid),
        model: std::mem::take(&mut entry.codex_model),
        effort: std::mem::take(&mut entry.codex_effort),
        cwd: std::mem::take(&mut entry.codex_cwd),
        prev_tot: entry.codex_prev,
        compacted: entry.codex_compacted,
    };
    let parsed = parse_codex_from(path, entry.byte_offset, &mut st);
    entry.sid = st.sid;
    entry.codex_model = st.model;
    entry.codex_effort = st.effort;
    entry.codex_cwd = st.cwd;
    entry.codex_prev = st.prev_tot;
    entry.codex_compacted = st.compacted;
    let Some((turns, new_offset)) = parsed else {
        return false;
    };
    entry.byte_offset = new_offset;
    if !entry.codex_model.is_empty() || !entry.codex_effort.is_empty() || !entry.codex_cwd.is_empty() {
        let info = entry.sessions.entry(entry.sid.clone()).or_default();
        if !entry.codex_model.is_empty() {
            info.model = entry.codex_model.clone();
        }
        if !entry.codex_effort.is_empty() {
            info.effort = entry.codex_effort.clone();
        }
        if !entry.codex_cwd.is_empty() {
            info.cwd = entry.codex_cwd.clone();
        }
    }
    entry.append_turns(turns);
    true
}

fn parse_codex_transcript(path: &Path, fallback_sid: &str) -> ParsedFile {
    let mut st = CodexCursor { sid: fallback_sid.to_string(), ..CodexCursor::default() };
    let turns = parse_codex_from(path, 0, &mut st).map(|(t, _)| t).unwrap_or_default();
    let mut sessions = HashMap::new();
    if !st.effort.is_empty() || !st.cwd.is_empty() || !st.model.is_empty() {
        sessions.insert(
            st.sid.clone(),
            SessionInfo { model: st.model, effort: st.effort, cwd: st.cwd, ..SessionInfo::default() },
        );
    }
    ParsedFile { sid: st.sid, sessions, turns }
}

/// Default timeout for external `usage_command` hooks.
pub const DEFAULT_USAGE_CMD_TIMEOUT: Duration = Duration::from_secs(20);
/// Default TTL cache window for external `usage_command` hooks.
pub const DEFAULT_USAGE_CMD_TTL: Duration = Duration::from_secs(120);

/// Configuration for one external `usage_command` hook (from `[agents.<name>]` or `[usage.custom.<name>]`).
#[derive(Clone, Debug)]
pub struct UsageCommandSpec {
    pub key: String,
    pub label: Option<String>,
    pub argv: Vec<String>,
    pub timeout: Duration,
    pub ttl: Duration,
}

/// Normalized window parsed from an external `usage_command` JSON payload.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandWindow {
    pub key: String,
    pub name: String,
    pub utilization: f64,
    pub resets_at: Option<f64>,
    pub detail: Option<String>,
    pub group: Option<String>,
}

/// Optional per-account breakdown returned by an external `usage_command` script.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandAccount {
    pub name: String,
    pub detail: Option<String>,
    pub windows: Vec<CommandWindow>,
}

/// Normalized result from executing an external `usage_command` hook.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandUsage {
    pub label: Option<String>,
    pub windows: Vec<CommandWindow>,
    pub accounts: Vec<CommandAccount>,
}

fn window_key_slug(raw: &str, idx: usize, used: &mut HashSet<String>) -> String {
    let mut slug = String::new();
    let mut prev_us = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_us = false;
        } else if !prev_us && !slug.is_empty() {
            slug.push('_');
            prev_us = true;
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

fn parse_resets_at(v: &Value) -> Result<Option<f64>, String> {
    match v {
        Value::Null => Ok(None),
        Value::Number(n) => {
            let f = n.as_f64().ok_or_else(|| "resets_at must be a finite number".to_string())?;
            if !f.is_finite() || f <= 0.0 {
                return Ok(None);
            }
            // Accept both Unix seconds and milliseconds.
            Ok(Some(if f > 1e12 { f / 1000.0 } else { f }))
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if let Some(ts) = parse_rfc3339(trimmed) {
                return Ok(Some(ts));
            }
            if let Ok(num) = trimmed.parse::<f64>()
                && num.is_finite()
                && num > 0.0
            {
                return Ok(Some(if num > 1e12 { num / 1000.0 } else { num }));
            }
            Err(format!("invalid resets_at timestamp {trimmed:?}"))
        }
        _ => Err("resets_at must be an RFC3339 string or unix timestamp".into()),
    }
}

fn parse_command_windows(arr: &[Value], ctx: &str) -> Result<Vec<CommandWindow>, String> {
    let mut out = Vec::with_capacity(arr.len());
    let mut used = HashSet::new();
    for (idx, item) in arr.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(format!("{ctx}[{idx}] must be an object"));
        };
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("{ctx}[{idx}].name must be a non-empty string"))?;
        let pct_val = obj
            .get("pct")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("{ctx}[{idx}].pct must be a finite number (0-100)"))?;
        let utilization = (pct_val / 100.0).clamp(0.0, 1.0);
        let resets_at = match obj.get("resets_at") {
            Some(v) => parse_resets_at(v)?,
            None => None,
        };
        let detail = obj
            .get("detail")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let group = obj
            .get("group")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let key = window_key_slug(name, idx, &mut used);
        out.push(CommandWindow { key, name: name.to_string(), utilization, resets_at, detail, group });
    }
    Ok(out)
}

/// Parses the generic JSON payload emitted by an external `usage_command` script.
pub fn parse_command_usage(raw: &str) -> Result<CommandUsage, String> {
    let doc: Value = serde_json::from_str(raw.trim()).map_err(|e| format!("invalid JSON: {e}"))?;
    let Some(obj) = doc.as_object() else {
        return Err("top-level JSON value must be an object".into());
    };
    if let Some(err) = obj.get("error").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        return Err(err.to_string());
    }
    let label = obj
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let windows = match obj.get("windows") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => parse_command_windows(arr, "windows")?,
        Some(_) => return Err("windows must be an array".into()),
    };
    let accounts = match obj.get("accounts") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for (idx, item) in arr.iter().enumerate() {
                let Some(aobj) = item.as_object() else {
                    return Err(format!("accounts[{idx}] must be an object"));
                };
                let name = aobj
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| format!("accounts[{idx}].name must be a non-empty string"))?;
                let detail = aobj
                    .get("detail")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let awins = match aobj.get("windows") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(warr)) => parse_command_windows(warr, &format!("accounts[{idx}].windows"))?,
                    Some(_) => return Err(format!("accounts[{idx}].windows must be an array")),
                };
                out.push(CommandAccount { name: name.to_string(), detail, windows: awins });
            }
            out
        }
        Some(_) => return Err("accounts must be an array".into()),
    };
    if windows.is_empty() && accounts.is_empty() {
        return Err("payload must include at least one window or account".into());
    }
    Ok(CommandUsage { label, windows, accounts })
}

/// Runs one configured external `usage_command` with per-source TTL caching, timeout, and failure isolation.
pub struct CommandUsageRunner {
    pub spec: UsageCommandSpec,
    last_fetch: tokio::sync::Mutex<f64>,
}

impl CommandUsageRunner {
    pub fn new(spec: UsageCommandSpec) -> Self {
        CommandUsageRunner { spec, last_fetch: tokio::sync::Mutex::new(0.0) }
    }

    /// Executes the hook if the TTL has expired (or `force` is true); returns `Ok(None)` when cached.
    pub async fn fetch_if_due(&self, force: bool) -> Result<Option<CommandUsage>, String> {
        let mut last = self.last_fetch.lock().await;
        let ttl_sec = self.spec.ttl.as_secs_f64();
        let elapsed = now() - *last;
        if !force && *last > 0.0 && elapsed < ttl_sec {
            return Ok(None);
        }
        // On forced refresh, keep a small 2s floor so burst clicks never stampede the subprocess.
        if force && *last > 0.0 && elapsed < 2.0 {
            return Ok(None);
        }
        let res = run_usage_command(&self.spec.argv, self.spec.timeout).await;
        *last = now();
        res.map(Some)
    }
}

async fn run_usage_command(argv: &[String], timeout: Duration) -> Result<CommandUsage, String> {
    let Some((prog, args)) = argv.split_first() else {
        return Err("usage_command is empty".into());
    };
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
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_command_usage(&stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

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

        let mut c = HarnessCache::agy(cache_path.clone());
        let r = c.rollup(&root, day, day);
        assert_eq!(r.sessions_day.len(), 1);
        assert_eq!((r.sessions_day[0].spend.calls, r.sessions_day[0].spend.output, r.sessions_day[0].spend.cache_read), (1, 50, 500));
        assert!(r.sessions_day[0].spend.usd > 0.0);
        assert_eq!(c.inner.scans, 1);
        #[cfg(unix)]
        assert_eq!(std::fs::metadata(&cache_path).unwrap().permissions().mode() & 0o777, 0o600);

        // Second call hits in-memory cache without re-scanning.
        let r = c.rollup(&root, day, day);
        assert_eq!(r.sessions_day[0].spend.output, 50);
        assert_eq!(c.inner.scans, 1);

        // Reload from disk (simulated restart): skips scanning unchanged transcript.
        let mut c2 = HarnessCache::agy(cache_path.clone());
        let r = c2.rollup(&root, day, day);
        assert_eq!(r.sessions_day[0].spend.output, 50);
        assert_eq!(c2.inner.scans, 0);

        // Appending a new step invalidates the entry and updates the cache on disk (bypass 10s rescan throttle).
        std::fs::write(&transcript, format!("{}\n{}\n", step(1, 50), step(2, 75))).unwrap();
        c2.rescan = Duration::ZERO;
        let r = c2.rollup(&root, day, day);
        assert_eq!((r.sessions_day[0].spend.calls, r.sessions_day[0].spend.output), (2, 125));
        assert_eq!(c2.inner.scans, 1);

        // Corrupt cache file falls back cleanly to rescanning.
        std::fs::write(&cache_path, "{broken").unwrap();
        let mut c3 = HarnessCache::agy(cache_path.clone());
        let r = c3.rollup(&root, day, day);
        assert_eq!(r.sessions_day[0].spend.output, 125);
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
        let mut cache = HarnessCache::codex(cache_path);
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

    #[test]
    fn harness_rescan_throttle_codex_delta_and_folded_ids_aging() {
        let base = std::env::temp_dir().join(format!("seimei-ucache-perf-{}", crate::util::uuid4()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("codex");
        let cache_path = base.join("state/codex-cache.json");
        let log_path = root.join("sessions/2026/12/rollout-delta.jsonl");
        std::fs::create_dir_all(log_path.parent().unwrap()).unwrap();

        let at = crate::util::now();
        let ts1 = chrono::DateTime::from_timestamp((at - 120.0) as i64, 0).unwrap().to_rfc3339();
        let ts2 = chrono::DateTime::from_timestamp((at - 30.0) as i64, 0).unwrap().to_rfc3339();
        let l1 = [
            json!({"timestamp": ts1, "type": "session_meta", "payload": {"id": "cx-d", "cwd": "/tmp"}}).to_string(),
            json!({"timestamp": ts1, "type": "turn_context", "payload": {"model": "gpt-5.3-codex", "effort": "high"}}).to_string(),
            json!({"timestamp": ts1, "type": "event_msg", "payload": {"type": "token_count", "info": {
                "total_token_usage": {"input_tokens": 10_000, "cached_input_tokens": 0, "cache_write_input_tokens": 0, "output_tokens": 200, "total_tokens": 10_200}
            }}}).to_string(),
        ]
        .join("\n")
            + "\n";
        std::fs::write(&log_path, &l1).unwrap();

        let day = crate::cost::day_start(at);
        let mut cache = HarnessCache::codex(cache_path);
        let r1 = cache.rollup(&root, day, at - 7.0 * 86400.0);
        assert_eq!(r1.sessions_day[0].spend.output, 200);
        assert_eq!(cache.inner.scans, 1);

        // Append a second turn on the same inode; within the 10s rescan window sync_root skips walking disk.
        let l2 = json!({"timestamp": ts2, "type": "event_msg", "payload": {"type": "token_count", "info": {
            "total_token_usage": {"input_tokens": 25_000, "cached_input_tokens": 8_000, "cache_write_input_tokens": 0, "output_tokens": 500, "total_tokens": 25_500}
        }}})
        .to_string()
            + "\n";
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(&log_path).unwrap().write_all(l2.as_bytes()).unwrap();
        let r_throttled = cache.rollup(&root, day, at - 7.0 * 86400.0);
        assert_eq!(r_throttled.sessions_day[0].spend.output, 200);
        assert_eq!(cache.inner.scans, 1);

        // After throttle expires, delta parser reads only the appended bytes and produces exact cumulative totals.
        cache.rescan = Duration::ZERO;
        let r2 = cache.rollup(&root, day, at - 7.0 * 86400.0);
        let s = &r2.sessions_day[0];
        assert_eq!((s.spend.calls, s.spend.input, s.spend.cache_read, s.spend.output), (2, 17_000, 8_000, 500));

        // Verify folded_ids ages out entries older than RETAIN_FOLDED.
        let mut entry = Entry::default();
        let very_old = ((at - RETAIN_FOLDED - 7200.0) as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
        let recent_h = ((at - 2.0 * 86400.0) as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
        entry.folded_ids.push((very_old, 111));
        entry.folded_ids.push((recent_h, 222));
        assert!(entry.evict(at - RETAIN_RAW, at - RETAIN_BUCKETS, false, true));
        assert_eq!(entry.folded_ids, vec![(recent_h, 222)]);

        let _ = std::fs::remove_dir_all(&base);
    }
}

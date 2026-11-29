//! What this server's agent use would cost at pay-as-you-go API prices.
//! Reads every transcript in the harness's folder (seimei, shikigami and the user's own sessions), counts each API message once by its id (resumed sessions repeat messages) and prices it with the harness's table.
//! Other machines on the same account are not included.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::util::now;

pub use crate::workers::harness::{PRICES, PRICES_CHECKED};
use crate::workers::harness::{FAST, LONG};

const US_ONLY: f64 = 1.1;
const WEB_SEARCH: f64 = 10.0 / 1000.0;
const RESCAN: f64 = 10.0;
/// Raw messages stay for 24 hours; 24h-14d messages roll up into hourly buckets, and older ones fold into all-time totals.
const RETAIN_RAW: f64 = 86400.0;
const RETAIN_BUCKETS: f64 = 14.0 * 86400.0;
const BUCKET_SECS: i64 = 3600;
const CACHE_VERSION: u32 = 2;
/// Drop the in-memory scan after two idle minutes; the next query reloads it from disk.
const IDLE_EVICT: Duration = Duration::from_secs(120);

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// What pricing and the totals read from one API message's usage record.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    /// All cache writes, as the record's total gives them.
    pub cache_write: u64,
    /// The split by cache lifetime, when the record has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    write_5m: Option<u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    write_1h: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    fast: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    us: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    web: u64,
}

impl Tokens {
    pub fn from_json(u: &Value) -> Tokens {
        let n = |v: &Value| v.as_u64().unwrap_or(0);
        let split = &u["cache_creation"];
        Tokens {
            input: n(&u["input_tokens"]),
            output: n(&u["output_tokens"]),
            cache_read: n(&u["cache_read_input_tokens"]),
            cache_write: n(&u["cache_creation_input_tokens"]),
            write_5m: split["ephemeral_5m_input_tokens"].as_u64(),
            write_1h: n(&split["ephemeral_1h_input_tokens"]),
            fast: u["speed"] == "fast",
            us: u["inference_geo"] == "us",
            web: n(&u["server_tool_use"]["web_search_requests"]),
        }
    }

    /// The prompt's size: everything read in.
    pub fn context(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }
}

/// The price row for a model id: the longest matching prefix that ends a version number (a dated fable-5 id is no fable-5-2).
pub fn price_for(model: &str) -> Option<(&'static str, [f64; 5])> {
    let ends = |k: &str| model.strip_prefix(k).is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()));
    PRICES.iter().filter(|(k, _)| ends(k)).max_by_key(|(k, _)| k.len()).copied()
}

/// (USD, the price row used) for one API message; unknown models cost 0.
pub fn cost(model: &str, u: &Tokens) -> (f64, Option<&'static str>) {
    let Some((key, mut p)) = price_for(model) else { return (0.0, None) };
    let w5 = u.write_5m.unwrap_or(u.cache_write);
    if key == LONG.0 && u.input + u.cache_read + w5 + u.write_1h > LONG.1 {
        p = LONG.2;
    }
    if u.fast
        && let Some(&(_, fin, fout)) = FAST.iter().find(|f| f.0 == key)
    {
        p = [fin, fin * p[1] / p[0], fin * p[2] / p[0], fin * p[3] / p[0], fout];
    }
    let tokens = [u.input, w5, u.write_1h, u.cache_read, u.output];
    let mut usd = tokens.iter().zip(p).map(|(&n, price)| n as f64 * price).sum::<f64>() / 1e6;
    if u.us {
        usd *= US_ONLY;
    }
    (usd + u.web as f64 * WEB_SEARCH, Some(key))
}

/// Local midnight today, as a Unix time.
pub fn day_start(at: f64) -> f64 {
    let day = Local.timestamp_opt(at as i64, 0).single().map_or_else(|| Local::now().date_naive(), |t| t.date_naive());
    local(day, 0)
}

fn local(day: chrono::NaiveDate, hour: u32) -> f64 {
    let t = day.and_hms_opt(hour, 0, 0).expect("a valid hour");
    Local.from_local_datetime(&t).earliest().map_or(0.0, |t| t.timestamp() as f64)
}

/// The start of the current weekly limit window: the reported reset minus a week, else the last Thursday 17:00.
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

/// One session's spend: USD, API calls, the four token kinds and the summed context of its calls.
#[derive(Clone, Default, Serialize, Deserialize)]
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
    fn add(&mut self, usd: f64, u: &Tokens) {
        self.usd += usd;
        self.calls += 1;
        self.context += u.context();
        self.input += u.input;
        self.output += u.output;
        self.cache_read += u.cache_read;
        self.cache_write += u.cache_write;
    }

    fn merge(&mut self, other: &Spend) {
        self.usd += other.usd;
        self.calls += other.calls;
        self.context += other.context;
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct CachedMessage {
    t: f64,
    model: String,
    tokens: Tokens,
    session: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct BucketEntry {
    hour: i64,
    session: String,
    model: String,
    spend: Spend,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct FileEntry {
    ino: u64,
    len: u64,
    mtime: i64,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    messages: HashMap<String, CachedMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    buckets: Vec<BucketEntry>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    older_by_model: HashMap<String, Spend>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    older_sessions: HashMap<String, Spend>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    folded_ids: Vec<u64>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    titles: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    folders: HashMap<String, String>,
}

impl FileEntry {
    fn add_bucket(&mut self, hour: i64, session: &str, model: &str, usd: f64, tokens: &Tokens) {
        if let Some(b) = self.buckets.iter_mut().find(|b| b.hour == hour && b.session == session && b.model == model) {
            b.spend.add(usd, tokens);
        } else {
            let mut spend = Spend::default();
            spend.add(usd, tokens);
            self.buckets.push(BucketEntry { hour, session: session.to_string(), model: model.to_string(), spend });
        }
    }

    fn fold_msg(&mut self, id: &str, m: &Message, cutoff_buckets: f64) {
        self.folded_ids.push(hash_id(id));
        let (usd, key) = cost(&m.model, &m.tokens);
        let model_key = key.unwrap_or(&m.model);
        if m.t >= cutoff_buckets {
            let hour = (m.t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
            self.add_bucket(hour, &m.session, model_key, usd, &m.tokens);
        } else {
            self.older_by_model.entry(model_key.to_string()).or_default().add(usd, &m.tokens);
            self.older_sessions.entry(m.session.to_string()).or_default().add(usd, &m.tokens);
        }
    }

    fn evict(&mut self, cutoff_raw: f64, cutoff_buckets: f64) -> bool {
        let mut changed = false;
        let old_ids: Vec<String> =
            self.messages.iter().filter(|(_, m)| m.t < cutoff_raw).map(|(k, _)| k.clone()).collect();
        for id in old_ids {
            if let Some(cm) = self.messages.remove(&id) {
                changed = true;
                self.folded_ids.push(hash_id(&id));
                let (usd, key) = cost(&cm.model, &cm.tokens);
                let model_key = key.unwrap_or(&cm.model);
                if cm.t >= cutoff_buckets {
                    let hour = (cm.t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
                    self.add_bucket(hour, &cm.session, model_key, usd, &cm.tokens);
                } else {
                    self.older_by_model.entry(model_key.to_string()).or_default().add(usd, &cm.tokens);
                    self.older_sessions.entry(cm.session).or_default().add(usd, &cm.tokens);
                }
            }
        }
        let mut kept = Vec::with_capacity(self.buckets.len());
        for b in self.buckets.drain(..) {
            if (b.hour as f64) < cutoff_buckets {
                changed = true;
                self.older_by_model.entry(b.model).or_default().merge(&b.spend);
                self.older_sessions.entry(b.session).or_default().merge(&b.spend);
            } else {
                kept.push(b);
            }
        }
        self.buckets = kept;
        changed
    }
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    files: HashMap<PathBuf, FileEntry>,
}

fn load_cache(path: &Path) -> Option<CacheFile> {
    let bytes = std::fs::read(path).ok()?;
    let cache: CacheFile = serde_json::from_slice(&bytes).ok()?;
    (cache.version == CACHE_VERSION).then_some(cache)
}

fn save_cache(path: &Path, files: &HashMap<PathBuf, FileEntry>) -> bool {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let cache = CacheFile { version: CACHE_VERSION, files: files.clone() };
    let Ok(buf) = serde_json::to_vec(&cache) else { return false };
    let wrote = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(&buf)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if wrote.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

struct Message {
    t: f64,
    model: Arc<str>,
    tokens: Tokens,
    session: Arc<str>,
}

#[derive(Default)]
struct Scan {
    /// Per transcript: cached metadata and finalized spend summary.
    files: HashMap<PathBuf, FileEntry>,
    /// Recent messages by id; the line with the most output wins, since streamed messages are written once per content block.
    /// A subagent's calls count for its parent session.
    messages: HashMap<String, Message>,
    /// File path currently owning each raw message id in `files[path].messages`, so superseded copies are removed.
    msg_owner: HashMap<String, PathBuf>,
    /// Messages between RETAIN_RAW and RETAIN_BUCKETS, rolled up by (hour_ts, session, model_key).
    buckets: HashMap<(i64, Arc<str>, Arc<str>), Spend>,
    /// Messages older than RETAIN_BUCKETS, folded by price-row key (or raw model id) and by session id.
    older_by_model: HashMap<Arc<str>, Spend>,
    older_sessions: HashMap<Arc<str>, Spend>,
    /// Hashed message ids already folded into buckets or older_*, so resumed sessions do not double-count them.
    seen_older: HashSet<u64>,
    /// Shared strings for model names and session ids.
    interned: HashSet<Arc<str>>,
    /// Session titles (from /rename or the peer name) and folders, for sessions no longer running.
    titles: HashMap<String, String>,
    folders: HashMap<String, String>,
    scanned: f64,
}

fn hash_id(id: &str) -> u64 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

#[derive(Default)]
struct CostState {
    scan: Option<Scan>,
    last_used: Option<Instant>,
    dirty: bool,
}

impl CostState {
    fn ensure_loaded(&mut self, cache_path: Option<&Path>) -> &mut Scan {
        self.last_used = Some(Instant::now());
        if self.scan.is_none() {
            let mut scan = Scan::default();
            if let Some(path) = cache_path
                && let Some(cache) = load_cache(path)
            {
                scan.files = cache.files;
                scan.rebuild_from_files();
            }
            self.scan = Some(scan);
            self.dirty = false;
        }
        self.scan.as_mut().unwrap()
    }
}

pub struct Cost {
    root: PathBuf,
    cache_path: Option<PathBuf>,
    state: Mutex<CostState>,
}

fn jsonl_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => jsonl_files(&p, out),
            Ok(t) if t.is_file() && p.extension().is_some_and(|x| x == "jsonl") => out.push(p),
            _ => {}
        }
    }
}

impl Cost {
    /// Over the harness's transcripts folder.
    pub fn new(projects: &Path) -> Cost {
        Cost { root: projects.to_path_buf(), cache_path: None, state: Mutex::new(CostState::default()) }
    }

    /// Over the harness's transcripts folder, persisting per-file summaries to cache_path.
    /// Defers loading cost-cache.json until the first query so startup and idle runs hold no scan state in RAM.
    pub fn with_cache(projects: &Path, cache_path: PathBuf) -> Cost {
        Cost { root: projects.to_path_buf(), cache_path: Some(cache_path), state: Mutex::new(CostState::default()) }
    }

    /// Drops the in-memory scan after two idle minutes once any dirty cache is saved to disk.
    pub fn evict_idle(&self) {
        self.evict_if_idle(IDLE_EVICT);
    }

    fn evict_if_idle(&self, max_idle: Duration) {
        let Some(ref path) = self.cache_path else { return };
        let mut st = self.state.lock().unwrap();
        if st.scan.is_none() {
            return;
        }
        if st.last_used.is_some_and(|t| t.elapsed() < max_idle) {
            return;
        }
        if st.dirty {
            let Some(ref scan) = st.scan else { return };
            if !save_cache(path, &scan.files) {
                return;
            }
            st.dirty = false;
        }
        st.scan = None;
        st.last_used = None;
    }

    /// Read what the transcripts gained since the last scan, at most every few seconds. Blocking: it reads files.
    pub fn refresh(&self) {
        let mut st = self.state.lock().unwrap();
        let s = st.ensure_loaded(self.cache_path.as_deref());
        let at = now();
        if at - s.scanned < RESCAN {
            return;
        }
        let cutoff_raw = at - RETAIN_RAW;
        let cutoff_buckets = at - RETAIN_BUCKETS;
        let mut raw_files = vec![];
        jsonl_files(&self.root, &mut raw_files);
        let mut disk_files = Vec::with_capacity(raw_files.len());
        let mut disk_set = HashSet::with_capacity(raw_files.len());
        for f in raw_files {
            let Ok(meta) = std::fs::metadata(&f) else { continue };
            disk_set.insert(f.clone());
            disk_files.push((f, meta.ino(), meta.len(), meta.mtime()));
        }

        // Drop deleted, replaced (inode changed), or truncated files before scanning new bytes.
        let mut dirty = false;
        let mut invalidated = false;
        s.files.retain(|path, _| {
            if !disk_set.contains(path) {
                invalidated = true;
                return false;
            }
            true
        });
        for (f, ino, len, _) in &disk_files {
            if let Some(entry) = s.files.get(f)
                && (entry.ino != *ino || *len < entry.len)
            {
                s.files.remove(f);
                invalidated = true;
            }
        }
        if invalidated {
            dirty = true;
            s.seen_older.clear();
            s.rebuild_from_files();
        }

        let mut buf = Vec::new();
        for (f, ino, len, mtime) in disk_files {
            if let Some(entry) = s.files.get(&f)
                && entry.ino == ino
                && entry.len == len
                && entry.mtime == mtime
            {
                continue;
            }
            let start_off = s.files.get(&f).map_or(0, |e| e.len);
            let mut off = start_off;
            if len > off {
                let stem = f.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
                let mut local = HashMap::new();
                let mut local_titles = HashMap::new();
                let mut local_folders = HashMap::new();
                if let Ok(mut file) = File::open(&f)
                    && file.seek(SeekFrom::Start(off)).is_ok()
                {
                    let mut reader = BufReader::new(file);
                    loop {
                        buf.clear();
                        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
                        if n == 0 || !buf.ends_with(b"\n") {
                            // Only whole lines; a line still being written is read next time.
                            break;
                        }
                        off += n as u64;
                        let line = buf[..n - 1].strip_suffix(b"\r").unwrap_or(&buf[..n - 1]);
                        s.line_into(line, &stem, &mut local, &mut local_titles, &mut local_folders);
                    }
                }
                let mut entry = s.files.remove(&f).unwrap_or_default();
                entry.ino = ino;
                entry.len = off;
                entry.mtime = mtime;
                for (sid, t) in local_titles {
                    s.titles.insert(sid.clone(), t.clone());
                    entry.titles.insert(sid, t);
                }
                for (sid, cwd) in local_folders {
                    s.folders.entry(sid.clone()).or_insert_with(|| cwd.clone());
                    entry.folders.entry(sid).or_insert(cwd);
                }
                s.merge_file(&f, local, &mut entry, cutoff_raw, cutoff_buckets);
                s.files.insert(f, entry);
                if off > start_off {
                    dirty = true;
                }
            } else if let Some(entry) = s.files.get_mut(&f) {
                entry.mtime = mtime;
            } else {
                s.files.insert(f, FileEntry { ino, len, mtime, ..FileEntry::default() });
                dirty = true;
            }
        }

        for entry in s.files.values_mut() {
            if entry.evict(cutoff_raw, cutoff_buckets) {
                dirty = true;
            }
        }
        s.evict_older(cutoff_raw, cutoff_buckets);
        s.scanned = now();

        if dirty || st.dirty {
            if let Some(ref path) = self.cache_path {
                st.dirty = !save_cache(path, &st.scan.as_ref().unwrap().files);
            } else {
                st.dirty = true;
            }
        }
    }

    /// Per session id, the spend of its messages in [start, end).
    pub fn sessions(&self, start: f64, end: f64) -> HashMap<String, Spend> {
        let mut st = self.state.lock().unwrap();
        let s = st.ensure_loaded(self.cache_path.as_deref());
        let mut out: HashMap<String, Spend> = HashMap::new();
        if start <= 0.0 && end.is_infinite() && end.is_sign_positive() {
            for (sid, spend) in &s.older_sessions {
                out.entry(sid.to_string()).or_default().merge(spend);
            }
        }
        for ((hour, sid, _), spend) in &s.buckets {
            let t = *hour as f64;
            if start <= t && t < end {
                out.entry(sid.to_string()).or_default().merge(spend);
            }
        }
        for m in s.messages.values().filter(|m| start <= m.t && m.t < end) {
            out.entry(m.session.to_string()).or_default().add(cost(&m.model, &m.tokens).0, &m.tokens);
        }
        out
    }

    pub fn title(&self, session: &str) -> Option<String> {
        let mut st = self.state.lock().unwrap();
        st.ensure_loaded(self.cache_path.as_deref()).titles.get(session).cloned()
    }

    pub fn folder(&self, session: &str) -> Option<String> {
        let mut st = self.state.lock().unwrap();
        st.ensure_loaded(self.cache_path.as_deref()).folders.get(session).cloned()
    }

    /// Today, this week and all time: USD, messages and the per-model split, for the Usage tab.
    pub fn summary(&self, resets_at: Option<f64>) -> Value {
        let at = now();
        let (day, week) = (day_start(at), week_start(at, resets_at));
        let periods = [("day", day), ("week", week), ("all", 0.0)];
        let mut out: Vec<(f64, u64, Map<String, Value>)> = vec![(0.0, 0, Map::new()); 3];
        let mut st = self.state.lock().unwrap();
        let s = st.ensure_loaded(self.cache_path.as_deref());
        let bump = |row: &mut Value, k: &str, by: u64| row[k] = json!(row[k].as_u64().unwrap_or(0) + by);
        let add_spend = |p: &mut (f64, u64, Map<String, Value>), model: &str, spend: &Spend| {
            p.0 += spend.usd;
            p.1 += spend.calls;
            let row = p.2.entry(model.to_string()).or_insert_with(
                || json!({"usd": 0.0, "messages": 0, "input": 0, "cache_write": 0, "cache_read": 0, "output": 0}),
            );
            row["usd"] = json!(row["usd"].as_f64().unwrap_or(0.0) + spend.usd);
            bump(row, "messages", spend.calls);
            bump(row, "input", spend.input);
            bump(row, "output", spend.output);
            bump(row, "cache_read", spend.cache_read);
            bump(row, "cache_write", spend.cache_write);
        };
        for (model, spend) in &s.older_by_model {
            add_spend(&mut out[2], model, spend);
        }
        for ((hour, _, model), spend) in &s.buckets {
            let t = *hour as f64;
            for (i, (_, start)) in periods.iter().enumerate() {
                if t >= *start {
                    add_spend(&mut out[i], model, spend);
                }
            }
        }
        for m in s.messages.values() {
            let (usd, key) = cost(&m.model, &m.tokens);
            for (i, (_, start)) in periods.iter().enumerate() {
                if m.t < *start {
                    continue;
                }
                let p = &mut out[i];
                p.0 += usd;
                p.1 += 1;
                let row = p.2.entry(key.unwrap_or(&m.model).to_string()).or_insert_with(
                    || json!({"usd": 0.0, "messages": 0, "input": 0, "cache_write": 0, "cache_read": 0, "output": 0}),
                );
                row["usd"] = json!(row["usd"].as_f64().unwrap_or(0.0) + usd);
                bump(row, "messages", 1);
                bump(row, "input", m.tokens.input);
                bump(row, "output", m.tokens.output);
                bump(row, "cache_read", m.tokens.cache_read);
                bump(row, "cache_write", m.tokens.cache_write);
            }
        }
        let round = |x: f64| (x * 100.0).round() / 100.0;
        let mut doc = json!({
            "type": "cost", "harness": crate::workers::harness::KIND, "day_start": day, "week_start": week, "prices_checked": PRICES_CHECKED,
            "scanned": s.scanned,
            "note": "Claude Code on this server only; other machines on the account are not included.",
        });
        for ((name, _), (usd, messages, mut models)) in periods.iter().zip(out) {
            for row in models.values_mut() {
                row["usd"] = json!(round(row["usd"].as_f64().unwrap_or(0.0)));
            }
            let mut unpriced: Vec<&String> = models.keys().filter(|k| !PRICES.iter().any(|p| p.0 == *k)).collect();
            unpriced.sort();
            doc[name] = json!({"usd": round(usd), "messages": messages, "models": models, "unpriced": unpriced});
        }
        doc
    }
}

fn has(line: &[u8], what: &[u8]) -> bool {
    line.windows(what.len()).any(|w| w == what)
}

impl Scan {
    fn intern(&mut self, s: &str) -> Arc<str> {
        if let Some(existing) = self.interned.get(s) {
            return existing.clone();
        }
        let a: Arc<str> = Arc::from(s);
        self.interned.insert(a.clone());
        a
    }

    fn rebuild_from_files(&mut self) {
        self.messages.clear();
        self.msg_owner.clear();
        self.buckets.clear();
        self.older_by_model.clear();
        self.older_sessions.clear();
        self.seen_older.clear();
        self.titles.clear();
        self.folders.clear();
        let files: Vec<(PathBuf, FileEntry)> = self.files.iter().map(|(p, e)| (p.clone(), e.clone())).collect();
        for (_, entry) in &files {
            self.seen_older.extend(entry.folded_ids.iter().copied());
            for (sid, t) in &entry.titles {
                self.titles.insert(sid.clone(), t.clone());
            }
            for (sid, cwd) in &entry.folders {
                self.folders.entry(sid.clone()).or_insert_with(|| cwd.clone());
            }
            for (model, spend) in &entry.older_by_model {
                let k = self.intern(model);
                self.older_by_model.entry(k).or_default().merge(spend);
            }
            for (sid, spend) in &entry.older_sessions {
                let k = self.intern(sid);
                self.older_sessions.entry(k).or_default().merge(spend);
            }
            for b in &entry.buckets {
                let sid = self.intern(&b.session);
                let model = self.intern(&b.model);
                self.buckets.entry((b.hour, sid, model)).or_default().merge(&b.spend);
            }
        }
        for (path, entry) in files {
            for (id, cm) in entry.messages {
                if self.seen_older.contains(&hash_id(&id)) {
                    continue;
                }
                if self.messages.get(&id).is_some_and(|o| o.tokens.output >= cm.tokens.output) {
                    continue;
                }
                let model = self.intern(&cm.model);
                let session = self.intern(&cm.session);
                self.msg_owner.insert(id.clone(), path.clone());
                self.messages.insert(id, Message { t: cm.t, model, tokens: cm.tokens, session });
            }
        }
    }

    fn fold(&mut self, id: &str, m: &Message, cutoff_buckets: f64) -> bool {
        if !self.seen_older.insert(hash_id(id)) {
            return false;
        }
        let (usd, key) = cost(&m.model, &m.tokens);
        let model_key = match key {
            Some(k) => self.intern(k),
            None => m.model.clone(),
        };
        if m.t >= cutoff_buckets {
            let hour = (m.t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
            self.buckets.entry((hour, m.session.clone(), model_key)).or_default().add(usd, &m.tokens);
        } else {
            self.older_by_model.entry(model_key).or_default().add(usd, &m.tokens);
            self.older_sessions.entry(m.session.clone()).or_default().add(usd, &m.tokens);
        }
        true
    }

    fn merge_file(
        &mut self,
        path: &Path,
        local: HashMap<String, Message>,
        entry: &mut FileEntry,
        cutoff_raw: f64,
        cutoff_buckets: f64,
    ) {
        for (id, mut m) in local {
            if m.t >= cutoff_raw {
                if self.seen_older.contains(&hash_id(&id)) {
                    continue;
                }
                let old = self.messages.get(&id);
                if old.is_some_and(|o| o.tokens.output >= m.tokens.output) {
                    continue;
                }
                if m.t == 0.0
                    && let Some(o) = old
                {
                    m.t = o.t;
                }
                if let Some(prev) = self.msg_owner.insert(id.clone(), path.to_path_buf())
                    && prev != path
                    && let Some(prev_entry) = self.files.get_mut(&prev)
                {
                    prev_entry.messages.remove(&id);
                }
                entry.messages.insert(
                    id.clone(),
                    CachedMessage {
                        t: m.t,
                        model: m.model.to_string(),
                        tokens: m.tokens.clone(),
                        session: m.session.to_string(),
                    },
                );
                self.messages.insert(id, m);
            } else if !self.messages.contains_key(&id) && self.fold(&id, &m, cutoff_buckets) {
                entry.fold_msg(&id, &m, cutoff_buckets);
            }
        }
    }

    fn evict_older(&mut self, cutoff_raw: f64, cutoff_buckets: f64) {
        let old_ids: Vec<String> =
            self.messages.iter().filter(|(_, m)| m.t < cutoff_raw).map(|(k, _)| k.clone()).collect();
        for id in old_ids {
            self.msg_owner.remove(&id);
            if let Some(m) = self.messages.remove(&id) {
                self.fold(&id, &m, cutoff_buckets);
            }
        }
        let old_buckets: Vec<(i64, Arc<str>, Arc<str>)> =
            self.buckets.keys().filter(|(h, _, _)| (*h as f64) < cutoff_buckets).cloned().collect();
        for key in old_buckets {
            if let Some(spend) = self.buckets.remove(&key) {
                let (_, sid, model_key) = key;
                self.older_by_model.entry(model_key).or_default().merge(&spend);
                self.older_sessions.entry(sid).or_default().merge(&spend);
            }
        }
    }

    fn parse_line(
        &mut self,
        line: &[u8],
        stem: &str,
        titles: &mut HashMap<String, String>,
        folders: &mut HashMap<String, String>,
    ) -> Option<(String, Message)> {
        // Most of a transcript is tool output: parse only the lines that can count.
        if !has(line, b"\"usage\"") && !has(line, b"\"custom-title\"") && !has(line, b"\"agent-name\"") {
            return None;
        }
        let Ok(d) = serde_json::from_slice::<Value>(line) else { return None };
        let sid = d["sessionId"].as_str().unwrap_or(stem);
        if matches!(d["type"].as_str(), Some("custom-title" | "agent-name")) {
            if let Some(t) =
                [&d["customTitle"], &d["agentName"]].iter().find_map(|v| v.as_str().filter(|t| !t.is_empty()))
            {
                titles.insert(sid.to_string(), t.to_string());
            }
            return None;
        }
        let m = &d["message"];
        let (Some(id), Some(u)) =
            (m["id"].as_str().filter(|i| !i.is_empty()), m.get("usage").filter(|u| u.is_object()))
        else {
            return None;
        };
        let model = m["model"].as_str().unwrap_or("");
        if model.starts_with('<') {
            return None;
        }
        let tokens = Tokens::from_json(u);
        let t = d["timestamp"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.timestamp_millis() as f64 / 1000.0)
            .unwrap_or(0.0);
        if let Some(cwd) = d["cwd"].as_str().filter(|c| !c.is_empty()) {
            folders.entry(sid.to_string()).or_insert_with(|| cwd.to_string());
        }
        let model = self.intern(model);
        let session = self.intern(sid);
        Some((id.to_string(), Message { t, model, tokens, session }))
    }

    fn line_into(
        &mut self,
        line: &[u8],
        stem: &str,
        target: &mut HashMap<String, Message>,
        titles: &mut HashMap<String, String>,
        folders: &mut HashMap<String, String>,
    ) {
        let Some((id, mut msg)) = self.parse_line(line, stem, titles, folders) else { return };
        let old = target.get(&id);
        if old.is_some_and(|o| o.tokens.output >= msg.tokens.output) {
            return;
        }
        if msg.t == 0.0
            && let Some(o) = old
        {
            msg.t = o.t;
        }
        target.insert(id, msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn ts(secs: f64) -> String {
        chrono::DateTime::from_timestamp(secs as i64, 0).unwrap().to_rfc3339()
    }

    fn msg_line(id: &str, session: &str, model: &str, input: u64, output: u64, t: f64) -> String {
        json!({
            "sessionId": session,
            "timestamp": ts(t),
            "message": {
                "id": id,
                "model": model,
                "usage": {
                    "input_tokens": input,
                    "output_tokens": output,
                    "cache_read_input_tokens": 0,
                    "cache_creation_input_tokens": 0,
                }
            }
        })
        .to_string()
    }

    #[test]
    fn rollup_matches_full_and_dedupes_across_old_and_recent() {
        let dir = std::env::temp_dir().join(format!("seimei-cost-test-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = now();
        let old_t = at - 30.0 * 86400.0;
        let mid_t = at - 2.0 * 86400.0;
        let recent_t = at - 60.0;
        let model = PRICES[0].0;

        // Old transcript (>14d) with streamed chunks (same id, larger output wins) and a second old message.
        let old_path = dir.join("old.jsonl");
        let mut f = File::create(&old_path).unwrap();
        writeln!(f, "{}", msg_line("m-old-1", "s-old", model, 1000, 10, old_t)).unwrap();
        writeln!(f, "{}", msg_line("m-old-1", "s-old", model, 1000, 200, old_t)).unwrap();
        writeln!(f, "{}", msg_line("m-old-2", "s-old", model, 500, 100, old_t)).unwrap();
        drop(f);

        // Mid-age transcript (24h..14d): rolls up into hourly buckets, stays in week and windowed sessions.
        let mid_path = dir.join("mid.jsonl");
        let mut f = File::create(&mid_path).unwrap();
        writeln!(f, "{}", msg_line("m-mid-1", "s-mid", model, 800, 150, mid_t)).unwrap();
        drop(f);

        // Recent transcript (<24h) repeats m-old-1 and m-mid-1 (resumed session) and adds a new recent message.
        let recent_path = dir.join("recent.jsonl");
        let mut f = File::create(&recent_path).unwrap();
        writeln!(f, "{}", msg_line("m-old-1", "s-old", model, 1000, 200, old_t)).unwrap();
        writeln!(f, "{}", msg_line("m-mid-1", "s-mid", model, 800, 150, mid_t)).unwrap();
        writeln!(f, "{}", msg_line("m-new-1", "s-new", model, 2000, 300, recent_t)).unwrap();
        drop(f);

        let c = Cost::new(&dir);
        c.refresh();

        // Only the <24h message stays in Scan.messages; mid goes to buckets, old to older_*.
        {
            let st = c.state.lock().unwrap();
            let s = st.scan.as_ref().unwrap();
            assert_eq!(s.messages.len(), 1);
            assert!(s.messages.contains_key("m-new-1"));
            assert_eq!(s.buckets.len(), 1);
            assert_eq!(s.seen_older.len(), 3);
        }

        // Summary: day has only m-new-1; week has m-mid-1 + m-new-1 (resets_at 4d from now -> week_start 3d ago); all has all 4.
        let sum = c.summary(Some(at + 4.0 * 86400.0));
        assert_eq!(sum["day"]["messages"], 1);
        assert_eq!(sum["day"]["models"][model]["output"], 300);
        assert_eq!(sum["week"]["messages"], 2);
        assert_eq!(sum["week"]["models"][model]["output"], 450);
        assert_eq!(sum["all"]["messages"], 4);
        assert_eq!(sum["all"]["models"][model]["input"], 4300);
        assert_eq!(sum["all"]["models"][model]["output"], 750);

        // Windowed sessions returns recent for last hour, mid for a 5h window around mid_t, and all 3 for all-time.
        let win = c.sessions(at - 3600.0, f64::INFINITY);
        assert_eq!(win.len(), 1);
        assert_eq!(win["s-new"].calls, 1);
        assert_eq!(win["s-new"].output, 300);

        let mid_hour = ((mid_t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS) as f64;
        let mid_win = c.sessions(mid_hour - 3600.0, mid_hour + 4.0 * 3600.0);
        assert_eq!(mid_win.len(), 1);
        assert_eq!(mid_win["s-mid"].calls, 1);
        assert_eq!(mid_win["s-mid"].output, 150);

        let all = c.sessions(0.0, f64::INFINITY);
        assert_eq!(all.len(), 3);
        assert_eq!(all["s-old"].calls, 2);
        assert_eq!(all["s-old"].output, 300);
        assert_eq!(all["s-mid"].calls, 1);
        assert_eq!(all["s-mid"].output, 150);
        assert_eq!(all["s-new"].calls, 1);
        assert_eq!(all["s-new"].output, 300);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_roundtrip_matches_and_skips_unchanged_files() {
        let dir = std::env::temp_dir().join(format!("seimei-cost-cache-{}", crate::util::uuid4()));
        let projects = dir.join("projects");
        let cache_path = dir.join("cost-cache.json");
        std::fs::create_dir_all(&projects).unwrap();
        let at = now();
        let old_t = at - 30.0 * 86400.0;
        let mid_t = at - 2.0 * 86400.0;
        let recent_t = at - 60.0;
        let model = PRICES[0].0;

        let mut f = File::create(projects.join("old.jsonl")).unwrap();
        writeln!(f, "{}", json!({"type": "custom-title", "sessionId": "s-old", "customTitle": "Old Title"})).unwrap();
        writeln!(f, "{}", msg_line("m-old-1", "s-old", model, 1000, 200, old_t)).unwrap();
        drop(f);

        let mut f = File::create(projects.join("mid.jsonl")).unwrap();
        writeln!(f, "{}", msg_line("m-mid-1", "s-mid", model, 800, 150, mid_t)).unwrap();
        drop(f);

        let mut f = File::create(projects.join("recent.jsonl")).unwrap();
        writeln!(f, "{}", msg_line("m-old-1", "s-old", model, 1000, 200, old_t)).unwrap();
        writeln!(f, "{}", msg_line("m-new-1", "s-new", model, 2000, 300, recent_t)).unwrap();
        drop(f);

        let c1 = Cost::with_cache(&projects, cache_path.clone());
        c1.refresh();
        let meta1 = std::fs::metadata(&cache_path).unwrap();
        assert_eq!(meta1.permissions().mode() & 0o777, 0o600);

        let resets = Some(at + 4.0 * 86400.0);
        let mut sum1 = c1.summary(resets);
        sum1["scanned"] = json!(0);
        let sess1 = c1.sessions(0.0, f64::INFINITY);

        // Reload from disk cache and refresh: unchanged files are skipped and cache is not rewritten.
        let c2 = Cost::with_cache(&projects, cache_path.clone());
        assert!(c2.state.lock().unwrap().scan.is_none());
        c2.refresh();
        {
            let st = c2.state.lock().unwrap();
            let s = st.scan.as_ref().unwrap();
            assert_eq!(s.seen_older.len(), 2);
            assert_eq!(s.messages.len(), 1);
            assert_eq!(s.buckets.len(), 1);
        }
        let meta2 = std::fs::metadata(&cache_path).unwrap();
        assert_eq!(meta1.ino(), meta2.ino());

        let mut sum2 = c2.summary(resets);
        sum2["scanned"] = json!(0);
        assert_eq!(sum1, sum2);
        let sess2 = c2.sessions(0.0, f64::INFINITY);
        assert_eq!(sess1.len(), sess2.len());
        for (k, v) in &sess1 {
            assert_eq!(v.calls, sess2[k].calls);
            assert_eq!(v.output, sess2[k].output);
        }
        assert_eq!(c2.title("s-old").as_deref(), Some("Old Title"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_invalidates_on_append_replace_and_delete() {
        let dir = std::env::temp_dir().join(format!("seimei-cost-inv-{}", crate::util::uuid4()));
        let projects = dir.join("projects");
        let cache_path = dir.join("cost-cache.json");
        std::fs::create_dir_all(&projects).unwrap();
        let at = now();
        let recent_t = at - 60.0;
        let model = PRICES[0].0;

        let a_path = projects.join("a.jsonl");
        let b_path = projects.join("b.jsonl");
        let mut f = File::create(&a_path).unwrap();
        writeln!(f, "{}", msg_line("m-a-1", "s-a", model, 1000, 100, recent_t)).unwrap();
        drop(f);
        let mut f = File::create(&b_path).unwrap();
        writeln!(f, "{}", msg_line("m-b-1", "s-b", model, 1000, 200, recent_t)).unwrap();
        drop(f);

        let c1 = Cost::with_cache(&projects, cache_path.clone());
        c1.refresh();

        // Append to a.jsonl.
        let mut f = std::fs::OpenOptions::new().append(true).open(&a_path).unwrap();
        writeln!(f, "{}", msg_line("m-a-2", "s-a", model, 500, 50, recent_t)).unwrap();
        drop(f);

        let c2 = Cost::with_cache(&projects, cache_path.clone());
        c2.refresh();
        let sess = c2.sessions(0.0, f64::INFINITY);
        assert_eq!(sess["s-a"].calls, 2);
        assert_eq!(sess["s-a"].output, 150);
        assert_eq!(sess["s-b"].output, 200);

        // Replace b.jsonl with a new inode.
        let tmp_b = projects.join("b.tmp");
        let mut f = File::create(&tmp_b).unwrap();
        writeln!(f, "{}", msg_line("m-b-new", "s-b", model, 1000, 400, recent_t)).unwrap();
        drop(f);
        std::fs::rename(&tmp_b, &b_path).unwrap();

        let c3 = Cost::with_cache(&projects, cache_path.clone());
        c3.refresh();
        let sess = c3.sessions(0.0, f64::INFINITY);
        assert_eq!(sess["s-b"].calls, 1);
        assert_eq!(sess["s-b"].output, 400);

        // Delete b.jsonl.
        std::fs::remove_file(&b_path).unwrap();
        let c4 = Cost::with_cache(&projects, cache_path.clone());
        c4.refresh();
        let sess = c4.sessions(0.0, f64::INFINITY);
        assert!(!sess.contains_key("s-b"));
        assert_eq!(sess["s-a"].output, 150);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupted_cache_falls_back_to_fresh_scan() {
        let dir = std::env::temp_dir().join(format!("seimei-cost-corrupt-{}", crate::util::uuid4()));
        let projects = dir.join("projects");
        let cache_path = dir.join("cost-cache.json");
        std::fs::create_dir_all(&projects).unwrap();
        std::fs::write(&cache_path, b"{not valid json!!!").unwrap();

        let at = now();
        let model = PRICES[0].0;
        let mut f = File::create(projects.join("one.jsonl")).unwrap();
        writeln!(f, "{}", msg_line("m-1", "s-1", model, 1000, 250, at - 60.0)).unwrap();
        drop(f);

        let c = Cost::with_cache(&projects, cache_path.clone());
        c.refresh();
        let sess = c.sessions(0.0, f64::INFINITY);
        assert_eq!(sess["s-1"].calls, 1);
        assert_eq!(sess["s-1"].output, 250);
        // Cache file is repaired on disk.
        assert!(load_cache(&cache_path).is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn superseded_raw_message_is_not_double_counted_after_eviction_and_restart() {
        let dir = std::env::temp_dir().join(format!("seimei-cost-dedupe-raw-{}", crate::util::uuid4()));
        let projects = dir.join("projects");
        let cache_path = dir.join("cost-cache.json");
        std::fs::create_dir_all(&projects).unwrap();
        let at = now();
        let recent_t = at - 60.0;
        let model = PRICES[0].0;

        let a = projects.join("a.jsonl");
        let b = projects.join("b.jsonl");
        let mut f = File::create(&a).unwrap();
        writeln!(f, "{}", msg_line("m-shared", "s-1", model, 1000, 10, recent_t)).unwrap();
        drop(f);
        let c = Cost::with_cache(&projects, cache_path.clone());
        c.refresh();

        // Resumed/forked transcript b writes a higher-output version of m-shared.
        let mut f = File::create(&b).unwrap();
        writeln!(f, "{}", msg_line("m-shared", "s-1", model, 1000, 80, recent_t)).unwrap();
        drop(f);
        c.state.lock().unwrap().scan.as_mut().unwrap().scanned = 0.0;
        c.refresh();

        // Only b's FileEntry should still own m-shared; evicting past 24h must fold it once.
        {
            let mut st = c.state.lock().unwrap();
            let s = st.scan.as_mut().unwrap();
            assert!(!s.files[&a].messages.contains_key("m-shared"));
            assert!(s.files[&b].messages.contains_key("m-shared"));
            let future_raw = at + 2.0 * RETAIN_RAW;
            let future_buckets = at + RETAIN_RAW;
            for entry in s.files.values_mut() {
                entry.evict(future_raw, future_buckets);
            }
            s.evict_older(future_raw, future_buckets);
            save_cache(&cache_path, &s.files);
        }

        let reloaded = Cost::with_cache(&projects, cache_path);
        let sess = reloaded.sessions(0.0, f64::INFINITY);
        assert_eq!(sess["s-1"].calls, 1);
        assert_eq!(sess["s-1"].output, 80);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folded_message_is_not_double_counted_across_restart_or_invalidation() {
        let dir = std::env::temp_dir().join(format!("seimei-cost-dedupe-old-{}", crate::util::uuid4()));
        let projects = dir.join("projects");
        let cache_path = dir.join("cost-cache.json");
        std::fs::create_dir_all(&projects).unwrap();
        let at = now();
        let old_t = at - 3.0 * 86400.0;
        let model = PRICES[0].0;

        let mut f = File::create(projects.join("a.jsonl")).unwrap();
        writeln!(f, "{}", msg_line("m-old", "s-1", model, 1000, 200, old_t)).unwrap();
        drop(f);
        let mut f = File::create(projects.join("c.jsonl")).unwrap();
        writeln!(f, "{}", msg_line("m-c", "s-c", model, 500, 50, old_t)).unwrap();
        drop(f);

        let c1 = Cost::with_cache(&projects, cache_path.clone());
        c1.refresh();
        assert_eq!(c1.sessions(0.0, f64::INFINITY)["s-1"].output, 200);

        // After restart, a new file repeats m-old: seen_older from disk cache prevents double counting.
        let mut f = File::create(projects.join("b.jsonl")).unwrap();
        writeln!(f, "{}", msg_line("m-old", "s-1", model, 1000, 200, old_t)).unwrap();
        writeln!(f, "{}", msg_line("m-b", "s-1", model, 500, 40, old_t)).unwrap();
        drop(f);
        let c2 = Cost::with_cache(&projects, cache_path.clone());
        c2.refresh();
        let sess = c2.sessions(0.0, f64::INFINITY);
        assert_eq!(sess["s-1"].calls, 2);
        assert_eq!(sess["s-1"].output, 240);

        // Deleting c.jsonl triggers invalidation + rebuild; another copy of m-old still must not double-count.
        std::fs::remove_file(projects.join("c.jsonl")).unwrap();
        let mut f = File::create(projects.join("d.jsonl")).unwrap();
        writeln!(f, "{}", msg_line("m-old", "s-1", model, 1000, 200, old_t)).unwrap();
        drop(f);
        c2.state.lock().unwrap().scan.as_mut().unwrap().scanned = 0.0;
        c2.refresh();
        let sess = c2.sessions(0.0, f64::INFINITY);
        assert_eq!(sess["s-1"].calls, 2);
        assert_eq!(sess["s-1"].output, 240);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn idle_eviction_clears_ram_and_reloads_identical_totals() {
        let dir = std::env::temp_dir().join(format!("seimei-cost-idle-{}", crate::util::uuid4()));
        let projects = dir.join("projects");
        let cache_path = dir.join("cost-cache.json");
        std::fs::create_dir_all(&projects).unwrap();
        let at = now();
        let old_t = at - 30.0 * 86400.0;
        let mid_t = at - 2.0 * 86400.0;
        let recent_t = at - 60.0;
        let model = PRICES[0].0;

        let mut f = File::create(projects.join("old.jsonl")).unwrap();
        writeln!(f, "{}", json!({"type": "custom-title", "sessionId": "s-old", "customTitle": "Evict Title"})).unwrap();
        writeln!(f, "{}", msg_line("m-old", "s-old", model, 1000, 200, old_t)).unwrap();
        drop(f);
        let mut f = File::create(projects.join("mid.jsonl")).unwrap();
        writeln!(f, "{}", msg_line("m-mid", "s-mid", model, 800, 150, mid_t)).unwrap();
        drop(f);
        let mut f = File::create(projects.join("new.jsonl")).unwrap();
        writeln!(f, "{}", msg_line("m-new", "s-new", model, 2000, 300, recent_t)).unwrap();
        drop(f);

        let c = Cost::with_cache(&projects, cache_path.clone());
        // Startup must stay lazy until the first refresh or query.
        assert!(c.state.lock().unwrap().scan.is_none());
        c.refresh();
        assert!(c.state.lock().unwrap().scan.is_some());

        let resets = Some(at + 4.0 * 86400.0);
        let mut sum_before = c.summary(resets);
        sum_before["scanned"] = json!(0);
        let sess_before = c.sessions(0.0, f64::INFINITY);

        // Freshly used state must not be evicted yet.
        c.evict_idle();
        assert!(c.state.lock().unwrap().scan.is_some());

        // Mark dirty and remove the disk cache to verify eviction flushes dirty state before dropping RAM.
        std::fs::remove_file(&cache_path).unwrap();
        {
            let mut st = c.state.lock().unwrap();
            st.dirty = true;
            if let Some(old_at) = Instant::now().checked_sub(IDLE_EVICT + Duration::from_secs(1)) {
                st.last_used = Some(old_at);
            }
        }
        if c.state.lock().unwrap().last_used.is_some_and(|t| t.elapsed() >= IDLE_EVICT) {
            c.evict_idle();
        } else {
            c.evict_if_idle(Duration::ZERO);
        }
        assert!(c.state.lock().unwrap().scan.is_none());
        assert!(cache_path.is_file());

        // Next query reloads from cost-cache.json with identical totals and metadata.
        let mut sum_after = c.summary(resets);
        sum_after["scanned"] = json!(0);
        assert!(c.state.lock().unwrap().scan.is_some());
        assert_eq!(sum_before, sum_after);
        let sess_after = c.sessions(0.0, f64::INFINITY);
        assert_eq!(sess_before.len(), sess_after.len());
        for (k, v) in &sess_before {
            assert_eq!(v.calls, sess_after[k].calls);
            assert_eq!(v.output, sess_after[k].output);
        }
        assert_eq!(c.title("s-old").as_deref(), Some("Evict Title"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

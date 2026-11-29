//! What this server's agent use would cost at pay-as-you-go API prices.
//! Reads every transcript in the harness's folder (seimei, shikigami and the user's own sessions), counts each API message once by its id (resumed sessions repeat messages) and prices it with the harness's table.
//! Other machines on the same account are not included.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use chrono::{Datelike, Local, TimeZone};
use serde::Serialize;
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

/// What pricing and the totals read from one API message's usage record.
#[derive(Clone, Default)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    /// All cache writes, as the record's total gives them.
    pub cache_write: u64,
    /// The split by cache lifetime, when the record has it.
    write_5m: Option<u64>,
    write_1h: u64,
    fast: bool,
    us: bool,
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
#[derive(Clone, Default, Serialize)]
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

struct Message {
    t: f64,
    model: Arc<str>,
    tokens: Tokens,
    session: Arc<str>,
}

#[derive(Default)]
struct Scan {
    /// Per transcript: (inode, bytes read).
    offsets: HashMap<PathBuf, (u64, u64)>,
    /// Recent messages by id; the line with the most output wins, since streamed messages are written once per content block.
    /// A subagent's calls count for its parent session.
    messages: HashMap<String, Message>,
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

pub struct Cost {
    root: PathBuf,
    scan: Mutex<Scan>,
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
        Cost { root: projects.to_path_buf(), scan: Mutex::new(Scan::default()) }
    }

    /// Read what the transcripts gained since the last scan, at most every few seconds. Blocking: it reads files.
    pub fn refresh(&self) {
        let mut s = self.scan.lock().unwrap();
        let at = now();
        if at - s.scanned < RESCAN {
            return;
        }
        let cutoff_raw = at - RETAIN_RAW;
        let cutoff_buckets = at - RETAIN_BUCKETS;
        let mut files = vec![];
        jsonl_files(&self.root, &mut files);
        let mut buf = Vec::new();
        for f in files {
            let Ok(meta) = std::fs::metadata(&f) else { continue };
            let (ino, mut off) = s.offsets.get(&f).copied().unwrap_or((meta.ino(), 0));
            if ino != meta.ino() || meta.len() < off {
                off = 0;
            }
            if meta.len() > off {
                let old_file = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .is_some_and(|d| d.as_secs_f64() < cutoff_raw);
                let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if let Ok(mut file) = File::open(&f)
                    && file.seek(SeekFrom::Start(off)).is_ok()
                {
                    let mut reader = BufReader::new(file);
                    let mut local = old_file.then(HashMap::new);
                    loop {
                        buf.clear();
                        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
                        if n == 0 || !buf.ends_with(b"\n") {
                            // Only whole lines; a line still being written is read next time.
                            break;
                        }
                        off += n as u64;
                        let line = buf[..n - 1].strip_suffix(b"\r").unwrap_or(&buf[..n - 1]);
                        if let Some(map) = local.as_mut() {
                            s.line_into(line, &stem, map);
                        } else {
                            s.line(line, &stem);
                        }
                    }
                    if let Some(map) = local {
                        s.merge_old_file(map, cutoff_raw, cutoff_buckets);
                    }
                }
            }
            s.offsets.insert(f, (meta.ino(), off));
        }
        s.evict_older(cutoff_raw, cutoff_buckets);
        s.scanned = now();
    }

    /// Per session id, the spend of its messages in [start, end).
    pub fn sessions(&self, start: f64, end: f64) -> HashMap<String, Spend> {
        let s = self.scan.lock().unwrap();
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
        self.scan.lock().unwrap().titles.get(session).cloned()
    }

    pub fn folder(&self, session: &str) -> Option<String> {
        self.scan.lock().unwrap().folders.get(session).cloned()
    }

    /// Today, this week and all time: USD, messages and the per-model split, for the Usage tab.
    pub fn summary(&self, resets_at: Option<f64>) -> Value {
        let at = now();
        let (day, week) = (day_start(at), week_start(at, resets_at));
        let periods = [("day", day), ("week", week), ("all", 0.0)];
        let mut out: Vec<(f64, u64, Map<String, Value>)> = vec![(0.0, 0, Map::new()); 3];
        let s = self.scan.lock().unwrap();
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

    fn fold(&mut self, id: &str, m: &Message, cutoff_buckets: f64) {
        if !self.seen_older.insert(hash_id(id)) {
            return;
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
    }

    fn merge_old_file(&mut self, local: HashMap<String, Message>, cutoff_raw: f64, cutoff_buckets: f64) {
        for (id, m) in local {
            if m.t >= cutoff_raw {
                if self.seen_older.contains(&hash_id(&id)) {
                    continue;
                }
                if self.messages.get(&id).is_some_and(|o| o.tokens.output >= m.tokens.output) {
                    continue;
                }
                self.messages.insert(id, m);
            } else if !self.messages.contains_key(&id) {
                self.fold(&id, &m, cutoff_buckets);
            }
        }
    }

    fn evict_older(&mut self, cutoff_raw: f64, cutoff_buckets: f64) {
        let old_ids: Vec<String> =
            self.messages.iter().filter(|(_, m)| m.t < cutoff_raw).map(|(k, _)| k.clone()).collect();
        for id in old_ids {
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

    fn parse_line(&mut self, line: &[u8], stem: &str) -> Option<(String, Message)> {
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
                self.titles.insert(sid.to_string(), t.to_string());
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
            self.folders.entry(sid.to_string()).or_insert_with(|| cwd.to_string());
        }
        let model = self.intern(model);
        let session = self.intern(sid);
        Some((id.to_string(), Message { t, model, tokens, session }))
    }

    fn line(&mut self, line: &[u8], stem: &str) {
        let Some((id, mut msg)) = self.parse_line(line, stem) else { return };
        if self.seen_older.contains(&hash_id(&id)) {
            return;
        }
        let old = self.messages.get(&id);
        if old.is_some_and(|o| o.tokens.output >= msg.tokens.output) {
            return;
        }
        if msg.t == 0.0
            && let Some(o) = old
        {
            msg.t = o.t;
        }
        self.messages.insert(id, msg);
    }

    fn line_into(&mut self, line: &[u8], stem: &str, target: &mut HashMap<String, Message>) {
        let Some((id, mut msg)) = self.parse_line(line, stem) else { return };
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
            let s = c.scan.lock().unwrap();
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
}

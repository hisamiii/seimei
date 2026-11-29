//! Persistent disk cache for Antigravity transcript token tallies.
//! Keyed by (inode, length, mtime, day start) so unchanged transcripts skip re-parsing across restarts.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::cost::Spend;

const CACHE_VERSION: u32 = 1;

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    ino: u64,
    len: u64,
    mtime: i64,
    #[serde(default)]
    mtime_nsec: i64,
    start: i64,
    spend: Spend,
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    files: HashMap<PathBuf, Entry>,
}

#[derive(Deserialize)]
struct PlannerLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    created_at: Option<String>,
    step_index: Option<u64>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
}

fn has_bytes(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn load_cache(path: &Path) -> Option<CacheFile> {
    let bytes = std::fs::read(path).ok()?;
    let cache: CacheFile = serde_json::from_slice(&bytes).ok()?;
    (cache.version == CACHE_VERSION).then_some(cache)
}

fn save_cache(path: &Path, files: &HashMap<PathBuf, Entry>) {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    let n = WRITES.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{n}", std::process::id()));
    let cache = CacheFile { version: CACHE_VERSION, files: files.clone() };
    let Ok(buf) = serde_json::to_vec(&cache) else { return };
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
    }
}

/// Persistent per-transcript tally cache for Antigravity brain logs.
pub struct AgyUsageCache {
    path: PathBuf,
    files: HashMap<PathBuf, Entry>,
    #[cfg(test)]
    scans: usize,
}

impl AgyUsageCache {
    /// Load cached transcript summaries from `path`, starting empty if missing or corrupt.
    pub fn open(path: PathBuf) -> AgyUsageCache {
        let files = load_cache(&path).map(|c| c.files).unwrap_or_default();
        AgyUsageCache {
            path,
            files,
            #[cfg(test)]
            scans: 0,
        }
    }

    /// Every session under `root` with steps since `start`, reusing cached entries when `(ino, len, mtime, start)` matches.
    pub fn since(&mut self, root: &Path, start: f64) -> Vec<(String, Spend)> {
        let start_sec = start as i64;
        let mut out = vec![];
        let mut seen = HashMap::new();
        let mut dirty = false;
        let prev_count = self.files.len();
        for e in std::fs::read_dir(root.join("brain")).into_iter().flatten().flatten() {
            let sid = e.file_name().to_string_lossy().into_owned();
            let path = root.join("brain").join(&sid).join(".system_generated/logs/transcript.jsonl");
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let mtime = meta.mtime();
            let mtime_nsec = meta.mtime_nsec();
            let changed = mtime as f64 + mtime_nsec as f64 * 1e-9;
            if changed < start {
                continue;
            }
            let (ino, len) = (meta.ino(), meta.len());
            let entry = match self.files.remove(&path) {
                Some(c) if (c.ino, c.len, c.mtime, c.mtime_nsec, c.start) == (ino, len, mtime, mtime_nsec, start_sec) => {
                    c
                }
                _ => {
                    dirty = true;
                    #[cfg(test)]
                    {
                        self.scans += 1;
                    }
                    let spend = scan_transcript(&path, start);
                    Entry { ino, len, mtime, mtime_nsec, start: start_sec, spend }
                }
            };
            if entry.spend.calls > 0 {
                out.push((sid, entry.spend.clone()));
            }
            seen.insert(path, entry);
        }
        if !self.files.is_empty() || seen.len() != prev_count {
            dirty = true;
        }
        self.files = seen;
        if dirty {
            save_cache(&self.path, &self.files);
        }
        out
    }
}

/// Tokens from `PLANNER_RESPONSE` steps at or after `start`, deduplicated by `step_index`.
fn scan_transcript(path: &Path, start: f64) -> Spend {
    let Ok(file) = File::open(path) else { return Spend::default() };
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut steps: BTreeMap<u64, [u64; 3]> = BTreeMap::new();
    let mut i = 0u64;
    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
        if n == 0 {
            break;
        }
        let idx = i;
        i += 1;
        if !has_bytes(&buf, b"\"PLANNER_RESPONSE\"") {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<PlannerLine>(buf.trim_ascii()) else { continue };
        if v.kind.as_deref() != Some("PLANNER_RESPONSE") {
            continue;
        }
        let t = v.created_at.as_deref().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
        if t.is_none_or(|t| (t.timestamp_millis() as f64 / 1000.0) < start) {
            continue;
        }
        let tokens = [
            v.input_tokens.unwrap_or(0),
            v.output_tokens.unwrap_or(0),
            v.cache_read_tokens.unwrap_or(0),
        ];
        if tokens == [0; 3] {
            continue;
        }
        // A step written twice keeps its last line; a step without an index counts on its own.
        steps.insert(v.step_index.unwrap_or(u64::MAX - idx), tokens);
    }
    let mut s = Spend::default();
    for [input, output, cache_read] in steps.into_values() {
        s.calls += 1;
        s.input += input;
        s.output += output;
        s.cache_read += cache_read;
        s.context += input + cache_read;
    }
    s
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
        assert_eq!(c.scans, 1);
        assert_eq!(std::fs::metadata(&cache_path).unwrap().permissions().mode() & 0o777, 0o600);

        // Second call hits in-memory cache without re-scanning.
        let rows = c.since(&root, day);
        assert_eq!(rows[0].1.output, 50);
        assert_eq!(c.scans, 1);

        // Reload from disk (simulated restart): skips scanning unchanged transcript.
        let mut c2 = AgyUsageCache::open(cache_path.clone());
        let rows = c2.since(&root, day);
        assert_eq!(rows[0].1.output, 50);
        assert_eq!(c2.scans, 0);

        // Appending a new step invalidates the entry and updates the cache on disk.
        std::fs::write(&transcript, format!("{}\n{}\n", step(1, 50), step(2, 75))).unwrap();
        let rows = c2.since(&root, day);
        assert_eq!((rows[0].1.calls, rows[0].1.output), (2, 125));
        assert_eq!(c2.scans, 1);

        // Corrupt cache file falls back cleanly to rescanning.
        std::fs::write(&cache_path, "{broken").unwrap();
        let mut c3 = AgyUsageCache::open(cache_path.clone());
        let rows = c3.since(&root, day);
        assert_eq!(rows[0].1.output, 125);
        assert_eq!(c3.scans, 1);

        let _ = std::fs::remove_dir_all(&base);
    }
}

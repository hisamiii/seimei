//! What this server's agent use would cost at pay-as-you-go API prices.
//! Reads every transcript in the harness's folder (seimei, shikigami and the user's own sessions), counts each API message once by its id (resumed sessions repeat messages) and prices it with the harness's table.
//! Other machines on the same account are not included.

use std::collections::{HashMap, HashSet, VecDeque};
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

/// Published API prices (USD per million tokens: input, 5m write, 1h write, cache read, output) for non-default harnesses.
pub const EXTRA_PRICES_CHECKED: &str = "2026-11-29";
pub const EXTRA_PRICES: [(&str, [f64; 5]); 31] = [
    ("gemini-4-neon", [2.0, 2.0, 2.0, 0.2, 12.0]),
    ("gemini-4-hydrogen", [0.5, 0.5, 0.5, 0.05, 3.0]),
    ("gemini-4-pro", [2.0, 2.0, 2.0, 0.2, 12.0]),
    ("gemini-4-flash", [0.3, 0.3, 0.3, 0.03, 2.5]),
    ("gemini-3.8-flash", [0.3, 0.3, 0.3, 0.03, 2.5]),
    ("gemini-3.5-pro", [2.0, 2.0, 2.0, 0.2, 12.0]),
    ("gemini-3.5-flash", [0.3, 0.3, 0.3, 0.03, 2.5]),
    ("gemini-3.1-pro", [2.0, 2.0, 2.0, 0.2, 12.0]),
    ("gemini-3-pro", [2.0, 2.0, 2.0, 0.2, 12.0]),
    ("gemini-3-flash", [0.3, 0.3, 0.3, 0.03, 2.5]),
    ("gemini-2.5-pro", [1.25, 1.25, 1.25, 0.125, 10.0]),
    ("gemini-2.5-flash-lite", [0.1, 0.1, 0.1, 0.01, 0.4]),
    ("gemini-2.5-flash", [0.3, 0.3, 0.3, 0.03, 2.5]),
    ("gpt-5.6-luna", [1.75, 1.75, 1.75, 0.175, 14.0]),
    ("gpt-5.4", [2.5, 2.5, 2.5, 0.25, 15.0]),
    ("gpt-5.3-codex-mini", [0.25, 0.25, 0.25, 0.025, 2.0]),
    ("gpt-5.3-codex", [1.75, 1.75, 1.75, 0.175, 14.0]),
    ("gpt-5.2-codex", [1.75, 1.75, 1.75, 0.175, 14.0]),
    ("gpt-5.2", [1.75, 1.75, 1.75, 0.175, 14.0]),
    ("gpt-5.1-codex-mini", [0.25, 0.25, 0.25, 0.025, 2.0]),
    ("gpt-5.1-codex", [1.25, 1.25, 1.25, 0.125, 10.0]),
    ("gpt-5-codex", [1.25, 1.25, 1.25, 0.125, 10.0]),
    ("gpt-5-mini", [0.25, 0.25, 0.25, 0.025, 2.0]),
    ("gpt-5-nano", [0.05, 0.05, 0.05, 0.005, 0.4]),
    ("gpt-5", [1.25, 1.25, 1.25, 0.125, 10.0]),
    ("o4-mini", [1.1, 1.1, 1.1, 0.275, 4.4]),
    ("o3-mini", [1.1, 1.1, 1.1, 0.275, 4.4]),
    ("o3", [2.0, 2.0, 2.0, 0.5, 8.0]),
    ("gpt-4.1-mini", [0.4, 0.4, 0.4, 0.1, 1.6]),
    ("gpt-4.1", [2.0, 2.0, 2.0, 0.5, 8.0]),
    ("gpt-oss-120b", [0.15, 0.15, 0.15, 0.015, 0.6]),
];

const US_ONLY: f64 = 1.1;
const WEB_SEARCH: f64 = 10.0 / 1000.0;
const RESCAN: f64 = 10.0;
/// Raw messages stay for 24 hours; 24h-14d messages roll up into hourly buckets, and older ones fold into all-time totals.
const RETAIN_RAW: f64 = 86400.0;
const RETAIN_BUCKETS: f64 = 14.0 * 86400.0;
const BUCKET_SECS: i64 = 3600;
const CACHE_VERSION: u32 = 3;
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

    /// Construct token counts without harness-specific modifiers.
    pub fn basic(input: u64, output: u64, cache_read: u64, cache_write: u64) -> Tokens {
        Tokens { input, output, cache_read, cache_write, ..Tokens::default() }
    }
}

/// The price row for a model id across all supported harnesses: the longest matching prefix that ends a version number.
pub fn price_for(model: &str) -> Option<(&'static str, [f64; 5])> {
    let mb = model.as_bytes();
    let ends = |k: &str| {
        let kb = k.as_bytes();
        mb.len() >= kb.len()
            && mb[..kb.len()].eq_ignore_ascii_case(kb)
            && mb.get(kb.len()).is_none_or(|&b| !b.is_ascii_digit() && b != b'.')
    };
    PRICES.iter().chain(EXTRA_PRICES.iter()).filter(|(k, _)| ends(k)).max_by_key(|(k, _)| k.len()).copied()
}

/// Whether `key` is a known price-table key across any supported harness.
pub fn is_priced(key: &str) -> bool {
    PRICES.iter().chain(EXTRA_PRICES.iter()).any(|(k, _)| *k == key)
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

/// (USD, the price row used) for one API message; unknown models cost 0.
pub fn cost(model: &str, u: &Tokens) -> (f64, Option<&'static str>) {
    let Some((key, p)) = effective_prices(model, u) else { return (0.0, None) };
    let w5 = u.write_5m.unwrap_or(u.cache_write);
    let tokens = [u.input, w5, u.write_1h, u.cache_read, u.output];
    let mut usd = tokens.iter().zip(p).map(|(&n, price)| n as f64 * price).sum::<f64>() / 1e6;
    if u.us {
        usd *= US_ONLY;
    }
    (usd + u.web as f64 * WEB_SEARCH, Some(key))
}

/// API-equivalent USD saved by reading `u.cache_read` tokens from cache instead of paying uncached input rates.
pub fn cache_saved_usd(model: &str, u: &Tokens) -> f64 {
    if u.cache_read == 0 {
        return 0.0;
    }
    let Some((_, p)) = effective_prices(model, u) else { return 0.0 };
    let mut saved = (p[0] - p[3]).max(0.0) * u.cache_read as f64 / 1e6;
    if u.us {
        saved *= US_ONLY;
    }
    saved
}

/// One chronological turn used for cache invalidation and TTL telemetry.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct CacheTurn {
    pub t: f64,
    pub model: String,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub write_1h: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub write_5m: u64,
    pub output: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compacted: bool,
}

/// Aggregated prompt-cache metrics over a window (hour, day, or week).
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct CacheAgg {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub write_1h: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub write_5m: u64,
    #[serde(default)]
    pub saved_usd: f64,
    pub continuing_turns: u64,
    pub rebuilds: u64,
    pub ttl: u64,
    pub idle: u64,
    pub mid_context: u64,
    pub compact: u64,
    pub eviction: u64,
    /// Kaplan-Meier survival samples `(gap_sec, survived)` for implicit LRU caches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub survival: Vec<(u32, bool)>,
}

impl CacheAgg {
    pub fn merge(&mut self, other: &CacheAgg) {
        self.input += other.input;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.write_1h += other.write_1h;
        self.write_5m += other.write_5m;
        self.saved_usd += other.saved_usd;
        self.continuing_turns += other.continuing_turns;
        self.rebuilds += other.rebuilds;
        self.ttl += other.ttl;
        self.idle += other.idle;
        self.mid_context += other.mid_context;
        self.compact += other.compact;
        self.eviction += other.eviction;
        self.survival.extend_from_slice(&other.survival);
        const MAX_SURVIVAL: usize = 2000;
        if self.survival.len() > MAX_SURVIVAL {
            let drop_n = self.survival.len() - MAX_SURVIVAL;
            self.survival.drain(..drop_n);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.input == 0 && self.cache_read == 0 && self.cache_write == 0 && self.continuing_turns == 0
    }

    /// Serialize this aggregate as the Cache section payload for one scope.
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
            "ttl_kind": ttl_kind,
            "hit_rate": r4(hit_rate),
            "saved_usd": r2(self.saved_usd),
            "continuing_turns": self.continuing_turns,
            "rebuilds": self.rebuilds,
            "invalidation_rate": r4(inv_rate),
            "explicit_ttl_sec": explicit_ttl_sec,
            "observed_median_sec": observed_median_sec.map(f64::round),
            "min_miss_sec": min_miss_sec.map(f64::round),
            "max_hit_sec": max_hit_sec.map(f64::round),
            "causes": {
                "ttl": self.ttl,
                "idle": self.idle,
                "mid_context": self.mid_context,
                "compact": self.compact,
                "eviction": self.eviction,
            },
            "flagged_sessions": flagged,
        })
    }
}

/// Non-increasing PAVA isotonic regression 50% survival estimate across `(gap_sec, hit)` observations.
/// Cache probes are current-status data: a hit means `TTL >= gap`, a miss means `TTL < gap`.
pub fn pava_survival(obs: &[(u32, bool)]) -> (Option<f64>, Option<f64>, Option<f64>) {
    if obs.is_empty() {
        return (None, None, None);
    }
    let mut sorted = obs.to_vec();
    sorted.sort_unstable_by_key(|&(g, _)| g);
    let max_hit = sorted.iter().rev().find(|&&(_, hit)| hit).map(|&(g, _)| g as f64);
    let min_miss = sorted
        .iter()
        .find(|&&(g, hit)| !hit && g >= 60)
        .or_else(|| sorted.iter().find(|&&(_, hit)| !hit))
        .map(|&(g, _)| g as f64);

    struct Block {
        min_t: f64,
        max_t: f64,
        hits: u64,
        count: u64,
    }
    impl Block {
        fn rate(&self) -> f64 {
            self.hits as f64 / self.count as f64
        }
    }

    let mut blocks: Vec<Block> = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let t = sorted[i].0;
        let mut hits = 0u64;
        let mut count = 0u64;
        while i < sorted.len() && sorted[i].0 == t {
            if sorted[i].1 {
                hits += 1;
            }
            count += 1;
            i += 1;
        }
        let mut b = Block { min_t: t as f64, max_t: t as f64, hits, count };
        // Pool adjacent blocks while the right block has a higher hit rate than the left.
        while let Some(last) = blocks.last() {
            if b.hits * last.count > last.hits * b.count {
                let prev = blocks.pop().unwrap();
                b = Block {
                    min_t: prev.min_t,
                    max_t: b.max_t,
                    hits: prev.hits + b.hits,
                    count: prev.count + b.count,
                };
            } else {
                break;
            }
        }
        blocks.push(b);
    }

    let median = match blocks.iter().position(|b| b.rate() < 0.5) {
        None => None,
        Some(0) => max_hit.map(|_| blocks[0].min_t),
        Some(k) => {
            let hi = &blocks[k - 1];
            let lo = &blocks[k];
            let hi_r = hi.rate();
            let lo_r = lo.rate();
            let t_hi = hi.max_t;
            let t_lo = lo.min_t;
            if (hi_r - 0.5).abs() < f64::EPSILON {
                Some(t_hi)
            } else if t_lo - t_hi > t_hi.max(600.0) {
                // Skip interpolating across an unbracketed long idle gap (e.g. an overnight miss).
                None
            } else {
                let frac = (hi_r - 0.5) / (hi_r - lo_r);
                Some(t_hi + frac * (t_lo - t_hi))
            }
        }
    };
    (median, min_miss, max_hit)
}

/// Maximum prior turn prompt sizes retained since the last compaction to detect stale-replica hits.
const PRIOR_TOTALS_CAP: usize = 256;

fn track_prior_total(prior: &mut VecDeque<u64>, prev: Option<&CacheTurn>, cur: &CacheTurn) {
    let total_in = cur.input + cur.cache_read + cur.cache_write;
    let compacted = cur.compacted
        || (total_in > 0
            && prev.is_some_and(|p| {
                let prev_total = p.input + p.cache_read + p.cache_write;
                prev_total >= 4_000 && total_in * 2 < prev_total
            }));
    if compacted {
        prior.clear();
    }
    if total_in > 0 {
        if prior.len() >= PRIOR_TOTALS_CAP {
            prior.pop_front();
        }
        prior.push_back(total_in);
    }
}

fn record_turn(
    prev: Option<&CacheTurn>,
    cur: &CacheTurn,
    prior_totals: &VecDeque<u64>,
    explicit_ttl: bool,
    out: &mut CacheAgg,
) {
    let total_in = cur.input + cur.cache_read + cur.cache_write;
    let tok = Tokens {
        input: cur.input,
        output: cur.output,
        cache_read: cur.cache_read,
        cache_write: cur.cache_write,
        write_5m: (cur.write_5m > 0).then_some(cur.write_5m),
        write_1h: cur.write_1h,
        ..Tokens::default()
    };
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

    // Compaction: explicit boundary or total prompt dropped by more than half.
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

    let hit = cur.cache_read >= (prev_total as f64 * 0.9) as u64 || prev_total.saturating_sub(cur.cache_read) <= 4_096;
    if hit {
        if !explicit_ttl && (1.0..=86_400.0).contains(&gap) {
            out.survival.push((gap.round() as u32, true));
        }
        return;
    }

    // A non-compaction prompt shrink signals a real client-side prefix change rather than cache eviction.
    let prefix_shrank = total_in.saturating_add(2049) < prev_total;
    // A globally-hot static system prompt (a few thousand tokens) still hits after full session eviction.
    let full_miss = cur.cache_read < 1_024
        || cur.cache_read * 10 < prev_total
        || (cur.cache_read <= 10_240 && cur.cache_read * 5 < prev_total);
    // Upstream stale-replica hits land on an earlier turn's prefill boundary (`prior_total + 1`, within +-2 tokens).
    let stale_replica =
        !full_miss && prior_totals.iter().any(|&pt| cur.cache_read.abs_diff(pt.saturating_add(1)) <= 2);

    out.rebuilds += 1;
    if prefix_shrank {
        out.mid_context += 1;
    } else if !full_miss {
        if stale_replica {
            out.eviction += 1;
        } else {
            out.mid_context += 1;
        }
    } else if explicit_ttl {
        let ttl_sec = if p.write_1h > 0 || cur.write_1h > 0 { 3600.0 } else { 300.0 };
        if gap >= ttl_sec * 0.95 {
            out.ttl += 1;
        } else {
            out.eviction += 1;
        }
    } else {
        if (1.0..=86_400.0).contains(&gap) {
            out.survival.push((gap.round() as u32, false));
        }
        if gap >= 300.0 {
            out.idle += 1;
        } else {
            out.eviction += 1;
        }
    }
}

/// Fold one session's chronological turns at or after `start` into `out`, using the turn before `start` as baseline.
pub fn fold_turns_since(turns: &[CacheTurn], start: f64, explicit_ttl: bool, out: &mut CacheAgg) {
    let mut prev: Option<&CacheTurn> = None;
    let mut prior_totals: VecDeque<u64> = VecDeque::new();
    for cur in turns {
        if cur.input == 0 && cur.cache_read == 0 && cur.cache_write == 0 && cur.output == 0 {
            continue;
        }
        if cur.t >= start {
            record_turn(prev, cur, &prior_totals, explicit_ttl, out);
        }
        track_prior_total(&mut prior_totals, prev, cur);
        prev = Some(cur);
    }
}

/// Roll one session's chronological turns in `[start, end)` into hourly `CacheAgg` buckets.
pub fn build_hourly_cache(turns: &[CacheTurn], start: f64, end: f64, explicit_ttl: bool) -> Vec<(i64, CacheAgg)> {
    let mut by_hour: HashMap<i64, CacheAgg> = HashMap::new();
    let mut prev: Option<&CacheTurn> = None;
    let mut prior_totals: VecDeque<u64> = VecDeque::new();
    for cur in turns {
        if cur.input == 0 && cur.cache_read == 0 && cur.cache_write == 0 && cur.output == 0 {
            continue;
        }
        if cur.t >= start && cur.t < end {
            let hour = (cur.t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
            record_turn(prev, cur, &prior_totals, explicit_ttl, by_hour.entry(hour).or_default());
        }
        track_prior_total(&mut prior_totals, prev, cur);
        prev = Some(cur);
    }
    let mut out: Vec<(i64, CacheAgg)> = by_hour.into_iter().filter(|(_, v)| !v.is_empty()).collect();
    out.sort_by_key(|(h, _)| *h);
    out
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
    pub(crate) fn add(&mut self, usd: f64, u: &Tokens) {
        self.usd += usd;
        self.calls += 1;
        self.context += u.context();
        self.input += u.input;
        self.output += u.output;
        self.cache_read += u.cache_read;
        self.cache_write += u.cache_write;
    }

    pub(crate) fn merge(&mut self, other: &Spend) {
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
    #[serde(default)]
    first_ts: f64,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    messages: HashMap<String, CachedMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    buckets: Vec<BucketEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cache_buckets: Vec<(i64, CacheAgg)>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    compacts: HashMap<String, Vec<f64>>,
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
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    models: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    spans: HashMap<String, (f64, f64)>,
}

fn update_span(map: &mut HashMap<String, (f64, f64)>, sid: &str, t: f64) {
    if t <= 0.0 {
        return;
    }
    map.entry(sid.to_string()).and_modify(|(a, b)| {
        *a = a.min(t);
        *b = b.max(t);
    }).or_insert((t, t));
}

fn message_to_turn(t: f64, model: &str, tokens: &Tokens, compacted: bool) -> CacheTurn {
    CacheTurn {
        t,
        model: model.to_string(),
        input: tokens.input,
        cache_read: tokens.cache_read,
        cache_write: tokens.cache_write,
        write_1h: tokens.write_1h,
        write_5m: tokens.write_5m.unwrap_or(if tokens.write_1h == 0 { tokens.cache_write } else { 0 }),
        output: tokens.output,
        compacted,
    }
}

fn turns_with_compacts(mut items: Vec<(f64, String, Tokens)>, compacts: &[f64]) -> Vec<CacheTurn> {
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut prev_t: Option<f64> = None;
    items
        .into_iter()
        .map(|(t, model, tokens)| {
            let compacted = prev_t.is_some_and(|pt| compacts.iter().any(|&ct| ct >= pt && ct <= t));
            prev_t = Some(t);
            message_to_turn(t, &model, &tokens, compacted)
        })
        .collect()
}

fn merge_cache_buckets(target: &mut Vec<(i64, CacheAgg)>, added: Vec<(i64, CacheAgg)>) {
    for (hour, agg) in added {
        if let Some((_, existing)) = target.iter_mut().find(|(h, _)| *h == hour) {
            existing.merge(&agg);
        } else {
            target.push((hour, agg));
        }
    }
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
        let mut evicted_by_sid: HashMap<String, Vec<(f64, String, Tokens)>> = HashMap::new();
        for id in old_ids {
            if let Some(cm) = self.messages.remove(&id) {
                changed = true;
                self.folded_ids.push(hash_id(&id));
                let (usd, key) = cost(&cm.model, &cm.tokens);
                let model_key = key.unwrap_or(&cm.model);
                if cm.t >= cutoff_buckets {
                    let hour = (cm.t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
                    self.add_bucket(hour, &cm.session, model_key, usd, &cm.tokens);
                    evicted_by_sid.entry(cm.session).or_default().push((cm.t, cm.model, cm.tokens));
                } else {
                    self.older_by_model.entry(model_key.to_string()).or_default().add(usd, &cm.tokens);
                    self.older_sessions.entry(cm.session).or_default().add(usd, &cm.tokens);
                }
            }
        }
        for (sid, items) in evicted_by_sid {
            let compacts = self.compacts.get(&sid).map_or(&[][..], Vec::as_slice);
            let turns = turns_with_compacts(items, compacts);
            let buckets = build_hourly_cache(&turns, cutoff_buckets, cutoff_raw, true);
            merge_cache_buckets(&mut self.cache_buckets, buckets);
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
        let before_cb = self.cache_buckets.len();
        self.cache_buckets.retain(|(h, _)| (*h as f64) >= cutoff_buckets);
        if self.cache_buckets.len() != before_cb {
            changed = true;
        }
        for v in self.compacts.values_mut() {
            v.retain(|&t| t >= cutoff_raw);
        }
        self.compacts.retain(|_, v| !v.is_empty());
        changed
    }
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    files: HashMap<PathBuf, FileEntry>,
}

fn load_cache(path: &Path) -> Option<CacheFile> {
    let file = File::open(path).ok()?;
    let cache: CacheFile = serde_json::from_reader(BufReader::new(file)).ok()?;
    (cache.version == CACHE_VERSION).then_some(cache)
}

#[derive(Serialize)]
struct CacheFileRef<'a> {
    version: u32,
    files: &'a HashMap<PathBuf, FileEntry>,
}

fn save_cache(path: &Path, files: &HashMap<PathBuf, FileEntry>) -> bool {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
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
    /// Hourly cache telemetry for 24h..14d messages.
    cache_buckets: HashMap<i64, CacheAgg>,
    /// Recent compaction timestamps by session id (for `<24h` raw turn classification).
    compacts: HashMap<String, Vec<f64>>,
    /// Messages older than RETAIN_BUCKETS, folded by price-row key (or raw model id) and by session id.
    older_by_model: HashMap<Arc<str>, Spend>,
    older_sessions: HashMap<Arc<str>, Spend>,
    /// Hashed message ids already folded into buckets or older_*, so resumed sessions do not double-count them.
    seen_older: HashSet<u64>,
    /// Shared strings for model names and session ids.
    interned: HashSet<Arc<str>>,
    /// Session titles (from /rename or the peer name), folders, latest model, and time span.
    titles: HashMap<String, String>,
    folders: HashMap<String, String>,
    models: HashMap<String, String>,
    spans: HashMap<String, (f64, f64)>,
    first_ts: f64,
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
                let mut local_compacts: HashMap<String, Vec<f64>> = HashMap::new();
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
                        s.line_into(line, &stem, &mut local, &mut local_titles, &mut local_folders, &mut local_compacts);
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
                for (sid, ts) in local_compacts {
                    entry.compacts.entry(sid.clone()).or_default().extend_from_slice(&ts);
                    s.compacts.entry(sid).or_default().extend(ts);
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

    pub fn model(&self, session: &str) -> Option<String> {
        let mut st = self.state.lock().unwrap();
        st.ensure_loaded(self.cache_path.as_deref()).models.get(session).cloned()
    }

    pub fn span(&self, session: &str) -> Option<(f64, f64)> {
        let mut st = self.state.lock().unwrap();
        st.ensure_loaded(self.cache_path.as_deref()).spans.get(session).copied()
    }

    pub fn first_ts(&self) -> Option<f64> {
        let mut st = self.state.lock().unwrap();
        let t = st.ensure_loaded(self.cache_path.as_deref()).first_ts;
        (t > 0.0).then_some(t)
    }

    /// Cache telemetry for messages at or after `start`, combining hourly cache buckets with raw recent turns.
    pub fn cache_summary(&self, start: f64) -> CacheAgg {
        let mut st = self.state.lock().unwrap();
        let s = st.ensure_loaded(self.cache_path.as_deref());
        let mut agg = CacheAgg::default();
        for (&hour, b) in &s.cache_buckets {
            if (hour as f64) >= start {
                agg.merge(b);
            }
        }
        let mut by_sid: HashMap<&str, Vec<(f64, String, Tokens)>> = HashMap::new();
        for m in s.messages.values() {
            by_sid.entry(m.session.as_ref()).or_default().push((m.t, m.model.to_string(), m.tokens.clone()));
        }
        for (sid, items) in by_sid {
            let compacts = s.compacts.get(sid).map_or(&[][..], Vec::as_slice);
            let turns = turns_with_compacts(items, compacts);
            fold_turns_since(&turns, start, true, &mut agg);
        }
        agg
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
        let first = (s.first_ts > 0.0).then_some(s.first_ts);
        let mut doc = json!({
            "type": "cost", "harness": crate::workers::harness::KIND, "day_start": day, "week_start": week,
            "has_weekly_quota": resets_at.is_some(),
            "first_ts": first,
            "prices_checked": PRICES_CHECKED,
            "scanned": s.scanned,
            "note": format!("{} on this server only; other machines on the account are not included.", crate::workers::harness::TITLE),
        });
        for ((name, _), (usd, messages, mut models)) in periods.iter().zip(out) {
            for row in models.values_mut() {
                row["usd"] = json!(round(row["usd"].as_f64().unwrap_or(0.0)));
            }
            let mut unpriced: Vec<&String> = models.keys().filter(|k| !is_priced(k)).collect();
            unpriced.sort();
            doc[name] = json!({"usd": round(usd), "messages": messages, "models": models, "unpriced": unpriced});
        }
        doc
    }
}

fn has(line: &[u8], what: &[u8]) -> bool {
    memchr::memmem::find(line, what).is_some()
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

    fn note_first_ts(&mut self, t: f64) {
        if t > 0.0 && (self.first_ts == 0.0 || t < self.first_ts) {
            self.first_ts = t;
        }
    }

    fn rebuild_from_files(&mut self) {
        self.messages.clear();
        self.msg_owner.clear();
        self.buckets.clear();
        self.cache_buckets.clear();
        self.compacts.clear();
        self.older_by_model.clear();
        self.older_sessions.clear();
        self.seen_older.clear();
        self.titles.clear();
        self.folders.clear();
        self.models.clear();
        self.spans.clear();
        self.first_ts = 0.0;
        let files = std::mem::take(&mut self.files);
        for entry in files.values() {
            self.note_first_ts(entry.first_ts);
            self.seen_older.extend(entry.folded_ids.iter().copied());
            for (sid, t) in &entry.titles {
                self.titles.insert(sid.clone(), t.clone());
            }
            for (sid, cwd) in &entry.folders {
                self.folders.entry(sid.clone()).or_insert_with(|| cwd.clone());
            }
            for (sid, model) in &entry.models {
                self.models.insert(sid.clone(), model.clone());
            }
            for (sid, &(a, b)) in &entry.spans {
                update_span(&mut self.spans, sid, a);
                update_span(&mut self.spans, sid, b);
            }
            for (sid, ts) in &entry.compacts {
                self.compacts.entry(sid.clone()).or_default().extend_from_slice(ts);
            }
            for (hour, agg) in &entry.cache_buckets {
                self.cache_buckets.entry(*hour).or_default().merge(agg);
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
        for (path, entry) in &files {
            for (id, cm) in &entry.messages {
                if self.seen_older.contains(&hash_id(id)) {
                    continue;
                }
                if self.messages.get(id).is_some_and(|o| o.tokens.output >= cm.tokens.output) {
                    continue;
                }
                self.note_first_ts(cm.t);
                update_span(&mut self.spans, &cm.session, cm.t);
                if !cm.model.is_empty() {
                    self.models.insert(cm.session.clone(), cm.model.clone());
                }
                let model = self.intern(&cm.model);
                let session = self.intern(&cm.session);
                self.msg_owner.insert(id.clone(), path.clone());
                self.messages.insert(id.clone(), Message { t: cm.t, model, tokens: cm.tokens.clone(), session });
            }
        }
        self.files = files;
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
        let mut folded_by_sid: HashMap<String, Vec<(f64, String, Tokens)>> = HashMap::new();
        for (id, mut m) in local {
            if m.t > 0.0 {
                self.note_first_ts(m.t);
                if entry.first_ts == 0.0 || m.t < entry.first_ts {
                    entry.first_ts = m.t;
                }
                update_span(&mut self.spans, &m.session, m.t);
                update_span(&mut entry.spans, &m.session, m.t);
            }
            if !m.model.is_empty() {
                self.models.insert(m.session.to_string(), m.model.to_string());
                entry.models.insert(m.session.to_string(), m.model.to_string());
            }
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
                if m.t >= cutoff_buckets {
                    folded_by_sid.entry(m.session.to_string()).or_default().push((m.t, m.model.to_string(), m.tokens));
                }
            }
        }
        for (sid, items) in folded_by_sid {
            let compacts = entry.compacts.get(&sid).map_or(&[][..], Vec::as_slice);
            let turns = turns_with_compacts(items, compacts);
            let buckets = build_hourly_cache(&turns, cutoff_buckets, cutoff_raw, true);
            for (h, agg) in &buckets {
                self.cache_buckets.entry(*h).or_default().merge(agg);
            }
            merge_cache_buckets(&mut entry.cache_buckets, buckets);
        }
    }

    fn evict_older(&mut self, cutoff_raw: f64, cutoff_buckets: f64) {
        let old_ids: Vec<String> =
            self.messages.iter().filter(|(_, m)| m.t < cutoff_raw).map(|(k, _)| k.clone()).collect();
        let mut evicted_by_sid: HashMap<String, Vec<(f64, String, Tokens)>> = HashMap::new();
        for id in old_ids {
            self.msg_owner.remove(&id);
            if let Some(m) = self.messages.remove(&id)
                && self.fold(&id, &m, cutoff_buckets)
                && m.t >= cutoff_buckets
            {
                evicted_by_sid.entry(m.session.to_string()).or_default().push((m.t, m.model.to_string(), m.tokens));
            }
        }
        for (sid, items) in evicted_by_sid {
            let compacts = self.compacts.get(&sid).map_or(&[][..], Vec::as_slice);
            let turns = turns_with_compacts(items, compacts);
            for (h, agg) in build_hourly_cache(&turns, cutoff_buckets, cutoff_raw, true) {
                self.cache_buckets.entry(h).or_default().merge(&agg);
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
        self.cache_buckets.retain(|&h, _| (h as f64) >= cutoff_buckets);
        for v in self.compacts.values_mut() {
            v.retain(|&t| t >= cutoff_raw);
        }
        self.compacts.retain(|_, v| !v.is_empty());
    }

    fn parse_line(
        &mut self,
        line: &[u8],
        stem: &str,
        titles: &mut HashMap<String, String>,
        folders: &mut HashMap<String, String>,
        compacts: &mut HashMap<String, Vec<f64>>,
    ) -> Option<(String, Message)> {
        // Most of a transcript is tool output: parse only the lines that can count.
        if !has(line, b"\"usage\"")
            && !has(line, b"\"custom-title\"")
            && !has(line, b"\"agent-name\"")
            && !has(line, b"\"compact_boundary\"")
        {
            return None;
        }
        let Ok(d) = serde_json::from_slice::<Value>(line) else { return None };
        let sid = d["sessionId"].as_str().unwrap_or(stem);
        if d["type"] == "system" && d["subtype"] == "compact_boundary" {
            let t = d["timestamp"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|t| t.timestamp_millis() as f64 / 1000.0)
                .unwrap_or(0.0);
            if t > 0.0 {
                compacts.entry(sid.to_string()).or_default().push(t);
            }
            return None;
        }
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
        compacts: &mut HashMap<String, Vec<f64>>,
    ) {
        let Some((id, mut msg)) = self.parse_line(line, stem, titles, folders, compacts) else { return };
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

    #[test]
    fn multi_harness_pricing_and_cache_savings_handle_known_and_unknown_models() {
        let tok = Tokens::basic(1_000_000, 500_000, 2_000_000, 0);
        // Gemini 4 Neon: $2 in, $0.20 cache read, $12 out -> $2 + $0.40 + $6 = $8.40.
        let (usd, key) = cost("gemini-4-neon-high", &tok);
        assert_eq!(key, Some("gemini-4-neon"));
        assert!((usd - 8.4).abs() < 1e-6, "got {usd}");
        // Saved: ($2 - $0.20) * 2M = $3.60.
        let saved = cache_saved_usd("gemini-4-neon-high", &tok);
        assert!((saved - 3.6).abs() < 1e-6, "got {saved}");

        // Codex GPT-5.3: $1.75 in, $0.175 cache read, $14 out -> $1.75 + $0.35 + $7 = $9.10.
        let (usd, key) = cost("gpt-5.3-codex", &tok);
        assert_eq!(key, Some("gpt-5.3-codex"));
        assert!((usd - 9.1).abs() < 1e-6, "got {usd}");

        // Version boundary: gpt-5 must not match an unpriced gpt-5.9 model.
        let (usd, key) = cost("gpt-5.9-unpriced", &tok);
        assert_eq!((usd, key), (0.0, None));
        assert_eq!(cache_saved_usd("gpt-5.9-unpriced", &tok), 0.0);
    }

    #[test]
    fn pava_survival_computes_median_and_ignores_overnight_gaps() {
        let obs = vec![
            (60, true),
            (120, true),
            (180, true),
            (240, true),
            (300, true),
            (420, false),
            (480, true),
            (600, true),
            (720, false),
            (900, true),
            (960, false),
            (1200, false),
            (1800, false),
        ];
        // PAVA pools [420..600] to 2/3 and [720..900] to 1/2, then drops to 0 at 960.
        let (med, min_miss, max_hit) = pava_survival(&obs);
        assert_eq!(med, Some(900.0));
        assert_eq!(min_miss, Some(420.0));
        assert_eq!(max_hit, Some(900.0));

        // Bracketed crossing interpolates linearly between the last >= 0.5 block and first < 0.5 block.
        let (med, min_miss, max_hit) = pava_survival(&[
            (60, true),
            (300, true),
            (600, true),
            (900, false),
            (1200, false),
        ]);
        assert_eq!(med, Some(750.0));
        assert_eq!(min_miss, Some(900.0));
        assert_eq!(max_hit, Some(600.0));

        // Overnight miss far above max_hit must not inflate median into hours.
        let (med, min_miss, max_hit) = pava_survival(&[
            (60, true),
            (120, true),
            (240, false),
            (300, false),
            (600, true),
            (1200, true),
            (1800, true),
            (14400, false),
        ]);
        assert_eq!(med, None);
        assert_eq!(min_miss, Some(240.0));
        assert_eq!(max_hit, Some(1800.0));

        // All-hit sample has no median yet but reports max_hit.
        let (med, min_miss, max_hit) = pava_survival(&[(60, true), (300, true), (600, true)]);
        assert_eq!((med, min_miss, max_hit), (None, None, Some(600.0)));
    }

    #[test]
    fn cache_classifier_separates_all_four_invalidation_causes() {
        let turn = |t: f64, inp: u64, cr: u64, cw: u64, w1h: u64, compacted: bool| CacheTurn {
            t,
            model: "gemini-4-neon-high".into(),
            input: inp,
            cache_read: cr,
            cache_write: cw,
            write_1h: w1h,
            write_5m: 0,
            output: 200,
            compacted,
        };
        // Implicit LRU stream: normal hit, mid-context partial miss, short-gap eviction, idle miss, compaction.
        let lru_turns = vec![
            turn(1000.0, 50_000, 0, 0, 0, false),
            turn(1060.0, 2_000, 50_000, 0, 0, false),      // hit (60s)
            turn(1120.0, 20_000, 32_000, 0, 0, false),     // mid-context partial miss
            turn(1150.0, 54_000, 0, 0, 0, false),          // eviction (30s full miss)
            turn(1800.0, 56_000, 0, 0, 0, false),          // idle (650s full miss)
            turn(1820.0, 12_000, 0, 0, 0, true),           // compaction (excluded from survival)
        ];
        let mut lru = CacheAgg::default();
        fold_turns_since(&lru_turns, 0.0, false, &mut lru);
        assert_eq!(lru.continuing_turns, 5);
        assert_eq!(lru.rebuilds, 4);
        assert_eq!((lru.idle, lru.mid_context, lru.compact, lru.eviction), (1, 1, 1, 1));
        // Compaction must not enter PAVA survival samples; only hit(60), evict(30), idle(650).
        assert_eq!(lru.survival, vec![(60, true), (30, false), (650, false)]);

        // Explicit 1h TTL stream: miss past 1h is ttl, miss at 10m is eviction.
        let exp_turns = vec![
            turn(1000.0, 2_000, 0, 50_000, 50_000, false),
            turn(1600.0, 2_000, 0, 52_000, 52_000, false), // 600s < 1h -> eviction
            turn(5400.0, 2_000, 0, 54_000, 54_000, false), // 3800s >= 1h -> ttl
        ];
        let mut exp = CacheAgg::default();
        fold_turns_since(&exp_turns, 0.0, true, &mut exp);
        assert_eq!((exp.ttl, exp.eviction, exp.rebuilds), (1, 1, 2));
        let j = exp.to_json(true, vec![]);
        assert_eq!(j["ttl_kind"], "explicit");
        assert_eq!(j["explicit_ttl_sec"], 3600);
    }

    #[test]
    fn system_prompt_only_cache_read_counts_as_full_miss() {
        let turn = |t: f64, inp: u64, cr: u64| CacheTurn {
            t,
            model: "gemini-4-neon-high".into(),
            input: inp,
            cache_read: cr,
            cache_write: 0,
            write_1h: 0,
            write_5m: 0,
            output: 200,
            compacted: false,
        };
        // 400k -> 5,614 cache read after 600s is only the static system prompt: full idle miss, not mid-context.
        let turns = vec![turn(1000.0, 400_000, 0), turn(1600.0, 396_000, 5_614)];
        let mut agg = CacheAgg::default();
        fold_turns_since(&turns, 0.0, false, &mut agg);
        assert_eq!((agg.idle, agg.mid_context, agg.eviction, agg.rebuilds), (1, 0, 0, 1));
        assert_eq!(agg.survival, vec![(600, false)]);
    }

    #[test]
    fn cache_classifier_separates_stale_replicas_from_mid_context_and_prefix_shrinks() {
        let turn = |t: f64, inp: u64, cr: u64, compacted: bool| CacheTurn {
            t,
            model: "gemini-4-neon-high".into(),
            input: inp,
            cache_read: cr,
            cache_write: 0,
            write_1h: 0,
            write_5m: 0,
            output: 200,
            compacted,
        };

        // Partial drops matching an earlier turn's `prior_total + 1` (within +-2) classify as eviction, not mid_context.
        let stale_turns = vec![
            turn(1000.0, 48_681, 0, false),         // total = 48,681
            turn(1020.0, 31_319, 48_681, false),    // total = 80,000 (hit)
            turn(1040.0, 29_909, 80_000, false),    // total = 109,909 (hit)
            turn(1045.0, 100_932, 48_682, false),   // exact prior_total + 1 -> eviction (stale replica)
            turn(1055.0, 10_000, 149_614, false),   // total = 159,614 (hit)
            turn(1060.0, 82_000, 79_999, false),    // prior_total + 1 - 2 -> eviction (within +-2)
            turn(1070.0, 10_000, 161_999, false),   // total = 171,999 (hit)
            turn(1075.0, 70_000, 109_912, false),   // prior_total + 1 + 2 -> eviction (within +-2)
            turn(1085.0, 10_000, 179_912, false),   // total = 189,912 (hit)
            turn(1090.0, 95_000, 100_000, false),   // matches no prior total -> true mid_context
        ];
        let mut agg = CacheAgg::default();
        fold_turns_since(&stale_turns, 0.0, false, &mut agg);
        assert_eq!((agg.eviction, agg.mid_context, agg.idle, agg.compact, agg.rebuilds), (3, 1, 0, 0, 4));
        // Only the 5 hits enter PAVA survival; stale-replica and mid_context partial drops stay out.
        assert_eq!(agg.survival, vec![(20, true), (20, true), (10, true), (10, true), (10, true)]);

        // build_hourly_cache tracks prior totals across the start boundary and classifies stale replicas identically.
        let hourly = build_hourly_cache(&stale_turns, 1042.0, 2000.0, false);
        assert_eq!(hourly.len(), 1);
        assert_eq!((hourly[0].1.eviction, hourly[0].1.mid_context, hourly[0].1.rebuilds), (3, 1, 4));

        // Compaction clears the prior-totals window so pre-compaction sizes cannot mask post-compaction mid_context drops.
        let compact_turns = vec![
            turn(2000.0, 48_681, 0, false),         // pre-compaction total = 48,681
            turn(2010.0, 51_319, 48_681, false),    // total = 100,000 (hit)
            turn(2020.0, 20_000, 0, true),          // compaction resets prior_totals
            turn(2030.0, 50_000, 20_000, false),    // total = 70,000 (hit)
            turn(2040.0, 30_000, 48_682, false),    // matches pre-compaction total only -> mid_context
        ];
        let mut post_compact = CacheAgg::default();
        fold_turns_since(&compact_turns, 0.0, false, &mut post_compact);
        assert_eq!((post_compact.compact, post_compact.mid_context, post_compact.eviction), (1, 1, 0));

        // Non-compaction prompt shrink (`cur_total + 2049 < prev_total`) classifies as mid_context even on full miss.
        let shrink_turns = vec![
            turn(3000.0, 49_273, 0, false),         // total = 49,273
            turn(3294.0, 33_136, 0, false),         // 294s gap, prompt shrank > 2049 -> mid_context (not eviction)
            turn(3900.0, 25_000, 0, false),         // 606s gap, prompt shrank > 2049 -> mid_context (not idle)
        ];
        let mut shrink = CacheAgg::default();
        fold_turns_since(&shrink_turns, 0.0, false, &mut shrink);
        assert_eq!(
            (shrink.mid_context, shrink.eviction, shrink.idle, shrink.compact, shrink.rebuilds),
            (2, 0, 0, 0, 2)
        );
        assert!(shrink.survival.is_empty());
    }
}

//! What this server's agent use would cost at pay-as-you-go API prices.
//! Reads every transcript in the harness's folder (seimei, shikigami and the user's own sessions), counts each API message once by its id (resumed sessions repeat messages) and prices it with the harness's table.
//! Other machines on the same account are not included.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{Datelike, Local, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::usage_cache::{
    BUCKET_SECS, HarnessRollup, ParsedFile, SessionInfo, TranscriptCache, collect_jsonl,
};
use crate::util::{has_bytes, now, parse_rfc3339};

pub use crate::workers::harness::{PRICES, PRICES_CHECKED};
use crate::workers::harness::{FAST, LONG};

/// Published API prices (USD per million tokens: input, 5m write, 1h write, cache read, output) for non-default harnesses.
pub const EXTRA_PRICES_CHECKED: &str = "2026-12-23";
pub const EXTRA_PRICES: [(&str, [f64; 5]); 33] = [
    ("gemini-4-neon", [3.0, 3.0, 3.0, 0.15, 15.0]),
    ("gemini-4-helium", [1.5, 1.5, 1.5, 0.075, 7.5]),
    ("gemini-helium", [1.5, 1.5, 1.5, 0.075, 7.5]),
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

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_zero_f64(x: &f64) -> bool {
    *x == 0.0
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

/// One chronological turn used for cost, cache invalidation and TTL telemetry.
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
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub usd: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sid: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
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
        let usd = if self.usd > 0.0 { self.usd } else { computed };
        (usd, key.unwrap_or(&self.model).to_string(), tok)
    }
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

/// Maximum prior turn prompt snapshots retained since the last compaction to detect stale-replica hits and breakpoint lag.
const PRIOR_TOTALS_CAP: usize = 256;

fn track_prior_turn(prior: &mut VecDeque<(u64, u64)>, prev: Option<&CacheTurn>, cur: &CacheTurn) {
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
        prior.push_back((total_in, cur.output));
    }
}

fn record_turn(
    prev: Option<&CacheTurn>,
    cur: &CacheTurn,
    next: Option<&CacheTurn>,
    prior_turns: &VecDeque<(u64, u64)>,
    turn0_cold_cr: Option<u64>,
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

    // A non-compaction prompt shrink signals a real client-side prefix change rather than cache eviction.
    let prefix_shrank = total_in.saturating_add(2049) < prev_total;
    // Right after compaction, implicit block caches align the compacted prompt down to an 8192-token boundary.
    let post_compact_align = p.compacted
        && cur.cache_read > 0
        && cur.cache_read.is_multiple_of(8_192)
        && cur.cache_read == (prev_total / 8_192) * 8_192;
    // Implicit-TTL proxy sessions on explicit-breakpoint models lag one turn behind (`prior_total[-2] + prior_output[-2]`).
    let breakpoint_lag = !explicit_ttl
        && !prefix_shrank
        && cur.cache_read >= 1_024
        && crate::workers::harness::is_model(&cur.model)
        && prior_turns.len() >= 2
        && {
            let (pt2, po2) = prior_turns[prior_turns.len() - 2];
            cur.cache_read >= pt2.saturating_sub(256)
                && cur.cache_read <= pt2.saturating_add(po2).saturating_add(256)
        };
    let hit = cur.cache_read >= (prev_total as f64 * 0.9) as u64
        || prev_total.saturating_sub(cur.cache_read) <= 4_096
        || post_compact_align
        || breakpoint_lag;
    if hit {
        if !explicit_ttl && (1.0..=86_400.0).contains(&gap) {
            out.survival.push((gap.round() as u32, true));
        }
        return;
    }

    // A globally-hot static system prompt (matching turn-0 cold prompt) still hits after full eviction.
    let cold_static_hit =
        cur.cache_read <= 10_240 && turn0_cold_cr.is_some_and(|t0| cur.cache_read.abs_diff(t0) <= 64);
    let full_miss = cur.cache_read < 1_024
        || cur.cache_read * 10 < prev_total
        || (cur.cache_read <= 10_240 && cur.cache_read * 5 < prev_total)
        || cold_static_hit;
    // Upstream stale-replica hits land near an earlier turn's prefill boundary, or one 2049-token block below when the next turn rebounds.
    let next_rebounds = next.is_some_and(|n| {
        let same = cur.model.is_empty() || n.model.is_empty() || cur.model == n.model;
        same && n.cache_read >= prev_total.saturating_sub(2049)
    });
    let low_tol = if next_rebounds { 2049 } else { 4 };
    let stale_replica = !full_miss
        && prior_turns.iter().any(|&(pt, _)| {
            cur.cache_read >= pt.saturating_sub(low_tol) && cur.cache_read <= pt.saturating_add(3)
        });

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
    fold_turns_with_prev(None, turns, start, explicit_ttl, out);
}

/// Fold chronological turns at or after `start` into `out`, seeded with an optional preceding turn.
pub(crate) fn fold_turns_with_prev(
    seed: Option<&CacheTurn>,
    turns: &[CacheTurn],
    start: f64,
    explicit_ttl: bool,
    out: &mut CacheAgg,
) {
    let mut prev: Option<&CacheTurn> = None;
    let mut prior_turns: VecDeque<(u64, u64)> = VecDeque::new();
    let mut turn0_cold_cr: Option<u64> = None;
    let mut it = seed
        .into_iter()
        .chain(turns.iter())
        .filter(|c| !(c.input == 0 && c.cache_read == 0 && c.cache_write == 0 && c.output == 0))
        .peekable();
    while let Some(cur) = it.next() {
        let next = it.peek().copied();
        if seed.is_none() && prev.is_none() && cur.cache_read > 0 && cur.cache_read <= 10_240 {
            turn0_cold_cr = Some(cur.cache_read);
        }
        if cur.t >= start {
            record_turn(prev, cur, next, &prior_turns, turn0_cold_cr, explicit_ttl, out);
        }
        track_prior_turn(&mut prior_turns, prev, cur);
        prev = Some(cur);
    }
}

/// Roll one session's chronological turns in `[start, end)` into hourly `CacheAgg` buckets, seeded with an optional preceding turn.
pub(crate) fn build_hourly_cache_with_prev(
    seed: Option<&CacheTurn>,
    turns: &[CacheTurn],
    start: f64,
    end: f64,
    explicit_ttl: bool,
) -> Vec<(i64, CacheAgg)> {
    let mut by_hour: HashMap<i64, CacheAgg> = HashMap::new();
    let mut prev: Option<&CacheTurn> = None;
    let mut prior_turns: VecDeque<(u64, u64)> = VecDeque::new();
    let mut turn0_cold_cr: Option<u64> = None;
    let mut it = seed
        .into_iter()
        .chain(turns.iter())
        .filter(|c| !(c.input == 0 && c.cache_read == 0 && c.cache_write == 0 && c.output == 0))
        .peekable();
    while let Some(cur) = it.next() {
        let next = it.peek().copied();
        if seed.is_none() && prev.is_none() && cur.cache_read > 0 && cur.cache_read <= 10_240 {
            turn0_cold_cr = Some(cur.cache_read);
        }
        if cur.t >= start && cur.t < end {
            let hour = (cur.t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS;
            record_turn(prev, cur, next, &prior_turns, turn0_cold_cr, explicit_ttl, by_hour.entry(hour).or_default());
        }
        track_prior_turn(&mut prior_turns, prev, cur);
        prev = Some(cur);
    }
    let mut out: Vec<(i64, CacheAgg)> = by_hour.into_iter().filter(|(_, v)| !v.is_empty()).collect();
    out.sort_by_key(|(h, _)| *h);
    out
}

/// Roll one session's chronological turns in `[start, end)` into hourly `CacheAgg` buckets.
pub fn build_hourly_cache(turns: &[CacheTurn], start: f64, end: f64, explicit_ttl: bool) -> Vec<(i64, CacheAgg)> {
    build_hourly_cache_with_prev(None, turns, start, end, explicit_ttl)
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

struct CostInner {
    cache: TranscriptCache,
    scanned: f64,
}

/// Persistent API-equivalent cost and prompt-cache tracker for the built-in harness transcripts.
pub struct Cost {
    root: PathBuf,
    state: Mutex<CostInner>,
}

impl Cost {
    /// Over the harness's transcripts folder.
    pub fn new(projects: &Path) -> Cost {
        Cost {
            root: projects.to_path_buf(),
            state: Mutex::new(CostInner { cache: TranscriptCache::open(None, true, true), scanned: 0.0 }),
        }
    }

    /// Over the harness's transcripts folder, persisting per-file summaries to `cache_path`.
    /// Defers loading cost-cache.json until the first query so startup and idle runs hold no scan state in RAM.
    pub fn with_cache(projects: &Path, cache_path: PathBuf) -> Cost {
        Cost {
            root: projects.to_path_buf(),
            state: Mutex::new(CostInner { cache: TranscriptCache::open(Some(cache_path), true, true), scanned: 0.0 }),
        }
    }

    /// Drops the in-memory scan after two idle minutes once any dirty cache is saved to disk.
    pub fn evict_idle(&self) {
        self.state.lock().unwrap().cache.evict_idle();
    }

    /// Read what the transcripts gained since the last scan, at most every few seconds. Blocking: it reads files.
    pub fn refresh(&self) {
        let mut st = self.state.lock().unwrap();
        let at = now();
        if at - st.scanned < RESCAN {
            return;
        }
        let mut paths = vec![];
        collect_jsonl(&self.root, &mut paths);
        st.cache.sync(paths, parse_builtin_transcript);
        st.scanned = now();
    }

    /// Per session id, the spend of its messages in `[start, end)`.
    pub fn sessions(&self, start: f64, end: f64) -> HashMap<String, Spend> {
        self.state.lock().unwrap().cache.sessions_in(start, end)
    }

    pub fn title(&self, session: &str) -> Option<String> {
        self.state.lock().unwrap().cache.session_info(session).map(|i| i.title).filter(|s| !s.is_empty())
    }

    pub fn folder(&self, session: &str) -> Option<String> {
        self.state.lock().unwrap().cache.session_info(session).map(|i| i.cwd).filter(|s| !s.is_empty())
    }

    /// Multi-period cost, session, and cache rollups across all built-in harness transcripts.
    pub fn rollup(&self, day: f64, week: f64) -> HarnessRollup {
        self.state.lock().unwrap().cache.rollup(day, week)
    }

    /// Formats the legacy top-level cost summary from an already-computed rollup to avoid a second rollup pass.
    pub fn summary_from(&self, rollup: &HarnessRollup, day: f64, week: f64, has_weekly_quota: bool) -> Value {
        let scanned = self.state.lock().unwrap().scanned;
        json!({
            "type": "cost",
            "harness": crate::workers::harness::KIND,
            "day_start": day,
            "week_start": week,
            "has_weekly_quota": has_weekly_quota,
            "first_ts": rollup.first_ts,
            "prices_checked": PRICES_CHECKED,
            "scanned": scanned,
            "note": format!("{} on this server only; other machines on the account are not included.", crate::workers::harness::TITLE),
            "day": HarnessRollup::period_json(&rollup.day_models),
            "week": HarnessRollup::period_json(&rollup.week_models),
            "all": HarnessRollup::period_json(&rollup.all_models),
        })
    }

    /// Today, this week and all time: USD, messages and the per-model split, for the Usage tab.
    pub fn summary(&self, resets_at: Option<f64>) -> Value {
        let at = now();
        let (day, week) = (day_start(at), week_start(at, resets_at));
        let rollup = self.rollup(day, week);
        self.summary_from(&rollup, day, week, resets_at.is_some())
    }
}

fn parse_builtin_transcript(path: &Path, stem: &str) -> ParsedFile {
    let Ok(file) = File::open(path) else {
        return ParsedFile { sid: stem.to_string(), sessions: HashMap::new(), turns: vec![] };
    };
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut sessions: HashMap<String, SessionInfo> = HashMap::new();
    let mut compacts: HashMap<String, Vec<f64>> = HashMap::new();
    // Deduplicate streamed content blocks within the file by message id: highest output wins.
    let mut by_id: HashMap<String, (f64, String, String, Tokens)> = HashMap::new();

    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
        if n == 0 || !buf.ends_with(b"\n") {
            // Only whole lines; a line still being written is read next time.
            break;
        }
        let line = buf[..n - 1].strip_suffix(b"\r").unwrap_or(&buf[..n - 1]);
        // Most of a transcript is tool output: parse only the lines that can count.
        if !has_bytes(line, b"\"usage\"")
            && !has_bytes(line, b"\"custom-title\"")
            && !has_bytes(line, b"\"agent-name\"")
            && !has_bytes(line, b"\"compact_boundary\"")
        {
            continue;
        }
        let Ok(d) = serde_json::from_slice::<Value>(line) else { continue };
        let sid = d["sessionId"].as_str().unwrap_or(stem);
        if d["type"] == "system" && d["subtype"] == "compact_boundary" {
            let t = d["timestamp"].as_str().and_then(parse_rfc3339).unwrap_or(0.0);
            if t > 0.0 {
                compacts.entry(sid.to_string()).or_default().push(t);
            }
            continue;
        }
        if matches!(d["type"].as_str(), Some("custom-title" | "agent-name")) {
            if let Some(title) =
                [&d["customTitle"], &d["agentName"]].iter().find_map(|v| v.as_str().filter(|t| !t.is_empty()))
            {
                sessions.entry(sid.to_string()).or_default().title = title.to_string();
            }
            continue;
        }
        let m = &d["message"];
        let (Some(id), Some(u)) =
            (m["id"].as_str().filter(|i| !i.is_empty()), m.get("usage").filter(|u| u.is_object()))
        else {
            continue;
        };
        let model = m["model"].as_str().unwrap_or("");
        if model.starts_with('<') {
            continue;
        }
        let tokens = Tokens::from_json(u);
        let mut t = d["timestamp"].as_str().and_then(parse_rfc3339).unwrap_or(0.0);
        if let Some(cwd) = d["cwd"].as_str().filter(|c| !c.is_empty()) {
            let info = sessions.entry(sid.to_string()).or_default();
            if info.cwd.is_empty() {
                info.cwd = cwd.to_string();
            }
        }
        if let Some(old) = by_id.get(id) {
            if old.3.output >= tokens.output {
                continue;
            }
            if t == 0.0 {
                t = old.0;
            }
        }
        by_id.insert(id.to_string(), (t, sid.to_string(), model.to_string(), tokens));
    }

    let mut by_sid: HashMap<String, Vec<(String, f64, String, Tokens)>> = HashMap::new();
    for (id, (t, sid, model, tokens)) in by_id {
        by_sid.entry(sid).or_default().push((id, t, model, tokens));
    }
    let mut turns = Vec::new();
    for (sid, mut items) in by_sid {
        items.sort_by(|a, b| a.1.total_cmp(&b.1));
        let c_ts = compacts.get(&sid).map_or(&[][..], Vec::as_slice);
        let mut prev_t: Option<f64> = None;
        for (id, t, model, tokens) in items {
            let compacted = prev_t.is_some_and(|pt| c_ts.iter().any(|&ct| ct >= pt && ct <= t));
            prev_t = Some(t);
            let (usd, _) = cost(&model, &tokens);
            let write_5m = tokens.write_5m.unwrap_or(if tokens.write_1h == 0 { tokens.cache_write } else { 0 });
            turns.push(CacheTurn {
                t,
                model,
                input: tokens.input,
                cache_read: tokens.cache_read,
                cache_write: tokens.cache_write,
                write_1h: tokens.write_1h,
                write_5m,
                output: tokens.output,
                compacted,
                usd,
                sid: sid.clone(),
                msg_id: id,
            });
        }
    }
    turns.sort_by(|a, b| a.t.total_cmp(&b.t));
    ParsedFile { sid: stem.to_string(), sessions, turns }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage_cache::{IDLE_EVICT, RETAIN_RAW, has_valid_cache};
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::time::{Duration, Instant};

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

        // Only the <24h message stays in recent_turns; mid goes to hourly, old to older_*.
        {
            let st = c.state.lock().unwrap();
            let files = st.cache.files.as_ref().unwrap();
            assert_eq!(files.values().map(|e| e.recent_turns.len()).sum::<usize>(), 1);
            assert!(files.values().any(|e| e.recent_turns.iter().any(|t| t.msg_id == "m-new-1")));
            assert_eq!(files.values().map(|e| e.hourly.len()).sum::<usize>(), 1);
            assert_eq!(files.values().map(|e| e.folded_ids.len()).sum::<usize>(), 3);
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
        #[cfg(unix)]
        let meta1 = std::fs::metadata(&cache_path).unwrap();
        #[cfg(unix)]
        assert_eq!(meta1.permissions().mode() & 0o777, 0o600);

        let resets = Some(at + 4.0 * 86400.0);
        let mut sum1 = c1.summary(resets);
        sum1["scanned"] = json!(0);
        let sess1 = c1.sessions(0.0, f64::INFINITY);

        // Reload from disk cache and refresh: unchanged files are skipped and cache is not rewritten.
        let c2 = Cost::with_cache(&projects, cache_path.clone());
        assert!(c2.state.lock().unwrap().cache.files.is_none());
        c2.refresh();
        {
            let st = c2.state.lock().unwrap();
            let files = st.cache.files.as_ref().unwrap();
            assert_eq!(files.values().map(|e| e.recent_turns.len()).sum::<usize>(), 1);
            assert_eq!(files.values().map(|e| e.hourly.len()).sum::<usize>(), 1);
            assert_eq!(files.values().map(|e| e.folded_ids.len()).sum::<usize>(), 2);
        }
        #[cfg(unix)]
        let meta2 = std::fs::metadata(&cache_path).unwrap();
        #[cfg(unix)]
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
        assert!(has_valid_cache(&cache_path));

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
        c.state.lock().unwrap().scanned = 0.0;
        c.refresh();

        // Only b's Entry should still own m-shared; evicting past 24h must fold it once.
        {
            let mut st = c.state.lock().unwrap();
            let files = st.cache.files.as_ref().unwrap();
            assert!(!files[&a].recent_turns.iter().any(|t| t.msg_id == "m-shared"));
            assert!(files[&b].recent_turns.iter().any(|t| t.msg_id == "m-shared"));
            let future_raw = at + 2.0 * RETAIN_RAW;
            let future_buckets = at + RETAIN_RAW;
            st.cache.force_evict_and_save(future_raw, future_buckets);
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
        c2.state.lock().unwrap().scanned = 0.0;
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
        assert!(c.state.lock().unwrap().cache.files.is_none());
        c.refresh();
        assert!(c.state.lock().unwrap().cache.files.is_some());

        let resets = Some(at + 4.0 * 86400.0);
        let mut sum_before = c.summary(resets);
        sum_before["scanned"] = json!(0);
        let sess_before = c.sessions(0.0, f64::INFINITY);

        // Freshly used state must not be evicted yet.
        c.evict_idle();
        assert!(c.state.lock().unwrap().cache.files.is_some());

        // Mark dirty and remove the disk cache to verify eviction flushes dirty state before dropping RAM.
        std::fs::remove_file(&cache_path).unwrap();
        {
            let mut st = c.state.lock().unwrap();
            st.cache.dirty = true;
            if let Some(old_at) = Instant::now().checked_sub(IDLE_EVICT + Duration::from_secs(1)) {
                st.cache.last_used = Some(old_at);
            }
        }
        if c.state.lock().unwrap().cache.last_used.is_some_and(|t| t.elapsed() >= IDLE_EVICT) {
            c.evict_idle();
        } else {
            c.state.lock().unwrap().cache.evict_if_idle(Duration::ZERO);
        }
        assert!(c.state.lock().unwrap().cache.files.is_none());
        assert!(cache_path.is_file());

        // Next query reloads from cost-cache.json with identical totals and metadata.
        let mut sum_after = c.summary(resets);
        sum_after["scanned"] = json!(0);
        assert!(c.state.lock().unwrap().cache.files.is_some());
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
        // Gemini 4 Neon: $3 in, $0.15 cache read, $15 out -> $3 + $0.30 + $7.50 = $10.80.
        let (usd, key) = cost("gemini-4-neon-high", &tok);
        assert_eq!(key, Some("gemini-4-neon"));
        assert!((usd - 10.8).abs() < 1e-6, "got {usd}");
        // Saved: ($3 - $0.15) * 2M = $5.70.
        let saved = cache_saved_usd("gemini-4-neon-high", &tok);
        assert!((saved - 5.7).abs() < 1e-6, "got {saved}");

        // Gemini Helium: $1.50 in, $0.075 cache read, $7.50 out -> $1.50 + $0.15 + $3.75 = $5.40.
        let helium_row = [1.5, 1.5, 1.5, 0.075, 7.5];
        for model in ["gemini-helium-high", "gemini-helium-medium"] {
            assert_eq!(price_for(model), Some(("gemini-helium", helium_row)));
            let (usd, key) = cost(model, &tok);
            assert_eq!(key, Some("gemini-helium"));
            assert!((usd - 5.4).abs() < 1e-6, "got {usd}");
            // Saved: ($1.50 - $0.075) * 2M = $2.85.
            let saved = cache_saved_usd(model, &tok);
            assert!((saved - 2.85).abs() < 1e-6, "got {saved}");
        }
        assert_eq!(price_for("gemini-4-helium"), Some(("gemini-4-helium", helium_row)));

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
    fn gemini_4_neon_prices_flat_below_and_above_200k_context() {
        // No 200k 2x context cliff: the same row applies at any prompt size.
        for model in ["gemini-4-neon-high", "gemini-4-neon-medium", "gemini-4-neon-low", "gemini-4-neon-xhigh"] {
            assert_eq!(price_for(model), Some(("gemini-4-neon", [3.0, 3.0, 3.0, 0.15, 15.0])));
        }
        // 100k input + 50k output, well under 200k: $3 * 0.1 + $15 * 0.05 = $1.05.
        let small = Tokens::basic(100_000, 50_000, 0, 0);
        let (usd_small, _) = cost("gemini-4-neon-high", &small);
        assert!((usd_small - 1.05).abs() < 1e-6, "got {usd_small}");
        // 300k input + 50k output, over 200k: same flat rate -> $3 * 0.3 + $15 * 0.05 = $1.65.
        let large = Tokens::basic(300_000, 50_000, 0, 0);
        let (usd_large, _) = cost("gemini-4-neon-high", &large);
        assert!((usd_large - 1.65).abs() < 1e-6, "got {usd_large}");
        // The per-token input rate is identical on both sides of 200k.
        let rate_small = (usd_small - 50_000.0 * 15.0 / 1e6) / 100_000.0;
        let rate_large = (usd_large - 50_000.0 * 15.0 / 1e6) / 300_000.0;
        assert!((rate_small - rate_large).abs() < 1e-12, "input rate changed across 200k");
        assert!((rate_small - 3.0 / 1e6).abs() < 1e-12, "input rate is not $3/MTok");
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
            ..CacheTurn::default()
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
            output: 200,
            ..CacheTurn::default()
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
            output: 200,
            compacted,
            ..CacheTurn::default()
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

    #[test]
    fn cache_classifier_handles_widened_stale_replicas_cold_prompts_compact_align_and_breakpoint_lag() {
        let turn = |t: f64, model: &str, inp: u64, cr: u64, out: u64, compacted: bool| CacheTurn {
            t,
            model: model.into(),
            input: inp,
            cache_read: cr,
            output: out,
            compacted,
            ..CacheTurn::default()
        };

        // Stale replica tolerance covers [pt - 4, pt + 3], and [pt - 2049, pt + 3] when next rebounds >= prev_total - 2049.
        let stale = vec![
            turn(1000.0, "gemini-4-neon-high", 50_000, 0, 200, false),        // pt = 50_000
            turn(1010.0, "gemini-4-neon-high", 40_000, 50_000, 200, false),   // pt = 90_000 (hit)
            turn(1020.0, "gemini-4-neon-high", 50_000, 49_996, 200, false),   // pt - 4 -> eviction (stale replica)
            turn(1030.0, "gemini-4-neon-high", 10_000, 99_996, 200, false),   // pt = 109_996 (hit)
            turn(1040.0, "gemini-4-neon-high", 70_000, 47_951, 200, false),   // pt - 2049, next rebounds -> eviction
            turn(1050.0, "gemini-4-neon-high", 10_000, 108_000, 200, false),  // rebounds >= 109_996 - 2049
            turn(1060.0, "gemini-4-neon-high", 80_000, 47_951, 200, false),   // pt - 2049, no rebound -> mid_context
            turn(1070.0, "gemini-4-neon-high", 85_000, 47_951, 200, false),   // no rebound (47_951 < 118_000 - 2049)
        ];
        let mut s_agg = CacheAgg::default();
        fold_turns_since(&stale, 0.0, false, &mut s_agg);
        assert_eq!((s_agg.eviction, s_agg.mid_context), (2, 2));

        // Cold static system-prompt hit matching turn-0 (<= 10_240) counts as full_miss.
        let cold_t0 = vec![
            turn(2000.0, "gemini-4-neon-high", 35_000, 9_500, 200, false),    // turn-0 cold prompt cr = 9_500
            turn(2600.0, "gemini-4-neon-high", 36_000, 9_500, 200, false),    // 600s gap -> full idle miss, not mid_context
        ];
        let mut c0 = CacheAgg::default();
        fold_turns_since(&cold_t0, 0.0, false, &mut c0);
        assert_eq!((c0.idle, c0.mid_context, c0.rebuilds), (1, 0, 1));

        // Mid-context bust on a small prompt (16k -> 8k) stays mid_context, not full_miss.
        let small_mid = vec![
            turn(3000.0, "gemini-4-neon-high", 16_000, 0, 200, false),
            turn(3060.0, "gemini-4-neon-high", 10_000, 8_000, 200, false),
        ];
        let mut sm = CacheAgg::default();
        fold_turns_since(&small_mid, 0.0, false, &mut sm);
        assert_eq!((sm.mid_context, sm.eviction, sm.rebuilds), (1, 0, 1));

        // Mid-session seed must not be captured as turn-0 cold prompt.
        let seed_turn = turn(3500.0, "gemini-4-neon-high", 20_000, 8_000, 200, false);
        let after_seed = vec![turn(3560.0, "gemini-4-neon-high", 22_000, 8_000, 200, false)];
        let mut sd = CacheAgg::default();
        fold_turns_with_prev(Some(&seed_turn), &after_seed, 3550.0, false, &mut sd);
        assert_eq!((sd.mid_context, sd.eviction, sd.rebuilds), (1, 0, 1));

        // Post-compaction 8192-block alignment counts as hit, not mid_context.
        let align = vec![
            turn(4000.0, "gemini-4-neon-high", 120_000, 0, 200, false),
            turn(4020.0, "gemini-4-neon-high", 24_500, 0, 200, true),         // compacted total = 24_500
            turn(4030.0, "gemini-4-neon-high", 10_000, 16_384, 200, false),   // (24_500 / 8192) * 8192 = 16_384 -> hit
        ];
        let mut al = CacheAgg::default();
        fold_turns_since(&align, 0.0, false, &mut al);
        assert_eq!((al.compact, al.mid_context, al.eviction, al.rebuilds), (1, 0, 0, 1));

        // 1-turn breakpoint lag on explicit-breakpoint models via implicit-TTL proxy (`prior_total[-2] + prior_output[-2]`).
        let lag_model = crate::workers::harness::PRICES[0].0;
        let lag = vec![
            turn(5000.0, lag_model, 50_000, 0, 1_200, false),                 // [-2]: total=50_000, out=1_200
            turn(5010.0, lag_model, 30_000, 50_000, 300, false),              // [-1]: total=80_000
            turn(5020.0, lag_model, 32_000, 51_200, 200, false),              // cur: cr = 50_000 + 1_200 -> hit
        ];
        let mut lg = CacheAgg::default();
        fold_turns_since(&lag, 0.0, false, &mut lg);
        assert_eq!((lg.mid_context, lg.eviction, lg.rebuilds), (0, 0, 0));
    }
}

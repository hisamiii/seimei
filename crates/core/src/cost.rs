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
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::time::{Duration, Instant};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let d = std::env::temp_dir().join(format!("seimei-cost-{tag}-{}", crate::util::uuid4()));
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        fn write(&self, rel: &str, lines: &[String]) -> PathBuf {
            let p = self.0.join(rel);
            if let Some(par) = p.parent() { std::fs::create_dir_all(par).unwrap(); }
            std::fs::write(&p, lines.join("\n") + "\n").unwrap();
            p
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn msg_line(id: &str, session: &str, model: &str, input: u64, output: u64, t: f64) -> String {
        let ts = chrono::DateTime::from_timestamp(t as i64, 0).unwrap().to_rfc3339();
        json!({"sessionId": session, "timestamp": ts, "message": {"id": id, "model": model,
            "usage": {"input_tokens": input, "output_tokens": output, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}}}).to_string()
    }

    #[allow(clippy::too_many_arguments)]
    fn turn(t: f64, model: &str, input: u64, cache_read: u64, cache_write: u64, write_1h: u64, output: u64, compacted: bool) -> CacheTurn {
        CacheTurn { t, model: model.into(), input, cache_read, cache_write, write_1h, output, compacted, ..CacheTurn::default() }
    }

    fn fold(turns: &[CacheTurn], explicit: bool) -> CacheAgg {
        let mut agg = CacheAgg::default();
        fold_turns_since(turns, 0.0, explicit, &mut agg);
        agg
    }

    #[test]
    fn rollup_matches_full_and_dedupes_across_old_and_recent() {
        let d = TempDir::new("rollup");
        let (at, m) = (now(), PRICES[0].0);
        let (old_t, mid_t, recent_t) = (at - 30.0 * 86400.0, at - 2.0 * 86400.0, at - 60.0);
        d.write("old.jsonl", &[msg_line("m-old-1", "s-old", m, 1000, 10, old_t), msg_line("m-old-1", "s-old", m, 1000, 200, old_t), msg_line("m-old-2", "s-old", m, 500, 100, old_t)]);
        d.write("mid.jsonl", &[msg_line("m-mid-1", "s-mid", m, 800, 150, mid_t)]);
        d.write("recent.jsonl", &[msg_line("m-old-1", "s-old", m, 1000, 200, old_t), msg_line("m-mid-1", "s-mid", m, 800, 150, mid_t), msg_line("m-new-1", "s-new", m, 2000, 300, recent_t)]);

        let c = Cost::new(&d.0);
        c.refresh();
        {
            let st = c.state.lock().unwrap();
            let files = st.cache.files.as_ref().unwrap();
            assert_eq!(files.values().map(|e| e.recent_turns.len()).sum::<usize>(), 1);
            assert!(files.values().any(|e| e.recent_turns.iter().any(|t| t.msg_id == "m-new-1")));
            assert_eq!(files.values().map(|e| e.hourly.len()).sum::<usize>(), 1);
            assert_eq!(files.values().map(|e| e.folded_ids.len()).sum::<usize>(), 3);
        }
        let sum = c.summary(Some(at + 4.0 * 86400.0));
        assert_eq!((&sum["day"]["messages"], &sum["day"]["models"][m]["output"]), (&json!(1), &json!(300)));
        assert_eq!((&sum["week"]["messages"], &sum["week"]["models"][m]["output"]), (&json!(2), &json!(450)));
        assert_eq!((&sum["all"]["messages"], &sum["all"]["models"][m]["input"], &sum["all"]["models"][m]["output"]), (&json!(4), &json!(4300), &json!(750)));
        assert_eq!(c.sessions(at - 3600.0, f64::INFINITY)["s-new"].output, 300);
        let mid_h = ((mid_t as i64).div_euclid(BUCKET_SECS) * BUCKET_SECS) as f64;
        assert_eq!(c.sessions(mid_h - 3600.0, mid_h + 4.0 * 3600.0)["s-mid"].output, 150);
        let all = c.sessions(0.0, f64::INFINITY);
        assert_eq!((all.len(), all["s-old"].calls, all["s-old"].output, all["s-mid"].output, all["s-new"].output), (3, 2, 300, 150, 300));
    }

    #[test]
    fn cache_roundtrip_invalidation_corruption_and_idle_eviction() {
        let d = TempDir::new("cache");
        let (projects, cache_path) = (d.0.join("projects"), d.0.join("cost-cache.json"));
        let (at, m) = (now(), PRICES[0].0);
        let (old_t, mid_t, recent_t) = (at - 30.0 * 86400.0, at - 2.0 * 86400.0, at - 60.0);
        d.write("projects/old.jsonl", &[json!({"type": "custom-title", "sessionId": "s-old", "customTitle": "Old Title"}).to_string(), msg_line("m-old-1", "s-old", m, 1000, 200, old_t)]);
        d.write("projects/mid.jsonl", &[msg_line("m-mid-1", "s-mid", m, 800, 150, mid_t)]);
        let a_path = d.write("projects/recent.jsonl", &[msg_line("m-old-1", "s-old", m, 1000, 200, old_t), msg_line("m-new-1", "s-new", m, 2000, 300, recent_t)]);

        let c1 = Cost::with_cache(&projects, cache_path.clone());
        assert!(c1.state.lock().unwrap().cache.files.is_none());
        c1.refresh();
        #[cfg(unix)]
        let meta1 = std::fs::metadata(&cache_path).unwrap();
        #[cfg(unix)]
        assert_eq!(meta1.permissions().mode() & 0o777, 0o600);

        let resets = Some(at + 4.0 * 86400.0);
        let (mut sum1, sess1) = (c1.summary(resets), c1.sessions(0.0, f64::INFINITY));
        sum1["scanned"] = json!(0);

        // Reload skips unchanged files and preserves inode, totals, and titles.
        let c2 = Cost::with_cache(&projects, cache_path.clone());
        c2.refresh();
        #[cfg(unix)]
        assert_eq!(meta1.ino(), std::fs::metadata(&cache_path).unwrap().ino());
        let mut sum2 = c2.summary(resets);
        sum2["scanned"] = json!(0);
        assert_eq!((sum1, c2.title("s-old").as_deref()), (sum2, Some("Old Title")));
        assert_eq!(sess1["s-new"].output, c2.sessions(0.0, f64::INFINITY)["s-new"].output);

        // Idle eviction flushes dirty state and reloads cleanly.
        c2.evict_idle();
        assert!(c2.state.lock().unwrap().cache.files.is_some());
        std::fs::remove_file(&cache_path).unwrap();
        {
            let mut st = c2.state.lock().unwrap();
            st.cache.dirty = true;
            st.cache.last_used = Instant::now().checked_sub(IDLE_EVICT + Duration::from_secs(1));
        }
        if c2.state.lock().unwrap().cache.last_used.is_some_and(|t| t.elapsed() >= IDLE_EVICT) {
            c2.evict_idle();
        } else {
            c2.state.lock().unwrap().cache.evict_if_idle(Duration::ZERO);
        }
        assert!(c2.state.lock().unwrap().cache.files.is_none() && cache_path.is_file());
        assert_eq!(c2.title("s-old").as_deref(), Some("Old Title"));

        // Append, replace (new inode), delete, and corrupt cache recovery.
        let mut content = std::fs::read_to_string(&a_path).unwrap();
        content.push_str(&format!("{}\n", msg_line("m-new-2", "s-new", m, 500, 50, recent_t)));
        std::fs::write(&a_path, content).unwrap();
        let c3 = Cost::with_cache(&projects, cache_path.clone());
        c3.refresh();
        assert_eq!(c3.sessions(0.0, f64::INFINITY)["s-new"].output, 350);

        let tmp = projects.join("mid.tmp");
        std::fs::write(&tmp, msg_line("m-mid-new", "s-mid", m, 1000, 400, recent_t) + "\n").unwrap();
        std::fs::rename(&tmp, projects.join("mid.jsonl")).unwrap();
        let c4 = Cost::with_cache(&projects, cache_path.clone());
        c4.refresh();
        assert_eq!(c4.sessions(0.0, f64::INFINITY)["s-mid"].output, 400);

        std::fs::remove_file(projects.join("mid.jsonl")).unwrap();
        std::fs::write(&cache_path, b"{corrupt!").unwrap();
        let c5 = Cost::with_cache(&projects, cache_path.clone());
        c5.refresh();
        assert!(!c5.sessions(0.0, f64::INFINITY).contains_key("s-mid") && has_valid_cache(&cache_path));
    }

    #[test]
    fn dedupe_prevents_double_counting_across_eviction_restart_and_invalidation() {
        let d = TempDir::new("dedupe");
        let (projects, cache_path, at, m) = (d.0.join("projects"), d.0.join("cache.json"), now(), PRICES[0].0);
        let (recent_t, old_t) = (at - 60.0, at - 3.0 * 86400.0);
        let a = d.write("projects/a.jsonl", &[msg_line("m-shared", "s-1", m, 1000, 10, recent_t), msg_line("m-old", "s-old", m, 1000, 200, old_t)]);
        let c_file = d.write("projects/c.jsonl", &[msg_line("m-c", "s-c", m, 500, 50, old_t)]);
        let c = Cost::with_cache(&projects, cache_path.clone());
        c.refresh();

        let b = d.write("projects/b.jsonl", &[msg_line("m-shared", "s-1", m, 1000, 80, recent_t), msg_line("m-old", "s-old", m, 1000, 200, old_t), msg_line("m-b", "s-old", m, 500, 40, old_t)]);
        c.state.lock().unwrap().scanned = 0.0;
        c.refresh();
        {
            let mut st = c.state.lock().unwrap();
            let files = st.cache.files.as_ref().unwrap();
            assert!(!files[&a].recent_turns.iter().any(|t| t.msg_id == "m-shared") && files[&b].recent_turns.iter().any(|t| t.msg_id == "m-shared"));
            st.cache.force_evict_and_save(at + 2.0 * RETAIN_RAW, at + RETAIN_RAW);
        }
        std::fs::remove_file(&c_file).unwrap();
        d.write("projects/d.jsonl", &[msg_line("m-old", "s-old", m, 1000, 200, old_t)]);
        let reloaded = Cost::with_cache(&projects, cache_path);
        reloaded.refresh();
        let sess = reloaded.sessions(0.0, f64::INFINITY);
        assert_eq!((sess["s-1"].calls, sess["s-1"].output, sess["s-old"].calls, sess["s-old"].output), (1, 80, 2, 240));
    }

    #[test]
    fn multi_harness_pricing_flat_neon_and_cache_savings() {
        let tok = Tokens::basic(1_000_000, 500_000, 2_000_000, 0);
        for (model, want_key, want_usd, want_saved) in [
            ("gemini-4-neon-high", Some("gemini-4-neon"), 10.8, 5.7),
            ("gemini-helium-high", Some("gemini-helium"), 5.4, 2.85),
            ("gemini-helium-medium", Some("gemini-helium"), 5.4, 2.85),
            ("gpt-5.3-codex", Some("gpt-5.3-codex"), 9.1, 3.15),
            ("gpt-5.9-unpriced", None, 0.0, 0.0),
        ] {
            let (usd, key) = cost(model, &tok);
            assert_eq!(key, want_key, "{model}");
            assert!((usd - want_usd).abs() < 1e-6, "{model}: {usd}");
            assert!((cache_saved_usd(model, &tok) - want_saved).abs() < 1e-6, "{model}");
        }
        // Gemini 4 Neon has no 200k 2x cliff.
        for model in ["gemini-4-neon-high", "gemini-4-neon-medium", "gemini-4-neon-low", "gemini-4-neon-xhigh"] {
            assert_eq!(price_for(model), Some(("gemini-4-neon", [3.0, 3.0, 3.0, 0.15, 15.0])));
        }
        let (small, _) = cost("gemini-4-neon-high", &Tokens::basic(100_000, 50_000, 0, 0));
        let (large, _) = cost("gemini-4-neon-high", &Tokens::basic(300_000, 50_000, 0, 0));
        assert!((small - 1.05).abs() < 1e-6 && (large - 1.65).abs() < 1e-6);
    }

    #[test]
    fn pava_survival_computes_median_and_ignores_overnight_gaps() {
        assert_eq!(pava_survival(&[(60, true), (120, true), (180, true), (240, true), (300, true), (420, false), (480, true), (600, true), (720, false), (900, true), (960, false), (1200, false), (1800, false)]), (Some(900.0), Some(420.0), Some(900.0)));
        assert_eq!(pava_survival(&[(60, true), (300, true), (600, true), (900, false), (1200, false)]), (Some(750.0), Some(900.0), Some(600.0)));
        assert_eq!(pava_survival(&[(60, true), (120, true), (240, false), (300, false), (600, true), (1200, true), (1800, true), (14400, false)]), (None, Some(240.0), Some(1800.0)));
        assert_eq!(pava_survival(&[(60, true), (300, true), (600, true)]), (None, None, Some(600.0)));
    }

    #[test]
    fn cache_classifier_covers_all_causes_stale_replicas_cold_prompts_align_and_lag() {
        let g = "gemini-4-neon-high";
        let lru = fold(&[
            turn(1000.0, g, 50_000, 0, 0, 0, 200, false),
            turn(1060.0, g, 2_000, 50_000, 0, 0, 200, false),
            turn(1120.0, g, 20_000, 32_000, 0, 0, 200, false),
            turn(1150.0, g, 54_000, 0, 0, 0, 200, false),
            turn(1800.0, g, 56_000, 0, 0, 0, 200, false),
            turn(1820.0, g, 12_000, 0, 0, 0, 200, true),
        ], false);
        assert_eq!((lru.continuing_turns, lru.rebuilds, lru.idle, lru.mid_context, lru.compact, lru.eviction), (5, 4, 1, 1, 1, 1));
        assert_eq!(lru.survival, vec![(60, true), (30, false), (650, false)]);

        let exp = fold(&[
            turn(1000.0, g, 2_000, 0, 50_000, 50_000, 200, false),
            turn(1600.0, g, 2_000, 0, 52_000, 52_000, 200, false),
            turn(5400.0, g, 2_000, 0, 54_000, 54_000, 200, false),
        ], true);
        assert_eq!((exp.ttl, exp.eviction, exp.rebuilds), (1, 1, 2));
        let j = exp.to_json(true, vec![]);
        assert_eq!((&j["ttl_kind"], &j["explicit_ttl_sec"]), (&json!("explicit"), &json!(3600)));

        // System-prompt-only read & turn-0 cold prompt count as full idle miss.
        let sys = fold(&[turn(1000.0, g, 400_000, 0, 0, 0, 200, false), turn(1600.0, g, 396_000, 5_614, 0, 0, 200, false)], false);
        assert_eq!((sys.idle, sys.mid_context, sys.survival.as_slice()), (1, 0, &[(600, false)][..]));
        let c0 = fold(&[turn(2000.0, g, 35_000, 9_500, 0, 0, 200, false), turn(2600.0, g, 36_000, 9_500, 0, 0, 200, false)], false);
        assert_eq!((c0.idle, c0.mid_context, c0.rebuilds), (1, 0, 1));

        // Stale replicas (pt+-2, pt-4, pt-2049 with rebound) vs mid_context, hourly match, compact reset, prefix shrink.
        let stale = vec![
            turn(1000.0, g, 48_681, 0, 0, 0, 200, false),
            turn(1020.0, g, 31_319, 48_681, 0, 0, 200, false),
            turn(1040.0, g, 29_909, 80_000, 0, 0, 200, false),
            turn(1045.0, g, 100_932, 48_682, 0, 0, 200, false),
            turn(1055.0, g, 10_000, 149_614, 0, 0, 200, false),
            turn(1060.0, g, 82_000, 79_999, 0, 0, 200, false),
            turn(1070.0, g, 10_000, 161_999, 0, 0, 200, false),
            turn(1075.0, g, 70_000, 109_912, 0, 0, 200, false),
            turn(1085.0, g, 10_000, 179_912, 0, 0, 200, false),
            turn(1090.0, g, 95_000, 100_000, 0, 0, 200, false),
        ];
        let agg = fold(&stale, false);
        assert_eq!((agg.eviction, agg.mid_context, agg.rebuilds, agg.survival.len()), (3, 1, 4, 5));
        let hourly = build_hourly_cache(&stale, 1042.0, 2000.0, false);
        assert_eq!((hourly.len(), hourly[0].1.eviction, hourly[0].1.mid_context), (1, 3, 1));

        let wide = fold(&[
            turn(1000.0, g, 50_000, 0, 0, 0, 200, false),
            turn(1010.0, g, 40_000, 50_000, 0, 0, 200, false),
            turn(1020.0, g, 50_000, 49_996, 0, 0, 200, false),
            turn(1030.0, g, 10_000, 99_996, 0, 0, 200, false),
            turn(1040.0, g, 70_000, 47_951, 0, 0, 200, false),
            turn(1050.0, g, 10_000, 108_000, 0, 0, 200, false),
            turn(1060.0, g, 80_000, 47_951, 0, 0, 200, false),
            turn(1070.0, g, 85_000, 47_951, 0, 0, 200, false),
        ], false);
        assert_eq!((wide.eviction, wide.mid_context), (2, 2));

        let post_c = fold(&[
            turn(2000.0, g, 48_681, 0, 0, 0, 200, false),
            turn(2010.0, g, 51_319, 48_681, 0, 0, 200, false),
            turn(2020.0, g, 20_000, 0, 0, 0, 200, true),
            turn(2030.0, g, 50_000, 20_000, 0, 0, 200, false),
            turn(2040.0, g, 30_000, 48_682, 0, 0, 200, false),
        ], false);
        assert_eq!((post_c.compact, post_c.mid_context, post_c.eviction), (1, 1, 0));

        let shrink = fold(&[
            turn(3000.0, g, 49_273, 0, 0, 0, 200, false),
            turn(3294.0, g, 33_136, 0, 0, 0, 200, false),
            turn(3900.0, g, 25_000, 0, 0, 0, 200, false),
        ], false);
        assert_eq!((shrink.mid_context, shrink.eviction, shrink.idle, shrink.survival.len()), (2, 0, 0, 0));

        // Small mid-context, mid-session seed, post-compact 8192 align, and 1-turn breakpoint lag.
        assert_eq!(fold(&[turn(3000.0, g, 16_000, 0, 0, 0, 200, false), turn(3060.0, g, 10_000, 8_000, 0, 0, 200, false)], false).mid_context, 1);
        let mut sd = CacheAgg::default();
        fold_turns_with_prev(Some(&turn(3500.0, g, 20_000, 8_000, 0, 0, 200, false)), &[turn(3560.0, g, 22_000, 8_000, 0, 0, 200, false)], 3550.0, false, &mut sd);
        assert_eq!((sd.mid_context, sd.eviction), (1, 0));
        let al = fold(&[turn(4000.0, g, 120_000, 0, 0, 0, 200, false), turn(4020.0, g, 24_500, 0, 0, 0, 200, true), turn(4030.0, g, 10_000, 16_384, 0, 0, 200, false)], false);
        assert_eq!((al.compact, al.mid_context, al.rebuilds), (1, 0, 1));
        let lm = crate::workers::harness::PRICES[0].0;
        let lg = fold(&[turn(5000.0, lm, 50_000, 0, 0, 0, 1_200, false), turn(5010.0, lm, 30_000, 50_000, 0, 0, 300, false), turn(5020.0, lm, 32_000, 51_200, 0, 0, 200, false)], false);
        assert_eq!((lg.mid_context, lg.eviction, lg.rebuilds), (0, 0, 0));
    }
}

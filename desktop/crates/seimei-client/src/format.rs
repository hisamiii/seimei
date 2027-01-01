//! Formatting and deterministic visual identity helpers matching web/util.js.

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// The 11 Material 3 Expressive identity shapes, in the exact order of web/util.js.
pub const IDENTITY_SHAPES: [&str; 11] = [
    "cookie4",
    "cookie12",
    "cookie6",
    "sunny",
    "cookie9",
    "flower",
    "clover8",
    "clover4",
    "puffy-diamond",
    "gem",
    "pentagon",
];

pub fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Deterministic name hash matching `nameHash` in web/util.js.
/// Iterates Unicode scalar values and hashes each scalar's first UTF-16 code unit, matching JS `for (const c of s) c.charCodeAt(0)`.
pub fn name_hash(name: &str) -> u32 {
    let mut h: u32 = 0;
    let mut buf = [0u16; 2];
    for ch in name.chars() {
        let first = ch.encode_utf16(&mut buf)[0];
        h = h.wrapping_mul(101).wrapping_add(u32::from(first));
    }
    h
}

/// Identity shape name for an agent, worker, or thread.
pub fn shape_of(name: &str) -> &'static str {
    IDENTITY_SHAPES[(name_hash(name) as usize) % IDENTITY_SHAPES.len()]
}

/// Staggered animation phase in milliseconds matching `phaseOf` in web/util.js.
pub fn phase_ms(name: &str) -> u32 {
    let mut x = name_hash(name) ^ 736_562;
    x ^= x >> 16;
    x = x.wrapping_mul(0x045d_9f3b);
    x ^= x >> 16;
    (x % 96) * 50
}

/// Deterministic project tint index into `theme.tints` (0..10), matching `tint()` in web/agents.js (multiplier 31).
pub fn tint_index(name: &str) -> usize {
    let mut h: u32 = 0;
    let mut buf = [0u16; 2];
    for ch in name.chars() {
        let first = ch.encode_utf16(&mut buf)[0];
        h = h.wrapping_mul(31).wrapping_add(u32::from(first));
    }
    (h as usize) % 10
}

/// Short elapsed time: "now", "4m", "2h", "3d".
pub fn short_elapsed(ts_secs: f64, now: f64) -> String {
    if ts_secs <= 0.0 {
        return String::new();
    }
    let s = (now - ts_secs).max(0.0) as u64;
    if s < 60 {
        "now".into()
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86400 {
        format!("{}h", s / 3600)
    } else {
        format!("{}d", s / 86400)
    }
}

pub fn ago(ts_secs: f64, now: f64) -> String {
    let s = (now - ts_secs).max(0.0) as u64;
    if s < 60 {
        "just now".into()
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else if s < 86400 {
        format!("{}h ago", s / 3600)
    } else {
        format!("{}d ago", s / 86400)
    }
}

/// Compact duration: "12s", "40m", "1h 52m", "1h", "3d".
pub fn duration(sec: f64) -> String {
    let sec = sec.max(0.0);
    let s = sec.round() as u64;
    if s < 60 {
        return format!("{s}s");
    }
    let m = (sec / 60.0).round() as u64;
    if m < 60 {
        return format!("{m}m");
    }
    if m < 2880 {
        let h = m / 60;
        let rem = m % 60;
        return if rem > 0 { format!("{h}h {rem}m") } else { format!("{h}h") };
    }
    format!("{}d", (m as f64 / 1440.0).round() as u64)
}

/// Quota reset duration matching `fmtDur` in web/usage.js ("6m", "27h", "2d 3h").
pub fn usage_duration(sec: f64) -> String {
    let s = sec.max(0.0);
    if s < 60.0 {
        return format!("{}s", (s.round() as u64).max(1));
    }
    let mins = (s / 60.0).round() as u64;
    if mins < 60 {
        return format!("{mins}m");
    }
    let hrs = mins / 60;
    let rem_m = mins % 60;
    if hrs < 48 {
        return if rem_m > 0 && hrs < 12 { format!("{hrs}h {rem_m}m") } else { format!("{hrs}h") };
    }
    let days = hrs / 24;
    let rem_h = hrs % 24;
    if rem_h > 0 { format!("{days}d {rem_h}h") } else { format!("{days}d") }
}

/// Percentage formatted without trailing zeroes, matching `fmtPct` in web/util.js.
pub fn fmt_pct(utilization: f64) -> String {
    let pct = (utilization.max(0.0) * 100.0 * 100.0).round() / 100.0;
    let mut s = format!("{pct:.2}");
    let trimmed_len = s.trim_end_matches('0').trim_end_matches('.').len();
    s.truncate(trimmed_len);
    s.push('%');
    s
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes >= (1 << 20) {
        format!("{:.1} MB", bytes as f64 / (1u64 << 20) as f64)
    } else if bytes >= 1024 {
        format!("{} KB", ((bytes as f64 / 1024.0).round() as u64).max(1))
    } else {
        format!("{bytes} B")
    }
}

/// Formats an unsigned integer with US thousands commas (e.g. `1234` -> `"1,234"`).
fn fmt_int_commas(n: u64) -> String {
    let digits = n.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats a compact token count matching `tok()` in web/usage.js (e.g. "1.25B", "150M", "7.3M", "2k", "912").
pub fn fmt_tokens(n: u64) -> String {
    let v = n as f64;
    if v >= 1e9 {
        let mut s = if v >= 1e10 { format!("{:.1}", v / 1e9) } else { format!("{:.2}", v / 1e9) };
        let len = s.trim_end_matches('0').trim_end_matches('.').len();
        s.truncate(len);
        s.push('B');
        s
    } else if v >= 1e6 {
        if v >= 1e8 {
            format!("{:.0}M", v / 1e6)
        } else {
            let mut s = format!("{:.1}", v / 1e6);
            if s.ends_with(".0") {
                s.truncate(s.len() - 2);
            }
            s.push('M');
            s
        }
    } else if v >= 1e3 {
        format!("{}k", (v / 1e3).round() as u64)
    } else {
        n.to_string()
    }
}

/// Formats USD amount matching `usd()` in web/usage.js (`$12.44`, `$0.17`, `$1,234`).
pub fn fmt_usd(v: f64) -> String {
    if !v.is_finite() {
        return "$0.00".into();
    }
    let sign = if v < 0.0 { "-" } else { "" };
    let abs = v.abs();
    if abs >= 100.0 { format!("{sign}${}", fmt_int_commas(abs.round() as u64)) } else { format!("{sign}${abs:.2}") }
}

/// Formats estimated cache savings matching web/usage.js (`~$0`, `~$0.45`, `~$38`, `~$1,235`).
pub fn fmt_saved_usd(saved: f64) -> String {
    if !saved.is_finite() || saved <= 0.0 {
        return "~$0".into();
    }
    if saved < 1.0 { format!("~{}", fmt_usd(saved)) } else { format!("~${}", fmt_int_commas(saved.round() as u64)) }
}

/// Humanized present-participle verb phrase for a running tool, matching `doing()` in web/chat.js.
pub fn doing_phrase(name: &str) -> String {
    match name {
        "Bash" => "running a command".into(),
        "Read" => "reading a file".into(),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => "editing a file".into(),
        "Grep" | "Glob" => "searching the files".into(),
        "WebSearch" => "searching the web".into(),
        "WebFetch" => "opening a page".into(),
        "Agent" | "Task" => "running a subagent".into(),
        "mcp__shikigami__message_peer" => "messaging a peer".into(),
        "mcp__shikigami__broadcast_channel" => "broadcasting to a channel".into(),
        other => {
            let mut out = String::with_capacity(6 + other.len());
            out.push_str("using ");
            if other.starts_with("mcp__") {
                for ch in other.rsplit("__").next().unwrap_or(other).chars() {
                    out.push(if ch == '_' { ' ' } else { ch });
                }
            } else {
                out.push_str(other);
            }
            out
        }
    }
}

/// Uppercases the first Unicode character of a phrase.
pub fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            let rest = chars.as_str();
            let mut out = String::with_capacity(s.len());
            out.extend(first.to_uppercase());
            out.push_str(rest);
            out
        }
    }
}

/// Leading elapsed unit matching `elapsed(since).split(' ')[0]` in web/agents.js (`"42s"`, `"4m"`, `"1h"`).
pub fn elapsed_compact(since_secs: f64, now: f64) -> String {
    let s = (now - since_secs).max(0.0).floor() as u64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else {
        format!("{}h", s / 3600)
    }
}

/// Formats a timestamp as `"at <clock>"` today or `"on <D Mon> at <clock>"` another day, matching `at()` in web/util.js.
pub fn at_local(ts_secs: f64, now: f64) -> String {
    let a = local_tm(ts_secs as i64);
    let b = local_tm(now as i64);
    let clock = format_clock_tm(&a, prefers_24h_clock());
    if same_day(&a, &b) { format!("at {clock}") } else { format!("on {} {} at {clock}", a.mday, month_short(a.mon)) }
}

/// Formats a shikigami state fallback line matching `stateText()` in web/agents.js.
pub fn worker_state_text(state: &str, updated_secs: f64, now: f64) -> String {
    let since_text = || {
        let at = at_local(updated_secs, now);
        at.strip_prefix("at ").or_else(|| at.strip_prefix("on ")).unwrap_or(&at).to_string()
    };
    match state {
        "starting" => "Starting".into(),
        "running" => format!("Working since {}", since_text()),
        "asking" => "Needs you".into(),
        "done" => format!("Finished {}", at_local(updated_secs, now)),
        "failed" => format!("Failed {}", at_local(updated_secs, now)),
        "stopped" => format!("Stopped {}", at_local(updated_secs, now)),
        "interrupted" => format!("Interrupted {}", at_local(updated_secs, now)),
        "laptop" => format!("In a terminal on the server since {}", since_text()),
        "released" => format!("Your session since {}", since_text()),
        other => other.to_string(),
    }
}

/// Shortens `/home/<user>/...` to `~/...` matching `home()` in web/util.js.
pub fn home_path(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("/home/") {
        if let Some(idx) = rest.find('/') {
            return format!("~{}", &rest[idx..]);
        }
        return "~".into();
    }
    p.to_string()
}

pub fn human_model(v: &str) -> String {
    if v.is_empty() { "Default".into() } else { capitalize_first(v) }
}

pub fn human_effort(v: &str) -> String {
    match v {
        "low" => "Low".into(),
        "medium" => "Medium".into(),
        "high" => "High".into(),
        "xhigh" => "Extra high".into(),
        "max" => "Max".into(),
        "" | "default" => "Default".into(),
        other => human_model(other),
    }
}

/// Parses a POSIX `T_FMT` time format string and returns true when it prefers a 24-hour clock.
pub fn parse_t_fmt_is_24h(fmt: &str) -> bool {
    if fmt.contains("%I") || fmt.contains("%r") || fmt.contains("%p") || fmt.contains("%P") {
        return false;
    }
    fmt.contains("%H") || fmt.contains("%k") || fmt.contains("%R") || fmt.contains("%T")
}

/// Detects whether the OS locale prefers a 24-hour clock, cached once per process.
pub fn prefers_24h_clock() -> bool {
    static PREF_24H: OnceLock<bool> = OnceLock::new();
    *PREF_24H.get_or_init(detect_os_24h_clock)
}

#[cfg(unix)]
fn detect_os_24h_clock() -> bool {
    use std::ffi::CStr;
    use std::ptr;

    // Thread-safe POSIX locale lookup via `newlocale` + `nl_langinfo_l` avoids mutating global `setlocale`.
    // SAFETY: `c""` is a valid NUL-terminated locale selector and `loc` is freed before returning.
    let loc = unsafe { libc::newlocale(libc::LC_TIME_MASK, c"".as_ptr(), ptr::null_mut()) };
    if loc.is_null() {
        return false;
    }
    // SAFETY: `loc` is non-null and valid until `freelocale`.
    let fmt_ptr = unsafe { libc::nl_langinfo_l(libc::T_FMT, loc) };
    let is_24h = if fmt_ptr.is_null() {
        false
    } else {
        // SAFETY: `nl_langinfo_l` returns a NUL-terminated C string valid while `loc` is alive.
        let fmt = unsafe { CStr::from_ptr(fmt_ptr) }.to_string_lossy();
        parse_t_fmt_is_24h(&fmt)
    };
    // SAFETY: `loc` was returned by `newlocale` above.
    unsafe { libc::freelocale(loc) };
    is_24h
}

#[cfg(not(unix))]
fn detect_os_24h_clock() -> bool {
    false
}

fn format_clock_tm(tm: &SimpleTm, use_24h: bool) -> String {
    if use_24h {
        format!("{:02}:{:02}", tm.hour, tm.min)
    } else {
        let ampm = if tm.hour >= 12 { "PM" } else { "AM" };
        let hour12 = (tm.hour + 11) % 12 + 1;
        format!("{hour12}:{:02} {ampm}", tm.min)
    }
}

fn same_day(a: &SimpleTm, b: &SimpleTm) -> bool {
    a.year == b.year && a.yday == b.yday
}

/// Formats a Unix timestamp (seconds) in local time using either 24-hour (`HH:MM`) or 12-hour (`H:MM AM/PM`) clock.
pub fn clock_local_with_24h(ts_secs: f64, use_24h: bool) -> String {
    format_clock_tm(&local_tm(ts_secs as i64), use_24h)
}

/// Formats a Unix timestamp (seconds) as local clock text honoring the OS 12h/24h locale preference.
pub fn clock_local(ts_secs: f64) -> String {
    clock_local_with_24h(ts_secs, prefers_24h_clock())
}

/// Formats a Unix timestamp as clock today or `Mon D` on another day.
pub fn when_local(ts_secs: f64, now: f64) -> String {
    let a = local_tm(ts_secs as i64);
    let b = local_tm(now as i64);
    if same_day(&a, &b) {
        format_clock_tm(&a, prefers_24h_clock())
    } else {
        format!("{} {}", month_short(a.mon), a.mday)
    }
}

/// Formats a quota reset timestamp matching `resetClock` in web/usage.js ("7:30 PM" today, "Sat 10:56 PM" otherwise).
pub fn reset_clock_local(ts_secs: f64, now: f64) -> String {
    let a = local_tm(ts_secs as i64);
    let b = local_tm(now as i64);
    let clock = format_clock_tm(&a, prefers_24h_clock());
    if same_day(&a, &b) { clock } else { format!("{} {clock}", weekday_short(a.wday)) }
}

/// Formats a `Since <clock>` subtitle matching `sinceDayLabel` in web/usage.js.
pub fn since_day_local(ts_secs: f64, now: f64) -> String {
    if ts_secs > 0.0 { format!("Since {}", reset_clock_local(ts_secs, now)) } else { "Since midnight".into() }
}

/// Formats a `Since <Mon D>` subtitle matching `sinceDateLabel` in web/usage.js.
pub fn since_date_local(ts_secs: f64) -> String {
    if ts_secs <= 0.0 {
        return String::new();
    }
    let a = local_tm(ts_secs as i64);
    format!("Since {} {}", month_short(a.mon), a.mday)
}

pub fn day_label(ts_secs: f64, now: f64) -> String {
    let a = local_tm(ts_secs as i64);
    let b = local_tm(now as i64);
    if same_day(&a, &b) {
        return "Today".into();
    }
    let y = local_tm((now - 86400.0) as i64);
    if same_day(&a, &y) {
        return "Yesterday".into();
    }
    format!("{}, {} {}", weekday_long(a.wday), a.mday, month_long(a.mon))
}

pub fn day_key(ts_secs: f64) -> (i32, i32) {
    let tm = local_tm(ts_secs as i64);
    (tm.year, tm.yday)
}

struct SimpleTm {
    year: i32,
    mon: i32,
    mday: i32,
    wday: i32,
    yday: i32,
    hour: i32,
    min: i32,
}

#[cfg(unix)]
fn local_tm(secs: i64) -> SimpleTm {
    let t = secs as libc::time_t;
    let mut out = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: `localtime_r` writes into our stack-allocated `tm` without using global state.
    let ptr = unsafe { libc::localtime_r(&t, out.as_mut_ptr()) };
    if ptr.is_null() {
        return SimpleTm { year: 1970, mon: 0, mday: 1, wday: 4, yday: 0, hour: 0, min: 0 };
    }
    // SAFETY: `localtime_r` returned non-null, so `out` is initialized.
    let tm = unsafe { out.assume_init() };
    SimpleTm {
        year: tm.tm_year + 1900,
        mon: tm.tm_mon,
        mday: tm.tm_mday,
        wday: tm.tm_wday,
        yday: tm.tm_yday,
        hour: tm.tm_hour,
        min: tm.tm_min,
    }
}

#[cfg(not(unix))]
fn local_tm(secs: i64) -> SimpleTm {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = (rem / 3600) as i32;
    let min = ((rem % 3600) / 60) as i32;
    // Exact Gregorian calendar conversion from Unix epoch days (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as i32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as i32;
    let year = (y + i64::from(m <= 2)) as i32;
    let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    const CUM_DAYS: [i32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let yday = CUM_DAYS[(m - 1) as usize] + d - 1 + i32::from(is_leap && m > 2);
    SimpleTm { year, mon: m - 1, mday: d, wday: ((days + 4).rem_euclid(7)) as i32, yday, hour, min }
}

fn month_short(m: i32) -> &'static str {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    MONTHS.get(m as usize).copied().unwrap_or("Jan")
}

fn month_long(m: i32) -> &'static str {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    MONTHS.get(m as usize).copied().unwrap_or("January")
}

fn weekday_short(w: i32) -> &'static str {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    DAYS.get(w as usize).copied().unwrap_or("Sun")
}

fn weekday_long(w: i32) -> &'static str {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    DAYS.get(w as usize).copied().unwrap_or("Sunday")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_hash_is_deterministic() {
        assert_eq!(shape_of("shader-pass"), shape_of("shader-pass"));
        assert!(IDENTITY_SHAPES.contains(&shape_of("rust-sse-pool")));
    }

    #[test]
    fn formatting_matches_web() {
        assert_eq!(fmt_pct(0.68), "68%");
        assert_eq!(fmt_pct(0.921), "92.1%");
        assert_eq!(fmt_pct(0.0), "0%");
        assert_eq!(duration(12.0), "12s");
        assert_eq!(duration(2400.0), "40m");
        assert_eq!(duration(6720.0), "1h 52m");
        assert_eq!(duration(3600.0), "1h");
        assert_eq!(usage_duration(360.0), "6m");
        assert_eq!(usage_duration(27.0 * 3600.0 + 32.0 * 60.0), "27h");
        assert_eq!(usage_duration(5.0 * 3600.0 + 15.0 * 60.0), "5h 15m");
        assert_eq!(usage_duration(6.0 * 86400.0), "6d");
        assert_eq!(usage_duration(2.0 * 86400.0 + 23.0 * 3600.0), "2d 23h");
        assert_eq!(home_path("/home/alice/src/seimei"), "~/src/seimei");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.0 MB");
    }

    #[test]
    fn usd_saved_and_tokens_match_web_usage_js() {
        assert_eq!(fmt_usd(0.0), "$0.00");
        assert_eq!(fmt_usd(0.17), "$0.17");
        assert_eq!(fmt_usd(12.44), "$12.44");
        assert_eq!(fmt_usd(99.99), "$99.99");
        assert_eq!(fmt_usd(100.0), "$100");
        assert_eq!(fmt_usd(1234.4), "$1,234");
        assert_eq!(fmt_usd(1234.6), "$1,235");
        assert_eq!(fmt_usd(1_234_567.0), "$1,234,567");

        assert_eq!(fmt_saved_usd(0.0), "~$0");
        assert_eq!(fmt_saved_usd(0.45), "~$0.45");
        assert_eq!(fmt_saved_usd(1.0), "~$1");
        assert_eq!(fmt_saved_usd(38.42), "~$38");
        assert_eq!(fmt_saved_usd(1234.6), "~$1,235");

        assert_eq!(fmt_tokens(0), "0");
        assert_eq!(fmt_tokens(912), "912");
        assert_eq!(fmt_tokens(1_000), "1k");
        assert_eq!(fmt_tokens(1_500), "2k");
        assert_eq!(fmt_tokens(4_500), "5k");
        assert_eq!(fmt_tokens(455_000), "455k");
        assert_eq!(fmt_tokens(1_000_000), "1M");
        assert_eq!(fmt_tokens(7_300_000), "7.3M");
        assert_eq!(fmt_tokens(10_000_000), "10M");
        assert_eq!(fmt_tokens(150_000_000), "150M");
        assert_eq!(fmt_tokens(1_000_000_000), "1B");
        assert_eq!(fmt_tokens(1_250_000_000), "1.25B");
        assert_eq!(fmt_tokens(10_000_000_000), "10B");
        assert_eq!(fmt_tokens(12_300_000_000), "12.3B");
    }

    #[test]
    fn name_hash_and_tint_index_match_js_including_non_bmp_emoji() {
        // JS: `for (const c of s) h = (h * 101 + c.charCodeAt(0)) >>> 0`
        // U+1F680 has first UTF-16 code unit 0xD83D (55357), 'a' = 97.
        let emoji_a = "\u{1F680}a";
        let want_name = 55357u32.wrapping_mul(101).wrapping_add(97);
        assert_eq!(name_hash(emoji_a), want_name);

        // JS: `for (const c of 'seimei') h = (h * 31 + c.charCodeAt(0)) >>> 0` -> h % 10
        let mut h_seimei: u32 = 0;
        for ch in "seimei".chars() {
            h_seimei = h_seimei.wrapping_mul(31).wrapping_add(ch as u32);
        }
        assert_eq!(tint_index("seimei"), (h_seimei as usize) % 10);

        let want_tint = (55357u32.wrapping_mul(31).wrapping_add(97) as usize) % 10;
        assert_eq!(tint_index(emoji_a), want_tint);
    }

    #[test]
    fn doing_phrases_and_worker_state_text_match_web() {
        assert_eq!(doing_phrase("Bash"), "running a command");
        assert_eq!(doing_phrase("Read"), "reading a file");
        assert_eq!(doing_phrase("Edit"), "editing a file");
        assert_eq!(doing_phrase("Write"), "editing a file");
        assert_eq!(doing_phrase("MultiEdit"), "editing a file");
        assert_eq!(doing_phrase("NotebookEdit"), "editing a file");
        assert_eq!(doing_phrase("Grep"), "searching the files");
        assert_eq!(doing_phrase("Glob"), "searching the files");
        assert_eq!(doing_phrase("WebSearch"), "searching the web");
        assert_eq!(doing_phrase("WebFetch"), "opening a page");
        assert_eq!(doing_phrase("Agent"), "running a subagent");
        assert_eq!(doing_phrase("Task"), "running a subagent");
        assert_eq!(doing_phrase("mcp__seimei__browser_read"), "using browser read");
        assert_eq!(doing_phrase("mcp__shikigami__message_peer"), "messaging a peer");
        assert_eq!(doing_phrase("mcp__shikigami__broadcast_channel"), "broadcasting to a channel");
        assert_eq!(doing_phrase("CustomTool"), "using CustomTool");

        assert_eq!(elapsed_compact(100.0, 142.0), "42s");
        assert_eq!(elapsed_compact(100.0, 352.0), "4m");
        assert_eq!(elapsed_compact(100.0, 3800.0), "1h");

        let now = 1_700_000_000.0;
        assert_eq!(worker_state_text("starting", now, now), "Starting");
        assert_eq!(worker_state_text("asking", now, now), "Needs you");
        assert!(worker_state_text("done", now, now).starts_with("Finished at "));
        assert!(worker_state_text("running", now, now).starts_with("Working since "));
    }

    #[test]
    fn clock_locale_24h_and_12h_formatting() {
        assert!(parse_t_fmt_is_24h("%H:%M:%S"));
        assert!(parse_t_fmt_is_24h("%T"));
        assert!(parse_t_fmt_is_24h("%R"));
        assert!(!parse_t_fmt_is_24h("%I:%M:%S %p"));
        assert!(!parse_t_fmt_is_24h("%r"));

        let ts = 1_700_000_000.0;
        let c24 = clock_local_with_24h(ts, true);
        let c12 = clock_local_with_24h(ts, false);
        assert_eq!(c24.len(), 5);
        assert!(c24.contains(':'));
        assert!(c12.ends_with(" AM") || c12.ends_with(" PM"));
        assert_eq!(day_label(ts, ts), "Today");
        assert_eq!(day_label(ts - 86_400.0, ts), "Yesterday");
        assert_eq!(day_key(ts), day_key(ts));
        assert_eq!(since_day_local(0.0, ts), "Since midnight");
        assert!(since_day_local(ts, ts).starts_with("Since "));
        assert!(since_date_local(ts).starts_with("Since "));
        assert_eq!(since_date_local(0.0), "");
    }
}

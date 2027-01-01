//! Material 3 Expressive springs, easing curves, and OS reduced-motion detection calibrated to web/style.css.

#[cfg(test)]
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{Animation, Motion, SpringDescription, millis, spring};

static REDUCED_MOTION_OVERRIDE: AtomicBool = AtomicBool::new(false);
static REDUCED_MOTION_INITIALIZED: AtomicBool = AtomicBool::new(false);
static OS_REDUCED_MOTION: OnceLock<bool> = OnceLock::new();

#[cfg(test)]
thread_local! {
    static TEST_REDUCED_MOTION: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Scoped thread-local override for reduced-motion detection in tests.
/// Isolates motion-dependent tests from host OS settings (such as Windows Server CI) and parallel test threads.
#[cfg(test)]
pub(crate) struct TestReducedMotionGuard {
    prev: Option<bool>,
}

#[cfg(test)]
impl TestReducedMotionGuard {
    pub(crate) fn new(reduced: bool) -> Self {
        let prev = TEST_REDUCED_MOTION.with(|slot| slot.replace(Some(reduced)));
        Self { prev }
    }
}

#[cfg(test)]
impl Drop for TestReducedMotionGuard {
    fn drop(&mut self) {
        let prev = self.prev;
        TEST_REDUCED_MOTION.with(|slot| slot.set(prev));
    }
}

/// Exact 17-point M3E `--spring` table from web/style.css.
const SPRING_STANDARD_17: [f32; 17] =
    [0.0, 0.103, 0.3, 0.506, 0.684, 0.817, 0.907, 0.962, 0.994, 1.009, 1.014, 1.014, 1.012, 1.008, 1.006, 1.003, 1.0];

/// Exact 17-point M3E `--spring-fast` table from web/style.css.
const SPRING_FAST_17: [f32; 17] =
    [0.0, 0.177, 0.491, 0.785, 0.977, 1.072, 1.093, 1.076, 1.046, 1.019, 1.001, 0.993, 0.991, 0.993, 0.996, 0.998, 1.0];

fn sample_table(table: &[f32; 17], t: f32) -> f32 {
    let u = t.clamp(0.0, 1.0) * (table.len() - 1) as f32;
    let lo = u.floor() as usize;
    let hi = (lo + 1).min(table.len() - 1);
    table[lo] + (table[hi] - table[lo]) * (u - lo as f32)
}

pub fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

/// Cubic ease-in-out curve matching CSS `ease-in-out` for indeterminate progress motion.
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    if x < 0.5 { 4.0 * x * x * x } else { 1.0 - (-2.0 * x + 2.0).powi(3) * 0.5 }
}

/// Evaluates the M3E standard spring easing curve (`--spring`, 410ms).
pub fn spring_standard_eval(t: f32) -> f32 {
    sample_table(&SPRING_STANDARD_17, t)
}

/// Evaluates the M3E fast spring easing curve (`--spring-fast`, 370ms).
pub fn spring_fast_eval(t: f32) -> f32 {
    sample_table(&SPRING_FAST_17, t)
}

/// Smooth cosine pulse curve (`1.0 -> 0.3 -> 1.0`) matching `@keyframes pulse` in web/style.css.
pub fn pulse_opacity(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    0.65 + 0.35 * (x * std::f32::consts::TAU).cos()
}

/// Flash ring intensity curve matching `@keyframes pingFlash` (holds 1.0 for 35%, fades out smoothly).
pub fn flash_intensity(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    if x <= 0.35 { 1.0 } else { 1.0 - ease_out_cubic((x - 0.35) / 0.65) }
}

/// Detects whether the OS or environment requests reduced motion.
/// Cached once per process; combine with `--freeze-motion` via `effective_reduced_motion`.
fn detect_prefers_reduced_motion() -> bool {
    *OS_REDUCED_MOTION.get_or_init(detect_prefers_reduced_motion_uncached)
}

fn detect_prefers_reduced_motion_uncached() -> bool {
    if let Some(env_val) = parse_env_reduced_motion() {
        return env_val;
    }
    detect_platform_reduced_motion()
}

fn parse_env_reduced_motion() -> Option<bool> {
    if let Ok(v) = std::env::var("SEIMEI_REDUCED_MOTION")
        && let Some(b) = parse_bool_like(&v)
    {
        return Some(b);
    }
    if let Ok(v) = std::env::var("PREFERS_REDUCED_MOTION") {
        let lower = v.trim().to_ascii_lowercase();
        if lower == "reduce" {
            return Some(true);
        }
        if lower == "no-preference" {
            return Some(false);
        }
        if let Some(b) = parse_bool_like(&lower) {
            return Some(b);
        }
    }
    if let Ok(v) = std::env::var("GTK_ENABLE_ANIMATIONS")
        && let Some(enabled) = parse_bool_like(&v)
    {
        return Some(!enabled);
    }
    None
}

fn parse_bool_like(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn detect_platform_reduced_motion() -> bool {
    // Check GTK settings.ini and KDE config synchronously (fast, no subprocess).
    if let Some(home) = std::env::var_os("HOME") {
        let base = std::path::PathBuf::from(home);
        for rel in [".config/gtk-4.0/settings.ini", ".config/gtk-3.0/settings.ini"] {
            if let Ok(text) = std::fs::read_to_string(base.join(rel))
                && let Some(enabled) = parse_ini_key(&text, "gtk-enable-animations").and_then(parse_bool_like)
            {
                return !enabled;
            }
        }
        // Check KDE Plasma AnimationDurationFactor=0.
        if let Ok(text) = std::fs::read_to_string(base.join(".config/kdeglobals"))
            && let Some(val) = parse_ini_key(&text, "AnimationDurationFactor")
            && let Ok(factor) = val.trim().parse::<f32>()
        {
            return factor <= 0.0;
        }
    }
    // Probe GNOME gsettings off-thread so startup never blocks on a subprocess.
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_lowercase();
    if ["gnome", "cinnamon", "mate", "budgie", "unity"].iter().any(|k| desktop.contains(k)) {
        let _ = std::thread::Builder::new().name("seimei-motion-probe".into()).spawn(|| {
            if let Ok(out) = std::process::Command::new("gsettings")
                .args(["get", "org.gnome.desktop.interface", "enable-animations"])
                .output()
                && out.status.success()
                && String::from_utf8_lossy(&out.stdout).trim() == "false"
            {
                REDUCED_MOTION_OVERRIDE.store(true, Ordering::Relaxed);
                REDUCED_MOTION_INITIALIZED.store(true, Ordering::Relaxed);
            }
        });
    }
    false
}

#[cfg(target_os = "macos")]
fn detect_platform_reduced_motion() -> bool {
    if let Ok(out) =
        std::process::Command::new("defaults").args(["read", "com.apple.universalaccess", "reduceMotion"]).output()
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout);
        return s.trim() == "1" || s.trim().eq_ignore_ascii_case("true");
    }
    false
}

#[cfg(target_os = "windows")]
fn detect_platform_reduced_motion() -> bool {
    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    unsafe extern "system" {
        fn SystemParametersInfoW(ui_action: u32, ui_param: u32, pv_param: *mut i32, f_win_ini: u32) -> i32;
    }
    let mut enabled: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes a single BOOL (i32) into pv_param.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut enabled as *mut i32, 0) };
    ok != 0 && enabled == 0
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn detect_platform_reduced_motion() -> bool {
    false
}

#[cfg(any(target_os = "linux", test))]
fn parse_ini_key<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Some(v.trim());
        }
    }
    None
}

/// Initializes process-wide reduced-motion state from `--freeze-motion` and OS preferences.
pub fn init_reduced_motion(freeze_motion: bool) -> bool {
    #[cfg(test)]
    if let Some(forced) = TEST_REDUCED_MOTION.with(Cell::get) {
        return forced;
    }
    let reduced = freeze_motion || detect_prefers_reduced_motion();
    REDUCED_MOTION_OVERRIDE.store(reduced, Ordering::Relaxed);
    REDUCED_MOTION_INITIALIZED.store(true, Ordering::Relaxed);
    reduced
}

/// Returns true when animations should be suppressed (either `--freeze-motion` or OS reduced-motion).
pub fn is_reduced_motion() -> bool {
    #[cfg(test)]
    if let Some(forced) = TEST_REDUCED_MOTION.with(Cell::get) {
        return forced;
    }
    if REDUCED_MOTION_INITIALIZED.load(Ordering::Relaxed) {
        REDUCED_MOTION_OVERRIDE.load(Ordering::Relaxed)
    } else {
        detect_prefers_reduced_motion()
    }
}

/// Combines a caller's explicit `freeze_motion` flag with the detected OS preference.
pub fn effective_reduced_motion(freeze_motion: bool) -> bool {
    freeze_motion || is_reduced_motion()
}

/// Spatial fast spring (~370ms): buttons, segmented controls, shape morphing.
pub fn spatial_fast() -> Motion<SpringDescription> {
    Motion::spring(spring(500.0, 30.0, 1.0)).with_epsilon(0.002)
}

/// Fast effects transition (155ms, zero overshoot): colors, hover, opacity.
pub fn effects_fast() -> Motion {
    Motion::new(millis(155)).with_easing(ease_out_cubic)
}

/// Standard effects transition (225ms, zero overshoot): header lift, tab color, radius.
pub fn effects_standard() -> Motion {
    Motion::new(millis(225)).with_easing(ease_out_cubic)
}

/// Slow effects transition (400ms, zero overshoot): offline thread dimming.
pub fn effects_slow() -> Motion {
    Motion::new(millis(400)).with_easing(ease_out_cubic)
}

fn ease_out_anim(reduced: bool, ms: u64) -> Animation {
    if reduced {
        Animation::new(Duration::from_millis(1))
    } else {
        Animation::new(Duration::from_millis(ms)).with_easing(ease_out_cubic)
    }
}

fn spring_enter_anim(reduced: bool) -> Animation {
    if reduced {
        Animation::new(Duration::from_millis(1))
    } else {
        Animation::new(Duration::from_millis(410)).with_easing(spring_standard_eval)
    }
}

/// Tab/screen entrance fade (180ms ease-out, or 1ms under reduced motion).
pub fn page_enter_animation() -> Animation {
    ease_out_anim(is_reduced_motion(), 180)
}

/// Fast 200ms fade/slide entrance for lightbox, detail overlay, and offscreen ping pill.
pub fn fade_in_fast_animation(reduced: bool) -> Animation {
    ease_out_anim(reduced, 200)
}

/// Modal drawer entrance animation (410ms M3E spring, or 1ms under reduced motion).
pub fn drawer_enter_animation(reduced: bool) -> Animation {
    spring_enter_anim(reduced)
}

/// Modal/bottom sheet entrance animation (410ms M3E spring, or 1ms under reduced motion).
pub fn sheet_enter_animation(reduced: bool) -> Animation {
    spring_enter_anim(reduced)
}

/// Scrim fade-in animation (300ms ease-out, or 1ms under reduced motion).
pub fn scrim_fade_animation(reduced: bool) -> Animation {
    ease_out_anim(reduced, 300)
}

/// Message/card rise entrance animation (370ms M3E fast spring, or 150ms fade under reduced motion).
pub fn rise_enter_animation(reduced: bool) -> Animation {
    if reduced {
        Animation::new(Duration::from_millis(150)).with_easing(ease_out_cubic)
    } else {
        Animation::new(Duration::from_millis(370)).with_easing(spring_fast_eval)
    }
}

/// Stop-button entrance animation (`@keyframes stop-in`, 410ms M3E spring).
pub fn stop_in_animation(reduced: bool) -> Animation {
    spring_enter_anim(reduced)
}

/// Jumped-to message ring highlight animation (`@keyframes pingFlash`, 1400ms).
pub fn flash_ring_animation(reduced: bool) -> Animation {
    if reduced { Animation::new(Duration::from_millis(1)) } else { Animation::new(Duration::from_millis(1400)) }
}

/// Infinite repeating pulse animation for running calls (1600ms) and stopping buttons (1000ms).
pub fn pulse_repeat_animation(period_ms: u64) -> Animation {
    Animation::new(Duration::from_millis(period_ms)).repeat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_in_out_cubic_boundaries_and_symmetry() {
        assert!((ease_in_out_cubic(0.0) - 0.0).abs() < 1e-6);
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-6);
        assert!((ease_in_out_cubic(1.0) - 1.0).abs() < 1e-6);
        // Slower near endpoints than linear, steeper at midpoint.
        assert!(ease_in_out_cubic(0.25) < 0.25);
        assert!(ease_in_out_cubic(0.75) > 0.75);
        assert!((ease_in_out_cubic(0.25) + ease_in_out_cubic(0.75) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn spring_tables_start_at_zero_and_settle_at_one() {
        assert!((spring_standard_eval(0.0) - 0.0).abs() < 1e-6);
        assert!((spring_standard_eval(1.0) - 1.0).abs() < 1e-6);
        assert!((spring_fast_eval(0.0) - 0.0).abs() < 1e-6);
        assert!((spring_fast_eval(1.0) - 1.0).abs() < 1e-6);
        // Fast spring overshoots slightly past 1.0 in mid-travel.
        assert!(spring_fast_eval(0.375) > 1.05);
    }

    #[test]
    fn ini_key_parser_handles_gtk_and_kde() {
        let gtk = "[Settings]\n# comment\ngtk-enable-animations=0\n";
        assert_eq!(parse_ini_key(gtk, "gtk-enable-animations").and_then(parse_bool_like), Some(false));

        let kde = "[KDE]\nAnimationDurationFactor=0\n";
        assert_eq!(parse_ini_key(kde, "AnimationDurationFactor"), Some("0"));
    }

    #[test]
    fn effective_reduced_motion_respects_freeze_flag() {
        assert!(effective_reduced_motion(true));
    }

    #[test]
    fn test_reduced_motion_guard_isolates_thread_and_restores_on_drop() {
        let before = TEST_REDUCED_MOTION.with(Cell::get);
        {
            let _off = TestReducedMotionGuard::new(false);
            assert!(!is_reduced_motion());
            assert!(!init_reduced_motion(true));
            assert!(!effective_reduced_motion(false));
            {
                let _on = TestReducedMotionGuard::new(true);
                assert!(is_reduced_motion());
                assert!(init_reduced_motion(false));
            }
            assert!(!is_reduced_motion());
        }
        assert_eq!(TEST_REDUCED_MOTION.with(Cell::get), before);
    }

    #[test]
    fn pulse_and_flash_curves_match_expected_shapes() {
        assert!((pulse_opacity(0.0) - 1.0).abs() < 1e-6);
        assert!((pulse_opacity(0.5) - 0.3).abs() < 1e-6);
        assert!((pulse_opacity(1.0) - 1.0).abs() < 1e-6);

        assert!((flash_intensity(0.0) - 1.0).abs() < 1e-6);
        assert!((flash_intensity(0.35) - 1.0).abs() < 1e-6);
        assert!(flash_intensity(0.7) > 0.0 && flash_intensity(0.7) < 1.0);
        assert!((flash_intensity(1.0) - 0.0).abs() < 1e-6);
    }
}

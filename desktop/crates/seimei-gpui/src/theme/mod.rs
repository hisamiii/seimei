//! Material 3 Expressive theme engine reading web/themes/*.json directly for 1:1 color parity.

pub mod mcu;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use gpui::{
    Font, FontFallbacks, FontFeatures, FontWeight, Hsla, Styled, WindowAppearance, hsla_to_rgba, px, rgb, rgb_to_hsla,
};
use seimei_client::cache::UiPrefs;
use seimei_client::models::{ThemeDefaults, ThemeSeedRecord};
use serde_json::Value;

const CATPPUCCIN_JSON: &str = include_str!("../../../../../web/themes/catppuccin.json");
const ROSE_PINE_JSON: &str = include_str!("../../../../../web/themes/rose-pine.json");
const GRUVBOX_JSON: &str = include_str!("../../../../../web/themes/gruvbox.json");
const NORD_JSON: &str = include_str!("../../../../../web/themes/nord.json");
const MATERIAL_YOU_JSON: &str = include_str!("../../../../../web/themes/material-you.json");

static CATPPUCCIN_VAL: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(CATPPUCCIN_JSON).expect("catppuccin"));
static ROSE_PINE_VAL: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(ROSE_PINE_JSON).expect("rose-pine"));
static GRUVBOX_VAL: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(GRUVBOX_JSON).expect("gruvbox"));
static NORD_VAL: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(NORD_JSON).expect("nord"));
static MATERIAL_YOU_VAL: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(MATERIAL_YOU_JSON).expect("material-you"));

fn builtin_theme_json(preset: &str) -> &'static Value {
    match preset {
        "rose-pine" => &ROSE_PINE_VAL,
        "gruvbox" => &GRUVBOX_VAL,
        "nord" => &NORD_VAL,
        "material-you" => &MATERIAL_YOU_VAL,
        _ => &CATPPUCCIN_VAL,
    }
}

type ThemeCacheKey = (String, bool, Option<String>, Option<String>);
static RESOLVED_THEME_CACHE: LazyLock<Mutex<HashMap<ThemeCacheKey, SeimeiTheme>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub const BUILTIN_THEMES: [&str; 5] = ["catppuccin", "rose-pine", "gruvbox", "nord", "material-you"];
pub const DEFAULT_MATERIAL_SEED: &str = "#6750a4";
pub const CURATED_MATERIAL_SEEDS: [&str; 6] = ["#6750a4", "#006a6a", "#1a73e8", "#386a20", "#8b5000", "#984061"];

pub const CATPPUCCIN_ACCENTS: [&str; 14] = [
    "rosewater",
    "flamingo",
    "pink",
    "mauve",
    "red",
    "maroon",
    "peach",
    "yellow",
    "green",
    "teal",
    "sky",
    "sapphire",
    "blue",
    "lavender",
];

pub const FONT_SANS: &str = "Google Sans Flex";
pub const FONT_SANS_CYR: &str = "Roboto Flex";
pub const FONT_MONO: &str = "Roboto Mono";
pub const FONT_MONO_CYR: &str = "Roboto Mono Cyrillic";

static SANS_FONT_CACHED: LazyLock<Font> = LazyLock::new(|| Font {
    fallbacks: Some(FontFallbacks::from_fonts(vec![FONT_SANS_CYR.into(), "system-ui".into(), "sans-serif".into()])),
    ..gpui::font(FONT_SANS)
});

static MONO_FONT_CACHED: LazyLock<Font> = LazyLock::new(|| Font {
    fallbacks: Some(FontFallbacks::from_fonts(vec![FONT_MONO_CYR.into(), "ui-monospace".into(), "monospace".into()])),
    ..gpui::font(FONT_MONO)
});

static TABULAR_FONT_CACHED: LazyLock<Font> =
    LazyLock::new(|| Font { features: FontFeatures(Arc::new(vec![("tnum".into(), 1)])), ..SANS_FONT_CACHED.clone() });

static TABULAR_MONO_FONT_CACHED: LazyLock<Font> =
    LazyLock::new(|| Font { features: FontFeatures(Arc::new(vec![("tnum".into(), 1)])), ..MONO_FONT_CACHED.clone() });

/// Sans font with bundled Cyrillic face and system fallbacks for CJK, emoji, and symbols.
pub fn sans_font() -> Font {
    SANS_FONT_CACHED.clone()
}

/// Monospace font pairing the Latin and Cyrillic Roboto Mono faces with system monospace fallbacks.
pub fn mono_font() -> Font {
    MONO_FONT_CACHED.clone()
}

/// Sans font with OpenType tabular numerals (`tnum = 1`) for counters, badges, timers, and usage tables.
pub fn tabular_font() -> Font {
    TABULAR_FONT_CACHED.clone()
}

/// Monospace font with OpenType tabular numerals (`tnum = 1`).
pub fn tabular_mono_font() -> Font {
    TABULAR_MONO_FONT_CACHED.clone()
}

/// Material 3 Expressive typographic role (size, line-height, weight, letter-spacing) mirroring web/style.css.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct M3TypeStyle {
    pub size: f32,
    pub line_height: f32,
    pub weight: FontWeight,
    pub letter_spacing: f32,
}

impl M3TypeStyle {
    pub fn apply<E: Styled>(self, el: E) -> E {
        let el = el.text_size(px(self.size)).line_height(px(self.line_height)).font_weight(self.weight);
        if self.letter_spacing.abs() > f32::EPSILON { el.letter_spacing(px(self.letter_spacing)) } else { el }
    }
}

/// Shared Material 3 Expressive type scale constants mirroring `--type-*` and `--title-m-emph` in web/style.css.
pub struct M3Type;
impl M3Type {
    pub const TITLE_LG: M3TypeStyle =
        M3TypeStyle { size: 22.0, line_height: 28.0, weight: FontWeight::MEDIUM, letter_spacing: -0.22 };
    pub const TITLE_MD: M3TypeStyle =
        M3TypeStyle { size: 16.0, line_height: 24.0, weight: FontWeight::MEDIUM, letter_spacing: 0.0 };
    pub const TITLE_MD_EMPH: M3TypeStyle =
        M3TypeStyle { size: 16.0, line_height: 24.0, weight: FontWeight::BOLD, letter_spacing: 0.0 };
    pub const TITLE_SM: M3TypeStyle =
        M3TypeStyle { size: 14.0, line_height: 20.0, weight: FontWeight::MEDIUM, letter_spacing: 0.0 };
    pub const BODY_MD: M3TypeStyle =
        M3TypeStyle { size: 14.0, line_height: 20.0, weight: FontWeight::NORMAL, letter_spacing: 0.0 };
    pub const BODY_SM: M3TypeStyle =
        M3TypeStyle { size: 12.0, line_height: 16.0, weight: FontWeight::NORMAL, letter_spacing: 0.0 };
    pub const LABEL_LG: M3TypeStyle =
        M3TypeStyle { size: 14.0, line_height: 20.0, weight: FontWeight::MEDIUM, letter_spacing: 0.0 };
    pub const LABEL_MD: M3TypeStyle =
        M3TypeStyle { size: 12.0, line_height: 16.0, weight: FontWeight::MEDIUM, letter_spacing: 0.0 };
    pub const LABEL_SM: M3TypeStyle =
        M3TypeStyle { size: 11.0, line_height: 16.0, weight: FontWeight::MEDIUM, letter_spacing: 0.0 };
}

/// Composites a state layer of `fg` at `opacity` over `bg` using source-over alpha blending.
fn blend_state_layer(fg: Hsla, bg: Hsla, opacity: f32) -> Hsla {
    let src_a = (fg.alpha * opacity).clamp(0.0, 1.0);
    let dst_a = bg.alpha.clamp(0.0, 1.0);
    let out_a = (src_a + dst_a * (1.0 - src_a)).clamp(0.0, 1.0);
    if out_a <= 0.0001 {
        return fg.with_alpha(0.0);
    }
    if dst_a <= 0.0001 {
        return fg.with_alpha(src_a);
    }
    if dst_a >= 0.9999 {
        return mix_hsla(fg, bg, src_a);
    }
    let ra = hsla_to_rgba(fg);
    let rb = hsla_to_rgba(bg);
    let w = src_a / out_a;
    let inv = 1.0 - w;
    let r = (ra.color.red * w + rb.color.red * inv).clamp(0.0, 1.0);
    let g = (ra.color.green * w + rb.color.green * inv).clamp(0.0, 1.0);
    let bl = (ra.color.blue * w + rb.color.blue * inv).clamp(0.0, 1.0);
    let hex =
        (((r * 255.0).round() as u32) << 16) | (((g * 255.0).round() as u32) << 8) | ((bl * 255.0).round() as u32);
    rgb_to_hsla(rgb(hex)).with_alpha(out_a)
}

/// M3E `.sl` hover state layer (`opacity: 0.08` of foreground over background).
pub fn state_layer_hover(fg: Hsla, bg: Hsla) -> Hsla {
    blend_state_layer(fg, bg, 0.08)
}

/// M3E `.sl` press state layer (`opacity: 0.14` of foreground over background).
pub fn state_layer_press(fg: Hsla, bg: Hsla) -> Hsla {
    blend_state_layer(fg, bg, 0.14)
}

/// Exact Material 3 Expressive shape corner tokens from web/style.css.
pub struct M3Shape;
impl M3Shape {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const LG_INC: f32 = 20.0;
    pub const XL: f32 = 28.0;
    pub const FULL: f32 = 999.0;
}

pub trait AlphaExt {
    fn with_alpha(self, alpha: f32) -> Hsla;
}

impl AlphaExt for Hsla {
    fn with_alpha(self, alpha: f32) -> Hsla {
        Hsla { alpha: alpha.clamp(0.0, 1.0), ..self }
    }
}

#[derive(Clone, Debug)]
pub struct SeimeiTheme {
    pub is_dark: bool,
    pub surface: Hsla,
    pub surface_low: Hsla,
    pub surface_lowest: Hsla,
    pub container: Hsla,
    pub container_high: Hsla,
    pub container_highest: Hsla,
    pub primary: Hsla,
    pub on_primary: Hsla,
    pub primary_container: Hsla,
    pub on_primary_container: Hsla,
    pub inverse_primary: Hsla,
    pub tonal: Hsla,
    pub on_tonal: Hsla,
    pub ok: Hsla,
    pub on_ok: Hsla,
    pub ok_container: Hsla,
    pub on_ok_container: Hsla,
    pub warn: Hsla,
    pub on_warn: Hsla,
    pub warn_container: Hsla,
    pub on_warn_container: Hsla,
    pub error: Hsla,
    pub on_error: Hsla,
    pub error_container: Hsla,
    pub on_error_container: Hsla,
    pub text: Hsla,
    pub text_2: Hsla,
    pub text_3: Hsla,
    pub outline: Hsla,
    pub outline_variant: Hsla,
}

impl Default for SeimeiTheme {
    fn default() -> Self {
        Self::resolve("catppuccin", true, Some("mauve"), None, None)
    }
}

/// Resolved theme configuration layering local overrides, server `[theme]` defaults, phone seed, and OS appearance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeConfig {
    pub preset: String,
    pub mode: String,
    pub accent: Option<String>,
    pub seed: String,
    pub is_dark: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub has_custom: bool,
}

impl ThemeConfig {
    /// Resolves effective theme settings from persisted prefs, server `[theme]` defaults, phone seed, and OS mode.
    pub fn from_app(
        prefs: &UiPrefs,
        server_theme: Option<&ThemeDefaults>,
        phone_seed: Option<&ThemeSeedRecord>,
        appearance: WindowAppearance,
    ) -> Self {
        let local_theme = (!prefs.theme.trim().is_empty()).then_some(prefs.theme.as_str());
        let local_mode = (!prefs.mode.trim().is_empty()).then_some(prefs.mode.as_str());
        Self::from_overrides(
            local_theme,
            local_mode,
            prefs.accent.as_deref(),
            prefs.seed.as_deref(),
            server_theme,
            phone_seed,
            appearance_is_dark(appearance),
        )
    }

    /// Layers optional local overrides over server `[theme]` defaults and hardcoded fallbacks (web/theme.js:35-48).
    pub fn from_overrides(
        local_theme: Option<&str>,
        local_mode: Option<&str>,
        local_accent: Option<&str>,
        local_seed: Option<&str>,
        server_theme: Option<&ThemeDefaults>,
        phone_seed: Option<&ThemeSeedRecord>,
        os_dark: bool,
    ) -> Self {
        let list = available_presets(server_theme);
        let has_custom = list.contains(&"custom");
        let base_theme = server_theme.and_then(|s| s.preset.as_deref()).unwrap_or("catppuccin");
        let base_mode = server_theme.and_then(|s| s.mode.as_deref()).unwrap_or("system");

        let mut preset = local_theme.unwrap_or(base_theme);
        if !list.contains(&preset) {
            preset = if list.contains(&base_theme) { base_theme } else { "catppuccin" };
        }

        let mode = match local_mode.unwrap_or(base_mode) {
            "light" => "light",
            "dark" => "dark",
            _ => "system",
        };
        let is_dark = match mode {
            "dark" => true,
            "light" => false,
            _ => os_dark,
        };

        let accent = local_accent
            .or_else(|| server_theme.and_then(|s| s.accent.as_deref()))
            .filter(|a| !a.is_empty())
            .map(String::from);

        let seed = effective_seed(phone_seed, local_seed, server_theme);

        Self { preset: preset.to_string(), mode: mode.to_string(), accent, seed, is_dark, has_custom }
    }

    /// Builds a `SeimeiTheme` from this resolved configuration and optional server custom palette JSON.
    pub fn build_theme(&self, server_theme: Option<&ThemeDefaults>) -> SeimeiTheme {
        let custom = server_theme.and_then(|s| s.custom.as_ref());
        SeimeiTheme::resolve(&self.preset, self.is_dark, self.accent.as_deref(), Some(&self.seed), custom)
    }
}

pub fn appearance_is_dark(appearance: WindowAppearance) -> bool {
    matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

/// Normalizes a user-typed hex color (`#6750a4` or `6750a4`) to lowercase `#rrggbb`.
pub fn normalize_hex_seed(s: &str) -> Option<String> {
    let trimmed = s.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(format!("#{}", hex.to_ascii_lowercase()))
    } else {
        None
    }
}

/// Returns true when the server reported a valid phone wallpaper seed.
pub fn has_active_phone_seed(phone_seed: Option<&ThemeSeedRecord>) -> bool {
    phone_seed.and_then(|r| r.seed.as_deref()).and_then(normalize_hex_seed).is_some()
}

/// Resolves the active Material You seed: phone wallpaper -> local override -> server default -> M3 baseline.
pub fn effective_seed(
    phone_seed: Option<&ThemeSeedRecord>,
    local_seed: Option<&str>,
    server_theme: Option<&ThemeDefaults>,
) -> String {
    phone_seed
        .and_then(|r| r.seed.as_deref())
        .and_then(normalize_hex_seed)
        .or_else(|| local_seed.and_then(normalize_hex_seed))
        .or_else(|| server_theme.and_then(|s| s.seed.as_deref()).and_then(normalize_hex_seed))
        .unwrap_or_else(|| DEFAULT_MATERIAL_SEED.to_string())
}

/// Formats the Material You tile subtitle matching web/themepick.js:34-36.
pub fn phone_seed_subtitle(phone_seed: Option<&ThemeSeedRecord>) -> String {
    let Some(ph) = phone_seed.filter(|r| has_active_phone_seed(Some(r))) else {
        return "Custom seed".to_string();
    };
    let from = ph
        .from
        .as_deref()
        .map(str::trim)
        .filter(|name| {
            if name.is_empty() {
                return false;
            }
            let lower = name.to_ascii_lowercase();
            !(lower.starts_with("sdk_") || lower.starts_with("emulator") || lower.starts_with("generic"))
        })
        .unwrap_or("your phone");
    format!("From {from}'s wallpaper")
}

/// Lists available theme presets, prepending `"custom"` when the server provides a custom palette JSON.
pub fn available_presets(server_theme: Option<&ThemeDefaults>) -> Vec<&'static str> {
    let mut presets = Vec::with_capacity(BUILTIN_THEMES.len() + 1);
    if server_theme.and_then(|s| s.custom.as_ref()).is_some() {
        presets.push("custom");
    }
    presets.extend(BUILTIN_THEMES);
    presets
}

/// Returns the display title and side subtitle for a theme tile (matching web/themepick.js:27-36).
pub fn preset_title_and_subtitle(
    preset: &str,
    is_dark: bool,
    server_theme: Option<&ThemeDefaults>,
    phone_seed: Option<&ThemeSeedRecord>,
) -> (String, String) {
    let side = if is_dark { "dark" } else { "light" };
    if preset == "custom" {
        let custom = server_theme.and_then(|s| s.custom.as_ref());
        let name = custom.and_then(|c| c["name"].as_str()).filter(|s| !s.is_empty()).unwrap_or("Custom");
        let label = custom.and_then(|c| c[side]["label"].as_str()).filter(|s| !s.is_empty()).unwrap_or("Server");
        return (name.to_string(), label.to_string());
    }
    if preset == "material-you" {
        return ("Material You".to_string(), phone_seed_subtitle(phone_seed));
    }
    let subtitle = match (preset, is_dark) {
        ("catppuccin", true) => "Mocha",
        ("catppuccin", false) => "Latte",
        ("rose-pine", true) => "Main",
        ("rose-pine", false) => "Dawn",
        ("gruvbox", true) => "Dark",
        ("gruvbox", false) => "Light",
        ("nord", true) => "Polar Night",
        ("nord", false) => "Snow Storm",
        _ => "Mocha",
    };
    (preset_display_name(preset).to_string(), subtitle.to_string())
}

/// Returns true when the app should fetch `GET /api/theme` to populate `phone_seed`.
pub fn should_fetch_phone_seed(preset: &str, phone_seed: Option<&ThemeSeedRecord>) -> bool {
    preset == "material-you" && !has_active_phone_seed(phone_seed)
}

/// Returns true when an OS appearance change should rebuild the active theme.
pub fn should_rebuild_on_appearance_change(mode: &str) -> bool {
    mode != "dark" && mode != "light"
}

/// Returns true when an incoming `StreamEvent::Theme` changes the active Material You palette.
pub fn should_rebuild_on_phone_seed(
    preset: &str,
    current: Option<&ThemeSeedRecord>,
    incoming: &ThemeSeedRecord,
) -> bool {
    let next = incoming.seed.as_deref().and_then(normalize_hex_seed);
    let prev = current.and_then(|c| c.seed.as_deref()).and_then(normalize_hex_seed);
    preset == "material-you" && next.is_some() && next != prev
}

impl SeimeiTheme {
    /// Resolves the active theme for `SeimeiApp` from prefs, server `[theme]`, phone seed, and window appearance.
    pub fn resolve_for_app(
        prefs: &UiPrefs,
        server_theme: Option<&ThemeDefaults>,
        phone_seed: Option<&ThemeSeedRecord>,
        appearance: WindowAppearance,
    ) -> Self {
        let cfg = ThemeConfig::from_app(prefs, server_theme, phone_seed, appearance);
        cfg.build_theme(server_theme)
    }

    /// Resolves any theme preset (or server custom JSON) on dark or light side.
    pub fn resolve(
        preset: &str,
        is_dark: bool,
        accent: Option<&str>,
        seed: Option<&str>,
        custom: Option<&Value>,
    ) -> Self {
        let is_custom = preset == "custom" && custom.is_some();
        let cache_key = if !is_custom {
            let norm_seed = seed.and_then(normalize_hex_seed);
            let key = (preset.to_string(), is_dark, accent.map(String::from), norm_seed);
            if let Some(hit) = RESOLVED_THEME_CACHE.lock().unwrap().get(&key) {
                return hit.clone();
            }
            Some(key)
        } else {
            None
        };

        let raw_json: &Value = if let (true, Some(c)) = (is_custom, custom) { c } else { builtin_theme_json(preset) };

        let resolved = if raw_json["dynamic"].as_bool() == Some(true) {
            let effective = seed.and_then(normalize_hex_seed).unwrap_or_else(|| DEFAULT_MATERIAL_SEED.to_string());
            build_material_you(raw_json, is_dark, &effective)
        } else {
            let side_key = if is_dark { "dark" } else { "light" };
            let base = raw_json[side_key].as_object();
            let overrides = raw_json["accents"][side_key].as_object().and_then(|accents| {
                let chosen = accent.or_else(|| raw_json["accent"].as_str()).unwrap_or("mauve");
                accents.get(chosen).and_then(Value::as_object)
            });
            from_token_map(is_dark, base, overrides)
        };

        if let Some(key) = cache_key {
            let mut cache = RESOLVED_THEME_CACHE.lock().unwrap();
            if cache.len() >= 32 {
                cache.clear();
            }
            cache.insert(key, resolved.clone());
        }
        resolved
    }
}

pub fn preset_display_name(preset: &str) -> &'static str {
    match preset {
        "catppuccin" => "Catppuccin",
        "rose-pine" => "Ros\u{00e9} Pine",
        "gruvbox" => "Gruvbox",
        "nord" => "Nord",
        "material-you" => "Material You",
        "custom" => "Custom",
        _ => "Catppuccin",
    }
}

pub fn catppuccin_accent_swatch(accent: &str, is_dark: bool) -> Hsla {
    let side = if is_dark { "dark" } else { "light" };
    let hex = CATPPUCCIN_VAL["accents"][side][accent]["primary"].as_str().unwrap_or("#cba6f7");
    hsla_from_rgb(parse_hex(hex))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb8(pub u8, pub u8, pub u8);

impl Rgb8 {
    /// Mixes `t` of `self` with `1 - t` of `other` using f64 math to match JS `web/theme.js:mix()`.
    pub fn mix(self, other: Rgb8, t: f32) -> Rgb8 {
        let tf = f64::from(t);
        let inv = 1.0 - tf;
        Rgb8(
            (f64::from(self.0) * tf + f64::from(other.0) * inv).round().clamp(0.0, 255.0) as u8,
            (f64::from(self.1) * tf + f64::from(other.1) * inv).round().clamp(0.0, 255.0) as u8,
            (f64::from(self.2) * tf + f64::from(other.2) * inv).round().clamp(0.0, 255.0) as u8,
        )
    }

    fn from_argb(argb: u32) -> Self {
        let (r, g, b) = mcu::rgb_from_argb(argb);
        Self(r, g, b)
    }

    #[cfg(test)]
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
}

pub fn parse_hex(hex: &str) -> Rgb8 {
    let h = hex.trim().trim_start_matches('#');
    if h.is_ascii()
        && h.len() >= 6
        && let (Ok(r), Ok(g), Ok(b)) =
            (u8::from_str_radix(&h[0..2], 16), u8::from_str_radix(&h[2..4], 16), u8::from_str_radix(&h[4..6], 16))
    {
        return Rgb8(r, g, b);
    }
    Rgb8(0x1e, 0x1e, 0x2e)
}

pub fn hsla_from_rgb(c: Rgb8) -> Hsla {
    let hex = ((c.0 as u32) << 16) | ((c.1 as u32) << 8) | (c.2 as u32);
    rgb_to_hsla(rgb(hex))
}

pub fn mix_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let ra = hsla_to_rgba(a);
    let rb = hsla_to_rgba(b);
    let inv = 1.0 - t;
    let r = (ra.color.red * t + rb.color.red * inv).clamp(0.0, 1.0);
    let g = (ra.color.green * t + rb.color.green * inv).clamp(0.0, 1.0);
    let bl = (ra.color.blue * t + rb.color.blue * inv).clamp(0.0, 1.0);
    let alpha = (ra.alpha * t + rb.alpha * inv).clamp(0.0, 1.0);
    let hex =
        (((r * 255.0).round() as u32) << 16) | (((g * 255.0).round() as u32) << 8) | ((bl * 255.0).round() as u32);
    rgb_to_hsla(rgb(hex)).with_alpha(alpha)
}

fn from_token_map(
    is_dark: bool,
    base: Option<&serde_json::Map<String, Value>>,
    overrides: Option<&serde_json::Map<String, Value>>,
) -> SeimeiTheme {
    let get =
        |k: &str| overrides.and_then(|o| o.get(k)).or_else(|| base.and_then(|b| b.get(k))).and_then(Value::as_str);
    let rgb = |k: &str, fallback: &str| parse_hex(get(k).unwrap_or(fallback));
    let surface = rgb("surface", "#1e1e2e");
    let primary = rgb("primary", "#cba6f7");
    let outline = rgb("outline", "#6c7086");
    let ok = rgb("ok", "#a6e3a1");
    let warn = rgb("warn", "#fab387");
    let error = rgb("error", "#f38ba8");

    let on_color = |k: &str, c: Rgb8, mix_t: f32| {
        get(k).map(parse_hex).unwrap_or_else(|| if is_dark { c.mix(Rgb8(0, 0, 0), mix_t) } else { Rgb8(255, 255, 255) })
    };
    let on_ok = on_color("on-ok", ok, 0.18);
    let on_warn = on_color("on-warn", warn, 0.22);
    let on_error = on_color("on-error", error, 0.18);

    SeimeiTheme {
        is_dark,
        surface: hsla_from_rgb(surface),
        surface_low: hsla_from_rgb(rgb("surface-low", "#181825")),
        surface_lowest: hsla_from_rgb(rgb("surface-lowest", "#11111b")),
        container: hsla_from_rgb(rgb("container", "#26263a")),
        container_high: hsla_from_rgb(rgb("container-high", "#313244")),
        container_highest: hsla_from_rgb(rgb("container-highest", "#3a3b50")),
        primary: hsla_from_rgb(primary),
        on_primary: hsla_from_rgb(rgb("on-primary", "#2d1b47")),
        primary_container: hsla_from_rgb(rgb("primary-container", "#3d3552")),
        on_primary_container: hsla_from_rgb(rgb("on-primary-container", "#ecdcff")),
        inverse_primary: hsla_from_rgb(rgb("inverse-primary", "#7028d9")),
        tonal: hsla_from_rgb(rgb("tonal", "#35384d")),
        on_tonal: hsla_from_rgb(rgb("on-tonal", "#dfe3ff")),
        ok: hsla_from_rgb(ok),
        on_ok: hsla_from_rgb(on_ok),
        ok_container: hsla_from_rgb(rgb("ok-container", "#364142")),
        on_ok_container: hsla_from_rgb(rgb("on-ok-container", "#c8f3c3")),
        warn: hsla_from_rgb(warn),
        on_warn: hsla_from_rgb(on_warn),
        warn_container: hsla_from_rgb(rgb("warn-container", "#45393e")),
        on_warn_container: hsla_from_rgb(rgb("on-warn-container", "#ffdcc4")),
        error: hsla_from_rgb(error),
        on_error: hsla_from_rgb(on_error),
        error_container: hsla_from_rgb(rgb("error-container", "#45293a")),
        on_error_container: hsla_from_rgb(rgb("on-error-container", "#ffd0dc")),
        text: hsla_from_rgb(rgb("text", "#cdd6f4")),
        text_2: hsla_from_rgb(rgb("text-2", "#bac2de")),
        text_3: hsla_from_rgb(rgb("text-3", "#a6adc8")),
        outline: hsla_from_rgb(outline),
        outline_variant: hsla_from_rgb(outline.mix(surface, 0.45)),
    }
}

struct MaterialYouPalette {
    surface: Rgb8,
    surface_low: Rgb8,
    surface_lowest: Rgb8,
    container: Rgb8,
    container_high: Rgb8,
    container_highest: Rgb8,
    primary: Rgb8,
    on_primary: Rgb8,
    primary_container: Rgb8,
    on_primary_container: Rgb8,
    inverse_primary: Rgb8,
    tonal: Rgb8,
    on_tonal: Rgb8,
    #[cfg(test)]
    tint: Rgb8,
    ok: Rgb8,
    on_ok: Rgb8,
    ok_container: Rgb8,
    on_ok_container: Rgb8,
    warn: Rgb8,
    on_warn: Rgb8,
    warn_container: Rgb8,
    on_warn_container: Rgb8,
    error: Rgb8,
    on_error: Rgb8,
    error_container: Rgb8,
    on_error_container: Rgb8,
    text: Rgb8,
    text_2: Rgb8,
    text_3: Rgb8,
    outline: Rgb8,
}

fn compute_material_you_palette(raw: &Value, is_dark: bool, seed_hex: &str) -> MaterialYouPalette {
    let seed_argb = mcu::argb_from_hex(seed_hex).unwrap_or_else(|| mcu::argb_from_hex(DEFAULT_MATERIAL_SEED).unwrap());
    let scheme = mcu::SchemeTonalSpot::new(mcu::Hct::from_int(seed_argb), is_dark, 0.0);

    let surface = Rgb8::from_argb(scheme.surface());
    let surface_lowest = Rgb8::from_argb(scheme.surface_container_lowest());
    let surface_low = surface.mix(surface_lowest, 0.5);
    let container = Rgb8::from_argb(scheme.surface_container());
    let container_high = Rgb8::from_argb(scheme.surface_container_high());
    let container_highest = Rgb8::from_argb(scheme.surface_container_highest());
    let primary = Rgb8::from_argb(scheme.primary());
    let on_primary = Rgb8::from_argb(scheme.on_primary());
    let primary_container = Rgb8::from_argb(scheme.primary_container());
    let on_primary_container = Rgb8::from_argb(scheme.on_primary_container());
    let inverse_primary = Rgb8::from_argb(scheme.inverse_primary());
    let tonal = Rgb8::from_argb(scheme.secondary_container());
    let on_tonal = Rgb8::from_argb(scheme.on_secondary_container());
    let error = Rgb8::from_argb(scheme.error());
    let on_error = Rgb8::from_argb(scheme.on_error());
    let error_container = Rgb8::from_argb(scheme.error_container());
    let on_error_container = Rgb8::from_argb(scheme.on_error_container());
    let text = Rgb8::from_argb(scheme.on_surface());
    let text_2 = Rgb8::from_argb(scheme.on_surface_variant());
    let text_3 = text_2.mix(surface, 0.78);
    let outline = Rgb8::from_argb(scheme.outline());
    #[cfg(test)]
    let tint = primary.mix(surface, 0.07);

    let side = &raw[if is_dark { "dark" } else { "light" }];
    let ok = parse_hex(side["ok"].as_str().unwrap_or("#9cd67d"));
    let warn = parse_hex(side["warn"].as_str().unwrap_or("#ffb68a"));
    let box_of = |c: Rgb8| c.mix(surface, if is_dark { 0.18 } else { 0.14 });
    let on_of = |c: Rgb8| if is_dark { c.mix(Rgb8(255, 255, 255), 0.46) } else { c.mix(Rgb8(0, 0, 0), 0.5) };
    let on_ok = if is_dark { ok.mix(Rgb8(0, 0, 0), 0.18) } else { Rgb8(255, 255, 255) };
    let on_warn = if is_dark { warn.mix(Rgb8(0, 0, 0), 0.22) } else { Rgb8(255, 255, 255) };

    MaterialYouPalette {
        surface,
        surface_low,
        surface_lowest,
        container,
        container_high,
        container_highest,
        primary,
        on_primary,
        primary_container,
        on_primary_container,
        inverse_primary,
        tonal,
        on_tonal,
        #[cfg(test)]
        tint,
        ok,
        on_ok,
        ok_container: box_of(ok),
        on_ok_container: on_of(ok),
        warn,
        on_warn,
        warn_container: box_of(warn),
        on_warn_container: on_of(warn),
        error,
        on_error,
        error_container,
        on_error_container,
        text,
        text_2,
        text_3,
        outline,
    }
}

/// Generates an exact Material 3 SchemeTonalSpot palette matching web/mcu.js and web/theme.js:89-107.
fn build_material_you(raw: &Value, is_dark: bool, seed_hex: &str) -> SeimeiTheme {
    let p = compute_material_you_palette(raw, is_dark, seed_hex);

    SeimeiTheme {
        is_dark,
        surface: hsla_from_rgb(p.surface),
        surface_low: hsla_from_rgb(p.surface_low),
        surface_lowest: hsla_from_rgb(p.surface_lowest),
        container: hsla_from_rgb(p.container),
        container_high: hsla_from_rgb(p.container_high),
        container_highest: hsla_from_rgb(p.container_highest),
        primary: hsla_from_rgb(p.primary),
        on_primary: hsla_from_rgb(p.on_primary),
        primary_container: hsla_from_rgb(p.primary_container),
        on_primary_container: hsla_from_rgb(p.on_primary_container),
        inverse_primary: hsla_from_rgb(p.inverse_primary),
        tonal: hsla_from_rgb(p.tonal),
        on_tonal: hsla_from_rgb(p.on_tonal),
        ok: hsla_from_rgb(p.ok),
        on_ok: hsla_from_rgb(p.on_ok),
        ok_container: hsla_from_rgb(p.ok_container),
        on_ok_container: hsla_from_rgb(p.on_ok_container),
        warn: hsla_from_rgb(p.warn),
        on_warn: hsla_from_rgb(p.on_warn),
        warn_container: hsla_from_rgb(p.warn_container),
        on_warn_container: hsla_from_rgb(p.on_warn_container),
        error: hsla_from_rgb(p.error),
        on_error: hsla_from_rgb(p.on_error),
        error_container: hsla_from_rgb(p.error_container),
        on_error_container: hsla_from_rgb(p.on_error_container),
        text: hsla_from_rgb(p.text),
        text_2: hsla_from_rgb(p.text_2),
        text_3: hsla_from_rgb(p.text_3),
        outline: hsla_from_rgb(p.outline),
        outline_variant: hsla_from_rgb(p.outline.mix(p.surface, 0.45)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hsla_hex(c: Hsla) -> String {
        let rgba = hsla_to_rgba(c);
        let r = (rgba.color.red * 255.0).round().clamp(0.0, 255.0) as u8;
        let g = (rgba.color.green * 255.0).round().clamp(0.0, 255.0) as u8;
        let b = (rgba.color.blue * 255.0).round().clamp(0.0, 255.0) as u8;
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    #[test]
    fn loads_all_builtin_themes() {
        for preset in BUILTIN_THEMES {
            let dark = SeimeiTheme::resolve(preset, true, None, None, None);
            let light = SeimeiTheme::resolve(preset, false, None, None, None);
            assert!(dark.is_dark);
            assert!(!light.is_dark);
        }
    }

    /// Extracts all palette roles as hex strings in a fixed field order.
    #[rustfmt::skip]
    fn palette_hexes(p: &MaterialYouPalette) -> [String; 28] {
        [
            p.surface.to_hex(), p.surface_low.to_hex(), p.surface_lowest.to_hex(), p.container.to_hex(),
            p.container_high.to_hex(), p.container_highest.to_hex(), p.primary.to_hex(), p.on_primary.to_hex(),
            p.primary_container.to_hex(), p.on_primary_container.to_hex(), p.inverse_primary.to_hex(),
            p.tonal.to_hex(), p.on_tonal.to_hex(), p.tint.to_hex(), p.error.to_hex(), p.on_error.to_hex(),
            p.error_container.to_hex(), p.on_error_container.to_hex(), p.text.to_hex(), p.text_2.to_hex(),
            p.text_3.to_hex(), p.outline.to_hex(), p.ok_container.to_hex(), p.on_ok_container.to_hex(),
            p.on_ok.to_hex(), p.warn_container.to_hex(), p.on_warn_container.to_hex(), p.on_warn.to_hex(),
        ]
    }

    #[test]
    fn material_you_default_seed_matches_web_mcu_exact_hex() {
        let raw: Value = serde_json::from_str(MATERIAL_YOU_JSON).expect("material-you json");
        let dark_expected = [
            "#141218", "#121016", "#0f0d13", "#211f24", "#2b292f", "#36343a", "#cfbdfe", "#36275d", "#4d3d75",
            "#e9ddff", "#65558f", "#4a4458", "#e8def8", "#211e28", "#ffb4ab", "#690005", "#93000a", "#ffdad6",
            "#e6e0e9", "#cac4cf", "#a29da7", "#948f99", "#2c352a", "#d1ecc3", "#1c2717", "#3e302d", "#ffddc9",
            "#38281e",
        ];
        let light_expected = [
            "#fdf7ff", "#fefbff", "#ffffff", "#f2ecf4", "#ece6ee", "#e6e0e9", "#65558f", "#ffffff", "#e9ddff",
            "#4d3d75", "#cfbdfe", "#e8def8", "#4a4458", "#f2ecf7", "#ba1a1a", "#ffffff", "#ffdad6", "#93000a",
            "#1d1b20", "#49454e", "#716c75", "#7a757f", "#e1e3e0", "#1c3510", "#ffffff", "#ede0db", "#462800",
            "#ffffff",
        ];
        let d = compute_material_you_palette(&raw, true, "#6750a4");
        let l = compute_material_you_palette(&raw, false, "#6750a4");
        assert_eq!(palette_hexes(&d), dark_expected.map(String::from));
        assert_eq!(palette_hexes(&l), light_expected.map(String::from));

        // Hsla roundtrip via SeimeiTheme::resolve.
        let rd = SeimeiTheme::resolve("material-you", true, None, Some("#6750a4"), None);
        #[rustfmt::skip]
        assert_eq!(
            [hsla_hex(rd.surface), hsla_hex(rd.primary), hsla_hex(rd.error_container)],
            ["#141218", "#cfbdfe", "#93000a"].map(String::from)
        );
        let rl = SeimeiTheme::resolve("material-you", false, None, Some("#6750a4"), None);
        #[rustfmt::skip]
        assert_eq!(
            [hsla_hex(rl.surface), hsla_hex(rl.error), hsla_hex(rl.on_primary_container)],
            ["#fdf7ff", "#ba1a1a", "#4d3d75"].map(String::from)
        );
    }

    #[test]
    fn material_you_diverse_seeds_match_web_mcu() {
        let raw: Value = serde_json::from_str(MATERIAL_YOU_JSON).expect("material-you json");
        // (seed, is_dark, surface, primary, primary_container, tonal, error)
        let cases = [
            ("#006a6a", true, "#0e1514", "#80d5d4", "#004f4f", "#324b4b", "#ffb4ab"),
            ("#006a6a", false, "#f4fbfa", "#006a6a", "#9cf1f0", "#cce8e7", "#ba1a1a"),
            ("#ff0000", true, "#1a1110", "#ffb4a8", "#73342a", "#5d3f3b", "#ffb4ab"),
            ("#ff0000", false, "#fff8f6", "#904b40", "#ffdad4", "#ffdad4", "#ba1a1a"),
            ("#ffd600", true, "#16130b", "#ddc56e", "#544600", "#4e462a", "#ffb4ab"),
            ("#ffffff", true, "#0e1415", "#82d3e0", "#004f58", "#334b4f", "#ffb4ab"),
            ("#ffffff", false, "#f5fafb", "#006874", "#9eeffd", "#cde7ec", "#ba1a1a"),
            ("#808080", true, "#0e1415", "#82d3e0", "#004f58", "#334b4f", "#ffb4ab"),
            ("#386a20", true, "#11140f", "#a9d291", "#2d4f1c", "#3e4a35", "#ffb4ab"),
            ("#386a20", false, "#f8faf0", "#446732", "#c5efab", "#d8e7cb", "#ba1a1a"),
        ];
        for (seed, is_dark, surface, primary, primary_container, tonal, error) in cases {
            let p = compute_material_you_palette(&raw, is_dark, seed);
            let ctx = format!("{seed} dark={is_dark}");
            assert_eq!(p.surface.to_hex(), surface, "surface {ctx}");
            assert_eq!(p.primary.to_hex(), primary, "primary {ctx}");
            assert_eq!(p.primary_container.to_hex(), primary_container, "primary_container {ctx}");
            assert_eq!(p.tonal.to_hex(), tonal, "tonal {ctx}");
            assert_eq!(p.error.to_hex(), error, "error {ctx}");
        }
    }

    #[test]
    fn theme_config_layers_server_defaults_phone_seed_and_appearance() {
        let server = ThemeDefaults {
            preset: Some("nord".into()),
            mode: Some("light".into()),
            accent: Some("teal".into()),
            seed: Some("#006a6a".into()),
            custom: Some(serde_json::json!({
                "name": "Solarized",
                "dark": { "label": "Dark", "surface": "#002b36", "primary": "#268bd2" },
                "light": { "label": "Light", "surface": "#fdf6e3", "primary": "#268bd2" }
            })),
        };
        let cfg = ThemeConfig::from_overrides(None, None, None, None, Some(&server), None, true);
        assert_eq!((cfg.preset.as_str(), cfg.mode.as_str(), cfg.is_dark), ("nord", "light", false));
        assert_eq!(cfg.accent.as_deref(), Some("teal"));
        assert_eq!(cfg.seed, "#006a6a");
        assert!(cfg.has_custom);

        let phone = ThemeSeedRecord { seed: Some("#386a20".into()), from: Some("Pixel 9".into()), at: Some(1.0) };
        #[rustfmt::skip]
        let cfg_phone = ThemeConfig::from_overrides(
            Some("material-you"), Some("system"), None, Some("#ff0000"), Some(&server), Some(&phone), true,
        );
        assert_eq!(cfg_phone.seed, "#386a20");
        assert!(cfg_phone.is_dark);
        assert_eq!(phone_seed_subtitle(Some(&phone)), "From Pixel 9's wallpaper");

        let emu = ThemeSeedRecord { seed: Some("#386a20".into()), from: Some("sdk_gphone64".into()), at: None };
        assert_eq!(phone_seed_subtitle(Some(&emu)), "From your phone's wallpaper");
        assert_eq!(phone_seed_subtitle(None), "Custom seed");

        let (title, sub) = preset_title_and_subtitle("custom", true, Some(&server), None);
        assert_eq!((title.as_str(), sub.as_str()), ("Solarized", "Dark"));

        let fallback = ThemeConfig::from_overrides(Some("custom"), None, None, None, None, None, false);
        assert_eq!((fallback.preset.as_str(), fallback.is_dark), ("catppuccin", false));
    }

    #[test]
    fn font_builders_include_cyrillic_and_system_fallbacks() {
        let sans = sans_font();
        assert_eq!(sans.family.as_ref(), FONT_SANS);
        let sans_fb = sans.fallbacks.expect("sans fallbacks");
        assert!(sans_fb.fallback_list().iter().any(|f| f == FONT_SANS_CYR));
        assert!(sans_fb.fallback_list().iter().any(|f| f == "sans-serif"));
        let mono = mono_font();
        assert_eq!(mono.family.as_ref(), FONT_MONO);
        let mono_fb = mono.fallbacks.expect("mono fallbacks");
        assert!(mono_fb.fallback_list().iter().any(|f| f == FONT_MONO_CYR));
        assert!(mono_fb.fallback_list().iter().any(|f| f == "monospace"));
        assert_eq!(tabular_font().features.0.as_slice(), &[("tnum".to_string(), 1)]);
        assert_eq!(tabular_mono_font().features.0.as_slice(), &[("tnum".to_string(), 1)]);
    }

    #[test]
    fn all_themes_populate_on_error_tokens() {
        for preset in BUILTIN_THEMES {
            for is_dark in [true, false] {
                let t = SeimeiTheme::resolve(preset, is_dark, None, None, None);
                assert!(t.on_error.alpha > 0.99, "{preset} dark={is_dark} missing on_error");
                assert_ne!(hsla_hex(t.on_error), hsla_hex(t.error), "{preset} dark={is_dark} on_error contrast");
            }
        }
        for preset in ["rose-pine", "gruvbox", "nord"] {
            let light = SeimeiTheme::resolve(preset, false, None, None, None);
            assert_eq!(hsla_hex(light.on_error), "#ffffff", "{preset} light on_error fallback");
        }
    }

    #[test]
    fn parse_hex_handles_multibyte_utf8_without_panic() {
        let fallback = Rgb8(0x1e, 0x1e, 0x2e);
        for input in ["aééé", "aaaéé", "éaééé", "#aééé", "abc", "", "zzzzzz"] {
            assert_eq!(parse_hex(input), fallback, "{input:?}");
        }
        assert_eq!(parse_hex("#cba6f7"), Rgb8(0xcb, 0xa6, 0xf7));
        assert_eq!(parse_hex("cba6f7"), Rgb8(0xcb, 0xa6, 0xf7));
        assert_eq!(parse_hex("  #ff0000  "), Rgb8(0xff, 0x00, 0x00));
    }

    #[test]
    fn argb_from_hex_handles_multibyte_utf8_without_panic() {
        for input in ["aééé", "aaaéé", "éaééé", "ééé", "#aééé", "zz", ""] {
            assert_eq!(mcu::argb_from_hex(input), None, "{input:?}");
        }
        assert_eq!(mcu::argb_from_hex("#cba6f7"), Some(mcu::argb_from_rgb(0xcb, 0xa6, 0xf7)));
        assert_eq!(mcu::argb_from_hex("fff"), Some(mcu::argb_from_rgb(0xff, 0xff, 0xff)));
        assert_eq!(mcu::argb_from_hex("ffcba6f7"), Some(mcu::argb_from_rgb(0xcb, 0xa6, 0xf7)));
    }

    #[test]
    fn state_layers_composite_transparent_and_opaque_backgrounds() {
        let fg = hsla_from_rgb(Rgb8(0xcd, 0xd6, 0xf4));
        let opaque_bg = hsla_from_rgb(Rgb8(0x1e, 0x1e, 0x2e));

        // Transparent black keeps foreground hue/brightness with state-layer alpha.
        let h_tr = state_layer_hover(fg, gpui::transparent_black());
        assert!((h_tr.alpha - 0.08).abs() < 1e-4, "hover alpha over transparent_black: {}", h_tr.alpha);
        assert_eq!(hsla_hex(h_tr), hsla_hex(fg));

        let p_tr = state_layer_press(fg, gpui::transparent_black());
        assert!((p_tr.alpha - 0.14).abs() < 1e-4, "press alpha over transparent_black: {}", p_tr.alpha);
        assert_eq!(hsla_hex(p_tr), hsla_hex(fg));

        // Transparent foreground-tinted base behaves the same.
        let h_fg0 = state_layer_hover(fg, fg.with_alpha(0.0));
        assert!((h_fg0.alpha - 0.08).abs() < 1e-4);
        assert_eq!(hsla_hex(h_fg0), hsla_hex(fg));

        // Opaque background stays opaque and matches mix_hsla.
        let h_op = state_layer_hover(fg, opaque_bg);
        assert!((h_op.alpha - 1.0).abs() < 1e-4);
        assert_eq!(hsla_hex(h_op), hsla_hex(mix_hsla(fg, opaque_bg, 0.08)));

        let p_op = state_layer_press(fg, opaque_bg);
        assert!((p_op.alpha - 1.0).abs() < 1e-4);
        assert_eq!(hsla_hex(p_op), hsla_hex(mix_hsla(fg, opaque_bg, 0.14)));

        // Semi-transparent background uses Porter-Duff source-over alpha and weighting.
        let semi_bg = hsla_from_rgb(Rgb8(0x20, 0x20, 0x20)).with_alpha(0.20);
        let h_semi = state_layer_hover(fg, semi_bg);
        let expected_a = 0.08 + 0.20 * (1.0 - 0.08);
        assert!((h_semi.alpha - expected_a).abs() < 1e-4, "semi alpha: {} vs {}", h_semi.alpha, expected_a);
        let semi_rgb = hsla_to_rgba(h_semi);
        assert!(semi_rgb.color.red > 0.20 && semi_rgb.color.blue > 0.25);
    }
}

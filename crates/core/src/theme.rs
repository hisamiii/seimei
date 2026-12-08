//! Server-configured default and custom theme from config `[theme]`.
//! Resolves overrides on top of the built-in palettes in `web/themes/` using the same accent, status and contrast rules as `contrib/themes.py`.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value, json};

pub const PRESETS: [&str; 6] = ["catppuccin", "rose-pine", "gruvbox", "nord", "material-you", "oled"];
pub const MODES: [&str; 3] = ["system", "light", "dark"];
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

const TOKENS: [&str; 28] = [
    "surface",
    "surface-low",
    "surface-lowest",
    "container",
    "container-high",
    "container-highest",
    "primary",
    "on-primary",
    "primary-container",
    "on-primary-container",
    "inverse-primary",
    "tint",
    "tonal",
    "on-tonal",
    "ok",
    "warn",
    "error",
    "text",
    "text-2",
    "text-3",
    "outline",
    "warn-container",
    "on-warn-container",
    "ok-container",
    "on-ok-container",
    "error-container",
    "on-error-container",
    "on-warn",
];

const CATPPUCCIN_JSON: &str = include_str!("../../../web/themes/catppuccin.json");
const ROSE_PINE_JSON: &str = include_str!("../../../web/themes/rose-pine.json");
const GRUVBOX_JSON: &str = include_str!("../../../web/themes/gruvbox.json");
const NORD_JSON: &str = include_str!("../../../web/themes/nord.json");

/// One resolved side (dark or light) of a theme: every color token plus tint accents and its picker label.
#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub label: String,
    pub tokens: BTreeMap<String, String>,
    pub tints: Vec<String>,
}

impl Side {
    fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("label".into(), json!(self.label));
        for k in TOKENS {
            if let Some(v) = self.tokens.get(k) {
                obj.insert(k.into(), json!(v));
            }
        }
        obj.insert("tints".into(), json!(self.tints));
        Value::Object(obj)
    }

    fn css_vars(&self) -> String {
        let mut out = String::new();
        for k in TOKENS {
            if let Some(v) = self.tokens.get(k) {
                out.push_str(&format!("--{k}:{v};"));
            }
        }
        out
    }
}

/// A complete custom theme resolved for both dark and light modes, in the same shape as `web/themes/*.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomTheme {
    pub name: String,
    pub dark: Side,
    pub light: Side,
}

impl CustomTheme {
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "dark": self.dark.to_json(),
            "light": self.light.to_json(),
        })
    }
}

/// Server theme configuration from `[theme]` in `config.toml`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    /// Default theme id: one of PRESETS, or "custom" when custom color overrides are present.
    pub preset: Option<String>,
    /// Default color mode: "system", "light" or "dark".
    pub mode: Option<String>,
    /// Named Catppuccin accent (only used when no custom palette is built).
    pub accent: Option<String>,
    /// Default Material You seed color (#rrggbb).
    pub seed: Option<String>,
    /// Resolved custom palette when any hex accent or per-side color override is configured.
    pub custom: Option<CustomTheme>,
}

/// Validates and normalizes `#RGB` or `#RRGGBB` to lowercase `#rrggbb`.
pub fn normalize_hex(raw: &str) -> Option<String> {
    let s = raw.trim();
    let hex = s.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let b = hex.as_bytes();
            let expand = |c: u8| {
                let lo = (c as char).to_ascii_lowercase();
                [lo, lo]
            };
            let mut out = String::with_capacity(7);
            out.push('#');
            for &ch in b {
                let pair = expand(ch);
                out.push(pair[0]);
                out.push(pair[1]);
            }
            Some(out)
        }
        6 => Some(format!("#{}", hex.to_ascii_lowercase())),
        _ => None,
    }
}

fn normalize_name(raw: Option<&str>, fallback: &str) -> String {
    let clean: String = raw.unwrap_or("").chars().filter(|c| !c.is_control()).collect();
    let trimmed = crate::util::chars(clean.trim(), 40);
    if trimmed.is_empty() { fallback.into() } else { trimmed }
}

fn canonical_token(key: &str) -> Option<&'static str> {
    let norm = key.trim().to_ascii_lowercase().replace('_', "-");
    let mapped = match norm.as_str() {
        "bg" | "background" => "surface",
        "accent" => "primary",
        "fg" | "foreground" => "text",
        "muted" => "text-3",
        "border" => "outline",
        other => other,
    };
    TOKENS.iter().copied().find(|t| *t == mapped)
}

fn builtin_json(preset: &str) -> &'static str {
    match preset {
        "rose-pine" => ROSE_PINE_JSON,
        "gruvbox" => GRUVBOX_JSON,
        "nord" => NORD_JSON,
        _ => CATPPUCCIN_JSON,
    }
}

fn load_builtin_side(preset: &str, dark: bool, named_accent: Option<&str>) -> Side {
    let file: Value = serde_json::from_str(builtin_json(preset)).expect("built-in theme JSON");
    let side_key = if dark { "dark" } else { "light" };
    let side = file[side_key].as_object().expect("built-in theme side");
    let mut tokens = BTreeMap::new();
    for k in TOKENS {
        if let Some(v) = side.get(k).and_then(Value::as_str) {
            tokens.insert(k.into(), v.to_string());
        }
    }
    if matches!(preset, "catppuccin" | "oled")
        && let Some(acc) = named_accent
        && let Some(acc_obj) = file["accents"][side_key][acc].as_object()
    {
        for (k, v) in acc_obj {
            if let Some(s) = v.as_str() {
                tokens.insert(k.clone(), s.to_string());
            }
        }
    }
    if preset == "oled" {
        let surface = if dark { "#000000" } else { "#ffffff" };
        let set = |m: &mut BTreeMap<String, String>, k: &str, v: &str| {
            m.insert(k.into(), v.into());
        };
        if dark {
            set(&mut tokens, "surface", surface);
            set(&mut tokens, "surface-low", surface);
            set(&mut tokens, "surface-lowest", "#0d0d12");
            set(&mut tokens, "container", "#14141a");
            set(&mut tokens, "container-high", "#1d1d25");
            set(&mut tokens, "container-highest", "#272732");
            let pc = mix(&tokens["primary-container"], surface, 0.75);
            let tint = mix(&tokens["primary"], surface, 0.08);
            let wc = mix(&tokens["warn"], surface, 0.18);
            let oc = mix(&tokens["ok"], surface, 0.18);
            let ec = mix(&tokens["error"], surface, 0.20);
            tokens.insert("primary-container".into(), pc);
            tokens.insert("tint".into(), tint);
            set(&mut tokens, "tonal", "#20202b");
            set(&mut tokens, "on-tonal", "#e4e6f5");
            set(&mut tokens, "text", "#f0f2fa");
            set(&mut tokens, "text-2", "#c2c6d8");
            set(&mut tokens, "text-3", "#8e93a8");
            set(&mut tokens, "outline", "#525568");
            tokens.insert("warn-container".into(), wc);
            tokens.insert("ok-container".into(), oc);
            tokens.insert("error-container".into(), ec);
        } else {
            set(&mut tokens, "surface", surface);
            set(&mut tokens, "surface-low", "#f6f6fa");
            set(&mut tokens, "surface-lowest", "#eeeef4");
            set(&mut tokens, "container", "#f2f2f7");
            set(&mut tokens, "container-high", "#e8e8f0");
            set(&mut tokens, "container-highest", "#dcdce6");
            let tint = mix(&tokens["primary"], surface, 0.07);
            tokens.insert("tint".into(), tint);
            set(&mut tokens, "tonal", "#e2e4f0");
            set(&mut tokens, "on-tonal", "#3a3d52");
            set(&mut tokens, "text", "#1c1d24");
            set(&mut tokens, "text-2", "#45475a");
            set(&mut tokens, "text-3", "#66697d");
            set(&mut tokens, "outline", "#8a8d9e");
        }
    }
    let tints = side
        .get("tints")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let label = if preset == "oled" {
        if dark { "True black" } else { "Pure white" }.to_string()
    } else {
        side.get("label").and_then(Value::as_str).unwrap_or(if dark { "Dark" } else { "Light" }).to_string()
    };
    Side { label, tokens, tints }
}

fn rgb(hex: &str) -> [u8; 3] {
    let h = hex.trim_start_matches('#');
    [
        u8::from_str_radix(&h[0..2], 16).unwrap_or(0),
        u8::from_str_radix(&h[2..4], 16).unwrap_or(0),
        u8::from_str_radix(&h[4..6], 16).unwrap_or(0),
    ]
}

/// t of a, the rest b: matches `contrib/themes.py` and `web/theme.js`.
fn mix(a: &str, b: &str, t: f64) -> String {
    let [ar, ag, ab] = rgb(a);
    let [br, bg, bb] = rgb(b);
    let ch = |x: u8, y: u8| (x as f64 * t + y as f64 * (1.0 - t)).round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", ch(ar, br), ch(ag, bg), ch(ab, bb))
}

fn luminance(hex: &str) -> f64 {
    let [r, g, b] = rgb(hex);
    let lin = |c: u8| {
        let s = c as f64 / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

fn contrast(a: &str, b: &str) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Steps a derived foreground token toward black or white until it meets the WCAG contrast ratio on its background.
fn ensure_contrast(fg: &str, bg: &str, min_ratio: f64) -> String {
    if contrast(fg, bg) >= min_ratio {
        return fg.to_string();
    }
    let away = if contrast("#000000", bg) >= contrast("#ffffff", bg) { "#000000" } else { "#ffffff" };
    let mut cur = fg.to_string();
    for _ in 0..80 {
        if contrast(&cur, bg) >= min_ratio {
            break;
        }
        cur = mix(away, &cur, 0.06);
    }
    if contrast(&cur, bg) < min_ratio { away.to_string() } else { cur }
}

#[derive(Default)]
struct SideOverrides {
    label: Option<String>,
    tokens: BTreeMap<&'static str, String>,
    tints: Option<Vec<String>>,
}

impl SideOverrides {
    fn is_empty(&self) -> bool {
        self.label.is_none() && self.tokens.is_empty() && self.tints.is_none()
    }
}

fn parse_side_overrides(section: &str, table: &toml::Table) -> SideOverrides {
    let mut out = SideOverrides::default();
    for (k, v) in table {
        if k == "label" {
            match v.as_str() {
                Some(s) => out.label = Some(normalize_name(Some(s), "")).filter(|l| !l.is_empty()),
                None => eprintln!("WARNING seimei.theme: [{section}] label must be a string; ignored"),
            }
            continue;
        }
        if k == "tints" {
            match v.as_array() {
                Some(arr) => {
                    let mut parsed = vec![];
                    for item in arr {
                        match item.as_str().and_then(normalize_hex) {
                            Some(hex) => parsed.push(hex),
                            None => eprintln!(
                                "WARNING seimei.theme: [{section}] tints entry {item} is not #RGB/#RRGGBB; ignored"
                            ),
                        }
                    }
                    if !parsed.is_empty() {
                        out.tints = Some(parsed);
                    }
                }
                None => eprintln!("WARNING seimei.theme: [{section}] tints must be a list of hex colors; ignored"),
            }
            continue;
        }
        let Some(token) = canonical_token(k) else {
            eprintln!("WARNING seimei.theme: [{section}] unknown token {k:?}; ignored");
            continue;
        };
        match v.as_str().and_then(normalize_hex) {
            Some(hex) => {
                out.tokens.insert(token, hex);
            }
            None => eprintln!("WARNING seimei.theme: [{section}] {k} = {v} is not #RGB or #RRGGBB; ignored"),
        }
    }
    out
}

fn resolve_side(
    base_preset: &str,
    dark: bool,
    named_accent: Option<&str>,
    top_primary: Option<&str>,
    over: &SideOverrides,
) -> Side {
    let mut side = load_builtin_side(base_preset, dark, named_accent);
    side.label = over.label.clone().unwrap_or_else(|| if dark { "Dark".into() } else { "Light".into() });
    let mut explicit: HashSet<&'static str> = HashSet::new();
    if let Some(p) = top_primary {
        side.tokens.insert("primary".into(), p.to_string());
        explicit.insert("primary");
    }
    for (&k, v) in &over.tokens {
        side.tokens.insert(k.into(), v.clone());
        explicit.insert(k);
    }
    if let Some(tints) = &over.tints {
        side.tints = tints.clone();
    }

    let surface = side.tokens["surface"].clone();
    let lowest = side.tokens["surface-lowest"].clone();
    let primary = side.tokens["primary"].clone();
    let ok = side.tokens["ok"].clone();
    let warn = side.tokens["warn"].clone();
    let error = side.tokens["error"].clone();
    let mut set_derived = |k: &'static str, v: String| {
        if !explicit.contains(k) {
            side.tokens.insert(k.into(), v);
        }
    };

    if explicit.contains("primary") || explicit.contains("surface") || explicit.contains("surface-lowest") {
        set_derived("on-primary", if dark { mix(&primary, &lowest, 0.18) } else { "#ffffff".into() });
        set_derived("primary-container", mix(&primary, &surface, 0.16));
        set_derived(
            "on-primary-container",
            if dark { mix(&primary, "#ffffff", 0.38) } else { mix(&primary, "#000000", 0.55) },
        );
        set_derived(
            "inverse-primary",
            if dark { mix(&primary, "#000000", 0.55) } else { mix(&primary, "#ffffff", 0.45) },
        );
        set_derived("tint", mix(&primary, &surface, if dark { 0.07 } else { 0.06 }));
    }

    let on_status = |c: &str| if dark { mix(c, "#ffffff", 0.46) } else { mix(c, "#000000", 0.5) };
    let box_status = |c: &str| mix(c, &surface, if dark { 0.18 } else { 0.14 });
    if explicit.contains("ok") || explicit.contains("surface") {
        set_derived("ok-container", box_status(&ok));
        set_derived("on-ok-container", on_status(&ok));
    }
    if explicit.contains("warn") || explicit.contains("surface") {
        set_derived("warn-container", box_status(&warn));
        set_derived("on-warn-container", on_status(&warn));
        set_derived("on-warn", if dark { mix(&warn, "#000000", 0.22) } else { "#ffffff".into() });
    }
    if explicit.contains("error") || explicit.contains("surface") {
        set_derived("error-container", box_status(&error));
        set_derived("on-error-container", on_status(&error));
    }

    // Keep auto-derived foregrounds readable against their paired surfaces without altering explicit user colors.
    for (fg, bg) in [
        ("on-primary", "primary"),
        ("on-primary-container", "primary-container"),
        ("on-warn", "warn"),
        ("on-warn-container", "warn-container"),
        ("on-ok-container", "ok-container"),
        ("on-error-container", "error-container"),
    ] {
        if !explicit.contains(fg) {
            let adjusted = ensure_contrast(&side.tokens[fg], &side.tokens[bg], 4.5);
            side.tokens.insert(fg.into(), adjusted);
        }
    }

    side
}

impl Config {
    /// Parses a `[theme]` table directly from a TOML snippet.
    pub fn from_toml_str(s: &str) -> Result<Config, String> {
        let table: toml::Table = s.parse().map_err(|e: toml::de::Error| e.to_string())?;
        Ok(Self::from_toml(Some(&table)))
    }

    /// Parses `[theme]` from `config.toml`; unknown or invalid entries log a warning and fall back cleanly.
    pub fn from_toml(table: Option<&toml::Table>) -> Config {
        let Some(t) = table else { return Config::default() };

        let mut base_preset: Option<String> = None;
        if let Some(v) = t.get("preset") {
            match v.as_str() {
                Some(p) if PRESETS.contains(&p) => base_preset = Some(p.to_string()),
                _ => eprintln!(
                    "WARNING seimei.theme: [theme] preset = {v} is not one of {}; ignored",
                    PRESETS.join(", ")
                ),
            }
        }

        let mut mode: Option<String> = None;
        if let Some(v) = t.get("mode") {
            match v.as_str() {
                Some(m) if MODES.contains(&m) => mode = Some(m.to_string()),
                _ => eprintln!("WARNING seimei.theme: [theme] mode = {v} is not one of {}; ignored", MODES.join(", ")),
            }
        }

        let mut named_accent: Option<String> = None;
        let mut hex_primary: Option<String> = None;
        if let Some(v) = t.get("accent") {
            match v.as_str() {
                Some(a) if a.trim().starts_with('#') => match normalize_hex(a) {
                    Some(h) => hex_primary = Some(h),
                    None => eprintln!("WARNING seimei.theme: [theme] accent = {v} is not #RGB or #RRGGBB; ignored"),
                },
                Some(a) if CATPPUCCIN_ACCENTS.contains(&a) => named_accent = Some(a.to_string()),
                _ => eprintln!(
                    "WARNING seimei.theme: [theme] accent = {v} is not a Catppuccin accent or #RGB/#RRGGBB; ignored"
                ),
            }
        }

        if let Some(v) = t.get("primary") {
            match v.as_str().and_then(normalize_hex) {
                Some(h) => hex_primary = Some(h),
                None => eprintln!("WARNING seimei.theme: [theme] primary = {v} is not #RGB or #RRGGBB; ignored"),
            }
        }

        let mut seed: Option<String> = None;
        if let Some(v) = t.get("seed") {
            match v.as_str().and_then(normalize_hex) {
                Some(h) => seed = Some(h),
                None => eprintln!("WARNING seimei.theme: [theme] seed = {v} is not #RGB or #RRGGBB; ignored"),
            }
        }

        let custom_name = normalize_name(t.get("name").and_then(|v| v.as_str()), "Custom");
        let dark_over = match t.get("dark") {
            Some(toml::Value::Table(sub)) => parse_side_overrides("theme.dark", sub),
            Some(_) => {
                eprintln!("WARNING seimei.theme: [theme.dark] must be a table; ignored");
                SideOverrides::default()
            }
            None => SideOverrides::default(),
        };
        let light_over = match t.get("light") {
            Some(toml::Value::Table(sub)) => parse_side_overrides("theme.light", sub),
            Some(_) => {
                eprintln!("WARNING seimei.theme: [theme.light] must be a table; ignored");
                SideOverrides::default()
            }
            None => SideOverrides::default(),
        };

        let has_custom = hex_primary.is_some() || !dark_over.is_empty() || !light_over.is_empty();
        if has_custom {
            let static_base = base_preset.as_deref().filter(|p| *p != "material-you").unwrap_or("catppuccin");
            let custom = CustomTheme {
                name: custom_name,
                dark: resolve_side(static_base, true, named_accent.as_deref(), hex_primary.as_deref(), &dark_over),
                light: resolve_side(static_base, false, named_accent.as_deref(), hex_primary.as_deref(), &light_over),
            };
            Config { preset: Some("custom".into()), mode, accent: None, seed, custom: Some(custom) }
        } else {
            Config { preset: base_preset, mode, accent: named_accent, seed, custom: None }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.preset.is_none()
            && self.mode.is_none()
            && self.accent.is_none()
            && self.seed.is_none()
            && self.custom.is_none()
    }

    /// JSON payload exposed in `/api/hello`, `/api/auth/me` and `/api/history`; None when `[theme]` is unconfigured.
    pub fn api_json(&self) -> Option<Value> {
        if self.is_empty() {
            return None;
        }
        let mut obj = Map::new();
        if let Some(p) = &self.preset {
            obj.insert("preset".into(), json!(p));
        }
        if let Some(m) = &self.mode {
            obj.insert("mode".into(), json!(m));
        }
        if let Some(a) = &self.accent {
            obj.insert("accent".into(), json!(a));
        }
        if let Some(s) = &self.seed {
            obj.insert("seed".into(), json!(s));
        }
        if let Some(c) = &self.custom {
            obj.insert("custom".into(), c.to_json());
        }
        Some(Value::Object(obj))
    }

    /// Compact JSON for `<meta name="seimei-theme">`; points the web page at `themes/custom.json` instead of inlining all tokens.
    pub fn web_meta_json(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut obj = Map::new();
        if let Some(p) = &self.preset {
            obj.insert("preset".into(), json!(p));
        }
        if let Some(m) = &self.mode {
            obj.insert("mode".into(), json!(m));
        }
        if let Some(a) = &self.accent {
            obj.insert("accent".into(), json!(a));
        }
        if let Some(s) = &self.seed {
            obj.insert("seed".into(), json!(s));
        }
        if self.custom.is_some() {
            obj.insert("custom".into(), json!(true));
        }
        serde_json::to_string(&Value::Object(obj)).ok()
    }

    /// Resolved `themes/custom.json` bytes for the web UI when custom colors are configured.
    pub fn custom_theme_json(&self) -> Option<Vec<u8>> {
        self.custom.as_ref().and_then(|c| serde_json::to_vec_pretty(&c.to_json()).ok())
    }

    fn effective_sides(&self) -> Option<(Side, Side)> {
        if self.is_empty() {
            return None;
        }
        if let Some(c) = &self.custom {
            return Some((c.dark.clone(), c.light.clone()));
        }
        let preset = self.preset.as_deref().unwrap_or("catppuccin");
        if preset == "material-you" {
            return None;
        }
        Some((
            load_builtin_side(preset, true, self.accent.as_deref()),
            load_builtin_side(preset, false, self.accent.as_deref()),
        ))
    }

    /// Initial `theme-color` / manifest surface hex for first paint, when `[theme]` changes the default surface.
    pub fn default_surface(&self) -> Option<String> {
        let (dark, light) = self.effective_sides()?;
        let side = if self.mode.as_deref() == Some("light") { &light } else { &dark };
        side.tokens.get("surface").cloned()
    }

    /// Default `:root` CSS variable block appended to `style.css` so first paint matches `[theme]` without inline styles.
    pub fn default_css(&self) -> Option<String> {
        let (dark, light) = self.effective_sides()?;
        let css = match self.mode.as_deref() {
            Some("light") => format!("\n:root{{color-scheme:light;{}}}\n", light.css_vars()),
            Some("dark") => format!("\n:root{{color-scheme:dark;{}}}\n", dark.css_vars()),
            _ => format!(
                "\n:root{{color-scheme:dark;{}}}\n@media (prefers-color-scheme:light){{:root{{color-scheme:light;{}}}}}\n",
                dark.css_vars(),
                light.css_vars(),
            ),
        };
        Some(css)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_hex_handles_short_long_case_and_invalid() {
        assert_eq!(normalize_hex("#f0a").as_deref(), Some("#ff00aa"));
        assert_eq!(normalize_hex("  #AbC123 ").as_deref(), Some("#abc123"));
        assert_eq!(normalize_hex("#123456").as_deref(), Some("#123456"));
        assert_eq!(normalize_hex("123456"), None);
        assert_eq!(normalize_hex("#12345"), None);
        assert_eq!(normalize_hex("#12345678"), None);
        assert_eq!(normalize_hex("#gggggg"), None);
        assert_eq!(normalize_hex(""), None);
    }

    #[test]
    fn empty_config_omits_everything() {
        let cfg = Config::from_toml(None);
        assert!(cfg.is_empty());
        assert_eq!(cfg.api_json(), None);
        assert_eq!(cfg.web_meta_json(), None);
        assert_eq!(cfg.custom_theme_json(), None);
        assert_eq!(cfg.default_css(), None);
        assert_eq!(cfg.default_surface(), None);
    }

    #[test]
    fn preset_and_mode_defaults_serialize_without_custom_palette() {
        let t: toml::Table = "preset = \"nord\"\nmode = \"light\"\nseed = \"#39f\"\n".parse().unwrap();
        let cfg = Config::from_toml(Some(&t));
        assert!(!cfg.is_empty());
        assert!(cfg.custom.is_none());
        let api = cfg.api_json().unwrap();
        assert_eq!(api, json!({"preset": "nord", "mode": "light", "seed": "#3399ff"}));
        assert_eq!(cfg.default_surface().as_deref(), Some("#eceff4"));
        let css = cfg.default_css().unwrap();
        assert!(css.contains("color-scheme:light") && css.contains("--surface:#eceff4;"), "{css}");
    }

    #[test]
    fn custom_accent_derives_readable_tokens_for_dark_and_light() {
        let t: toml::Table = "name = \"Solar\"\npreset = \"nord\"\naccent = \"#f9e2af\"\n".parse().unwrap();
        let cfg = Config::from_toml(Some(&t));
        assert_eq!(cfg.preset.as_deref(), Some("custom"));
        let custom = cfg.custom.as_ref().unwrap();
        assert_eq!(custom.name, "Solar");
        assert_eq!(custom.dark.tokens["surface"], "#2e3440");
        assert_eq!(custom.light.tokens["surface"], "#eceff4");
        assert_eq!(custom.dark.tokens["primary"], "#f9e2af");
        assert_eq!(custom.light.tokens["primary"], "#f9e2af");
        // Yellow primary must get dark readable on-primary in both dark and light modes.
        assert!(contrast(&custom.dark.tokens["on-primary"], &custom.dark.tokens["primary"]) >= 4.5);
        assert!(contrast(&custom.light.tokens["on-primary"], &custom.light.tokens["primary"]) >= 4.5);
        assert!(contrast(&custom.dark.tokens["on-primary-container"], &custom.dark.tokens["primary-container"]) >= 4.5);
        assert!(
            contrast(&custom.light.tokens["on-primary-container"], &custom.light.tokens["primary-container"]) >= 4.5
        );
    }

    #[test]
    fn per_side_overrides_accept_aliases_underscores_and_keep_explicit_values() {
        let t: toml::Table = r##"
            [dark]
            bg = "#101218"
            surface_low = "#0a0c10"
            accent = "#ff5588"
            on_primary = "#111111"
            fg = "#f0f4ff"
            [light]
            bg = "#fff"
            primary = "#0055cc"
        "##
        .parse()
        .unwrap();
        let cfg = Config::from_toml(Some(&t));
        let custom = cfg.custom.as_ref().unwrap();
        assert_eq!(custom.dark.tokens["surface"], "#101218");
        assert_eq!(custom.dark.tokens["surface-low"], "#0a0c10");
        assert_eq!(custom.dark.tokens["primary"], "#ff5588");
        assert_eq!(custom.dark.tokens["on-primary"], "#111111");
        assert_eq!(custom.dark.tokens["text"], "#f0f4ff");
        assert_eq!(custom.light.tokens["surface"], "#ffffff");
        assert_eq!(custom.light.tokens["primary"], "#0055cc");
    }

    #[test]
    fn invalid_values_are_ignored_safely() {
        let t: toml::Table = r##"
            preset = "unknown"
            mode = "neon"
            accent = "not-a-color"
            seed = "123456"
            [dark]
            surface = "red"
            nonexistent = "#123456"
        "##
        .parse()
        .unwrap();
        let cfg = Config::from_toml(Some(&t));
        assert!(cfg.is_empty());
    }

    #[test]
    fn oled_preset_resolves_true_black_and_pure_white() {
        let cfg = Config::from_toml_str("preset = \"oled\"\nmode = \"dark\"\n").unwrap();
        assert_eq!(cfg.preset.as_deref(), Some("oled"));
        assert_eq!(cfg.default_surface().as_deref(), Some("#000000"));
        let css = cfg.default_css().unwrap();
        assert!(css.contains("--surface:#000000;"));
        let light = Config::from_toml_str("preset = \"oled\"\nmode = \"light\"\n").unwrap();
        assert_eq!(light.default_surface().as_deref(), Some("#ffffff"));
    }
}

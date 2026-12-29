//! Server-configured `[theme]` resolution and CSS/JSON token generation over built-in `web/themes/*.json`.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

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

#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub label: String,
    pub tokens: BTreeMap<String, String>,
    pub tints: Vec<String>,
}

impl Side {
    fn to_json(&self) -> Value {
        let mut o = Map::from_iter([("label".into(), json!(self.label))]);
        for k in TOKENS {
            if let Some(v) = self.tokens.get(k) {
                o.insert(k.into(), json!(v));
            }
        }
        o.insert("tints".into(), json!(self.tints));
        Value::Object(o)
    }

    fn css_vars(&self) -> String {
        let mut out = String::new();
        for k in TOKENS {
            if let Some(v) = self.tokens.get(k) {
                let _ = write!(out, "--{k}:{v};");
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CustomTheme {
    pub name: String,
    pub dark: Side,
    pub light: Side,
}
impl CustomTheme {
    pub fn to_json(&self) -> Value {
        json!({"name": self.name, "dark": self.dark.to_json(), "light": self.light.to_json()})
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub preset: Option<String>,
    pub mode: Option<String>,
    pub accent: Option<String>,
    pub seed: Option<String>,
    pub custom: Option<CustomTheme>,
}

pub fn normalize_hex(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => Some(format!(
            "#{}",
            hex.bytes().flat_map(|b| [b as char, b as char]).collect::<String>().to_ascii_lowercase()
        )),
        6 => Some(format!("#{}", hex.to_ascii_lowercase())),
        _ => None,
    }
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

pub fn is_valid_token(key: &str) -> bool {
    canonical_token(key).is_some()
}

fn rgb(hex: &str) -> [u8; 3] {
    let h = hex.trim_start_matches('#');
    [0, 2, 4].map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0))
}

fn mix(a: &str, b: &str, t: f64) -> String {
    let ([ar, ag, ab], [br, bg, bb]) = (rgb(a), rgb(b));
    let ch = |x: u8, y: u8| (x as f64 * t + y as f64 * (1.0 - t)).round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", ch(ar, br), ch(ag, bg), ch(ab, bb))
}

fn contrast(a: &str, b: &str) -> f64 {
    let lum = |hex: &str| {
        let [r, g, b] = rgb(hex).map(|c| {
            let s = c as f64 / 255.0;
            if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (la, lb) = (lum(a), lum(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn ensure_contrast(fg: &str, bg: &str, min: f64) -> String {
    if contrast(fg, bg) >= min {
        return fg.into();
    }
    let away = if contrast("#000000", bg) >= contrast("#ffffff", bg) { "#000000" } else { "#ffffff" };
    let mut cur = fg.to_string();
    for _ in 0..80 {
        if contrast(&cur, bg) >= min {
            return cur;
        }
        cur = mix(away, &cur, 0.06);
    }
    if contrast(&cur, bg) < min { away.into() } else { cur }
}

fn load_builtin_side(preset: &str, dark: bool, named_accent: Option<&str>) -> Side {
    let raw = match preset {
        "rose-pine" => include_str!("../../../web/themes/rose-pine.json"),
        "gruvbox" => include_str!("../../../web/themes/gruvbox.json"),
        "nord" => include_str!("../../../web/themes/nord.json"),
        _ => include_str!("../../../web/themes/catppuccin.json"),
    };
    let file: Value = serde_json::from_str(raw).expect("theme JSON");
    let sk = if dark { "dark" } else { "light" };
    let side = file[sk].as_object().expect("theme side");
    let mut tokens: BTreeMap<String, String> =
        TOKENS.iter().filter_map(|&k| side.get(k)?.as_str().map(|v| (k.into(), v.into()))).collect();
    if matches!(preset, "catppuccin" | "oled")
        && let Some(acc) = named_accent
        && let Some(obj) = file["accents"][sk][acc].as_object()
    {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                tokens.insert(k.clone(), s.into());
            }
        }
    }
    if preset == "oled" {
        let surface = if dark { "#000000" } else { "#ffffff" };
        let fixed: &[(&str, &str)] = if dark {
            &[
                ("surface", surface),
                ("surface-low", surface),
                ("surface-lowest", "#0d0d12"),
                ("container", "#14141a"),
                ("container-high", "#1d1d25"),
                ("container-highest", "#272732"),
                ("tonal", "#20202b"),
                ("on-tonal", "#e4e6f5"),
                ("text", "#f0f2fa"),
                ("text-2", "#c2c6d8"),
                ("text-3", "#8e93a8"),
                ("outline", "#525568"),
            ]
        } else {
            &[
                ("surface", surface),
                ("surface-low", "#f6f6fa"),
                ("surface-lowest", "#eeeef4"),
                ("container", "#f2f2f7"),
                ("container-high", "#e8e8f0"),
                ("container-highest", "#dcdce6"),
                ("tonal", "#e2e4f0"),
                ("on-tonal", "#3a3d52"),
                ("text", "#1c1d24"),
                ("text-2", "#45475a"),
                ("text-3", "#66697d"),
                ("outline", "#8a8d9e"),
            ]
        };
        for &(k, v) in fixed {
            tokens.insert(k.into(), v.into());
        }
        if dark {
            for (dst, src, w) in [
                ("primary-container", "primary-container", 0.75),
                ("tint", "primary", 0.08),
                ("warn-container", "warn", 0.18),
                ("ok-container", "ok", 0.18),
                ("error-container", "error", 0.20),
            ] {
                tokens.insert(dst.into(), mix(&tokens[src], surface, w));
            }
        } else {
            tokens.insert("tint".into(), mix(&tokens["primary"], surface, 0.07));
        }
    }
    let tints = side["tints"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let label = if preset == "oled" {
        if dark { "True black" } else { "Pure white" }.into()
    } else {
        side.get("label").and_then(Value::as_str).unwrap_or(if dark { "Dark" } else { "Light" }).into()
    };
    Side { label, tokens, tints }
}

#[derive(Default)]
struct SideOver {
    label: Option<String>,
    tokens: BTreeMap<&'static str, String>,
    tints: Option<Vec<String>>,
}

fn parse_over(t: &toml::Table) -> SideOver {
    let mut out = SideOver::default();
    for (k, v) in t {
        if k == "label" {
            if let Some(s) = v.as_str() {
                let c: String = s.chars().filter(|c| !c.is_control()).collect();
                let tr = crate::util::chars(c.trim(), 40);
                if !tr.is_empty() {
                    out.label = Some(tr);
                }
            }
        } else if k == "tints" {
            if let Some(arr) = v.as_array() {
                let parsed: Vec<String> = arr.iter().filter_map(|x| x.as_str().and_then(normalize_hex)).collect();
                if !parsed.is_empty() {
                    out.tints = Some(parsed);
                }
            }
        } else if let Some(tok) = canonical_token(k)
            && let Some(hex) = v.as_str().and_then(normalize_hex)
        {
            out.tokens.insert(tok, hex);
        }
    }
    out
}

fn resolve_side(base: &str, dark: bool, acc: Option<&str>, top_primary: Option<&str>, over: &SideOver) -> Side {
    let mut side = load_builtin_side(base, dark, acc);
    side.label = over.label.clone().unwrap_or_else(|| if dark { "Dark" } else { "Light" }.into());
    let mut exp: HashSet<&'static str> = HashSet::new();
    if let Some(p) = top_primary {
        side.tokens.insert("primary".into(), p.into());
        exp.insert("primary");
    }
    for (&k, v) in &over.tokens {
        side.tokens.insert(k.into(), v.clone());
        exp.insert(k);
    }
    if let Some(tints) = &over.tints {
        side.tints = tints.clone();
    }
    let (surf, low, pri, ok, warn, err) = (
        side.tokens["surface"].clone(),
        side.tokens["surface-lowest"].clone(),
        side.tokens["primary"].clone(),
        side.tokens["ok"].clone(),
        side.tokens["warn"].clone(),
        side.tokens["error"].clone(),
    );
    let mut set = |k: &'static str, v: String| {
        if !exp.contains(k) {
            side.tokens.insert(k.into(), v);
        }
    };
    if exp.contains("primary") || exp.contains("surface") || exp.contains("surface-lowest") {
        set("on-primary", if dark { mix(&pri, &low, 0.18) } else { "#ffffff".into() });
        set("primary-container", mix(&pri, &surf, 0.16));
        set("on-primary-container", if dark { mix(&pri, "#ffffff", 0.38) } else { mix(&pri, "#000000", 0.55) });
        set("inverse-primary", if dark { mix(&pri, "#000000", 0.55) } else { mix(&pri, "#ffffff", 0.45) });
        set("tint", mix(&pri, &surf, if dark { 0.07 } else { 0.06 }));
    }
    let on_st = |c: &str| if dark { mix(c, "#ffffff", 0.46) } else { mix(c, "#000000", 0.5) };
    let box_st = |c: &str| mix(c, &surf, if dark { 0.18 } else { 0.14 });
    if exp.contains("ok") || exp.contains("surface") {
        set("ok-container", box_st(&ok));
        set("on-ok-container", on_st(&ok));
    }
    if exp.contains("warn") || exp.contains("surface") {
        set("warn-container", box_st(&warn));
        set("on-warn-container", on_st(&warn));
        set("on-warn", if dark { mix(&warn, "#000000", 0.22) } else { "#ffffff".into() });
    }
    if exp.contains("error") || exp.contains("surface") {
        set("error-container", box_st(&err));
        set("on-error-container", on_st(&err));
    }
    for (fg, bg) in [
        ("on-primary", "primary"),
        ("on-primary-container", "primary-container"),
        ("on-warn", "warn"),
        ("on-warn-container", "warn-container"),
        ("on-ok-container", "ok-container"),
        ("on-error-container", "error-container"),
    ] {
        if !exp.contains(fg) {
            let adj = ensure_contrast(&side.tokens[fg], &side.tokens[bg], 4.5);
            side.tokens.insert(fg.into(), adj);
        }
    }
    side
}

impl Config {
    pub fn from_toml(table: Option<&toml::Table>) -> Self {
        let Some(t) = table else { return Self::default() };
        let preset = t.get("preset").and_then(|v| v.as_str()).filter(|p| PRESETS.contains(p)).map(String::from);
        let mode = t.get("mode").and_then(|v| v.as_str()).filter(|m| MODES.contains(m)).map(String::from);
        let (mut accent, mut hex_pri) = (None, None);
        if let Some(a) = t.get("accent").and_then(|v| v.as_str()) {
            if a.trim().starts_with('#') {
                hex_pri = normalize_hex(a);
            } else if CATPPUCCIN_ACCENTS.contains(&a) {
                accent = Some(a.into());
            }
        }
        if let Some(h) = t.get("primary").and_then(|v| v.as_str()).and_then(normalize_hex) {
            hex_pri = Some(h);
        }
        let seed = t.get("seed").and_then(|v| v.as_str()).and_then(normalize_hex);
        let name = {
            let c: String =
                t.get("name").and_then(|v| v.as_str()).unwrap_or("").chars().filter(|c| !c.is_control()).collect();
            let tr = crate::util::chars(c.trim(), 40);
            if tr.is_empty() { "Custom".into() } else { tr }
        };
        let dark = t.get("dark").and_then(|v| v.as_table()).map(parse_over).unwrap_or_default();
        let light = t.get("light").and_then(|v| v.as_table()).map(parse_over).unwrap_or_default();
        let has_custom = hex_pri.is_some()
            || dark.label.is_some()
            || !dark.tokens.is_empty()
            || dark.tints.is_some()
            || light.label.is_some()
            || !light.tokens.is_empty()
            || light.tints.is_some();
        if has_custom {
            let base = preset.as_deref().filter(|p| *p != "material-you").unwrap_or("catppuccin");
            let custom = CustomTheme {
                name,
                dark: resolve_side(base, true, accent.as_deref(), hex_pri.as_deref(), &dark),
                light: resolve_side(base, false, accent.as_deref(), hex_pri.as_deref(), &light),
            };
            Self { preset: Some("custom".into()), mode, accent: None, seed, custom: Some(custom) }
        } else {
            Self { preset, mode, accent, seed, custom: None }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.preset.is_none()
            && self.mode.is_none()
            && self.accent.is_none()
            && self.seed.is_none()
            && self.custom.is_none()
    }

    fn base_json(&self) -> Option<Map<String, Value>> {
        if self.is_empty() {
            return None;
        }
        let mut o = Map::new();
        for (k, v) in [("preset", &self.preset), ("mode", &self.mode), ("accent", &self.accent), ("seed", &self.seed)] {
            if let Some(v) = v {
                o.insert(k.into(), json!(v));
            }
        }
        Some(o)
    }

    pub fn api_json(&self) -> Option<Value> {
        let mut o = self.base_json()?;
        if let Some(c) = &self.custom {
            o.insert("custom".into(), c.to_json());
        }
        Some(Value::Object(o))
    }

    pub fn web_meta_json(&self) -> Option<String> {
        let mut o = self.base_json()?;
        if self.custom.is_some() {
            o.insert("custom".into(), json!(true));
        }
        serde_json::to_string(&Value::Object(o)).ok()
    }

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
        (preset != "material-you").then(|| {
            (
                load_builtin_side(preset, true, self.accent.as_deref()),
                load_builtin_side(preset, false, self.accent.as_deref()),
            )
        })
    }

    pub fn default_surface(&self) -> Option<String> {
        let (dark, light) = self.effective_sides()?;
        (if self.mode.as_deref() == Some("light") { &light } else { &dark }).tokens.get("surface").cloned()
    }

    pub fn default_css(&self) -> Option<String> {
        let (dark, light) = self.effective_sides()?;
        Some(match self.mode.as_deref() {
            Some("light") => format!("\n:root{{color-scheme:light;{}}}\n", light.css_vars()),
            Some("dark") => format!("\n:root{{color-scheme:dark;{}}}\n", dark.css_vars()),
            _ => format!(
                "\n:root{{color-scheme:dark;{}}}\n@media (prefers-color-scheme:light){{:root{{color-scheme:light;{}}}}}\n",
                dark.css_vars(),
                light.css_vars(),
            ),
        })
    }
}

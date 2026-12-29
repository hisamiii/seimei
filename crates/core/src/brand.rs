//! User-facing brand name from `[server] name`, defaulting to "seimei".

pub const DEFAULT: &str = "seimei";

pub fn normalize(raw: Option<&str>) -> String {
    let clean: String = raw.unwrap_or("").chars().filter(|c| !c.is_control()).collect();
    let trimmed = crate::util::chars(clean.trim(), 60);
    if trimmed.is_empty() { DEFAULT.into() } else { trimmed }
}

pub fn who<'a>(raw: Option<&'a str>, brand: &'a str) -> &'a str {
    match raw {
        None | Some("" | "seimei") => brand,
        Some(w) => w,
    }
}

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn slug(brand: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in brand.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !out.is_empty() && !dash {
            out.push('-');
            dash = true;
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() { DEFAULT.into() } else { out.into() }
}

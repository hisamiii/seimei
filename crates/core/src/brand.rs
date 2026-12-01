//! User-facing brand name from config `[server] name`, defaulting to "seimei".

pub const DEFAULT: &str = "seimei";

/// Normalizes a configured brand name: strips control characters, trims, caps to 60 chars, and falls back to DEFAULT.
pub fn normalize(raw: Option<&str>) -> String {
    let clean: String = raw.unwrap_or("").chars().filter(|c| !c.is_control()).collect();
    let trimmed = crate::util::chars(clean.trim(), 60);
    if trimmed.is_empty() { DEFAULT.into() } else { trimmed }
}

/// Maps the internal "seimei" (or empty) speaker id to the configured brand name.
pub fn who<'a>(raw: Option<&'a str>, brand: &'a str) -> &'a str {
    match raw {
        None | Some("" | "seimei") => brand,
        Some(w) => w,
    }
}

/// Escapes text for safe insertion into HTML text nodes and double-quoted attributes.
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

/// Safe ASCII filename prefix derived from the brand name, for downloads and exports.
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
    if out.is_empty() { DEFAULT.into() } else { out.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_handles_defaults_whitespace_control_chars_and_length() {
        assert_eq!(normalize(None), "seimei");
        assert_eq!(normalize(Some("")), "seimei");
        assert_eq!(normalize(Some("   \t\n  ")), "seimei");
        assert_eq!(normalize(Some("  kuro \n\r ")), "kuro");
        assert_eq!(normalize(Some("A\x00B\x1fC")), "ABC");
        assert_eq!(normalize(Some(&"a".repeat(80))).chars().count(), 60);
    }

    #[test]
    fn who_maps_internal_seimei_to_brand() {
        assert_eq!(who(None, "kuro"), "kuro");
        assert_eq!(who(Some(""), "kuro"), "kuro");
        assert_eq!(who(Some("seimei"), "kuro"), "kuro");
        assert_eq!(who(Some("worker-1"), "kuro"), "worker-1");
    }

    #[test]
    fn html_escape_escapes_special_characters() {
        assert_eq!(html_escape("seimei"), "seimei");
        assert_eq!(html_escape("a & <b \"c\" 'd'>"), "a &amp; &lt;b &quot;c&quot; &#39;d&#39;&gt;");
    }

    #[test]
    fn slug_produces_safe_ascii_prefix() {
        assert_eq!(slug("seimei"), "seimei");
        assert_eq!(slug("My Agent 2!"), "my-agent-2");
        assert_eq!(slug("!!!"), "seimei");
    }
}

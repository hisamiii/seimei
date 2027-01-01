pub mod charts;
pub mod input;
pub mod markdown;
pub mod widgets;

use std::ops::Range;

use seimei_client::markdown::Inline;
use seimei_client::tex::format_latex;

/// Flattens structured Markdown inline spans to plain text (rendering LaTeX inline math).
pub(crate) fn plain_inlines(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for item in inlines {
        match item {
            Inline::Text(s) | Inline::Code(s) => out.push_str(s),
            Inline::Strong(v) | Inline::Em(v) | Inline::Strike(v) => out.push_str(&plain_inlines(v)),
            Inline::Link { label, .. } => out.push_str(&plain_inlines(label)),
            Inline::FileLink { label, .. } => out.push_str(label),
            Inline::LocalImage { alt, .. } => out.push_str(alt),
            Inline::Math(tex) => out.push_str(&format_latex(tex)),
        }
    }
    out
}

pub(crate) fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

pub(crate) fn word_range_at(text: &str, byte_idx: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let idx = floor_char_boundary(text, byte_idx);
    let (anchor, ch) = if idx < text.len() {
        (idx, text[idx..].chars().next().unwrap())
    } else {
        text.char_indices().next_back().unwrap()
    };
    let cls = |c: char| -> u8 {
        if c.is_alphanumeric() || c == '_' {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        }
    };
    let target = cls(ch);
    let mut start = anchor;
    for (i, c) in text[..anchor].char_indices().rev() {
        if cls(c) == target {
            start = i;
        } else {
            break;
        }
    }
    let mut end = anchor + ch.len_utf8();
    for (off, c) in text[end..].char_indices() {
        if cls(c) == target {
            end = anchor + ch.len_utf8() + off + c.len_utf8();
        } else {
            break;
        }
    }
    start..end
}

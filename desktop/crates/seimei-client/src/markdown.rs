//! Markdown, inline Pandoc-rule LaTeX math, file:// links, and math fence parser matching web/md.js.

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Inline {
    Text(String),
    Strong(Vec<Inline>),
    Em(Vec<Inline>),
    Strike(Vec<Inline>),
    Code(String),
    Link { label: Vec<Inline>, url: String },
    FileLink { label: String, path: String, start: usize, end: usize },
    LocalImage { alt: String, path: String },
    Math(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading { level: u8, content: Vec<Inline> },
    Paragraph(Vec<Inline>),
    CodeBlock { lang: String, code: String },
    DisplayMath(String),
    Blockquote(Vec<Block>),
    List { ordered: bool, start: usize, items: Vec<Vec<Block>> },
    Table { headers: Vec<Vec<Inline>>, rows: Vec<Vec<Vec<Inline>>> },
    Rule,
}

/// Extracts all inline math expressions from a line using the exact Pandoc rules of web/md.js.
/// Tested against the shared maths vectors.
pub fn extract_inline_maths(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    collect_maths(&parse_inlines(line), &mut out);
    out
}

fn collect_maths(inlines: &[Inline], out: &mut Vec<String>) {
    for item in inlines {
        match item {
            Inline::Math(tex) => out.push(tex.clone()),
            Inline::Strong(v) | Inline::Em(v) | Inline::Strike(v) => collect_maths(v, out),
            _ => {}
        }
    }
}

/// Parses a Markdown document into structured blocks. When `live` is true, unclosed math fences stay open.
pub fn parse_markdown(src: &str, live: bool) -> Vec<Block> {
    if src.contains('\r') {
        let normalized = src.replace("\r\n", "\n").replace('\r', "\n");
        let lines: Vec<&str> = normalized.split('\n').collect();
        parse_lines(&lines, live)
    } else {
        let lines: Vec<&str> = src.split('\n').collect();
        parse_lines(&lines, live)
    }
}

fn parse_lines(lines: &[&str], live: bool) -> Vec<Block> {
    let last_non_empty = lines.iter().rposition(|l| !l.trim().is_empty());
    let at_end = |from: usize| last_non_empty.is_none_or(|last| from > last);
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        // Fenced code or math block.
        if let Some((fence_ch, fence_len, lang)) = parse_fence_open(line) {
            i += 1;
            let mut body = Vec::new();
            while i < lines.len() {
                if is_fence_close(lines[i], fence_ch, fence_len) {
                    i += 1;
                    break;
                }
                body.push(lines[i]);
                i += 1;
            }
            let text = body.join("\n");
            let lang_low = lang.to_ascii_lowercase();
            if lang_low == "math" {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    out.push(Block::DisplayMath(trimmed.to_string()));
                }
            } else {
                out.push(Block::CodeBlock { lang: lang.to_string(), code: text });
            }
            continue;
        }

        // Display math block ($$ or \[ starting the line).
        if let Some((tex, end_idx)) = parse_display_math(lines, i, live) {
            out.push(Block::DisplayMath(tex));
            i = end_idx + 1;
            continue;
        }

        // Heading (# .. ######).
        if let Some((level, rest)) = parse_heading(line) {
            out.push(Block::Heading { level, content: parse_inlines(rest) });
            i += 1;
            continue;
        }

        // Horizontal rule.
        if is_rule(line) {
            out.push(Block::Rule);
            i += 1;
            continue;
        }

        // Blockquote.
        if line.trim_start().starts_with('>') {
            let mut q = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let t = lines[i].trim_start();
                let stripped = t.strip_prefix("> ").or_else(|| t.strip_prefix('>')).unwrap_or(t);
                q.push(stripped);
                i += 1;
            }
            let inner = parse_lines(&q, live && at_end(i));
            out.push(Block::Blockquote(inner));
            continue;
        }

        // GFM Table.
        if is_table(lines, i) {
            let headers = split_table_cells(lines[i]).into_iter().map(|c| parse_inlines(&c)).collect();
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() && lines[i].contains('|') {
                rows.push(split_table_cells(lines[i]).into_iter().map(|c| parse_inlines(&c)).collect());
                i += 1;
            }
            out.push(Block::Table { headers, rows });
            continue;
        }

        // List (unordered or ordered).
        if parse_list_item(line).is_some() {
            let (blk, next_i) = parse_list(lines, i, live);
            out.push(blk);
            i = next_i;
            continue;
        }

        // Paragraph: gather lines until blank or block start.
        let mut para = Vec::new();
        while i < lines.len() && !lines[i].trim().is_empty() && (para.is_empty() || !starts_block(lines, i, live)) {
            para.push(lines[i]);
            i += 1;
        }
        out.push(Block::Paragraph(parse_inlines(&para.join("\n"))));
    }
    out
}

fn at_end(lines: &[&str], from: usize) -> bool {
    lines[from..].iter().all(|l| l.trim().is_empty())
}

fn starts_block(lines: &[&str], i: usize, live: bool) -> bool {
    let l = lines[i];
    parse_fence_open(l).is_some()
        || parse_heading(l).is_some()
        || l.trim_start().starts_with('>')
        || parse_list_item(l).is_some()
        || is_rule(l)
        || is_table(lines, i)
        || parse_display_math(lines, i, live).is_some()
}

fn parse_fence_open(line: &str) -> Option<(char, usize, &str)> {
    let t = line.trim_start();
    let ch = t.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = t.chars().take_while(|&c| c == ch).count();
    if count < 3 {
        return None;
    }
    let rest = t[count..].trim();
    if ch == '`' && rest.contains('`') {
        return None;
    }
    let lang = rest.split_whitespace().next().unwrap_or("");
    Some((ch, count, lang))
}

fn is_fence_close(line: &str, ch: char, min_len: usize) -> bool {
    let t = line.trim();
    t.len() >= min_len && t.chars().all(|c| c == ch)
}

fn parse_heading(line: &str) -> Option<(u8, &str)> {
    let t = line.trim_start();
    let level = t.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = t.get(level..)?;
    let rest = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('\t'))?;
    Some((level as u8, rest.trim()))
}

fn is_rule(line: &str) -> bool {
    let mut ch = None;
    let mut count = 0;
    for c in line.chars() {
        if c.is_whitespace() {
            continue;
        }
        if !matches!(c, '-' | '*' | '_') {
            return false;
        }
        if let Some(prev) = ch
            && prev != c
        {
            return false;
        }
        ch = Some(c);
        count += 1;
    }
    count >= 3
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim().trim_matches('|');
    if t.is_empty() {
        return false;
    }
    t.split('|').all(|cell| {
        let c = cell.trim();
        let inner = c.trim_start_matches(':').trim_end_matches(':');
        !inner.is_empty() && inner.bytes().all(|b| b == b'-')
    })
}

fn is_table(lines: &[&str], i: usize) -> bool {
    i + 1 < lines.len() && lines[i].contains('|') && is_table_sep(lines[i + 1])
}

fn split_table_cells(row: &str) -> Vec<String> {
    let trimmed = row.trim();
    let s = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let s = if s.ends_with('|') && !s.ends_with(r"\|") { &s[..s.len() - 1] } else { s };
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            cur.push('|');
        } else if c == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn indent_len(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ' || b == b'\t').count()
}

fn parse_list_item(line: &str) -> Option<(usize, bool, usize, &str)> {
    let ind = indent_len(line);
    let rest = &line[ind..];
    if let Some(after) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")).or_else(|| rest.strip_prefix("+ "))
    {
        return Some((ind, false, 1, after));
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0
        && let Some(after_num) = rest.get(digits..)
        && let Some(after_sep) = after_num.strip_prefix(". ").or_else(|| after_num.strip_prefix(") "))
    {
        let start = rest[..digits].parse::<usize>().unwrap_or(1);
        return Some((ind, true, start, after_sep));
    }
    None
}

fn strip_indent(line: &str, max: usize) -> &str {
    let mut k = 0;
    for &b in line.as_bytes() {
        if k < max && (b == b' ' || b == b'\t') {
            k += 1;
        } else {
            break;
        }
    }
    &line[k..]
}

fn parse_list(lines: &[&str], mut i: usize, live: bool) -> (Block, usize) {
    let (_, ordered, start, _) = parse_list_item(lines[i]).unwrap();
    let base = indent_len(lines[i]);
    let mut raw_items: Vec<Vec<&str>> = Vec::new();
    while i < lines.len() {
        let l = lines[i];
        if let Some((ind, ord, _, first)) = parse_list_item(l)
            && ind == base
        {
            if ord != ordered {
                break;
            }
            raw_items.push(vec![first]);
        } else if l.trim().is_empty() {
            if let Some(&next) = lines.get(i + 1) {
                let same = parse_list_item(next).is_some_and(|(ind, ord, _, _)| ind == base && ord == ordered);
                if !(indent_len(next) > base || same) {
                    break;
                }
            } else {
                break;
            }
        } else if indent_len(l) > base && !raw_items.is_empty() {
            raw_items.last_mut().unwrap().push(strip_indent(l, base + 4));
        } else {
            break;
        }
        i += 1;
    }
    let open = live && at_end(lines, i);
    let last_idx = raw_items.len().saturating_sub(1);
    let items = raw_items
        .into_iter()
        .enumerate()
        .map(|(k, parts)| {
            let mut blks = vec![Block::Paragraph(parse_inlines(parts[0]))];
            if parts.len() > 1 {
                blks.extend(parse_lines(&parts[1..], open && k == last_idx));
            }
            blks
        })
        .collect();
    (Block::List { ordered, start, items }, i)
}

fn parse_display_math(lines: &[&str], i: usize, live: bool) -> Option<(String, usize)> {
    let t = lines[i].trim_start();
    let (close, first_rest) = if let Some(r) = t.strip_prefix("$$") {
        ("$$", r)
    } else {
        let r = t.strip_prefix(r"\[")?;
        (r"\]", r)
    };
    let mut body = Vec::new();
    for (offset, &raw) in lines[i..].iter().enumerate() {
        let text = (if offset == 0 { first_rest } else { raw }).trim_end();
        if offset > 0 && text.trim().is_empty() {
            return None;
        }
        if let Some(at) = text.find(close) {
            if at != text.len() - close.len() {
                return None;
            }
            let head = text[..at].trim();
            if !head.is_empty() {
                body.push(head);
            }
            return if body.is_empty() { None } else { Some((body.join("\n"), i + offset)) };
        }
        if !text.trim().is_empty() {
            body.push(text.trim());
        }
    }
    if live && !body.is_empty() { Some((body.join("\n"), lines.len() - 1)) } else { None }
}

/// Parses inline markdown elements: code, file/web links, inline math, bold, italic, strikethrough.
pub fn parse_inlines(src: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let bytes = src.as_bytes();
    let len = src.len();
    let mut i = 0;

    let flush = |buf: &mut String, out: &mut Vec<Inline>| {
        if !buf.is_empty() {
            out.push(Inline::Text(std::mem::take(buf)));
        }
    };

    while i < len {
        let rest = &src[i..];

        // Inline code: `...` (no newlines).
        if bytes[i] == b'`'
            && let Some(end) = rest[1..].find('`')
            && !rest[1..1 + end].contains('\n')
            && end > 0
        {
            flush(&mut buf, &mut out);
            out.push(Inline::Code(rest[1..1 + end].to_string()));
            i += end + 2;
            continue;
        }

        // Local image: ![alt](file:///...)
        if rest.starts_with("![")
            && let Some((alt, url, consumed)) = parse_md_link(&rest[1..])
            && url.starts_with("file:///")
        {
            flush(&mut buf, &mut out);
            let (path, start, end) = parse_file_uri(url);
            if is_local_image(&path) {
                out.push(Inline::LocalImage { alt: alt.to_string(), path });
            } else {
                let lbl = if alt.is_empty() {
                    path.rsplit('/').next().unwrap_or("file").to_string()
                } else {
                    alt.to_string()
                };
                out.push(Inline::FileLink { label: format_file_label(&lbl, start, end), path, start, end });
            }
            i += 1 + consumed;
            continue;
        }

        // Markdown link: [label](file:///... or http(s)://...)
        if bytes[i] == b'['
            && let Some((label, url, consumed)) = parse_md_link(rest)
        {
            if url.starts_with("file:///") {
                flush(&mut buf, &mut out);
                let (path, start, end) = parse_file_uri(url);
                out.push(Inline::FileLink { label: format_file_label(label, start, end), path, start, end });
                i += consumed;
                continue;
            } else if url.starts_with("http://") || url.starts_with("https://") {
                flush(&mut buf, &mut out);
                out.push(Inline::Link { label: parse_link_label_inlines(label), url: url.to_string() });
                i += consumed;
                continue;
            }
        }

        // Autolink http(s)://...
        if (rest.starts_with("https://") || rest.starts_with("http://"))
            && let Some(url_len) = scan_autolink(rest)
        {
            flush(&mut buf, &mut out);
            let u = &rest[..url_len];
            out.push(Inline::Link { label: vec![Inline::Text(u.to_string())], url: u.to_string() });
            i += url_len;
            continue;
        }

        // Escaped dollar `\$` -> literal `$`.
        if rest.starts_with(r"\$") {
            buf.push('$');
            i += 2;
            continue;
        }

        // Inline math `\(...\)` or `$$...$$`.
        if rest.starts_with(r"\(") || rest.starts_with("$$") {
            let close = if rest.starts_with(r"\(") { r"\)" } else { "$$" };
            if let Some(end) = rest[2..].find(close) {
                let tex = &rest[2..2 + end];
                if !tex.trim().is_empty() && !contains_code_or_link(tex) {
                    flush(&mut buf, &mut out);
                    out.push(Inline::Math(tex.to_string()));
                    i += end + 4;
                    continue;
                }
            }
            buf.push_str(&rest[..2]);
            i += 2;
            continue;
        }

        // Inline math `$...$` (Pandoc price-safe rule).
        if bytes[i] == b'$'
            && let Some(close) = find_closing_dollar(src, i)
        {
            let tex = &src[i + 1..close];
            if !contains_code_or_link(tex) {
                flush(&mut buf, &mut out);
                out.push(Inline::Math(tex.to_string()));
                i = close + 1;
                continue;
            }
        }

        // Bold + italic `***...***`.
        if rest.starts_with("***")
            && let Some(end) = rest[3..].find("***")
            && end > 0
            && !rest[3..3 + end].contains('\n')
        {
            flush(&mut buf, &mut out);
            out.push(Inline::Strong(vec![Inline::Em(parse_inlines(&rest[3..3 + end]))]));
            i += end + 6;
            continue;
        }

        // Bold `**...**` (allows single `*` and nested `*italic*` inside when hugging non-whitespace).
        if rest.starts_with("**")
            && let Some(mut end) = rest[2..].find("**")
            && end > 0
            && !rest[2..2 + end].contains('\n')
        {
            // When closing `**bold *italic***`, shift past the inner italic's closing `*`.
            if rest[2 + end..].starts_with("***") && rest[2..2 + end].matches('*').count() % 2 == 1 {
                end += 1;
            }
            let inner = &rest[2..2 + end];
            let has_content = !inner.trim().is_empty() && !inner.chars().all(|c| c == '*' || c.is_whitespace());
            let valid = has_content
                && (!inner.contains('*')
                    || (!inner.starts_with(char::is_whitespace) && !inner.ends_with(char::is_whitespace)));
            if valid {
                flush(&mut buf, &mut out);
                out.push(Inline::Strong(parse_inlines(inner)));
                i += end + 4;
                continue;
            }
        }

        // Strike `~~...~~`.
        if rest.starts_with("~~")
            && let Some(end) = rest[2..].find("~~")
            && end > 0
            && !rest[2..2 + end].contains('\n')
        {
            flush(&mut buf, &mut out);
            out.push(Inline::Strike(parse_inlines(&rest[2..2 + end])));
            i += end + 4;
            continue;
        }

        // Italic `*...*` (hugs text so `a * b * c` stays arithmetic).
        if bytes[i] == b'*'
            && !prev_is_word_or_star(src, i)
            && let Some(end) = find_closing_star(rest)
        {
            flush(&mut buf, &mut out);
            out.push(Inline::Em(parse_inlines(&rest[1..end])));
            i += end + 1;
            continue;
        }

        // Italic `_..._`.
        if bytes[i] == b'_'
            && !prev_is_word(src, i)
            && let Some(end) = rest[1..].find('_')
            && end > 0
            && !rest[1..1 + end].contains('\n')
            && !next_is_word(src, i + 1 + end + 1)
        {
            flush(&mut buf, &mut out);
            out.push(Inline::Em(parse_inlines(&rest[1..1 + end])));
            i += end + 2;
            continue;
        }

        let ch = rest.chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut buf, &mut out);
    out
}

/// Parses inline code and emphasis inside a Markdown link label without triggering nested links or math.
fn parse_link_label_inlines(src: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let bytes = src.as_bytes();
    let len = src.len();
    let mut i = 0;

    let flush = |buf: &mut String, out: &mut Vec<Inline>| {
        if !buf.is_empty() {
            out.push(Inline::Text(std::mem::take(buf)));
        }
    };

    while i < len {
        let rest = &src[i..];
        if bytes[i] == b'`'
            && let Some(end) = rest[1..].find('`')
            && !rest[1..1 + end].contains('\n')
            && end > 0
        {
            flush(&mut buf, &mut out);
            out.push(Inline::Code(rest[1..1 + end].to_string()));
            i += end + 2;
            continue;
        }
        if rest.starts_with("**")
            && let Some(end) = rest[2..].find("**")
            && end > 0
            && !rest[2..2 + end].contains('\n')
        {
            let inner = &rest[2..2 + end];
            if !inner.trim().is_empty() {
                flush(&mut buf, &mut out);
                out.push(Inline::Strong(parse_link_label_inlines(inner)));
                i += end + 4;
                continue;
            }
        }
        if bytes[i] == b'*'
            && !prev_is_word_or_star(src, i)
            && let Some(end) = find_closing_star(rest)
        {
            flush(&mut buf, &mut out);
            out.push(Inline::Em(parse_link_label_inlines(&rest[1..end])));
            i += end + 1;
            continue;
        }
        if rest.starts_with("~~")
            && let Some(end) = rest[2..].find("~~")
            && end > 0
            && !rest[2..2 + end].contains('\n')
        {
            flush(&mut buf, &mut out);
            out.push(Inline::Strike(parse_link_label_inlines(&rest[2..2 + end])));
            i += end + 4;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut buf, &mut out);
    out
}

fn contains_code_or_link(s: &str) -> bool {
    if let Some(a) = s.find('`')
        && s[a + 1..].contains('`')
    {
        return true;
    }
    s.contains("http://") || s.contains("https://") || s.contains("file:///")
}

fn find_closing_dollar(src: &str, open: usize) -> Option<usize> {
    let next = src[open + 1..].chars().next()?;
    if next.is_whitespace() {
        return None;
    }
    let mut iter = src[open + 1..].char_indices();
    while let Some((off, ch)) = iter.next() {
        if ch == '\\' {
            iter.next();
        } else if ch == '$' {
            let abs = open + 1 + off;
            let prev = src[..abs].chars().next_back().unwrap_or(' ');
            let after = src[abs + 1..].chars().next();
            if prev.is_whitespace() {
                return None;
            }
            if after.is_some_and(|c| c.is_alphanumeric() || c == '$') {
                return None;
            }
            return Some(abs);
        }
    }
    None
}

fn prev_is_word(s: &str, i: usize) -> bool {
    s[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_')
}

fn next_is_word(s: &str, i: usize) -> bool {
    s.get(i..).and_then(|r| r.chars().next()).is_some_and(|c| c.is_alphanumeric() || c == '_')
}

fn prev_is_word_or_star(s: &str, i: usize) -> bool {
    s[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '*')
}

fn find_closing_star(rest: &str) -> Option<usize> {
    let first = rest[1..].chars().next()?;
    if first.is_whitespace() || first == '*' || first == '\n' {
        return None;
    }
    for (off, ch) in rest[1..].char_indices() {
        if ch == '\n' {
            return None;
        }
        if ch == '*' {
            let abs = 1 + off;
            let prev = rest[..abs].chars().next_back().unwrap_or(' ');
            let next = rest[abs + 1..].chars().next();
            if !prev.is_whitespace() && !next.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '*') {
                return Some(abs);
            }
        }
    }
    None
}

fn parse_md_link(rest: &str) -> Option<(&str, &str, usize)> {
    let close_b = rest[1..].find(']')?;
    let label = &rest[1..1 + close_b];
    if label.contains('\n') {
        return None;
    }
    let after = &rest[1 + close_b + 1..];
    if !after.starts_with('(') {
        return None;
    }
    let close_p = after[1..].find(')')?;
    let url = &after[1..1 + close_p];
    if url.is_empty() || url.chars().any(char::is_whitespace) {
        return None;
    }
    Some((label, url, 1 + close_b + 1 + 1 + close_p + 1))
}

fn scan_autolink(rest: &str) -> Option<usize> {
    let mut end = 0;
    for (idx, c) in rest.char_indices() {
        if c.is_whitespace() || matches!(c, '<' | '>' | '(' | ')') {
            break;
        }
        end = idx + c.len_utf8();
    }
    while end > 0 && matches!(rest[..end].chars().next_back(), Some('.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"')) {
        end -= 1;
    }
    if end > "http://".len() { Some(end) } else { None }
}

fn parse_file_uri(raw: &str) -> (String, usize, usize) {
    let (body, frag) = raw.split_once('#').unwrap_or((raw, ""));
    let raw_path = body.strip_prefix("file://").unwrap_or(body);
    let path = percent_decode(raw_path);
    let (start, end) = parse_line_fragment(frag);
    (path, start, end)
}

fn parse_line_fragment(frag: &str) -> (usize, usize) {
    let f = frag.strip_prefix('L').or_else(|| frag.strip_prefix('l')).unwrap_or("");
    if f.is_empty() {
        return (0, 0);
    }
    if let Some((a, b)) = f.split_once('-') {
        let s = a.parse::<usize>().unwrap_or(0);
        let b = b.strip_prefix('L').or_else(|| b.strip_prefix('l')).unwrap_or(b);
        let e = b.parse::<usize>().unwrap_or(s);
        (s, e)
    } else {
        let s = f.parse::<usize>().unwrap_or(0);
        (s, s)
    }
}

fn format_file_label(label: &str, start: usize, end: usize) -> String {
    if start == 0 {
        return label.to_string();
    }
    if label.contains(":L")
        || label.contains("#L")
        || label.rsplit_once(':').is_some_and(|(_, r)| r.starts_with(|c: char| c.is_ascii_digit()))
    {
        return label.to_string();
    }
    if end > start { format!("{label}:{start}-{end}") } else { format!("{label}:{start}") }
}

fn is_local_image(path: &str) -> bool {
    const EXTS: [&str; 5] = [".png", ".jpg", ".jpeg", ".webp", ".gif"];
    EXTS.iter().any(|ext| path.get(path.len().saturating_sub(ext.len())..).is_some_and(|s| s.eq_ignore_ascii_case(ext)))
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    if !bytes.contains(&b'%') {
        return s.to_string();
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = bytes[i + 1];
            let lo = bytes[i + 2];
            if hi.is_ascii_hexdigit() && lo.is_ascii_hexdigit() {
                let val = (hi as char).to_digit(16).unwrap() * 16 + (lo as char).to_digit(16).unwrap();
                out.push(val as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_blocks() {
        let md =
            "### Title\n\nHello **world** and `code`.\n\n| A | B |\n| - | - |\n| 1 | 2 |\n\n```rust\nfn x() {}\n```";
        let blocks = parse_markdown(md, false);
        assert_eq!(blocks.len(), 4);
        assert!(matches!(blocks[0], Block::Heading { level: 3, .. }));
        assert!(matches!(blocks[2], Block::Table { .. }));
        assert!(matches!(blocks[3], Block::CodeBlock { ref lang, .. } if lang == "rust"));
    }

    #[test]
    fn split_table_cells_preserves_backslashes() {
        assert_eq!(
            split_table_cells(r"| $\frac{1}{2}$ | $\alpha + \beta$ | C:\Users\name\file.rs | a \| b |"),
            vec![r"$\frac{1}{2}$", r"$\alpha + \beta$", r"C:\Users\name\file.rs", "a | b"]
        );
        assert_eq!(split_table_cells(r"| left | end\|"), vec!["left", "end|"]);
        assert_eq!(split_table_cells(r"| trail \ | x |"), vec![r"trail \", "x"]);

        // Ensure LaTeX inside a full Markdown table keeps its backslashes intact.
        let md = "| Expr | Path |\n| --- | --- |\n| $\\frac{a}{b}$ | C:\\dir\\a\\|b |";
        let blocks = parse_markdown(md, false);
        let Block::Table { rows, .. } = &blocks[0] else {
            panic!("expected table");
        };
        assert_eq!(rows[0][0], vec![Inline::Math(r"\frac{a}{b}".to_string())]);
        assert_eq!(rows[0][1], vec![Inline::Text(r"C:\dir\a|b".to_string())]);
    }

    #[test]
    fn parses_nested_bold_italic_and_links() {
        assert_eq!(
            parse_inlines("***bold italic***"),
            vec![Inline::Strong(vec![Inline::Em(vec![Inline::Text("bold italic".into())])])]
        );
        assert_eq!(
            parse_inlines("**bold *and italic***"),
            vec![Inline::Strong(vec![
                Inline::Text("bold ".into()),
                Inline::Em(vec![Inline::Text("and italic".into())]),
            ])]
        );
        assert_eq!(
            parse_inlines("~~**struck bold**~~"),
            vec![Inline::Strike(vec![Inline::Strong(vec![Inline::Text("struck bold".into())])])]
        );
        assert_eq!(
            parse_inlines("**see [docs](https://example.com) and `cmd`**"),
            vec![Inline::Strong(vec![
                Inline::Text("see ".into()),
                Inline::Link { label: vec![Inline::Text("docs".into())], url: "https://example.com".into() },
                Inline::Text(" and ".into()),
                Inline::Code("cmd".into()),
            ])]
        );
    }

    #[test]
    fn parses_inline_code_in_link_labels_and_single_star_in_bold() {
        assert_eq!(
            parse_inlines("[see `foo` and `bar`](https://example.com)"),
            vec![Inline::Link {
                label: vec![
                    Inline::Text("see ".into()),
                    Inline::Code("foo".into()),
                    Inline::Text(" and ".into()),
                    Inline::Code("bar".into()),
                ],
                url: "https://example.com".into(),
            }]
        );
        assert_eq!(parse_inlines("**2 * 3 = 6**"), vec![Inline::Strong(vec![Inline::Text("2 * 3 = 6".into())])]);
        assert_eq!(
            parse_inlines("**bold *italic* end**"),
            vec![Inline::Strong(vec![
                Inline::Text("bold ".into()),
                Inline::Em(vec![Inline::Text("italic".into())]),
                Inline::Text(" end".into()),
            ])]
        );
    }

    #[test]
    fn normalizes_standalone_cr_line_endings() {
        let blocks = parse_markdown("# Title\r\rParagraph one\rLine two\r\n\r\n- item 1\r- item 2", false);
        assert_eq!(blocks.len(), 3);
        assert!(matches!(blocks[0], Block::Heading { level: 1, .. }));
        assert!(matches!(blocks[1], Block::Paragraph(_)));
        assert!(matches!(blocks[2], Block::List { ref items, .. } if items.len() == 2));
    }

    #[test]
    fn percent_decode_handles_multibyte_utf8_without_panic() {
        // '%' followed by a 3-byte UTF-8 char then ASCII must not slice on a non-char boundary.
        assert_eq!(percent_decode("%€x"), "%€x");
        // '%' followed by a 4-byte UTF-8 char.
        assert_eq!(percent_decode("%😀"), "%😀");
        // Valid percent-encoding still decodes.
        assert_eq!(percent_decode("%41%42"), "AB");
        assert_eq!(percent_decode("a%20b"), "a b");
        // '%' at end of string.
        assert_eq!(percent_decode("abc%"), "abc%");
        assert_eq!(percent_decode("abc%2"), "abc%2");
        // Invalid hex digits are left as-is.
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("%g1"), "%g1");
    }

    #[test]
    fn is_local_image_handles_multibyte_utf8_without_panic() {
        // A 3-byte UTF-8 char at the extension split must not panic on a non-char boundary.
        assert!(!is_local_image("a€bc"));
        assert!(!is_local_image("€"));
        assert!(!is_local_image("a€.pngx"));
        // Normal cases still work.
        assert!(is_local_image("foo.png"));
        assert!(is_local_image("foo.PNG"));
        assert!(is_local_image("bar.jpeg"));
        assert!(!is_local_image("foo.txt"));
        assert!(!is_local_image("png"));
    }
}

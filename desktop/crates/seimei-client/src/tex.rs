//! Structured LaTeX parser, Unicode math formatter, and 2D SVG math typesetter (depth-capped at 20).

use std::borrow::Cow;
use std::fmt::Write as _;

const MAX_DEPTH: usize = 20;

/// Rasterizable 2D SVG output for display and complex math expressions.
#[derive(Clone, Debug)]
pub struct MathSvg {
    pub svg: String,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccentKind {
    Hat,
    Overline,
    Underline,
    Vec,
    Tilde,
    Dot,
    Ddot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MathFont {
    Blackboard,
    Calligraphic,
    Bold,
    Roman,
    Italic,
    Mono,
}

#[derive(Clone, Debug)]
enum Node {
    Seq(Vec<Node>),
    Ident(String),
    Text(String),
    Op(String),
    BigOp { sym: String, limits: bool },
    Script { base: Box<Node>, sub: Option<Box<Node>>, sup: Option<Box<Node>> },
    Frac { num: Box<Node>, den: Box<Node>, bar: bool },
    Sqrt { index: Option<Box<Node>>, body: Box<Node> },
    Accent { kind: AccentKind, body: Box<Node> },
    Styled { style: MathFont, body: Box<Node> },
    Delim { left: String, right: String, body: Box<Node> },
    Matrix { left: String, right: String, rows: Vec<Vec<Node>>, left_align: bool },
    Space(f64),
}

/// Returns true when an inline expression benefits from 2D SVG math typesetting.
pub fn needs_2d_layout(src: &str) -> bool {
    for needle in [
        r"\frac",
        r"\dfrac",
        r"\tfrac",
        r"\binom",
        r"\dbinom",
        r"\tbinom",
        r"\sqrt",
        r"\begin{",
        r"\sum",
        r"\prod",
        r"\int",
        r"\overline",
        r"\underline",
        r"\overbrace",
        r"\underbrace",
    ] {
        if src.contains(needle) {
            return true;
        }
    }
    false
}

/// Renders common LaTeX expressions into crisp Unicode math text with proper parenthesization, scripts, and symbols.
pub fn format_latex(src: &str) -> String {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let ast = parse_seq(trimmed, 0);
    let mut out = String::new();
    format_node(&ast, &mut out);
    out.trim().to_string()
}

/// Typesets LaTeX into a self-contained 2D SVG with fractions, radicals, limits, scripts, accents, and matrices.
/// Returns `None` if the input is empty or contains an unclosed `\begin{...}` environment.
pub fn render_latex_svg(src: &str, display: bool, color_hex: &str, font_size: f64) -> Option<MathSvg> {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return None;
    }
    if has_unclosed_environment(trimmed) {
        return None;
    }
    let ast = parse_seq(trimmed, 0);
    let b = layout_node(&ast, font_size, display, color_hex, None);
    let pad_x = 4.0;
    let pad_y = 3.0;
    let width = (b.width + pad_x * 2.0).max(8.0);
    let height = (b.ascent + b.descent + pad_y * 2.0).max(font_size);
    let base_y = pad_y + b.ascent;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width:.1}" height="{height:.1}" viewBox="0 0 {width:.1} {height:.1}"><g transform="translate({pad_x:.1},{base_y:.1})">{}</g></svg>"#,
        b.svg
    );
    Some(MathSvg { svg, width, height })
}

fn has_unclosed_environment(s: &str) -> bool {
    let count = |pat: &str| {
        let mut n = 0usize;
        let mut rest = s;
        while let Some(pos) = rest.find(pat) {
            n += 1;
            rest = &rest[pos + pat.len()..];
        }
        n
    };
    count(r"\begin{") != count(r"\end{")
}

// ---------- LaTeX AST parser ----------

fn parse_seq(s: &str, depth: usize) -> Node {
    if depth > MAX_DEPTH {
        return Node::Text(s.to_string());
    }
    let mut items = Vec::new();
    let mut i = 0;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        let rest = &s[i..];
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'^' || b == b'_' {
            let is_sup = b == b'^';
            let (arg, after) = read_arg(&s[i + 1..]);
            i = s.len() - after.len();
            let script_node = parse_seq(arg, depth + 1);
            attach_script(&mut items, is_sup, script_node);
            continue;
        }
        if b == b'{' {
            let (grp, after) = read_arg(rest);
            i = s.len() - after.len();
            items.push(parse_seq(grp, depth + 1));
            continue;
        }
        if b == b'}' {
            i += 1;
            continue;
        }
        if b == b'&' {
            items.push(Node::Space(0.35));
            i += 1;
            continue;
        }
        if b == b'\\' {
            let (cmd, after) = read_command(rest);
            let mut next_i = s.len() - after.len();
            match cmd {
                "begin" => {
                    let (env_raw, a1) = read_arg(&s[next_i..]);
                    let env = env_raw.trim();
                    let end_tag = format!(r"\end{{{env}}}");
                    if let Some(end_pos) = find_matching_env_end(a1, env) {
                        let body = &a1[..end_pos];
                        next_i = s.len() - a1[end_pos + end_tag.len()..].len();
                        items.push(parse_environment(env, body, depth + 1));
                    } else {
                        next_i = s.len() - a1.len();
                        items.push(Node::Text(format!(r"\begin{{{env}}}")));
                    }
                    i = next_i;
                    continue;
                }
                "left" => {
                    let (ldelim, a1) = read_delim(&s[next_i..]);
                    if let Some((inner, rdelim, a2)) = read_until_right(a1) {
                        next_i = s.len() - a2.len();
                        let body = parse_seq(inner, depth + 1);
                        items.push(Node::Delim { left: ldelim, right: rdelim, body: Box::new(body) });
                        i = next_i;
                        continue;
                    }
                    next_i = s.len() - a1.len();
                    if !ldelim.is_empty() {
                        items.push(Node::Text(ldelim));
                    }
                    i = next_i;
                    continue;
                }
                "right" => {
                    let (rdelim, a1) = read_delim(&s[next_i..]);
                    i = s.len() - a1.len();
                    if !rdelim.is_empty() {
                        items.push(Node::Text(rdelim));
                    }
                    continue;
                }
                "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr" | "biggl" | "biggr" | "limits"
                | "nolimits" | "displaystyle" | "textstyle" | "scriptstyle" => {
                    i = next_i;
                    continue;
                }
                "frac" | "dfrac" | "tfrac" | "binom" | "dbinom" | "tbinom" => {
                    let (num, a1) = read_arg(&s[next_i..]);
                    let (den, a2) = read_arg(a1);
                    i = s.len() - a2.len();
                    items.push(Node::Frac {
                        num: Box::new(parse_seq(num, depth + 1)),
                        den: Box::new(parse_seq(den, depth + 1)),
                        bar: !matches!(cmd, "binom" | "dbinom" | "tbinom"),
                    });
                    continue;
                }
                "sqrt" => {
                    let (opt, a0) = read_opt_bracket(&s[next_i..]);
                    let (arg, a1) = read_arg(a0);
                    i = s.len() - a1.len();
                    items.push(Node::Sqrt {
                        index: opt.map(|o| Box::new(parse_seq(o, depth + 1))),
                        body: Box::new(parse_seq(arg, depth + 1)),
                    });
                    continue;
                }
                "hat" | "widehat" | "bar" | "overline" | "underline" | "vec" | "tilde" | "widetilde" | "dot"
                | "ddot" => {
                    let (arg, a1) = read_arg(&s[next_i..]);
                    i = s.len() - a1.len();
                    let kind = match cmd {
                        "hat" | "widehat" => AccentKind::Hat,
                        "bar" | "overline" => AccentKind::Overline,
                        "underline" => AccentKind::Underline,
                        "vec" => AccentKind::Vec,
                        "tilde" | "widetilde" => AccentKind::Tilde,
                        "dot" => AccentKind::Dot,
                        _ => AccentKind::Ddot,
                    };
                    items.push(Node::Accent { kind, body: Box::new(parse_seq(arg, depth + 1)) });
                    continue;
                }
                "mathbb" => {
                    let (arg, a1) = read_arg(&s[next_i..]);
                    i = s.len() - a1.len();
                    items.push(Node::Styled { style: MathFont::Blackboard, body: Box::new(parse_seq(arg, depth + 1)) });
                    continue;
                }
                "mathcal" | "mathscr" => {
                    let (arg, a1) = read_arg(&s[next_i..]);
                    i = s.len() - a1.len();
                    items.push(Node::Styled {
                        style: MathFont::Calligraphic,
                        body: Box::new(parse_seq(arg, depth + 1)),
                    });
                    continue;
                }
                "mathbf" | "boldsymbol" | "bm" => {
                    let (arg, a1) = read_arg(&s[next_i..]);
                    i = s.len() - a1.len();
                    items.push(Node::Styled { style: MathFont::Bold, body: Box::new(parse_seq(arg, depth + 1)) });
                    continue;
                }
                "text" | "textrm" | "mathrm" | "operatorname" | "mathsf" => {
                    let (arg, a1) = read_arg(&s[next_i..]);
                    i = s.len() - a1.len();
                    let body = if matches!(cmd, "text" | "textrm") {
                        Node::Text(arg.to_string())
                    } else {
                        parse_seq(arg, depth + 1)
                    };
                    items.push(Node::Styled { style: MathFont::Roman, body: Box::new(body) });
                    continue;
                }
                "mathit" => {
                    let (arg, a1) = read_arg(&s[next_i..]);
                    i = s.len() - a1.len();
                    items.push(Node::Styled { style: MathFont::Italic, body: Box::new(parse_seq(arg, depth + 1)) });
                    continue;
                }
                "mathtt" | "texttt" => {
                    let (arg, a1) = read_arg(&s[next_i..]);
                    i = s.len() - a1.len();
                    items.push(Node::Styled { style: MathFont::Mono, body: Box::new(Node::Text(arg.to_string())) });
                    continue;
                }
                "overbrace" | "underbrace" => {
                    let (arg, a1) = read_arg(&s[next_i..]);
                    i = s.len() - a1.len();
                    let kind = if cmd == "overbrace" { AccentKind::Overline } else { AccentKind::Underline };
                    items.push(Node::Accent { kind, body: Box::new(parse_seq(arg, depth + 1)) });
                    continue;
                }
                "pmod" => {
                    let (arg, a1) = read_arg(&s[next_i..]);
                    i = s.len() - a1.len();
                    let mut inner = vec![Node::Text("mod ".into())];
                    inner.push(parse_seq(arg, depth + 1));
                    items.push(Node::Space(0.35));
                    items.push(Node::Delim { left: "(".into(), right: ")".into(), body: Box::new(Node::Seq(inner)) });
                    continue;
                }
                "\\" => {
                    items.push(Node::Text("; ".into()));
                    i = next_i;
                    continue;
                }
                "!" | "," | ":" | ";" | " " | "quad" | "qquad" => {
                    let em = match cmd {
                        "!" => -0.12,
                        "," => 0.17,
                        ":" => 0.22,
                        ";" => 0.28,
                        " " => 0.30,
                        "quad" => 1.0,
                        _ => 2.0,
                    };
                    items.push(Node::Space(em));
                    i = next_i;
                    continue;
                }
                "{" | "}" | "%" | "_" | "&" | "#" | "$" => {
                    items.push(Node::Text(cmd.to_string()));
                    i = next_i;
                    continue;
                }
                "|" => {
                    items.push(Node::Text("\u{2016}".into()));
                    i = next_i;
                    continue;
                }
                other => {
                    i = next_i;
                    if let Some((sym, limits)) = big_operator(other) {
                        items.push(Node::BigOp { sym: sym.to_string(), limits });
                    } else if let Some(op_name) = named_operator(other) {
                        if matches!(other, "lim" | "limsup" | "liminf" | "max" | "min" | "sup" | "inf") {
                            items.push(Node::BigOp { sym: op_name.to_string(), limits: true });
                        } else {
                            if !items.is_empty() {
                                items.push(Node::Space(0.17));
                            }
                            items.push(Node::Text(op_name.to_string()));
                            items.push(Node::Space(0.17));
                        }
                    } else if let Some(sym) = spaced_operator(other) {
                        items.push(Node::Op(sym.to_string()));
                    } else if let Some(sym) = latex_symbol(other) {
                        items.push(Node::Text(sym.to_string()));
                    } else {
                        items.push(Node::Text(format!("\\{other}")));
                    }
                    continue;
                }
            }
        }

        // Plain characters: digits, ASCII identifiers, operators, punctuation.
        let ch = rest.chars().next().unwrap();
        i += ch.len_utf8();
        match ch {
            '+' | '=' | '<' | '>' => items.push(Node::Op(ch.to_string())),
            '-' => items.push(Node::Op("\u{2212}".into())),
            '0'..='9' => {
                let mut num = String::new();
                num.push(ch);
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    num.push(bytes[i] as char);
                    i += 1;
                }
                items.push(Node::Text(num));
            }
            c if c.is_ascii_alphabetic() => items.push(Node::Ident(c.to_string())),
            ',' | ';' | ':' => {
                items.push(Node::Text(ch.to_string()));
                items.push(Node::Space(0.16));
            }
            '\'' => items.push(Node::Text("\u{2032}".into())),
            _ => items.push(Node::Text(ch.to_string())),
        }
    }
    if items.len() == 1 { items.pop().unwrap() } else { Node::Seq(items) }
}

fn attach_script(items: &mut Vec<Node>, is_sup: bool, script: Node) {
    match items.pop() {
        Some(Node::Script { base, mut sub, mut sup }) => {
            if is_sup {
                sup = Some(Box::new(script));
            } else {
                sub = Some(Box::new(script));
            }
            items.push(Node::Script { base, sub, sup });
        }
        other => {
            let base = Box::new(other.unwrap_or_else(|| Node::Text(String::new())));
            let (sub, sup) = if is_sup { (None, Some(Box::new(script))) } else { (Some(Box::new(script)), None) };
            items.push(Node::Script { base, sub, sup });
        }
    }
}

fn find_matching_env_end(s: &str, env: &str) -> Option<usize> {
    let open_pat = format!(r"\begin{{{env}}}");
    let close_pat = format!(r"\end{{{env}}}");
    let mut depth = 1usize;
    let mut pos = 0usize;
    while pos < s.len() {
        let next_open = s[pos..].find(&open_pat).map(|p| pos + p);
        let next_close = s[pos..].find(&close_pat).map(|p| pos + p)?;
        if let Some(op) = next_open
            && op < next_close
        {
            depth += 1;
            pos = op + open_pat.len();
        } else {
            depth -= 1;
            if depth == 0 {
                return Some(next_close);
            }
            pos = next_close + close_pat.len();
        }
    }
    None
}

fn parse_environment(env: &str, body: &str, depth: usize) -> Node {
    let (left, right, left_align) = match env {
        "pmatrix" => ("(", ")", false),
        "bmatrix" => ("[", "]", false),
        "Bmatrix" => ("{", "}", false),
        "vmatrix" => ("|", "|", false),
        "Vmatrix" => ("\u{2016}", "\u{2016}", false),
        "cases" | "dcases" | "rcases" => ("{", "", true),
        "aligned" | "align" | "align*" | "eqnarray" | "eqnarray*" | "split" => ("", "", true),
        "gather" | "gather*" | "matrix" | "smallmatrix" | "array" => ("", "", false),
        _ => ("", "", false),
    };

    // Strip optional column alignment spec `{cc}` after `\begin{array}`.
    let body = if env == "array" {
        let trimmed = body.trim_start();
        if trimmed.starts_with('{') {
            let (_, after) = read_arg(trimmed);
            after
        } else {
            body
        }
    } else {
        body
    };

    let raw_rows = split_top_level(body, r"\\");
    let mut rows = Vec::new();
    for raw_row in raw_rows {
        let rt = raw_row.trim();
        if rt.is_empty() {
            continue;
        }
        let cols: Vec<Node> = split_top_level(rt, "&").into_iter().map(|c| parse_seq(c.trim(), depth + 1)).collect();
        rows.push(cols);
    }
    if rows.is_empty() {
        rows.push(vec![Node::Text(String::new())]);
    }
    Node::Matrix { left: left.into(), right: right.into(), rows, left_align }
}

fn split_top_level<'a>(s: &'a str, sep: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut depth_brace = 0usize;
    let mut depth_env = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        let rest = &s[i..];
        if rest.starts_with(r"\begin{") {
            depth_env += 1;
            i += 7;
            continue;
        }
        if rest.starts_with(r"\end{") {
            depth_env = depth_env.saturating_sub(1);
            i += 5;
            continue;
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() && matches!(bytes[i + 1], b'{' | b'}' | b'&') {
            i += 2;
            continue;
        }
        if bytes[i] == b'{' {
            depth_brace += 1;
            i += 1;
            continue;
        }
        if bytes[i] == b'}' {
            depth_brace = depth_brace.saturating_sub(1);
            i += 1;
            continue;
        }
        if depth_brace == 0 && depth_env == 0 && rest.starts_with(sep) {
            out.push(&s[start..i]);
            i += sep.len();
            start = i;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        i += ch.len_utf8();
    }
    out.push(&s[start..]);
    out
}

fn read_command(rest: &str) -> (&str, &str) {
    let body = &rest[1..];
    let mut end = 0;
    for (idx, c) in body.char_indices() {
        if idx == 0 && !c.is_ascii_alphabetic() {
            end = c.len_utf8();
            break;
        }
        if c.is_ascii_alphabetic() {
            end = idx + c.len_utf8();
        } else {
            break;
        }
    }
    (&body[..end], &body[end..])
}

fn read_opt_bracket(rest: &str) -> (Option<&str>, &str) {
    let trimmed = rest.trim_start();
    if let Some(after) = trimmed.strip_prefix('[') {
        let mut depth = 1usize;
        for (idx, c) in after.char_indices() {
            match c {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        return (Some(&after[..idx]), &after[idx + 1..]);
                    }
                }
                _ => {}
            }
        }
    }
    (None, rest)
}

fn read_arg(rest: &str) -> (&str, &str) {
    let trimmed = rest.trim_start();
    if let Some(after) = trimmed.strip_prefix('{') {
        let mut depth = 1usize;
        let mut prev_bs = false;
        for (idx, c) in after.char_indices() {
            if prev_bs {
                prev_bs = false;
                continue;
            }
            match c {
                '\\' => prev_bs = true,
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return (&after[..idx], &after[idx + 1..]);
                    }
                }
                _ => {}
            }
        }
        return (after, "");
    }
    if trimmed.starts_with('\\') {
        let (cmd, after) = read_command(trimmed);
        return (&trimmed[..1 + cmd.len()], after);
    }
    if let Some(ch) = trimmed.chars().next() {
        (&trimmed[..ch.len_utf8()], &trimmed[ch.len_utf8()..])
    } else {
        ("", trimmed)
    }
}

fn read_delim(rest: &str) -> (String, &str) {
    let trimmed = rest.trim_start();
    if let Some(after) = trimmed.strip_prefix('.') {
        return (String::new(), after);
    }
    if trimmed.starts_with('\\') {
        let (cmd, after) = read_command(trimmed);
        let sym = match cmd {
            "{" => "{",
            "}" => "}",
            "|" => "\u{2016}",
            "lfloor" => "\u{230a}",
            "rfloor" => "\u{230b}",
            "lceil" => "\u{2308}",
            "rceil" => "\u{2309}",
            "langle" => "\u{27e8}",
            "rangle" => "\u{27e9}",
            _ => "",
        };
        return (sym.to_string(), after);
    }
    if let Some(ch) = trimmed.chars().next() {
        return (ch.to_string(), &trimmed[ch.len_utf8()..]);
    }
    (String::new(), trimmed)
}

fn read_until_right(s: &str) -> Option<(&str, String, &str)> {
    let mut depth = 1usize;
    let mut i = 0usize;
    while i < s.len() {
        let rest = &s[i..];
        if rest.starts_with(r"\left") && !rest[5..].chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            depth += 1;
            i += 5;
            continue;
        }
        if rest.starts_with(r"\right") && !rest[6..].chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            depth -= 1;
            if depth == 0 {
                let (rdelim, after) = read_delim(&rest[6..]);
                return Some((&s[..i], rdelim, after));
            }
            i += 6;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        i += ch.len_utf8();
    }
    None
}

// ---------- Unicode formatter (inline text & plain fallback) ----------

fn format_node(node: &Node, out: &mut String) {
    match node {
        Node::Seq(items) => {
            for item in items {
                format_node(item, out);
            }
        }
        Node::Ident(s) | Node::Text(s) => out.push_str(s),
        Node::Op(op) => {
            let trimmed = out.trim_end();
            let unary = trimmed.is_empty()
                || matches!(
                    trimmed.chars().next_back(),
                    Some('(' | '[' | '{' | ',' | '=' | '+' | '\u{2212}' | '<' | '>')
                );
            if op == "\u{2212}" && unary {
                out.push('-');
            } else {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                if op == "\u{2212}" {
                    out.push('-');
                } else {
                    out.push_str(op);
                }
                out.push(' ');
            }
        }
        Node::BigOp { sym, .. } => out.push_str(sym),
        Node::Script { base, sub, sup } => {
            format_node(base, out);
            if let Some(sb) = sub {
                let mut rendered = String::new();
                format_node(sb, &mut rendered);
                let rendered = rendered.trim();
                push_script_unicode(out, rendered, false);
            }
            if let Some(sp) = sup {
                let mut rendered = String::new();
                format_node(sp, &mut rendered);
                let rendered = rendered.trim();
                push_script_unicode(out, rendered, true);
            }
        }
        Node::Frac { num, den, bar } => {
            let mut n = String::new();
            let mut d = String::new();
            format_node(num, &mut n);
            format_node(den, &mut d);
            let n = n.trim();
            let d = d.trim();
            if *bar {
                if needs_frac_parens(n) {
                    let _ = write!(out, "({n})");
                } else {
                    out.push_str(n);
                }
                out.push('/');
                if needs_frac_parens(d) {
                    let _ = write!(out, "({d})");
                } else {
                    out.push_str(d);
                }
            } else {
                let _ = write!(out, "C({n}, {d})");
            }
        }
        Node::Sqrt { index, body } => {
            if let Some(idx) = index {
                let mut r = String::new();
                format_node(idx, &mut r);
                let r = r.trim();
                let mapped: Option<String> = r.chars().map(to_sup).collect();
                match mapped {
                    Some(m) => out.push_str(&m),
                    None => {
                        out.push('(');
                        out.push_str(r);
                        out.push(')');
                    }
                }
            }
            let mut inner = String::new();
            format_node(body, &mut inner);
            let inner = inner.trim();
            out.push('\u{221a}');
            if inner.chars().count() > 1 {
                out.push('(');
                out.push_str(inner);
                out.push(')');
            } else {
                out.push_str(inner);
            }
        }
        Node::Accent { kind, body } => {
            let mut inner = String::new();
            format_node(body, &mut inner);
            let inner = inner.trim();
            let comb = match kind {
                AccentKind::Hat => Some('\u{0302}'),
                AccentKind::Overline => Some('\u{0304}'),
                AccentKind::Underline => Some('\u{0332}'),
                AccentKind::Vec => Some('\u{20d7}'),
                AccentKind::Tilde => Some('\u{0303}'),
                AccentKind::Dot => Some('\u{0307}'),
                AccentKind::Ddot => Some('\u{0308}'),
            };
            if inner.chars().count() == 1
                && let Some(c) = comb
            {
                out.push_str(inner);
                out.push(c);
            } else {
                out.push_str(inner);
            }
        }
        Node::Styled { style, body } => {
            let mut inner = String::new();
            format_node(body, &mut inner);
            out.push_str(&apply_font_str(&inner, Some(*style)));
        }
        Node::Delim { left, right, body } => {
            out.push_str(left);
            format_node(body, out);
            out.push_str(right);
        }
        Node::Matrix { left, right, rows, .. } => {
            out.push_str(left);
            for (ri, row) in rows.iter().enumerate() {
                if ri > 0 {
                    out.push_str("; ");
                }
                for (ci, cell) in row.iter().enumerate() {
                    if ci > 0 {
                        out.push_str(", ");
                    }
                    let mut c = String::new();
                    format_node(cell, &mut c);
                    out.push_str(c.trim());
                }
            }
            out.push_str(right);
        }
        Node::Space(em) => {
            if *em > 0.1 && !out.ends_with(' ') {
                out.push(' ');
            }
        }
    }
}

fn push_script_unicode(out: &mut String, rendered: &str, is_sup: bool) {
    let mapped: Option<String> = rendered.chars().map(|c| if is_sup { to_sup(c) } else { to_sub(c) }).collect();
    match mapped {
        Some(m) => out.push_str(&m),
        None => {
            out.push(if is_sup { '^' } else { '_' });
            if rendered.chars().count() > 1 {
                out.push('(');
                out.push_str(rendered);
                out.push(')');
            } else {
                out.push_str(rendered);
            }
        }
    }
}

fn needs_frac_parens(s: &str) -> bool {
    let mut depth = 0usize;
    for (idx, c) in s.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ' ' | '+' | '*' | '/' | '=' | '<' | '>' | '\u{00d7}' | '\u{00f7}' | '\u{2212}' if depth == 0 => {
                return true;
            }
            '-' if depth == 0 && idx > 0 => return true,
            _ => {}
        }
    }
    false
}

// ---------- 2D SVG math layout engine ----------

struct LayoutBox {
    width: f64,
    ascent: f64,
    descent: f64,
    svg: String,
}

pub fn esc_xml(s: &str) -> Cow<'_, str> {
    if !s.bytes().any(|b| matches!(b, b'&' | b'<' | b'>' | b'"')) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

fn estimate_text_width(s: &str, fs: f64, mono: bool) -> f64 {
    let mut w = 0.0;
    for c in s.chars() {
        let factor = if mono {
            0.60
        } else if c == ' ' {
            0.28
        } else if matches!(c, 'i' | 'l' | 'j' | '!' | '|' | '.' | ',' | ':' | ';' | '\u{2032}') {
            0.30
        } else if matches!(c, 'f' | 't' | 'r' | '(' | ')' | '[' | ']') {
            0.38
        } else if matches!(c, 'm' | 'w' | 'M' | 'W' | '\u{2211}' | '\u{220f}' | '\u{221e}') {
            0.84
        } else if c.is_ascii_uppercase() || c > '\u{0390}' {
            0.66
        } else {
            0.54
        };
        w += fs * factor;
    }
    w
}

fn text_box(s: &str, fs: f64, color: &str, italic: bool, bold: bool, mono: bool) -> LayoutBox {
    if s.is_empty() {
        return LayoutBox { width: 0.0, ascent: fs * 0.72, descent: fs * 0.22, svg: String::new() };
    }
    let width = estimate_text_width(s, fs, mono);
    let family = if mono { "Roboto Mono, monospace" } else { "Google Sans Flex, sans-serif" };
    let style_attr = if italic { r#" font-style="italic""# } else { "" };
    let weight_attr = if bold { r#" font-weight="600""# } else { "" };
    let svg = format!(
        r#"<text x="0" y="0" fill="{color}" font-family="{family}" font-size="{fs:.1}"{style_attr}{weight_attr}>{}</text>"#,
        esc_xml(s)
    );
    LayoutBox { width, ascent: fs * 0.78, descent: fs * 0.24, svg }
}

fn layout_node(node: &Node, fs: f64, display: bool, color: &str, font: Option<MathFont>) -> LayoutBox {
    match node {
        Node::Seq(items) => {
            let mut x = 0.0;
            let mut asc = fs * 0.72;
            let mut desc = fs * 0.22;
            let mut svg = String::new();
            for (idx, item) in items.iter().enumerate() {
                let child = layout_node(item, fs, display, color, font);
                let pad = if let Node::Op(op) = item {
                    let is_unary =
                        idx == 0 || matches!(items.get(idx.wrapping_sub(1)), Some(Node::Op(_) | Node::Space(_)));
                    if op == "\u{2212}" && is_unary { fs * 0.06 } else { fs * 0.22 }
                } else {
                    0.0
                };
                if !child.svg.is_empty() {
                    let tx = x + pad;
                    let _ = write!(svg, r#"<g transform="translate({tx:.1},0)">{}</g>"#, child.svg);
                }
                x += child.width + pad * 2.0;
                asc = asc.max(child.ascent);
                desc = desc.max(child.descent);
            }
            LayoutBox { width: x, ascent: asc, descent: desc, svg }
        }
        Node::Ident(s) => {
            let mapped = apply_font_str(s, font);
            let italic = matches!(font, None | Some(MathFont::Italic));
            let bold = matches!(font, Some(MathFont::Bold));
            let mono = matches!(font, Some(MathFont::Mono));
            text_box(&mapped, fs, color, italic, bold, mono)
        }
        Node::Text(s) => {
            let mapped = apply_font_str(s, font);
            let italic = matches!(font, Some(MathFont::Italic));
            let bold = matches!(font, Some(MathFont::Bold));
            let mono = matches!(font, Some(MathFont::Mono));
            text_box(&mapped, fs, color, italic, bold, mono)
        }
        Node::Op(op) => text_box(op, fs, color, false, false, false),
        Node::Space(em) => LayoutBox { width: (fs * em).max(0.0), ascent: 0.0, descent: 0.0, svg: String::new() },
        Node::BigOp { sym, .. } => {
            let is_word = sym.chars().all(|c| c.is_ascii_alphabetic() || c == ' ');
            let op_fs = if is_word {
                fs
            } else if display {
                fs * 1.48
            } else {
                fs * 1.15
            };
            let b = text_box(sym, op_fs, color, false, false, false);
            if is_word {
                b
            } else {
                // Vertically center tall operator glyph on the math axis.
                let dy = (op_fs - fs) * 0.24;
                LayoutBox {
                    width: b.width + fs * 0.14,
                    ascent: (b.ascent - dy).max(fs * 0.8),
                    descent: (b.descent + dy).max(fs * 0.3),
                    svg: format!(r#"<g transform="translate({:.1},{dy:.1})">{}</g>"#, fs * 0.07, b.svg),
                }
            }
        }
        Node::Script { base, sub, sup } => {
            let base_box = layout_node(base, fs, display, color, font);
            let script_fs = (fs * 0.70).max(9.0);
            let sub_box = sub.as_ref().map(|n| layout_node(n, script_fs, false, color, font));
            let sup_box = sup.as_ref().map(|n| layout_node(n, script_fs, false, color, font));

            let stacked_limits = display && matches!(base.as_ref(), Node::BigOp { limits: true, .. });
            if stacked_limits {
                let w = base_box
                    .width
                    .max(sub_box.as_ref().map_or(0.0, |b| b.width))
                    .max(sup_box.as_ref().map_or(0.0, |b| b.width));
                let mut svg = String::new();
                let bx = (w - base_box.width) / 2.0;
                let _ = write!(svg, r#"<g transform="translate({bx:.1},0)">{}</g>"#, base_box.svg);
                let mut asc = base_box.ascent;
                let mut desc = base_box.descent;
                if let Some(sp) = sup_box {
                    let sx = (w - sp.width) / 2.0;
                    let sy = -(base_box.ascent + fs * 0.10 + sp.descent);
                    let _ = write!(svg, r#"<g transform="translate({sx:.1},{sy:.1})">{}</g>"#, sp.svg);
                    asc = (-sy + sp.ascent).max(asc);
                }
                if let Some(sb) = sub_box {
                    let sx = (w - sb.width) / 2.0;
                    let sy = base_box.descent + fs * 0.10 + sb.ascent;
                    let _ = write!(svg, r#"<g transform="translate({sx:.1},{sy:.1})">{}</g>"#, sb.svg);
                    desc = (sy + sb.descent).max(desc);
                }
                LayoutBox { width: w + fs * 0.14, ascent: asc, descent: desc, svg }
            } else {
                let sx = base_box.width + fs * 0.05;
                let mut svg = base_box.svg;
                let mut script_w = 0.0_f64;
                let mut asc = base_box.ascent;
                let mut desc = base_box.descent;
                if let Some(sp) = sup_box {
                    let sy = -(base_box.ascent * 0.52).max(fs * 0.42);
                    let _ = write!(svg, r#"<g transform="translate({sx:.1},{sy:.1})">{}</g>"#, sp.svg);
                    script_w = script_w.max(sp.width);
                    asc = asc.max(-sy + sp.ascent);
                }
                if let Some(sb) = sub_box {
                    let sy = (base_box.descent * 0.55 + fs * 0.22).max(fs * 0.28);
                    let _ = write!(svg, r#"<g transform="translate({sx:.1},{sy:.1})">{}</g>"#, sb.svg);
                    script_w = script_w.max(sb.width);
                    desc = desc.max(sy + sb.descent);
                }
                LayoutBox { width: sx + script_w + fs * 0.06, ascent: asc, descent: desc, svg }
            }
        }
        Node::Frac { num, den, bar } => {
            let child_fs = (fs * if display { 0.88 } else { 0.76 }).max(10.0);
            let nb = layout_node(num, child_fs, false, color, font);
            let db = layout_node(den, child_fs, false, color, font);
            let axis = fs * 0.28;
            let gap = fs * if *bar { 0.16 } else { 0.12 };
            let pad_x = fs * 0.16;
            let w = nb.width.max(db.width) + pad_x * 2.0;
            let y_num = -axis - gap - nb.descent;
            let y_den = -axis + gap + db.ascent;
            let mut svg = String::new();
            let _ = write!(svg, r#"<g transform="translate({:.1},{y_num:.1})">{}</g>"#, (w - nb.width) / 2.0, nb.svg);
            if *bar {
                let stroke_w = (fs * 0.065).max(1.0);
                let _ = write!(
                    svg,
                    r#"<line x1="{:.1}" x2="{:.1}" y1="{:.1}" y2="{:.1}" stroke="{color}" stroke-width="{stroke_w:.2}"/>"#,
                    pad_x * 0.4,
                    w - pad_x * 0.4,
                    -axis,
                    -axis
                );
            }
            let _ = write!(svg, r#"<g transform="translate({:.1},{y_den:.1})">{}</g>"#, (w - db.width) / 2.0, db.svg);
            let inner = LayoutBox {
                width: w,
                ascent: (-y_num + nb.ascent).max(axis + fs * 0.2),
                descent: (y_den + db.descent).max(fs * 0.2),
                svg,
            };
            if *bar { inner } else { wrap_delims("(", ")", inner, fs, color) }
        }
        Node::Sqrt { index, body } => {
            let bb = layout_node(body, fs, display, color, font);
            let stroke_w = (fs * 0.065).max(1.0);
            let top_pad = fs * 0.18;
            let top_y = -(bb.ascent + top_pad);
            let bot_y = bb.descent * 0.85;
            let rad_w = fs * 0.56;
            let idx_box = index.as_ref().map(|n| layout_node(n, (fs * 0.58).max(8.5), false, color, font));
            let idx_extra = idx_box.as_ref().map_or(0.0, |ib| (ib.width - rad_w * 0.45).max(0.0));
            let x0 = idx_extra;
            let mid_y = (top_y + bot_y) * 0.52;

            let mut svg = String::new();
            if let Some(ib) = idx_box {
                let ix = (x0 + rad_w * 0.42 - ib.width).max(0.0);
                let iy = mid_y - fs * 0.16;
                let _ = write!(svg, r#"<g transform="translate({ix:.1},{iy:.1})">{}</g>"#, ib.svg);
            }
            let body_x = x0 + rad_w + fs * 0.08;
            let end_x = body_x + bb.width + fs * 0.12;
            let _ = write!(
                svg,
                r#"<path d="M{:.1},{:.1} L{:.1},{:.1} L{:.1},{:.1} L{:.1},{:.1} L{:.1},{:.1}" fill="none" stroke="{color}" stroke-width="{stroke_w:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#,
                x0 + rad_w * 0.08,
                mid_y,
                x0 + rad_w * 0.34,
                mid_y - fs * 0.06,
                x0 + rad_w * 0.56,
                bot_y,
                body_x - fs * 0.04,
                top_y,
                end_x,
                top_y
            );
            let _ = write!(svg, r#"<g transform="translate({body_x:.1},0)">{}</g>"#, bb.svg);
            LayoutBox { width: end_x + fs * 0.08, ascent: (-top_y + stroke_w).max(bb.ascent), descent: bb.descent, svg }
        }
        Node::Accent { kind, body } => {
            let bb = layout_node(body, fs, display, color, font);
            let sw = (fs * 0.06).max(1.0);
            let mut svg = bb.svg;
            let mut asc = bb.ascent;
            let mut desc = bb.descent;
            let y_top = -(bb.ascent + fs * 0.10);
            match kind {
                AccentKind::Overline => {
                    let _ = write!(
                        svg,
                        r#"<line x1="0.5" x2="{:.1}" y1="{y_top:.1}" y2="{y_top:.1}" stroke="{color}" stroke-width="{sw:.2}"/>"#,
                        (bb.width - 0.5).max(3.0)
                    );
                    asc = -y_top + sw + 1.0;
                }
                AccentKind::Underline => {
                    let y_bot = bb.descent + fs * 0.10;
                    let _ = write!(
                        svg,
                        r#"<line x1="0.5" x2="{:.1}" y1="{y_bot:.1}" y2="{y_bot:.1}" stroke="{color}" stroke-width="{sw:.2}"/>"#,
                        (bb.width - 0.5).max(3.0)
                    );
                    desc = y_bot + sw + 1.0;
                }
                AccentKind::Hat => {
                    let mid = bb.width / 2.0;
                    let hw = (bb.width * 0.38).clamp(3.0, fs * 0.5);
                    let peak = y_top - fs * 0.18;
                    let _ = write!(
                        svg,
                        r#"<path d="M{:.1},{y_top:.1} L{mid:.1},{peak:.1} L{:.1},{y_top:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#,
                        mid - hw,
                        mid + hw
                    );
                    asc = -peak + sw + 1.0;
                }
                AccentKind::Vec => {
                    let yv = y_top - fs * 0.06;
                    let x1 = (bb.width - 0.5).max(4.0);
                    let ah = fs * 0.14;
                    let _ = write!(
                        svg,
                        r#"<path d="M0.5,{yv:.1} L{x1:.1},{yv:.1} M{:.1},{:.1} L{x1:.1},{yv:.1} L{:.1},{:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#,
                        x1 - ah,
                        yv - ah * 0.7,
                        x1 - ah,
                        yv + ah * 0.7
                    );
                    asc = -(yv - ah) + sw;
                }
                AccentKind::Tilde => {
                    let mid = bb.width / 2.0;
                    let hw = (bb.width * 0.42).clamp(3.5, fs * 0.55);
                    let amp = fs * 0.12;
                    let _ = write!(
                        svg,
                        r#"<path d="M{:.1},{y_top:.1} Q{:.1},{:.1} {mid:.1},{y_top:.1} T{:.1},{y_top:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round"/>"#,
                        mid - hw,
                        mid - hw * 0.5,
                        y_top - amp * 2.0,
                        mid + hw
                    );
                    asc = -(y_top - amp * 1.4) + sw;
                }
                AccentKind::Dot | AccentKind::Ddot => {
                    let r = (fs * 0.07).max(1.1);
                    let cy = y_top - r;
                    let mid = bb.width / 2.0;
                    if matches!(kind, AccentKind::Dot) {
                        let _ = write!(svg, r#"<circle cx="{mid:.1}" cy="{cy:.1}" r="{r:.2}" fill="{color}"/>"#);
                    } else {
                        let d = r * 2.0;
                        let _ = write!(
                            svg,
                            r#"<circle cx="{:.1}" cy="{cy:.1}" r="{r:.2}" fill="{color}"/><circle cx="{:.1}" cy="{cy:.1}" r="{r:.2}" fill="{color}"/>"#,
                            mid - d,
                            mid + d
                        );
                    }
                    asc = -(cy - r) + 1.0;
                }
            }
            LayoutBox { width: bb.width, ascent: asc, descent: desc, svg }
        }
        Node::Styled { style, body } => layout_node(body, fs, display, color, Some(*style)),
        Node::Delim { left, right, body } => {
            let inner = layout_node(body, fs, display, color, font);
            wrap_delims(left, right, inner, fs, color)
        }
        Node::Matrix { left, right, rows, left_align } => {
            let cell_fs = fs * 0.94;
            let laid: Vec<Vec<LayoutBox>> =
                rows.iter().map(|r| r.iter().map(|c| layout_node(c, cell_fs, false, color, font)).collect()).collect();
            let ncols = laid.iter().map(Vec::len).max().unwrap_or(1);
            let mut col_w = vec![0.0_f64; ncols];
            let mut row_asc = vec![cell_fs * 0.72; laid.len()];
            let mut row_desc = vec![cell_fs * 0.24; laid.len()];
            for (ri, row) in laid.iter().enumerate() {
                for (ci, cell) in row.iter().enumerate() {
                    col_w[ci] = col_w[ci].max(cell.width);
                    row_asc[ri] = row_asc[ri].max(cell.ascent);
                    row_desc[ri] = row_desc[ri].max(cell.descent);
                }
            }
            let col_gap = fs * 0.85;
            let row_gap = fs * 0.38;
            let total_w = col_w.iter().sum::<f64>() + col_gap * ncols.saturating_sub(1) as f64;
            let total_h: f64 = (0..laid.len()).map(|ri| row_asc[ri] + row_desc[ri]).sum::<f64>()
                + row_gap * laid.len().saturating_sub(1) as f64;
            let axis = fs * 0.28;
            let start_y = -axis - total_h / 2.0;

            let mut svg = String::new();
            let mut y = start_y;
            for (ri, row) in laid.into_iter().enumerate() {
                let baseline_y = y + row_asc[ri];
                let mut x = 0.0;
                for (ci, cell) in row.into_iter().enumerate() {
                    let dx = if *left_align { x } else { x + (col_w[ci] - cell.width) / 2.0 };
                    if !cell.svg.is_empty() {
                        let _ = write!(svg, r#"<g transform="translate({dx:.1},{baseline_y:.1})">{}</g>"#, cell.svg);
                    }
                    x += col_w[ci] + col_gap;
                }
                y += row_asc[ri] + row_desc[ri] + row_gap;
            }

            let inner = LayoutBox {
                width: total_w,
                ascent: (axis + total_h / 2.0).max(fs * 0.8),
                descent: (total_h / 2.0 - axis).max(fs * 0.25),
                svg,
            };
            wrap_delims(left, right, inner, fs, color)
        }
    }
}

fn wrap_delims(left: &str, right: &str, inner: LayoutBox, fs: f64, color: &str) -> LayoutBox {
    let top = -(inner.ascent + fs * 0.08);
    let bot = inner.descent + fs * 0.08;
    let h = (bot - top).max(fs);
    let sw = (fs * 0.07).max(1.1);
    let pad = fs * 0.14;

    let (lw, lsvg) = draw_delim(left, top, h, fs, sw, color);
    let (rw, rsvg) = draw_delim(right, top, h, fs, sw, color);
    let ix = if lw > 0.0 { lw + pad } else { 0.0 };
    let rx = ix + inner.width + if rw > 0.0 { pad } else { 0.0 };

    let mut svg = String::new();
    if !lsvg.is_empty() {
        svg.push_str(&lsvg);
    }
    let _ = write!(svg, r#"<g transform="translate({ix:.1},0)">{}</g>"#, inner.svg);
    if !rsvg.is_empty() {
        let _ = write!(svg, r#"<g transform="translate({rx:.1},0)">{rsvg}</g>"#);
    }
    LayoutBox { width: rx + rw, ascent: -top, descent: bot, svg }
}

fn draw_delim(sym: &str, top: f64, h: f64, fs: f64, sw: f64, color: &str) -> (f64, String) {
    if sym.is_empty() {
        return (0.0, String::new());
    }
    let bot = top + h;
    let mid = top + h / 2.0;
    let w = (fs * 0.36).max(5.5);
    let svg = match sym {
        "(" => format!(
            r#"<path d="M{w:.1},{top:.1} Q0,{mid:.1} {w:.1},{bot:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round"/>"#
        ),
        ")" => format!(
            r#"<path d="M0,{top:.1} Q{w:.1},{mid:.1} 0,{bot:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round"/>"#
        ),
        "[" => format!(
            r#"<path d="M{w:.1},{top:.1} H1 V{bot:.1} H{w:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#
        ),
        "]" => format!(
            r#"<path d="M0,{top:.1} H{:.1} V{bot:.1} H0" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            w - 1.0
        ),
        "{" => {
            let m = w * 0.55;
            format!(
                r#"<path d="M{w:.1},{top:.1} Q{m:.1},{top:.1} {m:.1},{:.1} V{:.1} Q{m:.1},{mid:.1} 0.5,{mid:.1} Q{m:.1},{mid:.1} {m:.1},{:.1} V{:.1} Q{m:.1},{bot:.1} {w:.1},{bot:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round"/>"#,
                top + h * 0.12,
                mid - h * 0.08,
                mid + h * 0.08,
                bot - h * 0.12
            )
        }
        "}" => {
            let m = w * 0.45;
            format!(
                r#"<path d="M0,{top:.1} Q{m:.1},{top:.1} {m:.1},{:.1} V{:.1} Q{m:.1},{mid:.1} {:.1},{mid:.1} Q{m:.1},{mid:.1} {m:.1},{:.1} V{:.1} Q{m:.1},{bot:.1} 0,{bot:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round"/>"#,
                top + h * 0.12,
                mid - h * 0.08,
                w - 0.5,
                mid + h * 0.08,
                bot - h * 0.12
            )
        }
        "|" => format!(
            r#"<line x1="{:.1}" x2="{:.1}" y1="{top:.1}" y2="{bot:.1}" stroke="{color}" stroke-width="{sw:.2}"/>"#,
            w * 0.5,
            w * 0.5
        ),
        "\u{2016}" => format!(
            r#"<line x1="{:.1}" x2="{:.1}" y1="{top:.1}" y2="{bot:.1}" stroke="{color}" stroke-width="{sw:.2}"/><line x1="{:.1}" x2="{:.1}" y1="{top:.1}" y2="{bot:.1}" stroke="{color}" stroke-width="{sw:.2}"/>"#,
            w * 0.25,
            w * 0.25,
            w * 0.75,
            w * 0.75
        ),
        "\u{230a}" => format!(
            r#"<path d="M1,{top:.1} V{bot:.1} H{w:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#
        ),
        "\u{230b}" => format!(
            r#"<path d="M{:.1},{top:.1} V{bot:.1} H0" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            w - 1.0
        ),
        "\u{2308}" => format!(
            r#"<path d="M{w:.1},{top:.1} H1 V{bot:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#
        ),
        "\u{2309}" => format!(
            r#"<path d="M0,{top:.1} H{:.1} V{bot:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            w - 1.0
        ),
        "\u{27e8}" => format!(
            r#"<path d="M{w:.1},{top:.1} L1,{mid:.1} L{w:.1},{bot:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#
        ),
        "\u{27e9}" => format!(
            r#"<path d="M0,{top:.1} L{:.1},{mid:.1} L0,{bot:.1}" fill="none" stroke="{color}" stroke-width="{sw:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            w - 1.0
        ),
        other => {
            let b = text_box(other, fs, color, false, false, false);
            return (b.width, b.svg);
        }
    };
    (w, svg)
}

fn apply_font_str(s: &str, font: Option<MathFont>) -> Cow<'_, str> {
    match font {
        Some(MathFont::Blackboard) => Cow::Owned(s.chars().map(|c| to_blackboard(c).unwrap_or(c)).collect()),
        Some(MathFont::Calligraphic) => Cow::Owned(s.chars().map(|c| to_calligraphic(c).unwrap_or(c)).collect()),
        _ => Cow::Borrowed(s),
    }
}

// ---------- Symbol, script, and font tables ----------

fn to_blackboard(c: char) -> Option<char> {
    Some(match c {
        'C' => '\u{2102}',
        'H' => '\u{210d}',
        'N' => '\u{2115}',
        'P' => '\u{2119}',
        'Q' => '\u{211a}',
        'R' => '\u{211d}',
        'Z' => '\u{2124}',
        'A'..='Z' => char::from_u32(0x1d538 + (c as u32 - 'A' as u32))?,
        'a'..='z' => char::from_u32(0x1d552 + (c as u32 - 'a' as u32))?,
        '0'..='9' => char::from_u32(0x1d7d8 + (c as u32 - '0' as u32))?,
        _ => return None,
    })
}

fn to_calligraphic(c: char) -> Option<char> {
    Some(match c {
        'B' => '\u{212c}',
        'E' => '\u{2130}',
        'F' => '\u{2131}',
        'H' => '\u{210b}',
        'I' => '\u{2110}',
        'L' => '\u{2112}',
        'M' => '\u{2133}',
        'R' => '\u{211b}',
        'A'..='Z' => char::from_u32(0x1d49c + (c as u32 - 'A' as u32))?,
        _ => return None,
    })
}

#[rustfmt::skip]
static SUP_CHARS: &[(char, char)] = &[
    ('(', '\u{207d}'), (')', '\u{207e}'), ('+', '\u{207a}'), ('-', '\u{207b}'),
    ('0', '\u{2070}'), ('1', '\u{00b9}'), ('2', '\u{00b2}'), ('3', '\u{00b3}'),
    ('4', '\u{2074}'), ('5', '\u{2075}'), ('6', '\u{2076}'), ('7', '\u{2077}'),
    ('8', '\u{2078}'), ('9', '\u{2079}'), ('=', '\u{207c}'), ('A', '\u{1d2c}'),
    ('B', '\u{1d2e}'), ('D', '\u{1d30}'), ('E', '\u{1d31}'), ('G', '\u{1d33}'),
    ('H', '\u{1d34}'), ('I', '\u{1d35}'), ('J', '\u{1d36}'), ('K', '\u{1d37}'),
    ('L', '\u{1d38}'), ('M', '\u{1d39}'), ('N', '\u{1d3a}'), ('O', '\u{1d3c}'),
    ('P', '\u{1d3e}'), ('R', '\u{1d3f}'), ('T', '\u{1d40}'), ('U', '\u{1d41}'),
    ('V', '\u{2c7d}'), ('W', '\u{1d42}'), ('a', '\u{1d43}'), ('b', '\u{1d47}'),
    ('c', '\u{1d9c}'), ('d', '\u{1d48}'), ('e', '\u{1d49}'), ('f', '\u{1da0}'),
    ('g', '\u{1d4d}'), ('h', '\u{02b0}'), ('i', '\u{2071}'), ('j', '\u{02b2}'),
    ('k', '\u{1d4f}'), ('l', '\u{02e1}'), ('m', '\u{1d50}'), ('n', '\u{207f}'),
    ('o', '\u{1d52}'), ('p', '\u{1d56}'), ('r', '\u{02b3}'), ('s', '\u{02e2}'),
    ('t', '\u{1d57}'), ('u', '\u{1d58}'), ('v', '\u{1d5b}'), ('w', '\u{02b7}'),
    ('x', '\u{02e3}'), ('y', '\u{02b8}'), ('z', '\u{1dbb}'), ('\u{2212}', '\u{207b}'),
];

fn to_sup(c: char) -> Option<char> {
    SUP_CHARS.binary_search_by_key(&c, |&(k, _)| k).ok().map(|i| SUP_CHARS[i].1)
}

#[rustfmt::skip]
static SUB_CHARS: &[(char, char)] = &[
    ('(', '\u{208d}'), (')', '\u{208e}'), ('+', '\u{208a}'), ('-', '\u{208b}'),
    ('0', '\u{2080}'), ('1', '\u{2081}'), ('2', '\u{2082}'), ('3', '\u{2083}'),
    ('4', '\u{2084}'), ('5', '\u{2085}'), ('6', '\u{2086}'), ('7', '\u{2087}'),
    ('8', '\u{2088}'), ('9', '\u{2089}'), ('=', '\u{208c}'), ('a', '\u{2090}'),
    ('e', '\u{2091}'), ('h', '\u{2095}'), ('i', '\u{1d62}'), ('j', '\u{2c7c}'),
    ('k', '\u{2096}'), ('l', '\u{2097}'), ('m', '\u{2098}'), ('n', '\u{2099}'),
    ('o', '\u{2092}'), ('p', '\u{209a}'), ('r', '\u{1d63}'), ('s', '\u{209b}'),
    ('t', '\u{209c}'), ('u', '\u{1d64}'), ('v', '\u{1d65}'), ('x', '\u{2093}'),
    ('\u{2212}', '\u{208b}'),
];

fn to_sub(c: char) -> Option<char> {
    SUB_CHARS.binary_search_by_key(&c, |&(k, _)| k).ok().map(|i| SUB_CHARS[i].1)
}

#[rustfmt::skip]
static BIG_OPERATORS: &[(&str, &str, bool)] = &[
    ("bigcap", "\u{22c2}", true), ("bigcup", "\u{22c3}", true), ("bigoplus", "\u{2a01}", true),
    ("bigotimes", "\u{2a02}", true), ("bigvee", "\u{22c1}", true), ("bigwedge", "\u{22c0}", true),
    ("coprod", "\u{2210}", true), ("iiint", "\u{222d}", false), ("iint", "\u{222c}", false),
    ("int", "\u{222b}", false), ("oint", "\u{222e}", false), ("prod", "\u{220f}", true),
    ("sum", "\u{2211}", true),
];

fn big_operator(cmd: &str) -> Option<(&'static str, bool)> {
    BIG_OPERATORS.binary_search_by(|&(k, _, _)| k.cmp(cmd)).ok().map(|i| (BIG_OPERATORS[i].1, BIG_OPERATORS[i].2))
}

#[rustfmt::skip]
static NAMED_OPERATORS: &[(&str, &str)] = &[
    ("Pr", "Pr"), ("arccos", "arccos"), ("arcsin", "arcsin"), ("arctan", "arctan"),
    ("arg", "arg"), ("bmod", "mod"), ("cos", "cos"), ("cosh", "cosh"),
    ("cot", "cot"), ("coth", "coth"), ("csc", "csc"), ("deg", "deg"),
    ("det", "det"), ("dim", "dim"), ("exp", "exp"), ("gcd", "gcd"),
    ("hom", "hom"), ("inf", "inf"), ("ker", "ker"), ("lg", "lg"),
    ("lim", "lim"), ("liminf", "lim inf"), ("limsup", "lim sup"), ("ln", "ln"),
    ("log", "log"), ("max", "max"), ("min", "min"), ("mod", "mod"),
    ("sec", "sec"), ("sin", "sin"), ("sinh", "sinh"), ("sup", "sup"),
    ("tan", "tan"), ("tanh", "tanh"),
];

fn named_operator(cmd: &str) -> Option<&'static str> {
    NAMED_OPERATORS.binary_search_by(|&(k, _)| k.cmp(cmd)).ok().map(|i| NAMED_OPERATORS[i].1)
}

#[rustfmt::skip]
static SPACED_OPERATORS: &[(&str, &str)] = &[
    ("Leftarrow", "\u{21d0}"), ("Leftrightarrow", "\u{21d4}"), ("Rightarrow", "\u{21d2}"),
    ("approx", "\u{2248}"), ("ast", "\u{2217}"), ("bullet", "\u{2022}"),
    ("cap", "\u{2229}"), ("cdot", "\u{00b7}"), ("circ", "\u{2218}"),
    ("cong", "\u{2245}"), ("cup", "\u{222a}"), ("div", "\u{00f7}"),
    ("equiv", "\u{2261}"), ("ge", "\u{2265}"), ("geq", "\u{2265}"),
    ("gets", "\u{2190}"), ("gg", "\u{226b}"), ("iff", "\u{21d4}"),
    ("impliedby", "\u{21d0}"), ("implies", "\u{21d2}"), ("in", "\u{2208}"),
    ("land", "\u{2227}"), ("le", "\u{2264}"), ("leftarrow", "\u{2190}"),
    ("leftrightarrow", "\u{2194}"), ("leq", "\u{2264}"), ("ll", "\u{226a}"),
    ("longleftarrow", "\u{27f5}"), ("longleftrightarrow", "\u{27f7}"), ("longmapsto", "\u{27fc}"),
    ("longrightarrow", "\u{27f6}"), ("lor", "\u{2228}"), ("mapsto", "\u{21a6}"),
    ("mid", "|"), ("models", "\u{22a8}"), ("mp", "\u{2213}"),
    ("ne", "\u{2260}"), ("neq", "\u{2260}"), ("ni", "\u{220b}"),
    ("notin", "\u{2209}"), ("odot", "\u{2299}"), ("oplus", "\u{2295}"),
    ("otimes", "\u{2297}"), ("parallel", "\u{2225}"), ("perp", "\u{22a5}"),
    ("pm", "\u{00b1}"), ("prec", "\u{227a}"), ("preceq", "\u{227c}"),
    ("propto", "\u{221d}"), ("rightarrow", "\u{2192}"), ("setminus", "\u{2216}"),
    ("sim", "\u{223c}"), ("simeq", "\u{2243}"), ("star", "\u{22c6}"),
    ("subset", "\u{2282}"), ("subseteq", "\u{2286}"), ("succ", "\u{227b}"),
    ("succeq", "\u{227d}"), ("supset", "\u{2283}"), ("supseteq", "\u{2287}"),
    ("times", "\u{00d7}"), ("to", "\u{2192}"), ("vdash", "\u{22a2}"),
    ("vee", "\u{2228}"), ("wedge", "\u{2227}"),
];

fn spaced_operator(cmd: &str) -> Option<&'static str> {
    SPACED_OPERATORS.binary_search_by(|&(k, _)| k.cmp(cmd)).ok().map(|i| SPACED_OPERATORS[i].1)
}

#[rustfmt::skip]
static LATEX_SYMBOLS: &[(&str, &str)] = &[
    ("Delta", "\u{0394}"), ("Gamma", "\u{0393}"),
    ("Im", "\u{2111}"), ("Lambda", "\u{039b}"),
    ("Omega", "\u{03a9}"), ("Phi", "\u{03a6}"),
    ("Pi", "\u{03a0}"), ("Psi", "\u{03a8}"),
    ("Re", "\u{211c}"), ("Sigma", "\u{03a3}"),
    ("Theta", "\u{0398}"), ("Upsilon", "\u{03a5}"),
    ("Xi", "\u{039e}"), ("aleph", "\u{2135}"),
    ("alpha", "\u{03b1}"), ("angle", "\u{2220}"),
    ("beta", "\u{03b2}"), ("cdots", "\u{22ef}"),
    ("chi", "\u{03c7}"), ("dagger", "\u{2020}"),
    ("ddagger", "\u{2021}"), ("ddots", "\u{22f1}"),
    ("degree", "\u{00b0}"), ("delta", "\u{03b4}"),
    ("diamond", "\u{25c7}"), ("dots", "\u{2026}"),
    ("downarrow", "\u{2193}"), ("ell", "\u{2113}"),
    ("emptyset", "\u{2205}"), ("epsilon", "\u{03b5}"),
    ("eta", "\u{03b7}"), ("exists", "\u{2203}"),
    ("forall", "\u{2200}"), ("gamma", "\u{03b3}"),
    ("hbar", "\u{210f}"), ("infty", "\u{221e}"),
    ("iota", "\u{03b9}"), ("kappa", "\u{03ba}"),
    ("lambda", "\u{03bb}"), ("langle", "\u{27e8}"),
    ("lceil", "\u{2308}"), ("ldots", "\u{2026}"),
    ("lfloor", "\u{230a}"), ("lnot", "\u{00ac}"),
    ("mu", "\u{03bc}"), ("nabla", "\u{2207}"),
    ("nearrow", "\u{2197}"), ("neg", "\u{00ac}"),
    ("nexists", "\u{2204}"), ("nu", "\u{03bd}"),
    ("omega", "\u{03c9}"), ("partial", "\u{2202}"),
    ("phi", "\u{03c6}"), ("pi", "\u{03c0}"),
    ("prime", "\u{2032}"), ("psi", "\u{03c8}"),
    ("rangle", "\u{27e9}"), ("rceil", "\u{2309}"),
    ("rfloor", "\u{230b}"), ("rho", "\u{03c1}"),
    ("searrow", "\u{2198}"), ("sigma", "\u{03c3}"),
    ("square", "\u{25a1}"), ("tau", "\u{03c4}"),
    ("theta", "\u{03b8}"), ("triangle", "\u{25b3}"),
    ("uparrow", "\u{2191}"), ("updownarrow", "\u{2195}"),
    ("upsilon", "\u{03c5}"), ("varepsilon", "\u{03b5}"),
    ("varnothing", "\u{2205}"), ("varphi", "\u{03c6}"),
    ("varpi", "\u{03c0}"), ("varrho", "\u{03c1}"),
    ("varsigma", "\u{03c3}"), ("vartheta", "\u{03b8}"),
    ("vdots", "\u{22ee}"), ("wp", "\u{2118}"),
    ("xi", "\u{03be}"), ("zeta", "\u{03b6}"),
];

fn latex_symbol(cmd: &str) -> Option<&'static str> {
    LATEX_SYMBOLS.binary_search_by(|&(k, _)| k.cmp(cmd)).ok().map(|i| LATEX_SYMBOLS[i].1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_common_latex() {
        assert_eq!(format_latex("x^2 + y_1"), "x\u{00b2} + y\u{2081}");
        assert_eq!(format_latex(r"\frac{a + b}{2}"), "(a + b)/2");
        assert_eq!(format_latex(r"\frac{a+b}{c+d}"), "(a + b)/(c + d)");
        assert_eq!(format_latex(r"\alpha \le \beta"), "\u{03b1} \u{2264} \u{03b2}");
    }

    #[test]
    fn formats_roots_fonts_accents_operators_and_environments() {
        assert_eq!(format_latex(r"\sqrt[3]{x}"), "\u{00b3}\u{221a}x");
        assert_eq!(format_latex(r"\sqrt[n]{x+1}"), "\u{207f}\u{221a}(x + 1)");
        assert_eq!(format_latex(r"\mathbb{R} \supset \mathbb{Z}"), "\u{211d} \u{2283} \u{2124}");
        assert_eq!(format_latex(r"\mathcal{O}(n \log n)"), "\u{1d4aa}(n log n)");
        assert_eq!(format_latex(r"e^{kt} + x^T"), "e\u{1d4f}\u{1d57} + x\u{1d40}");
        assert_eq!(format_latex(r"\hat{x} + \vec{v}"), "x\u{0302} + v\u{20d7}");
        assert_eq!(format_latex(r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}"), "(a, b; c, d)");
        assert_eq!(format_latex(r"a \iff b \implies c"), "a \u{21d4} b \u{21d2} c");
        assert_eq!(
            format_latex(r"\lfloor x \rfloor + \langle u, v \rangle"),
            "\u{230a}x\u{230b} + \u{27e8}u, v\u{27e9}"
        );
    }

    #[test]
    fn renders_2d_svg_for_fractions_radicals_limits_and_matrices() {
        let frac = render_latex_svg(r"\frac{a+b}{c+d}", true, "#cdd6f4", 18.0).unwrap();
        assert!(frac.svg.contains("<line"));
        assert!(frac.height > 24.0);

        let sqrt = render_latex_svg(r"\sqrt[3]{x^2 + 1}", true, "#cdd6f4", 18.0).unwrap();
        assert!(sqrt.svg.contains("<path"));
        assert!(sqrt.svg.contains(">3<"));

        let sum = render_latex_svg(r"\sum_{i=1}^{n} i^2 = \frac{n(n+1)(2n+1)}{6}", true, "#cdd6f4", 18.0).unwrap();
        assert!(sum.svg.contains("\u{2211}"));
        assert!(sum.height > 32.0);

        let mat = render_latex_svg(r"\begin{bmatrix} 1 & 2 \\ 3 & 4 \end{bmatrix}", true, "#cdd6f4", 18.0).unwrap();
        assert!(mat.svg.contains("<path"));
        assert!(mat.height > 30.0);

        // Unclosed environment returns None so callers can fall back cleanly.
        assert!(render_latex_svg(r"\begin{pmatrix} 1 & 2", true, "#cdd6f4", 18.0).is_none());
    }

    #[test]
    fn symbol_tables_are_sorted_and_searchable() {
        for w in SUP_CHARS.windows(2) {
            assert!(w[0].0 < w[1].0, "SUP_CHARS not sorted at {:?}", w[0].0);
        }
        for &(k, v) in SUP_CHARS {
            assert_eq!(to_sup(k), Some(v), "to_sup({:?}) failed", k);
        }
        for w in SUB_CHARS.windows(2) {
            assert!(w[0].0 < w[1].0, "SUB_CHARS not sorted at {:?}", w[0].0);
        }
        for &(k, v) in SUB_CHARS {
            assert_eq!(to_sub(k), Some(v), "to_sub({:?}) failed", k);
        }
        for w in LATEX_SYMBOLS.windows(2) {
            assert!(w[0].0 < w[1].0, "LATEX_SYMBOLS not sorted at {}", w[0].0);
        }
        for &(k, v) in LATEX_SYMBOLS {
            assert_eq!(latex_symbol(k), Some(v), "latex_symbol({:?}) failed", k);
        }
        for w in BIG_OPERATORS.windows(2) {
            assert!(w[0].0 < w[1].0, "BIG_OPERATORS not sorted at {}", w[0].0);
        }
        for &(k, v, b) in BIG_OPERATORS {
            assert_eq!(big_operator(k), Some((v, b)), "big_operator({:?}) failed", k);
        }
        for w in NAMED_OPERATORS.windows(2) {
            assert!(w[0].0 < w[1].0, "NAMED_OPERATORS not sorted at {}", w[0].0);
        }
        for &(k, v) in NAMED_OPERATORS {
            assert_eq!(named_operator(k), Some(v), "named_operator({:?}) failed", k);
        }
        for w in SPACED_OPERATORS.windows(2) {
            assert!(w[0].0 < w[1].0, "SPACED_OPERATORS not sorted at {}", w[0].0);
        }
        for &(k, v) in SPACED_OPERATORS {
            assert_eq!(spaced_operator(k), Some(v), "spaced_operator({:?}) failed", k);
        }
        assert_eq!(to_sup('q'), None);
        assert_eq!(to_sub('b'), None);
        assert_eq!(latex_symbol("nonexistent"), None);
        assert_eq!(big_operator("nonexistent"), None);
        assert_eq!(named_operator("nonexistent"), None);
        assert_eq!(spaced_operator("nonexistent"), None);
    }
}

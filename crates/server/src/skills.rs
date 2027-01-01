//! Shared SKILL.md discovery and frontmatter parsing for slash command autocomplete and dispatch.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A discovered skill with a valid slash token name, menu summary, and canonical SKILL.md path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub summary: String,
    pub path: PathBuf,
}

/// Maximum characters shown for a skill summary in `/` autocomplete and `/help`.
const SUMMARY_MAX: usize = 400;

/// Frontmatter fields that affect slash commands.
#[derive(Default, Debug, PartialEq, Eq)]
struct Frontmatter {
    name: Option<String>,
    description: Option<String>,
}

/// Discovers skills for `cwd` plus the global directories, in priority order, sorted by name.
pub fn discover(cwd: Option<&Path>) -> Vec<Skill> {
    let mut roots = Vec::new();
    if let Some(cwd) = cwd.filter(|p| !p.as_os_str().is_empty()) {
        roots.push(cwd.join(".agents/skills"));
    }
    if let Some(home) = skills_home() {
        roots.push(home.join(".agents/skills"));
        for dir in seimei_core::harness::skill_dirs() {
            roots.push(home.join(dir));
        }
    }
    discover_in_roots(&roots)
}

/// Home used for global skill roots; SEIMEI_SKILLS_HOME overrides HOME for isolated tests.
fn skills_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SEIMEI_SKILLS_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = seimei_core::paths::home();
    (!home.as_os_str().is_empty()).then_some(home)
}

/// Discovers skills by scanning each root's immediate child directories for SKILL.md.
/// Missing roots are skipped; first root wins by canonical path and name; built-ins are excluded.
pub fn discover_in_roots(roots: &[PathBuf]) -> Vec<Skill> {
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut skills = Vec::new();

    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        let mut dirs: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            let skill_file = dir.join("SKILL.md");
            let Ok(meta) = std::fs::metadata(&skill_file) else { continue };
            if !meta.is_file() {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&skill_file) else { continue };
            let canonical = std::fs::canonicalize(&skill_file).unwrap_or_else(|_| skill_file.clone());
            if !seen_paths.insert(canonical.clone()) {
                continue;
            }
            let fm = parse_frontmatter(&text);
            let dir_name = dir.file_name().and_then(|n| n.to_str());
            let Some(name) = pick_name(fm.name.as_deref(), dir_name) else { continue };
            if crate::commands::is_builtin(&name) {
                continue;
            }
            if !seen_names.insert(name.clone()) {
                continue;
            }
            let summary = summarize(fm.description.as_deref().unwrap_or(""));
            skills.push(Skill { name, summary, path: canonical });
        }
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

fn pick_name(frontmatter_name: Option<&str>, dir_name: Option<&str>) -> Option<String> {
    frontmatter_name.and_then(normalize_name).or_else(|| dir_name.and_then(normalize_name))
}

fn normalize_name(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    is_valid_token(&lower).then_some(lower)
}

fn is_valid_token(token: &str) -> bool {
    let mut chars = token.chars();
    let Some(first) = chars.next() else { return false };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn summarize(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= SUMMARY_MAX {
        return flat;
    }
    let budget = SUMMARY_MAX - 3;
    let prefix: String = flat.chars().take(budget).collect();
    let cut = match prefix.rfind(' ') {
        Some(i) if i >= budget / 2 => &prefix[..i],
        _ => prefix.as_str(),
    };
    format!("{}...", cut.trim_end())
}

fn parse_frontmatter(text: &str) -> Frontmatter {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    let Some(first) = lines.next() else { return Frontmatter::default() };
    if first.trim_end_matches('\r').trim_end() != "---" {
        return Frontmatter::default();
    }
    let mut body = Vec::new();
    let mut closed = false;
    for line in lines {
        let line = line.trim_end_matches('\r');
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        body.push(line.to_string());
    }
    if !closed {
        return Frontmatter::default();
    }

    let mut fm = Frontmatter::default();
    let mut i = 0;
    while i < body.len() {
        let line = &body[i];
        if line.trim().is_empty() || line.starts_with(' ') || line.starts_with('\t') {
            i += 1;
            continue;
        }
        let Some((key, raw)) = line.split_once(':') else {
            i += 1;
            continue;
        };
        let key = key.trim();
        let raw = raw.trim();
        let mut j = i + 1;
        while j < body.len() {
            let next = &body[j];
            if next.trim().is_empty() || next.starts_with(' ') || next.starts_with('\t') {
                j += 1;
            } else {
                break;
            }
        }
        let cont = &body[i + 1..j];
        let value = parse_scalar(raw, cont);
        match key {
            "name" => fm.name = value,
            "description" => fm.description = value,
            _ => {}
        }
        i = j;
    }
    fm
}

fn parse_scalar(raw: &str, cont: &[String]) -> Option<String> {
    if raw.is_empty() {
        let joined = join_plain(cont);
        return (!joined.is_empty()).then_some(joined);
    }
    if let Some((kind, chomp)) = block_header(raw) {
        return Some(parse_block(kind, chomp, cont));
    }
    let joined = if cont.iter().any(|l| !l.trim().is_empty()) {
        let mut s = raw.to_string();
        for line in cont {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(t);
        }
        s
    } else {
        raw.to_string()
    };
    if joined.starts_with('"') {
        return Some(parse_double_quoted(&joined));
    }
    if joined.starts_with('\'') {
        return Some(parse_single_quoted(&joined));
    }
    Some(joined.trim().to_string())
}

fn join_plain(lines: &[String]) -> String {
    let mut out = String::new();
    for line in lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(t);
    }
    out
}

fn block_header(raw: &str) -> Option<(char, char)> {
    let mut chars = raw.chars();
    let kind = chars.next()?;
    if kind != '>' && kind != '|' {
        return None;
    }
    let chomp = match chars.as_str().trim() {
        "" => ' ',
        "-" => '-',
        "+" => '+',
        _ => return None,
    };
    Some((kind, chomp))
}

fn parse_block(kind: char, chomp: char, cont: &[String]) -> String {
    let indent = cont
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.chars().take_while(|c| *c == ' ' || *c == '\t').count())
        .min()
        .unwrap_or(0);
    let mut lines: Vec<String> = cont
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else {
                l.chars().skip(indent).collect::<String>().trim_end().to_string()
            }
        })
        .collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let mut out = if kind == '|' {
        lines.join("\n")
    } else {
        let mut out = String::new();
        let mut blanks = 0usize;
        for line in &lines {
            if line.is_empty() {
                blanks += 1;
                continue;
            }
            if !out.is_empty() {
                if blanks == 0 {
                    out.push(' ');
                } else {
                    for _ in 0..blanks {
                        out.push('\n');
                    }
                }
            }
            out.push_str(line);
            blanks = 0;
        }
        out
    };
    if chomp != '-' && !out.is_empty() {
        out.push('\n');
    }
    out
}

fn parse_double_quoted(s: &str) -> String {
    let inner = s.strip_prefix('"').unwrap_or(s);
    let inner = inner.strip_suffix('"').unwrap_or(inner);
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => out.push(other),
            None => break,
        }
    }
    out
}

fn parse_single_quoted(s: &str) -> String {
    let inner = s.strip_prefix('\'').unwrap_or(s);
    let inner = inner.strip_suffix('\'').unwrap_or(inner);
    inner.replace("''", "'")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_root(label: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "seimei-skills-{}-{label}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_skill(root: &Path, dir: &str, content: &str) -> PathBuf {
        let d = root.join(dir);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("SKILL.md");
        std::fs::write(&p, content).unwrap();
        p
    }

    #[test]
    fn frontmatter_supports_plain_quoted_and_block_scalars() {
        let plain = parse_frontmatter("---\nname: my-skill\ndescription: Does a thing\n---\nbody\n");
        assert_eq!(plain.name.as_deref(), Some("my-skill"));
        assert_eq!(plain.description.as_deref(), Some("Does a thing"));

        let double = parse_frontmatter("---\nname: \"My-Skill\"\ndescription: \"Say \\\"hi\\\": now\"\n---\n");
        assert_eq!(double.name.as_deref(), Some("My-Skill"));
        assert_eq!(double.description.as_deref(), Some("Say \"hi\": now"));

        let single = parse_frontmatter("---\nname: 'quoted'\ndescription: 'It''s fine'\n---\n");
        assert_eq!(single.name.as_deref(), Some("quoted"));
        assert_eq!(single.description.as_deref(), Some("It's fine"));

        let folded = parse_frontmatter("---\nname: fold\ndescription: >-\n  First line\n  second line\n---\n");
        assert_eq!(folded.description.as_deref(), Some("First line second line"));

        let folded_keep = parse_frontmatter("---\nname: fold\ndescription: >\n  One\n  two\n\n  three\n---\n");
        assert_eq!(folded_keep.description.as_deref(), Some("One two\nthree\n"));

        let literal = parse_frontmatter("---\nname: lit\ndescription: |-\n  line one\n  line two\n---\n");
        assert_eq!(literal.description.as_deref(), Some("line one\nline two"));

        let indented_end = parse_frontmatter("---\nname: dashes\ndescription: |-\n  line\n  ---\n  more\n---\n");
        assert_eq!(indented_end.description.as_deref(), Some("line\n---\nmore"));

        let no_frontmatter = parse_frontmatter("# heading\nname: nope\n");
        assert_eq!(no_frontmatter, Frontmatter::default());
    }

    #[test]
    fn discovery_falls_back_to_dir_name_and_rejects_invalid_names() {
        let root = temp_root("names");
        write_skill(&root, "Fallback-Dir", "---\ndescription: Fallback works\n---\n");
        write_skill(&root, "bad-name", "---\nname: \"Bad Name!\"\ndescription: Invalid fallback\n---\n");
        write_skill(&root, "Broken Dir", "---\nname: \"Bad Name!\"\ndescription: Invalid both\n---\n");
        write_skill(&root, "good-one", "---\nname: Good_One\ndescription: Valid\n---\n");

        let skills = discover_in_roots(std::slice::from_ref(&root));
        let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["bad-name", "fallback-dir", "good_one"]);
        assert!(skills.iter().all(|s| !s.name.contains(' ')));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discovery_priority_builtins_canonical_dedup_and_sort() {
        let project = temp_root("project");
        let global = temp_root("global");
        let other = temp_root("other");

        write_skill(&project, "shared", "---\nname: shared\ndescription: from project\n---\n");
        write_skill(&global, "shared", "---\nname: shared\ndescription: from global\n---\n");
        write_skill(&global, "zeta", "---\nname: zeta\ndescription: Zeta skill\n---\n");
        write_skill(&global, "alpha", "---\nname: alpha\ndescription: Alpha skill\n---\n");
        write_skill(&global, "help", "---\nname: help\ndescription: shadows builtin\n---\n");
        write_skill(&other, "linked", "---\nname: linked\ndescription: linked skill\n---\n");
        std::os::unix::fs::symlink(other.join("linked"), global.join("also-linked")).unwrap();

        let skills = discover_in_roots(&[project.clone(), global.clone(), other.clone()]);
        let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "linked", "shared", "zeta"]);
        let shared = skills.iter().find(|s| s.name == "shared").unwrap();
        assert_eq!(shared.summary, "from project");
        assert!(shared.path.starts_with(std::fs::canonicalize(&project).unwrap()));
        assert!(skills.iter().all(|s| s.name != "help"));

        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&global);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn discovery_follows_symlinked_roots_without_cycles_and_skips_missing() {
        let real = temp_root("real");
        let links = temp_root("links");
        write_skill(&real, "linked-skill", "---\nname: linked-skill\ndescription: via symlink\n---\n");
        std::os::unix::fs::symlink(&real, links.join("skills")).unwrap();
        std::os::unix::fs::symlink(&links, links.join("loop")).unwrap();

        let skills = discover_in_roots(&[links.join("missing"), links.join("skills"), links.join("loop")]);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "linked-skill");
        assert_eq!(skills[0].summary, "via symlink");
        assert!(skills[0].path.is_absolute());

        let _ = std::fs::remove_dir_all(&real);
        let _ = std::fs::remove_dir_all(&links);
    }

    #[test]
    fn summary_is_single_line_and_truncated_cleanly() {
        let normal = "Does a thing across several lines of frontmatter and keeps the full 1-3 sentence description \
                      that a real skill carries in its SKILL.md without cutting off in the middle of a sentence.";
        assert!(normal.chars().count() < SUMMARY_MAX);
        assert_eq!(summarize(&format!("  {normal}\n\n  ")), normal);

        let long = "one two ".repeat(80);
        let short = summarize(&format!("  {long}\n\n  next line  "));
        assert!(short.chars().count() <= SUMMARY_MAX, "{}", short.chars().count());
        assert!(!short.contains('\n'));
        assert!(short.ends_with("..."));
        assert_eq!(summarize("alpha\n beta\t gamma"), "alpha beta gamma");
    }
}

use super::vocab::{Dict, read_lines, words};
use regex::Regex;
use std::collections::HashSet;
use std::path::Path;
pub struct Fixed {
    pub text: String,
    pub fixed: Vec<(String, String)>,
    pub suspects: Vec<String>,
}
fn upper(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}
pub fn load_fixes(path: &Path) -> Vec<(Regex, String)> {
    let mut lines: Vec<(String, String)> = read_lines(path)
        .into_iter()
        .filter_map(|line| line.split_once("->").map(|(a, b)| (a.trim().to_string(), b.trim().to_string())))
        .filter(|(bad, _)| !bad.is_empty())
        .collect();
    lines.sort_by_key(|(bad, _)| std::cmp::Reverse(bad.len()));
    lines
        .into_iter()
        .filter_map(|(bad, good)| Some((Regex::new(&format!("(?i){}", regex::escape(&bad))).ok()?, good)))
        .collect()
}
pub fn apply_fixes(text: &str, fixes: &[(Regex, String)]) -> String {
    let edge = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
    fixes.iter().fold(text.to_string(), |text, (re, good)| {
        re.replace_all(&text, |c: &regex::Captures| {
            let m = c.get(0).unwrap();
            if edge(text[..m.start()].chars().next_back()) && edge(text[m.end()..].chars().next()) {
                good.clone()
            } else {
                m.as_str().to_string()
            }
        })
        .into_owned()
    })
}
fn sound(s: &str) -> String {
    let s = s.to_lowercase().replace("ph", "f").replace("ck", "k").replace("sh", "s").replace("ch", "k");
    let mut out = String::new();
    for (i, c) in s.chars().filter(|c| c.is_alphanumeric()).enumerate() {
        let c = "cqzvy".chars().zip("ksfii".chars()).find_map(|(a, b)| (a == c).then_some(b)).unwrap_or(c);
        if (i == 0 || !"aeiouw".contains(c)) && !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}
pub fn fix(dict: &Dict, text: &str, terms: &[String], known: &[String]) -> Fixed {
    let ratio = |a: &str, b: &str| similar::TextDiff::from_chars(a, b).ratio();
    let base = text.as_ptr() as usize;
    let at_of = |w: &str| w.as_ptr() as usize - base;
    let terms_l: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
    let known_l: HashSet<String> = terms_l.iter().cloned().chain(known.iter().map(|k| k.to_lowercase())).collect();
    let refs: Vec<&str> = terms_l.iter().map(String::as_str).collect();
    let toks: Vec<&str> = words(text).into_iter().map(|t| t.trim_end_matches(['.', '-', '+'])).collect();
    let (mut out, mut at, mut fixed, mut suspects) = (String::new(), 0, vec![], vec![]);
    let mut i = 0;
    while i < toks.len() {
        let best = (1..=4)
            .filter_map(|j| {
                let grams = toks.get(i..i + j)?;
                let g: String = grams.concat().to_lowercase();
                (g.chars().count() >= 4).then_some(())?;
                let has_known = j > 1 && grams.iter().any(|t| known_l.contains(&t.to_lowercase()));
                (j > 1 || !(known_l.contains(&g) || dict.english(&g))).then_some(())?;
                let all_english = j > 1 && grams.iter().all(|t| dict.english(t));
                let cutoff = if all_english {
                    0.9
                } else if has_known {
                    0.85
                } else {
                    0.8
                };
                let close = similar::get_close_matches(g.as_str(), &refs, 1, cutoff);
                let k = sound(&g);
                let hit = close.first().map(|c| (ratio(&g, c), *c)).or_else(|| {
                    (!all_english && !has_known && k.len() >= 2)
                        .then(|| {
                            refs.iter()
                                .find(|r| r.chars().count() >= 4 && sound(r) == k && ratio(&g, r) >= 0.6)
                                .map(|r| (0.79, *r))
                        })
                        .flatten()
                })?;
                let tight = |t: &str, score: f32| {
                    (1..j).all(|k| {
                        ratio(&grams[..k].concat().to_lowercase(), t) < score
                            && ratio(&grams[k..].concat().to_lowercase(), t) < score
                    })
                };
                let term = terms_l.iter().position(|x| x == hit.1).unwrap();
                ((hit.1 != g || j > 1) && tight(hit.1, hit.0)).then_some((hit.0, j, term))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
        let Some((_, j, ti)) = best else {
            let tl = toks[i].to_lowercase();
            if !known_l.contains(&tl) && dict.worth(&tl) {
                suspects.push(toks[i].to_string());
            }
            i += 1;
            continue;
        };
        let (s, e) = (at_of(toks[i]), at_of(toks[i + j - 1]) + toks[i + j - 1].len());
        out.push_str(&text[at..s]);
        let starts = text[..s].trim_end().is_empty() || text[..s].trim_end().ends_with(['.', '!', '?']);
        let term = terms[ti].clone();
        let cap = starts && toks[i].starts_with(char::is_uppercase) && term.starts_with(char::is_lowercase);
        let term = if cap { upper(&term) } else { term };
        out.push_str(&term);
        fixed.push((text[s..e].to_string(), term));
        at = e;
        i += j;
    }
    out.push_str(&text[at..]);
    suspects.dedup();
    Fixed { text: out, fixed, suspects }
}
pub fn capital(text: &str, terms: &[String]) -> String {
    let first = words(text).into_iter().next().unwrap_or("");
    let lead = text.trim_start();
    let ok = !first.is_empty()
        && lead.starts_with(first)
        && first.chars().all(char::is_lowercase)
        && terms.iter().any(|t| t.eq_ignore_ascii_case(first));
    if !ok {
        return text.to_string();
    }
    format!("{}{}", &text[..text.len() - lead.len()], upper(lead))
}

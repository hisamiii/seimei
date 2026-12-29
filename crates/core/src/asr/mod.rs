pub mod fix;
pub mod google;
pub mod vocab;
use crate::paths::{expand, home};
use crate::util::append_line;
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vocab::{Dict, Tagged};
const JUNK: [&str; 9] = ["", "thank you.", "thank you", "thanks.", "thanks for watching.", "you", "you.", "bye.", "."];
const SENT_MAX: u64 = 10 << 20;
type Got = Option<(String, String, Value, bool)>;
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    pub mode: String,
    #[serde(skip_serializing)]
    pub key_file: PathBuf,
    pub url: String,
    pub model: String,
    pub fallback: String,
    #[serde(skip_serializing)]
    pub google_key_file: Option<PathBuf>,
    pub google_model: String,
    pub google_url: String,
    pub language: String,
    #[serde(deserialize_with = "de_vocab")]
    pub vocab_max: usize,
    pub zdr: bool,
    pub deny: Vec<String>,
    #[serde(skip_serializing)]
    pub roots: Vec<PathBuf>,
    pub sources: Sources,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Sources {
    pub chat: bool,
    pub names: bool,
    pub board: bool,
    pub window: bool,
    pub draft: bool,
    pub auto: bool,
}
impl Default for Sources {
    fn default() -> Self {
        Self { chat: true, names: true, board: true, window: true, draft: true, auto: true }
    }
}
impl Default for Config {
    fn default() -> Self {
        Config {
            mode: "transcribe".into(),
            key_file: expand("~/.config/seimei/openrouter-key").into(),
            url: "https://openrouter.ai/api/v1".into(),
            model: "microsoft/mai-transcribe-2".into(),
            fallback: "mistralai/voxtral-mini-transcribe-3-0".into(),
            google_key_file: None,
            google_model: google::DEFAULT_MODEL.into(),
            google_url: google::DEFAULT_URL.into(),
            language: "en".into(),
            vocab_max: 100,
            zdr: false,
            deny: Vec::new(),
            roots: Vec::new(),
            sources: Sources::default(),
        }
    }
}
fn de_vocab<'de, D: serde::Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    Ok(i64::deserialize(d)?.clamp(0, google::MAX_VOCAB as i64) as usize)
}
impl Config {
    pub fn from_toml(t: Option<&toml::Value>) -> Config {
        let mut c: Config = t.cloned().and_then(|v| v.try_into().ok()).unwrap_or_default();
        let exp = |p: &Path| -> PathBuf { expand(&p.to_string_lossy()).into() };
        c.key_file = exp(&c.key_file);
        c.url = c.url.trim_end_matches('/').to_string();
        c.google_key_file = c.google_key_file.filter(|p| !p.to_string_lossy().trim().is_empty()).map(|p| exp(&p));
        c.roots = c.roots.iter().map(|p| exp(p)).collect();
        c
    }
}
#[derive(Clone, Debug, Default)]
pub struct Window {
    pub app_id: String,
    pub title: String,
    pub cwd: String,
}
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub client: String,
    pub chat: Vec<String>,
    pub agent: Vec<String>,
    pub names: Vec<String>,
    pub board: Vec<String>,
    pub window: Option<Window>,
    pub draft: String,
    pub language: Option<String>,
}
const ASR_TIMEOUT: Duration = Duration::from_secs(30);
const DICT_IDLE: Duration = Duration::from_secs(120);
pub struct Asr {
    pub cfg: Config,
    dir: PathBuf,
    dict: Mutex<Option<(Arc<Dict>, Instant)>>,
    repos: Mutex<HashMap<(PathBuf, String), Vec<String>>>,
    sent: Mutex<()>,
}
#[derive(Clone, Copy, PartialEq)]
enum BiasKind {
    None,
    Keyterms,
    AzurePhraseList,
    MistralContextBias,
}
struct BiasRule {
    prefix: &'static str,
    kind: BiasKind,
    cap: usize,
    json: bool,
}
const BIAS_RULES: &[BiasRule] = &[
    BiasRule { prefix: "google/chirp", kind: BiasKind::None, cap: 0, json: true },
    BiasRule { prefix: "google/gemini-", kind: BiasKind::Keyterms, cap: google::MAX_VOCAB, json: false },
    BiasRule { prefix: "microsoft/mai-transcribe-2.5", kind: BiasKind::Keyterms, cap: google::MAX_VOCAB, json: false },
    BiasRule { prefix: "microsoft/", kind: BiasKind::AzurePhraseList, cap: 400, json: false },
    BiasRule { prefix: "mistralai/", kind: BiasKind::MistralContextBias, cap: 400, json: false },
];
static NO_BIAS: BiasRule = BiasRule { prefix: "", kind: BiasKind::None, cap: 0, json: false };
fn bias_rule(model: &str) -> &'static BiasRule {
    BIAS_RULES.iter().find(|r| model.starts_with(r.prefix)).unwrap_or(&NO_BIAS)
}
impl Asr {
    pub fn new(cfg: Config, state: &Path) -> Arc<Asr> {
        let dir = state.join("asr");
        let _ = std::fs::create_dir_all(&dir);
        Arc::new(Asr { cfg, dir, dict: Mutex::new(None), repos: Mutex::default(), sent: Mutex::default() })
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn google_key(&self) -> Option<String> {
        let key = std::fs::read_to_string(self.cfg.google_key_file.as_ref()?).ok()?;
        let key = key.trim();
        (!key.is_empty()).then(|| key.to_string())
    }
    pub fn google_enabled(&self) -> bool {
        self.google_key().is_some()
    }
    pub fn openrouter_enabled(&self) -> bool {
        std::fs::read_to_string(&self.cfg.key_file).is_ok_and(|k| !k.trim().is_empty())
    }
    pub fn voice_note(&self) -> bool {
        self.cfg.mode == "voice_note"
    }
    pub fn enabled(&self) -> bool {
        self.google_enabled() || self.openrouter_enabled()
    }
    fn live_config(
        &self,
        ctx: &Context,
        languages: &[String],
        api_key: String,
        terms: Vec<String>,
    ) -> google::LiveConfig {
        let l = ctx.language.as_deref().unwrap_or(&self.cfg.language);
        let langs = if languages.is_empty() {
            if l.is_empty() || l == "auto" { vec![] } else { vec![l.to_string()] }
        } else {
            languages.to_vec()
        };
        google::LiveConfig {
            url: self.cfg.google_url.clone(),
            model: self.google_model().to_string(),
            api_key,
            languages: langs,
            terms,
        }
    }
    pub async fn live_session(
        &self,
        ctx: &Context,
        languages: &[String],
    ) -> Result<(google::LiveSession, Vec<String>, Tagged), String> {
        let api_key = self.google_key().ok_or_else(|| "no Google API key ([asr] google_key_file)".to_string())?;
        let (list, _) = self.list(ctx);
        let terms: Vec<String> = list.iter().map(|(w, _)| w.clone()).collect();
        let session = google::LiveSession::connect(&self.live_config(ctx, languages, api_key, terms.clone())).await?;
        Ok((session, terms, list))
    }
    fn dict(&self) -> Arc<Dict> {
        let mut g = self.dict.lock().unwrap();
        let d = g.as_ref().map(|(d, _)| d.clone()).unwrap_or_else(|| Arc::new(Dict::load(&self.dir)));
        *g = Some((d.clone(), Instant::now()));
        d
    }
    pub fn evict_idle(&self) {
        let mut g = self.dict.lock().unwrap();
        if g.as_ref().is_some_and(|(_, at)| at.elapsed() >= DICT_IDLE) {
            *g = None;
            *self.repos.lock().unwrap() = HashMap::new();
        }
    }
    pub fn list(&self, ctx: &Context) -> (Tagged, String) {
        let dict = self.dict();
        let s = &self.cfg.sources;
        let rare = |on: bool, texts: &[String]| if on && dict.ready() { vocab::rare(&dict, texts) } else { vec![] };
        let pins = vocab::read_lines(&self.dir.join("words.txt"));
        let mut chat = if s.chat { ctx.agent.clone() } else { vec![] };
        chat.extend(rare(s.chat, &ctx.chat));
        let names: Vec<String> =
            if s.names { ctx.names.iter().filter(|n| n.chars().count() >= 3).cloned().collect() } else { vec![] };
        let board = rare(s.board, &ctx.board);
        let mut here = vec![];
        if s.window
            && let Some(w) = &ctx.window
        {
            here.extend(rare(true, std::slice::from_ref(&w.title)));
            if !w.cwd.is_empty()
                && let Some(top) = vocab::repo_top(&w.cwd)
            {
                if let Some(n) = top.file_name() {
                    here.push(n.to_string_lossy().into_owned());
                }
                if dict.ready() {
                    here.extend(vocab::repo_words(&dict, &top, &mut self.repos.lock().unwrap()));
                }
            }
        }
        here.extend(rare(s.draft, std::slice::from_ref(&ctx.draft)));
        let auto = if s.auto { vocab::read_lines(&self.dir.join("words-auto.txt")) } else { vec![] };
        let list = vocab::merge(
            vec![("pin", pins), ("chat", chat), ("names", names), ("board", board), ("window", here), ("auto", auto)],
            &self.cfg.deny,
            self.cfg.vocab_max,
        );
        let about: Vec<&str> = ctx.agent.iter().map(String::as_str).take(2).collect();
        let who: Vec<&str> = ctx.names.iter().map(String::as_str).take(4).collect();
        let mut desc = String::from("Dictation to seimei");
        if !about.is_empty() {
            desc.push_str(&format!(" about {}", about.join(" in ")));
        }
        if !who.is_empty() {
            desc.push_str(&format!(" with agents {}", who.join(" and ")));
        }
        (list, desc.replace(',', " "))
    }
    pub fn google_model(&self) -> &str {
        if self.cfg.google_model.is_empty() { google::DEFAULT_MODEL } else { &self.cfg.google_model }
    }
    async fn post(
        &self,
        model: &str,
        audio: &str,
        words: Option<(&[String], &str)>,
        language: &str,
    ) -> Result<Value, String> {
        let key = std::fs::read_to_string(&self.cfg.key_file).map_err(|e| format!("key: {e}"))?;
        let body = request_body(&self.cfg, model, audio, words, language);
        let r = crate::util::http_client()
            .post(format!("{}/audio/transcriptions", self.cfg.url))
            .timeout(ASR_TIMEOUT)
            .bearer_auth(key.trim())
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("connection: {e}"))?;
        let status = r.status();
        let text = r.text().await.map_err(|e| format!("connection: {e}"))?;
        if !status.is_success() {
            return Err(format!("HTTP {}: {}", status.as_u16(), crate::util::cut(&text, 300)));
        }
        serde_json::from_str(&text).map_err(|e| format!("reply: {e}"))
    }
    pub async fn transcribe(&self, wav: &[u8], ctx: &Context) -> Result<Value, String> {
        let t0 = Instant::now();
        let secs = wav.len().saturating_sub(44) as f64 / 32000.0;
        let (list, desc) = self.list(ctx);
        let terms: Vec<String> = list.iter().map(|(w, _)| w.clone()).collect();
        let (mut errors, mut got): (Vec<String>, Got) = (vec![], None);
        if let Some(api_key) = self.google_key() {
            let model = self.google_model().to_string();
            match google::transcribe_wav(&self.live_config(ctx, &[], api_key, terms.clone()), wav).await {
                Ok(raw) => got = Some((model, raw, Value::Null, !terms.is_empty())),
                Err(e) => {
                    errors.push(format!("{model}: {e}"));
                    eprintln!("seimei: asr: google live failed: {e}");
                }
            }
        }
        if got.is_none() && self.openrouter_enabled() {
            let audio = base64::engine::general_purpose::STANDARD.encode(wav);
            'models: for model in [&self.cfg.model, &self.cfg.fallback] {
                if model.is_empty() {
                    continue;
                }
                let tries: Vec<Option<(&[String], &str)>> =
                    if terms.is_empty() || bias_rule(model).kind == BiasKind::None {
                        vec![None]
                    } else {
                        vec![Some((&terms, &desc)), None]
                    };
                for w in tries {
                    match self.post(model, &audio, w, ctx.language.as_deref().unwrap_or(&self.cfg.language)).await {
                        Ok(v) => {
                            let raw = v["text"].as_str().unwrap_or("").trim().to_string();
                            got = Some((model.clone(), raw, v["usage"]["cost"].clone(), w.is_some()));
                            break 'models;
                        }
                        Err(e) => {
                            let refused = e.starts_with("HTTP 400");
                            errors.push(format!("{model}{}: {e}", if w.is_some() { " with the list" } else { "" }));
                            if w.is_some() && !refused {
                                break;
                            }
                        }
                    }
                }
            }
        }
        let Some((model, raw, cost, with_list)) = got else {
            return Err(if errors.is_empty() { "no ASR key configured".into() } else { errors.join("; ") });
        };
        let ms = t0.elapsed().as_millis() as u64;
        Ok(self.finalize_text(&raw, &terms, &list, &desc, ctx, &model, secs, ms, cost, with_list))
    }
    #[allow(clippy::too_many_arguments)]
    pub fn finalize_text(
        &self,
        raw: &str,
        terms: &[String],
        list: &Tagged,
        desc: &str,
        ctx: &Context,
        model: &str,
        secs: f64,
        ms: u64,
        cost: Value,
        with_list: bool,
    ) -> Value {
        let mut raw = raw.trim().to_string();
        if secs < 2.0 && JUNK.contains(&raw.to_lowercase().as_str()) {
            raw.clear();
        }
        let f = self.clean(&raw, terms);
        if ctx.client != "eval" && (!f.fixed.is_empty() || !f.suspects.is_empty()) {
            let mut found: Vec<String> = f.fixed.iter().map(|(a, b)| format!("{a} -> {b} (fixed)")).collect();
            found.extend(f.suspects.iter().cloned());
            self.miss(&raw, &found);
        }
        self.log_sent(json!({ "t": (crate::util::now() * 10.0).round() / 10.0, "client": ctx.client, "model": model, "terms": if with_list { json!(list.iter().map(|(w, s)| json!([w, s])).collect::<Vec<_>>()) } else { json!([]) }, "description": if with_list && model.starts_with("mistralai/") { json!(desc) } else { Value::Null }, "secs": (secs * 10.0).round() / 10.0, "ms": ms, "cost": cost, "fixed": f.fixed.len() }));
        json!({ "text": f.text, "raw": raw, "fixed": f.fixed, "model": model, "ms": ms, "cost": cost, "terms": terms.len() })
    }
    pub fn clean(&self, raw: &str, terms: &[String]) -> fix::Fixed {
        let fixed = fix::apply_fixes(raw, &fix::load_fixes(&self.dir.join("fixes")));
        let mut f = fix::fix(&self.dict(), &fixed, terms, &vocab::read_lines(&self.dir.join("words-auto.txt")));
        f.text = fix::capital(&f.text, terms);
        f
    }
    fn miss(&self, text: &str, found: &[String]) {
        let at = chrono::Local::now().format("%Y-%m-%d %H:%M");
        let line = format!("{at}\t{}\t{}", text.replace('\t', " "), found.join(", "));
        let _ = append_line(&self.dir.join("misses.log"), &line);
    }
    pub fn edited(&self, dictated: &str, sent: &str) {
        let after: std::collections::HashSet<String> = vocab::words(sent).iter().map(|w| w.to_lowercase()).collect();
        let gone = vocab::words(dictated).into_iter().any(|w| !after.contains(&w.to_lowercase()));
        if gone && dictated.trim() != sent.trim() {
            let found = format!("edited: {} => {}", dictated.trim().replace('\t', " "), sent.trim().replace('\t', " "));
            self.miss(dictated, &[found]);
        }
    }
    fn log_sent(&self, line: Value) {
        let _g = self.sent.lock().unwrap();
        let p = self.dir.join("sent.jsonl");
        if std::fs::metadata(&p).is_ok_and(|m| m.len() > SENT_MAX) {
            let _ = std::fs::rename(&p, self.dir.join("sent.jsonl.1"));
        }
        let _ = append_line(&p, &line.to_string());
    }
    pub async fn nightly(self: Arc<Self>) {
        loop {
            if self.enabled() {
                let mut fetched = false;
                for (name, url) in vocab::DICS {
                    let p = self.dir.join(name);
                    if p.exists() {
                        continue;
                    }
                    match crate::util::http_client().get(url).timeout(ASR_TIMEOUT).send().await {
                        Ok(r) if r.status().is_success() => {
                            if let Ok(b) = r.bytes().await {
                                let part = p.with_extension("part");
                                if std::fs::write(&part, &b).is_ok() && std::fs::rename(&part, &p).is_ok() {
                                    fetched = true;
                                }
                            }
                        }
                        _ => eprintln!("seimei: asr: could not fetch {url}; rare words wait for it"),
                    }
                }
                if fetched {
                    *self.dict.lock().unwrap() = None;
                    crate::util::trim_heap();
                }
                let auto = self.dir.join("words-auto.txt");
                let hours = |t: std::time::SystemTime| t.elapsed().map_or(f64::MAX, |d| d.as_secs_f64() / 3600.0);
                let age = std::fs::metadata(&auto).and_then(|m| m.modified()).map_or(f64::MAX, hours);
                let hour: u32 = chrono::Local::now().format("%H").to_string().parse().unwrap_or(12);
                if age > 30.0 || ((2..6).contains(&hour) && age > 20.0) {
                    let me = self.clone();
                    let _ = tokio::task::spawn_blocking(move || me.build_auto()).await;
                    crate::util::trim_heap();
                }
            }
            tokio::time::sleep(Duration::from_secs(1800)).await;
        }
    }
    fn build_auto(&self) {
        let dict = self.dict.lock().unwrap().as_ref().map(|(d, _)| d.clone());
        let dict = dict.unwrap_or_else(|| Arc::new(Dict::load(&self.dir)));
        if !dict.ready() {
            return;
        }
        let t0 = Instant::now();
        let (words, n) = vocab::build_auto(&dict, &home(), &self.cfg.roots);
        let p = self.dir.join("words-auto.txt");
        let part = p.with_extension("part");
        let at = chrono::Local::now().format("%Y-%m-%d %H:%M");
        let head =
            format!("# built by seimei from {n} messages and commands, {at}. Don't edit: pin words in words.txt\n");
        let body = head + &words.iter().map(|w| format!("{w}\n")).collect::<String>();
        let _ = std::fs::write(&part, body).is_ok().then(|| std::fs::rename(&part, &p));
        eprintln!(
            "seimei: asr: auto list, {} words from {n} messages and commands in {:.1} s",
            words.len(),
            t0.elapsed().as_secs_f64()
        );
    }
}
fn request_body(cfg: &Config, model: &str, audio: &str, words: Option<(&[String], &str)>, language: &str) -> Value {
    let rule = bias_rule(model);
    let mut body = json!({"model": model, "language": language, "input_audio": {"data": audio, "format": "wav"}});
    if rule.json {
        body["response_format"] = json!("json");
    }
    let mut provider = serde_json::Map::new();
    if let Some((w, desc)) = words
        && rule.kind != BiasKind::None
    {
        let cap: Vec<&str> = w.iter().map(String::as_str).take(rule.cap).collect();
        match rule.kind {
            BiasKind::Keyterms => body["keyterms"] = json!(cap),
            BiasKind::AzurePhraseList => {
                provider.insert("options".into(), json!({"azure": {"phraseList": {"phrases": cap}}}));
            }
            BiasKind::MistralContextBias => {
                let bias = std::iter::once(desc).chain(cap).collect::<Vec<_>>().join(",");
                let opts: serde_json::Map<String, Value> = ["mistral", "mistral/zdr", "mistral/us", "mistral/eu"]
                    .iter()
                    .map(|t| (t.to_string(), json!({"context_bias": bias})))
                    .collect();
                provider.insert("options".into(), Value::Object(opts));
            }
            BiasKind::None => {}
        }
    }
    if cfg.zdr {
        provider.insert("zdr".into(), json!(true));
    }
    if !provider.is_empty() {
        body["provider"] = Value::Object(provider);
    }
    body
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("seimei-asr-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(p.join("asr")).unwrap();
        p
    }
    #[test]
    fn config_parses() {
        for (src, mode, vocab, url) in [
            (
                "mode = \"voice_note\"\nvocab_max = 5000\nurl = \"http://x/\"\ngoogle_key_file = \" \"\n",
                "voice_note",
                google::MAX_VOCAB,
                "http://x",
            ),
            ("vocab_max = -5\n", "transcribe", 0, "https://openrouter.ai/api/v1"),
        ] {
            let tbl: toml::Table = src.parse().unwrap();
            let c = Config::from_toml(Some(&toml::Value::Table(tbl)));
            assert_eq!((c.mode.as_str(), c.vocab_max, c.url.as_str()), (mode, vocab, url));
            assert!(c.google_key_file.is_none());
        }
    }
    #[test]
    fn vocab_and_list_rank() {
        let d = tmp("list");
        let mut en = String::from("the\non\nholds\nask\nabout\n");
        for i in 0..1100 {
            en.push_str(&format!("filler{i}\n"));
        }
        std::fs::write(d.join("asr/en-20k.txt"), en).unwrap();
        std::fs::write(d.join("asr/words.txt"), "seimei\n# a comment\nMod+H\n").unwrap();
        std::fs::write(d.join("asr/words-auto.txt"), "# header\nloom\nrebus\n").unwrap();
        let mut cfg = Config::from_toml(None);
        cfg.deny = vec!["acme*".into()];
        let asr = Asr::new(cfg, &d);
        let ctx = Context {
            chat: vec!["ask acmecorp about kiro".into(), "the shikigami on rebus holds zqx2048".into()],
            agent: vec!["dev".into(), "seimei".into()],
            names: vec!["demo_mockups".into()],
            board: vec!["seimei usage: rate-limits log".into()],
            ..Default::default()
        };
        let (list, desc) = asr.list(&ctx);
        let words: Vec<&str> = list.iter().map(|(w, _)| w.as_str()).collect();
        assert_eq!(&words[..3], ["seimei", "Mod+H", "dev"]);
        assert!(words.contains(&"shikigami") && words.contains(&"kiro") && words.contains(&"demo_mockups"));
        assert!(!words.iter().any(|w| w.starts_with("acme")));
        assert_eq!(list.iter().find(|(w, _)| w == "rebus").unwrap().1, "chat");
        assert_eq!(list.iter().find(|(w, _)| w == "loom").unwrap().1, "auto");
        assert!(!desc.contains(','));
        assert_eq!(vocab::words("use llama.cpp, Mod+H and zqx2048"), ["use", "llama.cpp", "Mod+H", "and", "zqx2048"]);
        assert_eq!(vocab::words("snake_case x.y_z"), ["snake", "x.y"]);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn bias_rules_build_bodies() {
        let cfg = Config::from_toml(None);
        let terms = vec!["seimei".to_string(), "niri".to_string()];
        for (model, keyterms, azure, mistral, json_fmt) in [
            ("google/gemini-3.5-transcribe", true, false, false, false),
            ("microsoft/mai-transcribe-2.5", true, false, false, false),
            ("microsoft/mai-transcribe-2", false, true, false, false),
            ("mistralai/voxtral-mini-transcribe-3-0", false, false, true, false),
            ("google/chirp-3", false, false, false, true),
        ] {
            let b = request_body(&cfg, model, "AAAA", Some((&terms, "about x")), "en");
            assert_eq!(b.get("keyterms").is_some(), keyterms, "{model}: {b}");
            assert_eq!(b["provider"]["options"]["azure"].is_object(), azure, "{model}: {b}");
            assert_eq!(b["provider"]["options"]["mistral"].is_object(), mistral, "{model}: {b}");
            assert_eq!(b["response_format"] == "json", json_fmt, "{model}: {b}");
            if mistral {
                assert_eq!(b["provider"]["options"]["mistral"]["context_bias"], "about x,seimei,niri");
            }
        }
        let mut z = cfg;
        z.zdr = true;
        assert_eq!(request_body(&z, "google/chirp-3", "AAAA", None, "en")["provider"]["zdr"], true);
    }
    #[test]
    fn asr_fixes() {
        let d = tmp("fix");
        let mut w = String::from("bus\nme\nthe\non\nstill\nholds\ncheck\nbuild\nwhether\nis\nback\nand\nlow\nmany\n");
        for i in 0..1100 {
            w.push_str(&format!("filler{i}\n"));
        }
        std::fs::write(d.join("asr/en-20k.txt"), w).unwrap();
        let dict = vocab::Dict::load(&d.join("asr"));
        let terms = ["rebus", "shikigami", "zqx2048", "kiro", "xbuild", "seimei"].map(String::from).to_vec();
        for (input, want) in [
            (
                "Check whether the shi ki ga me on Re bus still holds ZEQX2048.",
                "Check whether the shikigami on rebus still holds zqx2048.",
            ),
            ("riBus is back", "rebus is back"),
            ("etcetera, SWMO", "etcetera, SWMO"),
            ("Kero and many", "Kiro and many"),
            ("on Kero. Kero and the Kero", "on kiro. Kiro and the kiro"),
            ("build the rebus", "build the rebus"),
        ] {
            assert_eq!(fix::fix(&dict, input, &terms, &[]).text, want, "{input}");
        }
        assert_eq!(
            fix::fix(&dict, "Ask the shiki ga me to check", &terms, &["shiki".into()]).text,
            "Ask the shikigami to check"
        );
        let mut with_shiki = terms.clone();
        with_shiki.push("shiki".into());
        assert_eq!(
            fix::fix(&dict, "Ask the shiki ga me to check", &with_shiki, &[]).text,
            "Ask the shikigami to check"
        );
        assert_eq!(fix::capital("kiro crashed again, so kiro", &terms), "Kiro crashed again, so kiro");
        assert_eq!(fix::capital("the kiro", &terms), "the kiro");
        let fixes = d.join("asr/fixes");
        std::fs::write(&fixes, "# comment\nMod plus H -> Mod+H\nplus -> +\n").unwrap();
        assert_eq!(
            fix::apply_fixes("press mod plus h now, surplus", &fix::load_fixes(&fixes)),
            "press Mod+H now, surplus"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}

//! Dictation (docs/asr.md): audio in, text out.
//! Per request seimei builds the word list the recognizer is biased with, from what it knows (pins, the open chat, running agents, the board, the focused window, the nightly auto list), sends terms only, calls direct Google Gemini Live (`gemini-transcribe-live-1`) when configured or falls back to OpenRouter (MAI-Transcribe-2 with Azure's phraseList, voxtral-mini as the fallback), and puts the answer through the fixes table and a fixer that may only insert listed terms.
//! Every request's terms go to sent.jsonl.
//! Files live in `<state>/asr/`.

pub mod fix;
pub mod google;
pub mod vocab;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

use crate::paths::{expand, home};
use crate::util::append_line;
use vocab::{Dict, Tagged};

/// Short clips that come back as one of these were noise.
const JUNK: [&str; 9] = ["", "thank you.", "thank you", "thanks.", "thanks for watching.", "you", "you.", "bye.", "."];
const SENT_MAX: u64 = 10 << 20;

/// `[asr]` in config.toml.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Config {
    /// "transcribe" (dictation to text) or "voice_note" (attach recorded WAV directly, zero ASR).
    pub mode: String,
    #[serde(skip)]
    pub key_file: PathBuf,
    /// OpenRouter's API, which voice calls' speech fallback uses too.
    pub url: String,
    pub model: String,
    pub fallback: String,
    /// Direct Google Gemini API key file (e.g. ~/.config/seimei/google.key); when set, Gemini Live streams first.
    #[serde(skip)]
    pub google_key_file: Option<PathBuf>,
    pub google_model: String,
    pub google_url: String,
    pub language: String,
    pub vocab_max: usize,
    /// Only providers that keep no data (OpenRouter's provider.zdr).
    pub zdr: bool,
    /// Words and `*` globs never sent.
    pub deny: Vec<String>,
    /// Folders scanned for git repository names when building the auto word list.
    #[serde(skip)]
    pub roots: Vec<PathBuf>,
    pub sources: Sources,
}

/// Which context the list may draw on. Pins always go.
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

impl Config {
    pub fn from_toml(t: Option<&toml::Value>) -> Config {
        #[derive(serde::Deserialize)]
        #[serde(default)]
        struct Raw {
            mode: String,
            key_file: String,
            url: String,
            model: String,
            fallback: String,
            google_key_file: String,
            google_model: String,
            google_url: String,
            language: String,
            vocab_max: i64,
            zdr: bool,
            deny: Vec<String>,
            roots: Vec<String>,
            sources: Sources,
        }
        impl Default for Raw {
            fn default() -> Self {
                Self {
                    mode: "transcribe".into(),
                    key_file: "~/.config/seimei/openrouter-key".into(),
                    url: "https://openrouter.ai/api/v1".into(),
                    model: "microsoft/mai-transcribe-2".into(),
                    fallback: "mistralai/voxtral-mini-transcribe-3-0".into(),
                    google_key_file: String::new(),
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
        let r: Raw = t.cloned().and_then(|v| v.try_into().ok()).unwrap_or_default();
        Config {
            mode: r.mode,
            key_file: expand(&r.key_file).into(),
            url: r.url.trim_end_matches('/').to_string(),
            model: r.model,
            fallback: r.fallback,
            google_key_file: (!r.google_key_file.trim().is_empty()).then(|| expand(&r.google_key_file).into()),
            google_model: r.google_model,
            google_url: r.google_url,
            language: r.language,
            vocab_max: r.vocab_max.clamp(0, google::MAX_VOCAB as i64) as usize,
            zdr: r.zdr,
            deny: r.deny,
            roots: r.roots.iter().map(|p| expand(p).into()).collect(),
            sources: r.sources,
        }
    }
}

/// The focused window on the server.
#[derive(Clone, Debug, Default)]
pub struct Window {
    pub app_id: String,
    pub title: String,
    pub cwd: String,
}

/// What the request knows besides the audio: the client's hint, filled in by the server from its own state.
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// "phone", "web" or "dictate".
    pub client: String,
    /// The open chat's last messages, oldest first.
    pub chat: Vec<String>,
    /// The open chat's agent and project.
    pub agent: Vec<String>,
    /// Running shikigami and sessions, projects.
    pub names: Vec<String>,
    /// Titles of open board items.
    pub board: Vec<String>,
    pub window: Option<Window>,
    /// What is already in the composer.
    pub draft: String,
    /// The spoken language's hint, over `[asr] language`: a voice call sets it from the user's last turn.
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

impl Asr {
    pub fn new(cfg: Config, state: &Path) -> Arc<Asr> {
        let dir = state.join("asr");
        let _ = std::fs::create_dir_all(&dir);
        Arc::new(Asr { dict: Mutex::new(None), cfg, dir, repos: Mutex::default(), sent: Mutex::default() })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Reads the Google Gemini API key if `[asr] google_key_file` is configured and non-empty.
    pub fn google_key(&self) -> Option<String> {
        let path = self.cfg.google_key_file.as_ref()?;
        let key = std::fs::read_to_string(path).ok()?;
        let trimmed = key.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }

    pub fn google_enabled(&self) -> bool {
        self.google_key().is_some()
    }

    pub fn openrouter_enabled(&self) -> bool {
        std::fs::read_to_string(&self.cfg.key_file).is_ok_and(|k| !k.trim().is_empty())
    }

    /// Whether the composer mic records native voice notes instead of transcribing to text.
    pub fn voice_note(&self) -> bool {
        self.cfg.mode == "voice_note"
    }

    /// A key to transcribe with (Google or OpenRouter): without one there is no dictation (and the clients show no mic).
    pub fn enabled(&self) -> bool {
        self.google_enabled() || self.openrouter_enabled()
    }

    /// Opens a live streaming Gemini transcription session biased with this request's ranked vocabulary.
    pub async fn live_session(
        &self,
        ctx: &Context,
        languages: &[String],
    ) -> Result<(google::LiveSession, Vec<String>, Tagged), String> {
        let api_key = self.google_key().ok_or_else(|| "no Google API key ([asr] google_key_file)".to_string())?;
        let (list, _) = self.list(ctx);
        let terms: Vec<String> = list.iter().map(|(w, _)| w.clone()).collect();
        let langs = if languages.is_empty() {
            let l = ctx.language.as_deref().unwrap_or(&self.cfg.language);
            if l.is_empty() || l == "auto" { vec![] } else { vec![l.to_string()] }
        } else {
            languages.to_vec()
        };
        let cfg = google::LiveConfig {
            url: self.cfg.google_url.clone(),
            model: if self.cfg.google_model.is_empty() {
                google::DEFAULT_MODEL.into()
            } else {
                self.cfg.google_model.clone()
            },
            api_key,
            languages: langs,
            terms: terms.clone(),
        };
        let session = google::LiveSession::connect(&cfg).await?;
        Ok((session, terms, list))
    }

    /// Loads the dictionary on demand so idle boots do not hold ~70k word strings in RAM.
    fn dict(&self) -> Arc<Dict> {
        let mut g = self.dict.lock().unwrap();
        if let Some((d, at)) = g.as_mut() {
            *at = Instant::now();
            return d.clone();
        }
        let d = Arc::new(Dict::load(&self.dir));
        *g = Some((d.clone(), Instant::now()));
        d
    }

    /// Drops the cached dictionary and repo identifier cache after DICT_IDLE without dictation; next use reloads from disk.
    pub fn evict_idle(&self) {
        let mut g = self.dict.lock().unwrap();
        if g.as_ref().is_some_and(|(_, at)| at.elapsed() >= DICT_IDLE) {
            *g = None;
            let mut repos = self.repos.lock().unwrap();
            repos.clear();
            repos.shrink_to_fit();
        }
    }

    /// The list for this request, ranked and capped, each term with its source; and voxtral's one-line description.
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
        // No commas: voxtral reads the bias as one comma-joined string.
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

    /// OpenRouter model bias rules: prefix -> (bias kind, max terms, json response format).
    fn bias_rule(model: &str) -> (u8, usize, bool) {
        // 0 = none, 1 = keyterms, 2 = azure phraseList, 3 = mistral context_bias
        const RULES: &[(&str, u8, usize, bool)] = &[
            ("google/chirp", 0, 0, true),
            ("google/gemini-", 1, google::MAX_VOCAB, false),
            ("microsoft/mai-transcribe-2.5", 1, google::MAX_VOCAB, false),
            ("microsoft/", 2, 400, false),
            ("mistralai/", 3, 400, false),
        ];
        RULES.iter().find(|(p, ..)| model.starts_with(p)).map(|&(_, k, c, j)| (k, c, j)).unwrap_or((0, 0, false))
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
        let (bias_kind, cap_n, json_fmt) = Self::bias_rule(model);
        let mut body = json!({"model": model, "language": language, "input_audio": {"data": audio, "format": "wav"}});
        if json_fmt {
            body["response_format"] = json!("json");
        }
        let mut provider = serde_json::Map::new();
        if let Some((w, desc)) = words
            && bias_kind != 0
        {
            let cap: Vec<&str> = w.iter().map(String::as_str).take(cap_n).collect();
            match bias_kind {
                1 => {
                    body["keyterms"] = json!(cap);
                }
                2 => {
                    provider.insert("options".into(), json!({"azure": {"phraseList": {"phrases": cap}}}));
                }
                3 => {
                    let bias = std::iter::once(desc).chain(cap).collect::<Vec<_>>().join(",");
                    let opts: serde_json::Map<String, Value> = ["mistral", "mistral/zdr", "mistral/us", "mistral/eu"]
                        .iter()
                        .map(|t| (t.to_string(), json!({"context_bias": bias})))
                        .collect();
                    provider.insert("options".into(), Value::Object(opts));
                }
                _ => {}
            }
        }
        if self.cfg.zdr {
            provider.insert("zdr".into(), json!(true));
        }
        if !provider.is_empty() {
            body["provider"] = Value::Object(provider);
        }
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

    /// Transcribe a 16 kHz mono s16 WAV. Tries direct Google Gemini Live when configured, falling back to OpenRouter.
    /// The reply: {text, raw, fixed, model, ms, cost, terms}.
    pub async fn transcribe(&self, wav: &[u8], ctx: &Context) -> Result<Value, String> {
        let t0 = Instant::now();
        let secs = wav.len().saturating_sub(44) as f64 / 32000.0;
        let (list, desc) = self.list(ctx);
        let terms: Vec<String> = list.iter().map(|(w, _)| w.clone()).collect();
        let mut errors = vec![];
        let mut got: Option<(String, String, Value, bool)> = None;

        if let Some(api_key) = self.google_key() {
            let model = self.google_model().to_string();
            let lang = ctx.language.as_deref().unwrap_or(&self.cfg.language);
            let languages = if lang.is_empty() || lang == "auto" { vec![] } else { vec![lang.to_string()] };
            let cfg = google::LiveConfig {
                url: self.cfg.google_url.clone(),
                model: model.clone(),
                api_key,
                languages,
                terms: terms.clone(),
            };
            match google::transcribe_wav(&cfg, wav).await {
                Ok(raw) => {
                    got = Some((model, raw, Value::Null, !terms.is_empty()));
                }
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
                let tries: Vec<Option<(&[String], &str)>> = if terms.is_empty() || Self::bias_rule(model).0 == 0 {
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
                            // A list the provider refuses: once more without it; anything else: the next model.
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

    /// Runs a raw transcript through noise filtering, the fixes table and constrained fixer, logs misses and sent terms.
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
        // The eval's clips are not misses.
        if ctx.client != "eval" && (!f.fixed.is_empty() || !f.suspects.is_empty()) {
            let mut found: Vec<String> = f.fixed.iter().map(|(a, b)| format!("{a} -> {b} (fixed)")).collect();
            found.extend(f.suspects.iter().cloned());
            self.miss(&raw, &found);
        }
        self.log_sent(json!({
            "t": (crate::util::now() * 10.0).round() / 10.0,
            "client": ctx.client,
            "model": model,
            "terms": if with_list { json!(list.iter().map(|(w, s)| json!([w, s])).collect::<Vec<_>>()) } else { json!([]) },
            "description": if with_list && model.starts_with("mistralai/") { json!(desc) } else { Value::Null },
            "secs": (secs * 10.0).round() / 10.0,
            "ms": ms,
            "cost": cost,
            "fixed": f.fixed.len(),
        }));
        json!({
            "text": f.text,
            "raw": raw,
            "fixed": f.fixed,
            "model": model,
            "ms": ms,
            "cost": cost,
            "terms": terms.len(),
        })
    }

    /// After the model: the fixes table, then the fixer with this request's terms.
    pub fn clean(&self, raw: &str, terms: &[String]) -> fix::Fixed {
        let fixed = fix::apply_fixes(raw, &fix::load_fixes(&self.dir.join("fixes")));
        let auto = vocab::read_lines(&self.dir.join("words-auto.txt"));
        let mut f = fix::fix(&self.dict(), &fixed, terms, &auto);
        f.text = fix::capital(&f.text, terms);
        f
    }

    fn miss(&self, text: &str, found: &[String]) {
        let line = format!(
            "{}\t{}\t{}",
            chrono::Local::now().format("%Y-%m-%d %H:%M"),
            text.replace('\t', " "),
            found.join(", ")
        );
        let _ = append_line(&self.dir.join("misses.log"), &line);
    }

    /// The text as dictated and as sent: the words the user changed are candidates for fixes (never applied alone).
    pub fn edited(&self, dictated: &str, sent: &str) {
        let before: Vec<&str> = vocab::words(dictated);
        let after: std::collections::HashSet<String> = vocab::words(sent).iter().map(|w| w.to_lowercase()).collect();
        let gone: Vec<&str> = before.into_iter().filter(|w| !after.contains(&w.to_lowercase())).collect();
        if !gone.is_empty() && dictated.trim() != sent.trim() {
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

    /// Fetch missing dictionaries, then rebuild the auto list between 2 and 6 at night, or once it is 30 h old.
    /// Waits while dictation has no API key so unused installs never initialize TLS or load dictionaries at boot.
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
                let age = std::fs::metadata(&auto)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .map_or(f64::MAX, |d| d.as_secs_f64() / 3600.0);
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
        let dict = {
            let g = self.dict.lock().unwrap();
            g.as_ref().map(|(d, _)| d.clone())
        };
        let dict = dict.unwrap_or_else(|| Arc::new(Dict::load(&self.dir)));
        if !dict.ready() {
            return;
        }
        let t0 = Instant::now();
        let (words, n) = vocab::build_auto(&dict, &home(), &self.cfg.roots);
        let p = self.dir.join("words-auto.txt");
        let part = p.with_extension("part");
        let head = format!(
            "# built by seimei from {n} messages and commands, {}. Don't edit: pin words in words.txt\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M")
        );
        if std::fs::write(&part, head + &words.iter().map(|w| format!("{w}\n")).collect::<String>()).is_ok() {
            let _ = std::fs::rename(&part, &p);
        }
        eprintln!(
            "seimei: asr: auto list, {} words from {n} messages and commands in {:.1} s",
            words.len(),
            t0.elapsed().as_secs_f64()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_ranks_sources_and_denies() {
        let state = std::env::temp_dir().join(format!("seimei-asr-{}", std::process::id()));
        let dir = state.join("asr");
        std::fs::create_dir_all(&dir).unwrap();
        let mut d = String::from("the\nshikigami\non\nholds\nask\nabout\n");
        for i in 0..1100 {
            d.push_str(&format!("filler{i}\n"));
        }
        std::fs::write(dir.join("en-20k.txt"), d.replace("shikigami\n", "")).unwrap();
        std::fs::write(dir.join("words.txt"), "seimei\n# a comment\nMod+H\n").unwrap();
        std::fs::write(dir.join("words-auto.txt"), "# header\nloom\nrebus\n").unwrap();
        let mut cfg = Config::from_toml(None);
        cfg.deny = vec!["acme*".into()];
        let asr = Asr::new(cfg, &state);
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
        let _ = std::fs::remove_dir_all(&state);
    }

    fn test_wav() -> Vec<u8> {
        let samples = vec![400i16; 3200];
        let data = (samples.len() * 2) as u32;
        let mut w = Vec::with_capacity(44 + data as usize);
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        w.extend_from_slice(&16_000u32.to_le_bytes());
        w.extend_from_slice(&32_000u32.to_le_bytes());
        w.extend_from_slice(b"\x02\0\x10\0data");
        w.extend_from_slice(&data.to_le_bytes());
        w.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        w
    }

    #[tokio::test]
    async fn openrouter_model_biasing_rules() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = std::env::temp_dir().join(format!("seimei-asr-or-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("asr")).unwrap();
        let key_path = dir.join("or.key");
        std::fs::write(&key_path, "sk-or-test\n").unwrap();
        std::fs::write(dir.join("asr/words.txt"), "seimei\nshikigami\n").unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            for _ in 0..3 {
                let Ok((mut s, _)) = listener.accept().await else { break };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut clen = None;
                let mut head_end = None;
                loop {
                    let n = s.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if head_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        head_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&buf[..pos]);
                        for line in head.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                clen = v.trim().parse::<usize>().ok();
                            }
                        }
                    }
                    if let (Some(he), Some(cl)) = (head_end, clen)
                        && buf.len() >= he + cl
                    {
                        let body: Value = serde_json::from_slice(&buf[he..he + cl]).unwrap_or_default();
                        seen2.lock().unwrap().push(body);
                        break;
                    }
                }
                let reply = r#"{"text":"check seimei"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let wav = test_wav();
        let ctx = Context { client: "test".into(), ..Default::default() };

        for (model, expect_keyterms, expect_json_fmt) in [
            ("google/gemini-3.5-transcribe", true, false),
            ("microsoft/mai-transcribe-2.5", true, false),
            ("google/chirp-3", false, true),
        ] {
            let mut cfg = Config::from_toml(None);
            cfg.key_file = key_path.clone();
            cfg.url = format!("http://127.0.0.1:{port}/api/v1");
            cfg.model = model.into();
            cfg.fallback = String::new();
            let asr = Asr::new(cfg, &dir);
            let res = asr.transcribe(&wav, &ctx).await.unwrap();
            assert_eq!(res["text"], "check seimei");
            let body = seen.lock().unwrap().last().unwrap().clone();
            if expect_keyterms {
                assert_eq!(body["keyterms"], json!(["seimei", "shikigami"]), "{model}: {body}");
                assert!(body.get("provider").is_none(), "{model} should not set provider options: {body}");
            } else {
                assert!(body.get("keyterms").is_none(), "{model} should not set keyterms: {body}");
                assert!(body.get("provider").is_none(), "{model} should not set provider options: {body}");
            }
            if expect_json_fmt {
                assert_eq!(body["response_format"], "json", "{model}: {body}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Side threads: small read-only chats for tangents, kept out of the dispatcher's context.

use super::*;

pub const THREAD_TOOLS: [&str; 5] = ["WebSearch", "WebFetch", "Read", "Grep", "Glob"];
pub const THREAD_AUTO: f64 = 24.0 * 3600.0;
const TRANSCRIPT_MAX: usize = 20_000;
const PROMPT: &str = include_str!("thread.txt");
const SUMMARY: &str = "[seimei] The user sends this thread to seimei's main chat now. Write a short summary of the whole \
                       thread for seimei: what was asked, what you found, and the answer, in a few sentences. Reply \
                       with the summary only.";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Thread {
    pub quote: Option<Quote>,
    pub by: String,
    pub named: bool,
    pub seen: i64,
    pub sent: u32,
    pub shikigami: Option<String>,
    pub seimei_asked: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Quote {
    pub id: i64,
    pub text: String,
}

#[derive(Default)]
pub struct NewThread {
    pub text: String,
    pub shown: Option<String>,
    pub files: Vec<Value>,
    pub quote: Option<Quote>,
    pub by_seimei: bool,
}

#[derive(Serialize)]
struct ThreadRow<'a> {
    id: &'a str,
    name: &'a str,
    state: &'a str,
    model: &'a str,
    harness: &'a str,
    created: f64,
    updated: f64,
    last: &'a str,
    doing: &'a Value,
    unread: usize,
    sent: u32,
    shikigami: Option<&'a str>,
    by: &'a str,
    quote: Option<&'a Quote>,
    archived: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<Value>,
}

pub fn prompt(about: &str) -> String {
    PROMPT.replace("{about}", about).replace("{today}", &crate::util::local_time(now(), "%A %Y-%m-%d"))
}

pub fn thread_name(text: &str) -> String {
    let line = first_line(text, 400);
    if line.is_empty() {
        return "side thread".into();
    }
    if line.chars().count() <= 40 {
        return line;
    }
    let head = chars(&line, 40);
    format!("{}…", head.rsplit_once(' ').map_or(head.as_str(), |(a, _)| a).trim_end_matches([',', ';', ':', '-']))
}

pub fn split_title(text: &str) -> (Option<String>, String) {
    let trimmed = text.trim_start();
    let (line, rest) = trimmed.split_once('\n').unwrap_or((trimmed, ""));
    let bare = line.trim().trim_start_matches(['*', '#', '_', ' ']);
    if !bare.to_lowercase().starts_with("title:") {
        return (None, text.into());
    }
    let title =
        Some(chars(bare[6..].trim().trim_matches(['*', '_', '`', '"', '\'', ' ']), 60)).filter(|t| !t.is_empty());
    (title, rest.trim_start_matches('\n').into())
}

impl Worker {
    pub(super) fn titled(&self, text: &str) -> String {
        if !self.is_thread() {
            return text.into();
        }
        let (title, rest) = split_title(text);
        let Some(title) = title else { return rest };
        if self.edit(|r| {
            let t = r.thread.as_mut().expect("a thread");
            if t.named {
                return false;
            }
            t.named = true;
            r.name = title;
            true
        }) {
            self.pool().changed_threads();
        }
        rest
    }
}

impl Session {
    pub(super) fn thread_finish(&mut self, text: String, error: Option<String>, stopped: bool) {
        self.turn_text = false;
        let failed = error.is_some();
        if let Some(why) = error
            && !stopped
        {
            self.w.add(json!({"type": "system", "level": "error", "text": format!("Turn failed: {why}")}));
        }
        let answered = !failed && !stopped && !text.is_empty();
        self.w.set("idle", |r| {
            if answered {
                r.summary = first_line(&text, 160);
            }
        });
        if answered {
            self.pool.thread_answered(&self.w, &text);
        }
        self.go_idle();
    }

    pub(super) async fn quiet_turn(&mut self, text: &str, done: oneshot::Sender<Result<String, String>>) {
        if self.aside.is_some() || ACTIVE.contains(&self.w.state().as_str()) {
            let _ = done.send(Err("it is answering now".into()));
            return;
        }
        self.idle = None;
        let styled = crate::style::with(text, &crate::style::text(self.pool.state()));
        match self.write_prompt(&styled).await {
            Ok(()) => {
                (self.stopping, self.stop_due, self.turn) = (false, None, true);
                self.last_text.clear();
                self.message.clear();
                self.aside = Some(done);
            }
            Err(e) => {
                let _ = done.send(Err(e));
                self.go_idle();
            }
        }
    }
}

impl Pool {
    pub fn threads(&self) -> Vec<Arc<Worker>> {
        let mut ts: Vec<_> =
            self.threads.lock().unwrap().iter().map(|w| (w.with_rec(|r| r.created), w.clone())).collect();
        ts.sort_by(|a, b| b.0.total_cmp(&a.0));
        ts.into_iter().map(|(_, w)| w).collect()
    }

    pub fn thread(&self, key: &str) -> Option<Arc<Worker>> {
        let (key, ts) = (key.trim(), self.threads());
        ts.iter().find(|w| w.id == key).or_else(|| ts.iter().find(|w| w.name().eq_ignore_ascii_case(key))).cloned()
    }

    pub fn thread_row(&self, w: &Worker) -> Value {
        w.with_rec(|r| self.thread_row_with(w, r, self.archive.thread(r), None))
    }

    fn thread_row_with(&self, w: &Worker, r: &Record, archived: bool, context: Option<Value>) -> Value {
        let t = r.thread.as_ref();
        let seen = t.map_or(0, |t| t.seen);
        let unread = if seen >= w.log.last_id() {
            0
        } else {
            w.log.after(seen).iter().filter(|e| e["type"] == "assistant").count()
        };
        let harness =
            r.harness.as_deref().map(crate::harness::canonical_id).filter(|h| !h.is_empty()).unwrap_or(harness::KIND);
        serde_json::to_value(ThreadRow {
            id: &r.id,
            name: &r.name,
            state: &r.state,
            model: &r.model,
            harness,
            created: r.created,
            updated: r.updated,
            last: &r.summary,
            doing: &r.doing,
            unread,
            sent: t.map_or(0, |t| t.sent),
            shikigami: t.and_then(|t| t.shikigami.as_deref()),
            by: t.map_or("", |t| t.by.as_str()),
            quote: t.and_then(|t| t.quote.as_ref()),
            archived,
            context,
        })
        .unwrap()
    }

    pub fn thread_listing(&self) -> Value {
        let (mut list, mut archived) = (vec![], 0);
        for w in self.threads() {
            w.with_rec(|r| {
                if self.archive.thread(r) {
                    archived += 1;
                } else {
                    list.push(self.thread_row_with(&w, r, false, Some(brief_of(r).context)));
                }
            });
        }
        json!({"type": "threads", "list": list, "archived": archived})
    }

    pub async fn start_thread(&self, t: NewThread) -> Result<Arc<Worker>, String> {
        if t.text.trim().is_empty() {
            return Err("a thread starts with a message".into());
        }
        let (at, harness, reg) = (now(), self.thread_harness().map(String::from), self.registry());
        let model = match harness.as_deref().and_then(|h| reg.get(h)) {
            Some(e) => e
                .resolve_model(self.thread_model.get().map(String::as_str))
                .unwrap_or_else(|_| e.resolve_model(None).unwrap_or_else(|_| e.id.clone())),
            None => crate::plan::get().work.clone(),
        };
        let rec = Record {
            id: hex(&random_bytes(4)),
            name: thread_name(t.shown.as_deref().unwrap_or(&t.text)),
            task: t.shown.clone().unwrap_or_else(|| t.text.clone()),
            cwd: home().display().to_string(),
            model,
            subagents: crate::plan::get().quick.clone(),
            session_id: uuid4(),
            state: "starting".into(),
            created: at,
            updated: at,
            harness,
            thread: Some(Thread {
                quote: t.quote.clone(),
                by: if t.by_seimei { "seimei".into() } else { String::new() },
                ..Thread::default()
            }),
            ..Record::default()
        };
        let log =
            EventLog::open(&self.state.join("threads").join(format!("{}.jsonl", rec.id))).map_err(|e| e.to_string())?;
        let w = Worker::new(rec, log, self.me.clone());
        self.threads.lock().unwrap().push(w.clone());
        self.changed_threads();
        let (mut extra, shown, mut text) =
            (Map::new(), t.shown.clone().unwrap_or_else(|| t.text.clone()), t.text.clone());
        if let Some(q) = &t.quote {
            extra.insert("quote".into(), json!(chars(&q.text, 120)));
            extra.insert("quote_id".into(), json!(q.id));
            text = format!("[About this message in seimei's chat: \"{}\"]\n{text}", chars(&q.text, 4000));
        }
        if let Err(e) = self.thread_say(&w, &text, Some(&shown), t.files, t.by_seimei, extra).await {
            w.add(json!({"type": "system", "level": "error", "text": format!("Couldn't start: {e}")}));
            w.set("idle", |_| {});
            return Err(e);
        }
        Ok(w)
    }

    pub async fn thread_say(
        &self,
        w: &Arc<Worker>,
        text: &str,
        shown: Option<&str>,
        files: Vec<Value>,
        by_seimei: bool,
        mut extra: Map<String, Value>,
    ) -> Result<(), String> {
        if let Some(s) = w.with_rec(|r| r.thread.as_ref().ok_or("not a side thread").map(|t| t.shikigami.clone()))? {
            return Err(format!(
                "it became the shikigami {}: message that instead",
                self.get(&s).map_or(s, |sw| sw.name())
            ));
        }
        let text = if by_seimei {
            extra.insert("from".into(), json!("seimei"));
            format!("[seimei] {text}")
        } else {
            text.into()
        };
        let shown = shown.map(String::from).or_else(|| by_seimei.then(|| text["[seimei] ".len()..].into()));
        w.edit(|r| r.thread.as_mut().expect("a thread").seimei_asked = by_seimei);
        w.send_with(&text, shown.as_deref(), files, extra).await?;
        if !by_seimei {
            self.thread_seen(w, w.log.last_id());
        }
        Ok(())
    }

    pub async fn thread_summary(&self, w: &Arc<Worker>) -> Result<String, String> {
        w.rpc(|done| Cmd::Quiet { text: SUMMARY.into(), done }).await.unwrap_or_else(|| Err("its session ended".into()))
    }

    fn thread_answered(&self, w: &Worker, text: &str) {
        let (name, asked) = w.with_rec(|r| (r.name.clone(), r.thread.as_ref().is_some_and(|t| t.seimei_asked)));
        if asked {
            w.edit(|r| r.thread.as_mut().expect("a thread").seimei_asked = false);
            self.notify(
                &format!("side thread \"{name}\" ({}) answered your message: {}", w.id, chars(text, 3000)),
                true,
                Some(&format!("thread:{}", w.id)),
            );
            self.thread_seen(w, w.log.last_id());
        } else if let Some(push) = self.push.get() {
            push.thread(&w.id, &name, text);
        }
    }

    pub fn thread_sent(&self, w: &Worker) {
        w.edit(|r| r.thread.as_mut().expect("a thread").sent += 1);
        w.add(json!({"type": "system", "text": format!("Sent to {}", self.brand())}));
        self.thread_seen(w, w.log.last_id());
    }

    pub fn thread_seen(&self, w: &Worker, last: i64) {
        if w.edit(|r| {
            let t = r.thread.as_mut().expect("a thread");
            let m = last > t.seen;
            t.seen = t.seen.max(last.min(w.log.last_id()));
            m
        }) {
            self.changed_threads();
        }
    }

    pub fn rename_thread(&self, w: &Worker, name: &str) -> Result<(), String> {
        let name = chars(name.trim(), 60);
        if name.is_empty() {
            return Err("Name is required.".into());
        }
        w.edit(|r| {
            r.name = name;
            r.thread.as_mut().expect("a thread").named = true;
        });
        self.changed_threads();
        Ok(())
    }

    pub fn set_thread_archived(&self, w: &Worker, on: bool) -> std::io::Result<()> {
        self.archive.set(&format!("t:{}", w.id), on)?;
        self.events.flash(self.thread_listing());
        Ok(())
    }

    pub fn last_cwd(&self) -> String {
        self.newest_first()
            .into_iter()
            .next()
            .map(|w| w.with_rec(|r| r.cwd.clone()))
            .unwrap_or_else(|| home().display().to_string())
    }

    pub async fn thread_to_shikigami(&self, w: &Arc<Worker>, mut s: Summon) -> Result<Arc<Worker>, String> {
        let (name, state, has_shiki) = w.with_rec(|r| {
            Ok::<_, String>((
                r.name.clone(),
                r.state.clone(),
                r.thread.as_ref().ok_or("not a side thread")?.shikigami.is_some(),
            ))
        })?;
        if has_shiki {
            return Err("it is a shikigami already".into());
        }
        if ACTIVE.contains(&state.as_str()) {
            return Err("it is answering now".into());
        }
        if s.task.trim().is_empty() {
            return Err("Task is required.".into());
        }
        s.task = format!(
            "{}\n\nThis task grew out of a side thread the user had with a read-only assistant, \"{name}\". The thread:\n\n{}",
            s.task.trim(),
            self.thread_transcript(w)
        );
        let sw = self.summon(s).await?;
        w.edit(|r| r.thread.as_mut().expect("a thread").shikigami = Some(sw.id.clone()));
        w.add(json!({"type": "system", "text": format!("Became the shikigami {}", sw.name()), "worker": sw.id}));
        self.changed_threads();
        self.notify(
            &format!("the user made side thread \"{name}\" ({}) the shikigami {} ({})", w.id, sw.name(), sw.id),
            false,
            None,
        );
        Ok(sw)
    }

    pub fn thread_transcript(&self, w: &Worker) -> String {
        let mut lines: Vec<String> = w
            .with_rec(|r| {
                r.thread
                    .as_ref()
                    .and_then(|t| t.quote.as_ref().map(|q| format!("[quoted from seimei's chat] {}", q.text)))
            })
            .into_iter()
            .collect();
        for ev in w.log.after(0) {
            let text = ev["text"].as_str().unwrap_or("");
            match ev["type"].as_str() {
                Some("user") => {
                    lines.push(format!("[{}] {text}", if ev["from"] == "seimei" { "seimei" } else { "user" }))
                }
                Some("assistant") => lines.push(format!("[thread] {text}")),
                Some("tool") => lines.push(format!("[tool] {} {}", as_text(&ev["name"]), as_text(&ev["summary"]))),
                _ => {}
            }
        }
        let (mut out, mut size) = (vec![], 0);
        for l in lines.iter().rev() {
            size += l.chars().count() + 1;
            if size > TRANSCRIPT_MAX {
                out.push("[... the start is left out]".into());
                break;
            }
            out.push(l.clone());
        }
        out.reverse();
        out.join("\n")
    }
}

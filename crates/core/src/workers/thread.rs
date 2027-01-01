//! Projects (workspace threads): focused sub-orchestrators with 0..N child shikigami.

use super::*;

pub const THREAD_TOOLS: [&str; 5] = ["WebSearch", "WebFetch", "Read", "Grep", "Glob"];
pub const THREAD_AUTO: f64 = 24.0 * 3600.0;
const TRANSCRIPT_MAX: usize = 20_000;
const FORK_MAX_MSGS: usize = 12;
const FORK_MAX_CHARS: usize = 6_000;
const ARCHIVE_SUMMARY_MAX: usize = 900;
const PROMPT: &str = include_str!("thread.txt");
const SUMMARY: &str = "[seimei] The user sends this project to seimei's main chat now. Write a short summary of the whole \
                       project for seimei: what was asked, what you found, and the answer, in a few sentences. Reply \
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forked_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork_context: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub fork_context_injected: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub archive_summary_sent: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Quote {
    pub id: i64,
    pub text: String,
}

#[derive(Default)]
pub struct NewThread {
    pub name: Option<String>,
    pub text: String,
    pub shown: Option<String>,
    pub files: Vec<Value>,
    pub quote: Option<Quote>,
    pub by_seimei: bool,
    pub from_pc: bool,
    pub cwd: Option<String>,
    pub fork_context: Option<String>,
    pub forked_from: Option<i64>,
    pub forked_count: Option<usize>,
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
    workers: Vec<Value>,
    worker_count: usize,
    active_workers: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    forked_from: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    forked_count: Option<usize>,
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
        if let Some(push) = self.pool.push.get() {
            push.end_turn(Some(&self.w.id));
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

    pub fn workspace_workers(&self, ws_id: &str) -> Vec<Arc<Worker>> {
        let legacy =
            self.thread(ws_id).and_then(|t| t.with_rec(|r| r.thread.as_ref().and_then(|x| x.shikigami.clone())));
        self.workspace_workers_for(ws_id, legacy.as_deref())
    }

    fn workspace_workers_for(&self, ws_id: &str, legacy: Option<&str>) -> Vec<Arc<Worker>> {
        let mut out: Vec<Arc<Worker>> = self
            .newest_first()
            .into_iter()
            .filter(|w| {
                w.with_rec(|r| {
                    r.state != "released" && (r.workspace_id.as_deref() == Some(ws_id) || legacy == Some(r.id.as_str()))
                })
            })
            .collect();
        out.sort_by(|a, b| b.with_rec(|r| r.updated).total_cmp(&a.with_rec(|r| r.updated)));
        out
    }

    pub fn thread_row(&self, w: &Worker) -> Value {
        let r = w.rec();
        self.thread_row_with(w, &r, self.archive.thread(&r), None)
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
        let children = self.workspace_workers_for(&r.id, t.and_then(|x| x.shikigami.as_deref()));
        let active_workers = children
            .iter()
            .filter(|cw| {
                let st = cw.state();
                ACTIVE.contains(&st.as_str()) || matches!(st.as_str(), "starting" | "queued")
            })
            .count();
        let workers: Vec<Value> = children
            .iter()
            .map(|cw| {
                cw.with_rec(|cr| {
                    let mut v = json!({
                        "id": cr.id,
                        "name": cr.name,
                        "state": cr.state,
                        "model": cr.model,
                        "summary": first_line(&cr.summary, 160),
                        "updated": cr.updated,
                    });
                    if let Some(c) = &cr.cohort {
                        v["cohort"] = json!(c);
                    }
                    if let Some(q) = &cr.question {
                        v["question"] = json!(q);
                    }
                    v
                })
            })
            .collect();
        let worker_count = workers.len();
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
            workers,
            worker_count,
            active_workers,
            forked_from: t.and_then(|t| t.forked_from),
            forked_count: t.and_then(|t| t.forked_count),
        })
        .unwrap()
    }

    pub fn thread_listing(&self) -> Value {
        let (mut list, mut archived) = (vec![], 0);
        for w in self.threads() {
            let r = w.rec();
            if self.archive.thread(&r) {
                archived += 1;
            } else {
                list.push(self.thread_row_with(&w, &r, false, Some(brief_of(&r).context)));
            }
        }
        json!({"type": "threads", "list": list, "archived": archived})
    }

    pub fn fork_context_snapshot(events: &EventLog, max_msgs: usize, max_chars: usize) -> (String, usize, Option<i64>) {
        let recent = events.before(None, 200);
        let mut items: Vec<(i64, String, String)> = vec![];
        for ev in recent.into_iter().rev() {
            if ev["lane"] == "t" {
                continue;
            }
            let kind = ev["type"].as_str().unwrap_or("");
            if !matches!(kind, "user" | "assistant") {
                continue;
            }
            if ev.get("command").is_some() {
                continue;
            }
            let txt = ev["text"].as_str().unwrap_or("").trim();
            if txt.is_empty() || txt.starts_with("/fork") {
                continue;
            }
            let id = ev["id"].as_i64().unwrap_or(0);
            items.push((id, kind.to_string(), chars(txt, 1200)));
            if items.len() >= max_msgs {
                break;
            }
        }
        items.reverse();
        let last_id = items.last().map(|(id, _, _)| *id);
        let mut lines = vec![];
        let mut used = 0usize;
        for (_, kind, txt) in items.iter().rev() {
            let line = format!("[{kind}] {txt}");
            let len = line.chars().count() + 1;
            if used + len > max_chars && !lines.is_empty() {
                break;
            }
            used += len;
            lines.push(line);
        }
        lines.reverse();
        let count = lines.len();
        (lines.join("\n"), count, last_id)
    }

    pub async fn fork_workspace(
        &self,
        title: Option<&str>,
        text: Option<&str>,
        events: &EventLog,
        limit: Option<usize>,
        by_seimei: bool,
    ) -> Result<Arc<Worker>, String> {
        let max_msgs = limit.unwrap_or(FORK_MAX_MSGS).clamp(1, 50);
        let (snap, count, last_id) = Self::fork_context_snapshot(events, max_msgs, FORK_MAX_CHARS);
        let clean_title = title.map(str::trim).filter(|s| !s.is_empty()).map(|s| chars(s, 60));
        let prompt = text.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("");
        let name = clean_title.clone().unwrap_or_else(|| {
            if !prompt.is_empty() {
                thread_name(prompt)
            } else if !snap.is_empty() {
                let first_user = snap.lines().rev().find_map(|l| l.strip_prefix("[user] ")).unwrap_or("forked project");
                thread_name(first_user)
            } else {
                "forked project".into()
            }
        });
        let fork_context = (!snap.is_empty()).then_some(snap);
        self.start_thread(NewThread {
            name: Some(name),
            text: prompt.into(),
            shown: (!prompt.is_empty()).then(|| prompt.into()),
            files: vec![],
            quote: None,
            by_seimei,
            fork_context,
            forked_from: last_id,
            forked_count: Some(count),
            ..NewThread::default()
        })
        .await
    }

    pub async fn start_thread(&self, t: NewThread) -> Result<Arc<Worker>, String> {
        let is_fork = t.forked_count.is_some() || t.fork_context.is_some();
        let has_name = t.name.as_deref().is_some_and(|s| !s.trim().is_empty());
        if t.text.trim().is_empty() && !is_fork && !has_name {
            return Err("Add a message to start a project.".into());
        }
        let (at, harness, reg) = (now(), self.thread_harness().map(String::from), self.registry());
        let model = match harness.as_deref().and_then(|h| reg.get(h)) {
            Some(e) => e
                .resolve_model(self.thread_model.get().map(String::as_str))
                .unwrap_or_else(|_| e.resolve_model(None).unwrap_or_else(|_| e.id.clone())),
            None => crate::plan::get().work.clone(),
        };
        let explicit_name = t.name.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| chars(s, 60));
        let named = explicit_name.is_some();
        let name = explicit_name.unwrap_or_else(|| thread_name(t.shown.as_deref().unwrap_or(&t.text)));
        let summary = if t.text.trim().is_empty() && is_fork {
            let n = t.forked_count.unwrap_or(0);
            if n > 0 { format!("Forked from main chat ({n} messages)") } else { "Forked from main chat".into() }
        } else {
            String::new()
        };
        let cwd = t
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::paths::expand)
            .unwrap_or_else(|| self.last_cwd());
        let rec = Record {
            id: hex(&random_bytes(4)),
            name,
            task: t.shown.clone().unwrap_or_else(|| t.text.clone()),
            cwd,
            model,
            subagents: crate::plan::get().quick.clone(),
            session_id: uuid4(),
            state: if t.text.trim().is_empty() { "idle" } else { "starting" }.into(),
            created: at,
            updated: at,
            summary,
            harness,
            thread: Some(Thread {
                quote: t.quote.clone(),
                by: if t.by_seimei { "seimei".into() } else { String::new() },
                named,
                forked_from: t.forked_from,
                forked_count: t.forked_count,
                fork_context: t.fork_context.clone(),
                ..Thread::default()
            }),
            ..Record::default()
        };
        let log =
            EventLog::open(&self.state.join("threads").join(format!("{}.jsonl", rec.id))).map_err(|e| e.to_string())?;
        let w = Worker::new(rec, log, self.me.clone());
        self.threads.lock().unwrap().push(w.clone());
        if is_fork {
            let n = t.forked_count.unwrap_or(0);
            let mut ev = json!({
                "type": "system",
                "kind": "fork",
                "text": if n > 0 {
                    format!("Forked from main chat ({n} recent messages).")
                } else {
                    "Forked from main chat.".into()
                },
                "forked_count": n,
            });
            if let Some(fid) = t.forked_from {
                ev["forked_from"] = json!(fid);
            }
            w.add(ev);
        }
        self.changed_threads();
        if t.text.trim().is_empty() {
            return Ok(w);
        }
        let (mut extra, shown, mut text) =
            (Map::new(), t.shown.clone().unwrap_or_else(|| t.text.clone()), t.text.clone());
        if let Some(q) = &t.quote {
            extra.insert("quote".into(), json!(chars(&q.text, 120)));
            extra.insert("quote_id".into(), json!(q.id));
            text = format!("[About this message in seimei's chat: \"{}\"]\n{text}", chars(&q.text, 4000));
        }
        if let Err(e) = self.thread_say_from(&w, &text, Some(&shown), t.files, t.by_seimei, extra, t.from_pc).await {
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
        extra: Map<String, Value>,
    ) -> Result<(), String> {
        self.thread_say_from(w, text, shown, files, by_seimei, extra, false).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn thread_say_from(
        &self,
        w: &Arc<Worker>,
        text: &str,
        shown: Option<&str>,
        files: Vec<Value>,
        by_seimei: bool,
        extra: Map<String, Value>,
        from_pc: bool,
    ) -> Result<(), String> {
        self.thread_say_with_prompt_from(w, text, None, shown, files, by_seimei, extra, from_pc).await
    }

    /// Sends a project thread message whose logged command text differs from the prompt delivered to its agent.
    #[allow(clippy::too_many_arguments)]
    pub async fn thread_say_with_prompt_from(
        &self,
        w: &Arc<Worker>,
        text: &str,
        prompt: Option<&str>,
        shown: Option<&str>,
        files: Vec<Value>,
        by_seimei: bool,
        mut extra: Map<String, Value>,
        from_pc: bool,
    ) -> Result<(), String> {
        let fork_ctx = w.with_rec(|r| {
            let t = r.thread.as_ref().ok_or("not a project")?;
            Ok::<_, String>((!t.fork_context_injected).then(|| t.fork_context.clone()).flatten())
        })?;
        let mut body = if let Some(prompt) = prompt {
            prompt.to_string()
        } else if by_seimei {
            extra.insert("from".into(), json!("seimei"));
            format!("[seimei] {text}")
        } else {
            text.into()
        };
        let shown = shown.map(String::from).or_else(|| by_seimei.then(|| body["[seimei] ".len()..].into()));
        if let Some(ctx) = &fork_ctx
            && !ctx.is_empty()
        {
            body = format!("[Forked context from main chat]\n{ctx}\n\n{body}");
        }
        w.edit(|r| {
            let t = r.thread.as_mut().expect("a thread");
            t.seimei_asked = by_seimei;
            if fork_ctx.is_some() {
                t.fork_context_injected = true;
            }
        });
        w.send_with(&body, shown.as_deref(), files, extra).await?;
        if let Some(push) = self.push.get() {
            push.begin_turn(Some(&w.id), from_pc && !by_seimei);
        }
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
        let _ = self.archive_workspace(w, on, false, None)?;
        Ok(())
    }

    pub fn build_archive_summary(&self, w: &Worker, custom: Option<&str>) -> Option<String> {
        let r = w.rec();
        let children = self.workspace_workers(&r.id);
        let custom_clean = custom.map(str::trim).filter(|s| !s.is_empty());
        let last_assistant = w
            .log
            .after(0)
            .into_iter()
            .rev()
            .find(|e| e["type"] == "assistant" && !as_text(&e["text"]).trim().is_empty())
            .map(|e| as_text(&e["text"]).trim().to_string());
        if custom_clean.is_none() && last_assistant.is_none() && children.is_empty() {
            return None;
        }
        let mut lines = vec![format!("Project \"{}\" ({}) archived.", r.name, r.id)];
        if let Some(c) = custom_clean {
            lines.push(chars(c, 500));
        } else if let Some(ans) = last_assistant {
            lines.push(chars(&ans, 400));
        } else if !r.summary.trim().is_empty() {
            lines.push(chars(r.summary.trim(), 300));
        }
        if !children.is_empty() {
            lines.push(format!("Shikigami ({}):", children.len()));
            for cw in children.iter().take(6) {
                let cr = cw.rec();
                let s = if !cr.summary.trim().is_empty() { first_line(&cr.summary, 120) } else { cr.state.clone() };
                lines.push(format!("- {} [{}]: {s}", cr.name, cr.state));
            }
            if children.len() > 6 {
                lines.push(format!("- (+{} more)", children.len() - 6));
            }
        }
        Some(chars(&lines.join("\n"), ARCHIVE_SUMMARY_MAX))
    }

    pub fn archive_workspace(
        &self,
        w: &Worker,
        on: bool,
        post_summary: bool,
        custom_summary: Option<&str>,
    ) -> std::io::Result<Option<String>> {
        self.archive.set(&format!("t:{}", w.id), on)?;
        let mut posted = None;
        if on && post_summary {
            let already = w.with_rec(|r| r.thread.as_ref().is_some_and(|t| t.archive_summary_sent));
            if !already && let Some(block) = self.build_archive_summary(w, custom_summary) {
                w.edit(|r| {
                    if let Some(t) = r.thread.as_mut() {
                        t.archive_summary_sent = true;
                    }
                });
                let _ = self.events.add(json!({
                    "type": "system",
                    "kind": "workspace_archive",
                    "lane": "c",
                    "workspace_id": w.id,
                    "workspace_name": w.name(),
                    "text": block,
                }));
                self.notify(&block, false, Some(&format!("ws_archive:{}", w.id)));
                posted = Some(block);
            }
        }
        self.changed_threads();
        Ok(posted)
    }

    pub(super) fn spawn_workspace_delivery(&self, ws_id: String, summary: String, wake: bool) {
        if !wake || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        if let Some(me) = self.me.upgrade() {
            tokio::spawn(async move {
                me.deliver_to_workspace(&ws_id, &summary).await;
            });
        }
    }

    pub(super) async fn deliver_to_workspace(&self, ws_id: &str, summary: &str) {
        let Some(ws) = self.thread(ws_id) else { return };
        if self.archive.thread(&ws.rec()) {
            return;
        }
        let mut extra = Map::new();
        extra.insert("from".into(), json!("workspace"));
        let prompt = format!("[workspace] {summary}");
        if let Some(push) = self.push.get() {
            push.begin_turn(Some(&ws.id), false);
        }
        if let Err(e) = ws.send_with(&prompt, Some(summary), vec![], extra).await {
            if let Some(push) = self.push.get() {
                push.end_turn(Some(&ws.id));
            }
            ws.add(json!({
                "type": "system",
                "level": "warn",
                "kind": "workspace_arrival",
                "text": format!("{summary}\n(Couldn't wake project session: {e})"),
            }));
        }
    }

    pub fn last_cwd(&self) -> String {
        self.newest_first()
            .into_iter()
            .next()
            .map(|w| w.with_rec(|r| r.cwd.clone()))
            .unwrap_or_else(|| home().display().to_string())
    }

    pub async fn thread_to_shikigami(&self, w: &Arc<Worker>, mut s: Summon) -> Result<Arc<Worker>, String> {
        let name = w.with_rec(|r| r.thread.as_ref().ok_or("not a project").map(|_| r.name.clone()))?;
        if s.task.trim().is_empty() {
            return Err("Enter a task.".into());
        }
        let transcript = self.thread_transcript(w);
        if !transcript.trim().is_empty() {
            s.task = format!(
                "{}\n\nThis task was spawned from project \"{name}\" ({}). Project context:\n\n{transcript}",
                s.task.trim(),
                w.id
            );
        }
        s.workspace_id = Some(w.id.clone());
        let sw = self.summon(s).await?;
        self.changed_threads();
        Ok(sw)
    }

    pub fn thread_transcript(&self, w: &Worker) -> String {
        let mut lines: Vec<String> = w.with_rec(|r| {
            let mut head = vec![];
            if let Some(t) = r.thread.as_ref() {
                if let Some(q) = &t.quote {
                    head.push(format!("[quoted from seimei's chat] {}", q.text));
                }
                if let Some(fc) = &t.fork_context
                    && !fc.is_empty()
                {
                    head.push(format!("[forked from main chat]\n{fc}"));
                }
            }
            head
        });
        for ev in w.log.after(0) {
            let text = ev["text"].as_str().unwrap_or("");
            match ev["type"].as_str() {
                Some("user") => {
                    let who = ev["from"].as_str().unwrap_or("user");
                    lines.push(format!("[{who}] {text}"));
                }
                Some("assistant") => lines.push(format!("[workspace] {text}")),
                Some("tool") => lines.push(format!("[tool] {} {}", as_text(&ev["name"]), as_text(&ev["summary"]))),
                Some("worker") => {
                    let ev_kind = ev["event"].as_str().unwrap_or("update");
                    let wn = ev["name"].as_str().or_else(|| ev["cohort"].as_str()).unwrap_or("worker");
                    lines.push(format!("[worker {wn} {ev_kind}] {text}"));
                }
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

//! Adopting a user session into a background shikigami and releasing it back to a terminal.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::approvals::Approvals;
use crate::procfs::{self, alive, children, cmdline_text as cmdline, comm, kill_pid as kill};
use crate::sessions;
use crate::terminal;
use crate::transcripts::brief;
use crate::util::{as_text, chars, now, read_json, save_json};
use crate::workers::{Adoption, Agent, Pool, Worker, harness};

const SHELLS: [&str; 5] = ["bash", "zsh", "fish", "sh", "dash"];
const WAIT_IDLE: f64 = 12.0 * 3600.0;
const SETTLE: u32 = 60;
const SHELL_NOTE: f64 = 600.0;

pub fn jobs(pid: i64) -> Vec<String> {
    children(pid)
        .into_iter()
        .map(cmdline)
        .filter(|c| !c.is_empty() && !harness::is_language_server(c))
        .map(|c| harness::job_command(&c))
        .collect()
}

fn descendants(pid: i64) -> Vec<(i64, String)> {
    let (mut out, mut seen, mut todo) = (vec![], HashSet::new(), vec![pid]);
    while let Some(p) = todo.pop() {
        for k in children(p) {
            if seen.insert(k) {
                out.push((k, cmdline(k)));
                todo.push(k);
            }
        }
    }
    out
}

async fn ends(pid: i64, tries: u32) -> bool {
    for _ in 0..tries {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    false
}

async fn end_left(kids: &[(i64, String)]) {
    let left: Vec<(i64, u64)> = kids
        .iter()
        .filter(|(p, c)| alive(*p) && cmdline(*p) == *c)
        .filter_map(|(p, _)| procfs::stat(*p).map(|s| (*p, s.start)))
        .collect();
    if !left.is_empty() {
        let _ = tokio::task::spawn_blocking(move || {
            procfs::terminate_tree(&left, Vec::new, Duration::from_secs(5), Duration::from_secs(5));
        })
        .await;
    }
}

fn find<'a>(rows: &'a [Value], key: &str) -> Option<&'a Value> {
    let (key, low) = (key.trim(), key.trim().to_lowercase());
    rows.iter()
        .find(|s| s["name"] == key)
        .or_else(|| rows.iter().find(|s| s["name"].as_str().is_some_and(|n| n.to_lowercase() == low)))
        .or_else(|| rows.iter().find(|s| as_text(&s["pid"]) == key))
        .or_else(|| rows.iter().find(|s| harness::background(s) && as_text(&s["job"]) == key))
}

fn idle(s: &Value) -> bool {
    s["status"] == "idle" && s["question"] != true
}

fn holder(s: &Value) -> i64 {
    s["holder"].as_i64().or_else(|| s["pid"].as_i64()).unwrap_or(0)
}

fn app(s: &Value) -> &'static str {
    sessions::source_for_kind(s["kind"].as_str().unwrap_or("")).map_or(harness::NAME, |src| src.app())
}

fn acp_model(h: &str, a: &Agent, wish: &str, own: &str) -> Result<String, String> {
    let known = |m: &str| a.models.is_empty() || a.models.iter().any(|x| x == m);
    if !wish.is_empty() {
        return if known(wish) {
            Ok(wish.into())
        } else {
            Err(format!("model for {h} is one of {}", a.models.join(", ")))
        };
    }
    if !own.is_empty() && known(own) {
        return Ok(own.into());
    }
    Ok(a.model.clone().or_else(|| a.models.first().cloned()).unwrap_or_else(|| h.to_string()))
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Wish {
    pub name: String,
    pub model: String,
    pub effort: String,
    pub context: String,
    pub close_window: bool,
    pub project: String,
    pub task_id: String,
}

pub struct Adopter {
    me: Weak<Adopter>,
    pool: Arc<Pool>,
    approvals: Arc<Approvals>,
    waiting: Mutex<HashMap<i64, (u64, tokio::task::AbortHandle)>>,
    waits: AtomicU64,
    state: PathBuf,
    saving: Mutex<()>,
}

impl Adopter {
    pub fn new(pool: Arc<Pool>, approvals: Arc<Approvals>, state: &Path) -> Arc<Adopter> {
        Arc::new_cyclic(|me| Adopter {
            me: me.clone(),
            pool,
            approvals,
            waiting: Mutex::default(),
            waits: AtomicU64::new(0),
            state: state.join("adopt-pending.json"),
            saving: Mutex::default(),
        })
    }

    fn me(&self) -> Arc<Adopter> {
        self.me.upgrade().expect("adopter lives as long as server")
    }

    fn edit_pending(&self, f: impl FnOnce(&mut Map<String, Value>) -> bool) {
        let _saving = self.saving.lock().unwrap();
        let mut pending = read_json(&self.state).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        if f(&mut pending) {
            save_json(&self.state, &pending);
        }
    }

    fn forget(&self, pid: i64) {
        self.edit_pending(|p| p.shift_remove(&pid.to_string()).is_some());
    }

    async fn rows(&self) -> Vec<Value> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || pool.user_sessions()).await.unwrap_or_default()
    }

    async fn now(&self, pid: i64) -> Option<Value> {
        self.rows().await.into_iter().find(|r| r["pid"] == json!(pid))
    }

    pub fn startup(&self) {
        let at = now();
        self.edit_pending(|pending| {
            pending.retain(|pid, p| {
                let Ok(pid) = pid.parse::<i64>() else { return false };
                let s = &p["s"];
                let mut rec = json!({"pid": holder(s)});
                if !s["proc_start"].is_null() && s["proc_start"] != "" && s["proc_start"] != 0 {
                    rec["procStart"] = s["proc_start"].clone();
                }
                if !sessions::alive(&rec) || at > p["until"].as_f64().unwrap_or(0.0) {
                    return false;
                }
                let wish = serde_json::from_value::<Wish>(p["args"].clone()).unwrap_or_default();
                self.wait(pid, s.clone(), wish, p["until"].as_f64().unwrap_or(0.0));
                true
            });
            true
        });
    }

    fn wait(&self, pid: i64, s: Value, wish: Wish, until: f64) {
        let n = self.waits.fetch_add(1, Ordering::SeqCst);
        let task = tokio::spawn(self.me().at_idle(n, s, wish, until));
        self.waiting.lock().unwrap().insert(pid, (n, task.abort_handle()));
    }

    pub async fn request(&self, key: &str, when: &str, wish: Wish) -> Result<String, String> {
        let rows = self.rows().await;
        let mut s = find(&rows, key).cloned();
        if s.is_none() {
            let (pool, k) = (self.pool.clone(), key.to_string());
            let hit = tokio::task::spawn_blocking(move || {
                pool.aliases.resolve(&k, &sessions::live(&pool.own_sessions())).map(|s| s.pid)
            })
            .await
            .ok()
            .flatten();
            s = hit.and_then(|pid| rows.iter().find(|r| r["pid"] == json!(pid)).cloned());
        }
        let Some(s) = s else { return Ok(format!("No session of the user's is named \"{key}\".")) };
        let (name, pid, proc) = (as_text(&s["name"]), s["pid"].as_i64().unwrap_or(0), holder(&s));
        let bg = harness::background(&s);
        let on = match self.pool.adopt_harness(&as_text(&s["kind"])) {
            Ok(on) => on,
            Err(e) => return Ok(format!("{name} stays as it is: {e}.")),
        };
        if on.is_none() && s["kind"] != "interactive" && !bg {
            return Ok(format!(
                "{name} is a {} session; only interactive and background ones can be adopted.",
                as_text(&s["kind"])
            ));
        }
        if let Some((h, a)) = &on
            && let Err(e) = acp_model(h, a, &wish.model, &as_text(&s["model"]))
        {
            return Ok(format!("Not adopted: {e}."));
        }
        let pending = self.waiting.lock().unwrap().contains_key(&pid);
        if pending && when != "now" {
            return Ok(format!(
                "{name} is already waiting to be adopted at its next idle; when=now adopts it now instead."
            ));
        }
        let held = tokio::task::spawn_blocking(move || jobs(proc)).await.unwrap_or_default();
        let moment = if when == "now" { "Now (interrupt if active)" } else { "When it next goes idle" };
        let ends = if bg {
            format!(
                "its background job ({}) is stopped with {}, which keeps the conversation,",
                as_text(&s["job"]),
                harness::STOP_CMD
            )
        } else {
            format!("its {} session ends", app(&s))
        };
        let under = on.as_ref().map(|(h, _)| format!(" ({})", crate::harness::label_for(h, None))).unwrap_or_default();
        let held_text = if held.is_empty() {
            "Background processes it started end with it. ".into()
        } else {
            format!(
                "Background jobs that end with it: {}. ",
                held.iter().take(5).map(|j| chars(j, 120)).collect::<Vec<_>>().join("; ")
            )
        };
        let window = if bg {
            String::new()
        } else {
            format!("The window is {}.", if wish.close_window { "closed" } else { "kept" })
        };
        let card = json!({
            "action": "command",
            "target": format!("adopt your session \"{name}\" as a shikigami{}", if pending { " now" } else { "" }),
            "detail": format!("{moment}: {ends} and the conversation goes on in the background as a shikigami{under}. {held_text}{window}")
        });
        let outcome = self.approvals.hold(card, "seimei", None).await;
        if outcome != "approved" {
            return Ok(format!(
                "The user {outcome} it; nothing changed{}",
                if pending { " (it still waits for its idle)." } else { "." }
            ));
        }
        if !wish.task_id.is_empty() && self.pool.board.lock().unwrap().find(&wish.task_id).is_none() {
            return Ok(format!("No task {} on the board; nothing asked.", wish.task_id));
        }
        if pending {
            if let Some((_, task)) = self.waiting.lock().unwrap().remove(&pid) {
                task.abort();
            }
            self.forget(pid);
        }
        if when == "now" || idle(&s) {
            return self.adopt(&s, when == "now", &wish).await;
        }
        let until = now() + WAIT_IDLE;
        let mut row = s.clone();
        if let Some(o) = row.as_object_mut() {
            for k in ["rec", "ask_detail", "doing"] {
                o.shift_remove(k);
            }
        }
        self.edit_pending(|all| {
            all.insert(pid.to_string(), json!({"s": row, "args": wish, "until": until}));
            true
        });
        self.wait(pid, row, wish, until);
        Ok(format!("Approved. {name} is busy; it gets adopted when it next goes idle, and you hear when it does."))
    }

    async fn at_idle(self: Arc<Self>, n: u64, s: Value, wish: Wish, end: f64) {
        let (name, pid) = (as_text(&s["name"]), s["pid"].as_i64().unwrap_or(0));
        let (mut shell, mut told, mut finished): (Option<f64>, bool, bool) = (None, false, false);
        while now() < end {
            tokio::time::sleep(Duration::from_secs(4)).await;
            let Some(row) = self.now(pid).await else {
                self.pool.notify(
                    &format!("session \"{name}\" closed before it could be adopted; nothing was adopted."),
                    false,
                    None,
                );
                finished = true;
                break;
            };
            if idle(&row) {
                match self.adopt(&row, false, &wish).await {
                    Ok(said) => self.pool.notify(&said, true, None),
                    Err(e) => self.pool.notify(&format!("adopting session \"{name}\" failed: {e}"), true, None),
                }
                finished = true;
                break;
            }
            shell = if row["status"] == "shell" { Some(shell.unwrap_or_else(now)) } else { None };
            if let Some(since) = shell
                && !told
                && now() - since > SHELL_NOTE
            {
                told = true;
                let proc = holder(&row);
                let held = tokio::task::spawn_blocking(move || jobs(proc)).await.unwrap_or_default();
                let list = if held.is_empty() {
                    "no job found".into()
                } else {
                    held.iter().take(3).map(|j| chars(j, 160)).collect::<Vec<_>>().join("; ")
                };
                self.pool.notify(
                    &format!("session \"{name}\" finished its turn, but a background shell keeps it from going idle ({list}); its adoption waits for that to end. adopt with when=now ends the job with the session."),
                    false,
                    None,
                );
            }
        }
        if !finished {
            self.pool.notify(
                &format!("session \"{name}\" stayed busy for 12 h; adopting it was dropped."),
                false,
                None,
            );
        }
        let mut waiting = self.waiting.lock().unwrap();
        if waiting.get(&pid).is_some_and(|(m, _)| *m == n) {
            waiting.remove(&pid);
        }
        drop(waiting);
        self.forget(pid);
    }

    pub async fn release(&self, w: &Arc<Worker>, card: bool) -> Result<String, String> {
        let (name, state) = (w.name(), w.state());
        if state == "released" {
            return Ok(format!("{name} is the user's session already."));
        }
        if !w.rec().started {
            return Ok(format!("{name} has no session yet; nothing to hand over."));
        }
        let _ = self.pool.resume_argv(w)?;
        if card {
            let first = if matches!(state.as_str(), "running" | "asking") {
                "Stops the active turn, then opens"
            } else {
                "Opens"
            };
            let detail = format!(
                "{first} in a terminal window on the server (in {}) as your session named {name}. It stops reporting here; tap Hand off on its session page to return it.",
                w.rec().cwd
            );
            let outcome = self.approvals.hold(json!({"action": "command", "target": format!("hand {name} over to your terminal"), "detail": detail}), "seimei", None).await;
            if outcome != "approved" {
                return Ok(format!("The user {outcome} it; {name} stays a shikigami."));
            }
        }
        let win = w.release().await?;
        let _ = self.pool.events.add(json!({"type": "system", "text": format!("You took over {name}.")}));
        let place =
            if win.is_some() { " in a terminal window on the server" } else { " in the window it was already open in" };
        Ok(format!(
            "released shikigami {name} ({}) to the user: it is their session \"{name}\" now{place}; it no longer reports to you, and adopting that session makes it this shikigami again.",
            w.id
        ))
    }

    pub async fn adopt(&self, s: &Value, interrupt: bool, wish: &Wish) -> Result<String, String> {
        let (name, pid, proc) = (as_text(&s["name"]), s["pid"].as_i64().unwrap_or(0), holder(s));
        let on = self.pool.adopt_harness(&as_text(&s["kind"]))?;
        let bg = harness::background(s);
        let win = if bg { None } else { terminal::window(proc).ok() };
        let shell = if bg { 0 } else { procfs::stat(proc).map_or(0, |s| s.ppid) };
        let shell = if SHELLS.contains(&comm(shell).as_str()) { shell } else { 0 };
        let a = adoption(s, wish, on.as_ref()).await?;
        let interrupted = interrupt && !idle(s) && self.interrupt(pid, proc, bg, &win).await?;
        let kids = tokio::task::spawn_blocking(move || descendants(proc)).await.unwrap_or_default();
        let cut = if interrupted { " (interrupted mid-turn)" } else { "" };
        let (w, before) = if on.is_some() {
            end(s, proc, false).await?;
            end_left(&kids).await;
            match self.pool.adopt_start(&a).await {
                Ok(started) => started,
                Err(e) => return Err(format!("{e}; {}{cut}", self.reopen(&a, &name).await)),
            }
        } else {
            let started = self
                .pool
                .adopt_start(&a)
                .await
                .map_err(|e| format!("{e}; nothing ended, session \"{name}\" still runs{cut}"))?;
            if let Err(e) = end(s, proc, bg).await {
                self.pool.adopt_undo(&started.0, started.1).await;
                return Err(e);
            }
            end_left(&kids).await;
            started
        };
        let died = ended_jobs(&kids);
        let window = close_window(&win, shell, bg, wish.close_window).await;
        let first = first_message(&name, bg, interrupted, &died);
        if let Err(e) = self.pool.adopt_go(&w, before, &a, &first).await {
            return Err(format!(
                "session \"{name}\" ended and shikigami {} ({}) holds it, but its first message failed ({e}); its conversation is intact: message {} to go on",
                w.name(),
                w.id,
                w.name()
            ));
        }
        let mut said = format!("adopted session \"{name}\" as shikigami {} ({})", w.name(), w.id);
        if let Some(h) = &a.harness {
            said += &format!(" on {h}");
        }
        if interrupted {
            said += ", interrupted mid-turn";
        }
        said += &format!("; its {} (pid {proc}) ended", app(s));
        if died.is_empty() {
            said += "; nothing else ended with it";
        } else {
            said += &format!(
                "; ended with it: {}",
                died.iter().take(10).map(|d| chars(d, 120)).collect::<Vec<_>>().join("; ")
            );
        }
        said += &format!("; window {window}.");
        if let Some((t, _)) = self.pool.current(&w.id) {
            said += &format!(" On the board as {t}.");
        }
        Ok(said)
    }

    async fn reopen(&self, a: &Adoption, name: &str) -> String {
        let argv = match self.pool.terminal_argv(a.harness.as_deref(), name, &a.session_id) {
            Ok(argv) => argv,
            Err(e) => return format!("session \"{name}\" ended and could not be opened again ({e})"),
        };
        let shown = argv.join(" ");
        match self.pool.open_argv(argv, &a.cwd, name, &[]).await {
            Ok(_) => format!("session \"{name}\" ended and opened again in a terminal on the server ({shown})"),
            Err(e) => format!("session \"{name}\" ended and could not be opened again ({e}): run {shown} in {}", a.cwd),
        }
    }

    async fn interrupt(&self, pid: i64, proc: i64, bg: bool, win: &Option<terminal::Window>) -> Result<bool, String> {
        if bg {
            return Ok(true);
        }
        match win {
            Some(w) if terminal::reachable(proc).is_none() => terminal::key(w, "escape").await?,
            _ => kill(proc, crate::sys::SIGINT),
        }
        for _ in 0..SETTLE * 2 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if self.now(pid).await.is_none_or(|now| idle(&now)) {
                break;
            }
        }
        Ok(true)
    }
}

async fn adoption(s: &Value, wish: &Wish, on: Option<&(String, Agent)>) -> Result<Adoption, String> {
    let name = as_text(&s["name"]);
    let path = harness::transcript(&as_text(&s["session_id"]), &as_text(&s["cwd"]));
    let tokens = match path {
        Some(p) => tokio::task::spawn_blocking(move || brief(&p).ok()).await.ok().flatten(),
        None => None,
    }
    .and_then(|b| b["tokens"].as_i64())
    .unwrap_or(0);
    let own = s["model"].as_str().filter(|m| !m.is_empty());
    let model = match (on, wish.model.as_str(), own) {
        (Some((h, a)), m, own) => acp_model(h, a, m, own.unwrap_or(""))?,
        (None, "", Some(m)) => harness::model_name(m),
        (None, "", None) => crate::plan::get().work.clone(),
        (None, m, _) => m.into(),
    };
    let effort = Some(wish.effort.clone())
        .filter(|e| !e.is_empty())
        .or_else(|| s["effort"].as_str().filter(|e| !e.is_empty()).map(String::from))
        .filter(|_| on.is_none());
    let context =
        if wish.context.is_empty() { crate::plan::get().context_for(tokens).to_string() } else { wish.context.clone() };
    Ok(Adoption {
        name: if wish.name.is_empty() { name.clone() } else { wish.name.clone() },
        session_id: as_text(&s["session_id"]),
        cwd: as_text(&s["cwd"]),
        harness: on.map(|(h, _)| h.clone()),
        model,
        effort,
        context,
        origin: name,
        project: Some(wish.project.clone()).filter(|p| !p.is_empty()),
        link: Some(wish.task_id.clone()).filter(|t| !t.is_empty()),
    })
}

fn ended_jobs(kids: &[(i64, String)]) -> Vec<String> {
    let mut died = vec![];
    for (p, c) in kids {
        if alive(*p)
            || c.is_empty()
            || harness::is_language_server(c)
            || (harness::is_wrapper(c) && harness::job_command(c) == *c)
        {
            continue;
        }
        let j = harness::job_command(c);
        if !died.contains(&j) {
            died.push(j);
        }
    }
    died
}

async fn close_window(win: &Option<terminal::Window>, shell: i64, bg: bool, close: bool) -> String {
    match win {
        Some(w) if close && shell != 0 => {
            if terminal::text(w, "exit\n").await.is_ok() {
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            if alive(shell) {
                kill(shell, crate::sys::SIGHUP);
            }
            "closed".into()
        }
        _ if close => if shell == 0 { "closed with the session" } else { "kept (not reachable)" }.into(),
        _ => if bg { "none (a background session)" } else { "kept" }.into(),
    }
}

fn first_message(name: &str, bg: bool, interrupted: bool, died: &[String]) -> String {
    let place = if bg {
        format!("in the background under {}", harness::DAEMON_NAME)
    } else {
        "in a terminal on the server".into()
    };
    let mut first = format!(
        "seimei adopted you: you were the user's own session \"{name}\" {place}, and now you go on in the background as a shikigami. "
    );
    if interrupted {
        first += "You were interrupted mid-turn: check what was in flight before you go on. ";
    }
    if !died.is_empty() {
        first += &format!(
            "Background processes that ended with the old session: {}. ",
            died.iter().take(10).map(|d| chars(d, 150)).collect::<Vec<_>>().join("; ")
        );
    }
    first + "Carry on with what you were doing; your final message is your report to the user."
}

async fn end(s: &Value, pid: i64, bg: bool) -> Result<(), String> {
    if bg {
        let (job, j) = (as_text(&s["job"]), as_text(&s["job"]));
        let err = tokio::task::spawn_blocking(move || harness::stop_job(&j)).await.map_err(|e| e.to_string())?;
        if !err.is_empty() {
            return Err(format!("{} {job} failed: {err}", harness::STOP_CMD));
        }
        if !ends(pid, 60).await {
            return Err(format!("{} {job} returned but pid {pid} still runs; nothing adopted", harness::STOP_CMD));
        }
    } else {
        kill(pid, crate::sys::SIGTERM);
        if !ends(pid, 30).await {
            kill(pid, crate::sys::SIGKILL);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    Ok(())
}

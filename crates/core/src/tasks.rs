//! The task board: queued items, owners, states grouped by project, and on-demand archive.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::events::EventLog;
use crate::util::{local_time, now, save_json};

pub const STATES: [&str; 6] = ["open", "running", "asks", "review", "paused", "done"];
pub const YOU: &str = "you";
const DONE_KEEP: usize = 30;
pub const DONE_SHOWN: f64 = 24.0 * 3600.0;
const ARCHIVE_KEEP: usize = 5000;
pub const PAUSED_STALE: f64 = 3.0 * 86400.0;
const REVIEW_STALE: f64 = 2.0 * 3600.0;
pub const DRIFT_REMIND: f64 = 12.0 * 3600.0;
const NOTE_MAX: usize = 160;
const STEP_STATES: [&str; 3] = ["pending", "in_progress", "completed"];
const LIVE: [&str; 4] = ["starting", "running", "asking", "laptop"];

fn follows(s: &str) -> Option<&'static str> {
    Some(match s {
        "queued" | "released" => "open",
        "blocked" | "stopped" | "interrupted" => "paused",
        "starting" | "running" | "laptop" => "running",
        "asking" => "asks",
        "done" | "failed" => "review",
        _ => return None,
    })
}
fn rank(s: &str) -> usize {
    match s {
        "done" => 0,
        "review" => 1,
        "asks" | "running" => 2,
        "open" => 3,
        _ => 4,
    }
}
fn leading_number(s: &str) -> Option<String> {
    let rest = s.trim_start().strip_prefix('#')?;
    let n = rest.bytes().take_while(u8::is_ascii_digit).count();
    (n > 0 && !rest[n..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| format!("#{}", &rest[..n]))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub title: String,
    pub state: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub project: String,
    pub owner: String,
    pub state: String,
    #[serde(default)]
    pub done_at: Option<f64>,
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub linked: Option<f64>,
    #[serde(default)]
    pub wstate: Option<String>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub pos: u64,
    #[serde(default)]
    pub since: Option<f64>,
    pub created: f64,
    pub updated: f64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub shipped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub note_manual: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift_reminded: Option<f64>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub color: Option<String>,
    pub paused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Data {
    next: u64,
    other: u64,
    tasks: Vec<Task>,
    projects: Vec<Project>,
}

#[derive(Debug, PartialEq)]
pub enum Error {
    NotFound(String),
    Refused(String),
    Invalid(String),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Error::NotFound(m) | Error::Refused(m) | Error::Invalid(m)) = self;
        f.write_str(m)
    }
}
type Result<T> = std::result::Result<T, Error>;

fn missing(tid: &str) -> Error {
    Error::NotFound(format!("no task {tid}"))
}
fn norm(tid: &str) -> String {
    let tid = tid.trim();
    if !tid.is_empty() && tid.bytes().all(|b| b.is_ascii_digit()) { format!("#{tid}") } else { tid.into() }
}
fn touched(t: &Task) -> f64 {
    t.since.unwrap_or(t.updated).max(t.updated)
}
fn task_priority(t: &Task) -> (bool, bool, f64) {
    (!t.shipped, t.wstate.is_some(), t.linked.unwrap_or(t.created))
}
fn read_json_as<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(path).ok()?)).ok()
}

pub struct Board {
    path: PathBuf,
    events: Option<Arc<EventLog>>,
    data: Data,
    archived_count: usize,
    worker_drift: HashMap<String, (String, f64)>,
}

impl Board {
    fn archive_path(&self) -> PathBuf {
        self.path.with_file_name("tasks-archive.json")
    }
    fn load_archive(&self) -> Vec<Task> {
        read_json_as(&self.archive_path()).unwrap_or_default()
    }
    pub fn tasks(&self) -> &[Task] {
        &self.data.tasks
    }
    pub fn projects(&self) -> &[Project] {
        &self.data.projects
    }
    pub fn counters(&self) -> (u64, u64) {
        (self.data.next, self.data.other)
    }
    pub fn snapshot(&self) -> Value {
        json!({"type": "tasks", "tasks": self.data.tasks, "projects": self.data.projects, "archived": self.archived_count})
    }
    fn save(&self) {
        save_json(&self.path, &self.data);
    }
    fn save_archive(&self, archive: &[Task]) {
        save_json(&self.archive_path(), &archive);
    }
    fn index(&self, tid: &str) -> Option<usize> {
        let tid = norm(tid);
        self.data.tasks.iter().position(|t| t.id == tid)
    }
    pub fn find(&self, tid: &str) -> Option<&Task> {
        self.index(tid).map(|i| &self.data.tasks[i])
    }
    fn found(&self, tid: &str) -> Result<usize> {
        self.index(tid).ok_or_else(|| missing(tid))
    }
    pub fn current(&self, worker: &str) -> Option<&Task> {
        self.current_index(worker).map(|i| &self.data.tasks[i])
    }
    pub fn tidy(&mut self) {
        if self.sweep(now()) {
            self.changed();
        }
    }
    pub fn follow(&mut self, worker: &str, wstate: &str) {
        self.follow_with_note(worker, wstate, None);
    }
    pub fn tool(&mut self, a: &Value) -> (String, bool) {
        match self.act(a) {
            Ok(t) => (t, false),
            Err(e) => (e.to_string(), true),
        }
    }

    pub fn open(path: &Path, events: Option<Arc<EventLog>>) -> Board {
        let data = read_json_as(path).unwrap_or(Data { next: 1, other: 1, tasks: vec![], projects: vec![] });
        let archived_count = read_json_as::<Vec<serde::de::IgnoredAny>>(&path.with_file_name("tasks-archive.json"))
            .map_or(0, |v| v.len());
        let mut b = Board { path: path.into(), events, data, archived_count, worker_drift: HashMap::new() };
        if !path.exists() || b.sweep(now()) {
            b.save();
        }
        b
    }

    fn changed(&mut self) {
        self.sweep(now());
        self.save();
        if let Some(ev) = &self.events {
            ev.flash(self.snapshot());
        }
    }

    fn prune_tasks(&mut self, mut drop_fn: impl FnMut(usize, &Task) -> bool) {
        let (mut kept, mut gone) = (Vec::with_capacity(self.data.tasks.len()), Vec::new());
        for (i, t) in std::mem::take(&mut self.data.tasks).into_iter().enumerate() {
            if drop_fn(i, &t) {
                gone.push(t);
            } else {
                kept.push(t);
            }
        }
        self.data.tasks = kept;
        if !gone.is_empty() {
            gone.sort_by(|a, b| a.done_at.unwrap_or(0.0).total_cmp(&b.done_at.unwrap_or(0.0)));
            let mut archive = self.load_archive();
            archive.extend(gone);
            let over = archive.len().saturating_sub(ARCHIVE_KEEP);
            archive.drain(..over);
            self.archived_count = archive.len();
            self.save_archive(&archive);
        }
        let used: HashSet<&str> = self.data.tasks.iter().map(|t| t.project.as_str()).collect();
        self.data.projects.retain(|p| used.contains(p.name.as_str()));
    }

    fn sweep(&mut self, at: f64) -> bool {
        let old = |t: &Task| t.state == "done" && at - t.done_at.unwrap_or(0.0) > DONE_SHOWN;
        if !self.data.tasks.iter().any(old) {
            return false;
        }
        self.prune_tasks(|_, t| old(t));
        true
    }

    pub fn archived(&self, q: &str, limit: usize) -> Vec<Task> {
        if self.archived_count == 0 || limit == 0 {
            return vec![];
        }
        let q = q.trim().to_lowercase();
        self.load_archive()
            .into_iter()
            .rev()
            .filter(|t| {
                q.is_empty()
                    || [&t.id, &t.title, &t.project, &t.owner].iter().any(|f| f.to_lowercase().contains(&q))
                    || t.note.as_deref().is_some_and(|n| n.to_lowercase().contains(&q))
            })
            .take(limit)
            .collect()
    }

    fn live(&mut self, tid: &str) -> Result<usize> {
        if let Some(i) = self.index(tid) {
            return Ok(i);
        }
        let id = norm(tid);
        let mut archive = self.load_archive();
        let a = archive.iter().position(|t| t.id == id).ok_or_else(|| missing(tid))?;
        let t = archive.remove(a);
        self.archived_count = archive.len();
        self.save_archive(&archive);
        self.project(&t.project.clone());
        self.data.tasks.push(t);
        Ok(self.data.tasks.len() - 1)
    }

    pub fn knows(&self, tid: &str) -> bool {
        let id = norm(tid);
        self.find(&id).is_some() || (self.archived_count > 0 && self.load_archive().iter().any(|t| t.id == id))
    }

    fn project(&mut self, name: &str) -> &mut Project {
        let i = self.data.projects.iter().position(|p| p.name == name).unwrap_or_else(|| {
            self.data.projects.push(Project { name: name.into(), color: None, paused: false });
            self.data.projects.len() - 1
        });
        &mut self.data.projects[i]
    }
    fn last(&self, owner: &str) -> u64 {
        self.data.tasks.iter().filter(|t| t.owner == owner).map(|t| t.pos).max().unwrap_or(0)
    }

    pub fn add(&mut self, new: NewTask) -> Result<Task> {
        let NewTask { title, project, owner, state, worker, numbered, tid, note } = new;
        valid(state)?;
        let id = if let Some(tid) = tid {
            if self.find(tid).is_some() {
                return Err(Error::Invalid(format!("{tid} is on the board already")));
            }
            if self.knows(tid) {
                return Err(Error::Invalid(format!("{tid} is archived: an update brings it back")));
            }
            let n: u64 = tid.trim_start_matches('#').parse().map_err(|_| Error::Invalid(format!("{tid} is no #NN")))?;
            self.data.next = self.data.next.max(n + 1);
            tid.into()
        } else if numbered {
            self.data.next += 1;
            format!("#{}", self.data.next - 1)
        } else {
            self.data.other += 1;
            format!("t{}", self.data.other - 1)
        };
        let at = now();
        self.project(project);
        let note = note.and_then(clean_note);
        let t = Task {
            id,
            title: title.into(),
            project: project.into(),
            owner: owner.into(),
            state: state.into(),
            done_at: (state == "done").then_some(at),
            worker: worker.map(String::from),
            linked: worker.map(|_| at),
            wstate: None,
            steps: vec![],
            pos: self.last(owner) + 1,
            since: Some(at),
            created: at,
            updated: at,
            shipped: false,
            asked: None,
            note_manual: note.is_some(),
            note,
            drift_reminded: None,
            other: Map::new(),
        };
        self.data.tasks.push(t.clone());
        self.trim(project);
        self.changed();
        Ok(t)
    }

    pub fn update(&mut self, tid: &str, fields: &Fields) -> Result<Task> {
        if let Some(s) = &fields.state {
            valid(s)?;
        }
        let (i, at) = (self.live(tid)?, now());
        if *fields == Fields::default() {
            self.data.tasks[i].asked = Some(at);
        }
        if let Some(o) = fields.owner.as_deref().filter(|o| *o != self.data.tasks[i].owner) {
            self.data.tasks[i].pos = self.last(o) + 1;
        }
        let t = &mut self.data.tasks[i];
        if let Some(v) = &fields.title {
            t.title = v.clone();
        }
        if let Some(v) = &fields.project {
            t.project = v.clone();
        }
        if let Some(v) = &fields.owner {
            t.owner = v.clone();
        }
        if let Some(w) = &fields.worker {
            let w = Some(w.clone()).filter(|w| !w.is_empty());
            if w != t.worker {
                (t.linked, t.worker, t.wstate) = (w.as_ref().map(|_| at), w, None);
            }
        }
        if let Some(s) = &fields.state {
            set_state(t, s);
        }
        if let Some(raw) = &fields.note {
            t.note = clean_note(raw);
            t.note_manual = t.note.is_some();
        }
        t.updated = at;
        let t = t.clone();
        if fields.project.as_deref().is_some_and(|p| !p.is_empty()) {
            self.project(&t.project);
        }
        self.trim(&t.project);
        self.changed();
        Ok(t)
    }

    pub fn set_project(&mut self, name: &str, paused: Option<bool>, color: Option<&str>) -> Project {
        let p = self.project(name);
        if let Some(paused) = paused {
            p.paused = paused;
        }
        if let Some(c) = color {
            p.color = Some(c.into()).filter(|c: &String| !c.is_empty());
        }
        let p = p.clone();
        self.changed();
        p
    }

    pub fn remove(&mut self, tid: &str) -> Result<Task> {
        let i = self.live(tid)?;
        let t = self.data.tasks.remove(i);
        self.trim(&t.project);
        self.changed();
        Ok(t)
    }

    fn batch_live(
        &mut self,
        ids: &[String],
        mut op: impl FnMut(&mut Self, usize) -> Task,
    ) -> Result<(Vec<Task>, Vec<String>, Vec<String>)> {
        let (mut out, mut missing_ids, mut projects) = (vec![], vec![], vec![]);
        for raw in ids {
            match self.live(raw) {
                Ok(i) => {
                    let t = op(self, i);
                    if !projects.contains(&t.project) {
                        projects.push(t.project.clone());
                    }
                    out.push(t);
                }
                Err(_) => missing_ids.push(raw.clone()),
            }
        }
        if out.is_empty() {
            return Err(missing(missing_ids.first().map_or("", String::as_str)));
        }
        for p in &projects {
            self.trim(p);
        }
        let emptied = projects.into_iter().filter(|p| !self.data.projects.iter().any(|pr| &pr.name == p)).collect();
        self.changed();
        Ok((out, emptied, missing_ids))
    }

    pub fn tick(&mut self, tid: &str, done: bool) -> Result<Task> {
        let i = self.live(tid)?;
        if self.data.tasks[i].owner != YOU {
            return Err(Error::Refused("Only your own tasks tick off here".into()));
        }
        self.update(tid, &Fields { state: Some(if done { "done" } else { "open" }.into()), ..Fields::default() })
    }

    pub fn order(&mut self, ids: &[String]) -> Result<Vec<Task>> {
        let (mut picked, mut owners) = (vec![], vec![]);
        for id in ids {
            let i = self.found(id)?;
            if !picked.contains(&i) {
                picked.push(i);
            }
        }
        for &i in &picked {
            if !owners.contains(&self.data.tasks[i].owner) {
                owners.push(self.data.tasks[i].owner.clone());
            }
        }
        for owner in owners {
            let mine: Vec<usize> = picked.iter().copied().filter(|&i| self.data.tasks[i].owner == owner).collect();
            let mut rest: Vec<usize> = (0..self.data.tasks.len())
                .filter(|i| self.data.tasks[*i].owner == owner && !mine.contains(i))
                .collect();
            rest.sort_by_key(|&i| self.data.tasks[i].pos);
            for (n, i) in mine.into_iter().chain(rest).enumerate() {
                self.data.tasks[i].pos = n as u64 + 1;
            }
        }
        self.changed();
        Ok(picked.into_iter().map(|i| self.data.tasks[i].clone()).collect())
    }

    fn current_index(&self, worker: &str) -> Option<usize> {
        self.data
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.worker.as_deref() == Some(worker) && t.state != "done")
            .max_by(|(_, a), (_, b)| {
                task_priority(a).partial_cmp(&task_priority(b)).unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)
    }

    pub fn current_map(&self) -> HashMap<String, (String, String)> {
        let mut best: HashMap<&str, usize> = HashMap::new();
        for (i, t) in self.data.tasks.iter().enumerate() {
            let Some(w) = t.worker.as_deref().filter(|_| t.state != "done") else { continue };
            if best.get(w).is_none_or(|&b| {
                task_priority(t).partial_cmp(&task_priority(&self.data.tasks[b])) == Some(std::cmp::Ordering::Greater)
            }) {
                best.insert(w, i);
            }
        }
        best.into_iter()
            .map(|(w, i)| (w.into(), (self.data.tasks[i].id.clone(), self.data.tasks[i].title.clone())))
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn bind_worker(
        &mut self,
        i: usize,
        worker: &str,
        owner: Option<&str>,
        wstate: Option<&str>,
        state: Option<&str>,
        clear_steps: bool,
        unlink: bool,
    ) -> Task {
        let at = now();
        if unlink {
            for (j, o) in self.data.tasks.iter_mut().enumerate() {
                if j != i && o.worker.as_deref() == Some(worker) && !matches!(o.state.as_str(), "done" | "review") {
                    (o.worker, o.linked, o.wstate, o.updated) = (None, None, None, at);
                    set_state(o, "open");
                }
            }
        }
        if let Some(o) = owner.filter(|o| *o != self.data.tasks[i].owner) {
            self.data.tasks[i].pos = self.last(o) + 1;
        }
        let t = &mut self.data.tasks[i];
        (t.worker, t.linked, t.wstate, t.updated) = (Some(worker.into()), Some(at), wstate.map(String::from), at);
        if let Some(o) = owner {
            t.owner = o.into();
        }
        if clear_steps {
            t.steps.clear();
        }
        if let Some(s) = state {
            set_state(t, s);
        }
        let t = t.clone();
        self.changed();
        t
    }

    pub fn attach(
        &mut self,
        worker: &str,
        owner: &str,
        task: &str,
        project: &str,
        title: &str,
        link: Option<&str>,
    ) -> Result<Task> {
        if let Some(link) = link {
            let i = self.live(link)?;
            let reopen = (self.data.tasks[i].state == "done").then_some("open");
            return Ok(self.bind_worker(i, worker, Some(owner), None, reopen, true, false));
        }
        let number = leading_number(task);
        if let Some(n) = &number
            && self.knows(n)
        {
            return self.attach(worker, owner, task, project, title, Some(n));
        }
        self.add(NewTask {
            state: "running",
            worker: Some(worker),
            tid: number.as_deref(),
            ..NewTask::new(title, project, owner)
        })
    }

    pub fn follow_with_note(&mut self, worker: &str, wstate: &str, auto_note: Option<&str>) {
        let Some(i) = self.current_index(worker) else { return };
        let t = &mut self.data.tasks[i];
        let next_state = follows(wstate);
        let target = if t.shipped { t.state.as_str() } else { next_state.unwrap_or(t.state.as_str()) };
        let new_note = if t.note_manual {
            None
        } else {
            match target {
                "review" | "asks" | "paused" => {
                    auto_note.and_then(clean_note).filter(|n| t.note.as_ref() != Some(n)).map(Some)
                }
                "running" if t.note.is_some() => Some(None),
                _ => None,
            }
        };
        if t.wstate.as_deref() == Some(wstate) && new_note.is_none() {
            return;
        }
        t.wstate = Some(wstate.into());
        if let Some(s) = next_state.filter(|s| *s != t.state && !t.shipped) {
            set_state(t, s);
            t.updated = now();
        }
        if let Some(n) = new_note {
            t.note = n;
        }
        self.changed();
    }

    fn own(&self, name: &str, tid: &str) -> Result<usize> {
        let i = self.found(tid)?;
        let t = &self.data.tasks[i];
        if t.owner != name {
            return Err(Error::Refused(format!("{} is {}'s, not yours: ask seimei to give it to you", t.id, t.owner)));
        }
        if t.state == "done" {
            return Err(Error::Invalid(format!("{} is done already", t.id)));
        }
        Ok(i)
    }
    pub fn start(&mut self, worker: &str, name: &str, wstate: &str, tid: &str) -> Result<Task> {
        let i = self.own(name, tid)?;
        Ok(self.bind_worker(i, worker, None, Some(wstate), Some(follows(wstate).unwrap_or("running")), false, true))
    }
    pub fn give(&mut self, worker: &str, owner: &str, tid: &str) -> Result<Task> {
        let i = self.live(tid)?;
        Ok(self.bind_worker(i, worker, Some(owner), Some("running"), Some("running"), false, true))
    }
    pub fn ship(&mut self, worker: &str, name: &str, tid: &str) -> Result<Task> {
        let (i, at) = (self.own(name, tid)?, now());
        let t = &mut self.data.tasks[i];
        if t.worker.is_none() {
            (t.worker, t.linked) = (Some(worker.into()), Some(at));
        }
        set_state(t, "review");
        (t.shipped, t.updated) = (true, at);
        let t = t.clone();
        self.changed();
        Ok(t)
    }

    fn apply_step(&mut self, i: usize, sid: &str, title: Option<&str>, state: Option<&str>) {
        let steps = &mut self.data.tasks[i].steps;
        let known = |s: Option<&str>| s.filter(|s| STEP_STATES.contains(s)).map(String::from);
        match (state, steps.iter().position(|s| s.id == sid)) {
            (Some("deleted"), Some(j)) => {
                steps.remove(j);
            }
            (Some("deleted"), None) => {}
            (_, None) => {
                if let Some(title) = title {
                    steps.push(Step {
                        id: sid.into(),
                        title: title.into(),
                        state: known(state).unwrap_or_else(|| "pending".into()),
                    });
                }
            }
            (_, Some(j)) => {
                if let Some(t) = title.filter(|t| !t.is_empty()) {
                    steps[j].title = t.into();
                }
                if let Some(s) = known(state) {
                    steps[j].state = s;
                }
            }
        }
    }
    pub fn step(&mut self, worker: &str, sid: &str, title: Option<&str>, state: Option<&str>) {
        if let Some(i) = self.current_index(worker) {
            self.apply_step(i, sid, title, state);
            self.changed();
        }
    }
    pub fn set_plan_steps(&mut self, worker: &str, entries: &[(&str, &str)]) {
        let Some(i) = self.current_index(worker) else { return };
        for (idx, &(t, s)) in entries.iter().enumerate() {
            self.apply_step(i, &format!("p{}", idx + 1), Some(t), Some(s));
        }
        self.data.tasks[i].steps.retain(|st| {
            !st.id.strip_prefix('p').and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| n > entries.len())
        });
        self.changed();
    }

    pub fn drift(&mut self, workers: &[(String, String, String)], at: f64) -> Option<String> {
        let wmap: HashMap<&str, (&str, &str)> =
            workers.iter().map(|(id, n, s)| (id.as_str(), (n.as_str(), s.as_str()))).collect();
        let active: HashSet<&str> = self
            .data
            .tasks
            .iter()
            .filter(|t| matches!(t.state.as_str(), "running" | "asks" | "open"))
            .filter_map(|t| t.worker.as_deref())
            .collect();
        let (mut out, mut live_drifting) = (vec![], HashSet::new());
        for (wid, name, state) in workers {
            if LIVE.contains(&state.as_str()) && state != "laptop" && !active.contains(wid.as_str()) {
                live_drifting.insert(wid.clone());
                if self.worker_drift.get(wid).is_none_or(|(p, last)| p != state || at - *last >= DRIFT_REMIND) {
                    out.push(format!(
                        "shikigami {name} ({wid}) {} with no open task",
                        if state == "asking" { "asks" } else { "works" }
                    ));
                    self.worker_drift.insert(wid.clone(), (state.clone(), at));
                }
            }
        }
        self.worker_drift.retain(|wid, _| live_drifting.contains(wid));
        let (mut moved, mut reminded) = (false, false);
        for t in &mut self.data.tasks {
            if let Some(w) = t.worker.clone().filter(|_| matches!(t.state.as_str(), "running" | "asks")) {
                let why = match wmap.get(w.as_str()) {
                    None => {
                        (t.worker, t.linked, t.wstate) = (None, None, None);
                        format!("its shikigami {w} is gone")
                    }
                    Some(&(name, state)) if !LIVE.contains(&state) => format!("shikigami {name} is {state}"),
                    _ => String::new(),
                };
                if !why.is_empty() {
                    out.push(format!("{} went back to the queue: {why}", t.id));
                    set_state(t, "open");
                    t.updated = at;
                    moved = true;
                }
            }
            let since = t.since.unwrap_or(t.updated);
            if t.state == "review"
                && at - since > REVIEW_STALE
                && t.drift_reminded.is_none_or(|r| at - r >= DRIFT_REMIND)
            {
                let note = t.note.as_deref().map(|n| format!(" [{n}]")).unwrap_or_default();
                out.push(format!("{} has waited for review {:.0} h{note}", t.id, (at - since) / 3600.0));
                t.drift_reminded = Some(at);
                reminded = true;
            }
        }
        if moved {
            self.changed();
        } else if reminded {
            self.save();
        }
        if out.is_empty() {
            return None;
        }
        let more = if out.len() > 6 { format!(" (+{} more)", out.len() - 6) } else { String::new() };
        Some(format!("[seimei] Board drift: {}{more}.", out[..out.len().min(6)].join("; ")))
    }

    pub fn stale_note(&mut self, at: f64) -> Option<String> {
        let held: Vec<String> = self.data.projects.iter().filter(|p| p.paused).map(|p| p.name.clone()).collect();
        let mut out = vec![];
        for t in &mut self.data.tasks {
            if (t.state == "paused" || (t.state != "done" && held.contains(&t.project)))
                && at - touched(t) > PAUSED_STALE
                && t.asked.is_none()
            {
                t.asked = Some(at);
                let note = t.note.as_deref().map(|n| format!(" [{n}]")).unwrap_or_default();
                out.push(format!(
                    "{} {} ({}, {} days){note}",
                    t.id,
                    t.title,
                    t.project,
                    ((at - touched(t)) / 86400.0) as u64
                ));
            }
        }
        if out.is_empty() {
            return None;
        }
        self.save();
        Some(format!(
            "[seimei] Paused and untouched for 3+ days: {}. Ask the user whether they are dead (remove them) or still wanted (an update with just the id keeps one, and it is not asked about again).",
            out.join("; ")
        ))
    }

    fn trim(&mut self, project: &str) {
        let mut done: Vec<(f64, usize)> = self
            .data
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.project == project && t.state == "done")
            .map(|(i, t)| (t.done_at.unwrap_or(0.0), i))
            .collect();
        let drop: HashSet<usize> = if done.len() > DONE_KEEP {
            done.sort_by(|a, b| a.0.total_cmp(&b.0));
            done[..done.len() - DONE_KEEP].iter().map(|d| d.1).collect()
        } else {
            HashSet::new()
        };
        self.prune_tasks(|i, _| drop.contains(&i));
    }

    pub fn nexts(&self) -> Vec<String> {
        let mut by_pos: Vec<&Task> = self.data.tasks.iter().filter(|t| t.state == "open").collect();
        by_pos.sort_by_key(|t| t.pos);
        let mut owners = HashSet::new();
        by_pos.into_iter().filter(|t| owners.insert(t.owner.as_str())).map(|t| t.id.clone()).collect()
    }

    pub fn text(&self, done_too: bool) -> String {
        let (nexts, at, mut out) = (self.nexts(), now(), String::new());
        for p in &self.data.projects {
            let mut live: Vec<&Task> =
                self.data.tasks.iter().filter(|t| t.project == p.name && t.state != "done").collect();
            if live.is_empty() && !done_too {
                continue;
            }
            let mut ended: Vec<&Task> =
                self.data.tasks.iter().filter(|t| t.project == p.name && t.state == "done").collect();
            ended.sort_by(|a, b| b.done_at.unwrap_or(0.0).total_cmp(&a.done_at.unwrap_or(0.0)));
            let _ = write!(out, "{}{}", p.name, if p.paused { " (paused)" } else { "" });
            if let Some(c) = &p.color {
                let _ = write!(out, " [color {c}]");
            }
            out.push('\n');
            if !ended.is_empty() && done_too {
                let names: Vec<String> = ended.iter().take(5).rev().map(|t| format!("{} {}", t.id, t.title)).collect();
                let more = if ended.len() > 5 { format!("(+{} earlier) ", ended.len() - 5) } else { String::new() };
                let _ = writeln!(out, "  done today: {more}{}", names.join("; "));
            }
            live.sort_by_key(|t| (rank(&t.state), t.pos));
            for t in live {
                let _ = write!(
                    out,
                    "  {} {}{}: {} ({} #{}",
                    t.id,
                    t.state,
                    if nexts.contains(&t.id) { " (next)" } else { "" },
                    t.title,
                    t.owner,
                    t.pos
                );
                if let Some(w) = &t.worker {
                    let _ = write!(out, ", shikigami {w}");
                }
                if !t.steps.is_empty() {
                    let _ = write!(
                        out,
                        ", {}/{} steps",
                        t.steps.iter().filter(|s| s.state == "completed").count(),
                        t.steps.len()
                    );
                }
                let idle = at - touched(t);
                if (t.state == "paused" || p.paused) && idle > PAUSED_STALE && t.asked.is_none() {
                    let _ = write!(out, ", untouched {} days", (idle / 86400.0) as u64);
                }
                out.push(')');
                if let Some(n) = &t.note {
                    let _ = write!(out, " [{n}]");
                }
                out.push('\n');
            }
        }
        if done_too && self.archived_count > 0 {
            let _ = writeln!(
                out,
                "Archived: {} done more than a day ago (action archive, q to search).",
                self.archived_count
            );
        }
        if out.is_empty() { "The board is empty.".into() } else { out.trim_end_matches('\n').into() }
    }

    pub fn paused_line(&self) -> Option<String> {
        let mut items: Vec<String> = self
            .data
            .tasks
            .iter()
            .filter(|t| t.state == "paused")
            .map(|t| format!("{} ({})", t.id, t.project))
            .collect();
        items.extend(self.data.projects.iter().filter(|p| p.paused).map(|p| format!("project:{}", p.name)));
        (!items.is_empty()).then(|| items.join(", "))
    }

    fn act(&mut self, a: &Value) -> Result<String> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Args {
            action: String,
            id: Option<String>,
            ids: Option<Vec<Value>>,
            name: Option<String>,
            numbered: Option<bool>,
            paused: Option<bool>,
            color: Option<String>,
            q: Option<String>,
            #[serde(flatten)]
            fields: Fields,
        }
        let p: Args = serde_json::from_value(a.clone()).unwrap_or_default();
        fn ne(o: &Option<String>) -> Option<&str> {
            o.as_deref().filter(|v| !v.is_empty())
        }
        let need = |what: &str| Err(Error::Invalid(what.into()));
        let miss = |m: &[String]| if m.is_empty() { String::new() } else { format!(" (not found: {})", m.join(", ")) };
        let plural = |n: usize| if n == 1 { "task" } else { "tasks" };
        match p.action.as_str() {
            "add" => {
                let (Some(title), Some(project), Some(owner)) =
                    (ne(&p.fields.title), ne(&p.fields.project), ne(&p.fields.owner))
                else {
                    return need("add needs title, project and owner.");
                };
                let t = self.add(NewTask {
                    state: ne(&p.fields.state).unwrap_or("open"),
                    worker: ne(&p.fields.worker),
                    numbered: p.numbered.unwrap_or(true),
                    note: ne(&p.fields.note),
                    ..NewTask::new(title, project, owner)
                })?;
                Ok(format!("Added {} {} ({}, {}, {}).", t.id, t.title, t.project, t.owner, t.state))
            }
            "update" => {
                let t =
                    self.update(ne(&p.id).ok_or_else(|| Error::Invalid("update needs an id.".into()))?, &p.fields)?;
                Ok(format!("{} {}: {} ({}, {}).", t.id, t.title, t.state, t.project, t.owner))
            }
            "done" | "remove" => {
                let is_done = p.action == "done";
                if p.ids.is_none() {
                    let id = ne(&p.id).ok_or_else(|| Error::Invalid(format!("{} needs an id.", p.action)))?;
                    return if is_done {
                        let t = self.update(id, &Fields { state: Some("done".into()), ..p.fields })?;
                        Ok(format!("{} {}: {} ({}, {}).", t.id, t.title, t.state, t.project, t.owner))
                    } else {
                        let t = self.remove(id)?;
                        let gone = if self.data.projects.iter().any(|pr| pr.name == t.project) {
                            String::new()
                        } else {
                            format!("; {} is empty and left the board", t.project)
                        };
                        Ok(format!("Removed {} {}{gone}.", t.id, t.title))
                    };
                }
                let ids = parse_ids(p.id.as_deref(), p.ids.as_deref());
                if ids.is_empty() {
                    return need(&format!("{} needs an id.", p.action));
                }
                let (at, note) = (now(), p.fields.note.as_deref());
                let (items, emptied, missing_ids) = self.batch_live(&ids, |b, i| {
                    if !is_done {
                        return b.data.tasks.remove(i);
                    }
                    let t = &mut b.data.tasks[i];
                    set_state(t, "done");
                    if let Some(n) = note {
                        t.note = clean_note(n);
                        t.note_manual = t.note.is_some();
                    }
                    t.updated = at;
                    t.clone()
                })?;
                let shown: Vec<String> = items.iter().map(|t| format!("{} {}", t.id, t.title)).collect();
                let verb = if is_done { "Done" } else { "Removed" };
                let gone = if !is_done && !emptied.is_empty() {
                    format!("; emptied projects: {}", emptied.join(", "))
                } else {
                    String::new()
                };
                Ok(format!(
                    "{verb} {} {}: {}{gone}{}.",
                    items.len(),
                    plural(items.len()),
                    shown.join(", "),
                    miss(&missing_ids)
                ))
            }
            "order" => {
                let ids = parse_ids(p.id.as_deref(), p.ids.as_deref());
                if ids.is_empty() {
                    return need("order needs ids.");
                }
                let mut owners = vec![];
                for t in self.order(&ids)? {
                    if !owners.contains(&t.owner) {
                        owners.push(t.owner);
                    }
                }
                let queues: Vec<String> = owners
                    .iter()
                    .map(|o| {
                        let mut q: Vec<&Task> =
                            self.data.tasks.iter().filter(|t| &t.owner == o && t.state != "done").collect();
                        q.sort_by_key(|t| t.pos);
                        format!("{o}: {}", q.iter().map(|t| t.id.as_str()).collect::<Vec<_>>().join(", "))
                    })
                    .collect();
                Ok(format!("Queues now: {}.", queues.join("; ")))
            }
            "project" => {
                let name = ne(&p.name)
                    .or_else(|| ne(&p.fields.project))
                    .ok_or_else(|| Error::Invalid("project needs a name.".into()))?;
                if !self.data.tasks.iter().any(|t| t.project == name) {
                    return need(&format!("No tasks in project {name}."));
                }
                let proj = self.set_project(name, p.paused, p.color.as_deref());
                Ok(format!(
                    "{}: {}{}",
                    proj.name,
                    if proj.paused { "paused" } else { "active" },
                    proj.color.map(|c| format!(", color {c}")).unwrap_or_default()
                ))
            }
            "archive" => {
                let q = ne(&p.q).unwrap_or("");
                let hits = self.archived(q, 30);
                if hits.is_empty() {
                    return Ok(if q.is_empty() {
                        "The archive is empty.".into()
                    } else {
                        format!("Nothing archived matches {q}.")
                    });
                }
                Ok(hits
                    .iter()
                    .map(|t| {
                        format!(
                            "{} {} ({}, {}, done {})",
                            t.id,
                            t.title,
                            t.project,
                            t.owner,
                            local_time(t.done_at.unwrap_or(t.updated), "%Y-%m-%d")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            _ => Ok(self.text(true)),
        }
    }
}

pub struct NewTask<'a> {
    pub title: &'a str,
    pub project: &'a str,
    pub owner: &'a str,
    pub state: &'a str,
    pub worker: Option<&'a str>,
    pub numbered: bool,
    pub tid: Option<&'a str>,
    pub note: Option<&'a str>,
}
impl<'a> NewTask<'a> {
    pub fn new(title: &'a str, project: &'a str, owner: &'a str) -> NewTask<'a> {
        NewTask { title, project, owner, state: "open", worker: None, numbered: true, tid: None, note: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Fields {
    pub title: Option<String>,
    pub project: Option<String>,
    pub owner: Option<String>,
    pub worker: Option<String>,
    pub state: Option<String>,
    pub note: Option<String>,
}

fn parse_ids(id: Option<&str>, ids: Option<&[Value]>) -> Vec<String> {
    let (mut out, mut seen) = (vec![], HashSet::new());
    let mut push = |raw: &str| {
        let t = raw.trim();
        if !t.is_empty() && seen.insert(norm(t)) {
            out.push(t.into());
        }
    };
    if let Some(id) = id {
        push(id);
    }
    for v in ids.into_iter().flatten() {
        if let Some(s) = v.as_str() {
            push(s);
        } else {
            push(&v.to_string());
        }
    }
    out
}

pub fn clean_note(raw: &str) -> Option<String> {
    let flat = raw.lines().map(str::trim).find(|l| !l.is_empty())?.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = flat.trim_start_matches(['#', '>', '*', '-', ' ']).trim();
    if t.is_empty() {
        None
    } else if t.chars().count() <= NOTE_MAX {
        Some(t.into())
    } else {
        Some(format!("{}…", crate::util::chars(t, NOTE_MAX - 1)))
    }
}

fn is_false(b: &bool) -> bool {
    !b
}
fn valid(state: &str) -> Result<()> {
    if STATES.contains(&state) { Ok(()) } else { Err(Error::Invalid(format!("state is one of {}", STATES.join(", ")))) }
}
fn set_state(t: &mut Task, state: &str) {
    if state == t.state {
        return;
    }
    let at = now();
    (t.done_at, t.state, t.since, t.asked, t.drift_reminded) =
        ((state == "done").then_some(at), state.into(), Some(at), None, None);
    if state != "review" {
        t.shipped = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_board(name: &str) -> (Board, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("seimei-tasks-{name}-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tasks.json");
        let b = Board::open(&path, None);
        (b, path, dir)
    }

    #[test]
    fn bulk_done_and_remove_handle_multiple_ids_and_missing() {
        let (mut b, _path, dir) = temp_board("bulk");
        b.add(NewTask::new("First", "alpha", "dev")).unwrap();
        b.add(NewTask::new("Second", "alpha", "dev")).unwrap();
        b.add(NewTask::new("Third", "beta", "dev")).unwrap();

        let (text, err) = b.tool(&json!({"action": "done", "ids": ["#1", "2", "#1", "#99"], "note": "shipped"}));
        assert!(!err, "{text}");
        assert_eq!(text, "Done 2 tasks: #1 First, #2 Second (not found: #99).");
        assert_eq!(b.find("#1").unwrap().state, "done");
        assert_eq!(b.find("#1").unwrap().note.as_deref(), Some("shipped"));
        assert_eq!(b.find("#2").unwrap().state, "done");

        let (text, err) = b.tool(&json!({"action": "done", "ids": ["#99"]}));
        assert!(err && text == "no task #99", "{text}");

        let (text, err) = b.tool(&json!({"action": "remove", "ids": ["#2", "#3", "#404"]}));
        assert!(!err, "{text}");
        assert_eq!(text, "Removed 2 tasks: #2 Second, #3 Third; emptied projects: beta (not found: #404).");
        assert!(b.find("#2").is_none() && b.find("#3").is_none());
        assert!(!b.projects().iter().any(|p| p.name == "beta"));

        let (text, err) = b.tool(&json!({"action": "remove", "ids": []}));
        assert!(err && text == "remove needs an id.", "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_note_persists_auto_fills_and_respects_manual_note() {
        let (_init, path, dir) = temp_board("note");
        let legacy = json!({
            "next": 2,
            "other": 1,
            "tasks": [{
                "id": "#1",
                "title": "Legacy task",
                "project": "demo",
                "owner": "w",
                "state": "running",
                "worker": "w1",
                "created": 100.0,
                "updated": 100.0,
                "pos": 1
            }],
            "projects": [{"name": "demo", "color": null, "paused": false}]
        });
        std::fs::write(&path, legacy.to_string()).unwrap();
        let mut b = Board::open(&path, None);
        assert_eq!(b.find("#1").unwrap().note, None);
        assert!(!b.find("#1").unwrap().note_manual);

        b.follow_with_note("w1", "done", Some("## Done: built binary\nDetails on line 2"));
        assert_eq!(b.find("#1").unwrap().state, "review");
        assert_eq!(b.find("#1").unwrap().note.as_deref(), Some("Done: built binary"));
        assert!(!b.find("#1").unwrap().note_manual);
        assert!(b.text(false).contains("[Done: built binary]"), "{}", b.text(false));

        b.follow_with_note("w1", "running", None);
        assert_eq!(b.find("#1").unwrap().note, None);
        b.follow_with_note("w1", "asking", Some("Deploy APK now?"));
        assert_eq!(b.find("#1").unwrap().state, "asks");
        assert_eq!(b.find("#1").unwrap().note.as_deref(), Some("Deploy APK now?"));

        let (text, err) = b.tool(&json!({"action": "update", "id": "#1", "note": "waiting on user OK to deploy"}));
        assert!(!err, "{text}");
        b = Board::open(&path, None);
        assert_eq!(b.find("#1").unwrap().note.as_deref(), Some("waiting on user OK to deploy"));
        assert!(b.find("#1").unwrap().note_manual);

        b.follow_with_note("w1", "stopped", Some("Stopped."));
        assert_eq!(b.find("#1").unwrap().state, "paused");
        assert_eq!(b.find("#1").unwrap().note.as_deref(), Some("waiting on user OK to deploy"));

        let (_, err) = b.tool(&json!({"action": "update", "id": "#1", "note": ""}));
        assert!(!err);
        assert_eq!(b.find("#1").unwrap().note, None);
        assert!(!b.find("#1").unwrap().note_manual);
        b.follow_with_note("w1", "done", Some("Ready for review"));
        assert_eq!(b.find("#1").unwrap().note.as_deref(), Some("Ready for review"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drift_rate_limits_reviews_and_surfaces_notes() {
        let (mut b, path, dir) = temp_board("drift-rate");
        b.add(NewTask {
            state: "review",
            note: Some("waiting on APK install"),
            ..NewTask::new("Ship app", "app", "dev")
        })
        .unwrap();
        let t0 = b.find("#1").unwrap().since.unwrap();

        let at1 = t0 + 3.0 * 3600.0;
        let d1 = b.drift(&[], at1).expect("first drift reminder");
        assert!(d1.contains("#1 has waited for review 3 h [waiting on APK install]"), "{d1}");

        assert_eq!(b.drift(&[], at1 + 600.0), None);
        b = Board::open(&path, None);
        assert_eq!(b.drift(&[], at1 + 3600.0), None);

        b.add(NewTask { state: "review", note: Some("needs check"), ..NewTask::new("Second", "app", "dev") }).unwrap();
        let t2 = b.find("#2").unwrap().since.unwrap();
        let at2 = t2 + 3.0 * 3600.0;
        assert!(at2 - at1 < DRIFT_REMIND);
        let d2 = b.drift(&[], at2).expect("new item triggers drift");
        assert!(d2.contains("#2 has waited for review 3 h [needs check]"), "{d2}");
        assert!(!d2.contains("#1"), "{d2}");

        let d3 = b.drift(&[], at1 + DRIFT_REMIND + 60.0).expect("12h re-reminder");
        assert!(d3.contains("#1 has waited for review"), "{d3}");

        let ws = vec![("w1".into(), "scout".into(), "running".into())];
        let w1 = b.drift(&ws, at1 + DRIFT_REMIND + 120.0).expect("first worker drift");
        assert!(w1.contains("shikigami scout (w1) works"), "{w1}");
        assert_eq!(b.drift(&ws, at1 + DRIFT_REMIND + 180.0), None);
        let ws_ask = vec![("w1".into(), "scout".into(), "asking".into())];
        let w2 = b.drift(&ws_ask, at1 + DRIFT_REMIND + 200.0).expect("state change re-fires");
        assert!(w2.contains("shikigami scout (w1) asks"), "{w2}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

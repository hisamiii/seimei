//! The task board: what seimei has queued, who has each item and where it stands, grouped by project.
//! A linked task's state follows its shikigami; every change goes out on the event stream as {"type": "tasks", ...}.
//! Done items stay a day, then move to tasks-archive.json, which stays searchable; an update brings one back.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::events::EventLog;
use crate::util::{local_time, now, save_json};

pub const STATES: [&str; 6] = ["open", "running", "asks", "review", "paused", "done"];
/// The owner of items the user does themselves.
pub const YOU: &str = "you";
/// How many done tasks the board keeps per project; older ones go to the archive early.
const DONE_KEEP: usize = 30;
/// How long a done task stays on the board before it moves to the archive.
pub const DONE_SHOWN: f64 = 24.0 * 3600.0;
/// How many tasks the archive keeps; the oldest drop off.
const ARCHIVE_KEEP: usize = 5000;
/// A paused item (or one of a paused project) untouched this long may be dead: seimei asks the user, once.
pub const PAUSED_STALE: f64 = 3.0 * 86400.0;
/// A linked task's state for each shikigami state: it works, waits on a question, or finished and waits for seimei's check (failed ones too: seimei looks at those first); a stop or a restart parks it; given to the user, it is theirs to carry on (release makes them its owner).
const FOLLOW: [(&str, &str); 11] = [
    ("queued", "open"),
    ("blocked", "paused"),
    ("starting", "running"),
    ("running", "running"),
    ("laptop", "running"),
    ("asking", "asks"),
    ("done", "review"),
    ("failed", "review"),
    ("stopped", "paused"),
    ("interrupted", "paused"),
    ("released", "open"),
];
const LIVE: [&str; 4] = ["starting", "running", "asking", "laptop"];
/// A review item older than this shows up in the drift line.
const REVIEW_STALE: f64 = 2.0 * 3600.0;
/// How long before an already-reported drift item is reminded again unless a new item crosses the threshold.
pub const DRIFT_REMIND: f64 = 12.0 * 3600.0;
/// Maximum characters kept in a task's one-line resume note.
const NOTE_MAX: usize = 160;
const STEP_STATES: [&str; 3] = ["pending", "in_progress", "completed"];
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*#(\d+)\b").unwrap());

fn follows(wstate: &str) -> Option<&'static str> {
    FOLLOW.iter().find(|f| f.0 == wstate).map(|f| f.1)
}

/// How work sorts within a project, as a timeline: what is done, what waits for a check, the current item (working or asking), what is queued, what is parked.
fn rank(state: &str) -> usize {
    match state {
        "done" => 0,
        "review" => 1,
        "asks" | "running" => 2,
        "open" => 3,
        _ => 4,
    }
}

/// A shikigami's own step under the item it works on (its live checklist).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub title: String,
    pub state: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Task {
    /// "#55" (seimei's numbered work) or "t3" (anything else).
    pub id: String,
    pub title: String,
    pub project: String,
    /// A shikigami's name, "seimei" or "you".
    pub owner: String,
    pub state: String,
    #[serde(default)]
    pub done_at: Option<f64>,
    /// The shikigami it follows: tapping the task opens its page.
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub linked: Option<f64>,
    /// The shikigami state it last followed.
    #[serde(default)]
    pub wstate: Option<String>,
    /// The shikigami's own todo list, mirrored.
    #[serde(default)]
    pub steps: Vec<Step>,
    /// Its place in its owner's queue.
    #[serde(default)]
    pub pos: u64,
    /// When its state last changed.
    #[serde(default)]
    pub since: Option<f64>,
    pub created: f64,
    pub updated: f64,
    /// Delivered by its shikigami: it stays in review until seimei checks it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub shipped: bool,
    /// When seimei asked whether this paused item is dead, or the user kept it (an update with just the id): it is not asked about again until it moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<f64>,
    /// Crisp 1-line resume state or parked reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// True when `note` was set explicitly via add or update so automatic worker notes do not overwrite it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub note_manual: bool,
    /// When a review-drift reminder was last emitted for this task; cleared when its state changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift_reminded: Option<f64>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    /// Pages tint it like the Agents tab when unset.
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

/// Why a change was refused.
#[derive(Debug, PartialEq)]
pub enum Error {
    NotFound(String),
    /// Not the caller's to change.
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

/// A new board: empty, numbered from #1.
fn seed() -> Data {
    Data { next: 1, other: 1, tasks: vec![], projects: vec![] }
}

/// The board in tasks.json; every change is saved and sent to the pages at once.
pub struct Board {
    path: PathBuf,
    events: Option<Arc<EventLog>>,
    data: Data,
    /// Count of done tasks stored on disk in tasks-archive.json; the archive itself is loaded on demand.
    archived_count: usize,
    /// Last emitted unlinked-worker drift per worker id as (state, timestamp) to avoid repeating every turn.
    worker_drift: std::collections::HashMap<String, (String, f64)>,
}

fn norm(tid: &str) -> String {
    let tid = tid.trim();
    if !tid.is_empty() && tid.bytes().all(|b| b.is_ascii_digit()) { format!("#{tid}") } else { tid.into() }
}

/// Since when nobody touched it.
fn touched(t: &Task) -> f64 {
    t.since.unwrap_or(t.updated).max(t.updated)
}

impl Board {
    fn archive_path(&self) -> PathBuf {
        self.path.with_file_name("tasks-archive.json")
    }

    fn load_archive_at(path: &Path) -> Vec<Task> {
        let Ok(file) = std::fs::File::open(path) else { return vec![] };
        serde_json::from_reader(std::io::BufReader::new(file)).unwrap_or_default()
    }

    fn load_archive(&self) -> Vec<Task> {
        Board::load_archive_at(&self.archive_path())
    }

    fn count_archive_at(path: &Path) -> usize {
        let Ok(file) = std::fs::File::open(path) else { return 0 };
        let items: Vec<serde::de::IgnoredAny> =
            serde_json::from_reader(std::io::BufReader::new(file)).unwrap_or_default();
        items.len()
    }

    /// The board in tasks.json; the seed when there is none (written at once).
    pub fn open(path: &Path, events: Option<Arc<EventLog>>) -> Board {
        let data = std::fs::File::open(path)
            .ok()
            .and_then(|f| serde_json::from_reader(std::io::BufReader::new(f)).ok())
            .unwrap_or_else(seed);
        let archived_count = Board::count_archive_at(&path.with_file_name("tasks-archive.json"));
        let mut b = Board { path: path.into(), events, data, archived_count, worker_drift: Default::default() };
        if !path.exists() || b.sweep(now()) {
            b.save();
        }
        b
    }

    pub fn tasks(&self) -> &[Task] {
        &self.data.tasks
    }

    pub fn projects(&self) -> &[Project] {
        &self.data.projects
    }

    /// The next free numbers: (#NN, tNN).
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

    fn changed(&mut self) {
        self.sweep(now());
        self.save();
        if let Some(ev) = &self.events {
            ev.flash(self.snapshot());
        }
    }

    /// Moves the tasks done more than a day ago to the archive; whether any moved.
    fn sweep(&mut self, at: f64) -> bool {
        let old = |t: &Task| t.state == "done" && at - t.done_at.unwrap_or(0.0) > DONE_SHOWN;
        if !self.data.tasks.iter().any(old) {
            return false;
        }
        let (gone, kept): (Vec<Task>, Vec<Task>) = std::mem::take(&mut self.data.tasks).into_iter().partition(old);
        self.data.tasks = kept;
        self.file(gone);
        true
    }

    /// Adds these to the archive (saved), and drops the projects left with nothing on the board.
    fn file(&mut self, mut gone: Vec<Task>) {
        gone.sort_by(|a, b| a.done_at.unwrap_or(0.0).total_cmp(&b.done_at.unwrap_or(0.0)));
        let mut archive = self.load_archive();
        archive.extend(gone);
        let over = archive.len().saturating_sub(ARCHIVE_KEEP);
        archive.drain(..over);
        self.archived_count = archive.len();
        self.save_archive(&archive);
        let tasks = &self.data.tasks;
        self.data.projects.retain(|p| tasks.iter().any(|t| t.project == p.name));
    }

    /// The periodic sweep: done tasks whose day ran out leave the board, and the pages hear of it.
    pub fn tidy(&mut self) {
        if self.sweep(now()) {
            self.changed();
        }
    }

    /// The archive, newest first: every task whose id, title, project or owner holds `q` (any case), at most `limit`.
    pub fn archived(&self, q: &str, limit: usize) -> Vec<Task> {
        if self.archived_count == 0 || limit == 0 {
            return vec![];
        }
        let q = q.trim().to_lowercase();
        let archive = self.load_archive();
        archive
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

    fn index(&self, tid: &str) -> Option<usize> {
        let tid = norm(tid);
        self.data.tasks.iter().position(|t| t.id == tid)
    }

    /// The index of a task on the board, bringing it back from the archive first when it is there.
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

    /// Whether the board or its archive has this id.
    pub fn knows(&self, tid: &str) -> bool {
        let id = norm(tid);
        self.find(&id).is_some()
            || (self.archived_count > 0 && self.load_archive().iter().any(|t| t.id == id))
    }

    /// A task by its id ("#55", "55" or "t3").
    pub fn find(&self, tid: &str) -> Option<&Task> {
        self.index(tid).map(|i| &self.data.tasks[i])
    }

    fn found(&self, tid: &str) -> Result<usize> {
        self.index(tid).ok_or_else(|| missing(tid))
    }

    fn project(&mut self, name: &str) -> &mut Project {
        let i = match self.data.projects.iter().position(|p| p.name == name) {
            Some(i) => i,
            None => {
                self.data.projects.push(Project { name: name.into(), color: None, paused: false });
                self.data.projects.len() - 1
            }
        };
        &mut self.data.projects[i]
    }

    fn last(&self, owner: &str) -> u64 {
        self.data.tasks.iter().filter(|t| t.owner == owner).map(|t| t.pos).max().unwrap_or(0)
    }

    /// Adds an item: with `tid` it keeps that #NN, else it takes the next #NN (numbered) or tNN. Fails on a taken id or an unknown state.
    pub fn add(&mut self, new: NewTask) -> Result<Task> {
        let NewTask { title, project, owner, state, worker, numbered, tid, note } = new;
        valid(state)?;
        let id = if let Some(tid) = tid {
            // seimei's own number for it (a summon whose task starts with #NN): the count goes on after it.
            if self.find(tid).is_some() {
                return Err(Error::Invalid(format!("{tid} is on the board already")));
            }
            if self.knows(tid) {
                return Err(Error::Invalid(format!("{tid} is archived: an update brings it back")));
            }
            let n: u64 = tid.trim_start_matches('#').parse().map_err(|_| Error::Invalid(format!("{tid} is no #NN")))?;
            self.data.next = self.data.next.max(n + 1);
            tid.to_string()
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
        let note_manual = note.is_some();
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
            note,
            note_manual,
            drift_reminded: None,
            other: Map::new(),
        };
        self.data.tasks.push(t.clone());
        self.trim(project);
        self.changed();
        Ok(t)
    }

    /// Changes any of title, project, owner, worker ("" unlinks) and state.
    pub fn update(&mut self, tid: &str, fields: &Fields) -> Result<Task> {
        if let Some(s) = &fields.state {
            valid(s)?;
        }
        let i = self.live(tid)?;
        if *fields == Fields::default() {
            self.data.tasks[i].asked = Some(now());
        }
        if let Some(o) = fields.owner.as_deref().filter(|o| *o != self.data.tasks[i].owner) {
            // To the end of its new owner's queue.
            self.data.tasks[i].pos = self.last(o) + 1;
        }
        let t = &mut self.data.tasks[i];
        for (field, new) in
            [(&mut t.title, &fields.title), (&mut t.project, &fields.project), (&mut t.owner, &fields.owner)]
        {
            if let Some(v) = new {
                *field = v.clone();
            }
        }
        if let Some(w) = &fields.worker {
            let w = Some(w.clone()).filter(|w| !w.is_empty());
            if w != t.worker {
                t.linked = w.as_ref().map(|_| now());
                t.worker = w;
                t.wstate = None;
            }
        }
        if let Some(s) = &fields.state {
            set_state(t, s);
        }
        if let Some(raw) = &fields.note {
            t.note = clean_note(raw);
            t.note_manual = t.note.is_some();
        }
        t.updated = now();
        let t = t.clone();
        if fields.project.as_deref().is_some_and(|p| !p.is_empty()) {
            self.project(&t.project);
        }
        self.trim(&t.project);
        // An old done one goes back to the archive here.
        self.changed();
        Ok(t)
    }

    /// Makes the project if it is new. An empty color clears it.
    pub fn set_project(&mut self, name: &str, paused: Option<bool>, color: Option<&str>) -> Project {
        let p = self.project(name);
        if let Some(paused) = paused {
            p.paused = paused;
        }
        if let Some(c) = color {
            p.color = Some(c.to_string()).filter(|c| !c.is_empty());
        }
        let p = p.clone();
        self.changed();
        p
    }

    /// Drops a task for good (one that will not be done); a project left empty goes with it.
    pub fn remove(&mut self, tid: &str) -> Result<Task> {
        let i = self.live(tid)?;
        let t = self.data.tasks.remove(i);
        self.trim(&t.project);
        self.changed();
        Ok(t)
    }

    /// Marks multiple tasks done in one save; returns updated tasks and ids not found.
    pub fn done_many(&mut self, ids: &[String], note: Option<&str>) -> Result<(Vec<Task>, Vec<String>)> {
        let mut updated = vec![];
        let mut missing_ids = vec![];
        let mut touched_projects = vec![];
        let at = now();
        for raw in ids {
            match self.live(raw) {
                Ok(i) => {
                    let t = &mut self.data.tasks[i];
                    set_state(t, "done");
                    if let Some(n) = note {
                        t.note = clean_note(n);
                        t.note_manual = t.note.is_some();
                    }
                    t.updated = at;
                    if !touched_projects.contains(&t.project) {
                        touched_projects.push(t.project.clone());
                    }
                    updated.push(t.clone());
                }
                Err(_) => missing_ids.push(raw.clone()),
            }
        }
        if updated.is_empty() {
            return Err(missing(missing_ids.first().map_or("", String::as_str)));
        }
        for p in &touched_projects {
            self.trim(p);
        }
        self.changed();
        Ok((updated, missing_ids))
    }

    /// Removes multiple tasks in one save; returns removed tasks, emptied projects, and ids not found.
    pub fn remove_many(&mut self, ids: &[String]) -> Result<(Vec<Task>, Vec<String>, Vec<String>)> {
        let mut removed = vec![];
        let mut missing_ids = vec![];
        let mut touched_projects = vec![];
        for raw in ids {
            match self.live(raw) {
                Ok(i) => {
                    let t = self.data.tasks.remove(i);
                    if !touched_projects.contains(&t.project) {
                        touched_projects.push(t.project.clone());
                    }
                    removed.push(t);
                }
                Err(_) => missing_ids.push(raw.clone()),
            }
        }
        if removed.is_empty() {
            return Err(missing(missing_ids.first().map_or("", String::as_str)));
        }
        for p in &touched_projects {
            self.trim(p);
        }
        let emptied: Vec<String> = touched_projects
            .into_iter()
            .filter(|p| !self.data.projects.iter().any(|proj| &proj.name == p))
            .collect();
        self.changed();
        Ok((removed, emptied, missing_ids))
    }

    /// The user ticks one of their own items off on the phone, or back on.
    pub fn tick(&mut self, tid: &str, done: bool) -> Result<Task> {
        let i = self.live(tid)?;
        if self.data.tasks[i].owner != YOU {
            return Err(Error::Refused("Only your own tasks tick off here".into()));
        }
        self.update(tid, &Fields { state: Some(if done { "done" } else { "open" }.into()), ..Fields::default() })
    }

    /// Puts these tasks first in their owners' queues, in this order; the rest keep theirs after them.
    pub fn order(&mut self, ids: &[String]) -> Result<Vec<Task>> {
        let mut picked: Vec<usize> = vec![];
        for id in ids {
            let i = self.found(id)?;
            if !picked.contains(&i) {
                picked.push(i);
            }
        }
        let mut owners: Vec<String> = vec![];
        for &i in &picked {
            let o = &self.data.tasks[i].owner;
            if !owners.contains(o) {
                owners.push(o.clone());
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

    // ---------- following the shikigami ----------

    fn current_index(&self, worker: &str) -> Option<usize> {
        // Of those linked to it and not done, the one it is followed on (seimei may queue its next task on it early:
        // that one takes over once this one is done or shipped), else the one linked last. On a tie, the first.
        let key = |t: &Task| (!t.shipped, t.wstate.is_some(), t.linked.unwrap_or(t.created));
        let mut best: Option<usize> = None;
        for (i, t) in self.data.tasks.iter().enumerate() {
            if t.worker.as_deref() != Some(worker) || t.state == "done" {
                continue;
            }
            if best.is_none_or(|b| key(t).partial_cmp(&key(&self.data.tasks[b])) == Some(std::cmp::Ordering::Greater)) {
                best = Some(i);
            }
        }
        best
    }

    /// The task a shikigami works on.
    pub fn current(&self, worker: &str) -> Option<&Task> {
        self.current_index(worker).map(|i| &self.data.tasks[i])
    }

    /// Snapshot of every worker's current open task `(id, title)` in a single pass.
    pub fn current_map(&self) -> std::collections::HashMap<String, (String, String)> {
        let key = |t: &Task| (!t.shipped, t.wstate.is_some(), t.linked.unwrap_or(t.created));
        let mut best: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for (i, t) in self.data.tasks.iter().enumerate() {
            let Some(w) = t.worker.as_deref() else { continue };
            if t.state == "done" {
                continue;
            }
            match best.get(w) {
                Some(&b) if key(t).partial_cmp(&key(&self.data.tasks[b])) != Some(std::cmp::Ordering::Greater) => {}
                _ => {
                    best.insert(w, i);
                }
            }
        }
        best.into_iter()
            .map(|(w, i)| {
                let t = &self.data.tasks[i];
                (w.to_string(), (t.id.clone(), t.title.clone()))
            })
            .collect()
    }

    /// A new shikigami's task: the one `link` names, or one of its own.
    /// A `task` that starts with seimei's #NN takes that item, wherever it is: live, done (it opens again) or archived (it comes back).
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
            if self.data.tasks[i].owner != owner {
                self.data.tasks[i].pos = self.last(owner) + 1;
            }
            let t = &mut self.data.tasks[i];
            t.worker = Some(worker.into());
            t.linked = Some(now());
            t.wstate = None;
            t.owner = owner.into();
            t.steps.clear();
            if t.state == "done" {
                set_state(t, "open");
            }
            t.updated = now();
            let t = t.clone();
            self.changed();
            return Ok(t);
        }
        let number = NUMBER.captures(task).map(|c| format!("#{}", &c[1]));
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

    /// A shikigami changed state: its task follows (once per change, so seimei's own edits stand until the next).
    pub fn follow(&mut self, worker: &str, wstate: &str) {
        self.follow_with_note(worker, wstate, None);
    }

    /// A shikigami changed state: its task follows, and non-manual notes reflect its latest summary or question.
    pub fn follow_with_note(&mut self, worker: &str, wstate: &str, auto_note: Option<&str>) {
        let Some(i) = self.current_index(worker) else { return };
        let t = &mut self.data.tasks[i];
        let state_same = t.wstate.as_deref() == Some(wstate);
        let cleaned = auto_note.and_then(clean_note);
        let next_state = follows(wstate);
        let target = if t.shipped { t.state.as_str() } else { next_state.unwrap_or(t.state.as_str()) };
        let note_change = !t.note_manual
            && match target {
                "review" | "asks" | "paused" => cleaned.is_some() && t.note != cleaned,
                "running" => t.note.is_some(),
                _ => false,
            };
        if state_same && !note_change {
            return;
        }
        t.wstate = Some(wstate.into());
        // A shipped item waits for seimei's check: whatever its shikigami does after, it stays in review.
        if let Some(state) = next_state.filter(|s| *s != t.state && !t.shipped) {
            set_state(t, state);
            t.updated = now();
        }
        if !t.note_manual {
            match t.state.as_str() {
                "review" | "asks" | "paused" => {
                    if let Some(n) = cleaned {
                        t.note = Some(n);
                    }
                }
                "running" => {
                    t.note = None;
                }
                _ => {}
            }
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

    /// A shikigami moves on to one of its own queued items: that one runs and follows it; what it worked on before goes back to the queue, unless it was shipped.
    pub fn start(&mut self, worker: &str, name: &str, wstate: &str, tid: &str) -> Result<Task> {
        let i = self.own(name, tid)?;
        let at = now();
        self.unlink_others(worker, i, at);
        let t = &mut self.data.tasks[i];
        (t.worker, t.linked, t.wstate, t.updated) = (Some(worker.into()), Some(at), Some(wstate.into()), at);
        set_state(t, follows(wstate).unwrap_or("running"));
        let t = t.clone();
        self.changed();
        Ok(t)
    }

    /// seimei sends a shikigami on to `tid` (a message's task_id): it runs and follows the shikigami at once, wherever it was (queued, done, archived); what the shikigami worked on before goes back to the queue, unless it is in review.
    pub fn give(&mut self, worker: &str, owner: &str, tid: &str) -> Result<Task> {
        let i = self.live(tid)?;
        let at = now();
        self.unlink_others(worker, i, at);
        if self.data.tasks[i].owner != owner {
            self.data.tasks[i].pos = self.last(owner) + 1;
        }
        let t = &mut self.data.tasks[i];
        // The message starts a turn: followed as running, it is the current item from now on.
        let wstate = Some("running".into());
        (t.worker, t.linked, t.wstate, t.updated, t.owner) = (Some(worker.into()), Some(at), wstate, at, owner.into());
        set_state(t, "running");
        let t = t.clone();
        self.changed();
        Ok(t)
    }

    /// What else the shikigami worked on goes back to the queue, unless it is in review: one item at a time.
    fn unlink_others(&mut self, worker: &str, keep: usize, at: f64) {
        for (j, o) in self.data.tasks.iter_mut().enumerate() {
            if j != keep && o.worker.as_deref() == Some(worker) && o.state != "done" && o.state != "review" {
                (o.worker, o.linked, o.wstate, o.updated) = (None, None, None, at);
                set_state(o, "open");
            }
        }
    }

    /// A shikigami deployed or delivered one of its items: it waits in review for seimei's check.
    pub fn ship(&mut self, worker: &str, name: &str, tid: &str) -> Result<Task> {
        let i = self.own(name, tid)?;
        let t = &mut self.data.tasks[i];
        if t.worker.is_none() {
            (t.worker, t.linked) = (Some(worker.into()), Some(now()));
        }
        set_state(t, "review");
        (t.shipped, t.updated) = (true, now());
        let t = t.clone();
        self.changed();
        Ok(t)
    }

    fn apply_step(&mut self, i: usize, sid: &str, title: Option<&str>, state: Option<&str>) {
        let steps = &mut self.data.tasks[i].steps;
        let at = steps.iter().position(|s| s.id == sid);
        let known = |s: Option<&str>| s.filter(|s| STEP_STATES.contains(s)).map(String::from);
        match (state, at) {
            (Some("deleted"), Some(j)) => _ = steps.remove(j),
            (Some("deleted"), None) => {}
            (_, None) => {
                let Some(title) = title else { return };
                let state = known(state).unwrap_or_else(|| "pending".into());
                steps.push(Step { id: sid.into(), title: title.into(), state });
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

    /// The shikigami's todo list changed: a step was added (TaskCreate), moved on, renamed or dropped (TaskUpdate).
    pub fn step(&mut self, worker: &str, sid: &str, title: Option<&str>, state: Option<&str>) {
        let Some(i) = self.current_index(worker) else { return };
        self.apply_step(i, sid, title, state);
        self.changed();
    }

    /// Replaces the shikigami's numbered plan steps `p1..pN` in a single board save and flash.
    pub fn set_plan_steps(&mut self, worker: &str, entries: &[(&str, &str)]) {
        let Some(i) = self.current_index(worker) else { return };
        for (idx, &(title, state)) in entries.iter().enumerate() {
            self.apply_step(i, &format!("p{}", idx + 1), Some(title), Some(state));
        }
        self.data.tasks[i].steps.retain(|st| {
            !st.id.strip_prefix('p').and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| n > entries.len())
        });
        self.changed();
    }

    /// Where the board and the shikigami disagree, as one line for seimei; None when they agree.
    /// An item marked as worked on that nobody works on goes back to the queue (one whose shikigami is gone loses it too).
    /// `workers`:
    /// id, name and state of each.
    pub fn drift(&mut self, workers: &[(String, String, String)], at: f64) -> Option<String> {
        let worker_map: std::collections::HashMap<&str, (&str, &str)> =
            workers.iter().map(|(id, name, st)| (id.as_str(), (name.as_str(), st.as_str()))).collect();
        let active_workers: std::collections::HashSet<&str> = self
            .data
            .tasks
            .iter()
            .filter(|t| matches!(t.state.as_str(), "running" | "asks" | "open"))
            .filter_map(|t| t.worker.as_deref())
            .collect();
        let mut out = vec![];
        let mut live_drifting: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (wid, name, state) in workers {
            // One open on the server is the user's to drive: it needs no task.
            if LIVE.contains(&state.as_str()) && state != "laptop" && !active_workers.contains(wid.as_str()) {
                live_drifting.insert(wid.clone());
                let due = match self.worker_drift.get(wid) {
                    Some((prev, last)) => prev != state || at - *last >= DRIFT_REMIND,
                    None => true,
                };
                if due {
                    let does = if state == "asking" { "asks" } else { "works" };
                    out.push(format!("shikigami {name} ({wid}) {does} with no open task"));
                    self.worker_drift.insert(wid.clone(), (state.clone(), at));
                }
            }
        }
        self.worker_drift.retain(|wid, _| live_drifting.contains(wid));
        let mut moved = false;
        let mut reminded = false;
        for t in &mut self.data.tasks {
            if let Some(w) = t.worker.clone().filter(|_| t.state == "running" || t.state == "asks") {
                let why = match worker_map.get(w.as_str()) {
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
            if t.state == "review" && at - since > REVIEW_STALE {
                let due = t.drift_reminded.is_none_or(|r| at - r >= DRIFT_REMIND);
                if due {
                    let note = t.note.as_deref().map(|n| format!(" [{n}]")).unwrap_or_default();
                    out.push(format!("{} has waited for review {:.0} h{note}", t.id, (at - since) / 3600.0));
                    t.drift_reminded = Some(at);
                    reminded = true;
                }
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

    /// Paused items nobody touched for PAUSED_STALE (paused ones, and the live ones of a paused project), as one line for seimei to ask the user whether they are dead; each once, and not after the user kept it (both mark it asked).
    /// None when there are none.
    pub fn stale_note(&mut self, at: f64) -> Option<String> {
        let held: Vec<String> = self.data.projects.iter().filter(|p| p.paused).map(|p| p.name.clone()).collect();
        let mut out = vec![];
        for t in &mut self.data.tasks {
            let parked = t.state == "paused" || (t.state != "done" && held.contains(&t.project));
            if parked && at - touched(t) > PAUSED_STALE && t.asked.is_none() {
                t.asked = Some(at);
                let days = ((at - touched(t)) / 86400.0) as u64;
                let note = t.note.as_deref().map(|n| format!(" [{n}]")).unwrap_or_default();
                out.push(format!("{} {} ({}, {days} days){note}", t.id, t.title, t.project));
            }
        }
        if out.is_empty() {
            return None;
        }
        self.save();
        Some(format!(
            "[seimei] Paused and untouched for 3+ days: {}. Ask the user whether they are dead (remove them) or still \
             wanted (an update with just the id keeps one, and it is not asked about again).",
            out.join("; ")
        ))
    }

    fn trim(&mut self, project: &str) {
        let mut done: Vec<(f64, usize)> = (self.data.tasks.iter().enumerate())
            .filter(|(_, t)| t.project == project && t.state == "done")
            .map(|(i, t)| (t.done_at.unwrap_or(0.0), i))
            .collect();
        if done.len() > DONE_KEEP {
            done.sort_by(|a, b| a.0.total_cmp(&b.0));
            let drop: std::collections::HashSet<usize> = done[..done.len() - DONE_KEEP].iter().map(|d| d.1).collect();
            let mut gone = vec![];
            for (i, t) in std::mem::take(&mut self.data.tasks).into_iter().enumerate() {
                if drop.contains(&i) { gone.push(t) } else { self.data.tasks.push(t) }
            }
            self.file(gone);
        }
        // A project with no tasks left goes too.
        let used: std::collections::HashSet<&str> = self.data.tasks.iter().map(|t| t.project.as_str()).collect();
        self.data.projects.retain(|p| used.contains(p.name.as_str()));
    }

    /// Each owner's next item: their first open task in queue order.
    pub fn nexts(&self) -> Vec<String> {
        let mut by_pos: Vec<&Task> = self.data.tasks.iter().collect();
        by_pos.sort_by_key(|t| t.pos);
        let mut owners: Vec<&str> = vec![];
        let mut out = vec![];
        for t in by_pos.into_iter().filter(|t| t.state == "open") {
            if !owners.contains(&t.owner.as_str()) {
                owners.push(&t.owner);
                out.push(t.id.clone());
            }
        }
        out
    }

    /// The board for the dispatcher: per project as a timeline, the few done today first, then live work (review, the current item, the queue); what is older sits in the archive, as a count.
    pub fn text(&self, done_too: bool) -> String {
        let nexts = self.nexts();
        let at = now();
        let mut out = vec![];
        for p in &self.data.projects {
            let ts: Vec<&Task> = self.data.tasks.iter().filter(|t| t.project == p.name).collect();
            let mut live: Vec<&Task> = ts.iter().copied().filter(|t| t.state != "done").collect();
            if live.is_empty() && !done_too {
                continue;
            }
            let mut ended: Vec<&Task> = ts.iter().copied().filter(|t| t.state == "done").collect();
            ended.sort_by(|a, b| b.done_at.unwrap_or(0.0).total_cmp(&a.done_at.unwrap_or(0.0)));
            let paused = if p.paused { " (paused)" } else { "" };
            let color = p.color.as_ref().map(|c| format!(" [color {c}]")).unwrap_or_default();
            out.push(format!("{}{paused}{color}", p.name));
            if !ended.is_empty() && done_too {
                // The latest five, oldest first, so the line runs into the current item below
                let names: Vec<String> = ended.iter().take(5).rev().map(|t| format!("{} {}", t.id, t.title)).collect();
                let more = if ended.len() > 5 { format!("(+{} earlier) ", ended.len() - 5) } else { String::new() };
                out.push(format!("  done today: {more}{}", names.join("; ")));
            }
            live.sort_by_key(|t| (rank(&t.state), t.pos));
            for t in live {
                let next = if nexts.contains(&t.id) { " (next)" } else { "" };
                let worker = t.worker.as_ref().map(|w| format!(", shikigami {w}")).unwrap_or_default();
                let done = t.steps.iter().filter(|s| s.state == "completed").count();
                let steps =
                    if t.steps.is_empty() { String::new() } else { format!(", {done}/{} steps", t.steps.len()) };
                let parked = t.state == "paused" || p.paused;
                let idle = at - touched(t);
                // Once asked about or kept, it is quiet here too.
                let stale = if parked && idle > PAUSED_STALE && t.asked.is_none() {
                    format!(", untouched {} days", (idle / 86400.0) as u64)
                } else {
                    String::new()
                };
                let note = t.note.as_deref().map(|n| format!(" [{n}]")).unwrap_or_default();
                out.push(format!(
                    "  {} {}{next}: {} ({} #{}{worker}{steps}{stale}){note}",
                    t.id, t.state, t.title, t.owner, t.pos
                ));
            }
        }
        if done_too && self.archived_count > 0 {
            out.push(format!(
                "Archived: {} done more than a day ago (action archive, q to search).",
                self.archived_count
            ));
        }
        if out.is_empty() { "The board is empty.".into() } else { out.join("\n") }
    }

    /// One-line summary of paused board items and paused projects for post-compaction recall.
    pub fn paused_line(&self) -> Option<String> {
        let held: Vec<&str> = self.data.projects.iter().filter(|p| p.paused).map(|p| p.name.as_str()).collect();
        let mut items: Vec<String> = self
            .data
            .tasks
            .iter()
            .filter(|t| t.state == "paused")
            .map(|t| format!("{} ({})", t.id, t.project))
            .collect();
        for name in held {
            items.push(format!("project:{name}"));
        }
        (!items.is_empty()).then(|| items.join(", "))
    }

    /// seimei's tasks tool: (text, is_error).
    pub fn tool(&mut self, a: &Value) -> (String, bool) {
        match self.act(a) {
            Ok(text) => (text, false),
            Err(e) => (e.to_string(), true),
        }
    }

    fn act(&mut self, a: &Value) -> Result<String> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Args {
            action: String,
            id: Option<String>,
            ids: Option<Vec<Value>>,
            title: Option<String>,
            project: Option<String>,
            name: Option<String>,
            owner: Option<String>,
            worker: Option<String>,
            state: Option<String>,
            note: Option<String>,
            numbered: Option<bool>,
            paused: Option<bool>,
            color: Option<String>,
            q: Option<String>,
        }
        let p: Args = serde_json::from_value(a.clone()).unwrap_or_default();
        fn non_empty(o: &Option<String>) -> Option<&str> {
            o.as_deref().filter(|v| !v.is_empty())
        }
        let need = |what: &str| Err(Error::Invalid(what.into()));
        let fields = |state| Fields {
            title: p.title.clone(),
            project: p.project.clone(),
            owner: p.owner.clone(),
            worker: p.worker.clone(),
            state,
            note: p.note.clone(),
        };
        let miss_note = |m: &[String]| {
            if m.is_empty() { String::new() } else { format!(" (not found: {})", m.join(", ")) }
        };
        let plural = |n: usize| if n == 1 { "task" } else { "tasks" };
        match p.action.as_str() {
            "add" => {
                let (Some(title), Some(project), Some(owner)) =
                    (non_empty(&p.title), non_empty(&p.project), non_empty(&p.owner))
                else {
                    return need("add needs title, project and owner.");
                };
                let t = self.add(NewTask {
                    state: non_empty(&p.state).unwrap_or("open"),
                    worker: non_empty(&p.worker),
                    numbered: p.numbered.unwrap_or(true),
                    note: non_empty(&p.note),
                    ..NewTask::new(title, project, owner)
                })?;
                Ok(format!("Added {} {} ({}, {}, {}).", t.id, t.title, t.project, t.owner, t.state))
            }
            "update" => {
                let Some(id) = non_empty(&p.id) else { return need("update needs an id.") };
                let t = self.update(id, &fields(p.state.clone()))?;
                Ok(format!("{} {}: {} ({}, {}).", t.id, t.title, t.state, t.project, t.owner))
            }
            "done" => {
                if p.ids.is_some() {
                    let ids = parse_ids(p.id.as_deref(), p.ids.as_deref());
                    if ids.is_empty() {
                        return need("done needs an id.");
                    }
                    let (done, missing_ids) = self.done_many(&ids, p.note.as_deref())?;
                    let shown: Vec<String> = done.iter().map(|t| format!("{} {}", t.id, t.title)).collect();
                    return Ok(format!(
                        "Done {} {}: {}{}.",
                        done.len(),
                        plural(done.len()),
                        shown.join(", "),
                        miss_note(&missing_ids)
                    ));
                }
                let Some(id) = non_empty(&p.id) else { return need("done needs an id.") };
                let t = self.update(id, &fields(Some("done".into())))?;
                Ok(format!("{} {}: {} ({}, {}).", t.id, t.title, t.state, t.project, t.owner))
            }
            "remove" => {
                if p.ids.is_some() {
                    let ids = parse_ids(p.id.as_deref(), p.ids.as_deref());
                    if ids.is_empty() {
                        return need("remove needs an id.");
                    }
                    let (removed, emptied, missing_ids) = self.remove_many(&ids)?;
                    let shown: Vec<String> = removed.iter().map(|t| format!("{} {}", t.id, t.title)).collect();
                    let gone = if emptied.is_empty() {
                        String::new()
                    } else {
                        format!("; emptied projects: {}", emptied.join(", "))
                    };
                    return Ok(format!(
                        "Removed {} {}: {}{gone}{}.",
                        removed.len(),
                        plural(removed.len()),
                        shown.join(", "),
                        miss_note(&missing_ids)
                    ));
                }
                let Some(id) = non_empty(&p.id) else { return need("remove needs an id.") };
                let t = self.remove(id)?;
                let gone = if self.data.projects.iter().any(|pr| pr.name == t.project) {
                    String::new()
                } else {
                    format!("; {} is empty and left the board", t.project)
                };
                Ok(format!("Removed {} {}{gone}.", t.id, t.title))
            }
            "order" => {
                let ids = parse_ids(p.id.as_deref(), p.ids.as_deref());
                if ids.is_empty() {
                    return need("order needs ids.");
                }
                let mut owners: Vec<String> = vec![];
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
                        let ids: Vec<&str> = q.iter().map(|t| t.id.as_str()).collect();
                        format!("{o}: {}", ids.join(", "))
                    })
                    .collect();
                Ok(format!("Queues now: {}.", queues.join("; ")))
            }
            "project" => {
                let Some(name) = non_empty(&p.name).or_else(|| non_empty(&p.project)) else {
                    return need("project needs a name.");
                };
                if !self.data.tasks.iter().any(|t| t.project == name) {
                    return need(&format!("No tasks in project {name}."));
                }
                let proj = self.set_project(name, p.paused, p.color.as_deref());
                let color = proj.color.map(|c| format!(", color {c}")).unwrap_or_default();
                Ok(format!("{}: {}{color}", proj.name, if proj.paused { "paused" } else { "active" }))
            }
            "archive" => {
                let q = non_empty(&p.q).unwrap_or("");
                let hits = self.archived(q, 30);
                if hits.is_empty() {
                    return Ok(if q.is_empty() {
                        "The archive is empty.".into()
                    } else {
                        format!("Nothing archived matches {q}.")
                    });
                }
                let rows: Vec<String> = hits
                    .iter()
                    .map(|t| {
                        let day = local_time(t.done_at.unwrap_or(t.updated), "%Y-%m-%d");
                        format!("{} {} ({}, {}, done {day})", t.id, t.title, t.project, t.owner)
                    })
                    .collect();
                Ok(rows.join("\n"))
            }
            _ => Ok(self.text(true)),
        }
    }
}

/// A task to add: by default open, unlinked and numbered (the next #NN; else the next tNN, or `tid`).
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

/// What an update changes; None leaves a field as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fields {
    pub title: Option<String>,
    pub project: Option<String>,
    pub owner: Option<String>,
    /// "" unlinks the shikigami.
    pub worker: Option<String>,
    pub state: Option<String>,
    /// "" clears the note.
    pub note: Option<String>,
}

fn parse_ids(id: Option<&str>, ids: Option<&[Value]>) -> Vec<String> {
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut push = |raw: &str| {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(norm(trimmed)) {
            out.push(trimmed.to_string());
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

/// Normalizes a resume note to one compact line, returning None when blank.
pub fn clean_note(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let flat = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = flat.trim_start_matches(['#', '>', '*', '-', ' ']).trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() <= NOTE_MAX {
        Some(trimmed.to_string())
    } else {
        Some(format!("{}…", crate::util::chars(trimmed, NOTE_MAX - 1)))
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
    t.done_at = (state == "done").then_some(at);
    t.state = state.into();
    t.since = Some(at);
    // Moved on: when it is parked or in review again, reminders start fresh.
    t.asked = None;
    t.drift_reminded = None;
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
        // Legacy tasks.json without note/note_manual/drift_reminded loads cleanly.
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

        // Worker finishing auto-populates 1-line note on review.
        b.follow_with_note("w1", "done", Some("## Done: built binary\nDetails on line 2"));
        assert_eq!(b.find("#1").unwrap().state, "review");
        assert_eq!(b.find("#1").unwrap().note.as_deref(), Some("Done: built binary"));
        assert!(!b.find("#1").unwrap().note_manual);
        assert!(b.text(false).contains("[Done: built binary]"), "{}", b.text(false));

        // Running again clears non-manual auto-note; asking sets question as note.
        b.follow_with_note("w1", "running", None);
        assert_eq!(b.find("#1").unwrap().note, None);
        b.follow_with_note("w1", "asking", Some("Deploy APK now?"));
        assert_eq!(b.find("#1").unwrap().state, "asks");
        assert_eq!(b.find("#1").unwrap().note.as_deref(), Some("Deploy APK now?"));

        // Manual note via tool is preserved across reload and never clobbered by auto-notes.
        let (text, err) = b.tool(&json!({"action": "update", "id": "#1", "note": "waiting on user OK to deploy"}));
        assert!(!err, "{text}");
        b = Board::open(&path, None);
        assert_eq!(b.find("#1").unwrap().note.as_deref(), Some("waiting on user OK to deploy"));
        assert!(b.find("#1").unwrap().note_manual);

        b.follow_with_note("w1", "stopped", Some("Stopped."));
        assert_eq!(b.find("#1").unwrap().state, "paused");
        assert_eq!(b.find("#1").unwrap().note.as_deref(), Some("waiting on user OK to deploy"));

        // Empty note clears manual flag so auto-notes resume.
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

        // First call past 2h emits drift with the task's note.
        let at1 = t0 + 3.0 * 3600.0;
        let d1 = b.drift(&[], at1).expect("first drift reminder");
        assert!(d1.contains("#1 has waited for review 3 h [waiting on APK install]"), "{d1}");

        // Immediate repeat within 12h is suppressed, even after reloading from disk.
        assert_eq!(b.drift(&[], at1 + 600.0), None);
        b = Board::open(&path, None);
        assert_eq!(b.drift(&[], at1 + 3600.0), None);

        // A new item crossing 2h triggers drift immediately without repeating #1.
        b.add(NewTask { state: "review", note: Some("needs check"), ..NewTask::new("Second", "app", "dev") }).unwrap();
        let t2 = b.find("#2").unwrap().since.unwrap();
        let at2 = t2 + 3.0 * 3600.0;
        // Keep at2 within 12h of at1.
        assert!(at2 - at1 < DRIFT_REMIND);
        let d2 = b.drift(&[], at2).expect("new item triggers drift");
        assert!(d2.contains("#2 has waited for review 3 h [needs check]"), "{d2}");
        assert!(!d2.contains("#1"), "{d2}");

        // After 12h, #1 reminds again.
        let d3 = b.drift(&[], at1 + DRIFT_REMIND + 60.0).expect("12h re-reminder");
        assert!(d3.contains("#1 has waited for review"), "{d3}");

        // Unlinked live worker is also deduplicated until state changes or 12h elapse.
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

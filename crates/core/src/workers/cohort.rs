//! Cohort arrival coalescing for batched and grouped shikigami.

use super::*;

pub const ARRIVAL_EACH: &str = "each";
pub const ARRIVAL_COHORT: &str = "cohort";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Cohort {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    pub members: Vec<String>,
    pub arrival: String,
    pub created: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_at: Option<f64>,
    #[serde(skip_serializing_if = "is_false")]
    pub fail_fast: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub settled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flush_reason: Option<String>,
    #[serde(skip)]
    pub building: bool,
}

pub(super) fn load_cohorts(path: &Path) -> Vec<Cohort> {
    let Some(Value::Array(arr)) = read_json(path) else { return vec![] };
    arr.into_iter().filter_map(|v| serde_json::from_value::<Cohort>(v).ok()).filter(|c| !c.id.is_empty()).collect()
}

pub(super) fn terminal_state(state: &str) -> bool {
    archive::ENDED.contains(&state) || matches!(state, "blocked" | "released")
}

fn is_fatal_error(event: &str, text: &str) -> bool {
    event == "failed" && (text.starts_with("Failed to start:") || text.starts_with("Session ended unexpectedly"))
}

pub fn normalize_arrival(arrival: Option<&str>, wait_all: bool) -> Result<&'static str, String> {
    match arrival.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(if wait_all { ARRIVAL_COHORT } else { ARRIVAL_EACH }),
        Some("each") => Ok(if wait_all { ARRIVAL_COHORT } else { ARRIVAL_EACH }),
        Some("cohort") => Ok(ARRIVAL_COHORT),
        Some(other) => Err(format!("arrival must be 'each' or 'cohort', not '{other}'")),
    }
}

impl Pool {
    pub fn cohorts(&self) -> Vec<Cohort> {
        self.cohorts.lock().unwrap().clone()
    }

    pub fn cohort(&self, id: &str) -> Option<Cohort> {
        let k = id.trim();
        self.cohorts.lock().unwrap().iter().find(|c| c.id.eq_ignore_ascii_case(k)).cloned()
    }

    pub fn cohort_for_worker(&self, worker_id: &str) -> Option<Cohort> {
        self.cohorts.lock().unwrap().iter().rev().find(|c| c.members.iter().any(|m| m == worker_id)).cloned()
    }

    pub fn cohort_holds_worker(&self, worker_id: &str) -> Option<String> {
        self.cohorts
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|c| !c.settled && c.arrival == ARRIVAL_COHORT && c.members.iter().any(|m| m == worker_id))
            .map(|c| c.id.clone())
    }

    pub(crate) fn cohort_begin_batch(
        &self,
        id: String,
        workspace_id: Option<String>,
        arrival: &str,
        timeout_secs: Option<f64>,
        fail_fast: bool,
    ) -> String {
        let at = now();
        let timeout_at = timeout_secs.filter(|&s| s > 0.0).map(|s| at + s);
        let mut g = self.cohorts.lock().unwrap();
        if let Some(c) = g.iter_mut().find(|c| c.id == id && !c.settled) {
            c.building = true;
            if c.workspace_id.is_none() {
                c.workspace_id = workspace_id;
            }
            if arrival == ARRIVAL_COHORT {
                c.arrival = ARRIVAL_COHORT.into();
            }
            if timeout_at.is_some() {
                c.timeout_at = timeout_at;
            }
            c.fail_fast |= fail_fast;
        } else {
            g.push(Cohort {
                id: id.clone(),
                workspace_id,
                members: vec![],
                arrival: arrival.into(),
                created: at,
                timeout_at,
                fail_fast,
                settled: false,
                flush_reason: None,
                building: true,
            });
        }
        drop(g);
        self.save_cohorts();
        if let Some(secs) = timeout_secs.filter(|&s| s > 0.0) {
            self.schedule_cohort_timeout(id.clone(), secs);
        }
        id
    }

    pub(crate) fn cohort_add_member(
        &self,
        cohort_id: &str,
        worker_id: &str,
        workspace_id: Option<String>,
        arrival: &str,
        timeout_secs: Option<f64>,
        fail_fast: bool,
    ) {
        let at = now();
        let timeout_at = timeout_secs.filter(|&s| s > 0.0).map(|s| at + s);
        let mut created_timer = None;
        {
            let mut g = self.cohorts.lock().unwrap();
            if let Some(c) = g.iter_mut().find(|c| c.id == cohort_id && !c.settled) {
                if !c.members.iter().any(|m| m == worker_id) {
                    c.members.push(worker_id.into());
                }
                if c.workspace_id.is_none() {
                    c.workspace_id = workspace_id;
                }
                if arrival == ARRIVAL_COHORT {
                    c.arrival = ARRIVAL_COHORT.into();
                }
                if c.timeout_at.is_none() && timeout_at.is_some() {
                    c.timeout_at = timeout_at;
                    created_timer = timeout_secs;
                }
                c.fail_fast |= fail_fast;
            } else {
                g.push(Cohort {
                    id: cohort_id.into(),
                    workspace_id,
                    members: vec![worker_id.into()],
                    arrival: arrival.into(),
                    created: at,
                    timeout_at,
                    fail_fast,
                    settled: false,
                    flush_reason: None,
                    building: false,
                });
                created_timer = timeout_secs;
            }
        }
        self.save_cohorts();
        if let Some(secs) = created_timer.filter(|&s| s > 0.0) {
            self.schedule_cohort_timeout(cohort_id.into(), secs);
        }
    }

    pub(crate) fn cohort_finish_batch(&self, cohort_id: &str) {
        let should_check = {
            let mut g = self.cohorts.lock().unwrap();
            if let Some(c) = g.iter_mut().find(|c| c.id == cohort_id && !c.settled) {
                c.building = false;
                !c.members.is_empty() && c.arrival == ARRIVAL_COHORT
            } else {
                false
            }
        };
        self.save_cohorts();
        if should_check {
            self.maybe_settle_cohort(cohort_id, false);
        }
    }

    fn schedule_cohort_timeout(&self, cohort_id: String, secs: f64) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        if let Some(me) = self.me.upgrade() {
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs_f64(secs)).await;
                me.flush_cohort(&cohort_id, "timeout");
            });
        }
    }

    pub(super) fn sweep_cohort_timeouts(&self) {
        let at = now();
        let due: Vec<String> = self
            .cohorts
            .lock()
            .unwrap()
            .iter()
            .filter(|c| {
                !c.settled && !c.building && c.arrival == ARRIVAL_COHORT && c.timeout_at.is_some_and(|t| at >= t)
            })
            .map(|c| c.id.clone())
            .collect();
        for id in due {
            self.flush_cohort(&id, "timeout");
        }
    }

    pub(super) fn cohort_on_worker_event(&self, worker_id: &str, event: &str, text: &str) {
        let matched: Option<(String, bool, bool)> = self
            .cohorts
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|c| !c.settled && c.arrival == ARRIVAL_COHORT && c.members.iter().any(|m| m == worker_id))
            .map(|c| (c.id.clone(), c.building, c.fail_fast));
        let Some((cohort_id, building, fail_fast)) = matched else { return };
        if building {
            return;
        }
        let fatal = is_fatal_error(event, text) || (fail_fast && matches!(event, "failed" | "blocked"));
        self.maybe_settle_cohort(&cohort_id, fatal);
    }

    fn maybe_settle_cohort(&self, cohort_id: &str, fatal: bool) {
        let snap = {
            let g = self.cohorts.lock().unwrap();
            g.iter().find(|c| c.id == cohort_id && !c.settled && !c.building && c.arrival == ARRIVAL_COHORT).cloned()
        };
        let Some(c) = snap else { return };
        if c.members.is_empty() {
            return;
        }
        let all_done = c.members.iter().all(|id| self.get(id).is_none_or(|w| terminal_state(&w.state())));
        if all_done {
            self.flush_cohort(cohort_id, "all_settled");
        } else if fatal {
            self.flush_cohort(cohort_id, "fatal");
        }
    }

    /// Settles an unsettled cohort and delivers ONE coalesced arrival turn to its parent orchestrator.
    pub fn flush_cohort(&self, cohort_id: &str, reason: &str) -> Option<String> {
        let cohort = {
            let mut g = self.cohorts.lock().unwrap();
            let c = g.iter_mut().find(|c| c.id == cohort_id && !c.settled)?;
            if c.members.is_empty() {
                c.settled = true;
                c.flush_reason = Some(reason.into());
                return None;
            }
            c.settled = true;
            c.building = false;
            c.flush_reason = Some(reason.into());
            c.clone()
        };
        self.save_cohorts();
        let (summary, ev) = self.build_cohort_summary(&cohort, reason);
        let all_quiet = cohort.members.iter().all(|id| self.get(id).is_some_and(|w| w.with_rec(|r| r.quiet)));
        if let Some(ws_id) = &cohort.workspace_id {
            if let Some(ws) = self.thread(ws_id) {
                ws.add(ev);
                self.changed_threads();
                self.spawn_workspace_delivery(ws_id.clone(), summary.clone(), !all_quiet);
            }
        } else {
            let _ = self.events.add(ev);
            self.notify(&summary, !all_quiet, Some(&format!("cohort:{}", cohort.id)));
        }
        Some(summary)
    }

    fn build_cohort_summary(&self, cohort: &Cohort, reason: &str) -> (String, Value) {
        let (mut done, mut failed, mut stopped, mut running) = (0usize, 0usize, 0usize, 0usize);
        let mut lines = vec![];
        let mut worker_rows = vec![];
        let workers_dir = self.state.join("workers");
        for id in &cohort.members {
            let Some(w) = self.get(id) else {
                lines.push(format!("- {id} [missing]"));
                continue;
            };
            let r = w.rec();
            match r.state.as_str() {
                "done" => done += 1,
                "failed" | "blocked" => failed += 1,
                "stopped" | "interrupted" | "released" => stopped += 1,
                _ => running += 1,
            }
            let raw = if !r.result.trim().is_empty() {
                r.result.trim().to_string()
            } else if !r.summary.trim().is_empty() {
                r.summary.trim().to_string()
            } else if let Some(b) = &r.blocked_reason {
                b.clone()
            } else {
                r.state.clone()
            };
            let body = if raw.chars().count() > 600 {
                let rp = workers_dir.join(format!("{}.report.md", r.id));
                let mut s = format!("{}...", chars(&raw, 600));
                if rp.is_file() {
                    s.push_str(&format!(" (Full report: {})", rp.display()));
                }
                s
            } else {
                raw
            };
            lines.push(format!("- {} ({}) [{}]: {}", r.name, r.id, r.state, body));
            worker_rows.push(json!({
                "id": r.id,
                "name": r.name,
                "state": r.state,
                "summary": first_line(&r.summary, 160),
            }));
        }
        let total = cohort.members.len();
        let mut stats = vec![format!("{done}/{total} done")];
        if failed > 0 {
            stats.push(format!("{failed} failed"));
        }
        if stopped > 0 {
            stats.push(format!("{stopped} stopped"));
        }
        if running > 0 {
            stats.push(format!("{running} still running"));
        }
        let early = if reason == "all_settled" { String::new() } else { format!("; flushed early: {reason}") };
        let head = format!("Cohort \"{}\" settled ({}{early}):", cohort.id, stats.join(", "));
        let summary = format!("{head}\n{}", lines.join("\n"));
        let mut ev = json!({
            "type": "worker",
            "event": "cohort_settled",
            "cohort": cohort.id,
            "total": total,
            "done": done,
            "failed": failed,
            "stopped": stopped,
            "running": running,
            "reason": reason,
            "workers": worker_rows,
            "text": chars(&summary, 4000),
        });
        if let Some(ws_id) = &cohort.workspace_id {
            ev["workspace_id"] = json!(ws_id);
        }
        (summary, ev)
    }

    pub(super) fn save_cohorts(&self) {
        let mut snap = self.cohorts.lock().unwrap().clone();
        // Keep recent cohorts bounded so state stays compact.
        if snap.len() > 200 {
            let drop_n = snap.len() - 200;
            snap.drain(..drop_n);
        }
        save_json_compact(&self.state.join("cohorts.json"), &snap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrival_normalization_and_fatal_detection() {
        assert_eq!(normalize_arrival(None, false).unwrap(), ARRIVAL_EACH);
        assert_eq!(normalize_arrival(None, true).unwrap(), ARRIVAL_COHORT);
        assert_eq!(normalize_arrival(Some("each"), false).unwrap(), ARRIVAL_EACH);
        assert_eq!(normalize_arrival(Some("each"), true).unwrap(), ARRIVAL_COHORT);
        assert_eq!(normalize_arrival(Some("cohort"), false).unwrap(), ARRIVAL_COHORT);
        assert!(normalize_arrival(Some("bogus"), false).is_err());
        assert!(is_fatal_error("failed", "Failed to start: missing bin"));
        assert!(is_fatal_error("failed", "Session ended unexpectedly."));
        assert!(!is_fatal_error("failed", "normal test failure"));
        assert!(!is_fatal_error("done", "Failed to start: ignored"));
    }
}

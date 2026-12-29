//! Account model/context plan from `[models]`.

use std::sync::OnceLock;

use crate::workers::{CONTEXTS, MODELS};

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub work: String,
    pub routine: String,
    pub quick: String,
    pub max_context: f64,
    pub fable: String,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            work: "opus".into(),
            routine: "sonnet".into(),
            quick: "haiku".into(),
            max_context: 1_000_000.0,
            fable: "claude-fable-5-2".into(),
        }
    }
}

static PLAN: OnceLock<Plan> = OnceLock::new();

pub fn from_config(models: Option<&toml::Table>) -> Plan {
    let mut p = Plan::default();
    let Some(t) = models else { return p };
    for (k, slot) in [("work", &mut p.work), ("routine", &mut p.routine), ("quick", &mut p.quick)] {
        match t.get(k).and_then(|v| v.as_str()) {
            Some(m) if MODELS.contains(&m) => *slot = m.into(),
            Some(m) => eprintln!("seimei: [models] {k} = {m:?} is not one of {}; using {slot}", MODELS.join(", ")),
            None => {}
        }
    }
    if let Some(m) = t.get("fable").and_then(|v| v.as_str()).filter(|m| !m.is_empty()) {
        p.fable = m.into();
    }
    if let Some(c) = t.get("context").and_then(|v| v.as_str()) {
        match CONTEXTS.iter().find(|x| x.0 == c) {
            Some(x) => p.max_context = x.1,
            None => eprintln!("seimei: [models] context = {c:?} is not one of {}", CONTEXTS.map(|x| x.0).join(", ")),
        }
    }
    p
}

pub fn set(p: Plan) {
    let _ = PLAN.set(p);
}

pub fn get() -> &'static Plan {
    PLAN.get_or_init(Plan::default)
}

impl Plan {
    pub fn contexts(&self) -> Vec<&'static str> {
        CONTEXTS.iter().filter(|c| c.1 <= self.max_context).map(|c| c.0).collect()
    }

    pub fn model_id(&self, model: &str) -> String {
        if model == "fable" { self.fable.clone() } else { model.into() }
    }

    pub fn model_guide(&self) -> String {
        let most = if self.work == self.routine {
            format!("{} for real work and routine jobs, {} for quick lookups", self.work, self.quick)
        } else {
            format!("{} for real work, {} for routine jobs, {} for quick lookups", self.work, self.routine, self.quick)
        };
        format!("{most}, fable for the hardest reasoning work")
    }

    pub fn context_guide(&self) -> String {
        match self.contexts()[..] {
            [only] => format!("where it compacts: {only}, the most the plan's models hold"),
            [a, b] => format!("where it compacts: {a} for most tasks; {b} only when the task really needs it"),
            [ref most @ .., last] => {
                let tail = most.iter().skip(most.len().saturating_sub(2)).copied().collect::<Vec<_>>().join(" or ");
                format!("where it compacts: {tail} for most tasks; {last} only when the task really needs it")
            }
            [] => String::new(),
        }
    }

    pub fn context_for(&self, tokens: i64) -> &'static str {
        let mut fits = CONTEXTS.iter().filter(|c| c.1 <= self.max_context);
        fits.clone().find(|c| (tokens as f64) < c.1 * 0.7).or_else(|| fits.next_back()).map_or("200k", |c| c.0)
    }
}

//! Unified harness registry for the built-in harness and `[agents.<name>]` entries (zero `acp:` prefix leaks).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::workers::{Agent, EFFORTS, MODELS, harness as builtin};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Builtin,
    Acp,
    Codex,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Capabilities {
    pub effort: bool,
    pub steer: bool,
    pub compact: bool,
    pub usage: bool,
    pub account: bool,
    pub resume: bool,
}

#[derive(Clone, Debug)]
pub struct HarnessEntry {
    pub id: String,
    pub label: String,
    pub(crate) protocol: Protocol,
    pub command: String,
    pub args: Vec<String>,
    pub models: Vec<String>,
    pub default_model: String,
    pub efforts: Vec<String>,
    pub default_effort: String,
    pub usage_command: Option<Vec<String>>,
    pub account_command: Option<String>,
    pub capabilities: Capabilities,
    pub usage_key: String,
    pub agent: Option<Agent>,
}

impl HarnessEntry {
    pub fn is_builtin(&self) -> bool {
        self.protocol == Protocol::Builtin
    }
    pub fn is_codex(&self) -> bool {
        self.protocol == Protocol::Codex
    }
    pub fn is_agy(&self) -> bool {
        self.usage_key == crate::agy::KIND && !self.is_builtin()
    }

    pub fn resolve_model(&self, requested: Option<&str>) -> Result<String, String> {
        let pick = requested.map(str::trim).filter(|m| !m.is_empty());
        if self.is_builtin() {
            return Ok(pick.map(String::from).unwrap_or_else(|| self.default_model.clone()));
        }
        if !self.models.is_empty() {
            return match pick {
                None => {
                    Ok(if self.default_model.is_empty() { self.models[0].clone() } else { self.default_model.clone() })
                }
                Some(m) if self.models.iter().any(|x| x == m) => Ok(m.into()),
                Some(_) => Err(format!("model for {} is one of {}", self.id, self.models.join(", "))),
            };
        }
        Ok(if !self.default_model.is_empty() { self.default_model.clone() } else { self.id.clone() })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id, "label": self.label, "models": self.models, "default_model": self.default_model,
            "effort": self.capabilities.effort, "efforts": self.efforts, "default_effort": self.default_effort,
            "capabilities": self.capabilities,
        })
    }
}

pub fn canonical_id(raw: &str) -> &str {
    let s = raw.trim();
    s.strip_prefix("acp:").unwrap_or(s)
}
pub fn is_builtin(raw: &str) -> bool {
    let id = canonical_id(raw);
    id.is_empty() || id == builtin::KIND
}

pub fn label_for(id: &str, command: Option<&str>) -> String {
    let id = canonical_id(id);
    if id.is_empty() || id == builtin::KIND {
        return builtin::TITLE.into();
    }
    if id == crate::agy::KIND || command.is_some_and(|c| crate::agy::is_binary(Path::new(c))) {
        return crate::agy::TITLE.into();
    }
    if id == crate::vibe::KIND || command.is_some_and(|c| crate::usage_cache::is_vibe_binary(Path::new(c))) {
        return "Vibe".into();
    }
    match id {
        "codex" => "Codex".into(),
        "vibe" => "Vibe".into(),
        "dsh" => "DSH".into(),
        "opencode" => "OpenCode".into(),
        _ => {
            let mut c = id.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    }
}

#[derive(Clone, Debug)]
pub struct HarnessRegistry {
    entries: Vec<HarnessEntry>,
    default_id: String,
    thread_id: String,
}

impl HarnessRegistry {
    pub fn build(
        agents: Option<&BTreeMap<String, Agent>>,
        default_harness: Option<&str>,
        thread_harness: Option<&str>,
    ) -> Self {
        let mut entries = Vec::with_capacity(1 + agents.map_or(0, BTreeMap::len));
        entries.push(HarnessEntry {
            id: builtin::KIND.into(),
            label: builtin::TITLE.into(),
            protocol: Protocol::Builtin,
            command: builtin::KIND.into(),
            args: Vec::new(),
            models: MODELS.map(String::from).to_vec(),
            default_model: crate::plan::get().work.clone(),
            efforts: EFFORTS.map(String::from).to_vec(),
            default_effort: String::new(),
            usage_command: None,
            account_command: None,
            capabilities: Capabilities {
                effort: true,
                steer: true,
                compact: true,
                usage: true,
                account: false,
                resume: true,
            },
            usage_key: builtin::KIND.into(),
            agent: None,
        });
        for (name, a) in agents.into_iter().flatten() {
            let is_agy = crate::agy::is_binary(Path::new(&a.command));
            let is_vibe = crate::usage_cache::is_vibe_binary(Path::new(&a.command));
            let label = a
                .label
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| label_for(name, Some(&a.command)));
            entries.push(HarnessEntry {
                id: name.clone(),
                label,
                protocol: if a.protocol == "codex" { Protocol::Codex } else { Protocol::Acp },
                command: a.command.clone(),
                args: a.args.clone(),
                models: a.models.clone(),
                default_model: a.model.clone().or_else(|| a.models.first().cloned()).unwrap_or_default(),
                efforts: a.efforts.clone(),
                default_effort: a.default_effort.clone().unwrap_or_default(),
                usage_command: a.usage_command.clone(),
                account_command: a.account_command.clone(),
                capabilities: Capabilities {
                    effort: !a.efforts.is_empty(),
                    steer: true,
                    compact: is_agy,
                    usage: a.usage,
                    account: a.account_command.is_some(),
                    resume: true,
                },
                usage_key: if is_agy {
                    crate::agy::KIND.into()
                } else if is_vibe {
                    crate::vibe::KIND.into()
                } else {
                    name.clone()
                },
                agent: Some(a.clone()),
            });
        }
        let pick = |raw: Option<&str>| {
            let id = raw.map(canonical_id).filter(|s| !s.is_empty())?;
            entries.iter().find(|e| e.id == id).map(|e| e.id.clone())
        };
        let default_id = pick(default_harness).unwrap_or_else(|| builtin::KIND.into());
        let thread_id = pick(thread_harness).unwrap_or_else(|| default_id.clone());
        Self { entries, default_id, thread_id }
    }

    pub fn entries(&self) -> &[HarnessEntry] {
        &self.entries
    }
    pub fn ids(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.id.clone()).collect()
    }
    pub fn default_id(&self) -> &str {
        &self.default_id
    }
    pub fn thread_id(&self) -> &str {
        &self.thread_id
    }
    pub fn agent(&self, raw: &str) -> Option<&Agent> {
        self.get(raw).and_then(|e| e.agent.as_ref())
    }
    pub fn get(&self, raw: &str) -> Option<&HarnessEntry> {
        let id = canonical_id(raw);
        let key = if id.is_empty() { builtin::KIND } else { id };
        self.entries.iter().find(|e| e.id == key)
    }
    pub fn usage_key(&self, raw: Option<&str>) -> String {
        let Some(raw) = raw.map(canonical_id).filter(|s| !s.is_empty()) else { return builtin::KIND.into() };
        self.get(raw).map_or_else(|| raw.into(), |e| e.usage_key.clone())
    }
    pub fn to_json(&self) -> Value {
        let mut items = Vec::with_capacity(self.entries.len());
        let mut list = Map::new();
        for e in &self.entries {
            let item = e.to_json();
            list.insert(e.id.clone(), item.clone());
            items.push(item);
        }
        json!({"default": self.default_id, "thread": self.thread_id, "items": items, "list": Value::Object(list)})
    }
}

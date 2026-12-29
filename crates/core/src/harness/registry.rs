//! First-class harness registry unifying the built-in harness and all configured `[agents.<name>]` entries.
//! Canonical harness ids never carry an `acp:` prefix; legacy `acp:<name>` strings are accepted silently on parse.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::workers::{Agent, EFFORTS, MODELS, harness as builtin};

/// Internal transport protocol; never exposed as an `acp:` prefix in user-facing APIs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Builtin,
    Acp,
    Codex,
}

/// Capabilities advertised by a harness entry for clients and runtime logic.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Capabilities {
    pub effort: bool,
    pub steer: bool,
    pub compact: bool,
    pub usage: bool,
    pub account: bool,
    pub resume: bool,
}

/// One registered harness entry (built-in or `[agents.<name>]`).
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
    /// Canonical usage bucket key (usually `id`, or `"agy"` when backed by the Antigravity CLI).
    pub usage_key: String,
    /// Underlying agent definition for non-builtin harnesses.
    pub agent: Option<Agent>,
}

impl HarnessEntry {
    pub fn is_builtin(&self) -> bool {
        self.protocol == Protocol::Builtin
    }

    pub fn is_agy(&self) -> bool {
        self.usage_key == crate::agy::KIND && !self.is_builtin()
    }

    /// Structured client-facing JSON item; never leaks `protocol` or an `acp:` prefix.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "label": self.label,
            "models": self.models,
            "default_model": self.default_model,
            "effort": self.capabilities.effort,
            "efforts": self.efforts,
            "default_effort": self.default_effort,
            "capabilities": self.capabilities,
        })
    }
}

/// Strip legacy `acp:` prefix and surrounding whitespace, returning the canonical harness id.
pub fn canonical_id(raw: &str) -> &str {
    let s = raw.trim();
    s.strip_prefix("acp:").unwrap_or(s)
}

/// Whether `raw` refers to the built-in default harness (empty or `harness::KIND`).
pub fn is_builtin(raw: &str) -> bool {
    let id = canonical_id(raw);
    id.is_empty() || id == builtin::KIND
}

/// Canonical display label for a harness id (with optional command path for binary-backed labels).
pub fn label_for(id: &str, command: Option<&str>) -> String {
    let id = canonical_id(id);
    if id.is_empty() || id == builtin::KIND {
        return builtin::TITLE.into();
    }
    if id == crate::agy::KIND || command.is_some_and(|c| crate::agy::is_binary(Path::new(c))) {
        return crate::agy::TITLE.into();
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

/// Unified registry of the built-in harness and all configured `[agents.<name>]` entries.
#[derive(Clone, Debug)]
pub struct HarnessRegistry {
    entries: Vec<HarnessEntry>,
    default_id: String,
    thread_id: String,
}

impl HarnessRegistry {
    /// Build a registry from configured agents and optional default/thread harness settings.
    pub fn build(
        agents: Option<&BTreeMap<String, Agent>>,
        default_harness: Option<&str>,
        thread_harness: Option<&str>,
    ) -> Self {
        let plan = crate::plan::get();
        let mut entries = Vec::with_capacity(1 + agents.map_or(0, BTreeMap::len));
        entries.push(HarnessEntry {
            id: builtin::KIND.into(),
            label: builtin::TITLE.into(),
            protocol: Protocol::Builtin,
            command: builtin::KIND.into(),
            args: Vec::new(),
            models: MODELS.iter().map(|s| (*s).to_string()).collect(),
            default_model: plan.work.clone(),
            efforts: EFFORTS.iter().map(|s| (*s).to_string()).collect(),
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
            let protocol = if a.protocol == "codex" { Protocol::Codex } else { Protocol::Acp };
            let label = a
                .label
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| label_for(name, Some(&a.command)));
            let default_model = a.model.clone().or_else(|| a.models.first().cloned()).unwrap_or_default();
            let efforts = a.efforts.clone();
            let default_effort = a.default_effort.clone().unwrap_or_default();
            let usage_key = if is_agy { crate::agy::KIND.into() } else { name.clone() };
            let capabilities = Capabilities {
                effort: !efforts.is_empty(),
                steer: !is_agy,
                compact: is_agy || protocol == Protocol::Codex,
                usage: a.usage,
                account: a.account_command.is_some(),
                resume: true,
            };
            entries.push(HarnessEntry {
                id: name.clone(),
                label,
                protocol,
                command: a.command.clone(),
                args: a.args.clone(),
                models: a.models.clone(),
                default_model,
                efforts,
                default_effort,
                usage_command: a.usage_command.clone(),
                account_command: a.account_command.clone(),
                capabilities,
                usage_key,
                agent: Some(a.clone()),
            });
        }

        let pick = |raw: Option<&str>| -> Option<String> {
            let id = raw.map(canonical_id).filter(|s| !s.is_empty())?;
            entries.iter().find(|e| e.id == id).map(|e| e.id.clone())
        };
        let default_id = pick(default_harness).unwrap_or_else(|| builtin::KIND.into());
        let thread_id = pick(thread_harness).unwrap_or_else(|| default_id.clone());
        HarnessRegistry { entries, default_id, thread_id }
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

    /// Resolve a canonical or legacy `acp:<name>` harness id; empty resolves to the built-in harness.
    pub fn get(&self, raw: &str) -> Option<&HarnessEntry> {
        let id = canonical_id(raw);
        let key = if id.is_empty() { builtin::KIND } else { id };
        self.entries.iter().find(|e| e.id == key)
    }

    /// Underlying agent definition for a non-builtin harness id (canonical or legacy `acp:<name>`).
    pub fn agent(&self, raw: &str) -> Option<&Agent> {
        self.get(raw).and_then(|e| e.agent.as_ref())
    }

    /// Usage bucket key for a harness id (canonical or legacy `acp:<name>`).
    pub fn usage_key(&self, raw: Option<&str>) -> String {
        let Some(raw) = raw.map(canonical_id).filter(|s| !s.is_empty()) else {
            return builtin::KIND.into();
        };
        if let Some(entry) = self.get(raw) {
            return entry.usage_key.clone();
        }
        raw.to_string()
    }

    /// Structured JSON for `/api/hello`, `/api/history`, and `/api/state`.
    pub fn to_json(&self) -> Value {
        let mut items = Vec::with_capacity(self.entries.len());
        let mut list = Map::new();
        for e in &self.entries {
            let item = e.to_json();
            list.insert(e.id.clone(), item.clone());
            items.push(item);
        }
        json!({
            "default": self.default_id,
            "thread": self.thread_id,
            "items": items,
            "list": Value::Object(list),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_canonicalizes_ids_and_omits_acp_prefix() {
        let mut agents = BTreeMap::new();
        agents.insert(
            "codex".into(),
            Agent {
                command: "codex".into(),
                protocol: "codex".into(),
                model: Some("gpt-5.4".into()),
                models: vec!["gpt-5.4".into()],
                usage: true,
                ..Agent::default()
            },
        );
        agents.insert(
            "gem".into(),
            Agent {
                command: "/usr/local/bin/agy".into(),
                protocol: "acp".into(),
                account_command: Some("agy-pool".into()),
                usage: true,
                ..Agent::default()
            },
        );
        let reg = HarnessRegistry::build(Some(&agents), Some("acp:codex"), None);
        assert_eq!(reg.default_id(), "codex");
        assert_eq!(reg.thread_id(), "codex");
        assert_eq!(reg.get("acp:codex").unwrap().id, "codex");
        assert_eq!(reg.get("codex").unwrap().label, "Codex");
        assert_eq!(reg.usage_key(Some("acp:gem")), "agy");
        assert_eq!(reg.usage_key(Some("gem")), "agy");
        assert!(reg.get("gem").unwrap().capabilities.account);

        let j = reg.to_json();
        let text = j.to_string();
        assert!(!text.contains("acp:"), "wire JSON must never leak acp: prefix: {text}");
        assert!(!text.contains("\"protocol\""), "wire JSON must keep protocol internal: {text}");
        let items = j["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["id"], builtin::KIND);
        assert_eq!(items[1]["id"], "codex");
        assert_eq!(items[2]["id"], "gem");
    }

    #[test]
    fn config_accepts_canonical_and_legacy_acp_harness_and_worker_permissions() {
        let raw = r#"
[dispatcher]
harness = "acp:codex"

[workers]
harness = "codex"
permissions = "bypass"

[agents.codex]
command = "codex"
protocol = "codex"

[voice.tts.google]
model = "gemini-3.8-flash-lite-tts"
voice = "Zephyr"

[voice.asr]
mode = "transcribe"
"#;
        let tbl: toml::Table = raw.parse().unwrap();
        let cfg = crate::config::validate_table(&tbl).expect("valid config");
        assert_eq!(crate::permissions::worker_mode(cfg.workers.as_ref(), &cfg.approvals), "bypassPermissions");

        let disp = crate::dispatcher::Config::new(&cfg.dispatcher, "default", "box", false);
        assert_eq!(disp.harness, "codex");
        assert!(disp.on_acp());

        let bad: toml::Table = "[workers]\npermissions = \"invalid\"\n".parse().unwrap();
        let errs = crate::config::validate_table(&bad).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("[workers] permissions")), "{errs:?}");
    }
}

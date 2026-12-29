//! What a Claude Code session is started with, and the CLI flags it maps to.

use std::path::PathBuf;

use serde::Serialize;
use serde_json::{Map, Value, json};

pub const DEFAULT_MAX_LINE: usize = 64 << 20;

#[derive(Clone, Debug)]
pub enum SystemPrompt {
    Preset { append: Option<String> },
    Custom(String),
}

impl Default for SystemPrompt {
    fn default() -> Self {
        SystemPrompt::Preset { append: None }
    }
}

/// Hooks of one event (PreToolUse, PostToolUse, ...) whose tool matches.
#[derive(Clone, Debug, Default, Serialize)]
pub struct HookMatcher {
    pub matcher: Option<String>,
    #[serde(rename = "hookCallbackIds")]
    pub callbacks: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub cli: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub allowed_tools: Vec<String>,
    pub disallowed_tools: Vec<String>,
    pub system_prompt: SystemPrompt,
    pub setting_sources: Option<Vec<String>>,
    pub resume: Option<String>,
    pub session_id: Option<String>,
    pub sdk_mcp_servers: Vec<String>,
    pub mcp_servers: Map<String, Value>,
    /// Hand the MCP config over in this file (mode 0600) instead of on the command line.
    pub mcp_config_file: Option<PathBuf>,
    pub include_partial_messages: bool,
    pub can_use_tool: bool,
    pub settings: Option<String>,
    pub effort: Option<String>,
    pub extra_args: Vec<(String, Option<String>)>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub hooks: Vec<(String, Vec<HookMatcher>)>,
    pub skills: Option<Vec<String>>,
    /// 0 uses DEFAULT_MAX_LINE (64 MiB).
    pub max_line: usize,
}

pub fn default_cli() -> PathBuf {
    std::env::var_os("SEIMEI_CLAUDE").filter(|p| !p.is_empty()).map_or_else(|| PathBuf::from("claude"), PathBuf::from)
}

impl Options {
    pub fn mcp_config(&self) -> Option<String> {
        let mut servers = self.mcp_servers.clone();
        for n in &self.sdk_mcp_servers {
            servers.insert(n.clone(), json!({"type": "sdk", "name": n}));
        }
        (!servers.is_empty()).then(|| json!({"mcpServers": servers}).to_string())
    }

    pub fn cli_path(&self) -> PathBuf {
        self.cli.clone().unwrap_or_else(default_cli)
    }

    pub(crate) fn line_limit(&self) -> usize {
        if self.max_line == 0 { DEFAULT_MAX_LINE } else { self.max_line }
    }

    pub fn argv(&self) -> Vec<String> {
        let mut a: Vec<String> = vec!["--output-format".into(), "stream-json".into(), "--verbose".into()];
        let push = |a: &mut Vec<String>, k: &str, v: String| {
            a.push(k.into());
            a.push(v);
        };
        match &self.system_prompt {
            SystemPrompt::Custom(p) => push(&mut a, "--system-prompt", p.clone()),
            SystemPrompt::Preset { append: Some(t) } => push(&mut a, "--append-system-prompt", t.clone()),
            SystemPrompt::Preset { append: None } => {}
        }
        let mut allowed = self.allowed_tools.clone();
        for name in self.skills.iter().flatten() {
            let rule = format!("Skill({name})");
            if !allowed.contains(&rule) {
                allowed.push(rule);
            }
        }
        if !allowed.is_empty() {
            push(&mut a, "--allowedTools", allowed.join(","));
        }
        if !self.disallowed_tools.is_empty() {
            push(&mut a, "--disallowedTools", self.disallowed_tools.join(","));
        }
        if let Some(m) = &self.model {
            push(&mut a, "--model", m.clone());
        }
        if self.can_use_tool {
            push(&mut a, "--permission-prompt-tool", "stdio".into());
        }
        if let Some(m) = &self.permission_mode {
            push(&mut a, "--permission-mode", m.clone());
        }
        if let Some(s) = &self.resume {
            a.push(format!("--resume={s}"));
        } else if let Some(s) = &self.session_id {
            a.push(format!("--session-id={s}"));
        }
        if let Some(s) = &self.settings {
            push(&mut a, "--settings", s.clone());
        }
        if let Some(config) = self.mcp_config() {
            push(&mut a, "--mcp-config", self.mcp_config_file.as_ref().map_or(config, |f| f.display().to_string()));
        }
        if self.include_partial_messages {
            a.push("--include-partial-messages".into());
        }
        let sources = self
            .setting_sources
            .as_ref()
            .map(|s| s.join(","))
            .or_else(|| self.skills.as_ref().map(|_| "user,project".into()));
        if let Some(s) = sources {
            a.push(format!("--setting-sources={s}"));
        }
        for (k, v) in &self.extra_args {
            a.push(format!("--{k}"));
            if let Some(v) = v {
                a.push(v.clone());
            }
        }
        if let Some(e) = &self.effort {
            push(&mut a, "--effort", e.clone());
        }
        push(&mut a, "--input-format", "stream-json".into());
        a
    }

    pub(crate) fn hooks_config(&self) -> Value {
        if self.hooks.iter().all(|(_, m)| m.is_empty()) {
            return Value::Null;
        }
        Value::Object(self.hooks.iter().map(|(ev, m)| (ev.clone(), json!(m))).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_builds_expected_cli_flags() {
        let o = Options {
            model: Some("opus".into()),
            permission_mode: Some("default".into()),
            can_use_tool: true,
            allowed_tools: vec!["mcp__seimei".into()],
            system_prompt: SystemPrompt::Preset { append: Some("# You are seimei".into()) },
            session_id: Some("s1".into()),
            sdk_mcp_servers: vec!["seimei".into()],
            include_partial_messages: true,
            setting_sources: Some(vec!["user".into(), "project".into()]),
            extra_args: vec![("name".into(), Some("seimei".into()))],
            ..Options::default()
        };
        let a = o.argv();
        let s = a.join(" ");
        assert!(s.starts_with("--output-format stream-json --verbose --append-system-prompt # You are seimei"));
        assert!(s.contains("--permission-prompt-tool stdio --permission-mode default --session-id=s1"));
        // Key order follows serde_json's preserve_order, which other crates in a build may switch on.
        let mcp = &a[a.iter().position(|x| x == "--mcp-config").unwrap() + 1];
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(mcp).unwrap(),
            serde_json::json!({"mcpServers": {"seimei": {"name": "seimei", "type": "sdk"}}})
        );
        assert!(s.ends_with("--setting-sources=user,project --name seimei --input-format stream-json"));
    }

    #[test]
    fn tokens_stay_off_the_command_line() {
        let servers = serde_json::json!({"desktop": {"command": "seimei", "env": {"SEIMEI_TOKEN": "secret"}}});
        let o = Options {
            mcp_servers: servers.as_object().unwrap().clone(),
            mcp_config_file: Some("/run/x/mcp/seimei.json".into()),
            ..Options::default()
        };
        let a = o.argv();
        assert!(a.windows(2).any(|w| w == ["--mcp-config", "/run/x/mcp/seimei.json"]), "{a:?}");
        assert!(!a.join(" ").contains("secret"));
        assert!(o.mcp_config().unwrap().contains("secret"));
    }

    #[test]
    fn resume_wins_over_a_new_id() {
        let o = Options { resume: Some("r".into()), session_id: Some("s".into()), ..Options::default() };
        assert!(o.argv().contains(&"--resume=r".to_string()));
        assert!(!o.argv().iter().any(|x| x.starts_with("--session-id")));
    }

    #[test]
    fn hooks_config_names_the_callbacks() {
        let o = Options {
            hooks: vec![(
                "PreToolUse".into(),
                vec![HookMatcher { matcher: None, callbacks: vec!["pre".into()], timeout: Some(600.0) }],
            )],
            ..Options::default()
        };
        assert_eq!(
            o.hooks_config(),
            json!({"PreToolUse": [{"matcher": null, "hookCallbackIds": ["pre"], "timeout": 600.0}]})
        );
        assert_eq!(Options::default().hooks_config(), Value::Null);
    }
}

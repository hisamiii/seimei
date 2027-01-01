# The dispatcher on any harness

The dispatcher runs on Claude Code, an ACP agent, or Codex app-server, with Claude Code as the default. Both the dispatcher and shikigami support all three harnesses.

- **Dispatcher**: the main seimei session the user chats with.
- **Shikigami**: the worker sessions the dispatcher starts.

## What the dispatcher needs

The dispatcher relies on a small set of session capabilities from its harness. Claude Code provides them over stream-json, while ACP and Codex cover most of them and seimei fills the remaining gaps.

- **User turns**: send a message at any time, steering a running turn when supported or queuing for the next turn.
- **Streaming**: text deltas, message and block bounds, thinking updates, tool calls, tool results, and turn end. Tool calls also feed the audit log.
- **seimei's tools**: the `seimei` MCP server in `tools.rs`. Tools that need the user's approval raise their own cards.
- **Denied paths**: `deny_paths` passed as `permissions.deny` rules on Claude Code.
- **Approval cards**: whatever the agent would ask in a terminal becomes a card.
- **Questions**: multiple-choice questions become question cards.
- **Compaction**: automatic or on-demand compaction, followed by the After compaction block (notes, open board items, running shikigami, and recent user messages).
- **Resume**: reconnecting to the same conversation after a restart or deploy, or rolling over cleanly when the harness cannot resume.
- **System prompt**: `dispatcher.md` on top of the harness's own prompt, plus a fixed session name on Claude Code for peer replies.
- **Images and files**: photos as image blocks when supported, attached files as paths in text.
- **Usage**: tokens, cost, and model per turn, context used, and rate-limit or quota windows.
- **Interrupts**: stop the running turn and clear any queued messages.

## Capability matrix

Each harness maps the dispatcher's capabilities onto its own protocol. The table summarizes how each one behaves.

| Capability | Claude Code stream-json | ACP v1 | Codex app-server |
|---|---|---|---|
| User turns | `user` line on stdin; steers mid-turn | `session/prompt`; steers on `agy` and steerable agents, else queues | `turn/start`; steers mid-turn |
| Streaming | `stream_event`, `assistant`, `user`, `result` | `session/update` chunks and tool calls | `item/*` notifications, `turn/completed` |
| seimei's tools | `mcp_message` in-process | Streamable HTTP `/_mcp/{plugin}`, or stdio fallback | Streamable HTTP `/_mcp/{plugin}` in thread `config` |
| Denied paths | `permissions.deny` in `--settings` | the agent's own settings | the agent's own config |
| Approval cards | `can_use_tool` control request | ACP permission request | Codex approval request |
| Questions | `AskUserQuestion` via `can_use_tool` | `mcp__seimei__ask` tool | `item/tool/requestUserInput` |
| Compaction | `compact_window`, `/compact`, `PreCompact`, `compact_boundary` | automatic; `/compact` and `CHECKPOINT` on `agy` | automatic; reported as compaction item |
| Resume | `--resume <id>` | `session/load`, or unstable `session/resume` | `thread/resume` |
| Model | `--model` | `session/set_model` | `model` in `thread/start` |
| System prompt | appended preset | first prompt of a new session | `developerInstructions` in `thread/start` |
| Images | image blocks in `user` content | `image` block if `promptCapabilities.image` | `image` or `localImage` input items |
| Usage and limits | `result`, `get_context_usage`, `rate_limit_event` | `usage_update`; transcript usage and quota poll on `agy` | `thread/tokenUsage/updated`, `account/rateLimits/updated` |
| Interrupts | `interrupt` control request | `session/cancel` | `turn/interrupt` |

Where a protocol differs, seimei handles the gap directly:

- **Mid-turn messages**: Claude Code, Antigravity CLI, Codex app-server, and other steerable ACP agents steer the running turn directly. Agents that take one prompt at a time queue mid-turn messages until the turn ends, and an interrupt clears the queue before cancelling.
- **MCP transport**: seimei serves Streamable HTTP MCP on `127.0.0.1` at `/_mcp/{plugin}` with a per-session bearer token. It prefers HTTP whenever the agent supports it (`mcpCapabilities.http` on ACP, or URL servers on Codex). Otherwise it falls back to stdio (`seimei plugin seimei` and `seimei plugin <name>`), authenticated on `plugins.sock` by token and process tree.
- **Questions on ACP**: ACP v1 has no question request. seimei's MCP server exposes an `ask` tool that raises the same question card on any harness.
- **Compaction and `compact_window`**: `[dispatcher] compact_window` sets `CLAUDE_CODE_AUTO_COMPACT_WINDOW` on Claude Code only. Codex and ACP agents use their own automatic compaction windows. Manual and idle compaction send `/compact` on Claude Code and Antigravity CLI, with `CHECKPOINT` detection on Antigravity CLI.
- **The checklist**: only Claude Code has a `PreCompact` hook. On Codex and ACP agents, `notes.md` and the After compaction block carry what must survive.
- **The compaction signal**: Claude Code emits `compact_boundary`, Codex reports a compaction item, and Antigravity CLI detects new `CHECKPOINT` records in its transcript. Generic ACP agents without a compaction signal get no After compaction block.
- **Usage and pricing**: `cost.rs` and `usage_cache.rs` track tokens, spend, and prompt-cache rates across Claude Code, Antigravity CLI, and Codex. Published API rate tables cover Claude, Gemini, and GPT or Codex models.
- **Rate limits and quota windows**: Claude Code emits `rate_limit_event`, Codex emits `account/rateLimits/updated`, and Antigravity CLI polls its quota windows (`agy.rs`, `usage.rs`). Generic ACP agents have no standard rate-limit event and show no windows.
- **Tool switches on ACP**: ACP has no protocol switch for built-in tools. Configure them through `[agents.<name>] args` or `env`.
- **Denied paths**: only Claude Code accepts `deny_paths` from seimei. Other harnesses enforce their own permission settings.
- **Session relay**: for Claude Code sessions without a kitty window, the server writes directly to the session socket using `seimei_proto::peer` (`peerProtocol` 1). Because the server sends the frame itself, relay works on any dispatcher harness.
- **Style reminder**: on Claude Code a `PostToolUse` hook injects the style reminder after tool calls. On other harnesses it rides each user message.

## The Harness interface

One `Harness` trait in `crates/core/src/harness/mod.rs` drives the dispatcher session. `harness/claude.rs` implements it for Claude Code, and `harness/acp.rs` implements it for ACP agents and Codex (through `seimei_proto::acp::Client`).

```rust
pub enum Ev {
    Step,
    Text(String),
    Reply(String),
    Thinking,
    Update(String),
    Tool { id: String, name: String, input: Value, agent: Option<String> },
    Result { id: String, text: String, error: bool },
    Own(String),
    Compacted,
    Usage(String, Option<Value>),
    RateLimit(Value),
    End(Option<String>),
}

pub trait Harness: Send {
    fn pid(&self) -> Option<u32>;
    fn session_id(&self) -> String;
    fn resumes(&self) -> bool;
    fn send(&mut self, text: &str, images: &[(String, String)]) -> Result<(), String>;
    fn recv(&mut self) -> Fut<'_, Option<Ev>>;
    fn interrupt(&mut self) -> Fut<'_, Result<(), String>>;
    fn compact(&mut self) -> Fut<'_, Result<(), String>>;
    fn context_used(&mut self) -> Fut<'_, Result<i64, String>>;
    fn close(&mut self) -> Fut<'_, ()>;
}
```

- **Permission handler**: `Seimei` in `dispatcher.rs` owns permission cards and questions. Each harness wraps it in its protocol handler (`seimei_proto::Handler` or `acp::Handler`).
- **Audit log**: `audit.rs` logs every tool call from `Ev::Tool`, so auditing works identically on every harness.
- **Shared ACP pool**: when an ACP agent advertises `session/close`, sessions in the same folder share one process through `seimei_proto::acp::Pool`. This applies to the dispatcher, shikigami, and projects.

## Rollover without resume

A rollover starts a new dispatcher session and seeds it with saved state. seimei rolls over after a restart or deploy when the harness cannot resume, when resume is refused, or when `[dispatcher] harness` changed.

Most of the seed comes from disk via `recall.rs`:

- `notes.md`, or the optional split files `rules.md` for standing rules and `state.md` for dated per-project sections. Sections in `state.md` older than 10 days emit a stale-state hint after compaction.
- Open board items and running shikigami.
- The user's last five messages from the event log.

Before a planned restart or deploy on a non-resumable harness, seimei also keeps rollover state:

- `handoff.md`: written by a handoff turn using the compaction checklist before shutdown (triggered by `USR2` or shutdown hooks).
- `session.json`: pairs the harness name with the session id, so switching harnesses always starts fresh and never loads a foreign id.
- System prompt: prepended to the first prompt of each new ACP session (or passed as `developerInstructions` on Codex).
- Open cards: held by `approvals.rs` across restarts.

A rollover seed is the system prompt where needed, then `handoff.md`, then the After compaction block, then the incoming message.

## Configuration

`[dispatcher] harness` defaults to `claude`, or takes the name of any `[agents.<name>]` entry, including entries with `protocol = "codex"`. Legacy `acp:<name>` values are accepted on read.

- `[dispatcher] model` (or `[agents.<name>] model`) sets `--model` on Claude Code, the thread model on Codex, or `session/set_model` on ACP.
- `[approvals] dispatcher` applies the permission mode on every harness; calls not allowed or denied by the mode become cards.
- `[dispatcher] compact_window` applies to Claude Code only.
- `[approvals] deny_paths` applies to Claude Code only.
- Changing `[dispatcher] harness` starts a fresh session on the next restart, seeded from the last handoff and notes.

The web UI and apps show the active harness in the header and hide Claude-only actions on other harnesses. See [config.md](config.md) for all keys.

## Limits

Running the dispatcher off Claude Code carries a few trade-offs to keep in mind.

- No `deny_paths` enforcement from seimei: the agent's own permission settings decide file access.
- ACP resume and usage updates are still evolving across agents, and Codex app-server schemas move between versions.
- A rollover resets working context to what `handoff.md` and the After compaction block carry.
- Outside Claude Code, the `PreCompact` checklist does not shape automatic compaction summaries, so durable context belongs in `notes.md`.

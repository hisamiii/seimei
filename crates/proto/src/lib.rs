#![forbid(unsafe_code)]
//! Clients for Claude Code's stream-json protocol, ACP agents, codex app-server, peer sockets, and daemon sockets.

pub mod acp;
mod claude;
pub mod codex;
pub mod daemon;
pub mod local;
pub mod peer;
pub mod plugin;
mod proc;
mod rpc;

pub use claude::{
    AssistantBody, AssistantMessage, BoxFuture, Client, ContentBlock, Error, Handler, HookMatcher, Message, Options,
    Permission, PermissionRequest, ResultMessage, StreamEvent, SystemMessage, SystemPrompt, UserBody, UserContent,
    UserMessage, default_cli,
};

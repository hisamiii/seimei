//! Clients for Claude Code's stream-json protocol, ACP agents, codex app-server, peer sockets, and daemon sockets.

pub mod acp;
mod client;
pub mod codex;
pub mod daemon;
pub mod local;
mod message;
mod options;
pub mod peer;
pub mod plugin;
mod proc;
mod rpc;

pub use client::{BoxFuture, Client, Error, Handler, Permission, PermissionRequest};
pub use message::{ContentBlock, Message, ResultMessage, StreamEvent, UserContent};
pub use options::{HookMatcher, Options, SystemPrompt, default_cli};

#![deny(unsafe_code)]
//! seimei's state: events, login, files, push, and the checks in front of every tool call.

pub mod adopt;
pub mod agy;
pub mod aliases;
pub mod approvals;
pub mod archive;
pub mod artifacts;
pub mod asr;
pub mod audit;
pub mod auth;
pub mod boot;
pub mod brand;
pub mod config;
pub mod cost;
pub mod deploys;
pub mod dispatcher;
pub mod dsh_web;
pub mod events;
pub mod files;
pub mod harness;
pub mod hooks;
pub mod memory;
pub mod metrics;
pub mod paths;
pub mod permissions;
pub mod plan;
pub mod plugins;
#[cfg(windows)]
#[path = "procfs_windows.rs"]
pub mod procfs;
#[cfg(not(windows))]
pub mod procfs;
pub mod push;
pub mod recall;
pub mod runtime;
pub mod search;
pub mod secrets;
pub mod sessions;
pub mod sqlite;
pub mod style;
pub mod sys;
pub mod tasks;
pub mod terminal;
pub mod theme;
pub mod tools;
pub mod transcripts;
pub mod triggers;
pub mod uploads;
pub mod usage;
pub mod usage_cache;
pub mod util;
pub mod vibe;
pub mod voice;
pub mod wake;
pub mod watches;
pub mod workers;

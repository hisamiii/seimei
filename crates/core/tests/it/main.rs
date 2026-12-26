//! seimei-core's integration tests, one binary: each module was its own test binary before.

mod acp_worker;
#[cfg(unix)]
mod adopt;
mod boot;
mod builtin;
mod approvals;
mod cases;
mod codex_worker;
mod env;
mod markers;
mod password;
mod screens;
mod sessionevents;
mod shikigami;
mod tasks;
mod views;
#[cfg(unix)]
mod voice;
mod watches;
mod workers;

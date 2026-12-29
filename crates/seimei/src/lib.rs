//! The plugins built into the seimei binary, each from its crate under plugins/ (the binary and its tests share it).

use seimei_core::plugins::{Factory, Plugins};

/// In the order setup offers them.
/// The desktop, music and queue plugins drive Linux-only tools (compositors, MPRIS players and the queue shim), so Windows builds without them.
#[cfg(unix)]
pub const BUILTINS: [Factory; 6] = [
    seimei_plugin_desktop::PLUGIN,
    seimei_plugin_browser::PLUGIN,
    seimei_plugin_music::PLUGIN,
    seimei_plugin_queue::PLUGIN,
    seimei_plugin_watch::PLUGIN,
    seimei_plugin_peers::PLUGIN,
];

#[cfg(not(unix))]
pub const BUILTINS: [Factory; 3] =
    [seimei_plugin_browser::PLUGIN, seimei_plugin_watch::PLUGIN, seimei_plugin_peers::PLUGIN];

/// Cross-plugin wiring hook.
pub fn link(_plugins: &Plugins) {}

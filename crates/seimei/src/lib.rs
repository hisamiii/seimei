//! The plugins built into the seimei binary, each from its crate under plugins/ (the binary and its tests share it).

#[cfg(unix)]
use std::sync::Arc;

use seimei_core::plugins::{Factory, Plugins};
#[cfg(unix)]
use seimei_plugin_browser::Browser;
#[cfg(unix)]
use seimei_plugin_desktop::DesktopPlugin;

/// In the order setup offers them. The desktop, music and queue plugins drive Linux-only
/// things (compositors, MPRIS players, the claude-queue shim), so Windows builds without them.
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

/// What the built-ins need of each other: the browser's agent browser starts in the desktop's agent display.
#[cfg(unix)]
pub fn link(plugins: &Plugins) {
    if let (Some(b), Some(d)) = (plugins.get::<Browser>("browser"), plugins.get::<DesktopPlugin>("desktop")) {
        let d: Arc<_> = d.0.clone();
        b.set_starter(Box::new(move |sock| {
            let d = d.clone();
            Box::pin(async move { d.agent_browser(&sock).await })
        }));
    }
}

/// On Windows the browser plugin has no desktop display to start an agent browser in.
#[cfg(not(unix))]
pub fn link(_plugins: &Plugins) {}

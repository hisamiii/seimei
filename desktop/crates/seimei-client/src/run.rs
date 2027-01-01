//! Opens links and files in the default application.

use std::process::{Command, Stdio};
use std::thread;

/// Opens a link in the default browser.
pub fn open(url: &str) -> Result<(), String> {
    let mut c = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        Command::new("xdg-open")
    };
    let mut child = c
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("The browser didn't open: {e}"))?;
    let _ = thread::Builder::new().stack_size(64 * 1024).spawn(move || child.wait());
    Ok(())
}

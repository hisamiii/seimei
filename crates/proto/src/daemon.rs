//! Claude Code's background daemon: one JSON line each way on the daemon's control socket.

use std::io;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use crate::local::exchange_line;

pub const PROTOCOL: i64 = 1;
const ANSWER: Duration = Duration::from_secs(10);
const MAX_REPLY: usize = 64 * 1024;

#[derive(Debug, PartialEq)]
pub struct Refused {
    pub code: String,
    pub error: String,
}

impl Refused {
    pub fn passing(&self) -> bool {
        matches!(self.code.as_str(), "ESTARTING" | "ENOREPLY" | "ERESPAWNING")
    }
}

#[derive(Deserialize)]
struct DaemonReply {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    op: String,
    #[serde(default)]
    code: String,
    #[serde(default)]
    error: String,
}

pub async fn reply(control: &Path, key: &str, short: &str, text: &str) -> io::Result<Result<(), Refused>> {
    let frame = json!({"proto": PROTOCOL, "op": "reply", "short": short, "text": text, "auth": key}).to_string();
    let line = exchange_line(control, &frame, ANSWER, MAX_REPLY).await?;
    let got: DaemonReply = serde_json::from_str(&line).map_err(|_| io::Error::other("the daemon sent no answer"))?;
    Ok(if got.ok && got.op == "reply" { Ok(()) } else { Err(Refused { code: got.code, error: got.error }) })
}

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

/// Send `text` to job `short` as the user's reply using the daemon's control key.
pub async fn reply(control: &Path, key: &str, short: &str, text: &str) -> io::Result<Result<(), Refused>> {
    let frame = json!({"proto": PROTOCOL, "op": "reply", "short": short, "text": text, "auth": key}).to_string();
    let line = exchange_line(control, &frame, ANSWER, MAX_REPLY).await?;
    let got: DaemonReply = serde_json::from_str(&line).map_err(|_| io::Error::other("the daemon sent no answer"))?;
    Ok(if got.ok && got.op == "reply" { Ok(()) } else { Err(Refused { code: got.code, error: got.error }) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn a_reply_is_one_line_each_way() {
        let dir = std::env::temp_dir().join(format!("seimei-daemon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("control.sock");
        let _ = std::fs::remove_file(&sock);
        let listener = crate::local::LocalListener::bind(&sock).unwrap();
        let daemon = tokio::spawn(async move {
            let mut said = vec![];
            for answer in [
                r#"{"ok":true,"op":"reply"}"#,
                r#"{"ok":false,"error":"the session is still starting","code":"ESTARTING"}"#,
            ] {
                let (s, _) = listener.accept().await.unwrap();
                let (r, mut w) = s.into_split();
                let mut line = String::new();
                BufReader::new(r).read_line(&mut line).await.unwrap();
                said.push(serde_json::from_str::<Value>(&line).unwrap());
                w.write_all(format!("{answer}\n").as_bytes()).await.unwrap();
            }
            said
        });
        assert_eq!(reply(&sock, "k", "715e6c79", "hi").await.unwrap(), Ok(()));
        let busy = reply(&sock, "k", "715e6c79", "hi").await.unwrap().unwrap_err();
        assert!(busy.passing() && busy.code == "ESTARTING");
        let said = daemon.await.unwrap();
        assert_eq!(said[0], json!({"proto": 1, "op": "reply", "short": "715e6c79", "text": "hi", "auth": "k"}));
        std::fs::remove_file(&sock).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}

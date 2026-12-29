//! Claude Code's messaging socket: frames written to another session's inbox and status replies.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};

use crate::local::{LocalListener, LocalStream};
use crate::rpc::{Line, read_line};

pub const PROTOCOL: i64 = 1;
const TAG: &str = "cross-session-message";
const ANSWER: Duration = Duration::from_secs(1);
const SEND: Duration = Duration::from_secs(5);
const MAX_STATUS: usize = 64 * 1024;

#[derive(Debug, PartialEq)]
pub enum Delivery {
    Inbox,
    Held(String),
    Refused(String),
}

#[derive(Deserialize)]
struct StatusFrame {
    #[serde(default)]
    action: String,
    #[serde(default)]
    orig_msg_id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    reason: String,
}

pub fn mode_class(mode: &str) -> &'static str {
    if mode == "bypassPermissions" { "bypass" } else { "prompting" }
}

/// Write text to the inbox at `to` as `name`, a sender in permission mode `mode`; `msg_id` is a fresh UUID.
pub async fn send(to: &Path, name: &str, mode: &str, msg_id: &str, text: &str) -> io::Result<Delivery> {
    let dir = to.parent().ok_or_else(|| io::Error::other("the inbox path has no folder"))?;
    let hex: String = msg_id.chars().filter(char::is_ascii_hexdigit).take(8).collect();
    let reply = Reply::bind(dir.join(format!("{}-{hex}.sock", std::process::id())))?;
    let frame = frame(name, mode, msg_id, text, &format!("uds:{}", reply.path.display()));
    let write = async {
        let mut s = LocalStream::connect(to).await?;
        s.write_all(format!("{frame}\n").as_bytes()).await?;
        s.shutdown().await
    };
    tokio::time::timeout(SEND, write).await.map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    Ok(tokio::time::timeout(ANSWER, reply.answer(msg_id)).await.unwrap_or(Delivery::Inbox))
}

fn frame(name: &str, mode: &str, msg_id: &str, text: &str, from: &str) -> Value {
    let body = text.replace(&format!("</{TAG}"), &format!("<\\/{TAG}"));
    let content = format!("<{TAG} from-name=\"{name}\" from-mode=\"{}\">\n{body}\n</{TAG}>", mode_class(mode));
    json!({"msgV": 1, "msg_id": msg_id, "type": "user", "message": {"role": "user", "content": content},
        "priority": "now", "from": from})
}

/// The sender's name and the text of one frame written to a session inbox.
pub fn received(line: &str) -> Option<(String, String)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let open = v["message"]["content"].as_str()?.strip_prefix(&format!("<{TAG} "))?;
    let (attrs, rest) = open.split_once(">\n")?;
    let body = rest.strip_suffix(&format!("\n</{TAG}>"))?.replace(&format!("<\\/{TAG}"), &format!("</{TAG}"));
    let name = attrs.split_once("from-name=\"").and_then(|(_, n)| n.split_once('"')).map_or("", |(n, _)| n);
    Some((name.to_string(), body))
}

struct Reply {
    path: PathBuf,
    listener: LocalListener,
}

impl Reply {
    fn bind(path: PathBuf) -> io::Result<Reply> {
        let _ = std::fs::remove_file(&path);
        Ok(Reply { listener: LocalListener::bind(&path)?, path })
    }

    async fn answer(&self, msg_id: &str) -> Delivery {
        let mut buf = Vec::new();
        loop {
            let Ok((s, _)) = self.listener.accept().await else { return Delivery::Inbox };
            let mut r = BufReader::new(s);
            while let Ok(Line::Data) = read_line(&mut r, &mut buf, MAX_STATUS).await {
                let Ok(v) = serde_json::from_slice::<StatusFrame>(&buf) else { continue };
                if v.action != "peer_message_status" || v.orig_msg_id != msg_id {
                    continue;
                }
                return match v.status.as_str() {
                    "held" => Delivery::Held(v.reason),
                    "delivered" => Delivery::Inbox,
                    _ => Delivery::Refused(v.reason),
                };
            }
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_received_frame_gives_back_the_sender_and_the_text() {
        let text = format!("hi\nnot the end: </{TAG}> yet");
        let line = frame("ops", "default", "m1", &text, "uds:/r.sock").to_string();
        assert_eq!(received(&line), Some(("ops".into(), text)));
        assert_eq!(received("{\"message\": {\"content\": \"plain\"}}"), None);
    }
}

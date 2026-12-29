//! The conversation messages Claude Code writes on stdout.
//! Only what seimei reads is typed; unknown types stay JSON so wire drift does not end the session.

use serde::Deserialize;
use serde_json::Value;

use crate::rpc::short;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
    },
    ToolUse {
        id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        #[serde(default)]
        content: Value,
        #[serde(default)]
        is_error: Option<bool>,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AssistantBody {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub content: Vec<ContentBlock>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AssistantMessage {
    pub message: AssistantBody,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum UserContent {
    Text(String),
    Blocks(Vec<ContentBlock>),
}

#[derive(Clone, Debug, Deserialize)]
pub struct UserBody {
    pub content: UserContent,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UserMessage {
    pub message: UserBody,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SystemMessage {
    pub subtype: String,
    pub data: Value,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ResultMessage {
    pub subtype: String,
    pub is_error: bool,
    #[serde(default)]
    pub num_turns: u64,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default, rename = "modelUsage")]
    pub model_usage: Option<Value>,
    #[serde(default)]
    pub terminal_reason: Option<String>,
}

impl ResultMessage {
    pub fn aborted(&self) -> bool {
        matches!(self.terminal_reason.as_deref(), Some("aborted_streaming" | "aborted_tools"))
            || self.is_error && self.subtype == "error_during_execution"
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct StreamEvent {
    pub event: Value,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Assistant(AssistantMessage),
    User(UserMessage),
    System(SystemMessage),
    Result(ResultMessage),
    StreamEvent(StreamEvent),
    RateLimit(Value),
    Other(Value),
    Unreadable { error: String, line: String },
}

impl Message {
    #[cfg(test)]
    pub(crate) fn from_value(v: Value) -> Message {
        Self::from_value_with_raw(v, None)
    }

    pub(crate) fn from_value_with_raw(mut v: Value, raw: Option<&str>) -> Message {
        match v.get("type").and_then(Value::as_str).unwrap_or("") {
            "assistant" => decode(v, "assistant", raw, Message::Assistant),
            "user" => decode(v, "user", raw, Message::User),
            "result" => decode(v, "result", raw, Message::Result),
            "stream_event" => decode(v, "stream_event", raw, Message::StreamEvent),
            "system" => {
                let subtype = v.get("subtype").and_then(Value::as_str).unwrap_or("").to_string();
                Message::System(SystemMessage { subtype, data: v })
            }
            "rate_limit_event" => {
                Message::RateLimit(v.as_object_mut().and_then(|o| o.remove("rate_limit_info")).unwrap_or(Value::Null))
            }
            _ => Message::Other(v),
        }
    }
}

fn decode<T: serde::de::DeserializeOwned>(v: Value, kind: &str, raw: Option<&str>, wrap: fn(T) -> Message) -> Message {
    serde_json::from_value(v)
        .map(wrap)
        .unwrap_or_else(|e| Message::Unreadable { error: format!("{kind}: {e}"), line: short(raw.unwrap_or(""), 300) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_an_assistant_turn() {
        let m = Message::from_value(json!({"type": "assistant", "message": {"model": "claude-opus-5-5", "content": [
            {"type": "text", "text": "hi"}, {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}},
            {"type": "server_tool_use", "id": "x"}]}, "parent_tool_use_id": null}));
        let Message::Assistant(a) = m else { panic!("{m:?}") };
        assert_eq!(a.message.content[0], ContentBlock::Text { text: "hi".into() });
        assert!(matches!(&a.message.content[1], ContentBlock::ToolUse { name, .. } if name == "Bash"));
        assert_eq!(a.message.content[2], ContentBlock::Other);
    }

    #[test]
    fn user_content_is_text_or_blocks() {
        let Message::User(u) =
            Message::from_value(json!({"type": "user", "message": {"role": "user", "content": "hey"}}))
        else {
            panic!()
        };
        assert!(matches!(u.message.content, UserContent::Text(t) if t == "hey"));
        let Message::User(u) = Message::from_value(json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "ok", "is_error": false}]}}))
        else {
            panic!()
        };
        assert!(
            matches!(&u.message.content, UserContent::Blocks(b) if matches!(&b[0], ContentBlock::ToolResult { tool_use_id, .. } if tool_use_id == "t1"))
        );
    }

    #[test]
    fn a_result_keeps_model_usage() {
        let Message::Result(r) = Message::from_value(json!({"type": "result", "subtype": "success", "is_error": false,
            "session_id": "s", "result": "done", "modelUsage": {"claude-opus-5-5": {"inputTokens": 3}}}))
        else {
            panic!()
        };
        assert_eq!(r.model_usage.unwrap()["claude-opus-5-5"]["inputTokens"], 3);
    }

    #[test]
    fn drift_does_not_end_the_session() {
        assert!(matches!(Message::from_value(json!({"type": "result"})), Message::Unreadable { .. }));
        assert!(matches!(Message::from_value(json!({"type": "brand_new"})), Message::Other(_)));
        assert!(
            matches!(Message::from_value(json!({"type": "system", "subtype": "init"})), Message::System(s) if s.subtype == "init")
        );
    }
}

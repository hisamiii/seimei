//! The desktop's MCP spec, one per window manager, in `$OUT_DIR/tools.json`.
//! Generates each WM's native action and query tool schemas from compact metadata in `tools.json`.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

fn main() {
    println!("cargo:rerun-if-changed=tools.json");
    let src: Value = serde_json::from_str(&std::fs::read_to_string("tools.json").unwrap()).expect("tools.json");
    let base = src["tools"].as_array().unwrap();
    let mut out = Map::new();
    for (wm, own) in src["wms"].as_object().unwrap() {
        let wm_tools = [
            json!({
                "name": wm,
                "_meta": {"anthropic/alwaysLoad": true},
                "description": own["action_desc"],
                "inputSchema": {
                    "properties": {"action": {"type": "string"}, "args": {"type": "array", "items": {"type": "string"}}},
                    "required": ["action"],
                    "type": "object"
                }
            }),
            json!({
                "name": format!("{wm}_query"),
                "description": own["query_desc"],
                "inputSchema": {
                    "properties": {"what": {"type": "string", "enum": own["queries"]}},
                    "required": ["what"],
                    "type": "object"
                }
            }),
        ];
        let mut tools = vec![];
        for t in base {
            if t == "wm" {
                tools.extend(wm_tools.iter().cloned());
                continue;
            }
            if t.get("on").is_none_or(|on| on.as_array().unwrap().contains(&json!(wm))) {
                let mut t = t.clone();
                let o = t.as_object_mut().unwrap();
                o.remove("on");
                let mut desc = o["description"].as_str().unwrap().to_string();
                if let Some(label) = own["wm"].as_str() {
                    desc = desc.replace("{wm}", label);
                }
                o["description"] = json!(desc);
                tools.push(t);
            }
        }
        out.insert(wm.clone(), json!({"initialize": src["initialize"], "tools": tools}));
    }
    let dest = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("tools.json");
    std::fs::write(dest, Value::Object(out).to_string()).unwrap();
}

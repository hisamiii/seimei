#![cfg(unix)]
#[rustfmt::skip] use seimei_core::{plugins::{args::{mcp_result, opt_f64}, ipc}, util::{as_text, on_path, truthy}};
#[rustfmt::skip] use serde_json::{Map, Value, json};
#[rustfmt::skip] use std::{path::PathBuf, sync::Arc, time::Duration};
#[rustfmt::skip] seimei_core::builtin_factory! { name: "music", what: "Quod Libet and the session's media players", needs: "quodlibet or an MPRIS player, playerctl", found: || on_path("quodlibet") || on_path("playerctl"), hosted: false, prompt: "", make: |_, _| Ok(Arc::new(Music)) }
struct Music;
#[rustfmt::skip] seimei_core::plugin! { Music, call: |_this, tool, args, _session| { call(tool, args).await } }
const NO_BRIDGE: &str = "Quod Libet is not running, or its seimei bridge plugin is off (Quod Libet > Preferences > Plugins > seimei bridge).";
#[rustfmt::skip] impl Music {
    fn sock() -> PathBuf { std::env::var_os("SEIMEI_QL_SOCK").filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| ipc::runtime_dir().join("seimei-ql.sock")) }
    fn length(v: &Value) -> String { let s = v.as_f64().unwrap_or(0.0) as i64; format!("{}:{:02}", s.div_euclid(60), s.rem_euclid(60)) }
    fn song_line(s: &Value) -> String {
        let q = |k: &str| if truthy(&s[k]) { as_text(&s[k]) } else { "?".into() };
        let mut out = format!("{} - {}", q("artist"), q("title"));
        if truthy(&s["album"]) { let track = if truthy(&s["track"]) { format!(" #{}", as_text(&s["track"])) } else { String::new() }; out += &format!(" ({}{track})", as_text(&s["album"])); }
        out += &format!(" {}", Self::length(&s["length"])); if let Some(r) = s["rating"].as_f64() { out += &format!(" rating {r:.2}"); }
        out + &format!("\n    key: {}", as_text(&s["key"]))
    }
    async fn bridge(cmd: &str, args: &Map<String, Value>) -> Result<Value, String> {
        let mut req = args.clone(); req.insert("cmd".into(), json!(cmd));
        let out = ipc::request(&Self::sock(), &Value::Object(req), Some(Duration::from_secs(40))).await.map_err(|e| if e == "timeout" { "Quod Libet did not answer in 40 s.".into() } else if e.starts_with("connect:") { NO_BRIDGE.into() } else { e })?;
        if let Some(e) = out.get("error") { return Err(e.as_str().map_or(e.to_string(), String::from)); } Ok(out.get("result").cloned().unwrap_or(out))
    }
    async fn resolve(cmd: &str, mut args: Map<String, Value>) -> Result<Map<String, Value>, String> {
        if cmd == "tags" {
            let mut keys: Vec<Value> = args.get("keys").and_then(|k| k.as_array()).cloned().unwrap_or_default(); let tags = args.get("tags").filter(|t| truthy(t)).cloned().unwrap_or(json!({}));
            if keys.is_empty() && args.get("query").is_some_and(truthy) { let found = Self::bridge("search", &Map::from_iter([("query".into(), args["query"].clone()), ("limit".into(), json!(500))])).await?; keys = found["songs"].as_array().into_iter().flatten().map(|s| s["key"].clone()).collect(); }
            args = Map::from_iter([("keys".into(), json!(keys)), ("tags".into(), tags)]); } Ok(args)
    }
    async fn music(a: &Value) -> Result<String, String> { let cmd = a["command"].as_str().unwrap_or(""); let args = Self::resolve(cmd, a["args"].as_object().cloned().unwrap_or_default()).await?; Ok(describe(cmd, &Self::bridge(cmd, &args).await?)) }
    async fn playerctl(args: &[String]) -> (i32, String, String) {
        let mut argv = vec!["playerctl".to_string()]; argv.extend(args.iter().cloned()); match ipc::run(&argv, Duration::from_secs(20)).await { Ok(o) => (o.code, o.text().trim().to_string(), o.err().trim().to_string()), Err(e) if e.ends_with("timed out") => (124, String::new(), "playerctl timed out".into()), Err(e) => (127, String::new(), e) }
    }
    async fn media(a: &Value) -> Result<String, String> {
        let act = a["action"].as_str().unwrap_or(""); if act == "status" { let format = "{{playerName}}: {{status}} {{artist}} - {{title}} ({{album}}) {{duration(position)}}/{{duration(mpris:length)}} volume {{volume}}"; let (_, out, _) = Self::playerctl(&["-a".into(), "metadata".into(), "--format".into(), format.into()]).await; return Ok(if out.is_empty() { "No media players are running.".into() } else { out }); }
        let mut argv = vec![]; if truthy(&a["player"]) { argv.extend(["-p".to_string(), as_text(&a["player"])]); }
        if act == "volume" { argv.extend(["volume".to_string(), format!("{:.2}", opt_f64(a, "volume").unwrap_or(0.5))]); } else { argv.push(act.to_string()); }
        match Self::playerctl(&argv).await { (0, out, _) => Ok(if out.is_empty() { "Done.".into() } else { out }), (_, _, err) => Err(if err.is_empty() { "Failed.".into() } else { err }) }
    }
}
#[rustfmt::skip] pub fn describe(cmd: &str, r: &Value) -> String {
    if let Some(songs) = r["songs"].as_array() { let mut head = format!("{} songs", r["total"].as_i64().unwrap_or(songs.len() as i64)); if truthy(&r["name"]) { head += &format!(" in {}", as_text(&r["name"])); }
        let mut lines = vec![head]; lines.extend(songs.iter().map(Music::song_line)); let more = r["total"].as_i64().unwrap_or(0) - songs.len() as i64; if more > 0 { lines.push(format!("... and {more} more")); } return lines.join("\n");
    }
    match cmd {
        "status" => { let now = if truthy(&r["song"]) { Music::song_line(&r["song"]) } else { "nothing loaded".into() }; format!("{}: {now}\nposition {}, volume {}, {} in the queue", if truthy(&r["paused"]) { "paused" } else { "playing" }, Music::length(&r["position"]), as_text(&r["volume"]), as_text(&r["queue"])) }
        "plugins" => {
            let mut rows: Vec<&Value> = r["plugins"].as_array().into_iter().flatten().collect(); rows.sort_by_key(|p| (!truthy(&p["enabled"]), as_text(&p["name"]).to_lowercase()));
            rows.iter().map(|p| { let on = if truthy(&p["enabled"]) { "[on] " } else { "" }; let about = if truthy(&p["description"]) { format!(" - {}", as_text(&p["description"])) } else { String::new() }; let other: Vec<String> = p["settings"].as_array().into_iter().flatten().map(as_text).filter(|x| *x != as_text(&p["id"])).collect(); let settings = if other.is_empty() { String::new() } else { format!(" (settings: {}_*)", other.join("_*, ")) }; format!("{on}{}: {}{about}{settings}", as_text(&p["id"]), as_text(&p["name"])) }).collect::<Vec<_>>().join("\n")
        }
        "browse" => { let mut lines = vec![format!("{} values", as_text(&r["total"]))]; lines.extend(r["values"].as_array().into_iter().flatten().map(|v| format!("{} ({})", as_text(&v["value"]), as_text(&v["songs"])))); lines.join("\n") }
        _ => r.to_string(),
    }
}
#[rustfmt::skip] pub async fn call(tool: &str, a: &Value) -> Value { mcp_result(match tool { "music" => Music::music(a).await, "media" => Music::media(a).await, _ => Err(format!("no such tool: {tool}")) }) }

#![forbid(unsafe_code)]
#![cfg(unix)]
use seimei_core::plugins::args::{mcp_result, opt_f64};
use seimei_core::plugins::ipc;
use seimei_core::util::{as_text as t, on_path, truthy as ty};
use serde_json::{Value as V, json as j};
use std::{path::PathBuf, sync::Arc, time::Duration};
seimei_core::builtin_factory! {
name:"music",what:"Quod Libet and the session's media players",
needs:"quodlibet or an MPRIS player, playerctl",found:||on_path("quodlibet")||on_path("playerctl"),
hosted:false,prompt:"",make:|_,_|Ok(Arc::new(Music)),
}
struct Music;
seimei_core::plugin! { Music, call: |_this, tool, args, _session| { call(tool, args).await } }
type S = String;
type R<T> = Result<T, S>;
const F: &str = "{{playerName}}: {{status}} {{artist}} - {{title}} ({{album}}) {{duration(position)}}/{{duration(mpris:length)}} volume {{volume}}";
fn ar<'a>(v: &'a V, k: &str) -> &'a [V] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}
fn sock() -> PathBuf {
    let s = std::env::var_os("SEIMEI_QL_SOCK").filter(|s| !s.is_empty());
    s.map_or_else(|| ipc::runtime_dir().join("seimei-ql.sock"), PathBuf::from)
}
fn len(v: &V) -> S {
    let s = v.as_f64().unwrap_or(0.0) as i64;
    format!("{}:{:02}", s.div_euclid(60), s.rem_euclid(60))
}
fn song(s: &V) -> S {
    let q = |k: &str| if ty(&s[k]) { t(&s[k]) } else { "?".into() };
    let tr = if ty(&s["track"]) { format!(" #{}", t(&s["track"])) } else { S::new() };
    let al = if ty(&s["album"]) { format!(" ({}{tr})", t(&s["album"])) } else { S::new() };
    let rt = s["rating"].as_f64().map_or(S::new(), |r| format!(" rating {r:.2}"));
    format!("{} - {}{al} {}{rt}\n    key: {}", q("artist"), q("title"), len(&s["length"]), t(&s["key"]))
}
async fn bridge(cmd: &str, mut a: V) -> R<V> {
    a["cmd"] = j!(cmd);
    let o = ipc::request(&sock(), &a, Some(Duration::from_secs(40))).await?;
    if let Some(e) = o.get("error") {
        return Err(e.as_str().map_or(e.to_string(), S::from));
    }
    Ok(o.get("result").cloned().unwrap_or(o))
}
async fn music(a: &V) -> R<S> {
    let cmd = a["command"].as_str().unwrap_or("");
    let mut args = a["args"].clone();
    if cmd == "tags" {
        let mut k = args["keys"].as_array().cloned().unwrap_or_default();
        if k.is_empty() && ty(&args["query"]) {
            let f = bridge("search", j!({"query": args["query"], "limit": 500})).await?;
            k = ar(&f, "songs").iter().map(|s| s["key"].clone()).collect();
        }
        let tags = if ty(&args["tags"]) { args["tags"].clone() } else { j!({}) };
        args = j!({"keys": k, "tags": tags});
    }
    Ok(describe(cmd, &bridge(cmd, args).await?))
}
async fn pc(v: Vec<S>) -> (i32, S, S) {
    match ipc::run(&v, Duration::from_secs(20)).await {
        Ok(o) => (o.code, o.text().trim().into(), o.err().trim().into()),
        Err(e) => (127, S::new(), e),
    }
}
async fn media(a: &V) -> R<S> {
    let act = a["action"].as_str().unwrap_or("");
    let v: Vec<S> = if act == "status" {
        ["playerctl", "-a", "metadata", "--format", F].map(S::from).into()
    } else {
        let mut v: Vec<S> = vec!["playerctl".into()];
        v.extend(ty(&a["player"]).then(|| ["-p".into(), t(&a["player"])]).into_iter().flatten());
        let val = format!("{:.2}", opt_f64(a, "volume").unwrap_or(0.5));
        v.extend(if act == "volume" { vec!["volume".into(), val] } else { vec![act.into()] });
        v
    };
    match pc(v).await {
        (_, o, _) if act == "status" => Ok(if o.is_empty() { "No media players are running.".into() } else { o }),
        (0, o, _) => Ok(if o.is_empty() { "Done.".into() } else { o }),
        (_, _, e) => Err(if e.is_empty() { "Failed.".into() } else { e }),
    }
}
pub fn describe(cmd: &str, r: &V) -> S {
    if let Some(ss) = r["songs"].as_array() {
        let n = r["total"].as_i64().unwrap_or(ss.len() as i64);
        let head = if ty(&r["name"]) { format!(" in {}", t(&r["name"])) } else { S::new() };
        let mut l = vec![format!("{n} songs{head}")];
        l.extend(ss.iter().map(song));
        l.extend((n > ss.len() as i64).then(|| format!("... and {} more", n - ss.len() as i64)));
        return l.join("\n");
    }
    match cmd {
        "status" => {
            let n = if ty(&r["song"]) { song(&r["song"]) } else { "nothing loaded".into() };
            let st = if ty(&r["paused"]) { "paused" } else { "playing" };
            format!(
                "{st}: {n}\nposition {}, volume {}, {} in the queue",
                len(&r["position"]),
                t(&r["volume"]),
                t(&r["queue"])
            )
        }
        "plugins" => {
            let mut ps: Vec<&V> = ar(r, "plugins").iter().collect();
            ps.sort_by_key(|p| (!ty(&p["enabled"]), t(&p["name"]).to_lowercase()));
            let mut l = vec![];
            for p in ps {
                let (id, on) = (t(&p["id"]), if ty(&p["enabled"]) { "[on] " } else { "" });
                let ab = if ty(&p["description"]) { format!(" - {}", t(&p["description"])) } else { S::new() };
                let o: Vec<S> = ar(p, "settings").iter().map(t).filter(|x| *x != id).collect();
                let set = if o.is_empty() { S::new() } else { format!(" (settings: {}_*)", o.join("_*, ")) };
                l.push(format!("{on}{id}: {}{ab}{set}", t(&p["name"])));
            }
            l.join("\n")
        }
        "browse" => {
            let mut l = vec![format!("{} values", t(&r["total"]))];
            l.extend(ar(r, "values").iter().map(|v| format!("{} ({})", t(&v["value"]), t(&v["songs"]))));
            l.join("\n")
        }
        _ => r.to_string(),
    }
}
pub async fn call(tool: &str, a: &V) -> V {
    mcp_result(match tool {
        "music" => music(a).await,
        "media" => media(a).await,
        _ => Err(format!("no such tool: {tool}")),
    })
}

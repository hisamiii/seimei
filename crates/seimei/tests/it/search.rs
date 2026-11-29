//! History search against a real `seimei serve --dev`: what the user said is found by every word in any case, with its matches marked.

use serde_json::{Value, json};

use crate::access::{call, login, post_json, start_with};

#[test]
fn search_finds_what_was_said() {
    let srv = start_with("search", "");
    let p = srv.port;
    let cookie = login(p);
    for text in ["the ThinkPad deal", "a ThinkPad, no deal yet", "something else"] {
        let r = post_json(p, "/api/send", &[cookie.as_str()], &json!({"text": text}).to_string());
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let r = call(p, "GET", "/api/search?q=thinkpad%20DEAL", &[cookie.as_str()], b"");
    assert_eq!(r.status, 200, "{}", r.body);
    let body: Value = serde_json::from_str(&r.body).unwrap();
    let said: Vec<&Value> = body["hits"].as_array().unwrap().iter().filter(|h| h["type"] == "user").collect();
    assert_eq!(said.len(), 2, "{body}");
    assert_eq!(said[0]["in"], "chat");
    assert_eq!(said[0]["parts"], json!(["a ", "ThinkPad", ", no ", "deal", " yet"]), "the newest first");
    assert_eq!(said[1]["parts"], json!(["the ", "ThinkPad", " ", "deal", ""]));
    let older = format!("/api/search?q=deal&before={}", said[0]["t"]);
    let body: Value = serde_json::from_str(&call(p, "GET", &older, &[cookie.as_str()], b"").body).unwrap();
    assert!(body["hits"].as_array().unwrap().iter().all(|h| h["t"].as_f64() < said[0]["t"].as_f64()), "{body}");
    assert_eq!(call(p, "GET", "/api/search?q=deal&before=soon", &[cookie.as_str()], b"").status, 400);
    assert_eq!(call(p, "GET", "/api/search?q=deal", &[], b"").status, 401);
}

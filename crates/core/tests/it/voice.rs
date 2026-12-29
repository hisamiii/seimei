//! tests/cases/voice.json: private IP guard and voice config clamping.

use std::net::IpAddr;
use std::path::Path;

use serde_json::Value;

fn cases() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/cases/voice.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn private_ip_cases() {
    let doc = cases();
    let mut fails = vec![];
    for c in doc["private"].as_array().unwrap() {
        let ip: IpAddr = c[0].as_str().unwrap().parse().unwrap();
        if seimei_core::util::private_ip(ip) != c[1].as_bool().unwrap() {
            fails.push(format!("private {ip}"));
        }
    }
    assert!(fails.is_empty(), "voice.json private IP failed: {fails:?}");
}

#[test]
fn audio_speed_is_clamped() {
    let speed = |src: &str| {
        seimei_core::voice::Config::from_toml(Some(&toml::Value::Table(src.parse::<toml::Table>().unwrap())))
            .audio_speed
    };
    assert_eq!(speed(""), 1.0);
    assert_eq!(speed("audio_speed = 1"), 1.0);
    assert_eq!(speed("audio_speed = 1.2"), 1.2);
    assert_eq!(speed("audio_speed = 3"), 1.5);
    assert_eq!(speed("audio_speed = 0.1"), 0.5);
}

//! Session D-Bus client backed by `zbus` for KDE ScreenShot2 and the GNOME Shell extension.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Map, Value, json};
use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::zvariant::{OwnedValue, Value as ZVal};

use crate::backend::Env;

/// Connect to the session D-Bus named in `env` (`DBUS_SESSION_BUS_ADDRESS`), or `$XDG_RUNTIME_DIR/bus`.
pub fn session(env: &Env, run: &Path) -> Result<Connection, String> {
    let addr = env
        .iter()
        .find(|(k, _)| k == "DBUS_SESSION_BUS_ADDRESS")
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| format!("unix:path={}", run.join("bus").display()));
    Builder::address(addr.as_str())
        .map_err(|e| format!("the session bus: {e}"))?
        .build()
        .map_err(|e| format!("the session bus: {e}"))
}

/// Convert a D-Bus `a{sv}` dictionary into JSON for metadata lookups (width, height, stride, format).
pub fn dict_to_json(dict: HashMap<String, OwnedValue>) -> Value {
    let mut map = Map::new();
    for (k, v) in dict {
        let jv = match ZVal::from(v) {
            ZVal::U8(n) => json!(n),
            ZVal::Bool(b) => json!(b),
            ZVal::I16(n) => json!(n),
            ZVal::U16(n) => json!(n),
            ZVal::I32(n) => json!(n),
            ZVal::U32(n) => json!(n),
            ZVal::I64(n) => json!(n),
            ZVal::U64(n) => json!(n),
            ZVal::F64(n) => json!(n),
            ZVal::Str(s) => json!(s.as_str()),
            _ => continue,
        };
        map.insert(k, jv);
    }
    Value::Object(map)
}

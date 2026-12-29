//! Sandboxed HTML/SVG artifacts stored at `<state>/artifacts/<32hex>.(html|svg)` (mode 0600).

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::uploads::is_id;
use crate::util::{DirBuilderExt, OpenOptionsExt, hex, random_bytes};

pub const MAX_BYTES: usize = 2 << 20;
pub const SANDBOX_CSP: &str = "sandbox allow-scripts; default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:;";

pub struct Artifacts {
    dir: PathBuf,
}

impl Artifacts {
    pub fn new(state: &Path) -> Self {
        let dir = state.join("artifacts");
        let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
        Self { dir }
    }

    pub fn valid_kind(kind: &str) -> Option<&'static str> {
        match kind.trim().to_ascii_lowercase().as_str() {
            "html" => Some("html"),
            "svg" => Some("svg"),
            _ => None,
        }
    }

    pub fn media_type(kind: &str) -> &'static str {
        match kind {
            "html" => "text/html; charset=utf-8",
            "svg" => "image/svg+xml; charset=utf-8",
            _ => "application/octet-stream",
        }
    }

    pub fn check(kind: &str, data: &[u8]) -> Result<&'static str, String> {
        let kind = Self::valid_kind(kind).ok_or("artifact kind must be html or svg")?;
        if data.is_empty() {
            return Err("artifact content is empty".into());
        }
        if data.len() > MAX_BYTES {
            return Err("artifact is larger than 2 MB".into());
        }
        if std::str::from_utf8(data).is_err() {
            return Err("artifact content must be valid UTF-8".into());
        }
        Ok(kind)
    }

    pub fn save(&self, kind: &str, data: &[u8]) -> Result<(String, &'static str, usize), String> {
        let kind = Self::check(kind, data)?;
        let _ = std::fs::DirBuilder::new().mode(0o700).create(&self.dir);
        let id = hex(&random_bytes(16));
        let path = self.dir.join(format!("{id}.{kind}"));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| e.to_string())?;
        f.write_all(data).map_err(|e| e.to_string())?;
        Ok((id, kind, data.len()))
    }

    pub fn load(&self, id: &str) -> Option<(PathBuf, &'static str)> {
        if !is_id(id) {
            return None;
        }
        ["html", "svg"].into_iter().find_map(|k| {
            let p = self.dir.join(format!("{id}.{k}"));
            p.is_file().then_some((p, k))
        })
    }
}

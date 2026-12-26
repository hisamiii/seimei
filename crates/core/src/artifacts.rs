//! Interactive HTML and SVG artifacts shown inline as preview cards.
//! Untrusted content stored at `<state>/artifacts/<id>.<ext>` (mode 0600) and served only under a strict sandbox CSP.

use std::io::Write;
use crate::util::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::uploads::is_id;
use crate::util::{hex, random_bytes};

/// Maximum size for a single HTML or SVG artifact (2 MiB).
pub const MAX_BYTES: usize = 2 << 20;

/// Strict sandbox CSP for served artifacts so rendered HTML/SVG cannot reach the app origin or network.
pub const SANDBOX_CSP: &str = "sandbox allow-scripts; default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:;";

/// Stored artifacts under `<state>/artifacts`.
pub struct Artifacts {
    dir: PathBuf,
}

impl Artifacts {
    pub fn new(state: &Path) -> Artifacts {
        let dir = state.join("artifacts");
        let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
        Artifacts { dir }
    }

    /// Normalizes a kind string to `"html"` or `"svg"`.
    pub fn valid_kind(kind: &str) -> Option<&'static str> {
        match kind.trim().to_ascii_lowercase().as_str() {
            "html" => Some("html"),
            "svg" => Some("svg"),
            _ => None,
        }
    }

    /// HTTP Content-Type for an artifact kind.
    pub fn media_type(kind: &str) -> &'static str {
        match kind {
            "html" => "text/html; charset=utf-8",
            "svg" => "image/svg+xml; charset=utf-8",
            _ => "application/octet-stream",
        }
    }

    /// Validates kind, byte size cap, and UTF-8 before storing.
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

    /// Writes validated UTF-8 artifact bytes with mode 0600 and returns `(id, kind, size)`.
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

    /// Validates extension, size cap, and UTF-8 of an existing file and copies it into the artifacts dir.
    pub fn save_file(&self, kind: &str, path: &Path) -> Result<(String, &'static str, usize), String> {
        let kind = Self::valid_kind(kind).ok_or("artifact kind must be html or svg")?;
        let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
        let ext_ok = match kind {
            "html" => matches!(ext.as_str(), "html" | "htm"),
            "svg" => ext == "svg",
            _ => false,
        };
        if !ext_ok {
            return Err(format!("{kind} artifact file must end in .{kind}"));
        }
        let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("not a regular file".into());
        }
        if meta.len() > MAX_BYTES as u64 {
            return Err("artifact is larger than 2 MB".into());
        }
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        self.save(kind, &data)
    }

    /// Resolves a stored artifact id to `(path, kind)`; rejects malformed ids so traversal is impossible.
    pub fn load(&self, id: &str) -> Option<(PathBuf, &'static str)> {
        if !is_id(id) {
            return None;
        }
        for kind in ["html", "svg"] {
            let p = self.dir.join(format!("{id}.{kind}"));
            if p.is_file() {
                return Some((p, kind));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn saves_validates_and_loads_artifacts() {
        let dir = std::env::temp_dir().join(format!("seimei-artifacts-{}", crate::util::uuid4()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Artifacts::new(&dir);

        // Mode 0600 on stored files and 0700 on directory.
        let (id, kind, sz) = store.save("html", b"<h1>Hello</h1>").unwrap();
        assert_eq!((kind, sz), ("html", 14));
        let (path, loaded_kind) = store.load(&id).unwrap();
        assert_eq!(loaded_kind, "html");
        assert_eq!(std::fs::read(&path).unwrap(), b"<h1>Hello</h1>");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(dir.join("artifacts")).unwrap().permissions().mode() & 0o777, 0o700);
        }

        // SVG round-trip from file.
        let svg_src = dir.join("diagram.svg");
        std::fs::write(&svg_src, "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>").unwrap();
        let (sid, skind, _) = store.save_file("svg", &svg_src).unwrap();
        assert_eq!(skind, "svg");
        assert_eq!(store.load(&sid).unwrap().1, "svg");

        // Reject invalid kind, empty content, non-UTF-8, oversized content, wrong extension, and traversal ids.
        assert!(store.save("js", b"alert(1)").is_err());
        assert!(store.save("html", b"").is_err());
        assert!(store.save("html", &[0xff, 0xfe]).is_err());
        assert!(store.save("html", &vec![b'a'; MAX_BYTES + 1]).is_err());
        let txt = dir.join("notes.txt");
        std::fs::write(&txt, "hello").unwrap();
        assert!(store.save_file("html", &txt).is_err());
        assert!(store.load("../etc/passwd").is_none());
        assert!(store.load("short").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

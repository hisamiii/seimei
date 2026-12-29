//! Untrusted uploaded files under `<state>/uploads/<32hex>/<safe_name>` (mode 0600), pruned after 31 days.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

use crate::util::{DirBuilderExt, OpenOptionsExt, hex, mtime, now, random_bytes};

pub const MAX_BYTES: u64 = 50 << 20;
pub const KEEP_DAYS: f64 = 30.0;

pub fn safe_name(name: &str) -> String {
    let name: String = name.nfc().collect::<String>().replace('\\', "/");
    let last = name.rsplit('/').next().unwrap_or("");
    let cleaned: String =
        last.chars().map(|c| if c.is_alphanumeric() || c == '_' || ".-+,@() ".contains(c) { c } else { '_' }).collect();
    let mut name = cleaned.trim_matches([' ', '.']).to_string();
    if let Some((stem, ext)) = name.rsplit_once('.')
        && ext.chars().count() <= 12
    {
        let stem: String = stem.chars().take(100).collect();
        name = format!("{}.{ext}", stem.trim_end_matches([' ', '.']));
    }
    let name: String = name.chars().take(120).collect();
    if name.is_empty() { "file".into() } else { name }
}

pub fn kind(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "pdf" => "pdf",
        "zip" | "tar" | "gz" | "tgz" | "xz" | "zst" | "7z" | "rar" | "bz2" => "archive",
        "py" | "js" | "ts" | "kt" | "rs" | "c" | "cc" | "cpp" | "h" | "go" | "sh" | "json" | "toml" | "yaml"
        | "yml" | "xml" | "html" | "css" => "code",
        "mp3" | "wav" | "ogg" | "oga" | "opus" | "flac" | "m4a" | "aac" | "mid" | "midi" => "audio",
        "mp4" | "m4v" | "mkv" | "webm" | "mov" | "avi" | "mpeg" | "mpg" => "video",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "tif" | "tiff" | "ico" | "heic" | "avif" => "image",
        "txt" | "md" | "csv" | "tsv" | "log" | "rtf" | "ics" | "vcf" | "srt" | "vtt" => "text",
        _ => "file",
    }
}

pub fn is_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug)]
pub struct TooLarge;

pub struct Uploads {
    dir: PathBuf,
}

pub struct Incoming {
    id: String,
    path: PathBuf,
    file: Option<std::fs::File>,
    size: u64,
}

impl Incoming {
    pub fn write(&mut self, chunk: &[u8]) -> Result<(), TooLarge> {
        self.size += chunk.len() as u64;
        if self.size > MAX_BYTES {
            return Err(TooLarge);
        }
        self.file.as_mut().expect("open").write_all(chunk).map_err(|_| TooLarge)
    }

    pub fn finish(mut self) -> String {
        self.file = None;
        std::mem::take(&mut self.id)
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        if !self.id.is_empty()
            && let Some(dir) = self.path.parent()
        {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl Uploads {
    pub fn new(state: &Path) -> Self {
        let dir = state.join("uploads");
        let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
        Self { dir }
    }

    fn fresh(&self, name: &str) -> std::io::Result<(String, PathBuf)> {
        let id = hex(&random_bytes(16));
        let d = self.dir.join(&id);
        std::fs::DirBuilder::new().mode(0o700).create(&d)?;
        Ok((id, d.join(safe_name(name))))
    }

    pub fn receive(&self, name: &str) -> std::io::Result<Incoming> {
        let (id, path) = self.fresh(name)?;
        let file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        Ok(Incoming { id, path, file: Some(file), size: 0 })
    }

    pub fn save_bytes(&self, name: &str, bytes: &[u8]) -> Result<Value, String> {
        let mut inc = self.receive(name).map_err(|e| e.to_string())?;
        inc.write(bytes).map_err(|_| format!("files are limited to {} MB", MAX_BYTES >> 20))?;
        self.info(&inc.finish()).ok_or_else(|| "upload failed".into())
    }

    pub fn add(&self, src: &Path, name: Option<&str>) -> Result<Value, String> {
        let meta = std::fs::metadata(src).map_err(|_| "not a file")?;
        if !meta.is_file() {
            return Err("not a file".into());
        }
        if meta.len() > MAX_BYTES {
            return Err(format!("files are limited to {} MB", MAX_BYTES >> 20));
        }
        let fallback = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (id, path) = self.fresh(name.unwrap_or(&fallback)).map_err(|e| e.to_string())?;
        std::fs::copy(src, &path).map_err(|e| e.to_string())?;
        let _ = crate::util::set_mode(&path, 0o600);
        self.info(&id).ok_or_else(|| "copy failed".into())
    }

    pub fn prune(&self, at: Option<f64>) -> usize {
        let cut = at.unwrap_or_else(now) - (KEEP_DAYS + 1.0) * 86400.0;
        let mut gone = 0;
        for d in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let p = d.path();
            if !p.is_dir() || !is_id(&d.file_name().to_string_lossy()) {
                continue;
            }
            let newest = std::fs::read_dir(&p)
                .into_iter()
                .flatten()
                .flatten()
                .map(|f| mtime(&f.path()))
                .reduce(f64::max)
                .unwrap_or_else(|| mtime(&p));
            if newest < cut {
                match std::fs::remove_dir_all(&p) {
                    Ok(()) => gone += 1,
                    Err(e) => eprintln!("WARNING seimei: could not prune upload {}: {e}", p.display()),
                }
            }
        }
        gone
    }

    pub async fn run(self: std::sync::Arc<Self>) {
        loop {
            let me = self.clone();
            if let Ok(n) = tokio::task::spawn_blocking(move || me.prune(None)).await
                && n > 0
            {
                eprintln!("INFO seimei: pruned {n} old upload(s)");
            }
            tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self, id: &str) -> Option<PathBuf> {
        if !is_id(id) {
            return None;
        }
        let files: Vec<PathBuf> =
            std::fs::read_dir(self.dir.join(id)).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        (files.len() == 1).then(|| files[0].clone())
    }

    pub fn info(&self, id: &str) -> Option<Value> {
        let p = self.path(id)?;
        let name = p.file_name()?.to_string_lossy().into_owned();
        let size = std::fs::metadata(&p).ok()?.len();
        Some(json!({"id": id, "name": name, "size": size, "kind": kind(&name), "path": p.to_string_lossy()}))
    }

    pub fn prepare_media(&self, id: &str) -> Option<PathBuf> {
        let src = self.path(id)?;
        if !crate::files::is_animated_gif_file(&src) {
            return None;
        }
        crate::files::gif_to_mp4(&src, &video_out_path(&src)?).ok()
    }
}

fn video_out_path(src: &Path) -> Option<PathBuf> {
    let stem = src.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("video");
    Some(src.parent()?.join("video").join(format!("{stem}.mp4")))
}

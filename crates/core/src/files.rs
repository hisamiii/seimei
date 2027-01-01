//! Stored chat images, WebP thumbnails, animated GIF detection, and GIF->MP4 conversion.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::util::{DirBuilderExt, hex, random_bytes};

pub const MAX_BYTES: usize = 20 << 20;
pub const MAX_MODEL_BYTES: usize = 5 << 20;
const THUMB: u32 = 1280;
const LOCAL_THUMB_CAP: usize = 128;
const MAX_PIXELS: u64 = 100_000_000;
const VIDEO_MAX_SIDE: u32 = 1280;
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(15);

fn thumb_min_bytes(p: &Path) -> u64 {
    if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("png")) {
        64 << 10
    } else {
        300 << 10
    }
}

fn local_thumb_key(src: &Path, size: u64, mtime_nanos: u128) -> String {
    let (mut h1, mut h2) = (0xcbf29ce484222325u64, 0x84222325cbf29ce4u64);
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h1 = (h1 ^ b as u64).wrapping_mul(0x100000001b3);
            h2 = h2.wrapping_mul(0x100000001b3) ^ b as u64;
        }
    };
    mix(src.as_os_str().as_encoded_bytes());
    mix(&size.to_le_bytes());
    mix(&mtime_nanos.to_le_bytes());
    format!("local-{h1:016x}{h2:016x}-{THUMB}.webp")
}

pub fn sniff(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn ext(kind: &str) -> &'static str {
    match kind {
        "image/jpeg" => ".jpg",
        "image/png" => ".png",
        "image/webp" => ".webp",
        _ => ".gif",
    }
}

pub struct Files {
    dir: PathBuf,
    thumbs: PathBuf,
    videos: PathBuf,
    sizes: Mutex<HashMap<String, Option<[u32; 2]>>>,
}

impl Files {
    pub fn new(state: &Path) -> Self {
        let dir = state.join("files");
        let (thumbs, videos) = (dir.join("thumbs"), dir.join("video"));
        let _ = std::fs::create_dir_all(&thumbs);
        Self { dir, thumbs, videos, sizes: Mutex::default() }
    }

    pub fn check(data: &[u8]) -> Result<&'static str, String> {
        let kind = sniff(data).ok_or("not a PNG, JPEG, WebP or GIF image")?;
        if data.len() > MAX_BYTES {
            return Err("image is larger than 20 MB".into());
        }
        Ok(kind)
    }

    pub fn save(&self, data: &[u8]) -> Result<(String, &'static str), String> {
        let kind = Self::check(data)?;
        let name = format!("{}{}", hex(&random_bytes(16)), ext(kind));
        std::fs::write(self.dir.join(&name), data).map_err(|e| e.to_string())?;
        Ok((name, kind))
    }

    pub fn path(&self, name: &str) -> Option<PathBuf> {
        let (stem, ext) = name.split_once('.')?;
        let safe_stem = !stem.is_empty()
            && stem.len() <= 96
            && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        let ok = (crate::uploads::is_id(stem) || safe_stem) && matches!(ext, "jpg" | "png" | "webp" | "gif");
        let p = self.dir.join(name);
        (ok && p.is_file()).then_some(p)
    }

    pub fn dims(&self, name: &str) -> Option<[u32; 2]> {
        if let Some(d) = self.sizes.lock().unwrap().get(name) {
            return *d;
        }
        let d = imagesize::size(self.path(name)?).ok().map(|s| [s.width as u32, s.height as u32]);
        let mut sizes = self.sizes.lock().unwrap();
        if sizes.len() >= 512 {
            sizes.clear();
        }
        sizes.insert(name.into(), d);
        d
    }

    pub fn evict_idle(&self) {
        let mut sizes = self.sizes.lock().unwrap();
        sizes.clear();
        sizes.shrink_to_fit();
    }

    pub fn video(&self, name: &str) -> Result<PathBuf, String> {
        let src = self.path(name).ok_or_else(|| "unknown image".to_string())?;
        let stem = name.split('.').next().unwrap_or("");
        gif_to_mp4(&src, &self.videos.join(format!("{stem}.mp4")))
    }

    pub fn thumb(&self, name: &str) -> Option<PathBuf> {
        let src = self.path(name)?;
        let stem = name.split('.').next().unwrap_or("");
        let out = self.thumbs.join(format!("{stem}-{THUMB}.webp"));
        if out.is_file() {
            return Some(out);
        }
        let size = std::fs::metadata(&src).ok()?.len();
        if size <= thumb_min_bytes(&src) {
            return Some(src);
        }
        if make_thumb(&src, &out, name.ends_with(".webp")).is_some()
            && std::fs::metadata(&out).is_ok_and(|m| m.len() < size)
        {
            return Some(out);
        }
        let _ = std::fs::remove_file(&out);
        Some(src)
    }

    pub fn local_thumb(&self, src: &Path, size: u64, mtime_nanos: u128) -> Option<PathBuf> {
        if size <= thumb_min_bytes(src) {
            return None;
        }
        let out = self.thumbs.join(local_thumb_key(src, size, mtime_nanos));
        if out.is_file() {
            return Some(out);
        }
        let is_webp = src.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("webp"));
        if make_thumb(src, &out, is_webp).is_some() && std::fs::metadata(&out).is_ok_and(|m| m.len() < size) {
            self.prune_local_thumbs();
            return Some(out);
        }
        let _ = std::fs::remove_file(&out);
        None
    }

    fn prune_local_thumbs(&self) {
        let Ok(rd) = std::fs::read_dir(&self.thumbs) else { return };
        let mut local: Vec<_> = rd
            .flatten()
            .filter_map(|e| {
                e.file_name().to_string_lossy().starts_with("local-").then(|| {
                    (e.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(std::time::UNIX_EPOCH), e.path())
                })
            })
            .collect();
        if local.len() > LOCAL_THUMB_CAP {
            local.sort_by_key(|(t, _)| *t);
            for (_, p) in local.iter().take(local.len() - LOCAL_THUMB_CAP) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

fn make_thumb(src: &Path, out: &Path, is_webp: bool) -> Option<()> {
    let data = std::fs::read(src).ok()?;
    let (w, h) = imagesize::blob_size(&data).ok().map(|s| (s.width as u64, s.height as u64))?;
    let anim = if data.starts_with(b"GIF8") {
        is_animated_gif(&data)
    } else {
        data.len() > 20 && &data[12..16] == b"VP8X" && data[20] & 0x02 != 0
    };
    if w.saturating_mul(h) > MAX_PIXELS || anim || (w.max(h) <= THUMB as u64 && is_webp) {
        return None;
    }
    let img = image::load_from_memory(&data).ok()?;
    drop(data);
    let img =
        if w.max(h) > THUMB as u64 { img.resize(THUMB, THUMB, image::imageops::FilterType::Lanczos3) } else { img };
    let img = if img.color().has_alpha() {
        image::DynamicImage::ImageRgba8(img.to_rgba8())
    } else {
        image::DynamicImage::ImageRgb8(img.to_rgb8())
    };
    let enc = webp::Encoder::from_image(&img).ok()?;
    let mut cfg = webp::WebPConfig::new().ok()?;
    (cfg.quality, cfg.method) = (82.0, 4);
    let webp = enc.encode_advanced(&cfg).ok()?;
    drop(img);
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let tmp = out.with_extension(format!("tmp.{}.{}", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)));
    let ok = std::fs::write(&tmp, &*webp).is_ok() && std::fs::rename(&tmp, out).is_ok();
    drop(webp);
    crate::util::trim_heap();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    Some(())
}

pub fn is_animated_gif(data: &[u8]) -> bool {
    if data.len() < 13 || !(data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        return false;
    }
    let mut i = 13usize + if data[10] & 0x80 != 0 { 3usize << ((data[10] & 7) + 1) } else { 0 };
    let mut frames = 0u32;
    let skip_subs = |i: &mut usize| {
        while *i < data.len() {
            let n = data[*i] as usize;
            *i += 1;
            if n == 0 {
                break;
            }
            *i = i.saturating_add(n);
        }
    };
    while i < data.len() {
        match data[i] {
            0x2C => {
                frames += 1;
                if frames > 1 {
                    return true;
                }
                if i + 10 > data.len() {
                    break;
                }
                let p = data[i + 9];
                i += 10 + if p & 0x80 != 0 { 3usize << ((p & 7) + 1) } else { 0 } + 1;
                skip_subs(&mut i);
            }
            0x21 => {
                i = i.saturating_add(2);
                skip_subs(&mut i);
            }
            _ => break,
        }
    }
    false
}

pub fn is_animated_gif_file(path: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut head = [0u8; 6];
    if f.read_exact(&mut head).is_err() || (&head != b"GIF87a" && &head != b"GIF89a") {
        return false;
    }
    if f.metadata().is_ok_and(|m| m.len() > MAX_BYTES as u64) || f.seek(SeekFrom::Start(0)).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).is_ok() && is_animated_gif(&buf)
}

pub fn gif_to_mp4(src: &Path, out: &Path) -> Result<PathBuf, String> {
    gif_to_mp4_with("ffmpeg", src, out, FFMPEG_TIMEOUT)
}

pub fn gif_to_mp4_with(bin: &str, src: &Path, out: &Path, timeout: Duration) -> Result<PathBuf, String> {
    if out.is_file() {
        return Ok(out.to_path_buf());
    }
    if let Some(p) = out.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(p).map_err(|e| e.to_string())?;
    }
    let vf = format!(
        "scale=if(gt(iw\\,{VIDEO_MAX_SIDE})\\,{VIDEO_MAX_SIDE}\\,iw):if(gt(ih\\,{VIDEO_MAX_SIDE})\\,{VIDEO_MAX_SIDE}\\,ih):force_original_aspect_ratio=decrease,pad=ceil(iw/2)*2:ceil(ih/2)*2"
    );
    let codecs: &[&[&str]] = &[
        &["-c:v", "libx264", "-preset", "veryfast", "-crf", "23"],
        &["-c:v", "libopenh264"],
        &["-c:v", "mpeg4", "-q:v", "5"],
    ];
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let deadline = Instant::now() + timeout;
    let mut last_err = String::from("ffmpeg conversion failed");
    for codec in codecs {
        let Some(rem) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else {
            return Err("ffmpeg timed out".into());
        };
        let stem = out.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
        let tmp = out.with_file_name(format!(
            "{stem}.tmp.{}.{}.mp4",
            std::process::id(),
            WRITES.fetch_add(1, Ordering::Relaxed)
        ));
        let mut cmd = Command::new(bin);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
            .arg(src)
            .args(["-an", "-vf", &vf])
            .args(*codec)
            .args(["-pix_fmt", "yuv420p", "-movflags", "+faststart", "-f", "mp4"])
            .arg(&tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(format!("{bin} not found")),
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        let start = Instant::now();
        let res = loop {
            match child.try_wait() {
                Ok(Some(st)) if st.success() && std::fs::metadata(&tmp).is_ok_and(|m| m.len() > 0) => break Ok(()),
                Ok(Some(st)) => break Err(format!("ffmpeg exited with {st}")),
                Ok(None) if start.elapsed() >= rem => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::remove_file(&tmp);
                    return Err("ffmpeg timed out".into());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(e.to_string());
                }
            }
        };
        match res {
            Ok(()) => {
                let _ = crate::util::set_mode(&tmp, 0o600);
                if std::fs::rename(&tmp, out).is_ok() {
                    return Ok(out.to_path_buf());
                }
                let _ = std::fs::remove_file(&tmp);
                return Err("could not finalize converted video".into());
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                last_err = e;
            }
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_accepts_hashed_and_plain_safe_image_names() {
        let dir =
            std::env::temp_dir().join(format!("seimei-files-test-{}", crate::util::hex(&crate::util::random_bytes(8))));
        let files = Files::new(&dir);
        std::fs::write(files.dir.join("thermal-plot.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::write(files.dir.join("0123456789abcdef0123456789abcdef.jpg"), b"\xff\xd8\xff").unwrap();
        assert!(files.path("thermal-plot.png").is_some());
        assert!(files.path("0123456789abcdef0123456789abcdef.jpg").is_some());
        assert!(files.path("../thermal-plot.png").is_none());
        assert!(files.path("thermal plot.png").is_none());
        assert!(files.path("thermal-plot.exe").is_none());
        assert!(files.path(".png").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Images in both directions: photos from the phone, pictures the dispatcher shows. The original is kept as sent;
//! chats show a thumbnail (WebP, THUMB px on the long side) made once and cached, and the full-screen viewer and Save load the original.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::util::{hex, random_bytes};

pub const MAX_BYTES: usize = 20 << 20;
/// What the model accepts per image; bigger uploads are refused (the page shrinks photos first).
pub const MAX_MODEL_BYTES: usize = 5 << 20;
const THUMB: u32 = 1280;
/// An original this small is its own thumbnail; PNGs convert above 64 KiB because WebP shrinks them 3-5x.
const THUMB_MIN_BYTES: u64 = 300 << 10;
const THUMB_MIN_PNG_BYTES: u64 = 64 << 10;
const LOCAL_THUMB_CAP: usize = 128;

fn thumb_min_bytes(path: &Path) -> u64 {
    if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("png")) {
        THUMB_MIN_PNG_BYTES
    } else {
        THUMB_MIN_BYTES
    }
}

/// Deterministic 128-bit FNV-1a key for caching local file thumbnails by canonical path, size, and mtime.
fn local_thumb_key(src: &Path, size: u64, mtime_nanos: u128) -> String {
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h1 ^= b as u64;
            h1 = h1.wrapping_mul(0x100000001b3);
            h2 = h2.wrapping_mul(0x100000001b3);
            h2 ^= b as u64;
        }
    };
    mix(src.as_os_str().as_encoded_bytes());
    mix(&size.to_le_bytes());
    mix(&mtime_nanos.to_le_bytes());
    format!("local-{h1:016x}{h2:016x}-{THUMB}.webp")
}
const MAX_PIXELS: u64 = 100_000_000;
const VIDEO_MAX_SIDE: u32 = 1280;
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(15);

/// The real type from the first bytes. Names and claims are never trusted; SVG is never accepted.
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

/// <32 hex>.(jpg|png|webp|gif)
fn valid_name(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else { return false };
    crate::uploads::is_id(stem) && matches!(ext, "jpg" | "png" | "webp" | "gif")
}

pub struct Files {
    dir: PathBuf,
    thumbs: PathBuf,
    videos: PathBuf,
    sizes: Mutex<HashMap<String, Option<[u32; 2]>>>,
}

impl Files {
    pub fn new(state: &Path) -> Files {
        let dir = state.join("files");
        let thumbs = dir.join("thumbs");
        let videos = dir.join("video");
        let _ = std::fs::create_dir_all(&thumbs);
        Files { dir, thumbs, videos, sizes: Mutex::new(HashMap::new()) }
    }

    /// Whether the bytes are an image it stores; its media type.
    pub fn check(data: &[u8]) -> Result<&'static str, String> {
        let kind = sniff(data).ok_or("not a PNG, JPEG, WebP or GIF image")?;
        if data.len() > MAX_BYTES {
            return Err("image is larger than 20 MB".into());
        }
        Ok(kind)
    }

    /// Store image bytes; returns (name, media type).
    pub fn save(&self, data: &[u8]) -> Result<(String, &'static str), String> {
        let kind = Files::check(data)?;
        let name = format!("{}{}", hex(&random_bytes(16)), ext(kind));
        std::fs::write(self.dir.join(&name), data).map_err(|e| e.to_string())?;
        Ok((name, kind))
    }

    /// The stored file for a name the page sent; None for a name that is not one of ours.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        let p = self.dir.join(name);
        (valid_name(name) && p.is_file()).then_some(p)
    }

    /// [width, height] of a stored image (only its header is read), so pages can reserve its space. Only stored files are cached.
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

    /// Drops cached image dimensions when idle so long-running servers do not hold stale entries.
    pub fn evict_idle(&self) {
        let mut sizes = self.sizes.lock().unwrap();
        sizes.clear();
        sizes.shrink_to_fit();
    }

    /// A cached MP4 copy of an animated GIF so video-capable models can inspect every frame.
    pub fn video(&self, name: &str) -> Result<PathBuf, String> {
        let src = self.path(name).ok_or_else(|| "unknown image".to_string())?;
        let stem = name.split('.').next().unwrap_or("");
        let out = self.videos.join(format!("{stem}.mp4"));
        gif_to_mp4(&src, &out)
    }

    /// The chat-sized picture: a cached WebP, or the original when it is small already or animated.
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
        match make_thumb(&src, &out, name.ends_with(".webp")) {
            Some(()) if std::fs::metadata(&out).map(|m| m.len() < size).unwrap_or(false) => Some(out),
            Some(()) => {
                // A thumbnail that came out bigger than the original is no use.
                let _ = std::fs::remove_file(&out);
                Some(src)
            }
            None => Some(src),
        }
    }

    /// Cached WebP thumbnail for an arbitrary host image served via `/api/local?raw=1&w=thumb`.
    /// Returns None when the original should be served directly (small enough, animated, or not smaller).
    pub fn local_thumb(&self, src: &Path, size: u64, mtime_nanos: u128) -> Option<PathBuf> {
        if size <= thumb_min_bytes(src) {
            return None;
        }
        let out = self.thumbs.join(local_thumb_key(src, size, mtime_nanos));
        if out.is_file() {
            return Some(out);
        }
        let is_webp = src.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("webp"));
        match make_thumb(src, &out, is_webp) {
            Some(()) if std::fs::metadata(&out).map(|m| m.len() < size).unwrap_or(false) => {
                self.prune_local_thumbs();
                Some(out)
            }
            Some(()) => {
                let _ = std::fs::remove_file(&out);
                None
            }
            None => None,
        }
    }

    fn prune_local_thumbs(&self) {
        let Ok(rd) = std::fs::read_dir(&self.thumbs) else { return };
        let mut local: Vec<(std::time::SystemTime, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name();
                if !name.to_string_lossy().starts_with("local-") {
                    return None;
                }
                let mtime = e.metadata().ok()?.modified().unwrap_or(std::time::UNIX_EPOCH);
                Some((mtime, e.path()))
            })
            .collect();
        if local.len() <= LOCAL_THUMB_CAP {
            return;
        }
        local.sort_by_key(|(t, _)| *t);
        for (_, p) in local.iter().take(local.len() - LOCAL_THUMB_CAP) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// None when the original should be shown as is (animated, small enough, unreadable).
fn make_thumb(src: &Path, out: &Path, is_webp: bool) -> Option<()> {
    let data = std::fs::read(src).ok()?;
    let (w, h) = imagesize::blob_size(&data).ok().map(|s| (s.width as u64, s.height as u64))?;
    if w.saturating_mul(h) > MAX_PIXELS || animated(&data) || (w.max(h) <= THUMB as u64 && is_webp) {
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
    cfg.quality = 82.0;
    cfg.method = 4;
    let webp = enc.encode_advanced(&cfg).ok()?;
    drop(img);
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = out.with_extension(format!("tmp.{}.{n}", std::process::id()));
    let ok = std::fs::write(&tmp, &*webp).is_ok() && std::fs::rename(&tmp, out).is_ok();
    drop(webp);
    crate::util::trim_heap();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    Some(())
}

/// Whether `data` is a GIF with more than one frame, counted from image descriptors without decoding RGBA pixels.
pub fn is_animated_gif(data: &[u8]) -> bool {
    if data.len() < 13 || !(data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        return false;
    }
    let packed = data[10];
    let mut i = 13usize;
    if (packed & 0x80) != 0 {
        let gct = 3usize << ((packed & 0x07) + 1);
        i = i.saturating_add(gct);
    }
    let mut frames = 0u32;
    while i < data.len() {
        match data[i] {
            0x2C => {
                // Image descriptor: 10-byte header, optional local color table, LZW min code size, sub-blocks.
                frames += 1;
                if frames > 1 {
                    return true;
                }
                if i + 10 > data.len() {
                    break;
                }
                let img_packed = data[i + 9];
                i += 10;
                if (img_packed & 0x80) != 0 {
                    let lct = 3usize << ((img_packed & 0x07) + 1);
                    i = i.saturating_add(lct);
                }
                // LZW minimum code size byte, then length-prefixed sub-blocks terminated by 0x00.
                i = i.saturating_add(1);
                while i < data.len() {
                    let sub = data[i] as usize;
                    i += 1;
                    if sub == 0 {
                        break;
                    }
                    i = i.saturating_add(sub);
                }
            }
            0x21 => {
                // Extension block: introducer, label, then length-prefixed sub-blocks terminated by 0x00.
                i = i.saturating_add(2);
                while i < data.len() {
                    let sub = data[i] as usize;
                    i += 1;
                    if sub == 0 {
                        break;
                    }
                    i = i.saturating_add(sub);
                }
            }
            0x3B => break,
            _ => break,
        }
    }
    false
}

/// Whether the file at `path` is a GIF with more than one frame, without decoding RGBA pixels.
pub fn is_animated_gif_file(path: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut head = [0u8; 6];
    if f.read_exact(&mut head).is_err() || (&head != b"GIF87a" && &head != b"GIF89a") {
        return false;
    }
    if f.metadata().is_ok_and(|m| m.len() > MAX_BYTES as u64) {
        return false;
    }
    if f.seek(SeekFrom::Start(0)).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).is_ok() && is_animated_gif(&buf)
}

/// A GIF with more than one frame, or a WebP with the animation flag.
fn animated(data: &[u8]) -> bool {
    if data.starts_with(b"GIF8") {
        return is_animated_gif(data);
    }
    // VP8X header: the animation bit of its flags byte.
    data.len() > 20 && &data[12..16] == b"VP8X" && data[20] & 0x02 != 0
}

/// Convert an animated GIF to a lightweight yuv420p MP4 at `out`, reusing a cached copy if present.
pub fn gif_to_mp4(src: &Path, out: &Path) -> Result<PathBuf, String> {
    gif_to_mp4_with("ffmpeg", src, out, FFMPEG_TIMEOUT)
}

/// Convert an animated GIF to MP4 using `bin`, trying H.264 encoders before falling back to MPEG-4.
pub fn gif_to_mp4_with(bin: &str, src: &Path, out: &Path, timeout: Duration) -> Result<PathBuf, String> {
    if out.is_file() {
        return Ok(out.to_path_buf());
    }
    if let Some(parent) = out.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent).map_err(|e| e.to_string())?;
    }
    // Even dimensions are required by yuv420p encoders; cap long side to keep uploads small.
    let vf = format!(
        "scale=if(gt(iw\\,{VIDEO_MAX_SIDE})\\,{VIDEO_MAX_SIDE}\\,iw):if(gt(ih\\,{VIDEO_MAX_SIDE})\\,{VIDEO_MAX_SIDE}\\,ih):force_original_aspect_ratio=decrease,pad=ceil(iw/2)*2:ceil(ih/2)*2"
    );
    let codecs: &[&[&str]] = &[
        &["-c:v", "libx264", "-preset", "veryfast", "-crf", "23"],
        &["-c:v", "libopenh264"],
        &["-c:v", "mpeg4", "-q:v", "5"],
    ];
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let deadline = Instant::now() + timeout;
    let mut last_err = String::from("ffmpeg conversion failed");
    for codec in codecs {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return Err("ffmpeg timed out".into());
        };
        if rem.is_zero() {
            return Err("ffmpeg timed out".into());
        }
        let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stem = out.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
        let tmp = out.with_file_name(format!("{stem}.tmp.{}.{n}.mp4", std::process::id()));
        match run_ffmpeg(bin, src, &tmp, &vf, codec, rem) {
            Ok(()) => {
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                if std::fs::rename(&tmp, out).is_ok() {
                    return Ok(out.to_path_buf());
                }
                let _ = std::fs::remove_file(&tmp);
                return Err("could not finalize converted video".into());
            }
            Err(FfmpegErr::NotFound) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("{bin} not found"));
            }
            Err(FfmpegErr::Timeout) => {
                let _ = std::fs::remove_file(&tmp);
                return Err("ffmpeg timed out".into());
            }
            Err(FfmpegErr::Failed(e)) => {
                let _ = std::fs::remove_file(&tmp);
                last_err = e;
            }
        }
    }
    Err(last_err)
}

enum FfmpegErr {
    NotFound,
    Timeout,
    Failed(String),
}

fn run_ffmpeg(bin: &str, src: &Path, out: &Path, vf: &str, codec: &[&str], timeout: Duration) -> Result<(), FfmpegErr> {
    let mut cmd = Command::new(bin);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(src)
        .args(["-an", "-vf", vf])
        .args(codec)
        .args(["-pix_fmt", "yuv420p", "-movflags", "+faststart", "-f", "mp4"])
        .arg(out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(FfmpegErr::NotFound),
        Err(e) => return Err(FfmpegErr::Failed(e.to_string())),
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() && std::fs::metadata(out).map(|m| m.len() > 0).unwrap_or(false) {
                    return Ok(());
                }
                return Err(FfmpegErr::Failed(format!("ffmpeg exited with {status}")));
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(FfmpegErr::Timeout);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(FfmpegErr::Failed(e.to_string()));
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn saves_sniffs_and_thumbs() {
        let dir = std::env::temp_dir().join(format!("seimei-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let f = Files::new(&dir);
        assert!(f.save(b"<svg xmlns=...>").is_err());
        // A noisy 2000x1500 PNG: over the size floor, so it gets a WebP thumbnail.
        let mut img = image::RgbImage::new(2000, 1500);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgb([(x * 7 % 251) as u8, (y * 13 % 241) as u8, ((x ^ y) % 256) as u8]);
        }
        let mut png = vec![];
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let (name, kind) = f.save(&png).unwrap();
        assert_eq!(kind, "image/png");
        assert_eq!(f.dims(&name), Some([2000, 1500]));
        let t = f.thumb(&name).unwrap();
        assert!(t.to_string_lossy().ends_with("-1280.webp"), "{t:?}");
        let s = imagesize::size(&t).unwrap();
        assert_eq!((s.width, s.height), (1280, 960));
        assert_eq!(f.thumb(&name).unwrap(), t, "cached");
        assert!(f.path("../x.png").is_none() && f.path("0123.png").is_none());
        assert!(f.dims("../x.png").is_none() && f.dims("0123.png").is_none());
        assert_eq!(f.sizes.lock().unwrap().len(), 1, "only stored files are cached");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn concurrent_thumbs_write_distinct_temp_files() {
        let dir = std::env::temp_dir().join(format!("seimei-files-race-{}", crate::util::uuid4()));
        let _ = std::fs::remove_dir_all(&dir);
        let f = std::sync::Arc::new(Files::new(&dir));
        let mut img = image::RgbImage::new(1600, 1200);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgb([(x * 5 % 251) as u8, (y * 11 % 241) as u8, ((x + y) % 256) as u8]);
        }
        let mut png = vec![];
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let (name, _) = f.save(&png).unwrap();
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (f, name) = (f.clone(), name.clone());
                std::thread::spawn(move || f.thumb(&name).unwrap())
            })
            .collect();
        for t in threads {
            let p = t.join().unwrap();
            assert!(p.to_string_lossy().ends_with("-1280.webp"));
            assert_eq!(imagesize::size(&p).unwrap().width, 1280);
        }
        let leftovers: Vec<_> = std::fs::read_dir(&f.thumbs)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    pub(crate) fn make_test_gif(frames: usize, w: u32, h: u32) -> Vec<u8> {
        use image::codecs::gif::GifEncoder;
        use image::{Delay, Frame, Rgba, RgbaImage};
        let mut out = vec![];
        {
            let mut enc = GifEncoder::new(&mut out);
            for i in 0..frames {
                let color = if i % 2 == 0 { Rgba([220, 40, 40, 255]) } else { Rgba([40, 80, 220, 255]) };
                let img = RgbaImage::from_pixel(w, h, color);
                enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(100, 1))).unwrap();
            }
        }
        out
    }

    #[test]
    fn animated_gif_detection_and_static_preservation() {
        let dir = std::env::temp_dir().join(format!("seimei-gif-detect-{}", crate::util::uuid4()));
        let _ = std::fs::remove_dir_all(&dir);
        let f = Files::new(&dir);

        let anim = make_test_gif(2, 17, 15);
        let single = make_test_gif(1, 17, 15);
        let mut png = vec![];
        image::RgbImage::from_pixel(16, 16, image::Rgb([10, 20, 30]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();

        assert!(is_animated_gif(&anim));
        assert!(!is_animated_gif(&single));
        assert!(!is_animated_gif(&png));
        assert!(!is_animated_gif(b"not a gif"));

        let (anim_name, anim_kind) = f.save(&anim).unwrap();
        let (single_name, single_kind) = f.save(&single).unwrap();
        let (png_name, png_kind) = f.save(&png).unwrap();
        assert_eq!(anim_kind, "image/gif");
        assert_eq!(single_kind, "image/gif");
        assert_eq!(png_kind, "image/png");

        assert!(is_animated_gif_file(&f.path(&anim_name).unwrap()));
        assert!(!is_animated_gif_file(&f.path(&single_name).unwrap()));
        assert!(!is_animated_gif_file(&f.path(&png_name).unwrap()));

        // Animated GIFs keep their original file as thumbnail, never flattened to WebP.
        assert_eq!(f.thumb(&anim_name).unwrap(), f.path(&anim_name).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn animated_gif_converts_to_mp4_and_falls_back_gracefully() {
        let dir = std::env::temp_dir().join(format!("seimei-gif-mp4-{}", crate::util::uuid4()));
        let _ = std::fs::remove_dir_all(&dir);
        let f = Files::new(&dir);

        // Odd dimensions verify the even-dimension pad filter.
        let anim = make_test_gif(3, 19, 15);
        let (name, _) = f.save(&anim).unwrap();
        let src = f.path(&name).unwrap();

        // Missing or failing ffmpeg returns Err without leaving temp files behind.
        let miss_out = dir.join("miss/out.mp4");
        assert!(gif_to_mp4_with("seimei-nonexistent-ffmpeg-bin", &src, &miss_out, Duration::from_secs(2)).is_err());
        assert!(!miss_out.exists());

        let fail_out = dir.join("fail/out.mp4");
        assert!(gif_to_mp4_with("/bin/false", &src, &fail_out, Duration::from_secs(2)).is_err());
        assert!(!fail_out.exists());
        let leftovers: Vec<_> = std::fs::read_dir(dir.join("fail"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // Timeout kills a hung encoder promptly.
        let slow_bin = dir.join("slow.sh");
        std::fs::write(&slow_bin, "#!/bin/sh\nsleep 5\n").unwrap();
        std::fs::set_permissions(&slow_bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        let slow_out = dir.join("slow/out.mp4");
        let t0 = Instant::now();
        let err = gif_to_mp4_with(slow_bin.to_str().unwrap(), &src, &slow_out, Duration::from_millis(80)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(t0.elapsed() < Duration::from_secs(2));
        assert!(!slow_out.exists());

        // Real ffmpeg conversion when installed.
        if Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok() {
            let mp4 = f.video(&name).unwrap();
            let bytes = std::fs::read(&mp4).unwrap();
            assert!(bytes.len() > 16 && &bytes[4..8] == b"ftyp", "expected MP4 header");
            assert_eq!(f.video(&name).unwrap(), mp4, "second call uses cached MP4");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Embeds the web UI (web/) in the binary: `$OUT_DIR/web.rs` lists each file, pre-compressed with gzip when smaller.
use std::io::Write;
use std::path::{Path, PathBuf};

fn is_compressible(name: &str) -> bool {
    matches!(
        name.rsplit('.').next().unwrap_or(""),
        "html" | "css" | "js" | "webmanifest" | "json" | "svg" | "txt" | "LICENSE"
    )
}

fn main() {
    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web").canonicalize().expect("web/");
    println!("cargo:rerun-if-changed={}", web.display());
    let mut files: Vec<PathBuf> = vec![];
    let mut stack = vec![web.clone()];
    while let Some(dir) = stack.pop() {
        println!("cargo:rerun-if-changed={}", dir.display());
        for e in std::fs::read_dir(&dir).expect("web/").flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                files.push(p);
            }
        }
    }
    files.sort();
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let gz_dir = out_dir.join("web_gz");
    let _ = std::fs::create_dir_all(&gz_dir);
    let mut out = String::from("pub static WEB: &[(&str, &[u8], bool)] = &[\n");
    for (idx, p) in files.iter().enumerate() {
        let name = p.strip_prefix(&web).unwrap().to_string_lossy().replace('\\', "/");
        // Keep HTML templates uncompressed so startup can rewrite asset URLs without decompressing them.
        let keep_raw =
            matches!(name.as_str(), "index.html" | "login.html" | "manifest.webmanifest" | "sw.js" | "style.css");
        if !keep_raw && is_compressible(&name) {
            let raw = std::fs::read(p).expect("read web asset");
            if raw.len() >= 256 {
                let mut enc =
                    flate2::write::GzEncoder::new(Vec::with_capacity(raw.len() / 3), flate2::Compression::best());
                enc.write_all(&raw).expect("gzip web asset");
                let gz = enc.finish().expect("finish gzip");
                if gz.len() < raw.len() {
                    let gz_path = gz_dir.join(format!("{idx}.gz"));
                    std::fs::write(&gz_path, &gz).expect("write compressed web asset");
                    out.push_str(&format!(
                        "    ({name:?}, include_bytes!({:?}), true),\n",
                        gz_path.display().to_string()
                    ));
                    continue;
                }
            }
        }
        out.push_str(&format!("    ({name:?}, include_bytes!({:?}), false),\n", p.display().to_string()));
    }
    out.push_str("];\n");
    std::fs::write(out_dir.join("web.rs"), out).unwrap();
}

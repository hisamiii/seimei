use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;
use serde_json::Value;
use crate::util::has_bytes;
pub struct JsonlTail {
    reader: BufReader<File>,
    offset: u64,
    buf: Vec<u8>,
}
impl JsonlTail {
    pub fn open(path: &Path, offset: u64) -> Option<Self> {
        let mut file = File::open(path).ok()?;
        if offset > 0 && file.seek(SeekFrom::Start(offset)).is_err() {
            return None;
        }
        Some(Self { reader: BufReader::new(file), offset, buf: Vec::new() })
    }
    pub fn next_line(&mut self) -> Option<(&[u8], u64)> {
        self.buf.clear();
        let n = self.reader.read_until(b'\n', &mut self.buf).ok()?;
        if n == 0 || !self.buf.ends_with(b"\n") {
            return None;
        }
        self.offset += n as u64;
        let end = n - 1;
        let line = self.buf[..end].strip_suffix(b"\r").unwrap_or(&self.buf[..end]);
        Some((line, self.offset))
    }
    pub fn offset(&self) -> u64 {
        self.offset
    }
}
pub fn scan_jsonl(path: &Path, offset: u64, needles: &[&[u8]], mut f: impl FnMut(&Value, u64)) -> Option<u64> {
    let mut tail = JsonlTail::open(path, offset)?;
    while let Some((line, off)) = tail.next_line() {
        if !needles.is_empty() && !needles.iter().any(|n| has_bytes(line, n)) {
            continue;
        }
        if let Ok(v) = serde_json::from_slice::<Value>(line) {
            f(&v, off);
        }
    }
    Some(tail.offset())
}

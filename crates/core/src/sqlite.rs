//! Safe `sqlite3` CLI wrapper (`Conn`/`Stmt`/`Param`) for FTS5 memory indexing with zero `unsafe`.

use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use serde_json::{Map, Value};

pub(crate) const SQLITE_CORRUPT: i32 = 11;
pub(crate) const SQLITE_NOTADB: i32 = 26;

pub(crate) type SqlErr = (i32, String);
pub(crate) static SQLITE: LazyLock<Option<()>> = LazyLock::new(|| crate::util::on_path("sqlite3").then_some(()));

pub(crate) enum Param<'a> {
    Str(&'a str),
    I64(i64),
}

pub(crate) struct Conn {
    path: PathBuf,
    readonly: bool,
    busy_ms: i32,
    tx: RefCell<Option<String>>,
}

pub(crate) struct Stmt<'a> {
    conn: &'a Conn,
    sql: String,
    row: Vec<Value>,
}

fn quote_sql(s: &str) -> String {
    if !s.contains('\0') {
        return format!("'{}'", s.replace('\'', "''"));
    }
    s.split('\0').map(|p| format!("'{}'", p.replace('\'', "''"))).collect::<Vec<_>>().join(" || char(0) || ")
}

fn bind_sql(sql: &str, params: &[Param<'_>]) -> Result<String, SqlErr> {
    if params.is_empty() {
        return Ok(sql.to_string());
    }
    let bytes = sql.as_bytes();
    let mut out = String::with_capacity(sql.len() + params.len() * 16);
    let mut i = 0;
    let mut in_str = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' {
            out.push('\'');
            i += 1;
            if in_str && bytes.get(i) == Some(&b'\'') {
                out.push('\'');
                i += 1;
            } else {
                in_str = !in_str;
            }
            continue;
        }
        if !in_str && b == b'?' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end > start {
                let idx: usize = sql[start..end].parse().map_err(|_| (-1, "invalid sql parameter index".into()))?;
                let p =
                    params.get(idx.checked_sub(1).unwrap_or(usize::MAX)).ok_or((-1, "missing sql parameter".into()))?;
                match p {
                    Param::Str(s) => out.push_str(&quote_sql(s)),
                    Param::I64(v) => out.push_str(&v.to_string()),
                }
                i = end;
                continue;
            }
        }
        let ch = sql[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    Ok(out)
}

impl Conn {
    pub(crate) fn open(path: &Path, readonly: bool, busy_ms: i32) -> Result<Self, SqlErr> {
        if SQLITE.is_none() {
            return Err((-1, "sqlite3 is not available".into()));
        }
        if !readonly && let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let conn = Self { path: path.to_path_buf(), readonly, busy_ms: busy_ms.max(0), tx: RefCell::new(None) };
        if !readonly {
            conn.run_cli("PRAGMA journal_mode=WAL;\nPRAGMA synchronous=NORMAL;\n", false)?;
            let _ = crate::util::set_mode(path, 0o600);
        }
        Ok(conn)
    }

    fn run_cli(&self, script: &str, json: bool) -> Result<String, SqlErr> {
        let mut cmd = Command::new("sqlite3");
        cmd.arg("-batch").arg("-bail");
        if self.readonly {
            cmd.arg("-readonly");
        }
        if json {
            cmd.arg("-json");
        }
        cmd.arg(&self.path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| (-1, format!("sqlite3: {e}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            let header = format!(".timeout {}\n", self.busy_ms);
            let _ = stdin.write_all(header.as_bytes());
            let _ = stdin.write_all(script.as_bytes());
            let _ = stdin.write_all(b"\n");
        }
        let out = child.wait_with_output().map_err(|e| (-1, format!("sqlite3: {e}")))?;
        if !out.status.success() {
            let code = out.status.code().unwrap_or(-1);
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let msg = if err.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { err };
            return Err((code, msg));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub(crate) fn exec_sql(&self, sql: &str) -> Result<(), SqlErr> {
        let trimmed = sql.trim();
        if trimmed.eq_ignore_ascii_case("BEGIN IMMEDIATE") {
            *self.tx.borrow_mut() = Some("BEGIN IMMEDIATE;\n".into());
            return Ok(());
        }
        if trimmed.eq_ignore_ascii_case("COMMIT") {
            if let Some(mut buf) = self.tx.borrow_mut().take() {
                buf.push_str("COMMIT;\n");
                self.run_cli(&buf, false)?;
            }
            return Ok(());
        }
        if trimmed.eq_ignore_ascii_case("ROLLBACK") {
            self.tx.borrow_mut().take();
            return Ok(());
        }
        if let Some(buf) = self.tx.borrow_mut().as_mut() {
            buf.push_str(trimmed);
            if !trimmed.ends_with(';') {
                buf.push(';');
            }
            buf.push('\n');
            return Ok(());
        }
        let mut s = trimmed.to_string();
        if !s.ends_with(';') {
            s.push(';');
        }
        self.run_cli(&s, false).map(drop)
    }

    pub(crate) fn prepare(&self, sql: &str) -> Result<Stmt<'_>, SqlErr> {
        Ok(Stmt { conn: self, sql: sql.to_string(), row: vec![] })
    }

    pub(crate) fn exec(&self, sql: &str, params: &[Param<'_>]) -> Result<(), SqlErr> {
        self.exec_sql(&bind_sql(sql, params)?)
    }

    pub(crate) fn query<T>(
        &self,
        sql: &str,
        params: &[Param<'_>],
        mut f: impl FnMut(&Stmt<'_>) -> T,
    ) -> Result<Vec<T>, SqlErr> {
        let mut bound = bind_sql(sql, params)?;
        if !bound.trim_end().ends_with(';') {
            bound.push(';');
        }
        let raw = self.run_cli(&bound, true)?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(vec![]);
        }
        let rows: Vec<Map<String, Value>> =
            serde_json::from_str(trimmed).map_err(|e| (-1, format!("sqlite3 json: {e}")))?;
        let mut st = Stmt { conn: self, sql: String::new(), row: vec![] };
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            st.row = row.into_values().collect();
            out.push(f(&st));
        }
        Ok(out)
    }
}

impl Stmt<'_> {
    pub(crate) fn run(&mut self, params: &[Param<'_>]) -> Result<(), SqlErr> {
        self.conn.exec(&self.sql, params)
    }

    pub(crate) fn text(&self, col: i32) -> String {
        match self.row.get(col.max(0) as usize) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(v) => v.to_string(),
        }
    }

    pub(crate) fn i64(&self, col: i32) -> i64 {
        self.row.get(col.max(0) as usize).and_then(Value::as_i64).unwrap_or(0)
    }

    pub(crate) fn f64(&self, col: i32) -> f64 {
        self.row.get(col.max(0) as usize).and_then(Value::as_f64).unwrap_or(0.0)
    }
}

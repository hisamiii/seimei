//! Safe bundled `rusqlite` wrapper (`Conn`/`Stmt`/`Row`/`Param`) for FTS5 memory indexing with zero `unsafe`.

use std::path::Path;
use std::time::Duration;

use rusqlite::types::{Assign, ValueRef};
use rusqlite::{Connection, OpenFlags, ToSql, params_from_iter};

pub(crate) const SQLITE_CORRUPT: i32 = 11;
pub(crate) const SQLITE_NOTADB: i32 = 26;

pub(crate) type SqlErr = (i32, String);

pub(crate) enum Param<'a> {
    Str(&'a str),
    I64(i64),
}

impl ToSql for Param<'_> {
    fn to_sql(&self, a: Assign<'_>) -> rusqlite::Result<()> {
        match *self {
            Self::Str(s) => s.to_sql(a),
            Self::I64(v) => v.to_sql(a),
        }
    }
}

pub(crate) struct Conn(Connection);

pub(crate) struct Stmt<'a>(rusqlite::Statement<'a>);

pub(crate) struct Row<'a>(&'a rusqlite::Row<'a>);

fn map_err(e: rusqlite::Error) -> SqlErr {
    let code = match e {
        rusqlite::Error::SqliteFailure(err, _) => err.extended_code.get() & 0xff,
        _ => -1,
    };
    (code, e.to_string())
}

impl Conn {
    pub(crate) fn open(path: &Path, readonly: bool, busy_ms: i32) -> Result<Self, SqlErr> {
        if !readonly && let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let flags = if readonly {
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX
        };
        let conn = Connection::open_with_flags(path, flags).map_err(map_err)?;
        conn.busy_timeout(Duration::from_millis(busy_ms.max(0) as u64)).map_err(map_err)?;
        if !readonly {
            conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;").map_err(map_err)?;
            let _ = crate::util::set_mode(path, 0o600);
        }
        Ok(Self(conn))
    }

    pub(crate) fn exec_sql(&self, sql: &str) -> Result<(), SqlErr> {
        self.0.execute_batch(sql).map_err(map_err)
    }

    pub(crate) fn prepare(&self, sql: &str) -> Result<Stmt<'_>, SqlErr> {
        Ok(Stmt(self.0.prepare(sql).map_err(map_err)?))
    }

    pub(crate) fn exec(&self, sql: &str, params: &[Param<'_>]) -> Result<(), SqlErr> {
        self.0.execute(sql, params_from_iter(params)).map(|_| ()).map_err(map_err)
    }

    pub(crate) fn query<T>(
        &self,
        sql: &str,
        params: &[Param<'_>],
        mut f: impl FnMut(&Row<'_>) -> T,
    ) -> Result<Vec<T>, SqlErr> {
        let mut stmt = self.0.prepare(sql).map_err(map_err)?;
        let mut rows = stmt.query(params_from_iter(params)).map_err(map_err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(map_err)? {
            out.push(f(&Row(row)));
        }
        Ok(out)
    }
}

impl Stmt<'_> {
    pub(crate) fn run(&mut self, params: &[Param<'_>]) -> Result<(), SqlErr> {
        self.0.execute(params_from_iter(params)).map(|_| ()).map_err(map_err)
    }
}

impl Row<'_> {
    pub(crate) fn text(&self, col: usize) -> String {
        match self.0.get_ref(col) {
            Ok(ValueRef::Text(b)) => String::from_utf8_lossy(b).into_owned(),
            Ok(ValueRef::Integer(i)) => i.to_string(),
            Ok(ValueRef::Real(f)) => f.to_string(),
            _ => String::new(),
        }
    }

    pub(crate) fn i64(&self, col: usize) -> i64 {
        match self.0.get_ref(col) {
            Ok(ValueRef::Integer(i)) => i,
            Ok(ValueRef::Real(f)) => f as i64,
            Ok(ValueRef::Text(b)) => std::str::from_utf8(b).ok().and_then(|s| s.parse().ok()).unwrap_or(0),
            _ => 0,
        }
    }

    pub(crate) fn f64(&self, col: usize) -> f64 {
        match self.0.get_ref(col) {
            Ok(ValueRef::Real(f)) => f,
            Ok(ValueRef::Integer(i)) => i as f64,
            Ok(ValueRef::Text(b)) => std::str::from_utf8(b).ok().and_then(|s| s.parse().ok()).unwrap_or(0.0),
            _ => 0.0,
        }
    }
}

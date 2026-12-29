//! Dynamic `libsqlite3.so.0` wrapper (`Conn`/`Stmt`/`Param`) with zero link dependencies.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::LazyLock;

pub(crate) const SQLITE_OK: c_int = 0;
pub(crate) const SQLITE_CORRUPT: c_int = 11;
pub(crate) const SQLITE_NOTADB: c_int = 26;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_RO_URI: c_int = 0x0041;
const SQLITE_OPEN_RW_CREATE: c_int = 0x0006;
const SQLITE_TRANSIENT: isize = -1;

pub(crate) type SqlErr = (c_int, String);

macro_rules! sqlite_syms {
    ($($f:ident : $sym:literal => unsafe extern "C" fn($($a:ty),*) $(-> $r:ty)?;)*) => {
        pub(crate) struct SqliteApi { $($f: unsafe extern "C" fn($($a),*) $(-> $r)?,)* }
        impl SqliteApi {
            #[cfg(not(unix))]
            fn load() -> Option<Self> { None }
            #[cfg(unix)]
            fn load() -> Option<Self> {
                unsafe fn sym<T: Copy>(h: *mut c_void, n: &CStr) -> Option<T> {
                    let p = unsafe { libc::dlsym(h, n.as_ptr()) };
                    (!p.is_null()).then(|| unsafe { std::mem::transmute_copy(&p) })
                }
                let h = [c"libsqlite3.so.0", c"libsqlite3.so"].into_iter().find_map(|n| {
                    let p = unsafe { libc::dlopen(n.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
                    (!p.is_null()).then_some(p)
                })?;
                unsafe { Some(Self { $($f: sym(h, $sym)?,)* }) }
            }
        }
    };
}

sqlite_syms! {
    open_v2: c"sqlite3_open_v2" => unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
    close_v2: c"sqlite3_close_v2" => unsafe extern "C" fn(*mut c_void) -> c_int;
    busy_timeout: c"sqlite3_busy_timeout" => unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    exec: c"sqlite3_exec" => unsafe extern "C" fn(*mut c_void, *const c_char, *const c_void, *mut c_void, *mut *mut c_char) -> c_int;
    free: c"sqlite3_free" => unsafe extern "C" fn(*mut c_void);
    errmsg: c"sqlite3_errmsg" => unsafe extern "C" fn(*mut c_void) -> *const c_char;
    prepare_v2: c"sqlite3_prepare_v2" => unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
    bind_int64: c"sqlite3_bind_int64" => unsafe extern "C" fn(*mut c_void, c_int, i64) -> c_int;
    bind_text: c"sqlite3_bind_text" => unsafe extern "C" fn(*mut c_void, c_int, *const c_char, c_int, isize) -> c_int;
    reset: c"sqlite3_reset" => unsafe extern "C" fn(*mut c_void) -> c_int;
    clear_bindings: c"sqlite3_clear_bindings" => unsafe extern "C" fn(*mut c_void) -> c_int;
    step: c"sqlite3_step" => unsafe extern "C" fn(*mut c_void) -> c_int;
    column_int64: c"sqlite3_column_int64" => unsafe extern "C" fn(*mut c_void, c_int) -> i64;
    column_double: c"sqlite3_column_double" => unsafe extern "C" fn(*mut c_void, c_int) -> f64;
    column_text: c"sqlite3_column_text" => unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
    column_bytes: c"sqlite3_column_bytes" => unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    finalize: c"sqlite3_finalize" => unsafe extern "C" fn(*mut c_void) -> c_int;
}

pub(crate) static SQLITE: LazyLock<Option<SqliteApi>> = LazyLock::new(SqliteApi::load);
pub(crate) enum Param<'a> {
    Str(&'a str),
    I64(i64),
}
pub(crate) struct Conn {
    api: &'static SqliteApi,
    db: *mut c_void,
}
pub(crate) struct Stmt<'a> {
    conn: &'a Conn,
    ptr: *mut c_void,
}

impl Conn {
    pub(crate) fn open(path: &Path, readonly: bool, busy_ms: c_int) -> Result<Self, SqlErr> {
        let api = SQLITE.as_ref().ok_or_else(|| (-1, "libsqlite3.so.0 is not available".into()))?;
        let (cpath, flags) = if readonly {
            (ro_uri(path).ok_or_else(|| (-1, "db path is not valid UTF-8 or contains NUL".into()))?, SQLITE_OPEN_RO_URI)
        } else {
            if let Some(p) = path.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            (
                CString::new(path.to_string_lossy().as_bytes()).map_err(|_| (-1, "db path contains NUL".into()))?,
                SQLITE_OPEN_RW_CREATE,
            )
        };
        let mut db = std::ptr::null_mut();
        let rc = unsafe { (api.open_v2)(cpath.as_ptr(), &mut db, flags, std::ptr::null()) };
        let conn = Self { api, db };
        if rc != SQLITE_OK || conn.db.is_null() {
            return Err((rc, conn.last_error()));
        }
        unsafe { (api.busy_timeout)(conn.db, busy_ms) };
        if !readonly {
            conn.exec_sql("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
            let _ = crate::util::set_mode(path, 0o600);
        }
        Ok(conn)
    }

    fn last_error(&self) -> String {
        if self.db.is_null() {
            return "sqlite handle is null".into();
        }
        let p = unsafe { (self.api.errmsg)(self.db) };
        if p.is_null() {
            "unknown sqlite error".into()
        } else {
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        }
    }

    pub(crate) fn exec_sql(&self, sql: &str) -> Result<(), SqlErr> {
        let csql = CString::new(sql).map_err(|_| (-1, "sql contains NUL byte".into()))?;
        let mut err = std::ptr::null_mut();
        let rc = unsafe { (self.api.exec)(self.db, csql.as_ptr(), std::ptr::null(), std::ptr::null_mut(), &mut err) };
        if rc == SQLITE_OK {
            return Ok(());
        }
        let msg = if !err.is_null() {
            let s = unsafe { CStr::from_ptr(err) }.to_string_lossy().into_owned();
            unsafe { (self.api.free)(err.cast()) };
            s
        } else {
            self.last_error()
        };
        Err((rc, msg))
    }

    pub(crate) fn prepare(&self, sql: &str) -> Result<Stmt<'_>, SqlErr> {
        let csql = CString::new(sql).map_err(|_| (-1, "sql contains NUL".into()))?;
        let mut ptr = std::ptr::null_mut();
        let rc = unsafe { (self.api.prepare_v2)(self.db, csql.as_ptr(), -1, &mut ptr, std::ptr::null_mut()) };
        if rc != SQLITE_OK || ptr.is_null() {
            if !ptr.is_null() {
                unsafe { (self.api.finalize)(ptr) };
            }
            return Err((rc, self.last_error()));
        }
        Ok(Stmt { conn: self, ptr })
    }

    pub(crate) fn exec(&self, sql: &str, params: &[Param<'_>]) -> Result<(), SqlErr> {
        self.prepare(sql)?.run(params)
    }

    pub(crate) fn query<T>(
        &self,
        sql: &str,
        params: &[Param<'_>],
        mut f: impl FnMut(&Stmt<'_>) -> T,
    ) -> Result<Vec<T>, SqlErr> {
        let mut st = self.prepare(sql)?;
        st.bind_all(params)?;
        let mut out = Vec::new();
        loop {
            match unsafe { (self.api.step)(st.ptr) } {
                SQLITE_ROW => out.push(f(&st)),
                SQLITE_DONE => return Ok(out),
                rc => return Err((rc, self.last_error())),
            }
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        if !self.db.is_null() {
            unsafe { (self.api.close_v2)(self.db) };
        }
    }
}
impl Drop for Stmt<'_> {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.conn.api.finalize)(self.ptr) };
        }
    }
}

impl<'a> Stmt<'a> {
    fn bind_all(&mut self, params: &[Param<'_>]) -> Result<(), SqlErr> {
        for (i, p) in params.iter().enumerate() {
            let idx = (i + 1) as c_int;
            let rc = match p {
                Param::Str(s) => {
                    let len = c_int::try_from(s.len()).unwrap_or(c_int::MAX);
                    let ptr = if len == 0 { c"".as_ptr() } else { s.as_ptr().cast() };
                    unsafe { (self.conn.api.bind_text)(self.ptr, idx, ptr, len, SQLITE_TRANSIENT) }
                }
                Param::I64(v) => unsafe { (self.conn.api.bind_int64)(self.ptr, idx, *v) },
            };
            if rc != SQLITE_OK {
                return Err((-1, self.conn.last_error()));
            }
        }
        Ok(())
    }

    pub(crate) fn run(&mut self, params: &[Param<'_>]) -> Result<(), SqlErr> {
        unsafe {
            (self.conn.api.reset)(self.ptr);
            (self.conn.api.clear_bindings)(self.ptr);
        }
        self.bind_all(params)?;
        match unsafe { (self.conn.api.step)(self.ptr) } {
            SQLITE_DONE => Ok(()),
            rc => Err((rc, self.conn.last_error())),
        }
    }

    pub(crate) fn text(&self, col: c_int) -> String {
        let (p, n) =
            unsafe { ((self.conn.api.column_text)(self.ptr, col), (self.conn.api.column_bytes)(self.ptr, col)) };
        if p.is_null() || n <= 0 {
            String::new()
        } else {
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p.cast::<u8>(), n as usize) }).into_owned()
        }
    }
    pub(crate) fn i64(&self, col: c_int) -> i64 {
        unsafe { (self.conn.api.column_int64)(self.ptr, col) }
    }
    pub(crate) fn f64(&self, col: c_int) -> f64 {
        unsafe { (self.conn.api.column_double)(self.ptr, col) }
    }
}

pub(crate) fn ro_uri(path: &Path) -> Option<CString> {
    let raw = path.to_str()?;
    let mut uri = String::with_capacity(raw.len() + 16);
    uri.push_str("file:");
    for ch in raw.chars() {
        match ch {
            '%' => uri.push_str("%25"),
            '?' => uri.push_str("%3f"),
            '#' => uri.push_str("%23"),
            '\0' => return None,
            _ => uri.push(ch),
        }
    }
    uri.push_str("?mode=ro");
    CString::new(uri).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ro_uri_preserves_utf8_and_escapes_uri_delimiters() {
        let p = Path::new("/tmp/caf\u{00e9}/a%b?c#d.db");
        assert_eq!(ro_uri(p).unwrap().to_str().unwrap(), "file:/tmp/caf\u{00e9}/a%25b%3fc%23d.db?mode=ro");
    }
}

//! Dynamic `libsqlite3.so.0` C API wrapper with a safe `Stmt` helper so the binary uses SQLite and FTS5 with zero link dependencies.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::LazyLock;

pub(crate) const SQLITE_OK: c_int = 0;
pub(crate) const SQLITE_CORRUPT: c_int = 11;
pub(crate) const SQLITE_NOTADB: c_int = 26;
pub(crate) const SQLITE_ROW: c_int = 100;
pub(crate) const SQLITE_DONE: c_int = 101;
pub(crate) const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
pub(crate) const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
pub(crate) const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
pub(crate) const SQLITE_OPEN_URI: c_int = 0x0000_0040;
const SQLITE_TRANSIENT: isize = -1;

pub(crate) struct SqliteApi {
    pub(crate) open_v2: unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int,
    pub(crate) close_v2: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub(crate) busy_timeout: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    pub(crate) exec: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_void, *mut c_void, *mut *mut c_char) -> c_int,
    pub(crate) free: unsafe extern "C" fn(*mut c_void),
    pub(crate) errmsg: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    pub(crate) prepare_v2: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int,
    pub(crate) bind_int64: unsafe extern "C" fn(*mut c_void, c_int, i64) -> c_int,
    pub(crate) bind_text: unsafe extern "C" fn(*mut c_void, c_int, *const c_char, c_int, isize) -> c_int,
    pub(crate) reset: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub(crate) clear_bindings: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub(crate) step: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub(crate) column_int64: unsafe extern "C" fn(*mut c_void, c_int) -> i64,
    pub(crate) column_double: unsafe extern "C" fn(*mut c_void, c_int) -> f64,
    pub(crate) column_text: unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char,
    pub(crate) column_bytes: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    pub(crate) finalize: unsafe extern "C" fn(*mut c_void) -> c_int,
}

pub(crate) static SQLITE: LazyLock<Option<SqliteApi>> = LazyLock::new(SqliteApi::load);

impl SqliteApi {
    #[cfg(not(unix))]
    fn load() -> Option<SqliteApi> {
        None
    }

    #[cfg(unix)]
    fn load() -> Option<SqliteApi> {
        unsafe fn sym<T: Copy>(h: *mut c_void, name: &CStr) -> Option<T> {
            let p = unsafe { libc::dlsym(h, name.as_ptr()) };
            (!p.is_null()).then(|| unsafe { std::mem::transmute_copy(&p) })
        }
        let h = [c"libsqlite3.so.0", c"libsqlite3.so"].into_iter().find_map(|n| {
            let p = unsafe { libc::dlopen(n.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
            (!p.is_null()).then_some(p)
        })?;
        unsafe {
            Some(SqliteApi {
                open_v2: sym(h, c"sqlite3_open_v2")?,
                close_v2: sym(h, c"sqlite3_close_v2")?,
                busy_timeout: sym(h, c"sqlite3_busy_timeout")?,
                exec: sym(h, c"sqlite3_exec")?,
                free: sym(h, c"sqlite3_free")?,
                errmsg: sym(h, c"sqlite3_errmsg")?,
                prepare_v2: sym(h, c"sqlite3_prepare_v2")?,
                bind_int64: sym(h, c"sqlite3_bind_int64")?,
                bind_text: sym(h, c"sqlite3_bind_text")?,
                reset: sym(h, c"sqlite3_reset")?,
                clear_bindings: sym(h, c"sqlite3_clear_bindings")?,
                step: sym(h, c"sqlite3_step")?,
                column_int64: sym(h, c"sqlite3_column_int64")?,
                column_double: sym(h, c"sqlite3_column_double")?,
                column_text: sym(h, c"sqlite3_column_text")?,
                column_bytes: sym(h, c"sqlite3_column_bytes")?,
                finalize: sym(h, c"sqlite3_finalize")?,
            })
        }
    }

    pub(crate) fn last_error(&self, db: *mut c_void) -> String {
        if db.is_null() {
            return "sqlite handle is null".into();
        }
        let ptr = unsafe { (self.errmsg)(db) };
        if ptr.is_null() { "unknown sqlite error".into() } else { unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned() }
    }

    pub(crate) fn exec_sql(&self, db: *mut c_void, sql: &str) -> Result<(), (c_int, String)> {
        let csql = CString::new(sql).map_err(|_| (-1, "sql contains NUL byte".into()))?;
        let mut errmsg: *mut c_char = std::ptr::null_mut();
        let rc = unsafe { (self.exec)(db, csql.as_ptr(), std::ptr::null(), std::ptr::null_mut(), &mut errmsg) };
        if rc == SQLITE_OK {
            return Ok(());
        }
        let msg = if !errmsg.is_null() {
            let s = unsafe { CStr::from_ptr(errmsg) }.to_string_lossy().into_owned();
            unsafe { (self.free)(errmsg.cast()) };
            s
        } else {
            self.last_error(db)
        };
        Err((rc, msg))
    }

    pub(crate) fn prepare<'a>(&'a self, db: *mut c_void, sql: &str) -> Result<Stmt<'a>, (c_int, String)> {
        let csql = CString::new(sql).map_err(|_| (-1, "sql contains NUL".into()))?;
        let mut ptr: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { (self.prepare_v2)(db, csql.as_ptr(), -1, &mut ptr, std::ptr::null_mut()) };
        if rc != SQLITE_OK || ptr.is_null() {
            if !ptr.is_null() {
                unsafe { (self.finalize)(ptr) };
            }
            return Err((rc, self.last_error(db)));
        }
        Ok(Stmt { api: self, db, ptr })
    }
}

pub(crate) struct SqliteGuard {
    pub(crate) ptr: *mut c_void,
    pub(crate) free: unsafe extern "C" fn(*mut c_void) -> c_int,
}

impl Drop for SqliteGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.free)(self.ptr) };
        }
    }
}

/// Prepared SQLite statement RAII helper for concise parameter binding and row reading.
pub(crate) struct Stmt<'a> {
    api: &'a SqliteApi,
    db: *mut c_void,
    ptr: *mut c_void,
}

impl<'a> Stmt<'a> {
    pub(crate) fn reset(&mut self) {
        unsafe {
            (self.api.reset)(self.ptr);
            (self.api.clear_bindings)(self.ptr);
        }
    }

    pub(crate) fn bind_str(&mut self, idx: c_int, s: &str) -> Result<&mut Self, (c_int, String)> {
        let len = c_int::try_from(s.len()).unwrap_or(c_int::MAX);
        let ptr = if len == 0 { c"".as_ptr() } else { s.as_ptr().cast::<c_char>() };
        if unsafe { (self.api.bind_text)(self.ptr, idx, ptr, len, SQLITE_TRANSIENT) } != SQLITE_OK {
            return Err((-1, self.api.last_error(self.db)));
        }
        Ok(self)
    }

    pub(crate) fn bind_i64(&mut self, idx: c_int, v: i64) -> Result<&mut Self, (c_int, String)> {
        if unsafe { (self.api.bind_int64)(self.ptr, idx, v) } != SQLITE_OK {
            return Err((-1, self.api.last_error(self.db)));
        }
        Ok(self)
    }

    pub(crate) fn step_row(&mut self) -> Result<bool, (c_int, String)> {
        match unsafe { (self.api.step)(self.ptr) } {
            SQLITE_ROW => Ok(true),
            SQLITE_DONE => Ok(false),
            rc => Err((rc, self.api.last_error(self.db))),
        }
    }

    pub(crate) fn exec_done(&mut self) -> Result<(), (c_int, String)> {
        match unsafe { (self.api.step)(self.ptr) } {
            SQLITE_DONE => Ok(()),
            rc => Err((rc, self.api.last_error(self.db))),
        }
    }

    pub(crate) fn text(&self, col: c_int) -> String {
        let ptr = unsafe { (self.api.column_text)(self.ptr, col) };
        let len = unsafe { (self.api.column_bytes)(self.ptr, col) };
        if ptr.is_null() || len <= 0 {
            return String::new();
        }
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len as usize) }).into_owned()
    }

    pub(crate) fn i64(&self, col: c_int) -> i64 {
        unsafe { (self.api.column_int64)(self.ptr, col) }
    }

    pub(crate) fn f64(&self, col: c_int) -> f64 {
        unsafe { (self.api.column_double)(self.ptr, col) }
    }
}

impl Drop for Stmt<'_> {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.api.finalize)(self.ptr) };
        }
    }
}

/// Build a read-only SQLite URI (`file:<encoded>?mode=ro`) for `path`.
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

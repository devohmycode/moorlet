//! Read-only SQLite queries through winsqlite3.dll, the SQLite that ships with Windows 10 and 11.
//! Linking the DLL directly (raw-dylib) avoids bundling SQLite or needing an import library.
//! Kept narrow on purpose: Moorlet only reads one text value from another tool's database, and
//! every database is opened read-only so that nothing it reads is ever changed.

use std::ffi::{CStr, CString, c_char, c_int, c_uchar};
use std::path::Path;
use std::ptr;

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_READ_ONLY: c_int = 0x0000_0001;

#[repr(C)]
struct Sqlite3 {
    _private: [u8; 0],
}

#[repr(C)]
struct Sqlite3Stmt {
    _private: [u8; 0],
}

#[link(name = "winsqlite3", kind = "raw-dylib")]
unsafe extern "C" {
    fn sqlite3_open_v2(filename: *const c_char, database: *mut *mut Sqlite3, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_close(database: *mut Sqlite3) -> c_int;
    fn sqlite3_errmsg(database: *mut Sqlite3) -> *const c_char;
    fn sqlite3_busy_timeout(database: *mut Sqlite3, milliseconds: c_int) -> c_int;
    fn sqlite3_prepare_v2(database: *mut Sqlite3, sql: *const c_char, bytes: c_int, statement: *mut *mut Sqlite3Stmt, tail: *mut *const c_char) -> c_int;
    fn sqlite3_bind_text(
        statement: *mut Sqlite3Stmt,
        index: c_int,
        value: *const c_char,
        bytes: c_int,
        destructor: Option<unsafe extern "C" fn(*mut core::ffi::c_void)>,
    ) -> c_int;
    fn sqlite3_step(statement: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_column_text(statement: *mut Sqlite3Stmt, column: c_int) -> *const c_uchar;
    fn sqlite3_column_bytes(statement: *mut Sqlite3Stmt, column: c_int) -> c_int;
    fn sqlite3_finalize(statement: *mut Sqlite3Stmt) -> c_int;
}

/// An open database, closed when dropped.
struct Connection(*mut Sqlite3);

impl Drop for Connection {
    fn drop(&mut self) {
        unsafe {
            let _ = sqlite3_close(self.0);
        }
    }
}

/// A prepared statement, finalized when dropped.
struct Statement(*mut Sqlite3Stmt);

impl Drop for Statement {
    fn drop(&mut self) {
        unsafe {
            let _ = sqlite3_finalize(self.0);
        }
    }
}

/// SQLite's own message for the last failure on `database`, after `context`. It names what went
/// wrong (a locked file, a missing table), never a value read.
fn failure(database: *mut Sqlite3, context: &str, code: c_int) -> String {
    let detail = (!database.is_null())
        .then(|| unsafe { sqlite3_errmsg(database) })
        .filter(|message| !message.is_null())
        .map(|message| unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned());
    match detail {
        Some(detail) => format!("{context} ({code}) : {detail}"),
        None => format!("{context} ({code})"),
    }
}

/// Opens `path` read-only, waiting up to a second when the tool holds a lock on it.
fn open(path: &Path) -> Result<Connection, String> {
    let name = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| "chemin invalide".to_string())?;
    let mut raw = ptr::null_mut();
    let code = unsafe { sqlite3_open_v2(name.as_ptr(), &mut raw, SQLITE_OPEN_READ_ONLY, ptr::null()) };
    // SQLite may hand back a handle even when opening fails; it must be closed all the same.
    let connection = Connection(raw);
    if code != SQLITE_OK || raw.is_null() {
        return Err(failure(raw, "ouverture", code));
    }
    let code = unsafe { sqlite3_busy_timeout(raw, 1_000) };
    if code != SQLITE_OK {
        return Err(failure(raw, "attente", code));
    }
    Ok(connection)
}

/// Column zero of the first row of `sql`, a query with one text parameter (`?1`), run on the
/// database at `path`; None when no row matches or the value is NULL.
pub fn query_text(path: &Path, sql: &str, parameter: &str) -> Result<Option<String>, String> {
    let connection = open(path)?;
    let sql = CString::new(sql).map_err(|_| "requête invalide".to_string())?;
    let parameter = CString::new(parameter).map_err(|_| "paramètre invalide".to_string())?;
    let mut raw = ptr::null_mut();
    let code = unsafe { sqlite3_prepare_v2(connection.0, sql.as_ptr(), -1, &mut raw, ptr::null_mut()) };
    if code != SQLITE_OK || raw.is_null() {
        return Err(failure(connection.0, "préparation", code));
    }
    let statement = Statement(raw);
    // No destructor (SQLITE_STATIC): `parameter` outlives the statement's use of it.
    let code = unsafe { sqlite3_bind_text(statement.0, 1, parameter.as_ptr(), parameter.as_bytes().len() as c_int, None) };
    if code != SQLITE_OK {
        return Err(failure(connection.0, "paramètre", code));
    }
    match unsafe { sqlite3_step(statement.0) } {
        SQLITE_DONE => Ok(None),
        SQLITE_ROW => {
            let text = unsafe { sqlite3_column_text(statement.0, 0) };
            if text.is_null() {
                return Ok(None);
            }
            let length = unsafe { sqlite3_column_bytes(statement.0, 0) }.max(0) as usize;
            let bytes = unsafe { std::slice::from_raw_parts(text, length) };
            String::from_utf8(bytes.to_vec()).map(Some).map_err(|_| "texte illisible".to_string())
        }
        code => Err(failure(connection.0, "lecture", code)),
    }
}

/// The first `columns` columns of every row of `sql`, a query without parameters, run on the
/// database at `path`; a NULL comes back empty. At most `limit` rows.
pub fn query_rows(path: &Path, sql: &str, columns: usize, limit: usize) -> Result<Vec<Vec<String>>, String> {
    let connection = open(path)?;
    let sql = CString::new(sql).map_err(|_| "requête invalide".to_string())?;
    let mut raw = ptr::null_mut();
    let code = unsafe { sqlite3_prepare_v2(connection.0, sql.as_ptr(), -1, &mut raw, ptr::null_mut()) };
    if code != SQLITE_OK || raw.is_null() {
        return Err(failure(connection.0, "préparation", code));
    }
    let statement = Statement(raw);
    let mut rows = Vec::new();
    while rows.len() < limit {
        match unsafe { sqlite3_step(statement.0) } {
            SQLITE_DONE => break,
            SQLITE_ROW => rows.push(
                (0..columns as c_int)
                    .map(|column| {
                        let text = unsafe { sqlite3_column_text(statement.0, column) };
                        if text.is_null() {
                            return String::new();
                        }
                        let length = unsafe { sqlite3_column_bytes(statement.0, column) }.max(0) as usize;
                        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(text, length) }).into_owned()
                    })
                    .collect(),
            ),
            code => return Err(failure(connection.0, "lecture", code)),
        }
    }
    Ok(rows)
}

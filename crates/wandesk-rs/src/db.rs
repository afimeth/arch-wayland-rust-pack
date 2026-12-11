//! Minimal, thread-safe FFI wrapper over `libsqlite3.so` matching Wandesk's `node:sqlite` usage.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::path::Path;
use std::ptr;
use std::sync::Mutex;

use serde_json::{Value, json};

#[allow(non_camel_case_types)]
type sqlite3 = c_void;
#[allow(non_camel_case_types)]
type sqlite3_stmt = c_void;

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;

const SQLITE_INTEGER: c_int = 1;
const SQLITE_FLOAT: c_int = 2;
const SQLITE_TEXT: c_int = 3;
const SQLITE_BLOB: c_int = 4;
const SQLITE_NULL: c_int = 5;

unsafe extern "C" {
    fn sqlite3_open(filename: *const c_char, pp_db: *mut *mut sqlite3) -> c_int;
    fn sqlite3_close(db: *mut sqlite3) -> c_int;
    fn sqlite3_exec(
        db: *mut sqlite3,
        sql: *const c_char,
        callback: Option<unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int>,
        arg: *mut c_void,
        errmsg: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_free(ptr: *mut c_void);
    fn sqlite3_errmsg(db: *mut sqlite3) -> *const c_char;
    fn sqlite3_prepare_v2(
        db: *mut sqlite3,
        z_sql: *const c_char,
        n_byte: c_int,
        pp_stmt: *mut *mut sqlite3_stmt,
        pz_tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(stmt: *mut sqlite3_stmt) -> c_int;
    fn sqlite3_finalize(stmt: *mut sqlite3_stmt) -> c_int;
    fn sqlite3_bind_text(
        stmt: *mut sqlite3_stmt,
        idx: c_int,
        val: *const c_char,
        n: c_int,
        destructor: isize,
    ) -> c_int;
    fn sqlite3_bind_int64(stmt: *mut sqlite3_stmt, idx: c_int, val: i64) -> c_int;
    fn sqlite3_bind_double(stmt: *mut sqlite3_stmt, idx: c_int, val: c_double) -> c_int;
    fn sqlite3_bind_null(stmt: *mut sqlite3_stmt, idx: c_int) -> c_int;
    fn sqlite3_column_count(stmt: *mut sqlite3_stmt) -> c_int;
    fn sqlite3_column_name(stmt: *mut sqlite3_stmt, n: c_int) -> *const c_char;
    fn sqlite3_column_type(stmt: *mut sqlite3_stmt, i_col: c_int) -> c_int;
    fn sqlite3_column_text(stmt: *mut sqlite3_stmt, i_col: c_int) -> *const u8;
    fn sqlite3_column_int64(stmt: *mut sqlite3_stmt, i_col: c_int) -> i64;
    fn sqlite3_column_double(stmt: *mut sqlite3_stmt, i_col: c_int) -> c_double;
    fn sqlite3_changes(db: *mut sqlite3) -> c_int;
    fn sqlite3_last_insert_rowid(db: *mut sqlite3) -> i64;
}

const SQLITE_TRANSIENT: isize = -1;

pub const KERNEL_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS conversations (
  id           TEXT PRIMARY KEY,
  title        TEXT NOT NULL,
  workdir      TEXT NOT NULL,
  pinned       INTEGER NOT NULL DEFAULT 0,
  context_json TEXT NOT NULL DEFAULT '[]',
  usage_json   TEXT,
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS messages (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  thread_id  TEXT NOT NULL,
  seq        INTEGER NOT NULL,
  item_json  TEXT NOT NULL,
  created_at TEXT NOT NULL,
  UNIQUE(thread_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_messages_thread_seq ON messages(thread_id, seq);

CREATE TABLE IF NOT EXISTS compactions (
  thread_id TEXT NOT NULL,
  start_seq INTEGER NOT NULL CHECK (start_seq > 0),
  end_seq   INTEGER NOT NULL CHECK (end_seq >= start_seq),
  summary   TEXT NOT NULL,
  kind      TEXT NOT NULL CHECK (kind IN ('summary', 'mechanical')),
  tokens    INTEGER NOT NULL DEFAULT 0,
  at        TEXT NOT NULL,
  PRIMARY KEY (thread_id, end_seq)
);
CREATE INDEX IF NOT EXISTS idx_compactions_thread ON compactions(thread_id, end_seq);

CREATE TABLE IF NOT EXISTS settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS tasks (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  thread_id     TEXT NOT NULL UNIQUE,
  app_id        TEXT NOT NULL,
  kind          TEXT NOT NULL DEFAULT 'ask',
  summary       TEXT NOT NULL,
  status        TEXT NOT NULL DEFAULT 'running',
  error         TEXT NOT NULL DEFAULT '',
  input_tokens  INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  started_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  finished_at   TEXT,
  duration_ms   INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_tasks_started ON tasks (started_at DESC);
"#;

#[derive(Clone, Debug)]
pub enum SqlParam {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
}

impl From<&str> for SqlParam {
    fn from(s: &str) -> Self {
        SqlParam::Text(s.to_string())
    }
}

impl From<String> for SqlParam {
    fn from(s: String) -> Self {
        SqlParam::Text(s)
    }
}

impl From<i64> for SqlParam {
    fn from(v: i64) -> Self {
        SqlParam::Int(v)
    }
}

impl From<&Value> for SqlParam {
    fn from(v: &Value) -> Self {
        match v {
            Value::Null => SqlParam::Null,
            Value::Bool(b) => SqlParam::Int(if *b { 1 } else { 0 }),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    SqlParam::Int(i)
                } else if let Some(f) = n.as_f64() {
                    SqlParam::Float(f)
                } else {
                    SqlParam::Text(n.to_string())
                }
            }
            Value::String(s) => SqlParam::Text(s.clone()),
            other => SqlParam::Text(other.to_string()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RunResult {
    pub changes: i64,
    pub last_insert_rowid: i64,
}

pub struct SqliteDb {
    raw: Mutex<usize>,
}

unsafe impl Send for SqliteDb {}
unsafe impl Sync for SqliteDb {}

impl SqliteDb {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let path_c = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|e| format!("invalid db path: {e}"))?;
        let mut db_ptr: *mut sqlite3 = ptr::null_mut();
        unsafe {
            let rc = sqlite3_open(path_c.as_ptr(), &mut db_ptr);
            if rc != SQLITE_OK || db_ptr.is_null() {
                return Err(format!("sqlite3_open failed with code {rc}"));
            }
        }
        let db = Self {
            raw: Mutex::new(db_ptr as usize),
        };
        db.exec("PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000; PRAGMA foreign_keys = ON;")?;
        Ok(db)
    }

    pub fn init_kernel_schema(&self) -> Result<(), String> {
        self.exec(KERNEL_SCHEMA)
    }

    pub fn exec(&self, sql: &str) -> Result<(), String> {
        let guard = self.raw.lock().unwrap();
        let db_ptr = *guard as *mut sqlite3;
        let sql_c = CString::new(sql).map_err(|e| format!("invalid sql string: {e}"))?;
        let mut errmsg: *mut c_char = ptr::null_mut();
        unsafe {
            let rc = sqlite3_exec(db_ptr, sql_c.as_ptr(), None, ptr::null_mut(), &mut errmsg);
            if rc != SQLITE_OK {
                let msg = if !errmsg.is_null() {
                    let s = CStr::from_ptr(errmsg).to_string_lossy().into_owned();
                    sqlite3_free(errmsg as *mut c_void);
                    s
                } else {
                    format!("sqlite3_exec error {rc}")
                };
                return Err(msg);
            }
        }
        Ok(())
    }

    pub fn run(&self, sql: &str, params: &[SqlParam]) -> Result<RunResult, String> {
        let guard = self.raw.lock().unwrap();
        let db_ptr = *guard as *mut sqlite3;
        let sql_c = CString::new(sql).map_err(|e| format!("invalid sql: {e}"))?;
        let mut stmt: *mut sqlite3_stmt = ptr::null_mut();
        unsafe {
            let rc = sqlite3_prepare_v2(db_ptr, sql_c.as_ptr(), -1, &mut stmt, ptr::null_mut());
            if rc != SQLITE_OK || stmt.is_null() {
                let err = CStr::from_ptr(sqlite3_errmsg(db_ptr)).to_string_lossy().into_owned();
                return Err(format!("prepare error: {err}"));
            }
            if let Err(e) = bind_params(stmt, params) {
                sqlite3_finalize(stmt);
                return Err(e);
            }
            let step_rc = sqlite3_step(stmt);
            sqlite3_finalize(stmt);
            if step_rc != SQLITE_DONE && step_rc != SQLITE_ROW {
                let err = CStr::from_ptr(sqlite3_errmsg(db_ptr)).to_string_lossy().into_owned();
                return Err(format!("step error: {err}"));
            }
            Ok(RunResult {
                changes: sqlite3_changes(db_ptr) as i64,
                last_insert_rowid: sqlite3_last_insert_rowid(db_ptr),
            })
        }
    }

    pub fn query_all(&self, sql: &str, params: &[SqlParam]) -> Result<Vec<HashMap<String, Value>>, String> {
        let guard = self.raw.lock().unwrap();
        let db_ptr = *guard as *mut sqlite3;
        let sql_c = CString::new(sql).map_err(|e| format!("invalid sql: {e}"))?;
        let mut stmt: *mut sqlite3_stmt = ptr::null_mut();
        unsafe {
            let rc = sqlite3_prepare_v2(db_ptr, sql_c.as_ptr(), -1, &mut stmt, ptr::null_mut());
            if rc != SQLITE_OK || stmt.is_null() {
                let err = CStr::from_ptr(sqlite3_errmsg(db_ptr)).to_string_lossy().into_owned();
                return Err(format!("prepare error: {err}"));
            }
            if let Err(e) = bind_params(stmt, params) {
                sqlite3_finalize(stmt);
                return Err(e);
            }
            let col_count = sqlite3_column_count(stmt);
            let mut col_names = Vec::with_capacity(col_count as usize);
            for i in 0..col_count {
                let name_ptr = sqlite3_column_name(stmt, i);
                let name = if name_ptr.is_null() {
                    format!("col_{i}")
                } else {
                    CStr::from_ptr(name_ptr).to_string_lossy().into_owned()
                };
                col_names.push(name);
            }

            let mut rows = Vec::new();
            loop {
                let step_rc = sqlite3_step(stmt);
                if step_rc == SQLITE_ROW {
                    let mut row = HashMap::new();
                    for i in 0..col_count {
                        let col_type = sqlite3_column_type(stmt, i);
                        let val = match col_type {
                            SQLITE_INTEGER => json!(sqlite3_column_int64(stmt, i)),
                            SQLITE_FLOAT => json!(sqlite3_column_double(stmt, i)),
                            SQLITE_TEXT | SQLITE_BLOB => {
                                let ptr = sqlite3_column_text(stmt, i);
                                if ptr.is_null() {
                                    Value::Null
                                } else {
                                    let s = CStr::from_ptr(ptr as *const c_char)
                                        .to_string_lossy()
                                        .into_owned();
                                    Value::String(s)
                                }
                            }
                            SQLITE_NULL | _ => Value::Null,
                        };
                        row.insert(col_names[i as usize].clone(), val);
                    }
                    rows.push(row);
                } else if step_rc == SQLITE_DONE {
                    break;
                } else {
                    let err = CStr::from_ptr(sqlite3_errmsg(db_ptr)).to_string_lossy().into_owned();
                    sqlite3_finalize(stmt);
                    return Err(format!("query step error: {err}"));
                }
            }
            sqlite3_finalize(stmt);
            Ok(rows)
        }
    }

    pub fn query_one(&self, sql: &str, params: &[SqlParam]) -> Result<Option<HashMap<String, Value>>, String> {
        let mut rows = self.query_all(sql, params)?;
        if rows.is_empty() {
            Ok(None)
        } else {
            Ok(Some(rows.swap_remove(0)))
        }
    }
}

impl Drop for SqliteDb {
    fn drop(&mut self) {
        if let Ok(guard) = self.raw.lock() {
            let db_ptr = *guard as *mut sqlite3;
            if !db_ptr.is_null() {
                unsafe {
                    sqlite3_close(db_ptr);
                }
            }
        }
    }
}

unsafe fn bind_params(stmt: *mut sqlite3_stmt, params: &[SqlParam]) -> Result<(), String> {
    for (i, param) in params.iter().enumerate() {
        let idx = (i + 1) as c_int;
        let rc = match param {
            SqlParam::Null => unsafe { sqlite3_bind_null(stmt, idx) },
            SqlParam::Int(v) => unsafe { sqlite3_bind_int64(stmt, idx, *v) },
            SqlParam::Float(v) => unsafe { sqlite3_bind_double(stmt, idx, *v) },
            SqlParam::Text(s) => {
                let c_str = CString::new(s.as_bytes()).unwrap_or_else(|_| CString::new("").unwrap());
                unsafe {
                    sqlite3_bind_text(
                        stmt,
                        idx,
                        c_str.as_ptr(),
                        s.len() as c_int,
                        SQLITE_TRANSIENT,
                    )
                }
            }
        };
        if rc != SQLITE_OK {
            return Err(format!("bind param {idx} failed with code {rc}"));
        }
    }
    Ok(())
}

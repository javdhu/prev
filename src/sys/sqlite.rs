use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;
use std::ptr;

const SQLITE_OK: i32 = 0;
const SQLITE_CANTOPEN: i32 = 14;
const SQLITE_ROW: i32 = 100;
const SQLITE_DONE: i32 = 101;
const SQLITE_OPEN_READONLY: i32 = 1;
const SQLITE_OPEN_URI: i32 = 0x00000040;
const SQLITE_NULL: i32 = 5;
const SQLITE_BLOB: i32 = 4;

unsafe extern "C" {
    fn sqlite3_open_v2(
        filename: *const c_char,
        pp_db: *mut *mut c_void,
        flags: i32,
        z_vfs: *const c_char,
    ) -> i32;
    fn sqlite3_close(db: *mut c_void) -> i32;
    fn sqlite3_busy_timeout(db: *mut c_void, ms: i32) -> i32;
    fn sqlite3_errmsg(db: *mut c_void) -> *const c_char;
    fn sqlite3_prepare_v2(
        db: *mut c_void,
        z_sql: *const c_char,
        n_byte: i32,
        pp_stmt: *mut *mut c_void,
        pz_tail: *mut *const c_char,
    ) -> i32;
    fn sqlite3_finalize(stmt: *mut c_void) -> i32;
    fn sqlite3_step(stmt: *mut c_void) -> i32;
    fn sqlite3_column_count(stmt: *mut c_void) -> i32;
    fn sqlite3_column_name(stmt: *mut c_void, col: i32) -> *const c_char;
    fn sqlite3_column_type(stmt: *mut c_void, col: i32) -> i32;
    fn sqlite3_column_text(stmt: *mut c_void, col: i32) -> *const u8;
    fn sqlite3_column_bytes(stmt: *mut c_void, col: i32) -> i32;
}

pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

pub struct TableSummary {
    pub name: String,
    pub kind: String,
    pub sql: String,
    pub row_count: Option<u64>,
}

/// Strictly read-only SQLite connection.
/// Always tries live `SQLITE_OPEN_READONLY` first so active WAL DBs (e.g. `ctx.db`) stay fresh.
/// Only if Apple's libsqlite3 returns `SQLITE_CANTOPEN` on an *idle* WAL DB (no `-wal` or 0-byte `-wal`,
/// meaning all WAL frames are already checkpointed into the main file) does it reopen via
/// `SQLITE_OPEN_READONLY | SQLITE_OPEN_URI` with `immutable=1`, avoiding creating `-shm`/`-wal` sidecars.
pub struct ReadOnlySqlite {
    db: *mut c_void,
    pub is_snapshot: bool,
}

unsafe impl Send for ReadOnlySqlite {}

fn open_raw(target: &str, flags: i32) -> Result<*mut c_void, (i32, String)> {
    let cpath = CString::new(target.as_bytes()).map_err(|_| (-1, "invalid sqlite path".to_string()))?;
    let mut db: *mut c_void = ptr::null_mut();
    let rc = unsafe { sqlite3_open_v2(cpath.as_ptr(), &mut db, flags, ptr::null()) };
    if rc != SQLITE_OK || db.is_null() {
        let msg = if !db.is_null() {
            let s = unsafe { CStr::from_ptr(sqlite3_errmsg(db)) }
                .to_string_lossy()
                .into_owned();
            unsafe { sqlite3_close(db) };
            s
        } else {
            format!("sqlite3_open_v2 error {rc}")
        };
        return Err((rc, msg));
    }
    unsafe {
        sqlite3_busy_timeout(db, 1500);
    }
    Ok(db)
}

fn probe_schema(db: *mut c_void) -> Result<(), (i32, String)> {
    let sql = b"SELECT 1 FROM sqlite_master LIMIT 1\0";
    let mut stmt: *mut c_void = ptr::null_mut();
    let rc = unsafe {
        sqlite3_prepare_v2(
            db,
            sql.as_ptr() as *const c_char,
            (sql.len() - 1) as i32,
            &mut stmt,
            ptr::null_mut(),
        )
    };
    if rc != SQLITE_OK || stmt.is_null() {
        let msg = unsafe { CStr::from_ptr(sqlite3_errmsg(db)) }
            .to_string_lossy()
            .into_owned();
        return Err((rc, msg));
    }
    unsafe { sqlite3_finalize(stmt) };
    Ok(())
}

fn sqlite_uri_immutable(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len() + 32);
    out.push_str("file:");
    for ch in raw.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3F"),
            '#' => out.push_str("%23"),
            _ => out.push(ch),
        }
    }
    out.push_str("?mode=ro&immutable=1");
    out
}

fn wal_sidecar_bytes(path: &Path) -> Option<u64> {
    let mut os = path.as_os_str().to_os_string();
    os.push("-wal");
    std::fs::metadata(std::path::PathBuf::from(os)).ok().map(|m| m.len())
}

fn shm_sidecar_exists(path: &Path) -> bool {
    let mut os = path.as_os_str().to_os_string();
    os.push("-shm");
    std::path::PathBuf::from(os).exists()
}

/// True when the SQLite file header marks WAL format (bytes 18..=19 == 2).
fn is_wal_header(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut hdr = [0u8; 20];
    f.read_exact(&mut hdr).is_ok()
        && &hdr[0..16] == b"SQLite format 3\0"
        && hdr[18] == 2
        && hdr[19] == 2
}

impl ReadOnlySqlite {
    pub fn open(path: &Path) -> Result<Self, String> {
        // Idle WAL DB (WAL header, no -shm, and no/empty -wal): open directly as immutable
        // snapshot BEFORE plain SQLITE_OPEN_READONLY so upstream Linux libsqlite3 never drops
        // -wal/-shm sidecars into a user's writable directory just to view a database.
        if is_wal_header(path)
            && !shm_sidecar_exists(path)
            && matches!(wal_sidecar_bytes(path), None | Some(0))
        {
            let uri = sqlite_uri_immutable(path);
            let db = open_raw(&uri, SQLITE_OPEN_READONLY | SQLITE_OPEN_URI)
                .map_err(|(_, msg)| msg)?;
            if let Err((_, msg)) = probe_schema(db) {
                unsafe { sqlite3_close(db) };
                return Err(msg);
            }
            return Ok(Self { db, is_snapshot: true });
        }

        let path_str = path.to_string_lossy();
        let first_err = match open_raw(&path_str, SQLITE_OPEN_READONLY) {
            Ok(db) => match probe_schema(db) {
                Ok(()) => return Ok(Self { db, is_snapshot: false }),
                Err((rc, msg)) => {
                    unsafe { sqlite3_close(db) };
                    (rc, msg)
                }
            },
            Err(e) => e,
        };

        // Read-only directory or Apple libsqlite3 returning SQLITE_CANTOPEN (14):
        // Only fall back to immutable=1 when there is NO uncheckpointed WAL data.
        if (first_err.0 & 0xff) == SQLITE_CANTOPEN && path.is_file() {
            match wal_sidecar_bytes(path) {
                None | Some(0) => {
                    let uri = sqlite_uri_immutable(path);
                    let db = open_raw(&uri, SQLITE_OPEN_READONLY | SQLITE_OPEN_URI)
                        .map_err(|(_, msg)| msg)?;
                    if let Err((_, msg)) = probe_schema(db) {
                        unsafe { sqlite3_close(db) };
                        return Err(msg);
                    }
                    return Ok(Self { db, is_snapshot: true });
                }
                Some(wal_len) => {
                    return Err(format!(
                        "SQLite WAL sidecar has {wal_len} uncheckpointed bytes without -shm; refusing stale read-only snapshot"
                    ));
                }
            }
        }

        Err(first_err.1)
    }

    pub fn query(&self, sql: &str, max_rows: usize) -> Result<QueryResult, String> {
        let csql = CString::new(sql.as_bytes()).map_err(|_| "NUL in SQL".to_string())?;
        let mut stmt: *mut c_void = ptr::null_mut();
        let rc = unsafe {
            sqlite3_prepare_v2(
                self.db,
                csql.as_ptr(),
                sql.len() as i32,
                &mut stmt,
                ptr::null_mut(),
            )
        };
        if rc != SQLITE_OK || stmt.is_null() {
            let err = unsafe { CStr::from_ptr(sqlite3_errmsg(self.db)) }
                .to_string_lossy()
                .into_owned();
            return Err(err);
        }

        let col_count = unsafe { sqlite3_column_count(stmt) }.max(0);
        let mut columns = Vec::with_capacity(col_count as usize);
        for c in 0..col_count {
            let ptr = unsafe { sqlite3_column_name(stmt, c) };
            let name = if ptr.is_null() {
                format!("col{c}")
            } else {
                unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
            };
            columns.push(name);
        }

        let mut rows = Vec::new();
        let mut truncated = false;
        loop {
            let step = unsafe { sqlite3_step(stmt) };
            if step == SQLITE_ROW {
                if rows.len() >= max_rows {
                    truncated = true;
                    break;
                }
                let mut row = Vec::with_capacity(col_count as usize);
                for c in 0..col_count {
                    let typ = unsafe { sqlite3_column_type(stmt, c) };
                    let val = if typ == SQLITE_NULL {
                        "NULL".to_string()
                    } else if typ == SQLITE_BLOB {
                        let n = unsafe { sqlite3_column_bytes(stmt, c) };
                        format!("<blob {n}B>")
                    } else {
                        let p = unsafe { sqlite3_column_text(stmt, c) };
                        let n = unsafe { sqlite3_column_bytes(stmt, c) }.max(0) as usize;
                        if p.is_null() || n == 0 {
                            String::new()
                        } else {
                            let slice = unsafe { std::slice::from_raw_parts(p, n) };
                            String::from_utf8_lossy(slice).into_owned()
                        }
                    };
                    row.push(val);
                }
                rows.push(row);
            } else if step == SQLITE_DONE {
                break;
            } else {
                let err = unsafe { CStr::from_ptr(sqlite3_errmsg(self.db)) }
                    .to_string_lossy()
                    .into_owned();
                unsafe { sqlite3_finalize(stmt) };
                return Err(err);
            }
        }

        unsafe {
            sqlite3_finalize(stmt);
        }
        Ok(QueryResult {
            columns,
            rows,
            truncated,
        })
    }

    pub fn list_tables(&self) -> Result<Vec<TableSummary>, String> {
        let res = self.query(
            "SELECT name, type, COALESCE(sql, '') FROM sqlite_master \
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
             ORDER BY type, name",
            512,
        )?;
        let mut out = Vec::with_capacity(res.rows.len());
        for row in res.rows {
            let name = row.first().cloned().unwrap_or_default();
            let kind = row.get(1).cloned().unwrap_or_default();
            let sql = row.get(2).cloned().unwrap_or_default();
            let quoted = name.replace('"', "\"\"");
            let row_count = self
                .query(&format!("SELECT COUNT(*) FROM \"{quoted}\""), 1)
                .ok()
                .and_then(|r| r.rows.first()?.first()?.parse::<u64>().ok());
            out.push(TableSummary {
                name,
                kind,
                sql,
                row_count,
            });
        }
        Ok(out)
    }
}

impl Drop for ReadOnlySqlite {
    fn drop(&mut self) {
        if !self.db.is_null() {
            unsafe {
                let _ = sqlite3_close(self.db);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn reads_live_wal_database_freshly() {
        use std::io::Write;
        use std::process::Stdio;

        let path = std::env::temp_dir().join(format!("prev-wal-test-{}.db", std::process::id()));
        let wal = path.with_extension("db-wal");
        let shm = path.with_extension("db-shm");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&wal);
        let _ = std::fs::remove_file(&shm);

        // Keep an active writer process open so the WAL + SHM files stay live (not cleanly closed).
        let Ok(mut writer) = Command::new("sqlite3")
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let mut stdin = writer.stdin.take().unwrap();
        let mut stdout = std::io::BufReader::new(writer.stdout.take().unwrap());
        writeln!(
            stdin,
            "PRAGMA journal_mode=WAL; CREATE TABLE items(id INT, label TEXT); INSERT INTO items VALUES (1, 'alpha'); SELECT 'READY1';"
        )
        .unwrap();
        stdin.flush().unwrap();

        let mut line = String::new();
        while std::io::BufRead::read_line(&mut stdout, &mut line).unwrap_or(0) > 0 {
            if line.trim() == "READY1" {
                break;
            }
            line.clear();
        }

        let ro = ReadOnlySqlite::open(&path).unwrap();
        assert!(!ro.is_snapshot, "live WAL DB should open live, not immutable");
        let r1 = ro.query("SELECT label FROM items ORDER BY id", 10).unwrap();
        assert_eq!(r1.rows, vec![vec!["alpha".to_string()]]);

        // Write a second row while ReadOnlySqlite is open — proves WAL freshness (no immutable=1)
        writeln!(stdin, "INSERT INTO items VALUES (2, 'beta'); SELECT 'READY2';").unwrap();
        stdin.flush().unwrap();
        line.clear();
        while std::io::BufRead::read_line(&mut stdout, &mut line).unwrap_or(0) > 0 {
            if line.trim() == "READY2" {
                break;
            }
            line.clear();
        }

        let r2 = ro.query("SELECT label FROM items ORDER BY id", 10).unwrap();
        assert_eq!(
            r2.rows,
            vec![vec!["alpha".to_string()], vec!["beta".to_string()]]
        );

        let tables = ro.list_tables().unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "items");
        assert_eq!(tables[0].row_count, Some(2));

        drop(stdin);
        let _ = writer.wait();
        drop(ro);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&wal);
        let _ = std::fs::remove_file(&shm);
    }

    #[test]
    fn reads_idle_wal_without_sidecars_and_rejects_uncheckpointed_wal() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("prev-idle-wal-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let wal = dir.join("test.db-wal");
        let shm = dir.join("test.db-shm");

        let status = Command::new("sqlite3")
            .arg(&path)
            .arg("PRAGMA journal_mode=WAL; CREATE TABLE t(v TEXT); INSERT INTO t VALUES ('clean'); PRAGMA wal_checkpoint(TRUNCATE);")
            .status();
        if status.is_err() || !status.unwrap().success() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        // Simulate clean close where SQLite removed -wal and -shm inside a *writable* dir:
        // prev must open as an immutable snapshot without creating -wal/-shm sidecars on Linux or macOS.
        let _ = std::fs::remove_file(&wal);
        let _ = std::fs::remove_file(&shm);

        let ro = ReadOnlySqlite::open(&path).expect("idle WAL DB should open read-only");
        assert!(ro.is_snapshot, "idle WAL DB without -wal/-shm should open as snapshot");
        let rows = ro.query("SELECT v FROM t", 10).unwrap().rows;
        assert_eq!(rows, vec![vec!["clean".to_string()]]);
        drop(ro);

        // Must NOT create sidecars next to the user's DB
        assert!(!wal.exists(), "prev must not create -wal sidecar");
        assert!(!shm.exists(), "prev must not create -shm sidecar");

        // Now simulate a crashed writer in a read-only dir: non-empty -wal without -shm
        std::fs::write(&wal, vec![0x37u8; 4096]).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let res = ReadOnlySqlite::open(&path);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = res
            .err()
            .expect("must refuse stale immutable read when non-empty -wal cannot map -shm");
        assert!(
            err.contains("uncheckpointed"),
            "unexpected error: {err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

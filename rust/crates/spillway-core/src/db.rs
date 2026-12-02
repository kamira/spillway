//! 資料庫開啟與 schema(CHG-20261108-01 AM-14;spec 14.1;data.md)。
//!
//! DDL 不複製:以 `include_str!` 讀 Python 版的 `src/spillway/store/schema.sql`(v1)與
//! `migrations/0002.sql`(v2)。`PRAGMA user_version` 處理表(AM-14):
//!
//! | user_version | 行為 |
//! |---|---|
//! | 0 | 同一個 `BEGIN IMMEDIATE` 交易套用 v1、v2,`foreign_key_check` 必須為空 |
//! | 2 | 直接使用 |
//! | 1 | `OpenError::OlderSchema`:不寫入、檔案逐位元組不變,提示以 Python 版升級(呼叫端結束碼 3) |
//! | > 2 | `OpenError::NewerSchema`(呼叫端結束碼 3) |
//!
//! 連線設定與 Python 版相同:`busy_timeout` 5000 ms、WAL、`foreign_keys=ON`、autocommit。
//! 版本 1 與 > 2 在任何寫入(含切換 WAL)之前就拒絕。

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode};

pub const SCHEMA_V1: &str = include_str!("../../../../src/spillway/store/schema.sql");
pub const SCHEMA_V2: &str = include_str!("../../../../src/spillway/store/migrations/0002.sql");
pub const MIGRATIONS: [(i64, &str); 2] = [(1, SCHEMA_V1), (2, SCHEMA_V2)];
pub const SCHEMA_VERSION: i64 = 2;
pub const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);
pub const DB_FILENAME: &str = "spillway.db";
/// data.md:SQLite 最低 3.35(`DROP COLUMN`)。
pub const MIN_SQLITE_VERSION_NUMBER: i32 = 3_035_000;

#[derive(Debug)]
pub enum OpenError {
    Sqlite(rusqlite::Error),
    SqliteTooOld(&'static str),
    /// 1 ≤ 版本 < 目前版本:Rust 版不做升級(含備份),交給 Python 版。
    OlderSchema(i64),
    NewerSchema(i64),
    ForeignKeys(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Sqlite(e) => write!(f, "資料庫錯誤:{e}"),
            OpenError::SqliteTooOld(v) => write!(f, "SQLite {v} 太舊,需要 3.35 以上"),
            OpenError::OlderSchema(v) => write!(
                f,
                "資料庫 schema 版本 {v} 比程式支援的 {SCHEMA_VERSION} 舊;本程式不升級資料庫,請先以 Python 版 spillway 開啟一次完成升級(升級前請備份)"
            ),
            OpenError::NewerSchema(v) => write!(f, "資料庫 schema 版本 {v} 比程式支援的 {SCHEMA_VERSION} 新"),
            OpenError::ForeignKeys(p) => write!(f, "schema 初始化後 foreign_key_check 不為空:{p}"),
        }
    }
}

impl std::error::Error for OpenError {}

impl From<rusqlite::Error> for OpenError {
    fn from(e: rusqlite::Error) -> Self {
        OpenError::Sqlite(e)
    }
}

/// 連結進來的 SQLite 版本字串(AM-16:記錄並查 CVE 清單)。
pub fn sqlite_version() -> &'static str {
    rusqlite::version()
}

/// 開啟(必要時建立)資料庫;依 `user_version` 處理表初始化或拒絕。
pub fn open(path: &Path) -> Result<Connection, OpenError> {
    if rusqlite::version_number() < MIN_SQLITE_VERSION_NUMBER {
        return Err(OpenError::SqliteTooOld(rusqlite::version()));
    }
    let conn = Connection::open(path)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    check_version(user_version(&conn)?)?;
    enable_wal(&conn)?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    if user_version(&conn)? == 0 {
        migrate_from_empty(&conn)?;
    }
    Ok(conn)
}

fn user_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}

fn check_version(v: i64) -> Result<(), OpenError> {
    match v {
        0 | SCHEMA_VERSION => Ok(()),
        v if v > SCHEMA_VERSION => Err(OpenError::NewerSchema(v)),
        v => Err(OpenError::OlderSchema(v)),
    }
}

/// 新庫被多條連線同時第一次開啟時,切換 journal mode 可能直接回 SQLITE_BUSY(不經 busy handler),
/// 在 `BUSY_TIMEOUT` 內短暫重試(與 Python `_enable_wal` 相同)。
fn enable_wal(conn: &Connection) -> rusqlite::Result<()> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0)) {
            Ok(_) => return Ok(()),
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::DatabaseBusy && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    }
}

fn migrate_from_empty(conn: &Connection) -> Result<(), OpenError> {
    let mut outcome = Ok(());
    immediate(conn, |c| {
        // 鎖內重讀:等寫鎖期間別的連線可能已完成初始化,或建了舊版 schema
        let current = user_version(c)?;
        if let Err(e) = check_version(current) {
            outcome = Err(e);
            return Ok(false);
        }
        if current == SCHEMA_VERSION {
            return Ok(true);
        }
        for (version, sql) in MIGRATIONS {
            c.execute_batch(sql)?;
            c.pragma_update(None, "user_version", version)?;
        }
        let problems = foreign_key_problems(c)?;
        if !problems.is_empty() {
            outcome = Err(OpenError::ForeignKeys(problems));
            return Ok(false);
        }
        Ok(true)
    })?;
    outcome
}

/// `PRAGMA foreign_key_check` 的摘要:「子表→父表 N 列」以頓號相接;沒有違反時為空字串。
pub fn foreign_key_problems(conn: &Connection) -> rusqlite::Result<String> {
    let mut counts = std::collections::BTreeMap::<(String, String), usize>::new();
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        *counts.entry((r.get(0)?, r.get(2)?)).or_default() += 1;
    }
    Ok(counts.iter().map(|((c, p), n)| format!("{c}→{p} {n} 列")).collect::<Vec<_>>().join("、"))
}

/// 原子區塊:autocommit 狀態下以 `BEGIN IMMEDIATE … COMMIT` 包住;已在交易中時直接執行(由外層交易決定提交)。
/// 閉包回傳 `Ok(false)` 時回滾(呼叫端以此表示「不提交但不是 SQLite 錯誤」),`Ok(true)` 時提交。
pub(crate) fn immediate<T: TxOutcome>(conn: &Connection, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
    if !conn.is_autocommit() {
        return f(conn);
    }
    conn.execute_batch("BEGIN IMMEDIATE")?;
    match f(conn) {
        Ok(v) if v.commit() => {
            if let Err(e) = conn.execute_batch("COMMIT") {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(e);
            }
            Ok(v)
        }
        Ok(v) => {
            conn.execute_batch("ROLLBACK")?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

pub(crate) trait TxOutcome {
    fn commit(&self) -> bool;
}

impl TxOutcome for () {
    fn commit(&self) -> bool {
        true
    }
}

impl TxOutcome for bool {
    fn commit(&self) -> bool {
        // 對 `immediate` 的呼叫端:true = 提交。`ensure_access_token` 的 false(已有 token)沒有寫入,回滾即可。
        *self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("spillway-core-db-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn raw_db(path: &Path, version: i64) {
        let c = Connection::open(path).unwrap();
        if version >= 1 {
            c.execute_batch(SCHEMA_V1).unwrap();
        }
        c.pragma_update(None, "user_version", version).unwrap();
    }

    fn tables(c: &Connection) -> Vec<String> {
        let mut s = c.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name").unwrap();
        s.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn version_0_initializes_v1_and_v2_with_connection_settings() {
        let d = tempdir("v0");
        let p = d.join(DB_FILENAME);
        let c = open(&p).unwrap();
        assert_eq!(user_version(&c).unwrap(), 2);
        let t = tables(&c);
        assert!(t.contains(&"settings".to_string()) && t.contains(&"cooldowns".to_string()), "{t:?}");
        let mode: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(mode, "wal");
        let fk: i64 = c.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
        assert_eq!(fk, 1);
        let bt: i64 = c.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap();
        assert_eq!(bt, 5000);
        assert!(c.is_autocommit());
        drop(c);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn version_2_is_used_as_is() {
        let d = tempdir("v2");
        let p = d.join(DB_FILENAME);
        let c = open(&p).unwrap();
        c.execute("INSERT INTO settings (key, value) VALUES ('k', 'v')", []).unwrap();
        drop(c);
        let c = open(&p).unwrap();
        let v: String = c.query_row("SELECT value FROM settings WHERE key='k'", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "v");
        drop(c);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn version_1_and_3_are_refused_without_writing() {
        let d = tempdir("v13");
        for (v, older) in [(1, true), (3, false)] {
            let p = d.join(format!("v{v}.db"));
            raw_db(&p, v);
            let before = std::fs::read(&p).unwrap();
            match open(&p) {
                Err(OpenError::OlderSchema(1)) if older => {}
                Err(OpenError::NewerSchema(3)) if !older => {}
                other => panic!("版本 {v}:{other:?}"),
            }
            assert_eq!(std::fs::read(&p).unwrap(), before, "版本 {v} 的檔案必須逐位元組不變");
            assert!(!d.join(format!("v{v}.db-wal")).exists(), "版本 {v} 不得切換 WAL");
        }
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn older_schema_message_points_to_python() {
        let m = OpenError::OlderSchema(1).to_string();
        assert!(m.contains("Python") && m.contains('1'), "{m}");
    }

    #[test]
    fn ddl_is_byte_identical_to_python_sql_files() {
        // cargo test 以套件目錄為工作目錄;不用編譯期的 CARGO_MANIFEST_DIR(WSL 交叉建置時是 /mnt/... 路徑,
        // Windows 執行檔讀不到)
        let root = Path::new("../../../src/spillway/store");
        assert_eq!(SCHEMA_V1.as_bytes(), std::fs::read(root.join("schema.sql")).unwrap());
        assert_eq!(SCHEMA_V2.as_bytes(), std::fs::read(root.join("migrations/0002.sql")).unwrap());
    }

    #[test]
    fn sqlite_is_new_enough() {
        assert!(rusqlite::version_number() >= MIN_SQLITE_VERSION_NUMBER, "{}", sqlite_version());
    }

    #[test]
    fn foreign_key_problems_summarizes_violations() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            // libsqlite3-sys 的 bundled 建置預設開啟外鍵;先關掉才能種入違反列
            "PRAGMA foreign_keys=OFF; CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE ch(pid INTEGER REFERENCES p(id));
             INSERT INTO ch VALUES (7), (8);",
        )
        .unwrap();
        assert_eq!(foreign_key_problems(&c).unwrap(), "ch→p 2 列");
    }
}

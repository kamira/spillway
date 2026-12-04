//! CHG-20261204-01 T3 L1:`store::catalog`(空資料庫、排序、欄位對應、停用成員)。暫存目錄,不碰真實資料目錄。

use spillway_core::db;
use spillway_core::store::catalog::{self, GroupEntry, MemberEntry, RouteEntry};

fn fresh(tag: &str) -> (std::path::PathBuf, spillway_core::rusqlite::Connection) {
    let d = std::env::temp_dir().join(format!("spillway-catalog-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let conn = db::open(&d.join(db::DB_FILENAME)).unwrap();
    (d, conn)
}

#[test]
fn empty_database_gives_empty_lists() {
    let (d, conn) = fresh("empty");
    assert!(catalog::members(&conn).unwrap().is_empty());
    assert!(catalog::routes(&conn).unwrap().is_empty());
    assert!(catalog::groups(&conn).unwrap().is_empty());
    drop(conn);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn lists_are_sorted_and_mapped() {
    let (d, conn) = fresh("sorted");
    conn.execute_batch(
        "INSERT INTO deployments (id, model_name, kind, provider, model, enabled) VALUES
           ('zeta', 'm-z', 'api', 'p', 'x', 1),
           ('alpha', 'm-a', 'cli', 'p', 'x', 0),
           ('mid', 'm-m', 'local', 'p', 'x', 1);
         INSERT INTO groups (name, selector) VALUES ('g2', '{}'), ('g1', '{}');
         INSERT INTO routes (name, target, mode) VALUES ('r-task', '{}', 'task'), ('r-chat', '{}', 'chat');",
    )
    .unwrap();
    assert_eq!(
        catalog::members(&conn).unwrap(),
        vec![
            MemberEntry { id: "alpha".into(), model_name: "m-a".into(), kind: "cli".into(), enabled: false },
            MemberEntry { id: "mid".into(), model_name: "m-m".into(), kind: "local".into(), enabled: true },
            MemberEntry { id: "zeta".into(), model_name: "m-z".into(), kind: "api".into(), enabled: true },
        ]
    );
    assert_eq!(
        catalog::routes(&conn).unwrap(),
        vec![RouteEntry { name: "r-chat".into(), mode: "chat".into() }, RouteEntry { name: "r-task".into(), mode: "task".into() }]
    );
    assert_eq!(catalog::groups(&conn).unwrap(), vec![GroupEntry { name: "g1".into() }, GroupEntry { name: "g2".into() }]);
    drop(conn);
    std::fs::remove_dir_all(&d).ok();
}

/// T3 L2:讀 Python 版建立的資料庫(由 `tests/parity/test_cross_catalog.py` 驅動;單獨執行時沒有環境變數,直接通過)。
/// `SPILLWAY_CROSS_DB` 是 Python 版的 `spillway.db`;`SPILLWAY_CROSS_EXPECT` 是 Python 版管理 API 列出的清單(每行一筆:
/// `member<TAB>id<TAB>model_name<TAB>kind<TAB>0|1`、`route<TAB>name<TAB>mode`、`group<TAB>name`)。
#[test]
#[ignore = "由 tests/parity/test_cross_catalog.py 以環境變數驅動"]
fn cross_reads_python_created_db() {
    let (Some(db_path), Some(expect)) = (std::env::var_os("SPILLWAY_CROSS_DB"), std::env::var_os("SPILLWAY_CROSS_EXPECT"))
    else {
        return;
    };
    let conn = db::open(std::path::Path::new(&db_path)).unwrap();
    let mut lines: Vec<String> = Vec::new();
    for m in catalog::members(&conn).unwrap() {
        lines.push(format!("member\t{}\t{}\t{}\t{}", m.id, m.model_name, m.kind, u8::from(m.enabled)));
    }
    for r in catalog::routes(&conn).unwrap() {
        lines.push(format!("route\t{}\t{}", r.name, r.mode));
    }
    for g in catalog::groups(&conn).unwrap() {
        lines.push(format!("group\t{}", g.name));
    }
    let want: Vec<String> =
        std::fs::read_to_string(expect).unwrap().lines().filter(|l| !l.is_empty()).map(str::to_owned).collect();
    assert_eq!(lines, want);
}

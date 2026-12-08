//! spillway 核心(CHG-20261201-02 T8):資料目錄、資料目錄鎖、schema 初始化、存取 token、秘密型別。
//! 不含 HTTP(`spillway-http`)與 GUI(`spillway-desktop`)。

pub mod db;
pub mod dirs;
pub mod quota;
pub mod store;
pub mod token;

/// 秘密型別定義在 `spillway-platform`(認證管理員需要回傳它,T11),此處重新匯出。
pub use spillway_platform::Secret;
/// 讓上層 crate(`spillway-http`)直接查詢資料庫而不另加相依(相依只經核准清單)。
pub use rusqlite;
/// 同上:桌面程式以它取得與傳遞時間(`quota` 的參數與回傳型別)。
pub use time;
pub use spillway_platform::{DataDirLock, LOCK_FILENAME, LockError};

use std::path::Path;

/// 取得資料目錄鎖(經 `spillway-platform`;spec 14.1 結束碼 1 的前置檢查)。
pub fn lock_data_dir(dir: &Path) -> Result<DataDirLock, LockError> {
    spillway_platform::acquire_data_dir_lock(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    const CHILD_ENV: &str = "SPILLWAY_CORE_TEST_CHILD";

    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("spillway-core-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 子行程用:由父測試以環境變數啟動,睡一下讓父行程在它存活期間重取鎖。
    #[test]
    #[ignore = "只作為 child_does_not_inherit_lock 的子行程"]
    fn child_sleeper() {
        if std::env::var_os(CHILD_ENV).is_some() {
            std::thread::sleep(Duration::from_secs(5));
        }
    }

    #[test]
    fn second_lock_in_same_process_fails() {
        let d = tempdir("lock2");
        let _l = lock_data_dir(&d).unwrap();
        assert!(matches!(lock_data_dir(&d), Err(LockError::Busy)));
        drop(_l);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn child_does_not_inherit_lock() {
        let d = tempdir("inherit");
        let lock = lock_data_dir(&d).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::child_sleeper", "--ignored", "--quiet"])
            .env(CHILD_ENV, "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        drop(lock);
        let again = lock_data_dir(&d);
        let alive = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        let _ = child.wait();
        assert!(alive, "子行程應仍在執行,檢查才有意義");
        assert!(again.is_ok(), "父行程釋放後子行程不得仍持有鎖:{again:?}");
        drop(again);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn token_stored_only_as_hash() {
        let d = tempdir("token");
        let p = d.join(db::DB_FILENAME);
        let c = db::open(&p).unwrap();
        let t = token::ensure_access_token(&c).unwrap().expect("第一次產生");
        assert!(token::ensure_access_token(&c).unwrap().is_none(), "已有 token 不重發");
        let h = token::get_access_token_hash(&c).unwrap().unwrap();
        assert_eq!(h, token::hash_access_token(t.expose()));
        let r = token::rotate_access_token(&c).unwrap();
        assert_ne!(r.expose(), t.expose());
        assert_eq!(token::get_access_token_hash(&c).unwrap().unwrap(), token::hash_access_token(r.expose()));
        c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        drop(c);
        for f in std::fs::read_dir(&d).unwrap() {
            let bytes = std::fs::read(f.unwrap().path()).unwrap();
            for plain in [t.expose(), r.expose()] {
                assert!(!bytes.windows(plain.len()).any(|w| w == plain.as_bytes()), "DB 檔含 token 明文");
            }
        }
        std::fs::remove_dir_all(&d).ok();
    }
}

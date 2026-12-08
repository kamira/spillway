//! 系統檔案對話框(CHG-20261207-07 T3,決策 10–12)。協調檔,凍結。
//!
//! 從 GUI 執行緒呼叫,立即返回;對話框在專用執行緒開啟,結果以 `done` 回到 GUI 執行緒(不會在呼叫當下同步執行,
//! 呼叫端可以還借用著自己的 `RefCell`)。使用者取消是 `Ok(None)`,不是錯誤。
//! 同一時間只開一個:已有對話框時不再開,`done` 收到 [`DialogError::Busy`]。
//!
//! ```ignore
//! let w = ui.as_weak();
//! dialogs::save_file("匯出帳本", "ledger.csv", &[("CSV 檔案 (*.csv)", "*.csv")], move |r| { /* w.upgrade() … */ });
//! ```

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

use spillway_platform::dialogs as native;

use crate::data::{Dispatch, event_loop_dispatch};

/// 檔案類型清單:(顯示名稱, 樣式),例如 `&[("CSV 檔案 (*.csv)", "*.csv")]`;空清單為所有檔案。
pub type Filters = &'static [native::Filter<'static>];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogError {
    /// 已有對話框開啟。
    Busy,
    /// 無法開啟或取得結果;內容可直接顯示。
    Failed(String),
}

impl std::fmt::Display for DialogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DialogError::Busy => write!(f, "已有對話框開啟"),
            DialogError::Failed(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for DialogError {}

/// `Ok(None)`:使用者取消。
pub type DialogResult = Result<Option<PathBuf>, DialogError>;

/// 另存新檔:`default_name` 為預設檔名;覆寫由系統詢問。只選路徑,寫檔由呼叫端做。
pub fn save_file(title: &str, default_name: &str, filters: Filters, done: impl FnOnce(DialogResult) + Send + 'static) {
    let (title, name) = (title.to_owned(), default_name.to_owned());
    SHARED.run(move || native::save_file(&title, &name, filters), done);
}

/// 開啟舊檔(單選)。
pub fn open_file(title: &str, filters: Filters, done: impl FnOnce(DialogResult) + Send + 'static) {
    let title = title.to_owned();
    SHARED.run(move || native::open_file(&title, filters), done);
}

/// 選資料夾;`initial` 為一開始選取的資料夾。
pub fn pick_folder(title: &str, initial: Option<&Path>, done: impl FnOnce(DialogResult) + Send + 'static) {
    let (title, initial) = (title.to_owned(), initial.map(Path::to_path_buf));
    SHARED.run(move || native::pick_folder(&title, initial.as_deref()), done);
}

static SHARED: LazyLock<Runner> = LazyLock::new(|| Runner::new(event_loop_dispatch()));

/// 在專用執行緒執行會等待的對話框,同一時間一個。正式程式用共用的一份;測試自己建立並以替身取代 Win32 呼叫。
pub struct Runner {
    open: Arc<AtomicBool>,
    dispatch: Dispatch,
}

impl Runner {
    pub fn new(dispatch: Dispatch) -> Runner {
        Runner { open: Arc::default(), dispatch }
    }

    pub fn run(
        &self,
        dialog: impl FnOnce() -> io::Result<Option<PathBuf>> + Send + 'static,
        done: impl FnOnce(DialogResult) + Send + 'static,
    ) {
        if self.open.swap(true, Ordering::SeqCst) {
            (self.dispatch)(Box::new(move || done(Err(DialogError::Busy))));
            return;
        }
        let (open, dispatch) = (self.open.clone(), self.dispatch.clone());
        std::thread::spawn(move || {
            let r = match catch_unwind(AssertUnwindSafe(dialog)) {
                Ok(r) => r.map_err(|e| DialogError::Failed(e.to_string())),
                Err(_) => Err(DialogError::Failed("檔案對話框發生內部錯誤".to_owned())),
            };
            // 先放開再通知:done 內可以接著開下一個
            open.store(false, Ordering::SeqCst);
            dispatch(Box::new(move || done(r)));
        });
    }
}

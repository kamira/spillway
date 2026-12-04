//! 桌面程式的資料服務(CHG-20261204-01 T4,決策 3、4;design D48)。協調檔,凍結。
//!
//! 一條專用執行緒擁有一個 SQLite 連線(與閘道同一個 `spillway.db`,WAL);GUI 執行緒從不碰 SQLite。
//! 分頁控制器以閉包送出查詢或寫入,結果經 [`Dispatch`](正式程式為 `slint::invoke_from_event_loop`)回到 GUI 執行緒。
//!
//! - 唯讀查詢用 [`DataService::query`]。
//! - 寫入用 [`DataService::write`]:`BEGIN IMMEDIATE` 交易;成功提交後對所有訂閱者發 [`Domain`] 變更事件,失敗不發。
//! - 外部寫入(閘道寫帳本、冷卻等)以每 [`POLL_INTERVAL`] 一次的 `PRAGMA data_version` 偵測,發 `Ledger` 與 `Members`。
//! - 關閉用 [`DataService::shutdown`]:在正常關閉流程內結束執行緒;之後的呼叫立即以 [`DataError::Closed`] 回覆,不 panic。
//!
//! 錯誤訊息不含 SQL 參數值(只有 SQLite 的錯誤種類與訊息),秘密不會經由錯誤字串外流。

use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use spillway_core::db;
use spillway_core::rusqlite::{Connection, Transaction, TransactionBehavior};

/// 外部寫入的偵測間隔。
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// 變更事件的領域(分頁依此決定是否重新查詢)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Domain {
    Members,
    Routes,
    Ledger,
    Logs,
    Mcp,
    Settings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataError {
    /// 資料服務已關閉(或啟動失敗)。
    Closed,
    /// SQLite 錯誤:種類與訊息,不含參數值。
    Sql(String),
    /// 分頁自己的驗證或邏輯錯誤(由分頁的閉包回傳)。
    Invalid(String),
}

impl std::fmt::Display for DataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DataError::Closed => f.write_str("資料服務已關閉"),
            DataError::Sql(m) => write!(f, "資料庫錯誤:{m}"),
            DataError::Invalid(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for DataError {}

impl From<spillway_core::rusqlite::Error> for DataError {
    fn from(e: spillway_core::rusqlite::Error) -> Self {
        // rusqlite 的 Display 只有 SQLite 的錯誤訊息(例如「UNIQUE constraint failed: deployments.id」),不含綁定的參數值
        DataError::Sql(e.to_string())
    }
}

pub type DataResult<T> = Result<T, DataError>;

/// 把一段工作送回 GUI 執行緒執行。正式程式:`slint::invoke_from_event_loop`;測試:直接執行或送進通道。
pub type Dispatch = Arc<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;

/// 正式程式用的 [`Dispatch`]。
pub fn event_loop_dispatch() -> Dispatch {
    Arc::new(|job| {
        let _ = slint::invoke_from_event_loop(job);
    })
}

/// 工作:`Some(連線)` 正常執行;`None` 表示服務已關閉,閉包只回覆 `Closed`。
type Job = Box<dyn FnOnce(Option<&mut Connection>) + Send>;
type Listener = Arc<dyn Fn(Domain) + Send + Sync>;

enum Msg {
    Job(Job),
    Stop,
}

/// 資料服務的控制代碼(可複製;全部複本共用同一條執行緒)。
#[derive(Clone)]
pub struct DataService {
    tx: Arc<Mutex<Option<Sender<Msg>>>>,
    listeners: Arc<Mutex<Vec<Listener>>>,
    dispatch: Dispatch,
    thread: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl DataService {
    /// 開啟 `db_path`(schema 由 `spillway_core::db::open` 檢查)並啟動執行緒。開啟失敗時回傳錯誤,不啟動。
    pub fn start(db_path: &Path, dispatch: Dispatch) -> DataResult<DataService> {
        Self::start_with_interval(db_path, dispatch, POLL_INTERVAL)
    }

    /// 同 [`start`](Self::start),可指定外部寫入的偵測間隔(測試用)。
    pub fn start_with_interval(db_path: &Path, dispatch: Dispatch, poll: Duration) -> DataResult<DataService> {
        let conn = db::open(db_path).map_err(|e| DataError::Sql(e.to_string()))?;
        let (tx, rx) = mpsc::channel();
        let listeners: Arc<Mutex<Vec<Listener>>> = Arc::default();
        let svc = DataService {
            tx: Arc::new(Mutex::new(Some(tx))),
            listeners: listeners.clone(),
            dispatch: dispatch.clone(),
            thread: Arc::default(),
        };
        let handle = std::thread::Builder::new()
            .name("spillway-data".into())
            .spawn(move || worker(conn, rx, poll, listeners, dispatch))
            .map_err(|e| DataError::Sql(format!("無法建立資料執行緒:{e}")))?;
        *svc.thread.lock().unwrap() = Some(handle);
        Ok(svc)
    }

    /// 訂閱變更事件;回呼經 [`Dispatch`] 在 GUI 執行緒執行。
    pub fn subscribe(&self, f: impl Fn(Domain) + Send + Sync + 'static) {
        self.listeners.lock().unwrap().push(Arc::new(f));
    }

    /// 唯讀查詢。`done` 經 [`Dispatch`] 回到 GUI 執行緒。
    pub fn query<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> DataResult<T> + Send + 'static,
        done: impl FnOnce(DataResult<T>) + Send + 'static,
    ) {
        let dispatch = self.dispatch.clone();
        self.send(Box::new(move |conn: Option<&mut Connection>| {
            let r = match conn {
                Some(c) => f(c),
                None => Err(DataError::Closed),
            };
            dispatch(Box::new(move || done(r)));
        }));
    }

    /// 寫入:`BEGIN IMMEDIATE` 交易內執行 `f`,`Ok` 才提交;提交成功後對訂閱者發 `domain`。
    pub fn write<T: Send + 'static>(
        &self,
        domain: Domain,
        f: impl FnOnce(&Transaction) -> DataResult<T> + Send + 'static,
        done: impl FnOnce(DataResult<T>) + Send + 'static,
    ) {
        let dispatch = self.dispatch.clone();
        let listeners = self.listeners.clone();
        self.send(Box::new(move |conn: Option<&mut Connection>| {
            let r = match conn {
                Some(c) => (|| {
                    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
                    let v = f(&tx)?;
                    tx.commit()?;
                    Ok(v)
                })(),
                None => Err(DataError::Closed),
            };
            let ok = r.is_ok();
            dispatch(Box::new(move || done(r)));
            if ok {
                notify(&listeners, &dispatch, &[domain]);
            }
        }));
    }

    /// 結束執行緒並等待(正常關閉流程內呼叫)。重複呼叫無害。
    pub fn shutdown(&self) {
        if let Some(tx) = self.tx.lock().unwrap().take() {
            let _ = tx.send(Msg::Stop);
        }
        if let Some(h) = self.thread.lock().unwrap().take() {
            let _ = h.join();
        }
    }

    fn send(&self, job: Job) {
        let guard = self.tx.lock().unwrap();
        let rejected = match guard.as_ref() {
            Some(tx) => tx.send(Msg::Job(job)).err().map(|e| match e.0 {
                Msg::Job(j) => j,
                Msg::Stop => unreachable!("send 只送 Job"),
            }),
            None => Some(job),
        };
        drop(guard);
        if let Some(job) = rejected {
            job(None);
        }
    }
}

fn notify(listeners: &Arc<Mutex<Vec<Listener>>>, dispatch: &Dispatch, domains: &[Domain]) {
    let ls: Vec<Listener> = listeners.lock().unwrap().clone();
    for d in domains.iter().copied() {
        for l in &ls {
            let l = l.clone();
            dispatch(Box::new(move || l(d)));
        }
    }
}

fn data_version(conn: &Connection) -> Option<i64> {
    conn.query_row("PRAGMA data_version", [], |r| r.get(0)).ok()
}

fn worker(mut conn: Connection, rx: Receiver<Msg>, poll: Duration, listeners: Arc<Mutex<Vec<Listener>>>, dispatch: Dispatch) {
    let mut seen = data_version(&conn);
    loop {
        match rx.recv_timeout(poll) {
            Ok(Msg::Job(job)) => {
                job(Some(&mut conn));
                // 本連線自己的寫入不改變本連線看到的 data_version;仍更新基準,避免誤判
                seen = data_version(&conn).or(seen);
            }
            Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                let now = data_version(&conn);
                if now.is_some() && now != seen {
                    seen = now;
                    notify(&listeners, &dispatch, &[Domain::Ledger, Domain::Members]);
                }
            }
        }
    }
    // 關閉時仍在佇列中的工作:回覆 Closed
    while let Ok(Msg::Job(job)) = rx.try_recv() {
        job(None);
    }
}

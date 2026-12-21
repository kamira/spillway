//! 日誌的佇列與專用寫入執行緒(CHG-20261216-01 決策 2–5;介面見 CHG-20261207-06)。歸屬:協調。
//!
//! [`LogSink`] 可複製、可跨執行緒共用;[`send`](LogSink::send) 只把事件放進有上限的佇列([`QUEUE`] 筆),
//! 佇列滿時丟棄並計數,不阻塞呼叫端(閘道請求與畫面不受日誌影響)。寫入在 `spillway-log` 執行緒,寫入失敗只略過。
//! 執行緒啟動時與 UTC 換日時各呼叫一次 [`LogWriter::prune`](刪除過期日誌檔;決策 3,擁有者 2026-12-16 確認)。
//! 所有 `LogSink` 都丟掉後執行緒寫完佇列內的事件就結束。
//!
//! 本筆的事件(閘道與資料庫)不含 token 與 `credential_ref`:`secrets` 一律帶空清單(決策 5)。

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::logs::{DatabaseFailure, GatewayFailure, LogEvent, LogPolicy, LogWriter};
use crate::db::OpenError;

/// 佇列上限(決策 4)。
pub const QUEUE: usize = 1024;
/// 沒有事件時多久檢查一次換日。
pub const TICK: Duration = Duration::from_secs(60);

enum Msg {
    Event(LogEvent),
    Flush(mpsc::Sender<()>),
}

struct Inner {
    tx: SyncSender<Msg>,
    dropped: AtomicU64,
    /// 與寫入執行緒共用;`set_policy` 直接改,不經佇列(佇列滿時也不會遺失設定)。
    writer: Option<Arc<LogWriter>>,
}

/// 日誌寫入的入口。`disabled()` 的實例什麼都不做(日誌目錄建不起來時用,閘道照常)。
#[derive(Clone, Default)]
pub struct LogSink {
    inner: Option<Arc<Inner>>,
}

impl LogSink {
    pub fn disabled() -> LogSink {
        LogSink { inner: None }
    }

    /// 啟動寫入執行緒;建立不了執行緒時回傳 `disabled()`。
    pub fn start(writer: LogWriter) -> LogSink {
        Self::start_with_tick(writer, TICK)
    }

    /// 同 [`start`](Self::start),可指定換日檢查的間隔(測試用)。
    pub fn start_with_tick(writer: LogWriter, tick: Duration) -> LogSink {
        let (tx, rx) = mpsc::sync_channel::<Msg>(QUEUE);
        let writer = Arc::new(writer);
        let shared = writer.clone();
        let spawned = std::thread::Builder::new().name("spillway-log".into()).spawn(move || {
            let _ = writer.prune();
            let mut day = writer.today();
            loop {
                match rx.recv_timeout(tick) {
                    Ok(Msg::Event(e)) => {
                        let _ = writer.write(&e, &[]);
                    }
                    Ok(Msg::Flush(ack)) => {
                        let _ = ack.send(());
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                let today = writer.today();
                if today != day {
                    day = today;
                    let _ = writer.prune();
                }
            }
        });
        match spawned {
            Ok(_) => LogSink { inner: Some(Arc::new(Inner { tx, dropped: AtomicU64::new(0), writer: Some(shared) })) },
            Err(_) => LogSink::disabled(),
        }
    }

    /// 放進佇列;佇列滿或執行緒已結束時丟棄並計數。不阻塞。
    pub fn send(&self, event: LogEvent) {
        if let Some(i) = &self.inner
            && i.tx.try_send(Msg::Event(event)).is_err()
        {
            i.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// 改用新的保存設定(CHG-20261218-01 決策 6):單檔大小從下一次寫入生效;保存天數縮短時不立刻刪檔,
    /// 下次啟動或換日的 `prune` 才依新天數刪除。`disabled()` 時不做事。
    pub fn set_policy(&self, policy: LogPolicy) {
        if let Some(w) = self.inner.as_ref().and_then(|i| i.writer.as_ref()) {
            w.set_policy(policy);
        }
    }

    /// 丟棄的事件數。
    pub fn dropped(&self) -> u64 {
        self.inner.as_ref().map_or(0, |i| i.dropped.load(Ordering::Relaxed))
    }

    /// 等先前送出的事件寫完,至多 `limit`;回傳是否完成(行程結束前用)。`disabled()` 時立即回傳 true。
    pub fn flush(&self, limit: Duration) -> bool {
        let Some(i) = &self.inner else { return true };
        let deadline = Instant::now() + limit;
        let (ack_tx, ack_rx) = mpsc::channel();
        let mut msg = Msg::Flush(ack_tx);
        loop {
            match i.tx.try_send(msg) {
                Ok(()) => break,
                Err(TrySendError::Disconnected(_)) => return false,
                Err(TrySendError::Full(m)) => {
                    if Instant::now() >= deadline {
                        return false;
                    }
                    msg = m;
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
        ack_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_ok()
    }
}

/// 監聽失敗的分類(`GatewayFailed` 的 `kind`)。
pub fn gateway_failure(e: &io::Error) -> GatewayFailure {
    match e.kind() {
        io::ErrorKind::AddrInUse => GatewayFailure::PortInUse,
        io::ErrorKind::PermissionDenied => GatewayFailure::PermissionDenied,
        _ => GatewayFailure::Other,
    }
}

/// 開啟資料庫失敗的分類(`DatabaseFailed` 的 `kind`)。
pub fn database_failure(e: &OpenError) -> DatabaseFailure {
    use rusqlite::ErrorCode;
    match e {
        OpenError::NewerSchema(_) => DatabaseFailure::Newer,
        OpenError::Sqlite(rusqlite::Error::SqliteFailure(f, _)) => match f.code {
            ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => DatabaseFailure::Busy,
            ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => DatabaseFailure::Corrupt,
            _ => DatabaseFailure::Other,
        },
        _ => DatabaseFailure::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_queue_drops_and_counts_without_blocking() {
        // 沒有消費者的佇列:裝滿後再送就丟棄
        let (tx, _rx) = mpsc::sync_channel::<Msg>(2);
        let sink = LogSink { inner: Some(Arc::new(Inner { tx, dropped: AtomicU64::new(0), writer: None })) };
        for _ in 0..5 {
            sink.send(LogEvent::GatewayStopped);
        }
        assert_eq!(sink.dropped(), 3);
        assert!(!sink.flush(Duration::from_millis(30)), "佇列滿且沒人處理時 flush 逾時");
    }

    #[test]
    fn disabled_sink_is_a_no_op() {
        let sink = LogSink::disabled();
        sink.send(LogEvent::GatewayStopped);
        assert_eq!(sink.dropped(), 0);
        assert!(sink.flush(Duration::ZERO));
    }

    #[test]
    fn failure_kinds() {
        assert_eq!(gateway_failure(&io::Error::from(io::ErrorKind::AddrInUse)), GatewayFailure::PortInUse);
        assert_eq!(gateway_failure(&io::Error::from(io::ErrorKind::PermissionDenied)), GatewayFailure::PermissionDenied);
        assert_eq!(gateway_failure(&io::Error::other("x")), GatewayFailure::Other);
        assert_eq!(database_failure(&OpenError::NewerSchema(9)), DatabaseFailure::Newer);
        assert_eq!(database_failure(&OpenError::OlderSchema(1)), DatabaseFailure::Other);
        let busy = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY), None);
        assert_eq!(database_failure(&OpenError::Sqlite(busy)), DatabaseFailure::Busy);
        let bad = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_NOTADB), None);
        assert_eq!(database_failure(&OpenError::Sqlite(bad)), DatabaseFailure::Corrupt);
    }
}

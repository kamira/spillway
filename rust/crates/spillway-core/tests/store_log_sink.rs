//! CHG-20261216-01 T1:`store::log_sink`(佇列與專用寫入執行緒、啟動與換日時刪除過期檔)。一律用暫存目錄。

use spillway_core::store::log_sink::LogSink;
use spillway_core::store::logs::{LogEvent, LogPolicy, LogWriter, logs_dir};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

/// 2026-12-02T04:41:07.912Z
const TS: i64 = 1_796_186_467_912;
const DAY: i64 = 86_400_000;

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-logsink-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn names(data_dir: &Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(logs_dir(data_dir)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

fn touch(data_dir: &Path, name: &str) {
    std::fs::create_dir_all(logs_dir(data_dir)).unwrap();
    std::fs::write(logs_dir(data_dir).join(name), "{}\n").unwrap();
}

fn sink(data_dir: &Path, tick: Duration) -> (LogSink, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(TS));
    let n = now.clone();
    let w = LogWriter::open_with_clock(data_dir, LogPolicy::default(), Box::new(move || n.load(Ordering::SeqCst))).unwrap();
    (LogSink::start_with_tick(w, tick), now)
}

fn wait_until(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    f()
}

#[test]
fn events_are_written_by_the_log_thread() {
    let d = temp("write");
    let (s, _) = sink(&d, Duration::from_secs(60));
    s.send(LogEvent::DatabaseChecked { schema_version: 2 });
    s.send(LogEvent::GatewayStarted { addr: "127.0.0.1:8787".parse().unwrap() });
    s.send(LogEvent::GatewayStopped);
    assert!(s.flush(Duration::from_secs(5)));
    let text = std::fs::read_to_string(logs_dir(&d).join("spillway-20261202-001.jsonl")).unwrap();
    let events: Vec<&str> = text.lines().map(|l| l.split("\"event\":\"").nth(1).unwrap().split('"').next().unwrap()).collect();
    assert_eq!(events, ["database_checked", "gateway_started", "gateway_stopped"]);
    assert_eq!(s.dropped(), 0);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn prune_at_start_only_deletes_expired_log_files() {
    // 決策 3:只刪 logs/ 下符合命名且超過保存天數(預設 14)的檔案
    let d = temp("start");
    touch(&d, "spillway-20261101-001.jsonl"); // 過期
    touch(&d, "spillway-20261117-002.jsonl"); // 過期(早於 11-18)
    touch(&d, "spillway-20261118-001.jsonl"); // 剛好在保存期內
    touch(&d, "spillway-20261201-001.jsonl");
    touch(&d, "notes.txt"); // 非日誌檔
    touch(&d, "spillway-20261101-001.jsonl.bak"); // 名稱不完全符合
    std::fs::write(d.join("spillway.db"), "x").unwrap();
    let (s, _) = sink(&d, Duration::from_secs(60));
    assert!(s.flush(Duration::from_secs(5)));
    assert_eq!(
        names(&d),
        ["notes.txt", "spillway-20261101-001.jsonl.bak", "spillway-20261118-001.jsonl", "spillway-20261201-001.jsonl"]
    );
    assert!(d.join("spillway.db").exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn prune_again_when_the_utc_day_changes() {
    let d = temp("daychange");
    touch(&d, "spillway-20261118-001.jsonl");
    let (s, now) = sink(&d, Duration::from_millis(10));
    assert!(s.flush(Duration::from_secs(5)));
    assert!(names(&d).contains(&"spillway-20261118-001.jsonl".to_string()), "同一天不刪");
    now.store(TS + DAY, Ordering::SeqCst);
    assert!(
        wait_until(Duration::from_secs(5), || !names(&d).contains(&"spillway-20261118-001.jsonl".to_string())),
        "換日後沒有事件也會刪除過期檔"
    );
    drop(s);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn write_failures_do_not_reach_the_caller() {
    // logs/ 被換成一般檔案:寫入失敗只略過,send 與 flush 照常
    let d = temp("fail");
    let (s, _) = sink(&d, Duration::from_secs(60));
    assert!(s.flush(Duration::from_secs(5)));
    std::fs::remove_dir_all(logs_dir(&d)).unwrap();
    std::fs::write(logs_dir(&d), "not a dir").unwrap();
    s.send(LogEvent::GatewayStopped);
    assert!(s.flush(Duration::from_secs(5)));
    assert_eq!(s.dropped(), 0);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn set_policy_applies_to_the_next_write_without_pruning() {
    // CHG-20261218-01 決策 6:單檔大小從下一筆生效;保存天數縮短時不立刻刪檔,換日才刪
    let d = temp("policy");
    touch(&d, "spillway-20261125-001.jsonl"); // 預設 14 天內;改成 1 天後過期
    let (s, now) = sink(&d, Duration::from_millis(10));
    s.send(LogEvent::GatewayStopped);
    assert!(s.flush(Duration::from_secs(5)));
    s.set_policy(LogPolicy { retention_days: 1, max_file_bytes: 1 });
    s.send(LogEvent::GatewayStopped);
    assert!(s.flush(Duration::from_secs(5)));
    let n = names(&d);
    assert!(n.contains(&"spillway-20261202-002.jsonl".to_string()), "單檔大小已生效:{n:?}");
    assert!(n.contains(&"spillway-20261125-001.jsonl".to_string()), "縮短保存天數不立刻刪除:{n:?}");
    now.store(TS + DAY, Ordering::SeqCst);
    assert!(
        wait_until(Duration::from_secs(5), || !names(&d).contains(&"spillway-20261125-001.jsonl".to_string())),
        "換日時依新天數刪除"
    );
    drop(s);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn set_policy_on_a_disabled_sink_is_a_no_op() {
    LogSink::disabled().set_policy(LogPolicy { retention_days: 1, max_file_bytes: 1 });
}

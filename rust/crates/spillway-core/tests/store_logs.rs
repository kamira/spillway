//! CHG-20261207-06:`store::logs`(日誌檔格式、遮罩、寫入、輪替、保存、讀取)。一律用暫存目錄,不碰真實資料目錄。

use spillway_core::store::logs::{
    Component, GatewayFailure, ImportMode, Level, LogEntry, LogEvent, LogPolicy, LogWriter, MASK, SkipReason, UpstreamFailure, Weight, encode, logs_dir,
    parse_line, redact,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

/// 2026-12-02T04:41:07.912Z
const TS: i64 = 1_796_186_467_912;

fn line(e: &LogEvent) -> String {
    encode(TS, e, &[])
}

fn skipped(member: &str) -> LogEvent {
    LogEvent::RouteSkipped {
        route: "coding".into(),
        member: member.into(),
        reason: SkipReason::Cooling,
        until_ms: Some(TS + 1000),
        ledger_id: Some(1041),
    }
}

// ── T1:格式 ─────────────────────────────────────────────

#[test]
fn line_format_is_fixed() {
    assert_eq!(
        line(&skipped("claude-cli")),
        "{\"v\":1,\"ts\":\"2026-12-02T04:41:07.912Z\",\"level\":\"warning\",\"component\":\"router\",\"event\":\"route_skipped\",\
         \"message\":\"略過 claude-cli:冷卻中(coding)\",\"until\":\"2026-12-02T04:41:08.912Z\",\"ledger_id\":1041}\n"
    );
    assert_eq!(
        line(&LogEvent::GatewayStopped),
        "{\"v\":1,\"ts\":\"2026-12-02T04:41:07.912Z\",\"level\":\"info\",\"component\":\"gateway\",\"event\":\"gateway_stopped\",\
         \"message\":\"已停止\"}\n"
    );
}

#[test]
fn every_event_has_level_component_and_message() {
    use Component::*;
    use Level::*;
    let s = String::from;
    let addr = "127.0.0.1:8787".parse().unwrap();
    let cli = |exit_code, timed_out| LogEvent::CliExited { member: s("codex"), exit_code, duration_ms: 120_000, timed_out, ledger_id: Some(7) };
    let cases = [
        (LogEvent::GatewayStarted { addr }, Info, Gateway, "啟動,綁定 127.0.0.1:8787", None),
        (LogEvent::GatewayFailed { addr, kind: GatewayFailure::PortInUse }, Error, Gateway, "無法監聽 127.0.0.1:8787:埠號已被占用", None),
        (LogEvent::GatewayStopped, Info, Gateway, "已停止", None),
        (LogEvent::DatabaseChecked { schema_version: 2 }, Info, Database, "資料庫檢查完成(schema v2)", None),
        (LogEvent::DatabaseFailed { kind: spillway_core::store::logs::DatabaseFailure::Newer }, Error, Database, "資料庫檢查失敗:schema 版本較新", None),
        (
            LogEvent::RouteSelected { route: s("coding"), member: s("anthropic-api"), slot: 2, weight: Weight::Medium, ledger_id: Some(1042) },
            Info,
            Router,
            "選擇 anthropic-api(coding,slot 2,權重 中)",
            Some(1042),
        ),
        (skipped("claude-cli"), Warning, Router, "略過 claude-cli:冷卻中(coding)", Some(1041)),
        (LogEvent::NoCandidate { route: s("coding") }, Error, Router, "沒有可用的候選成員(coding)", None),
        (
            LogEvent::UpstreamFailed { member: s("m"), kind: UpstreamFailure::RateLimited, http_status: Some(429), ledger_id: Some(5) },
            Error,
            Router,
            "m 上游錯誤:請求過於頻繁(HTTP 429)",
            Some(5),
        ),
        (
            LogEvent::CoolingStarted { member: s("m"), kind: UpstreamFailure::QuotaExhausted, until_ms: Some(TS), ledger_id: None },
            Warning,
            Router,
            "m 進入冷卻:額度用完",
            None,
        ),
        (cli(Some(0), false), Info, Cli, "codex 子行程結束碼 0,耗時 120.0 秒", Some(7)),
        (cli(Some(1), false), Warning, Cli, "codex 子行程結束碼 1,耗時 120.0 秒", Some(7)),
        (cli(None, false), Warning, Cli, "codex 子行程異常結束,耗時 120.0 秒", Some(7)),
        (cli(None, true), Error, Cli, "codex 子行程逾時 120.0 秒,已終止", Some(7)),
        (LogEvent::McpSessionOpened { group: s("coding"), client: Some(s("Claude Code")) }, Info, Mcp, "session 開啟:coding(Claude Code)", None),
        (LogEvent::McpSessionOpened { group: s("coding"), client: None }, Info, Mcp, "session 開啟:coding", None),
        (LogEvent::McpSessionClosed { group: s("coding") }, Info, Mcp, "session 關閉:coding", None),
        (
            LogEvent::ConfigImported { mode: ImportMode::Merge, added: 1, updated: 2, removed: 0 },
            Info,
            Config,
            "匯入設定(merge):新增 1、更新 2、刪除 0",
            None,
        ),
        (LogEvent::TokenRotated, Warning, Config, "存取 token 已重新產生", None),
    ];
    for (e, level, component, message, ledger_id) in cases {
        let got = parse_line(line(&e).trim_end()).unwrap_or_else(|| panic!("解析失敗:{e:?}"));
        assert_eq!((got.level, got.component, got.message.as_str(), got.ledger_id), (level, component, message, ledger_id), "{e:?}");
        assert_eq!(got.ts_ms, TS);
        assert_eq!(got.event, e.code());
    }
}

#[test]
fn all_skip_reasons_have_distinct_text() {
    let texts: std::collections::BTreeSet<&str> = SkipReason::ALL.iter().map(|r| r.text()).collect();
    assert_eq!((SkipReason::ALL.len(), texts.len()), (12, 12), "spec 4.5.3 的 12 種原因");
}

#[test]
fn parse_tolerates_unknown_fields_and_rejects_bad_lines() {
    let ok = r#"{"v":1,"ts":"2026-12-02T04:41:07.912Z","level":"error","component":"cli","event":"future","message":"x","extra":{"a":1}}"#;
    assert_eq!(
        parse_line(ok),
        Some(LogEntry {
            ts_ms: TS,
            level: Level::Error,
            component: Component::Cli,
            event: "future".into(),
            message: "x".into(),
            until_ms: None,
            ledger_id: None,
        })
    );
    for bad in [
        "",
        "not json",
        "[]",
        &ok.replace("\"error\"", "\"fatal\""),
        &ok.replace("\"cli\"", "\"disk\""),
        &ok.replace("2026-12-02T04:41:07.912Z", "yesterday"),
        &ok.replace("\"v\":1,", ""),
        &ok[..40],
    ] {
        assert_eq!(parse_line(bad), None, "{bad}");
    }
}

// ── T1:遮罩 ─────────────────────────────────────────────

#[test]
fn redact_rules() {
    let m = MASK;
    for (text, secrets, want) in [
        ("key sk-test-0000 end", &[][..], format!("key {m} end")),
        ("task-1234", &[], "task-1234".into()),
        ("sk-abc", &[], "sk-abc".into()),
        (r"\nsk-abcd %3Dsk-abcd \u0041sk-abcd", &[], format!(r"\n{m} %3D{m} \u0041{m}")),
        ("Authorization: BEARER  tok\"x", &[], format!("Authorization: BEARER  {m}\"x")),
        ("bearer:tok forbearer tok", &[], format!("bearer:{m} forbearer tok")),
        ("a hunter2 b hunter22", &["hunter2", "hunter22"], format!("a {m} b {m}")),
        ("x abc", &["abc", ""], "x abc".into()),
        ("got pass-word", &[" pass-word "], format!("got {m}")),
        ("沒有秘密", &[], "沒有秘密".into()),
    ] {
        let (got, hit) = redact(text, secrets);
        assert_eq!(got, want, "{text}");
        assert_eq!(hit, want != text, "{text}");
        assert_eq!(redact(&got, secrets), (got.clone(), false), "冪等:{text}");
    }
}

#[test]
fn secrets_in_names_never_reach_the_line() {
    let long = "Q".repeat(200);
    for (name, secrets) in [
        ("sk-test-0000".to_owned(), vec![]),
        ("s\u{0}k-test-0000".to_owned(), vec![]),
        ("my-custom-secret".to_owned(), vec!["my-custom-secret"]),
        (format!("m-{long}"), vec![long.as_str()]),
        ("Bearer tok-PLAINTEXT".to_owned(), vec![]),
    ] {
        let out = encode(TS, &skipped(&name), &secrets);
        for leak in ["test-0000", "custom-secret", "QQQQ", "PLAINTEXT"] {
            assert!(!out.contains(leak), "{name} → {out}");
        }
        assert!(out.contains(MASK), "{out}");
    }
}

#[test]
fn names_are_single_line_and_bounded() {
    let e = parse_line(line(&skipped(&format!("a\r\nb\u{1b}[31m\u{202e}\u{2028}{}", "長".repeat(500)))).trim_end()).unwrap();
    assert!(e.message.starts_with("略過 ab[31m長長"), "{}", e.message);
    assert!(!e.message.chars().any(char::is_control));
    assert_eq!(e.message.chars().filter(|c| *c == '長').count(), 128 - "ab[31m".len());
    assert_eq!(line(&skipped("a\nb")).matches('\n').count(), 1);
}

#[test]
#[ignore = "由 tests/parity/test_cross_logs.py 以環境變數驅動"]
fn cross_redact_matches_python() {
    let path = std::env::var_os("SPILLWAY_CROSS_CASES").expect("SPILLWAY_CROSS_CASES");
    let cases: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let cases = cases.as_array().unwrap();
    assert!(!cases.is_empty());
    for c in cases {
        let secrets: Vec<&str> = c["secrets"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
        let (text, hit) = redact(c["text"].as_str().unwrap(), &secrets);
        assert_eq!((text.as_str(), hit), (c["want"].as_str().unwrap(), c["hit"].as_bool().unwrap()));
    }
}

// ── T2:寫入、輪替、保存 ───────────────────────────────────

const DAY: i64 = 86_400_000;

struct Tmp(PathBuf);
impl Tmp {
    fn new(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("spillway-logs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn names(data_dir: &Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(logs_dir(data_dir)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

/// 可撥動時鐘的寫入端。
fn writer(data_dir: &Path, policy: LogPolicy) -> (LogWriter, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(TS));
    let n = now.clone();
    (LogWriter::open_with_clock(data_dir, policy, Box::new(move || n.load(Ordering::SeqCst))).unwrap(), now)
}

fn closed(i: usize) -> LogEvent {
    LogEvent::McpSessionClosed { group: format!("g{i}") }
}

fn read_entries(data_dir: &Path) -> Vec<LogEntry> {
    names(data_dir)
        .iter()
        .flat_map(|n| std::fs::read_to_string(logs_dir(data_dir).join(n)).unwrap().lines().map(str::to_owned).collect::<Vec<_>>())
        .filter_map(|l| parse_line(&l))
        .collect()
}

#[test]
fn default_policy_is_14_days_10_mb() {
    assert_eq!(LogPolicy::default(), LogPolicy { retention_days: 14, max_file_bytes: 10 * 1024 * 1024 });
}

#[test]
fn files_roll_over_by_utc_day_and_size_without_renaming() {
    let d = Tmp::new("roll");
    let size = encode(TS, &closed(0), &[]).len() as u64;
    let (w, now) = writer(&d.0, LogPolicy { retention_days: 14, max_file_bytes: size * 2 });
    for i in 0..5 {
        w.write(&closed(i), &[]).unwrap();
    }
    assert_eq!(names(&d.0), ["spillway-20261202-001.jsonl", "spillway-20261202-002.jsonl", "spillway-20261202-003.jsonl"]);
    for n in names(&d.0) {
        assert!(std::fs::metadata(logs_dir(&d.0).join(n)).unwrap().len() <= size * 2);
    }
    now.fetch_add(DAY, Ordering::SeqCst);
    w.write(&closed(5), &[]).unwrap();
    assert_eq!(names(&d.0).last().unwrap(), "spillway-20261203-001.jsonl");
    let got: Vec<String> = read_entries(&d.0).into_iter().map(|e| e.message).collect();
    assert_eq!(got, (0..6).map(|i| format!("session 關閉:g{i}")).collect::<Vec<_>>());
}

#[test]
fn clock_going_back_keeps_file_order() {
    let d = Tmp::new("back");
    let (w, now) = writer(&d.0, LogPolicy::default());
    w.write(&closed(0), &[]).unwrap();
    now.fetch_sub(3 * DAY, Ordering::SeqCst);
    w.write(&closed(1), &[]).unwrap();
    assert_eq!(names(&d.0), ["spillway-20261202-001.jsonl"]);
}

#[test]
fn reopening_continues_the_file_and_repairs_a_half_line() {
    let d = Tmp::new("repair");
    writer(&d.0, LogPolicy::default()).0.write(&closed(0), &[]).unwrap();
    let f = logs_dir(&d.0).join("spillway-20261202-001.jsonl");
    let mut half = std::fs::read(&f).unwrap();
    half.extend_from_slice(b"{\"v\":1,\"ts\":\"2026");
    std::fs::write(&f, half).unwrap();
    writer(&d.0, LogPolicy::default()).0.write(&closed(1), &[]).unwrap();
    assert_eq!(names(&d.0).len(), 1);
    assert_eq!(read_entries(&d.0).len(), 2, "半行之後的事件仍可讀");
}

#[test]
fn policy_change_applies_to_next_write() {
    let d = Tmp::new("policy");
    let (w, _) = writer(&d.0, LogPolicy::default());
    w.write(&closed(0), &[]).unwrap();
    w.set_policy(LogPolicy { retention_days: 14, max_file_bytes: 1 });
    w.write(&closed(1), &[]).unwrap();
    assert_eq!(names(&d.0).len(), 2);
}

#[test]
fn concurrent_writes_do_not_interleave() {
    let d = Tmp::new("threads");
    let (w, _) = writer(&d.0, LogPolicy { retention_days: 14, max_file_bytes: 20_000 });
    std::thread::scope(|s| {
        for t in 0..8 {
            let w = &w;
            s.spawn(move || (0..1000).for_each(|i| w.write(&closed(t * 1000 + i), &[]).unwrap()));
        }
    });
    let got: std::collections::BTreeSet<String> = read_entries(&d.0).into_iter().map(|e| e.message).collect();
    assert_eq!(got.len(), 8000);
    let lines: usize = names(&d.0).iter().map(|n| std::fs::read_to_string(logs_dir(&d.0).join(n)).unwrap().lines().count()).sum();
    assert_eq!(lines, 8000, "沒有無法解析的行");
}

#[test]
fn prune_deletes_only_expired_log_files() {
    let d = Tmp::new("prune");
    let (w, _) = writer(&d.0, LogPolicy { retention_days: 14, max_file_bytes: 1 << 20 });
    w.write(&closed(0), &[]).unwrap();
    let dir = logs_dir(&d.0);
    // 今天 12-02:11-18 是第 14 天,保留;11-17 過期
    for n in [
        "spillway-20261118-001.jsonl",
        "spillway-20261117-001.jsonl",
        "spillway-20261117-1000.jsonl",
        "spillway-20200101-001.jsonl.bak",
        "spillway-20200101-1.jsonl",
        "spillway-20201301-001.jsonl",
        "spillway-20200101-0001.jsonl",
        "notes.txt",
    ] {
        std::fs::write(dir.join(n), "x").unwrap();
    }
    std::fs::create_dir(dir.join("spillway-20200102-001.jsonl")).unwrap();
    let outside = d.0.join("keep.txt");
    std::fs::write(&outside, "keep").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, dir.join("spillway-20200103-001.jsonl")).unwrap();
    assert_eq!(w.prune().unwrap(), 2);
    let left = names(&d.0);
    assert!(!left.iter().any(|n| n.starts_with("spillway-20261117")), "{left:?}");
    assert_eq!(left.len(), 8 + 2 - 2 + usize::from(cfg!(unix)), "{left:?}");
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "keep");
    w.set_policy(LogPolicy { retention_days: 0, max_file_bytes: 1 << 20 });
    w.prune().unwrap();
    assert!(names(&d.0).contains(&"spillway-20261202-001.jsonl".to_owned()), "0 天視為 1 天:當日的檔案不刪");
}

//! CHG-20261207-06:`store::logs`(日誌檔格式、遮罩、寫入、輪替、保存、讀取)。一律用暫存目錄,不碰真實資料目錄。

use spillway_core::store::logs::{
    Component, Counts, GatewayFailure, ImportMode, Level, LocalClock, LogEntry, LogEvent, LogFilter, LogPolicy, LogWriter, MASK, SkipReason,
    UpstreamFailure, Weight, count_by_ledger_id, count_ledger_ids, count_since, encode, export, logs_dir, parse_line, read_latest, read_since, redact,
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
    // 天數大到算出西元前的日期時,不得把現有檔案當成過期
    w.set_policy(LogPolicy { retention_days: 2_000_000, max_file_bytes: 1 << 20 });
    assert_eq!(w.prune().unwrap(), 0);
    w.set_policy(LogPolicy { retention_days: 0, max_file_bytes: 1 << 20 });
    w.prune().unwrap();
    assert!(names(&d.0).contains(&"spillway-20261202-001.jsonl".to_owned()), "0 天視為 1 天:當日的檔案不刪");
}

// ── T3:讀取、增量、計數、匯出 ─────────────────────────────

fn never() -> bool {
    false
}

fn all(data_dir: &Path, filter: &LogFilter) -> Vec<String> {
    read_latest(data_dir, filter, usize::MAX, &never).unwrap().entries.into_iter().map(|e| e.message).collect()
}

fn cli(member: &str, code: i32, ledger_id: i64) -> LogEvent {
    LogEvent::CliExited { member: member.into(), exit_code: Some(code), duration_ms: 1500, timed_out: code == 9, ledger_id: Some(ledger_id) }
}

#[test]
fn missing_directory_reads_as_empty() {
    let d = Tmp::new("none");
    let p = read_latest(&d.0, &LogFilter::default(), 10, &never).unwrap();
    assert!(p.entries.is_empty() && !p.more && p.unreadable == 0);
    assert_eq!(count_by_ledger_id(&d.0, 1).unwrap(), 0);
    assert!(!logs_dir(&d.0).exists(), "讀取不建立目錄");
    // 空的游標之後出現檔案:從頭讀
    let (w, _) = writer(&d.0, LogPolicy::default());
    w.write(&closed(0), &[]).unwrap();
    assert_eq!(read_since(&d.0, &p.cursor).unwrap().unwrap().entries.len(), 1);
}

#[test]
fn filters_combine_and_newest_comes_first() {
    let d = Tmp::new("filter");
    let (w, _) = writer(&d.0, LogPolicy::default());
    for e in [cli("Alpha", 0, 1), cli("alpha", 1, 2), cli("beta", 9, 2), closed(1), LogEvent::TokenRotated] {
        w.write(&e, &[]).unwrap();
    }
    let f = LogFilter::default();
    let n = |f: &LogFilter| all(&d.0, f).len();
    assert_eq!(all(&d.0, &f)[0], "存取 token 已重新產生");
    assert_eq!((n(&f), n(&LogFilter { min_level: Level::Warning, ..f.clone() }), n(&LogFilter { min_level: Level::Error, ..f.clone() })), (5, 3, 1));
    for (c, want) in [
        (Component::Cli, 3),
        (Component::Mcp, 1),
        (Component::Config, 1),
        (Component::Gateway, 0),
        (Component::Router, 0),
        (Component::Database, 0),
    ] {
        assert_eq!(n(&LogFilter { component: Some(c), ..f.clone() }), want, "{c:?}");
    }
    assert_eq!(n(&LogFilter { text: " ALPHA ".into(), ..f.clone() }), 2, "不分大小寫、去頭尾空白");
    assert_eq!(n(&LogFilter { ledger_id: Some(2), ..f.clone() }), 2);
    assert_eq!(n(&LogFilter { ledger_id: Some(2), text: "alpha".into(), min_level: Level::Warning, component: Some(Component::Cli) }), 1);
    assert_eq!(count_by_ledger_id(&d.0, 2).unwrap(), 2);
    assert_eq!(count_by_ledger_id(&d.0, 20).unwrap(), 0, "#2 不等於 #20");
}

#[test]
fn limit_spans_files_and_reports_more() {
    let d = Tmp::new("limit");
    let (w, _) = writer(&d.0, LogPolicy { retention_days: 14, max_file_bytes: 2000 });
    (0..100).for_each(|i| w.write(&closed(i), &[]).unwrap());
    assert!(names(&d.0).len() > 5);
    let p = read_latest(&d.0, &LogFilter::default(), 60, &never).unwrap();
    assert!(p.more);
    let got: Vec<String> = p.entries.into_iter().map(|e| e.message).collect();
    assert_eq!(got, (40..100).rev().map(|i| format!("session 關閉:g{i}")).collect::<Vec<_>>());
    assert!(!read_latest(&d.0, &LogFilter::default(), 100, &never).unwrap().more, "剛好等於上限");
}

#[test]
fn reverse_reading_handles_block_edges_long_lines_and_garbage() {
    let d = Tmp::new("blocks");
    let (w, _) = writer(&d.0, LogPolicy::default());
    // 約 600 KB,多位元組文字跨過 64 KB 的分塊邊界
    let name = "界".repeat(120);
    (0..1000).for_each(|i| w.write(&LogEvent::McpSessionClosed { group: format!("{i}{name}") }, &[]).unwrap());
    let f = logs_dir(&d.0).join("spillway-20261202-001.jsonl");
    let mut bytes = std::fs::read(&f).unwrap();
    let mut head = b"garbage\n\xff\xfe\n".to_vec();
    head.extend(encode(TS, &closed(1), &[]).into_bytes());
    head.extend(std::iter::repeat_n(b'x', 300_000));
    head.push(b'\n');
    head.append(&mut bytes);
    head.extend_from_slice(b"{\"v\":1,\"half");
    std::fs::write(&f, head).unwrap();
    let p = read_latest(&d.0, &LogFilter::default(), usize::MAX, &never).unwrap();
    assert_eq!(p.entries.len(), 1001);
    assert_eq!(p.unreadable, 3, "兩行垃圾與一行過長;最後的半行不算");
    for (i, e) in p.entries[..1000].iter().enumerate() {
        assert!(e.message.starts_with(&format!("session 關閉:{}界", 999 - i)), "{i}");
    }
}

#[test]
fn incremental_reads_equal_a_full_read() {
    let d = Tmp::new("since");
    let (w, now) = writer(&d.0, LogPolicy { retention_days: 14, max_file_bytes: 700 });
    let f = LogFilter::default();
    w.write(&closed(0), &[]).unwrap();
    let p = read_latest(&d.0, &f, usize::MAX, &never).unwrap();
    let (mut cursor, mut got) = (p.cursor, p.entries);
    let same = read_since(&d.0, &cursor).unwrap().unwrap();
    assert!(same.entries.is_empty(), "沒有新事件");
    for round in 0..4 {
        (1..6).for_each(|i| w.write(&closed(round * 10 + i), &[]).unwrap());
        if round == 2 {
            now.fetch_add(DAY, Ordering::SeqCst);
        }
        // 寫入端仍開著檔案(Windows 的目錄列舉大小會落後)
        let mut p = read_since(&d.0, &cursor).unwrap().unwrap();
        assert_eq!(p.entries.len(), 5, "第 {round} 輪");
        p.entries.append(&mut got);
        (cursor, got) = (p.cursor, p.entries);
    }
    assert_eq!(got, read_latest(&d.0, &f, usize::MAX, &never).unwrap().entries);
}

#[test]
fn half_line_is_read_once_completed() {
    let d = Tmp::new("half");
    let (w, _) = writer(&d.0, LogPolicy::default());
    w.write(&closed(0), &[]).unwrap();
    let cursor = read_latest(&d.0, &LogFilter::default(), 9, &never).unwrap().cursor;
    let f = logs_dir(&d.0).join("spillway-20261202-001.jsonl");
    let line = encode(TS, &closed(1), &[]);
    let append = |s: &str| {
        let mut b = std::fs::read(&f).unwrap();
        b.extend_from_slice(s.as_bytes());
        std::fs::write(&f, b).unwrap();
    };
    append(&line[..30]);
    let p = read_since(&d.0, &cursor).unwrap().unwrap();
    assert_eq!((p.entries.len(), p.unreadable), (0, 0));
    append(&line[30..]);
    assert_eq!(read_since(&d.0, &p.cursor).unwrap().unwrap().entries.len(), 1);
}

#[test]
fn cursor_is_rejected_when_its_file_is_gone_shorter_or_far_behind() {
    let d = Tmp::new("stale");
    let (w, _) = writer(&d.0, LogPolicy::default());
    w.write(&closed(0), &[]).unwrap();
    let start = read_latest(&d.0, &LogFilter::default(), 9, &never).unwrap().cursor;
    (0..20_000).for_each(|i| w.write(&closed(i), &[]).unwrap());
    assert!(read_since(&d.0, &start).unwrap().is_none(), "落後超過 1 MB:重讀");
    let end = read_latest(&d.0, &LogFilter::default(), 9, &never).unwrap().cursor;
    drop(w);
    let f = logs_dir(&d.0).join("spillway-20261202-001.jsonl");
    std::fs::write(&f, encode(TS, &closed(7), &[])).unwrap();
    assert!(read_since(&d.0, &end).unwrap().is_none(), "變短");
    std::fs::remove_file(&f).unwrap();
    assert!(read_since(&d.0, &end).unwrap().is_none(), "消失");
}

#[test]
fn reading_can_be_cancelled() {
    let d = Tmp::new("cancel");
    let (w, _) = writer(&d.0, LogPolicy::default());
    w.write(&closed(0), &[]).unwrap();
    let e = read_latest(&d.0, &LogFilter::default(), 9, &|| true).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::Interrupted);
}

#[test]
fn counts_cover_the_period_up_to_the_cursor() {
    let d = Tmp::new("counts");
    let (w, now) = writer(&d.0, LogPolicy { retention_days: 14, max_file_bytes: 500 });
    w.write(&cli("old", 9, 1), &[]).unwrap();
    now.fetch_add(DAY, Ordering::SeqCst);
    for e in [cli("a", 0, 1), cli("a", 1, 1), cli("a", 9, 1), cli("b", 1, 1)] {
        w.write(&e, &[]).unwrap();
    }
    let cursor = read_latest(&d.0, &LogFilter::default(), 9, &never).unwrap().cursor;
    w.write(&cli("later", 9, 1), &[]).unwrap();
    assert_eq!(count_since(&d.0, TS + DAY, &cursor, &never).unwrap(), Counts { total: 4, warning: 2, error: 1 });
    assert_eq!(count_since(&d.0, 0, &cursor, &never).unwrap().total, 5);
}

#[test]
fn export_writes_every_match_oldest_first() {
    let d = Tmp::new("export");
    let (w, _) = writer(&d.0, LogPolicy { retention_days: 14, max_file_bytes: 5000 });
    (0..3000).for_each(|i| w.write(&if i % 2 == 0 { closed(i) } else { cli("sk-test-0000", 1, i as i64) }, &[]).unwrap());
    let dest = d.0.join("out.jsonl");
    std::fs::write(&dest, "舊內容").unwrap();
    let f = LogFilter { min_level: Level::Warning, ..LogFilter::default() };
    assert_eq!(export(&d.0, &f, &dest).unwrap(), 1500);
    let text = std::fs::read_to_string(&dest).unwrap();
    let ids: Vec<i64> = text.lines().map(|l| parse_line(l).unwrap().ledger_id.unwrap()).collect();
    assert_eq!(ids, (0..3000).filter(|i| i % 2 == 1).collect::<Vec<_>>());
    assert!(!text.contains("test-0000"));
    let left: Vec<_> = std::fs::read_dir(&d.0).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left.len(), 2, "沒有殘留暫存檔:{left:?}");
    assert!(export(&d.0, &f, &d.0.join("no-dir").join("x")).is_err());
}

/// 三種秘密經寫入端進檔,再匯出:日誌檔與匯出檔都找不到。
#[test]
fn written_and_exported_files_hold_no_secret() {
    let d = Tmp::new("secrets");
    let (w, _) = writer(&d.0, LogPolicy::default());
    let custom = "my-custom-credential-value";
    let secrets = ["sk-test-0000", "abcdef123456", custom];
    for name in ["sk-test-0000".to_owned(), "Bearer abcdef123456".to_owned(), format!("m-{custom}")] {
        w.write(&skipped(&name), &[custom]).unwrap();
        w.write(&LogEvent::McpSessionClosed { group: name }, &[custom]).unwrap();
    }
    let out = d.0.join("out.jsonl");
    assert_eq!(export(&d.0, &LogFilter::default(), &out).unwrap(), 6);
    let files: Vec<PathBuf> = names(&d.0).iter().map(|n| logs_dir(&d.0).join(n)).chain([out]).collect();
    assert_eq!(files.len(), 2);
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        assert_eq!(text.lines().filter(|l| l.contains(MASK)).count(), 6, "{text}");
        secrets.iter().for_each(|s| assert!(!text.contains(s), "{f:?} 含 {s}"));
    }
}

#[test]
fn export_never_touches_log_files_or_neighbours() {
    let d = Tmp::new("export-safe");
    let (w, _) = writer(&d.0, LogPolicy::default());
    w.write(&closed(1), &[]).unwrap();
    let log = std::fs::read_dir(logs_dir(&d.0)).unwrap().next().unwrap().unwrap().path();
    let before = std::fs::read(&log).unwrap();
    let sub = logs_dir(&d.0).join("sub");
    std::fs::create_dir(&sub).unwrap();
    for dest in [log.clone(), logs_dir(&d.0).join("new.jsonl"), logs_dir(&d.0).join("..").join("logs").join("x"), sub.join("x.jsonl")] {
        assert_eq!(export(&d.0, &LogFilter::default(), &dest).unwrap_err().kind(), std::io::ErrorKind::InvalidInput, "{dest:?}");
    }
    assert_eq!(std::fs::read(&log).unwrap(), before);
    assert_eq!(std::fs::read_dir(&sub).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(logs_dir(&d.0)).unwrap().count(), 2);
    // 名稱以 logs 開頭的其他資料夾可以存
    std::fs::create_dir(d.0.join("logs-backup")).unwrap();
    assert_eq!(export(&d.0, &LogFilter::default(), &d.0.join("logs-backup").join("x.jsonl")).unwrap(), 1);
    // 使用者自己的同名 .tmp 不動
    std::fs::write(d.0.join("out.jsonl.tmp"), "使用者的檔案").unwrap();
    assert_eq!(export(&d.0, &LogFilter::default(), &d.0.join("out.jsonl")).unwrap(), 1);
    assert_eq!(std::fs::read_to_string(d.0.join("out.jsonl.tmp")).unwrap(), "使用者的檔案");
}

#[test]
fn local_clock_converts_both_ways() {
    let c = LocalClock::new().unwrap();
    let text = c.text(TS).unwrap();
    assert_eq!(text.len(), "2026-12-02 12:41:07.912".len(), "{text}");
    assert!(text.ends_with(":07.912"), "{text}");
    let start = c.day_start(TS).unwrap();
    assert!(start <= TS && TS - start < DAY + 3_600_000);
    let st = c.text(start).unwrap();
    assert_eq!((&st[..10], &st[10..]), (&text[..10], " 00:00:00.000"));
    let before = c.text(start - 1).unwrap();
    assert!(before.ends_with(" 23:59:59.999") && before[..10] != text[..10], "{before}");
}

/// 一次算出所有帳本列的事件數(CHG-20261207-04):與逐列的 `count_by_ledger_id` 相同,位置與 `read_latest` 相同,
/// 之後用 `read_since` 補上的部分不重複也不遺漏。
#[test]
fn counting_all_ledger_ids_matches_per_id_counts_and_read_latest() {
    use std::io::Write;
    let d = Tmp::new("count-ids");
    let never = || false;
    assert_eq!(count_ledger_ids(&d.0, &never).unwrap(), (Default::default(), read_latest(&d.0, &LogFilter::default(), 1, &never).unwrap().cursor));
    let (w, now) = writer(&d.0, LogPolicy { retention_days: 14, max_file_bytes: 600 });
    for i in 0..40i64 {
        let e = if i % 5 == 0 { closed(i as usize) } else { cli("m", 0, i % 4 + 1) };
        w.write(&e, &[]).unwrap();
        if i == 20 {
            now.fetch_add(86_400_000, Ordering::SeqCst);
        }
    }
    // 無法解讀、過長、結尾沒有換行的行都不算
    let newest = names(&d.0).pop().unwrap();
    let mut f = std::fs::OpenOptions::new().append(true).open(logs_dir(&d.0).join(&newest)).unwrap();
    let long = line(&cli("m", 0, 1)).replace("\"message\":\"", &format!("\"message\":\"{}", "x".repeat(70_000)));
    write!(f, "garbage\n{long}{}", line(&cli("m", 0, 2)).trim_end()).unwrap();
    drop(f);
    assert!(names(&d.0).len() > 2, "跨日與依大小輪替");
    let (counts, cursor) = count_ledger_ids(&d.0, &never).unwrap();
    for id in 1..=5 {
        assert_eq!(counts.get(&id).copied().unwrap_or(0), count_by_ledger_id(&d.0, id).unwrap(), "id {id}");
    }
    assert_eq!(counts.values().sum::<usize>(), 32);
    assert_eq!(cursor, read_latest(&d.0, &LogFilter::default(), 1, &never).unwrap().cursor);
    // 補完半行再寫一筆:read_since 從這個位置剛好讀到這兩筆
    let mut f = std::fs::OpenOptions::new().append(true).open(logs_dir(&d.0).join(&newest)).unwrap();
    writeln!(f).unwrap();
    drop(f);
    w.write(&cli("m", 0, 3), &[]).unwrap();
    let ids: Vec<_> = read_since(&d.0, &cursor).unwrap().unwrap().entries.iter().map(|e| e.ledger_id).collect();
    assert_eq!(ids, [Some(3), Some(2)]);
    // 取消
    assert_eq!(count_ledger_ids(&d.0, &|| true).unwrap_err().kind(), std::io::ErrorKind::Interrupted);
}

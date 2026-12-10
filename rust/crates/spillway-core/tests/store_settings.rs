//! CHG-20261207-05 T1–T3:`store::settings`。暫存目錄,不碰真實資料目錄。
//! `cross_*` 由 `tests/parity/test_cross_settings.py` 以環境變數驅動。

use spillway_core::rusqlite::{Connection, OptionalExtension, params};
use spillway_core::store::settings::{self, ConfigError, ContextSettings, ExportError, Node, SettingsError};
use spillway_core::{db, token};
use time::OffsetDateTime;
use time::macros::format_description;

struct Tmp(std::path::PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// 連線在前、目錄在後:解構時先關連線再刪目錄(Windows 不能刪開啟中的檔案)。
fn fresh(tag: &str) -> (Connection, Tmp) {
    let d = std::env::temp_dir().join(format!("spillway-settings-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let conn = db::open(&d.join(db::DB_FILENAME)).unwrap();
    (conn, Tmp(d))
}

fn stored(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional().unwrap()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

fn member(conn: &Connection, id: &str, kind: &str) {
    conn.execute(
        "INSERT INTO deployments (id, model_name, kind, provider, model) VALUES (?1, 'm', ?2, 'p', 'x')",
        params![id, kind],
    )
    .unwrap();
}

// ---------------------------------------------------------------- context 設定

#[test]
fn context_defaults_are_returned_without_writing() {
    let (conn, _d) = fresh("ctx-default");
    let got = settings::context(&conn).unwrap();
    assert_eq!(got, ContextSettings { record_default: true, retention_days: 7, max_bytes: 262_144 });
    assert_eq!(count(&conn, "settings"), 0);
}

#[test]
fn saved_context_uses_the_python_text_format() {
    let (conn, _d) = fresh("ctx-save");
    let want = ContextSettings { record_default: false, retention_days: 0, max_bytes: 1024 };
    settings::save_context(&conn, &want).unwrap();
    assert_eq!(stored(&conn, "record_context_default").as_deref(), Some("0"));
    assert_eq!(stored(&conn, "context_retention_days").as_deref(), Some("0"));
    assert_eq!(stored(&conn, "context_max_bytes").as_deref(), Some("1024"));
    assert_eq!(settings::context(&conn).unwrap(), want);

    settings::save_context(&conn, &ContextSettings { record_default: true, retention_days: 36_500, ..want }).unwrap();
    assert_eq!(stored(&conn, "record_context_default").as_deref(), Some("1"));
    assert_eq!(stored(&conn, "context_retention_days").as_deref(), Some("36500"));
}

#[test]
fn out_of_range_context_is_rejected_and_nothing_is_written() {
    let (conn, _d) = fresh("ctx-range");
    let ok = ContextSettings { record_default: true, retention_days: 7, max_bytes: 262_144 };
    for (bad, field) in [
        (ContextSettings { retention_days: -1, ..ok }, "context_retention_days"),
        (ContextSettings { retention_days: 36_501, ..ok }, "context_retention_days"),
        (ContextSettings { max_bytes: 1023, ..ok }, "context_max_bytes"),
    ] {
        match settings::save_context(&conn, &bad) {
            Err(SettingsError::Invalid { field: f, .. }) => assert_eq!(f, field),
            other => panic!("{bad:?} → {other:?}"),
        }
    }
    assert_eq!(count(&conn, "settings"), 0);
}

#[test]
fn unreadable_context_value_is_an_error_not_a_default() {
    let (conn, _d) = fresh("ctx-bad");
    conn.execute("INSERT INTO settings VALUES ('context_retention_days', 'abc')", []).unwrap();
    assert!(settings::context(&conn).is_err());
}

// ---------------------------------------------------------------- 總覽

#[test]
fn overview_counts_match_the_spec() {
    let (conn, _d) = fresh("overview");
    let o = settings::overview(&conn).unwrap();
    assert!(o.first_run && !o.token_issued);
    assert_eq!((o.deployments, o.groups, o.routes, o.ledger_ok, o.payload_count, o.payload_bytes), (0, 0, 0, 0, 0, 0));

    member(&conn, "a", "api");
    conn.execute_batch(
        "INSERT INTO groups VALUES ('g', '{}');
         INSERT INTO routes (name, target) VALUES ('r1', '{}'), ('r2', '{}');
         INSERT INTO usage_ledger (id, ts, status) VALUES (1, '2026-12-07T00:00:00Z', 'ok'), (2, '2026-12-07T00:00:00Z', 'error');
         INSERT INTO usage_payloads (ledger_id, ts, request_json, bytes) VALUES
           (1, '2026-12-07T00:00:00Z', '[]', 30), (2, '2026-12-07T00:00:00Z', '[]', 12);",
    )
    .unwrap();
    drop(token::rotate_access_token(&conn).unwrap());
    let o = settings::overview(&conn).unwrap();
    assert!(!o.first_run && o.token_issued);
    assert_eq!((o.deployments, o.groups, o.routes, o.ledger_ok, o.payload_count, o.payload_bytes), (1, 1, 2, 1, 2, 42));
}

// ---------------------------------------------------------------- 今日花費、清除冷卻

fn iso(t: OffsetDateTime) -> String {
    t.format(format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z")).unwrap()
}

#[test]
fn spend_today_counts_only_current_api_members_since_local_midnight() {
    let (conn, _d) = fresh("spend");
    member(&conn, "api-1", "api");
    member(&conn, "cli-1", "cli");
    let now = OffsetDateTime::now_utc();
    assert_eq!(settings::api_spend_today(&conn, now).unwrap(), 0.0);
    let midnight: String = conn
        .query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ', ?1, 'localtime', 'start of day', 'utc')", [iso(now)], |r| r.get(0))
        .unwrap();
    let before: String =
        conn.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ', ?1, '-1 second')", [&midnight], |r| r.get(0)).unwrap();
    for (ts, dep, cost) in [
        (&midnight, "api-1", Some(1.25)),
        (&iso(now), "api-1", Some(0.5)),
        (&iso(now), "api-1", None),
        (&before, "api-1", Some(100.0)),
        (&iso(now), "cli-1", Some(200.0)),
        (&iso(now), "deleted-member", Some(400.0)),
    ] {
        conn.execute(
            "INSERT INTO usage_ledger (ts, deployment_id, cost_usd, status) VALUES (?1, ?2, ?3, 'error')",
            params![ts, dep, cost],
        )
        .unwrap();
    }
    assert_eq!(settings::api_spend_today(&conn, now).unwrap(), 1.75);
}

#[test]
fn clearing_cooldowns_leaves_budgets_alone() {
    let (conn, _d) = fresh("cooldown");
    member(&conn, "a", "api");
    member(&conn, "b", "cli");
    conn.execute_batch(
        "INSERT INTO budgets (deployment_id, type, limit_amount) VALUES ('a', 'usd', 5);
         INSERT INTO cooldowns VALUES ('a', '2026-12-08T00:00:00Z', 'rate_limited'), ('b', '2026-12-08T00:00:00Z', 'quota_exhausted');",
    )
    .unwrap();
    assert_eq!(settings::clear_all_cooldowns(&conn).unwrap(), 2);
    assert_eq!((count(&conn, "cooldowns"), count(&conn, "budgets"), count(&conn, "deployments")), (0, 1, 2));
    assert_eq!(settings::clear_all_cooldowns(&conn).unwrap(), 0);
}

// ---------------------------------------------------------------- 匯出

const EMPTY: &str = "version: 1\nsettings: {}\ndeployments: []\ngroups: {}\nroutes: {}\n";

#[test]
fn empty_database_exports_every_top_level_key() {
    let (conn, _d) = fresh("export-empty");
    assert_eq!(settings::export(&conn).unwrap(), EMPTY);
    assert!(conn.is_autocommit());
}

/// 與 Python 版共用同一份黃金檔(欄位順序、省略規則、slot 重新編號)。
#[test]
fn export_matches_the_python_golden_file() {
    let (conn, _d) = fresh("export-golden");
    conn.execute_batch(
        r#"INSERT INTO settings VALUES ('record_context_default','0'),('context_retention_days','30'),('context_max_bytes','1048576'),
             ('access_token_sha256','deadbeef');
           INSERT INTO deployments (id, model_name, kind, provider, model, params, credential_ref, capabilities, enabled) VALUES
             ('qwen-local','qwen-coder','local','ollama','qwen3-coder:30b','{"api_base": "http://127.0.0.1:11434"}',NULL,'{"ctx": 32768, "efforts": []}',1),
             ('claude-sub','sonnet','cli','claude-cli','claude-sonnet-4-5','{"cwd": "/tmp/work", "extra_args": ["--verbose"], "nested": {"empty": {}}}',NULL,'{}',1),
             ('bare','bare','local','hosted_vllm','local-model','{}',NULL,'{}',1),
             ('api-b','gpt-4.1-mini','api','openai','gpt-4.1-mini','{}','keyring:spillway:api-b','{}',1),
             ('api-a','gpt-4o-mini','api','openai','gpt-4o-mini','{"api_base": "http://127.0.0.1:9/v1", "timeout": 30}','env:SPILLWAY_TEST_KEY',
              '{"ctx": 128000, "efforts": ["low", "medium", "high"], "tools": true, "vision": false}',0);
           INSERT INTO deployment_tags VALUES ('api-a','review'),('api-a','coding'),('api-b','coding'),('api-b','cheap'),
             ('claude-sub','coding'),('qwen-local','private-ok'),('qwen-local','coding');
           INSERT INTO budgets (deployment_id, type, limit_amount, window, reset_anchor) VALUES
             ('api-a','usd',30,'monthly',1),('api-b','credit_pool',100,'weekly',NULL),('claude-sub','none',NULL,'none',NULL);
           INSERT INTO cooldowns VALUES ('api-a','2026-12-08T00:00:00Z','rate_limited');
           INSERT INTO groups VALUES ('中文群組','{"all": [], "any": [], "none": []}'),('coding','{"all": ["coding"], "any": [], "none": []}'),
             ('mixed','{"all": ["coding"], "any": ["review", "cheap"], "none": ["private-ok"]}');
           INSERT INTO routes (name, target, mode, tags, record_context, budget_precheck) VALUES
             ('silent','{"tags": {"all": [], "any": [], "none": []}}','chat','[]',0,0),
             ('review','{"group": "coding"}','task','["daily", "alpha", "daily"]',1,1),
             ('quick','{"tags": {"all": ["coding"], "any": [], "none": ["review"]}}','chat','[]',NULL,0);
           INSERT INTO route_targets (route_name, deployment_id, slot, position, effort, weight) VALUES
             ('review','qwen-local',7,0,NULL,'low'),('review','api-b',3,1,'none','high'),('review','api-a',3,0,'medium','low'),
             ('review','claude-sub',1,0,'high','medium');"#,
    )
    .unwrap();
    let want = include_str!("../../../../tests/unit/data/config_golden.yaml").replace("\r\n", "\n");
    assert_eq!(settings::export(&conn).unwrap(), want);
}

/// 以 `params = {"v": <json>}` 匯出後取出 `v:` 起的文字。
fn exported_param(conn: &Connection, json: &str) -> String {
    conn.execute("DELETE FROM deployments", []).unwrap();
    conn.execute(
        "INSERT INTO deployments (id, model_name, kind, provider, model, params) VALUES ('a','m','api','p','x',?1)",
        [format!("{{\"v\": {json}}}")],
    )
    .unwrap();
    let text = settings::export(conn).unwrap();
    let from = text.find("      v:").unwrap() + 6;
    text[from..text.find("\ngroups:").unwrap()].to_owned()
}

#[test]
fn strings_are_quoted_exactly_when_python_does() {
    let (conn, _d) = fresh("export-quote");
    for (json, want) in [
        (r#""plain text""#, "v: plain text"),
        (r#""中文 é 😀""#, "v: 中文 é 😀"),
        (r#""true""#, "v: 'true'"),
        (r#""on""#, "v: 'on'"),
        (r#""null""#, "v: 'null'"),
        (r#""~""#, "v: '~'"),
        (r#""12""#, "v: '12'"),
        (r#""1:30""#, "v: '1:30'"),
        (r#""0x1F""#, "v: '0x1F'"),
        (r#""1.5""#, "v: '1.5'"),
        (r#""1e5""#, "v: 1e5"),
        (r#""2026-12-07""#, "v: '2026-12-07'"),
        (r#""2026-12-07T01:02:03Z""#, "v: '2026-12-07T01:02:03Z'"),
        (r#""<<""#, "v: '<<'"),
        (r#""=""#, "v: '='"),
        (r#""""#, "v: ''"),
        (r#"" a""#, "v: ' a'"),
        (r#""a ""#, "v: 'a '"),
        (r#""a: b""#, "v: 'a: b'"),
        (r#""a:b""#, "v: a:b"),
        (r#""a #b""#, "v: 'a #b'"),
        (r#""it's""#, "v: it's"),
        (r#""'q'""#, "v: '''q'''"),
        (r#""- a""#, "v: '- a'"),
        (r#""-a""#, "v: -a"),
        (r#""---""#, "v: '---'"),
        (r#""[x]""#, "v: '[x]'"),
        (r#""a\nb""#, "v: 'a\n\n        b'"),
        (r#""a\n b""#, "v: \"a\\n b\""),
        (r#""a\tb""#, "v: \"a\\tb\""),
        (r#""a\u0085b""#, "v: \"a\\Nb\""),
        (r#""a\u2028b""#, "v: \"a\\Lb\""),
        (r#""\ufeff""#, "v: \"\\uFEFF\""),
        (r#""\u0000\u0001\\\"""#, "v: \"\\0\\x01\\\\\\\"\""),
    ] {
        assert_eq!(exported_param(&conn, json), want, "{json}");
    }
}

#[test]
fn numbers_and_nested_values_follow_python_formatting() {
    let (conn, _d) = fresh("export-num");
    for (json, want) in [
        ("null", "v: null"),
        ("true", "v: true"),
        ("-7", "v: -7"),
        ("123456789012345678901234567890", "v: 123456789012345678901234567890"),
        ("1.0", "v: 1.0"),
        ("0.1", "v: 0.1"),
        ("-0.0", "v: -0.0"),
        ("0.0001", "v: 0.0001"),
        ("0.00001", "v: 1.0e-05"),
        ("1.5e-7", "v: 1.5e-07"),
        ("1e15", "v: 1000000000000000.0"),
        ("1e16", "v: 1.0e+16"),
        ("1.25e300", "v: 1.25e+300"),
        ("[]", "v: []"),
        ("{}", "v: {}"),
        ("[[1, 2], [], {\"k\": [3]}]", "v:\n        - - 1\n          - 2\n        - []\n        - k:\n            - 3"),
        ("{\"true\": 1, \"a b\": {\"\": 2}}", "v:\n        'true': 1\n        a b:\n          ? ''\n          : 2"),
    ] {
        assert_eq!(exported_param(&conn, json), want, "{json}");
    }
}

#[test]
fn suspected_secrets_block_the_export_and_only_locations_are_reported() {
    let (conn, _d) = fresh("export-secret");
    conn.execute_batch(
        r#"INSERT INTO deployments (id, model_name, kind, provider, model, params, capabilities) VALUES
             ('a','m','api','p','x','{"list": ["ok", "sk-abcd1234"], "nested": {"API-Key": "hunter2"}, "max_tokens": 5}', '{}'),
             ('b','m','api','p','x','{"h": "Bearer zzz-value"}', '{"sk-keyname99": 1}');"#,
    )
    .unwrap();
    let err = settings::export(&conn).unwrap_err();
    let ExportError::Secrets(hits) = &err else { panic!("應為 Secrets:{err:?}") };
    assert_eq!(
        hits,
        &[
            "deployments[a].params.list.1",
            "deployments[a].params.nested.API-Key",
            "deployments[b].params.h",
            "deployments[b].capabilities.<key>",
        ]
    );
    for leaked in ["abcd1234", "hunter2", "zzz-value", "keyname99"] {
        assert!(!format!("{err} {err:?}").contains(leaked));
    }
    assert!(conn.is_autocommit());
}

#[test]
fn unreadable_json_is_reported_by_location() {
    let (conn, _d) = fresh("export-corrupt");
    conn.execute("INSERT INTO groups VALUES ('g', 'not json')", []).unwrap();
    let err = settings::export(&conn).unwrap_err();
    assert!(matches!(&err, ExportError::Corrupt(at) if at == "groups[g].selector"), "{err:?}");
}

#[test]
fn export_filename_uses_utc() {
    let t = time::macros::datetime!(2026-12-07 01:02:03 +8);
    assert_eq!(settings::export_filename(t), "spillway-config-20261206T170203Z.yaml");
}

// ---------------------------------------------------------------- 嚴格 YAML 讀取

/// 型別明確的單行表示,供比對(浮點數以位元表示,字串以 UTF-8 十六進位表示)。Python 側有同樣的函式。
fn canon(n: &Node) -> String {
    let hex = |s: &str| s.bytes().map(|b| format!("{b:02x}")).collect::<String>();
    match n {
        Node::Null => "~".into(),
        Node::Bool(b) => format!("b{}", u8::from(*b)),
        Node::Int(i) => format!("i{i}"),
        Node::Float(f) if f.is_nan() => "fnan".into(),
        Node::Float(f) => format!("f{:016x}", f.to_bits()),
        Node::Str(s) => format!("s{}", hex(s)),
        Node::Seq(v) => format!("[{}]", v.iter().map(canon).collect::<Vec<_>>().join(",")),
        Node::Map(m) => {
            // Python 版經資料庫讀回,鍵已重新排序,所以不比對順序
            let mut items: Vec<String> = m.iter().map(|(k, v)| format!("{}={}", hex(k), canon(v))).collect();
            items.sort();
            format!("{{{}}}", items.join(","))
        }
    }
}

/// 在 `version: 1` 之後接上 `body`,取出 `v` 的值。
fn parsed(body: &str) -> Node {
    let text = format!("version: 1\n{body}");
    settings::parse(text.as_bytes()).unwrap_or_else(|e| panic!("{body:?}: {e}")).get("v").unwrap().clone()
}

fn rejected(text: &str) -> ConfigError {
    match settings::parse(text.as_bytes()) {
        Err(e) => e,
        Ok(n) => panic!("應拒絕:{text:?} → {n:?}"),
    }
}

#[test]
fn spec_example_is_accepted() {
    let spec = include_str!("../../../../docs/spec.md").replace("\r\n", "\n");
    let body = &spec[spec.find("### 3.2 範例").unwrap()..];
    let yaml = &body[body.find("```yaml\n").unwrap() + 8..];
    let doc = settings::parse(&yaml.as_bytes()[..yaml.find("\n```").unwrap() + 1]).unwrap();
    let Some(Node::Seq(deps)) = doc.get("deployments") else { panic!() };
    assert_eq!(deps.len(), 4);
    assert_eq!(deps[3].get("model"), Some(&Node::from("qwen3-coder:30b")));
    assert_eq!(deps[3].get("params").unwrap().get("api_base"), Some(&Node::from("http://127.0.0.1:11434")));
    let Some(Node::Seq(slots)) = doc.get("routes").unwrap().get("review").unwrap().get("targets") else { panic!() };
    let Node::Seq(second) = &slots[1] else { panic!() };
    assert_eq!(second[1].get("weight"), Some(&Node::from("high")));
}

#[test]
fn scalars_have_the_strict_types() {
    for (text, want) in [
        ("v: on", Node::from("on")),
        ("v: yes", Node::from("yes")),
        ("v: TRUE", Node::Bool(true)),
        ("v: fAlse", Node::Bool(false)),
        ("v: 2026-12-07", Node::from("2026-12-07")),
        ("v: <<", Node::from("<<")),
        ("v:", Node::Null),
        ("v: ~", Node::Null),
        ("v: 0x1F", Node::Int(31)),
        ("v: 010", Node::Int(8)),
        ("v: 09", Node::from("09")),
        ("v: 1:30", Node::Int(90)),
        ("v: 1_000", Node::Int(1000)),
        ("v: 1e5", Node::from("1e5")),
        ("v: 1.0e+5", Node::Float(100_000.0)),
        ("v: .5", Node::Float(0.5)),
        ("v: -.inf", Node::Float(f64::NEG_INFINITY)),
        ("v: 'it''s'", Node::from("it's")),
        ("v: \"a\\n\\u4e2d\\x41\\\n  b\"", Node::from("a\n中Ab")),
        ("v: 'a\n\n  b\n  c'", Node::from("a\nb c")),
        ("v: plain\n  next # 註解", Node::from("plain next")),
        ("v: |\n  a\n   b\n\n", Node::from("a\n b\n")),
        ("v: |-\n  a\n\n", Node::from("a")),
        ("v: >+\n  a\n  b\n\n", Node::from("a b\n\n")),
        ("v: |2\n   a\n", Node::from(" a\n")),
    ] {
        assert_eq!(parsed(text), want, "{text:?}");
    }
}

#[test]
fn collections_in_block_and_flow_style() {
    let a = parsed("v:\n  x:\n  - 1\n  - - 2\n    - {a: b, c}\n  ? long key\n  : [p, q: r,]\n");
    assert_eq!(canon(&a), canon(&parsed("v: {x: [1, [2, {a: b, c: }]], \"long key\": [p, {q: r}]}")));
}

#[test]
fn syntax_outside_the_strict_subset_is_rejected() {
    for text in [
        "version: 1\nv: &a 1\n",
        "version: 1\nv: *a\n",
        "version: 1\nv: !!str 1\n",
        "version: 1\nv: ! x\n",
        "version: 1\na: 1\na: 2\n",
        "version: 1\n1: x\n",
        "version: 1\n~: x\n",
        "version: 1\ntrue: x\n",
        "version: 1\n? [a]\n: x\n",
        "version: 1\nv: \"\\ud800\"\n",
        "version: 1\nv: =\n",
        "version: 1\nv: a: b\n",
        "version: 1\nv: [a\n",
        "version: 1\nv: ]\n",
        "version: 1\nv: \"a\n",
        "version: 1\n\tv: 1\n",
        "version: 1\n - a\n",
        "version: 1\n---\nversion: 1\n",
        "version: 1\nv: \u{7}\n",
        "version: 1\nv: 0b_\n",
        "%YAML 1.1\n---\nversion: 1\n",
        "",
        "- 1\n",
        "a: 1\n",
        "version: 2\n",
        "version: true\n",
        "version: '1'\n",
        "version: 1.0\n",
    ] {
        rejected(text);
    }
}

#[test]
fn limits_on_depth_size_and_encoding() {
    let nest = |n: usize| format!("version: 1\nv: {}{}\n", "[".repeat(n), "]".repeat(n));
    settings::parse(nest(31).as_bytes()).unwrap();
    rejected(&nest(32));
    rejected(&format!("version: 1\nv: {}", "[".repeat(900_000)));
    let blocks: String = (0..40).map(|i| format!("{}k:\n", " ".repeat(i))).collect();
    rejected(&format!("version: 1\n{blocks}"));

    let exact = format!("version: 1\n#{}", "x".repeat(1_048_576 - 12));
    assert_eq!(exact.len(), 1_048_576);
    settings::parse(exact.as_bytes()).unwrap();
    rejected(&format!("{exact}x"));
    settings::parse("\u{feff}version: 1\r\nv: 1\r\n".as_bytes()).unwrap();
    assert!(settings::parse(b"version: 1\nv: \xff\n").is_err());
}

#[test]
fn errors_carry_position_and_path_but_no_input() {
    let e = rejected("version: 1\nv:\n  - ok\n  - hunter2: [secret-value\n");
    assert!(e.line.is_some());
    assert!(!format!("{e} {e:?}").contains("secret-value"));

    let e = rejected("version: 1\nroutes:\n  a.b:\n    targets:\n      - {x: 1, x: 2}\n");
    assert_eq!(e.path, "routes[\"a.b\"].targets[0].x");
    assert_eq!((e.line, e.column), (Some(5), Some(16)));

    let e = rejected("version: 1\nsk-abcdef123: 1\nsk-abcdef123: 2\n");
    assert!(!format!("{e} {e:?}").contains("abcdef123"));

    let e = rejected("version: 1\n\"a\\u200bb\": {c: &x 1}\n");
    assert_eq!(e.path, "[\"a\\u200bb\"].c");
    assert_eq!(rejected("version: 3\n").path, "version");
}

/// 大量重複結構也要在合理時間內結束(重複鍵檢查不可為平方時間)。
#[test]
fn a_megabyte_of_keys_parses_quickly() {
    let body: String = (0..100_000).map(|i| format!("k{i}: \n")).collect();
    let t = std::time::Instant::now();
    settings::parse(format!("version: 1\n{body}").as_bytes()).unwrap();
    assert!(t.elapsed() < std::time::Duration::from_secs(20), "{:?}", t.elapsed());
}

#[test]
fn arbitrary_input_never_panics() {
    let mut x = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    let golden = include_bytes!("../../../../tests/unit/data/config_golden.yaml");
    for cut in 0..golden.len() {
        let _ = settings::parse(&golden[..cut]);
    }
    let alphabet = b" \n\r\t-:?,[]{}#&*!|>'\"%@`\\0123459abefnotruxU~=<_.+\xc2\x85\xe2\x80\xa8\xff";
    for _ in 0..20_000 {
        let doc: Vec<u8> = (0..next(60)).map(|_| alphabet[next(alphabet.len())]).collect();
        let _ = settings::parse(&doc);
    }
}

// ---------------------------------------------------------------- 交叉測試(由 pytest 驅動)

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("缺少環境變數 {name}"))
}

fn context_line(c: &ContextSettings) -> String {
    format!("{}\t{}\t{}", u8::from(c.record_default), c.retention_days, c.max_bytes)
}

/// 讀出的值等於 `SPILLWAY_CROSS_EXPECT`,再寫入 `SPILLWAY_CROSS_WRITE`(格式皆為 `0|1<TAB>天數<TAB>位元組`)。
#[test]
#[ignore = "由 tests/parity/test_cross_settings.py 以環境變數驅動"]
fn cross_context_read_then_write() {
    let conn = db::open(std::path::Path::new(&env("SPILLWAY_CROSS_DB"))).unwrap();
    assert_eq!(context_line(&settings::context(&conn).unwrap()), env("SPILLWAY_CROSS_EXPECT"));
    let write = env("SPILLWAY_CROSS_WRITE");
    let f: Vec<&str> = write.split('\t').collect();
    let value = ContextSettings {
        record_default: f[0] == "1",
        retention_days: f[1].parse().unwrap(),
        max_bytes: f[2].parse().unwrap(),
    };
    settings::save_context(&conn, &value).unwrap();
}

/// 重新產生 token 後直接以它呼叫執行中的 Python 版 `/mcp/all`(`SPILLWAY_CROSS_PORT`)。明文不離開本行程。
#[test]
#[ignore = "由 tests/parity/test_cross_settings.py 以環境變數驅動"]
fn cross_rotated_token_is_accepted_by_python() {
    use std::io::{Read, Write};
    let conn = db::open(std::path::Path::new(&env("SPILLWAY_CROSS_DB"))).unwrap();
    let port: u16 = env("SPILLWAY_CROSS_PORT").parse().unwrap();
    let token = token::rotate_access_token(&conn).unwrap();
    let status = |bearer: &str| -> u16 {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#;
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
        write!(
            s,
            "POST /mcp/all HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\n\
             Accept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut head = [0u8; 12];
        s.read_exact(&mut head).unwrap();
        std::str::from_utf8(&head[9..]).unwrap().parse().unwrap()
    };
    assert_eq!(status(token.expose()), 200);
    assert_eq!(status("not-the-token"), 401);
}

/// 逐一匯出 `SPILLWAY_CROSS_DB` 到 `SPILLWAY_CROSS_OUT`(兩者各為以換行分隔的路徑);拒絕匯出時寫入一行 `REFUSED`。
#[test]
#[ignore = "由 tests/parity/test_cross_settings.py 以環境變數驅動"]
fn cross_export() {
    for (db_path, out) in env("SPILLWAY_CROSS_DB").lines().zip(env("SPILLWAY_CROSS_OUT").lines()) {
        let conn = db::open(std::path::Path::new(db_path)).unwrap();
        let text = match settings::export(&conn) {
            Ok(text) => text,
            Err(ExportError::Secrets(_)) => "REFUSED\n".to_owned(),
            Err(e) => panic!("{e}"),
        };
        std::fs::write(out, text).unwrap();
    }
}

/// `SPILLWAY_CROSS_DOCS`:JSON `{名稱: 文字}`;輸出 `{名稱: {"ok": 表示} 或 {"error": 原因}}` 到 `SPILLWAY_CROSS_OUT`。
#[test]
#[ignore = "由 tests/parity/test_cross_settings.py 以環境變數驅動"]
fn cross_parse() {
    let docs: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(env("SPILLWAY_CROSS_DOCS")).unwrap()).unwrap();
    let out: std::collections::BTreeMap<&String, serde_json::Value> = docs
        .iter()
        .map(|(name, text)| match settings::parse(text.as_bytes()) {
            Ok(n) => (name, serde_json::json!({"ok": canon(&n)})),
            Err(e) => (name, serde_json::json!({"error": e.reason})),
        })
        .collect();
    std::fs::write(env("SPILLWAY_CROSS_OUT"), serde_json::to_string(&out).unwrap()).unwrap();
}

/// 匯入的群組與 route 寫入(`routes::upsert_group`、`upsert_route`),與 Python `configio.apply` 比對。
/// `SPILLWAY_CROSS_SPEC`:`{"groups": [{name, selector}], "routes": [{name, target, mode, tags, record_context,
/// budget_precheck, targets: [[{deployment, effort, weight}]]}]}`,在一個交易內依序寫入。
#[test]
#[ignore = "由 tests/parity/test_cross_settings.py 驅動"]
fn cross_upsert() {
    use serde_json::Value;
    use spillway_core::store::routes::{self, Effort, Group, Mode, Route, RouteSettings, RouteTarget, Selector, Target, Weight};
    let strings = |v: &Value| -> Vec<String> { v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_owned()).collect() };
    let selector = |v: &Value| Selector { all: strings(&v["all"]), any: strings(&v["any"]), none: strings(&v["none"]) };
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(env("SPILLWAY_CROSS_SPEC")).unwrap()).unwrap();
    let mut conn = db::open(std::path::Path::new(&env("SPILLWAY_CROSS_DB"))).unwrap();
    let tx = conn.transaction().unwrap();
    for g in spec["groups"].as_array().unwrap() {
        routes::upsert_group(&tx, &Group { name: g["name"].as_str().unwrap().into(), selector: selector(&g["selector"]) }).unwrap();
    }
    for r in spec["routes"].as_array().unwrap() {
        let target = match r["target"].get("group") {
            Some(g) => Target::Group(g.as_str().unwrap().into()),
            None => Target::Tags(selector(&r["target"]["tags"])),
        };
        let mut targets = Vec::new();
        for (slot, entries) in (1i64..).zip(r["targets"].as_array().unwrap()) {
            for (position, e) in (0i64..).zip(entries.as_array().unwrap()) {
                targets.push(RouteTarget {
                    deployment: e["deployment"].as_str().unwrap().into(),
                    slot,
                    position,
                    effort: e["effort"].as_str().map(|s| Effort::parse(s).unwrap()),
                    weight: Weight::parse(e["weight"].as_str().unwrap()).unwrap(),
                });
            }
        }
        let settings = RouteSettings {
            mode: Mode::parse(r["mode"].as_str().unwrap()).unwrap(),
            tags: strings(&r["tags"]),
            record_context: r["record_context"].as_bool(),
            budget_precheck: r["budget_precheck"].as_bool().unwrap(),
        };
        routes::upsert_route(&tx, &Route { name: r["name"].as_str().unwrap().into(), target, settings, targets }).unwrap();
    }
    tx.commit().unwrap();
}

/// 匯入的成員寫入(`members::upsert`),與 Python `configio.apply` 比對。`SPILLWAY_CROSS_SPEC`:
/// `{"mode": "merge"|"replace", "members": [設定檔的成員欄位,全部明列]}`。replace 時刪除檔案外的成員,
/// 最後以 `cardinality_of` 檢查 `single` 模組,與 Python 版相同只看最終狀態。
#[test]
#[ignore = "由 tests/parity/test_cross_settings.py 驅動"]
fn cross_upsert_members() {
    use serde_json::Value;
    use spillway_core::store::members::{self, Budget, Cardinality, Member};
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(env("SPILLWAY_CROSS_SPEC")).unwrap()).unwrap();
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    let file: Vec<Member> = spec["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| Member {
            id: text(&m["id"]),
            model_name: text(&m["model_name"]),
            kind: text(&m["kind"]),
            provider: text(&m["provider"]),
            model: text(&m["model"]),
            params: m["params"].as_object().unwrap().clone(),
            credential_ref: m["credential_ref"].as_str().map(str::to_owned),
            capabilities: m["capabilities"].as_object().unwrap().clone(),
            enabled: m["enabled"].as_bool().unwrap(),
            tags: m["tags"].as_array().unwrap().iter().map(text).collect(),
            budget: m["budget"].as_object().map(|b| Budget {
                kind: text(&b["type"]),
                limit_amount: b["limit_amount"].as_f64(),
                window: text(&b["window"]),
                reset_anchor: b["reset_anchor"].as_i64(),
            }),
        })
        .collect();
    let mut conn = db::open(std::path::Path::new(&env("SPILLWAY_CROSS_DB"))).unwrap();
    let tx = conn.transaction().unwrap();
    for m in &file {
        members::upsert(&tx, m).unwrap();
    }
    if spec["mode"] == "replace" {
        for old in members::list(&tx).unwrap() {
            if !file.iter().any(|m| m.id == old.member.id) {
                assert!(members::delete(&tx, &old.member.id).unwrap());
            }
        }
    }
    for s in members::list(&tx).unwrap() {
        let m = &s.member;
        if members::cardinality_of(members::modules(), &m.kind, &m.provider) == Some(Cardinality::Single) {
            let n: i64 = tx.query_row("SELECT COUNT(*) FROM deployments WHERE provider = ?1", [&m.provider], |r| r.get(0)).unwrap();
            assert_eq!(n, 1, "provider {} 只能有一個成員", m.provider);
        }
    }
    tx.commit().unwrap();
}

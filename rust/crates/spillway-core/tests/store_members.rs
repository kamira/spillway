//! CHG-20261207-01 T1–T3 L1/L2 與 T4 的 Rust 側:`store::members`。暫存目錄,不碰真實資料目錄;假金鑰一律 `sk-test-` 開頭。

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use spillway_core::db;
use spillway_core::rusqlite::{Connection, params};
use spillway_core::store::members::{self, Budget, Cardinality, Member, MemberError};
use time::macros::datetime;

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fresh(tag: &str) -> (Tmp, Connection) {
    let d = std::env::temp_dir().join(format!("spillway-members-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let conn = db::open(&d.join(db::DB_FILENAME)).unwrap();
    (Tmp(d), conn)
}

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn api(id: &str) -> Member {
    Member {
        id: id.into(),
        model_name: "m".into(),
        kind: "api".into(),
        provider: "anthropic".into(),
        model: "claude-opus-5-5".into(),
        params: Map::new(),
        credential_ref: Some("env:A_KEY".into()),
        capabilities: obj(json!({"ctx": 1000, "tools": true, "vision": false, "efforts": ["low"]})),
        enabled: true,
        tags: vec!["b".into(), "a".into(), "b".into()],
        budget: Some(Budget { kind: "usd".into(), limit_amount: Some(50.0), window: "monthly".into(), reset_anchor: Some(5) }),
    }
}

fn cli(id: &str) -> Member {
    Member { kind: "cli".into(), provider: "claude-cli".into(), credential_ref: None, budget: None, ..api(id) }
}

fn insert(c: &Connection, m: &Member) -> Result<(), MemberError> {
    members::insert(c, m, members::modules())
}

fn field(e: MemberError) -> String {
    match e {
        MemberError::Invalid { field, .. } => field,
        other => panic!("預期 Invalid,得到 {other:?}"),
    }
}

// ---------------------------------------------------------------- T1

#[test]
fn insert_then_load_normalises_tags_and_lists_by_id() {
    let (_t, c) = fresh("roundtrip");
    assert!(members::list(&c).unwrap().is_empty());
    insert(&c, &api("zeta")).unwrap();
    insert(&c, &cli("alpha")).unwrap();
    let ids: Vec<String> = members::list(&c).unwrap().into_iter().map(|s| s.member.id).collect();
    assert_eq!(ids, ["alpha", "zeta"]);
    let s = members::load(&c, "zeta").unwrap().unwrap();
    assert_eq!(s.member, Member { tags: vec!["a".into(), "b".into()], ..api("zeta") });
    assert_eq!(s.problem, None);
    assert_eq!(members::list(&c).unwrap()[1], s);
    assert!(members::load(&c, "nope").unwrap().is_none());
    assert!(matches!(insert(&c, &api("zeta")), Err(MemberError::Exists)));
}

#[test]
fn json_columns_use_python_dumps_format() {
    let (_t, c) = fresh("json");
    let mut m = api("a");
    m.params = obj(json!({"z": [1, 2.0, 1e-5, 1e16, 0.0001, 123456789012345680.0, -0.0, null, true], "é": {"b": {}, "a": []}, "t": "換\n\"\\\u{7f}\u{1}"}));
    insert(&c, &m).unwrap();
    let raw: String = c.query_row("SELECT params FROM deployments", [], |r| r.get(0)).unwrap();
    assert_eq!(raw, "{\"t\": \"換\\n\\\"\\\\\u{7f}\\u0001\", \"z\": [1, 2.0, 1e-05, 1e+16, 0.0001, 1.2345678901234568e+17, -0.0, null, true], \"é\": {\"a\": [], \"b\": {}}}");
    let caps: String = c.query_row("SELECT capabilities FROM deployments", [], |r| r.get(0)).unwrap();
    assert_eq!(caps, r#"{"ctx": 1000, "efforts": ["low"], "tools": true, "vision": false}"#);
}

#[test]
fn untouched_json_keeps_original_text_and_budget_none_deletes_row() {
    let (_t, c) = fresh("untouched");
    insert(&c, &api("a")).unwrap();
    // 超出 f64 精度的整數:解析會失真,未修改時必須沿用原文
    let raw = r#"{"n":123456789012345678901234567890,  "x": 1}"#;
    c.execute("UPDATE deployments SET params = ?1", [raw]).unwrap();
    let old = members::load(&c, "a").unwrap().unwrap();
    let m = Member { model_name: "renamed".into(), budget: None, ..old.member.clone() };
    members::update(&c, &old, &m, members::modules()).unwrap();
    let (got, name): (String, String) = c.query_row("SELECT params, model_name FROM deployments", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((got.as_str(), name.as_str()), (raw, "renamed"));
    assert_eq!(c.query_row("SELECT count(*) FROM budgets", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn update_keeps_route_targets_and_rejects_changed_or_missing_member() {
    let (t, c) = fresh("conflict");
    insert(&c, &api("a")).unwrap();
    c.execute_batch(
        "INSERT INTO routes (name, target) VALUES ('r', '{}');
         INSERT INTO route_targets (route_name, deployment_id, slot, position) VALUES ('r', 'a', 1, 1);",
    )
    .unwrap();
    let old = members::load(&c, "a").unwrap().unwrap();
    let new = Member { model: "x".into(), ..old.member.clone() };
    members::update(&c, &old, &new, members::modules()).unwrap();
    assert_eq!(members::route_usage(&c, "a").unwrap(), 1, "UPSERT 不可觸發串聯刪除");
    // old 已過時(別處改過)
    let other = db::open(&t.0.join(db::DB_FILENAME)).unwrap();
    assert!(matches!(members::update(&other, &old, &new, members::modules()), Err(MemberError::Conflict)));
    // 只有 tag 或額度不同也算改過
    let now = members::load(&c, "a").unwrap().unwrap();
    other.execute("INSERT INTO deployment_tags VALUES ('a', 'zz')", []).unwrap();
    assert!(matches!(members::update(&c, &now, &new, members::modules()), Err(MemberError::Conflict)));
    assert!(members::delete(&c, "a").unwrap());
    assert!(matches!(members::update(&c, &now, &new, members::modules()), Err(MemberError::NotFound)));
    let renamed = Member { id: "b".into(), ..now.member.clone() };
    assert_eq!(field(members::update(&c, &now, &renamed, members::modules()).unwrap_err()), "id");
}

#[test]
fn set_enabled_touches_only_that_column_and_delete_cascades_but_keeps_ledger() {
    let (_t, c) = fresh("delete");
    insert(&c, &api("a")).unwrap();
    c.execute_batch(
        "INSERT INTO routes (name, target) VALUES ('r', '{}'), ('r2', '{}');
         INSERT INTO route_targets (route_name, deployment_id, slot, position) VALUES ('r', 'a', 1, 1), ('r2', 'a', 1, 1);
         INSERT INTO cooldowns VALUES ('a', '2026-12-08T00:00:00Z', 'rate_limited');
         INSERT INTO usage_ledger (ts, deployment_id, status) VALUES ('2026-12-07T00:00:00Z', 'a', 'ok');",
    )
    .unwrap();
    let before = members::load(&c, "a").unwrap().unwrap();
    assert!(members::set_enabled(&c, "a", false).unwrap());
    assert!(!members::set_enabled(&c, "nope", false).unwrap());
    let mut want = before.clone();
    want.member.enabled = false;
    assert_eq!(members::load(&c, "a").unwrap().unwrap(), want);
    assert_eq!(members::route_usage(&c, "a").unwrap(), 2);
    assert!(members::delete(&c, "a").unwrap());
    assert!(!members::delete(&c, "a").unwrap());
    for (table, n) in [("deployment_tags", 0), ("budgets", 0), ("cooldowns", 0), ("route_targets", 0), ("usage_ledger", 1)] {
        let got: i64 = c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap();
        assert_eq!(got, n, "{table}");
    }
}

#[test]
fn unreadable_json_is_listed_but_not_editable() {
    let (_t, c) = fresh("broken");
    for (i, (p, caps)) in [("not json", "{}"), ("[1]", "{}"), ("{}", "3")].iter().enumerate() {
        c.execute(
            "INSERT INTO deployments (id, model_name, kind, provider, model, params, capabilities) VALUES (?1,'m','api','p','x',?2,?3)",
            params![format!("d{i}"), p, caps],
        )
        .unwrap();
    }
    let all = members::list(&c).unwrap();
    assert_eq!(all.iter().map(|s| s.problem).collect::<Vec<_>>(), [Some("params"), Some("params"), Some("capabilities")]);
    assert_eq!(field(members::update(&c, &all[0], &all[0].member, members::modules()).unwrap_err()), "params");
}

#[test]
fn shared_credential_refs_are_counted() {
    let (_t, c) = fresh("shared");
    let r = "keyring:spillway-test-x:k";
    for id in ["a", "b", "c"] {
        insert(&c, &Member { credential_ref: Some(if id == "c" { "env:X".into() } else { r.into() }), ..api(id) }).unwrap();
    }
    assert_eq!(members::ref_users(&c, r, "a").unwrap(), 1);
    assert_eq!(members::ref_users(&c, "env:X", "c").unwrap(), 0);
}

#[test]
fn failed_write_leaves_nothing_behind() {
    let (_t, c) = fresh("atomic");
    insert(&c, &cli("one")).unwrap();
    assert!(matches!(insert(&c, &cli("two")), Err(MemberError::Single { existing }) if existing == "one"));
    assert_eq!(members::list(&c).unwrap().len(), 1);
    assert!(c.is_autocommit());
    // 已在外層交易中:失敗只撤回自己的部分,外層仍可提交
    c.execute_batch("BEGIN IMMEDIATE; CREATE TRIGGER t BEFORE INSERT ON budgets BEGIN SELECT RAISE(ABORT, 'no'); END;").unwrap();
    assert!(matches!(insert(&c, &api("three")), Err(MemberError::Sql(_))));
    c.execute_batch("COMMIT").unwrap();
    assert_eq!(members::list(&c).unwrap().len(), 1, "deployments 列已隨 budgets 失敗撤回");
}

fn b(window: &str, anchor: Option<i64>) -> Budget {
    Budget { kind: "usd".into(), limit_amount: Some(10.0), window: window.into(), reset_anchor: anchor }
}

#[test]
fn period_bounds_follow_spec_5_1() {
    let p = |w: &str, a, now| members::period(&b(w, a), now).map(|(s, e)| (members::iso(s), members::iso(e)));
    let s = |a: &str, b: &str| Some((format!("{a}T00:00:00Z"), format!("{b}T00:00:00Z")));
    assert_eq!(p("daily", None, datetime!(2026-12-31 23:59:59 UTC)), s("2026-12-31", "2027-01-01"));
    assert_eq!(p("weekly", None, datetime!(2026-12-07 00:00 UTC)), s("2026-12-07", "2026-12-14")); // 週一
    assert_eq!(p("weekly", None, datetime!(2027-01-03 12:00 UTC)), s("2026-12-28", "2027-01-04")); // 週日跨年
    assert_eq!(p("monthly", None, datetime!(2026-12-07 01:00 UTC)), s("2026-12-01", "2027-01-01"));
    assert_eq!(p("monthly", Some(5), datetime!(2026-12-05 00:00 UTC)), s("2026-12-05", "2027-01-05"));
    assert_eq!(p("monthly", Some(5), datetime!(2027-01-04 23:59:59 UTC)), s("2026-12-05", "2027-01-05"));
    assert_eq!(p("monthly", Some(28), datetime!(2027-03-01 00:00 UTC)), s("2027-02-28", "2027-03-28"));
    assert_eq!(p("none", None, datetime!(2026-12-07 00:00 UTC)), None);
}

#[test]
fn quota_rows_remaining_and_cooling() {
    let (_t, c) = fresh("quota");
    insert(&c, &api("a")).unwrap(); // 每月 5 日、上限 50
    insert(&c, &Member { budget: None, ..api("b") }).unwrap();
    insert(&c, &Member { budget: Some(Budget { limit_amount: Some(0.0), ..b("none", None) }), ..api("z") }).unwrap();
    let add = |ts: &str, id: &str, cost: Option<f64>| {
        c.execute("INSERT INTO usage_ledger (ts, deployment_id, status, cost_usd) VALUES (?1, ?2, 'ok', ?3)", params![ts, id, cost]).unwrap();
    };
    add("2026-12-04T23:59:59Z", "a", Some(9.0)); // 上期
    add("2026-12-05T00:00:00Z", "a", Some(1.5));
    add("2026-12-06T00:00:00Z", "a", None);
    add("2026-12-06T00:00:00Z", "a", Some(2.0));
    c.execute_batch("INSERT INTO cooldowns VALUES ('a', '2026-12-07T10:00:00Z', 'quota_exhausted'), ('b', '2026-12-07T10:00:01Z', 'rate_limited');").unwrap();
    let rows = members::quota_rows(&c, datetime!(2026-12-07 10:00 UTC)).unwrap();
    let a = &rows[0];
    assert_eq!((a.id.as_str(), a.remaining, a.unlimited, a.period_spend), ("a", Some(46.5), false, 3.5));
    assert!((a.ratio - 0.93).abs() < 1e-12);
    assert_eq!(a.cooling_until, None, "剛好到期即恢復");
    let b = &rows[1];
    assert_eq!((b.remaining, b.unlimited, b.ratio), (None, true, 1.0));
    assert_eq!((b.cooling_until.as_deref(), b.cooling_reason.as_deref()), (Some("2026-12-07T10:00:01Z"), Some("rate_limited")));
    assert_eq!((rows[2].ratio, rows[2].remaining), (0.0, Some(0.0)), "上限 0");
}

// ---------------------------------------------------------------- T2

#[test]
fn field_rules() {
    let bad = |f: &str, change: fn(&mut Member)| {
        let mut m = api("ok");
        change(&mut m);
        assert_eq!(field(members::validate(&m).unwrap_err()), f);
    };
    bad("id", |m| m.id = "".into());
    bad("id", |m| m.id = "a b".into());
    bad("id", |m| m.id = "a/b".into());
    bad("id", |m| m.id = "名".repeat(201));
    bad("id", |m| m.id = "..".into());
    bad("model_name", |m| m.model_name.clear());
    bad("kind", |m| m.kind = "web".into());
    bad("provider", |m| m.provider.clear());
    bad("model", |m| m.model.clear());
    bad("tags", |m| m.tags = vec!["".into()]);
    bad("tags", |m| m.tags = vec!["t".repeat(201)]);
    bad("budget.type", |m| m.budget.as_mut().unwrap().kind = "eur".into());
    bad("budget.window", |m| m.budget.as_mut().unwrap().window = "5h".into());
    bad("budget.limit_amount", |m| m.budget.as_mut().unwrap().limit_amount = Some(-0.01));
    bad("budget.limit_amount", |m| m.budget.as_mut().unwrap().limit_amount = Some(f64::NAN));
    bad("budget.reset_anchor", |m| m.budget.as_mut().unwrap().reset_anchor = Some(29));
    bad("budget.reset_anchor", |m| m.budget.as_mut().unwrap().reset_anchor = Some(0));
    bad("capabilities.ctx", |m| m.capabilities = obj(json!({"ctx": 0})));
    bad("capabilities.ctx", |m| m.capabilities = obj(json!({"ctx": 1.5})));
    bad("capabilities.tools", |m| m.capabilities = obj(json!({"tools": 1})));
    bad("capabilities.efforts", |m| m.capabilities = obj(json!({"efforts": ["huge"]})));
    let ok = Member { id: "名".repeat(200), capabilities: obj(json!({"ctx": null, "other": [1]})), ..api("x") };
    members::validate(&ok).unwrap();
}

#[test]
fn credential_ref_format_and_no_echo() {
    for good in ["env:A_1", "env:_x", "keyring:s:a", "keyring:s:a:b"] {
        members::validate(&Member { credential_ref: Some(good.into()), ..api("a") }).unwrap();
    }
    for bad in ["", "env:", "env:1A", "env:A-B", "env:A\n", "env:é", "keyring:s", "keyring::a", "keyring:s:", "sk-test-SECRET1"] {
        let e = members::validate(&Member { credential_ref: Some(bad.into()), ..api("a") }).unwrap_err();
        assert!(!format!("{e} {e:?}").contains("SECRET1"));
        assert_eq!(field(e), "credential_ref", "{bad:?}");
    }
}

#[test]
fn secrets_in_params_are_rejected_by_position_only() {
    let hit = |v: Value| {
        let e = members::validate(&Member { params: obj(v), ..api("a") }).err()?;
        let text = format!("{e} {e:?}");
        assert!(!text.contains("SECRET1"), "訊息回顯了值");
        assert_eq!(field(e), "params");
        Some(text)
    };
    assert!(hit(json!({"a": {"b": ["x", "sk-test-SECRET1"]}})).unwrap().contains("params.a.b.1"));
    assert!(hit(json!({"sk-test-SECRET1": 1})).unwrap().contains("params.<key>"));
    assert!(hit(json!({"h": "bearer = SECRET1"})).is_some());
    assert!(hit(json!({"h": "\\nsk-test-SECRET1"})).is_some());
    assert!(hit(json!({"h": "%3Dsk-test-SECRET1"})).is_some());
    for k in ["api_key", "X-API-Key", "key", "Token", "db.password", "client secret", "my_access_token", "Authorization"] {
        assert!(hit(json!({k: "v"})).is_some(), "{k}");
        assert!(hit(json!({"signals": {"quota": [{"equals": {k: 1}}]}})).is_some(), "signals 不豁免:{k}");
    }
    for ok in [json!({"max_tokens": 5}), json!({"cache_key": "x"}), json!({"t": "task-1234"}), json!({"t": "sk-abc"}), json!({"t": "bearer"}),
               json!({"t": "forbearer x"}), json!({"t": "Bearer [REDACTED]"})] {
        assert_eq!(hit(ok.clone()), None, "{ok}");
    }
    let e = members::validate(&Member { capabilities: obj(json!({"x": {"token": "SECRET1"}})), ..api("a") }).unwrap_err();
    assert!(!format!("{e:?}").contains("SECRET1"));
    assert_eq!(field(e), "capabilities");
}

#[test]
fn signals_structure() {
    let check = |v: Value| members::validate(&Member { params: obj(json!({"signals": v})), ..api("a") });
    for ok in [json!(null), json!({}), json!({"quota": []}), json!({"quota": [{"http_status": [402, 429], "match": {"message": "a|b"}}], "rate_limit": [{"equals": {"is_error": true}}]}),
               json!({"quota": [{"exit_code_not": 0, "error_code": ["x"]}]})] {
        check(ok.clone()).unwrap_or_else(|e| panic!("{ok}:{e}"));
    }
    for bad in [json!([]), json!({"other": []}), json!({"quota": {}}), json!({"quota": [{}]}), json!({"quota": [{"http_status": "402"}]}), json!({"quota": [{"http_status": []}]}),
                json!({"quota": [{"exit_code": true}]}), json!({"quota": [{"error_code": ""}]}), json!({"quota": [{"match": {"m": 1}}]}), json!({"quota": [{"match": {}}]}),
                json!({"quota": [{"equals": []}]}), json!({"quota": [{"what": 1}]})] {
        assert!(field(check(bad.clone()).unwrap_err()).starts_with("params.signals"), "{bad}");
    }
}

#[test]
fn cardinality_is_checked_when_provider_changes() {
    let (_t, c) = fresh("single");
    insert(&c, &cli("one")).unwrap();
    insert(&c, &api("two")).unwrap();
    insert(&c, &api("three")).unwrap(); // multiple
    let two = members::load(&c, "two").unwrap().unwrap();
    let to_cli = Member { kind: "cli".into(), provider: "claude-cli".into(), ..two.member.clone() };
    assert!(matches!(members::update(&c, &two, &to_cli, members::modules()), Err(MemberError::Single { .. })));
    assert_eq!(members::load(&c, "two").unwrap().unwrap(), two);
    let one = members::load(&c, "one").unwrap().unwrap();
    members::update(&c, &one, &Member { model: "opus".into(), ..one.member.clone() }, members::modules()).unwrap();
}

// ---------------------------------------------------------------- T3

#[test]
fn builtin_modules_and_lookup() {
    let ms = members::modules();
    assert_eq!(ms.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["anthropic_api", "claude_cli", "codex_cli", "litellm", "openai_api"]);
    assert!(ms.iter().all(|m| !m.models.is_empty() && m.unavailable.is_none()));
    let name = |kind, provider| members::module_for(ms, kind, provider).map(|m| m.name.clone()).ok();
    assert_eq!(name("cli", "claude-cli").as_deref(), Some("claude_cli"));
    assert_eq!(name("api", "deepseek").as_deref(), Some("litellm"));
    assert_eq!(name("local", "ollama").as_deref(), Some("litellm"));
    assert_eq!(name("cli", "gemini-cli"), None, "cli 沒有後備模組");
    assert_eq!(name("local", "anthropic"), None, "模組不支援該類型");
    assert_eq!(members::cardinality_of(ms, "cli", "codex-cli"), Some(Cardinality::Single));
    assert_eq!(members::cardinality_of(ms, "api", "whatever"), Some(Cardinality::Multiple));
    // 不可用的模組不落到後備
    let mut broken = ms.to_vec();
    broken[0].unavailable = Some("壞了".into());
    assert_eq!(members::module_for(&broken, "api", "anthropic").unwrap_err(), "壞了");
    assert_eq!(members::cardinality_of(&broken, "api", "anthropic"), None);
}

#[test]
fn models_yaml_subset_parser_rejects_what_it_does_not_understand() {
    let ok = "# c\r\n- id: a.b\r\n  label: A (x)\r\n  provider: p\r\n  capabilities: {ctx: 10, tools: true, vision: false, efforts: []}\r\n\r\n- id: c\n  label: C\n  capabilities: {ctx: 1, tools: false, vision: false, efforts: [low, max]}\n";
    let ms = members::parse_models_yaml(ok).unwrap();
    assert_eq!((ms[0].id.as_str(), ms[0].label.as_str(), ms[0].provider.as_deref()), ("a.b", "A (x)", Some("p")));
    assert_eq!(Value::Object(ms[1].capabilities.clone()), json!({"ctx": 1, "tools": false, "vision": false, "efforts": ["low", "max"]}));
    let caps = "capabilities: {ctx: 1, tools: false, vision: false, efforts: []}";
    for bad in [
        format!("- id: a\n  {caps}\n"),                                    // 缺 label
        format!("- id: a\n  label: 'q'\n  {caps}\n"),                      // 引號
        format!("- id: a\n  label: x # 註解\n  {caps}\n"),                 // 行尾註解
        format!("- id: a\n  label: x\n  extra: 1\n  {caps}\n"),            // 未知鍵
        format!("- id: a\n  label: x\n  {caps}\n- id: a\n  label: y\n  {caps}\n"), // 重複 id
        "- id: a\n  label: x\n  capabilities:\n    ctx: 1\n".to_string(),  // 區塊寫法
        "- id: a\n  label: x\n  capabilities: {ctx: 0, tools: false, vision: false, efforts: []}\n".to_string(),
        "- id: a\n  label: x\n  capabilities: {ctx: 1, tools: yes, vision: false, efforts: []}\n".to_string(),
        "- id: a\n  label: x\n  capabilities: {ctx: 1, tools: true, vision: false, efforts: [huge]}\n".to_string(),
        "- id: a\n  label: x\n  capabilities: {ctx: 1, tools: true, vision: false}\n".to_string(),
        "id: a\n".to_string(),
    ] {
        assert!(members::parse_models_yaml(&bad).is_err(), "{bad}");
    }
}

// ---------------------------------------------------------------- T4:由 tests/parity/test_cross_members.py 以環境變數驅動

/// API 成員 body(已補齊預設值)→ `Member`。
fn from_body(v: &Value) -> Member {
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let map = |k: &str| v.get(k).and_then(Value::as_object).cloned().unwrap_or_default();
    Member {
        id: s("id"),
        model_name: s("model_name"),
        kind: s("kind"),
        provider: s("provider"),
        model: s("model"),
        params: map("params"),
        credential_ref: v.get("credential_ref").and_then(Value::as_str).map(str::to_owned),
        capabilities: map("capabilities"),
        enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        tags: v.get("tags").and_then(Value::as_array).into_iter().flatten().map(|t| t.as_str().unwrap().to_owned()).collect(),
        budget: v.get("budget").filter(|b| !b.is_null()).map(|b| Budget {
            kind: b["type"].as_str().unwrap().into(),
            limit_amount: b.get("limit_amount").and_then(Value::as_f64),
            window: b.get("window").and_then(Value::as_str).unwrap_or("monthly").into(),
            reset_anchor: b.get("reset_anchor").and_then(Value::as_i64),
        }),
    }
}

fn to_body(m: &Member) -> Value {
    json!({"id": m.id, "model_name": m.model_name, "kind": m.kind, "provider": m.provider, "model": m.model, "params": m.params,
           "credential_ref": m.credential_ref, "capabilities": m.capabilities, "enabled": m.enabled, "tags": m.tags,
           "budget": m.budget.as_ref().map(|b| json!({"type": b.kind, "limit_amount": b.limit_amount, "window": b.window, "reset_anchor": b.reset_anchor}))})
}

/// 1 與 1.0 視為相等(兩邊 JSON 數字型別不同);容許 1 ulp,因為 serde_json 預設解析 17 位小數會差最後一位。
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            (x - y).abs() <= f64::EPSILON * x.abs()
        }
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(i, j)| same(i, j)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w))),
        _ => a == b,
    }
}

#[track_caller]
fn assert_same(got: &Value, want: &Value, what: &str) {
    assert!(same(got, want), "{what}\n  Rust:   {got}\n  Python: {want}");
}

/// `SPILLWAY_CROSS_MEMBERS` 指向 JSON:`{db, expect, now, dashboard, adapters, corpus: [{name, body, accepted}], write: {db, bodies}}`。
#[test]
#[ignore = "由 tests/parity/test_cross_members.py 以環境變數驅動"]
fn cross_with_python() {
    let path = std::env::var_os("SPILLWAY_CROSS_MEMBERS").expect("需要 SPILLWAY_CROSS_MEMBERS");
    let job: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();

    // ① Python 建立 → Rust 讀出
    let conn = db::open(Path::new(job["db"].as_str().unwrap())).unwrap();
    let got: Vec<Value> = members::list(&conn).unwrap().iter().map(|s| to_body(&s.member)).collect();
    assert!(got.len() >= 4);
    assert_same(&Value::Array(got), &job["expect"], "成員清單");

    // ④ 剩餘額度與冷卻
    let now = time::OffsetDateTime::parse(job["now"].as_str().unwrap(), &time::format_description::well_known::Rfc3339).unwrap();
    let rows: Vec<Value> = members::quota_rows(&conn, now)
        .unwrap()
        .iter()
        .map(|q| {
            json!({"id": q.id, "budget_type": q.budget_type, "limit_amount": q.limit_amount, "window": q.window, "period_start": q.period_start,
                   "next_reset": q.next_reset, "period_spend": q.period_spend, "remaining": q.remaining, "unlimited": q.unlimited, "ratio": q.ratio,
                   "cooling_until": q.cooling_until, "cooling_reason": q.cooling_reason})
        })
        .collect();
    assert_same(&Value::Array(rows), &job["dashboard"], "剩餘額度");

    // ⑤ 模組與模型清單
    let mods: Vec<Value> = members::modules()
        .iter()
        .map(|m| {
            let models: Vec<Value> = m
                .models
                .iter()
                .map(|x| {
                    let mut v = json!({"id": x.id, "label": x.label, "capabilities": x.capabilities});
                    if let Some(p) = &x.provider {
                        v["provider"] = json!(p);
                    }
                    v
                })
                .collect();
            json!({"module": m.name, "providers": m.providers, "kinds": m.kinds, "access": m.access,
                   "cardinality": if m.cardinality == Cardinality::Single { "single" } else { "multiple" },
                   "fallback_for_kinds": m.fallback_for_kinds, "models": models})
        })
        .collect();
    assert_same(&Value::Array(mods), &job["adapters"], "模組清單");

    // ③ 驗證語料:接受與拒絕一致
    let diffs: Vec<String> = job["corpus"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| members::validate(&from_body(&c["body"])).is_ok() != c["accepted"].as_bool().unwrap())
        .map(|c| format!("{}(Python {})", c["name"], if c["accepted"] == true { "接受" } else { "拒絕" }))
        .collect();
    assert!(diffs.is_empty(), "驗證結果不同:{diffs:#?}");

    // ② Rust 寫入(Python 之後讀這個資料庫)
    let w = db::open(Path::new(job["write"]["db"].as_str().unwrap())).unwrap();
    for body in job["write"]["bodies"].as_array().unwrap() {
        insert(&w, &from_body(body)).unwrap();
    }
}

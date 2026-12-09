//! CHG-20261207-02:`store::routes`(群組、route、順序的讀寫與驗證、選擇器、靜態順序)。暫存資料庫,不碰真實資料目錄。

use spillway_core::db;
use spillway_core::rusqlite::{Connection, Transaction, TransactionBehavior};
use spillway_core::store::routes::{self, *};

struct Home {
    dir: std::path::PathBuf,
    conn: Option<Connection>,
}

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("spillway-routes-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let conn = db::open(&dir.join(db::DB_FILENAME)).unwrap();
        Home { dir, conn: Some(conn) }
    }
    /// 與 `DataService::write` 相同的交易包裝:`Ok` 才提交。
    fn write<T>(&mut self, f: impl FnOnce(&Transaction) -> RoutesResult<T>) -> RoutesResult<T> {
        let tx = self.conn.as_mut().unwrap().transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
        let v = f(&tx)?;
        tx.commit().unwrap();
        Ok(v)
    }
    fn member(&self, id: &str, kind: &str, tags: &[&str]) {
        self.execute(
            "INSERT INTO deployments (id, model_name, kind, provider, model) VALUES (?1, ?1, ?2, 'p', 'x')",
            [id, kind],
        )
        .unwrap();
        for t in tags {
            self.execute("INSERT INTO deployment_tags (deployment_id, tag) VALUES (?1, ?2)", [id, t]).unwrap();
        }
    }
    fn text(&self, sql: &str) -> String {
        self.query_row(sql, [], |r| r.get(0)).unwrap()
    }
    fn count(&self, table: &str) -> i64 {
        self.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    }
}

impl std::ops::Deref for Home {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        self.conn.take();
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

fn v(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}
fn sel(all: &[&str], any: &[&str], none: &[&str]) -> Selector {
    Selector { all: v(all), any: v(any), none: v(none) }
}
fn settings() -> RouteSettings {
    RouteSettings { mode: Mode::Task, tags: vec![], record_context: None, budget_precheck: false }
}
fn entry(id: &str) -> OrderEntry {
    OrderEntry { deployment: id.into(), effort: None, weight: Weight::Medium }
}
fn tagged(all: &[&str]) -> routes::Target {
    routes::Target::Tags(sel(all, &[], &[]))
}

// ---------------------------------------------------------------- T1 名稱與 JSON

#[test]
fn group_names_follow_spec_9_2_5() {
    for ok in ["coding", "程式", "a-b_c.d", "...", "café", "a:b", "🙂", "a\\b", "\"q\"", "it's", "กัน", "कु"] {
        assert_eq!(group_name_problem(ok), None, "{ok:?}");
    }
    assert_eq!(group_name_problem(&"字".repeat(200)), None);
    let long = "字".repeat(201);
    for bad in [
        "", ".", "..", "all", "a/b", "a b", "a\u{3000}b", "a\tb", "a\u{0}", "\u{202e}x", "\u{feff}", "\u{e000}", "\u{378}",
        "cafe\u{301}", "\u{212b}", "\u{f900}", "\u{1100}\u{1161}", long.as_str(),
    ] {
        assert!(group_name_problem(bad).is_some(), "{bad:?}");
    }
}

#[test]
fn route_names_reject_whitespace_slash_and_colon() {
    for ok in ["review", "長-context", "all", "cafe\u{301}", "a\u{1c}b"] {
        assert_eq!(route_name_problem(ok), None, "{ok:?}");
    }
    let long = "r".repeat(201);
    for bad in ["", "a b", "a/b", "route:x", "a\n", long.as_str()] {
        assert!(route_name_problem(bad).is_some(), "{bad:?}");
    }
}

#[test]
fn json_columns_use_the_canonical_form() {
    let mut h = Home::new("json");
    h.write(|c| create_group(c, &Group { name: "g".into(), selector: sel(&["中文", "a\"\\\n\u{1}"], &[], &["x", "y"]) })).unwrap();
    assert_eq!(h.text("SELECT selector FROM groups"), r#"{"all": ["中文", "a\"\\\n\u0001"], "any": [], "none": ["x", "y"]}"#);
    let s = RouteSettings { tags: v(&["b", "a"]), ..settings() };
    h.write(|c| create_route(c, "r1", &routes::Target::Group("g".into()), &s)).unwrap();
    h.write(|c| create_route(c, "r2", &tagged(&["t"]), &settings())).unwrap();
    assert_eq!(h.text("SELECT target FROM routes WHERE name = 'r1'"), r#"{"group": "g"}"#);
    assert_eq!(h.text("SELECT tags FROM routes WHERE name = 'r1'"), r#"["b", "a"]"#);
    assert_eq!(h.text("SELECT target FROM routes WHERE name = 'r2'"), r#"{"tags": {"all": ["t"], "any": [], "none": []}}"#);
    assert_eq!(h.text("SELECT tags FROM routes WHERE name = 'r2'"), "[]");
}

// ---------------------------------------------------------------- T1 群組

#[test]
fn groups_round_trip_sorted() {
    let mut h = Home::new("groups");
    assert_eq!(list_groups(&h).unwrap(), vec![]);
    let b = Group { name: "b".into(), selector: sel(&["x"], &[], &[]) };
    let a = Group { name: "a".into(), selector: sel(&[], &["y", "z"], &["w"]) };
    h.write(|c| create_group(c, &b)).unwrap();
    h.write(|c| create_group(c, &a)).unwrap();
    assert_eq!(list_groups(&h).unwrap(), vec![a.clone(), b]);
    h.write(|c| update_group(c, &a, &sel(&["n"], &[], &[]))).unwrap();
    assert_eq!(list_groups(&h).unwrap()[0].selector, sel(&["n"], &[], &[]));
    h.write(|c| delete_group(c, "a")).unwrap();
    assert_eq!(list_groups(&h).unwrap().len(), 1);
}

#[test]
fn selector_with_missing_or_null_keys_reads_as_empty() {
    let h = Home::new("lenient");
    h.execute_batch(r#"INSERT INTO groups VALUES ('a', '{}'), ('b', '{"all": null, "any": ["x"]}');"#).unwrap();
    let got: Vec<Selector> = list_groups(&h).unwrap().into_iter().map(|g| g.selector).collect();
    assert_eq!(got, vec![Selector::default(), sel(&[], &["x"], &[])]);
}

#[test]
fn group_errors() {
    let mut h = Home::new("grouperr");
    let g = Group { name: "g".into(), selector: Selector::default() };
    h.write(|c| create_group(c, &g)).unwrap();
    assert!(matches!(h.write(|c| create_group(c, &g)), Err(RoutesError::Exists(_))));
    let bad = Group { name: "all".into(), ..g.clone() };
    assert!(matches!(h.write(|c| create_group(c, &bad)), Err(RoutesError::Invalid(_))));
    let empty_tag = sel(&[""], &[], &[]);
    assert!(matches!(h.write(|c| update_group(c, &g, &empty_tag)), Err(RoutesError::Invalid(_))));
    let long_tag = sel(&[], &[], &[&"t".repeat(201)]);
    assert!(matches!(h.write(|c| update_group(c, &g, &long_tag)), Err(RoutesError::Invalid(_))));
    let gone = Group { name: "none".into(), ..g.clone() };
    assert!(matches!(h.write(|c| update_group(c, &gone, &Selector::default())), Err(RoutesError::NotFound(_))));
    assert!(matches!(h.write(|c| delete_group(c, "none")), Err(RoutesError::NotFound(_))));
}

#[test]
fn group_changed_elsewhere_is_not_overwritten() {
    let mut h = Home::new("groupchanged");
    let g = Group { name: "g".into(), selector: Selector::default() };
    h.write(|c| create_group(c, &g)).unwrap();
    h.write(|c| update_group(c, &g, &sel(&["other"], &[], &[]))).unwrap();
    assert!(matches!(h.write(|c| update_group(c, &g, &sel(&["mine"], &[], &[]))), Err(RoutesError::Changed)));
    assert_eq!(list_groups(&h).unwrap()[0].selector, sel(&["other"], &[], &[]));
}

#[test]
fn group_used_by_routes_cannot_be_deleted() {
    let mut h = Home::new("inuse");
    h.write(|c| create_group(c, &Group { name: "g".into(), selector: Selector::default() })).unwrap();
    for r in ["r2", "r1"] {
        h.write(|c| create_route(c, r, &routes::Target::Group("g".into()), &settings())).unwrap();
    }
    h.write(|c| create_route(c, "tags", &tagged(&["g"]), &settings())).unwrap();
    let e = h.write(|c| delete_group(c, "g")).unwrap_err();
    assert!(e.to_string().contains("r1, r2"), "{e}");
    assert!(matches!(e, RoutesError::GroupInUse { routes, .. } if routes == ["r1", "r2"]));
    assert_eq!(h.count("groups"), 1);
}

// ---------------------------------------------------------------- T1 route

#[test]
fn routes_round_trip_all_settings() {
    let mut h = Home::new("routes");
    for (name, rec) in [("c", Some(false)), ("a", None), ("b", Some(true))] {
        let s = RouteSettings { mode: Mode::Chat, tags: v(&["t"]), record_context: rec, budget_precheck: rec.is_some() };
        h.write(|c| create_route(c, name, &tagged(&["x"]), &s)).unwrap();
    }
    let got: Vec<_> = list_routes(&h).unwrap().into_iter().map(|r| (r.name, r.settings.record_context, r.settings.budget_precheck)).collect();
    assert_eq!(got, vec![("a".into(), None, false), ("b".into(), Some(true), true), ("c".into(), Some(false), true)]);
    let r = load_route(&h, "a").unwrap();
    assert_eq!((r.target, r.settings.mode, r.settings.tags, r.targets), (tagged(&["x"]), Mode::Chat, v(&["t"]), vec![]));
    assert!(matches!(load_route(&h, "zz"), Err(RoutesError::NotFound(_))));
}

#[test]
fn create_route_errors() {
    let mut h = Home::new("routeerr");
    h.write(|c| create_route(c, "r", &tagged(&[]), &settings())).unwrap();
    assert!(matches!(h.write(|c| create_route(c, "r", &tagged(&[]), &settings())), Err(RoutesError::Exists(_))));
    assert!(matches!(h.write(|c| create_route(c, "a:b", &tagged(&[]), &settings())), Err(RoutesError::Invalid(_))));
    let missing = routes::Target::Group("nope".into());
    assert!(matches!(h.write(|c| create_route(c, "x", &missing, &settings())), Err(RoutesError::Invalid(_))));
    let bad_tag = RouteSettings { tags: v(&[""]), ..settings() };
    assert!(matches!(h.write(|c| create_route(c, "x", &tagged(&[]), &bad_tag)), Err(RoutesError::Invalid(_))));
    assert_eq!(h.count("routes"), 1);
}

#[test]
fn save_route_writes_settings_and_order_together() {
    let mut h = Home::new("save");
    for id in ["a", "b", "c"] {
        h.member(id, "api", &["x"]);
    }
    h.write(|c| create_route(c, "r", &tagged(&["x"]), &settings())).unwrap();
    let base = load_route(&h, "r").unwrap();
    let s = RouteSettings { mode: Mode::Chat, tags: v(&["n"]), record_context: Some(false), budget_precheck: true };
    let top = OrderEntry { deployment: "c".into(), effort: Some(Effort::High), weight: Weight::Low };
    h.write(|c| save_route(c, &base, &s, Some(&[vec![top], vec![entry("b"), entry("a")]]))).unwrap();
    let r = load_route(&h, "r").unwrap();
    assert_eq!(r.settings, s);
    let t = |d: &str, slot, position, effort, weight| RouteTarget { deployment: d.into(), slot, position, effort, weight };
    assert_eq!(
        r.targets,
        vec![
            t("c", 1, 0, Some(Effort::High), Weight::Low),
            t("b", 2, 0, None, Weight::Medium),
            t("a", 2, 1, None, Weight::Medium)
        ]
    );
    // 只改設定時順序保留;空清單等同還原預設(4.3.4)
    h.write(|c| save_route(c, &r, &settings(), None)).unwrap();
    let r2 = load_route(&h, "r").unwrap();
    assert_eq!((r2.targets.len(), &r2.settings), (3, &settings()));
    h.write(|c| save_route(c, &r2, &settings(), Some(&[]))).unwrap();
    assert_eq!(h.count("route_targets"), 0);
}

#[test]
fn rejected_saves_leave_the_route_untouched() {
    let mut h = Home::new("reject");
    h.member("in", "api", &["x"]);
    h.member("out", "api", &["y"]);
    h.write(|c| create_route(c, "r", &tagged(&["x"]), &settings())).unwrap();
    let first = load_route(&h, "r").unwrap();
    h.write(|c| save_route(c, &first, &settings(), Some(&[vec![entry("in")]]))).unwrap();
    let base = load_route(&h, "r").unwrap();
    let chat = RouteSettings { mode: Mode::Chat, ..settings() };

    let e = h.write(|c| save_route(c, &base, &chat, Some(&[vec![entry("in"), entry("out"), entry("ghost")]]))).unwrap_err();
    assert!(matches!(&e, RoutesError::NotInTarget(ids) if ids == &["out", "ghost"]), "{e:?}");
    let e = h.write(|c| save_route(c, &base, &chat, Some(&[vec![entry("in")], vec![entry("in")]]))).unwrap_err();
    assert!(matches!(e, RoutesError::Invalid(_)), "重複成員");
    let e = h.write(|c| save_route(c, &base, &chat, Some(&[vec![]]))).unwrap_err();
    assert!(matches!(e, RoutesError::Invalid(_)), "空 slot");
    assert_eq!(load_route(&h, "r").unwrap(), base);

    // 設定、順序任一在別處變更都不覆蓋
    h.execute("UPDATE routes SET budget_precheck = 1", []).unwrap();
    assert!(matches!(h.write(|c| save_route(c, &base, &chat, None)), Err(RoutesError::Changed)));
    h.execute("UPDATE routes SET budget_precheck = 0", []).unwrap();
    h.execute("UPDATE route_targets SET weight = 'high'", []).unwrap();
    assert!(matches!(h.write(|c| save_route(c, &base, &chat, None)), Err(RoutesError::Changed)));
    h.execute("DELETE FROM routes", []).unwrap();
    assert!(matches!(h.write(|c| save_route(c, &base, &chat, None)), Err(RoutesError::NotFound(_))));
}

#[test]
fn deleting_a_route_drops_its_order_and_keeps_the_ledger() {
    let mut h = Home::new("delete");
    h.member("a", "api", &["x"]);
    h.write(|c| create_route(c, "r", &tagged(&["x"]), &settings())).unwrap();
    let base = load_route(&h, "r").unwrap();
    h.write(|c| save_route(c, &base, &settings(), Some(&[vec![entry("a")]]))).unwrap();
    h.execute("INSERT INTO usage_ledger (ts, route_name, status) VALUES ('2026-12-07T00:00:00Z', 'r', 'ok')", []).unwrap();
    h.write(|c| delete_route(c, "r")).unwrap();
    assert_eq!((h.count("routes"), h.count("route_targets"), h.count("usage_ledger")), (0, 0, 1));
    assert!(matches!(h.write(|c| delete_route(c, "r")), Err(RoutesError::NotFound(_))));
}

#[test]
fn corrupt_rows_are_reported_without_their_content() {
    let h = Home::new("corrupt");
    h.execute_batch("INSERT INTO groups VALUES ('g', 'sk-fake-content'); INSERT INTO routes (name, target) VALUES ('r', '{\"x\": 1}');")
        .unwrap();
    for e in [list_groups(&h).unwrap_err(), list_routes(&h).unwrap_err()] {
        assert!(matches!(e, RoutesError::Corrupt(_)));
        assert!(!e.to_string().contains("sk-fake"), "{e}");
    }
}

// ---------------------------------------------------------------- T2 選擇器與靜態順序

fn preview(h: &Home, s: Selector) -> Vec<String> {
    preview_members(h, &s).unwrap().into_iter().map(|m| m.id).collect()
}

/// `slot:成員(未排序加 *),…`,便於對照。
fn plan(h: &Home, r: &Route) -> Vec<String> {
    let mark = |e: &PlannedEntry| format!("{}{}", e.member.id, if e.unsorted { "*" } else { "" });
    effective_order(h, r)
        .unwrap()
        .iter()
        .map(|s| format!("{}:{}", s.number, s.entries.iter().map(mark).collect::<Vec<_>>().join(",")))
        .collect()
}

#[test]
fn selector_matching() {
    let h = Home::new("selector");
    h.member("ab", "api", &["a", "b"]);
    h.member("a", "api", &["a"]);
    h.member("c", "cli", &["c"]);
    h.member("bare", "local", &[]);
    h.execute("UPDATE deployments SET enabled = 0 WHERE id = 'a'", []).unwrap();
    assert_eq!(preview(&h, Selector::default()), ["a", "ab", "bare", "c"], "空選擇器符合全部,含停用");
    assert_eq!(preview(&h, sel(&["a", "b"], &[], &[])), ["ab"]);
    assert_eq!(preview(&h, sel(&[], &["b", "c"], &[])), ["ab", "c"]);
    assert_eq!(preview(&h, sel(&[], &[], &["a"])), ["bare", "c"]);
    assert_eq!(preview(&h, sel(&["a"], &["a", "c"], &["b"])), ["a"]);
    assert!(!preview_members(&h, &sel(&["a"], &[], &["b"])).unwrap()[0].enabled);
}

#[test]
fn default_tiers_have_fixed_numbers() {
    let mut h = Home::new("tiers");
    for (id, kind) in [("l2", "local"), ("l1", "local"), ("p2", "api"), ("p1", "api")] {
        h.member(id, kind, &["x"]);
    }
    h.write(|c| create_route(c, "r", &tagged(&["x"]), &settings())).unwrap();
    let mut r = load_route(&h, "r").unwrap();
    assert_eq!(plan(&h, &r), ["2:p1,p2", "3:l1", "4:l2"], "沒有 cli 時 api 仍為 slot 2");
    h.member("c", "cli", &["x"]);
    assert_eq!(plan(&h, &r), ["1:c", "2:p1,p2", "3:l1", "4:l2"]);
    r.settings.mode = Mode::Chat;
    assert_eq!(plan(&h, &r), ["2:p1,p2", "3:l1", "4:l2"], "chat 排除 cli,編號不變");
}

#[test]
fn unsorted_members_follow_the_manual_slots() {
    let mut h = Home::new("manual");
    for (id, kind) in [("a", "api"), ("b", "api"), ("c", "cli"), ("l", "local"), ("stale", "api")] {
        h.member(id, kind, &["x"]);
    }
    h.write(|c| create_route(c, "r", &tagged(&["x"]), &settings())).unwrap();
    let base = load_route(&h, "r").unwrap();
    let top = OrderEntry { deployment: "b".into(), effort: Some(Effort::Max), weight: Weight::High };
    h.write(|c| save_route(c, &base, &settings(), Some(&[vec![entry("c")], vec![top], vec![entry("stale")]]))).unwrap();
    h.execute("DELETE FROM deployment_tags WHERE deployment_id = 'stale'", []).unwrap();
    let mut r = load_route(&h, "r").unwrap();
    assert_eq!(plan(&h, &r), ["1:c", "2:b", "5:a*", "6:l*"], "已不屬於目標者不輸出,但仍佔最大 slot");
    let b = &effective_order(&h, &r).unwrap()[1].entries[0];
    assert_eq!((b.effort, b.weight), (Some(Effort::Max), Weight::High));
    r.settings.mode = Mode::Chat;
    assert_eq!(plan(&h, &r), ["2:b", "5:a*", "6:l*"]);
}

#[test]
fn group_target_follows_the_group_and_a_missing_group_is_empty() {
    let mut h = Home::new("grouptarget");
    h.member("a", "api", &["x"]);
    h.member("b", "api", &["y"]);
    let g = Group { name: "g".into(), selector: sel(&["x"], &[], &[]) };
    h.write(|c| create_group(c, &g)).unwrap();
    h.write(|c| create_route(c, "r", &routes::Target::Group("g".into()), &settings())).unwrap();
    let r = load_route(&h, "r").unwrap();
    assert_eq!(plan(&h, &r), ["2:a"]);
    h.write(|c| update_group(c, &g, &sel(&["y"], &[], &[]))).unwrap();
    assert_eq!(plan(&h, &r), ["2:b"]);
    h.execute("DELETE FROM groups", []).unwrap();
    assert!(plan(&h, &r).is_empty());
}

// ---------------------------------------------------------------- T4 成員狀態與 dry-run

use spillway_core::time::{OffsetDateTime, format_description::well_known::Rfc3339};

const NOW: &str = "2026-12-08T10:00:00Z";

fn at(s: &str) -> OffsetDateTime {
    OffsetDateTime::parse(s, &Rfc3339).unwrap()
}

/// 固定的亂數序列;用完即 panic,順便驗證消耗的次數。
fn seq(values: &[f64]) -> impl FnMut() -> f64 {
    let mut it = values.iter().copied();
    move || it.next().expect("亂數用太多次")
}

fn order_of(d: &DryRun) -> Vec<String> {
    d.slots
        .iter()
        .map(|s| format!("{}:{}", s.number, s.entries.iter().map(|e| e.deployment.as_str()).collect::<Vec<_>>().join(",")))
        .collect()
}

fn budget(h: &Home, id: &str, limit: f64, spent: f64) {
    h.execute("INSERT INTO budgets (deployment_id, type, limit_amount) VALUES (?1, 'usd', ?2)", (id, limit)).unwrap();
    h.execute("INSERT INTO usage_ledger (ts, deployment_id, cost_usd, status) VALUES (?1, ?2, ?3, 'ok')", (NOW, id, spent)).unwrap();
}

fn weighted(id: &str, weight: Weight) -> OrderEntry {
    OrderEntry { deployment: id.into(), effort: None, weight }
}

/// 一條 task route,目標是 tag x。
fn route_with(h: &mut Home, order: &[Vec<OrderEntry>]) {
    h.write(|c| create_route(c, "r", &tagged(&["x"]), &settings())).unwrap();
    let base = load_route(h, "r").unwrap();
    h.write(|c| save_route(c, &base, &settings(), Some(order))).unwrap();
}

#[test]
fn member_status_lists_efforts_and_quota() {
    let h = Home::new("status");
    h.member("a", "api", &[]);
    h.member("b", "local", &[]);
    h.execute(r#"UPDATE deployments SET capabilities = '{"efforts": ["high", "weird", "low"], "ctx": 10}' WHERE id = 'a'"#, []).unwrap();
    budget(&h, "a", 10.0, 4.0);
    let got = member_status(&h, at(NOW)).unwrap();
    assert_eq!(got[0].efforts, [Effort::High, Effort::Low]);
    assert_eq!(got[0].quota.remaining, Some(6.0));
    assert_eq!((got[1].quota.id.as_str(), got[1].quota.unlimited, got[1].efforts.len()), ("b", true, 0));
}

#[test]
fn dry_run_gives_the_first_matching_exclusion() {
    let mut h = Home::new("excluded");
    for id in ["ok", "off", "tiny", "fits", "cool", "spent", "both"] {
        h.member(id, "api", &["x"]);
    }
    h.member("cli", "cli", &["x"]);
    h.member("local", "local", &["x"]);
    h.execute_batch(
        r#"UPDATE deployments SET enabled = 0 WHERE id IN ('off', 'both');
           UPDATE deployments SET capabilities = '{"ctx": 4}' WHERE id IN ('tiny', 'both');
           UPDATE deployments SET capabilities = '{"ctx": 5}' WHERE id = 'fits';
           INSERT INTO cooldowns (deployment_id, exhausted_until, reason) VALUES
             ('cool', '2026-12-08T10:00:01Z', 'rate_limited'), ('ok', '2026-12-08T10:00:00Z', 'rate_limited'),
             ('local', '2026-12-09T00:00:00Z', 'rate_limited');"#,
    )
    .unwrap();
    budget(&h, "spent", 1.0, 1.0);
    budget(&h, "local", 1.0, 5.0);
    h.write(|c| create_route(c, "r", &tagged(&["x"]), &RouteSettings { mode: Mode::Chat, budget_precheck: true, ..settings() })).unwrap();
    let d = dry_run(&h, "r", at(NOW), &mut || 0.0).unwrap();
    let excluded: Vec<(&str, &str)> = d.excluded.iter().map(|(id, r)| (id.as_str(), r.as_str())).collect();
    assert_eq!(
        excluded,
        [
            ("both", "disabled"),
            ("cli", "mode_chat_excludes_cli"),
            ("cool", "cooling"),
            ("off", "disabled"),
            ("spent", "quota_exhausted"),
            ("tiny", "ctx_exceeded"),
        ]
    );
    assert_eq!(order_of(&d), ["2:fits,ok", "3:local"], "冷卻剛好到期可用;local 不看額度與冷卻");
    assert!(d.precheck_skipped);
    assert!(matches!(dry_run(&h, "none", at(NOW), &mut || 0.0), Err(RoutesError::NotFound(_))));
}

#[test]
fn dry_run_draws_by_weight_times_remaining_ratio() {
    let mut h = Home::new("draw");
    for id in ["a", "b", "c"] {
        h.member(id, "api", &["x"]);
    }
    h.member("l", "local", &["x"]);
    budget(&h, "b", 10.0, 5.0);
    // 權重 a = 1、b = 3 × 0.5 = 1.5、c = 2;local 一律排在雲端成員之後
    let slot = vec![weighted("l", Weight::High), weighted("a", Weight::Low), weighted("b", Weight::High), weighted("c", Weight::Medium)];
    route_with(&mut h, &[slot]);
    let run = |r: &[f64]| order_of(&dry_run(&h, "r", at(NOW), &mut seq(r)).unwrap()).remove(0);
    assert_eq!(run(&[0.0, 0.0, 0.0]), "1:a,b,c,l");
    assert_eq!(run(&[0.22, 0.0, 0.0]), "1:a,b,c,l", "0.99 < 1");
    assert_eq!(run(&[0.23, 0.0, 0.0]), "1:b,a,c,l", "1.035 落在 b");
    assert_eq!(run(&[0.56, 0.4, 0.0]), "1:c,b,a,l", "2.52 落在 c;剩 a、b 重抽,2.5 × 0.4 = 1.0 不小於 a 的 1,落在 b");
}

#[test]
fn high_to_low_is_three_to_one() {
    let mut h = Home::new("ac4");
    h.member("a", "api", &["x"]);
    h.member("b", "api", &["x"]);
    route_with(&mut h, &[vec![weighted("a", Weight::High), weighted("b", Weight::Low)]]);
    let first_a = |rng: &mut dyn FnMut() -> f64| {
        (0..400).filter(|_| dry_run(&h, "r", at(NOW), rng).unwrap().first() == Some("a")).count()
    };
    let mut n = 0u32;
    let spread = first_a(&mut || {
        n += 1;
        f64::from(n) * 0.618_033_988_749_894_9 % 1.0
    });
    assert!((280..=320).contains(&spread), "{spread}");
    let random: Vec<f64> = (0..1000).map(|_| random_unit()).collect();
    assert!(random.iter().all(|r| (0.0..1.0).contains(r)));
    let mean = random.iter().sum::<f64>() / 1000.0;
    assert!((0.4..0.6).contains(&mean), "{mean}");
}

#[test]
fn output_estimate_uses_the_last_fifty_ok_rows() {
    let mut h = Home::new("p50");
    for id in ["few", "many"] {
        h.member(id, "api", &["x"]);
    }
    route_with(&mut h, &[vec![entry("few")], vec![entry("many")]]);
    let row = |id: &str, route: &str, status: &str, out: Option<i64>| {
        h.execute(
            "INSERT INTO usage_ledger (ts, route_name, deployment_id, status, tokens_out) VALUES (?1, ?2, ?3, ?4, ?5)",
            (NOW, route, id, status, out),
        )
        .unwrap();
    };
    for n in 1..=4 {
        row("few", "r", "ok", Some(n));
    }
    for _ in 0..10 {
        row("many", "r", "ok", Some(99_999)); // 比最近 50 筆舊
    }
    for n in 1..=50 {
        row("many", "r", "ok", Some(n * 10));
        row("many", "r", "ok", None);
        row("many", "r", "error", Some(1));
        row("many", "other", "ok", Some(1));
    }
    let before: i64 = h.query_row("SELECT total_changes()", [], |r| r.get(0)).unwrap();
    let d = dry_run(&h, "r", at(NOW), &mut || 0.0).unwrap();
    let est: Vec<(i64, i64)> = d.slots.iter().map(|s| (s.entries[0].out_p50, s.entries[0].out_p90)).collect();
    assert_eq!(est, [(500, 2000), (250, 450)], "不足 5 筆用預設;50 筆取第 25、45 筆");
    let after: i64 = h.query_row("SELECT total_changes()", [], |r| r.get(0)).unwrap();
    assert_eq!(before, after, "dry-run 不寫入");
}

/// 手動量測(CHG-20261207-02 的效能項):100 個成員、10,000 列帳本時載入與試算的耗時。
#[test]
#[ignore = "手動量測,不作為通過條件"]
fn measure_load_and_dry_run() {
    let mut h = Home::new("perf");
    h.write(|c| {
        for n in 0..100 {
            c.execute("INSERT INTO deployments (id, model_name, kind, provider, model) VALUES (?1, 'm', 'api', 'p', 'x')", [format!("m{n:03}")])?;
            c.execute("INSERT INTO deployment_tags VALUES (?1, 'x')", [format!("m{n:03}")])?;
        }
        for n in 0..10_000 {
            c.execute(
                "INSERT INTO usage_ledger (ts, route_name, deployment_id, status, tokens_out, cost_usd) VALUES (?1, 'r', ?2, 'ok', ?3, 0.01)",
                (NOW, format!("m{:03}", n % 100), n),
            )?;
        }
        create_route(c, "r", &tagged(&["x"]), &settings())
    })
    .unwrap();
    let t = std::time::Instant::now();
    let r = load_route(&h, "r").unwrap();
    effective_order(&h, &r).unwrap();
    member_status(&h, at(NOW)).unwrap();
    let load = t.elapsed();
    let t = std::time::Instant::now();
    assert_eq!(dry_run(&h, "r", at(NOW), &mut random_unit).unwrap().slots[0].entries.len(), 100);
    println!("載入 {load:?},試算 {:?}", t.elapsed());
}

// ---------------------------------------------------------------- T3 與 Python 版的交叉測試(由 tests/parity/test_cross_routes.py 驅動)

use serde_json::{Value, json};

fn cross_env(name: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(name).map(Into::into)
}

fn list(x: &Value) -> Vec<String> {
    x.as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_owned()).collect()
}

fn selector_arg(x: &Value) -> Selector {
    Selector { all: list(&x["all"]), any: list(&x["any"]), none: list(&x["none"]) }
}

fn settings_arg(x: &Value) -> RouteSettings {
    RouteSettings {
        mode: Mode::parse(x["mode"].as_str().unwrap()).unwrap(),
        tags: list(&x["tags"]),
        record_context: x["record_context"].as_bool(),
        budget_precheck: x["budget_precheck"].as_bool().unwrap(),
    }
}

fn order_arg(x: &Value) -> Vec<Vec<OrderEntry>> {
    let one = |e: &Value| OrderEntry {
        deployment: e["deployment"].as_str().unwrap().into(),
        effort: e["effort"].as_str().map(|s| Effort::parse(s).unwrap()),
        weight: Weight::parse(e["weight"].as_str().unwrap()).unwrap(),
    };
    x.as_array().unwrap().iter().map(|s| s.as_array().unwrap().iter().map(one).collect()).collect()
}

fn apply(c: &Connection, op: &Value) -> RoutesResult<()> {
    let name = op["name"].as_str().unwrap();
    match op["op"].as_str().unwrap() {
        "create_group" => create_group(c, &Group { name: name.into(), selector: selector_arg(&op["selector"]) }),
        "update_group" => {
            let base = list_groups(c)?.into_iter().find(|g| g.name == name).unwrap();
            update_group(c, &base, &selector_arg(&op["selector"]))
        }
        "delete_group" => delete_group(c, name),
        "create_route" => {
            let t = &op["target"];
            let target = match t["group"].as_str() {
                Some(g) => routes::Target::Group(g.into()),
                None => routes::Target::Tags(selector_arg(&t["tags"])),
            };
            create_route(c, name, &target, &settings_arg(op))
        }
        "save_route" => {
            let order = (!op["order"].is_null()).then(|| order_arg(&op["order"]));
            save_route(c, &load_route(c, name)?, &settings_arg(op), order.as_deref())
        }
        "delete_route" => delete_route(c, name),
        other => panic!("未知的操作 {other}"),
    }
}

/// `SPILLWAY_CROSS_OPS` 的操作逐筆寫進 `SPILLWAY_CROSS_DB`,每筆一個交易。
#[test]
#[ignore = "由 tests/parity/test_cross_routes.py 以環境變數驅動"]
fn cross_apply() {
    let (Some(db_path), Some(ops)) = (cross_env("SPILLWAY_CROSS_DB"), cross_env("SPILLWAY_CROSS_OPS")) else { return };
    let mut conn = db::open(&db_path).unwrap();
    let ops: Value = serde_json::from_slice(&std::fs::read(ops).unwrap()).unwrap();
    for op in ops.as_array().unwrap() {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
        apply(&tx, op).unwrap_or_else(|e| panic!("{op}: {e}"));
        tx.commit().unwrap();
    }
}

/// 讀出 `SPILLWAY_CROSS_DB`,以管理 API 的欄位名寫到 `SPILLWAY_CROSS_OUT`。
#[test]
#[ignore = "由 tests/parity/test_cross_routes.py 以環境變數驅動"]
fn cross_dump() {
    let (Some(db_path), Some(out)) = (cross_env("SPILLWAY_CROSS_DB"), cross_env("SPILLWAY_CROSS_OUT")) else { return };
    let conn = db::open(&db_path).unwrap();
    let selector = |s: &Selector| json!({"all": s.all, "any": s.any, "none": s.none});
    let groups: Vec<Value> = list_groups(&conn)
        .unwrap()
        .iter()
        .map(|g| {
            let members: Vec<String> = preview_members(&conn, &g.selector).unwrap().into_iter().map(|m| m.id).collect();
            json!({"name": g.name, "selector": selector(&g.selector), "members": members})
        })
        .collect();
    let all = list_routes(&conn).unwrap();
    let route = |r: &Route| {
        let mut order: Vec<(i64, Vec<Value>)> = vec![];
        for t in &r.targets {
            if order.last().is_none_or(|(n, _)| *n != t.slot) {
                order.push((t.slot, vec![]));
            }
            let e = json!({"deployment": t.deployment, "effort": t.effort.map(Effort::as_str), "weight": t.weight.as_str()});
            order.last_mut().unwrap().1.push(e);
        }
        let target = match &r.target {
            routes::Target::Group(g) => json!({"group": g}),
            routes::Target::Tags(s) => json!({"tags": selector(s)}),
        };
        json!({"name": r.name, "target": target, "mode": r.settings.mode.as_str(), "tags": r.settings.tags,
               "record_context": r.settings.record_context, "budget_precheck": r.settings.budget_precheck,
               "order": order.into_iter().map(|(_, e)| e).collect::<Vec<_>>()})
    };
    let effective = |r: &Route| {
        let entry = |e: &PlannedEntry| {
            json!({"deployment": e.member.id, "effort": e.effort.map(Effort::as_str), "weight": e.weight.as_str(),
                   "unsorted": e.unsorted})
        };
        let slots: Vec<Value> = effective_order(&conn, r)
            .unwrap()
            .iter()
            .map(|s| json!({"slot": s.number, "entries": s.entries.iter().map(entry).collect::<Vec<_>>()}))
            .collect();
        json!({"route": r.name, "mode": r.settings.mode.as_str(),
               "ordered": if r.targets.is_empty() { "default" } else { "manual" }, "slots": slots})
    };
    let dump = json!({"groups": groups, "routes": all.iter().map(route).collect::<Vec<_>>(),
                      "effective": all.iter().map(effective).collect::<Vec<_>>()});
    std::fs::write(out, dump.to_string()).unwrap();
}

/// 把 `a<字元>` 可作為群組名稱、route 名稱的字元碼位寫到 `SPILLWAY_CROSS_OUT`。
#[test]
#[ignore = "由 tests/parity/test_cross_routes.py 以環境變數驅動"]
fn cross_accepted_chars() {
    let Some(out) = cross_env("SPILLWAY_CROSS_OUT") else { return };
    let accepted = |problem: fn(&str) -> Option<&'static str>| -> Vec<u32> {
        ('\0'..=char::MAX).filter(|c| problem(&format!("a{c}")).is_none()).map(u32::from).collect()
    };
    let v = json!({"group": accepted(group_name_problem), "route": accepted(route_name_problem)});
    std::fs::write(out, v.to_string()).unwrap();
}

/// 以 `SPILLWAY_CROSS_NOW` 試算全部 route,結果寫到 `SPILLWAY_CROSS_OUT`(slot 內依 id 排序,抽選順序不比)。
#[test]
#[ignore = "由 tests/parity/test_cross_routes.py 以環境變數驅動"]
fn cross_dry_run() {
    let (Some(db_path), Some(out)) = (cross_env("SPILLWAY_CROSS_DB"), cross_env("SPILLWAY_CROSS_OUT")) else { return };
    let now = at(&std::env::var("SPILLWAY_CROSS_NOW").unwrap());
    let conn = db::open(&db_path).unwrap();
    let mut all = serde_json::Map::new();
    for r in list_routes(&conn).unwrap() {
        let d = dry_run(&conn, &r.name, now, &mut random_unit).unwrap();
        let slots: Vec<Value> = d
            .slots
            .iter()
            .map(|s| {
                let mut e: Vec<(&str, bool, i64, i64)> =
                    s.entries.iter().map(|e| (e.deployment.as_str(), e.unsorted, e.out_p50, e.out_p90)).collect();
                e.sort_unstable();
                json!([s.number, e])
            })
            .collect();
        let excluded: Vec<(&str, &str)> = d.excluded.iter().map(|(id, r)| (id.as_str(), r.as_str())).collect();
        all.insert(r.name, json!({"slots": slots, "excluded": excluded}));
    }
    std::fs::write(out, Value::Object(all).to_string()).unwrap();
}

// ---------------------------------------------------------------- 匯入用(CHG-20261207-05)

fn target_row(id: &str, slot: i64, position: i64, weight: Weight) -> RouteTarget {
    RouteTarget { deployment: id.into(), slot, position, effort: None, weight }
}

fn route_of(name: &str, target: routes::Target, targets: Vec<RouteTarget>) -> Route {
    Route { name: name.into(), target, settings: settings(), targets }
}

#[test]
fn upsert_group_creates_or_replaces_the_selector() {
    let mut h = Home::new("upsert-group");
    h.write(|c| upsert_group(c, &Group { name: "g".into(), selector: sel(&["a"], &[], &[]) })).unwrap();
    h.write(|c| upsert_group(c, &Group { name: "g".into(), selector: sel(&[], &["中文"], &["x"]) })).unwrap();
    assert_eq!(h.text("SELECT selector FROM groups"), r#"{"all": [], "any": ["中文"], "none": ["x"]}"#);
    assert_eq!(h.count("groups"), 1);
    for bad in [Group { name: "all".into(), selector: sel(&[], &[], &[]) }, Group { name: "h".into(), selector: sel(&[""], &[], &[]) }] {
        assert!(matches!(h.write(|c| upsert_group(c, &bad)), Err(RoutesError::Invalid(_))), "{bad:?}");
    }
    assert_eq!(h.count("groups"), 1);
}

#[test]
fn upsert_route_replaces_the_target_settings_and_order() {
    let mut h = Home::new("upsert-route");
    for id in ["a", "b", "c"] {
        h.member(id, "api", &["t"]);
    }
    h.write(|c| create_route(c, "r", &tagged(&["t"]), &settings())).unwrap();
    h.write(|c| save_route(c, &load_route(c, "r")?, &settings(), Some(&[vec![entry("a")], vec![entry("b")]]))).unwrap();

    // 目標改成尚不存在的群組,順序取代;群組是否存在由匯入在最後檢查
    let s = RouteSettings { mode: Mode::Chat, tags: v(&["z", "y"]), record_context: Some(false), budget_precheck: true };
    let next = Route {
        settings: s.clone(),
        ..route_of("r", routes::Target::Group("later".into()), vec![target_row("c", 1, 0, Weight::High), target_row("a", 1, 1, Weight::Low)])
    };
    h.write(|c| upsert_route(c, &next)).unwrap();
    let got = h.write(|c| load_route(c, "r")).unwrap();
    assert_eq!(got, next);
    assert_eq!(h.text("SELECT target FROM routes"), r#"{"group": "later"}"#);
    assert_eq!(h.text("SELECT tags FROM routes"), r#"["z", "y"]"#);

    // 不在目標內的成員也接受(與 Python 版匯入相同);空清單清除順序
    h.write(|c| upsert_route(c, &route_of("r", tagged(&["none-has-this"]), vec![target_row("b", 1, 0, Weight::Medium)]))).unwrap();
    assert_eq!(h.count("route_targets"), 1);
    h.write(|c| upsert_route(c, &route_of("r", tagged(&["t"]), vec![]))).unwrap();
    assert_eq!(h.count("route_targets"), 0);

    // 新建
    h.write(|c| upsert_route(c, &route_of("new", tagged(&[]), vec![target_row("a", 1, 0, Weight::Medium)]))).unwrap();
    assert_eq!(h.count("routes"), 2);
}

#[test]
fn upsert_route_errors_leave_the_route_untouched() {
    let mut h = Home::new("upsert-route-errors");
    h.member("a", "api", &[]);
    let base = route_of("r", tagged(&[]), vec![target_row("a", 1, 0, Weight::Medium)]);
    h.write(|c| upsert_route(c, &base)).unwrap();
    let cases = [
        (route_of("r", tagged(&[]), vec![target_row("ghost", 1, 0, Weight::Medium)]), "成員 ghost 不存在"),
        (route_of("r", tagged(&[]), vec![target_row("a", 1, 0, Weight::Medium), target_row("a", 2, 0, Weight::Low)]), "成員 a 重複出現"),
        (route_of("r", routes::Target::Tags(sel(&[""], &[], &[])), vec![]), "每個 tag 須為 1–200 字"),
        (route_of("a b", tagged(&[]), vec![]), "route 名稱不可含空白、/ 或 :"),
        (Route { settings: RouteSettings { tags: v(&[""]), ..settings() }, ..route_of("r", tagged(&[]), vec![]) }, "每個 tag 須為 1–200 字"),
    ];
    for (route, why) in cases {
        match h.write(|c| upsert_route(c, &route)) {
            Err(RoutesError::Invalid(m)) => assert_eq!(m, why),
            other => panic!("{route:?}: {other:?}"),
        }
    }
    assert_eq!(h.write(|c| list_routes(c)).unwrap(), [base]);
}

#[test]
fn the_shared_checks_are_public() {
    assert!(check_selector(&sel(&["a"], &["b"], &["c"])).is_ok());
    assert!(matches!(check_selector(&sel(&[], &[], &[&"x".repeat(201)])), Err(RoutesError::Invalid(_))));
    assert!(check_tags(&v(&["a"])).is_ok() && check_tags(&v(&[""])).is_err());
}

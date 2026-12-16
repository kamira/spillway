//! CHG-20261207-03 T1–T4:`store::mcp`(設定輸出、介面目錄、合併計畫與寫入)。只用暫存目錄,不碰真實的專案或用戶端設定檔。

use serde_json::{Value, json};
use spillway_core::db;
use spillway_core::store::mcp::{self, Format, Scope, Severity, StdioCommand, Tool};

fn cmd() -> StdioCommand {
    StdioCommand { command: "/usr/local/bin/spillway".into(), args_prefix: vec![] }
}

fn contents(tool: Tool, group: &str) -> Vec<String> {
    mcp::config(tool, group, 8787, &cmd()).variants.into_iter().map(|v| v.content).collect()
}

fn fresh(tag: &str) -> (std::path::PathBuf, spillway_core::rusqlite::Connection) {
    let d = std::env::temp_dir().join(format!("spillway-mcp-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let conn = db::open(&d.join(db::DB_FILENAME)).unwrap();
    (d, conn)
}

// ---------------------------------------------------------------- T1 設定輸出

/// spec 8.2.4 的範例區塊:「每段程式碼區塊即該 variant 的 content 全文」。
fn spec_blocks() -> Vec<String> {
    let spec = include_str!("../../../../docs/spec.md").replace("\r\n", "\n");
    let from = spec.find("`claude-code variants[0]`").unwrap();
    let to = spec[from..].find("每段程式碼區塊即").unwrap() + from;
    let mut out = Vec::new();
    let mut cur: Option<Vec<&str>> = None;
    for l in spec[from..to].lines() {
        match (&mut cur, l.starts_with("```")) {
            (None, true) => cur = Some(Vec::new()),
            (Some(b), true) => {
                out.push(b.join("\n"));
                cur = None;
            }
            (Some(b), false) => b.push(l),
            (None, false) => {}
        }
    }
    out
}

#[test]
fn config_matches_every_example_in_spec_8_2_4() {
    let b = spec_blocks();
    assert_eq!(b.len(), 10, "spec 的範例區塊數改變");
    assert_eq!(contents(Tool::ClaudeCode, "coding"), [b[0].clone(), b[1].clone()]);
    assert_eq!(contents(Tool::Codex, "coding"), [b[2].clone(), b[3].clone()]);
    assert_eq!(contents(Tool::Cursor, "coding"), [b[4].clone(), b[4].clone()]);
    assert_eq!(contents(Tool::Gemini, "coding"), [b[5].clone(), b[6].clone()]);
    assert_eq!(contents(Tool::Stdio, "coding"), [b[7].clone(), b[8].clone(), b[9].clone(), b[6].clone()]);
}

#[test]
fn variants_carry_scope_format_and_path() {
    let c = mcp::config(Tool::Cursor, "coding", 8787, &cmd());
    assert_eq!(c.env, ["SPILLWAY_TOKEN"]);
    let v = &c.variants[1];
    assert_eq!((v.label, v.scope, v.format), ("專案 .cursor/mcp.json", Scope::Project, Format::Json));
    assert_eq!((v.path, v.filename), (Some(".cursor/mcp.json"), Some("mcp.json")));
    let c = mcp::config(Tool::Codex, "coding", 8787, &cmd());
    assert_eq!((c.variants[0].format, c.variants[1].format), (Format::Toml, Format::Command));
    assert_eq!((c.variants[1].path, c.variants[1].filename), (None, None));
}

#[test]
fn notes_name_the_stdio_command() {
    let c = StdioCommand { command: "/opt/python".into(), args_prefix: vec!["-m".into(), "spillway".into()] };
    let notes = mcp::config(Tool::Gemini, "coding", 8787, &c).notes;
    assert_eq!((notes[0].severity, notes[1].severity), (Severity::Warn, Severity::Info));
    assert!(notes[1].text.contains("(/opt/python -m spillway)"), "{}", notes[1].text);
}

#[test]
fn group_names_are_escaped_per_format() {
    let g = "中'\"\\<&>";
    let name = format!("spillway-{g}");
    let url = "http://127.0.0.1:8787/mcp/%E4%B8%AD%27%22%5C%3C%26%3E";
    let claude = contents(Tool::ClaudeCode, g);
    assert!(claude[0].contains(r#""spillway-\u4e2d\u0027\"\\\u003c\u0026\u003e": {"#), "{}", claude[0]);
    let v: Value = serde_json::from_str(&claude[0]).unwrap();
    assert_eq!(v["mcpServers"][&name]["url"], url);
    assert!(claude[1].starts_with(&format!(r#"claude mcp add --transport http 'spillway-中'"'"'"\<&>' {url} "#)), "{}", claude[1]);
    assert!(contents(Tool::Codex, g)[0].starts_with(r#"[mcp_servers."spillway-中'\"\\<&>"]"#));
}

#[test]
fn windows_command_path_is_escaped() {
    let c = StdioCommand { command: r"C:\Program Files\Spillway\spillway-rs.exe".into(), args_prefix: vec![] };
    let vs = mcp::config(Tool::Stdio, "coding", 9001, &c).variants;
    let v: Value = serde_json::from_str(&vs[0].content).unwrap();
    assert_eq!(v["mcpServers"]["spillway-coding"]["command"], c.command);
    assert_eq!(v["mcpServers"]["spillway-coding"]["args"], json!(["mcp-stdio", "--group", "coding", "--port", "9001"]));
    assert!(vs[2].content.contains(r#"command = "C:\\Program Files\\Spillway\\spillway-rs.exe""#));
}

// ---------------------------------------------------------------- T2 介面目錄

fn seed(conn: &spillway_core::rusqlite::Connection) {
    conn.execute_batch(
        r#"INSERT INTO groups (name, selector) VALUES ('coding', '{}'), ('empty', '{}');
           INSERT INTO routes (name, target, mode) VALUES ('review', '{"group": "coding"}', 'task'),
             ('build', '{"group": "coding"}', 'chat'), ('other', '{"tags": {"all": ["a"]}}', 'chat');"#,
    )
    .unwrap();
}

#[test]
fn catalog_lists_only_routes_of_the_group() {
    let (d, conn) = fresh("catalog");
    seed(&conn);
    let routes = |g: &str| mcp::catalog(&conn, g, 8787, "spillway").unwrap()["tools"][0]["inputSchema"]["properties"]["route"]["enum"].clone();
    assert_eq!(routes("coding"), json!(["build", "review"]));
    assert_eq!(routes("all"), json!(["build", "other", "review"]));
    assert_eq!(routes("empty"), Value::Null, "沒有 route 時不設 enum");
    let gone = mcp::catalog(&conn, "gone", 8787, "spillway").unwrap();
    assert_eq!(gone["tools"], json!([]), "群組不存在時沒有工具");
    drop(conn);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn catalog_has_four_sections_and_only_mcp() {
    let (d, conn) = fresh("sections");
    seed(&conn);
    let c = mcp::catalog(&conn, "coding", 9001, "spillway-rs").unwrap();
    assert_eq!(c["connection"]["url"], "http://127.0.0.1:9001/mcp/coding");
    assert_eq!(c["connection"]["groups"][0]["name"], "all");
    assert_eq!(c["connection"]["stdio"]["command"], "spillway-rs");
    let names: Vec<_> = c["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["ask", "list_routes", "quota_status"]);
    assert_eq!(c["notifications"][0]["method"], "notifications/tools/list_changed");
    for k in ["http", "tool", "sdk_transport"] {
        assert!(!c["errors"][k].as_array().unwrap().is_empty(), "{k}");
    }
    let paused: Vec<_> = c["errors"]["http"].as_array().unwrap().iter().filter(|e| e["code"] == "gateway_paused").collect();
    assert_eq!(paused.len(), 1, "CHG-20261216-01 F6:介面參考列出暫停時的錯誤碼");
    assert_eq!(paused[0]["status"], 503);
    let text = c.to_string();
    assert!(!text.contains("/api/") && !text.contains("/v1"), "只列 MCP 介面(AC-22)");
    drop(conn);
    std::fs::remove_dir_all(&d).ok();
}

// ---------------------------------------------------------------- T3 與 Python 版比對

/// 由 `tests/parity/test_cross_mcp.py` 驅動;單獨執行時沒有環境變數,直接通過。`SPILLWAY_CROSS_EXPECT` 是 Python 版
/// `/api/mcp/config`(5 種工具 × 各群組)與 `/api/mcp/catalog` 的回應,`SPILLWAY_CROSS_DB` 是同一個資料庫。
#[test]
#[ignore = "由 tests/parity/test_cross_mcp.py 以環境變數驅動"]
fn cross_matches_python_output() {
    let (Some(db_path), Some(expect)) = (std::env::var_os("SPILLWAY_CROSS_DB"), std::env::var_os("SPILLWAY_CROSS_EXPECT"))
    else {
        return;
    };
    let conn = db::open(std::path::Path::new(&db_path)).unwrap();
    let want: Value = serde_json::from_str(&std::fs::read_to_string(expect).unwrap()).unwrap();
    let port = want["port"].as_u64().unwrap() as u16;
    let stdio = StdioCommand {
        command: want["command"].as_str().unwrap().to_owned(),
        args_prefix: serde_json::from_value(want["args_prefix"].clone()).unwrap(),
    };
    let configs = want["configs"].as_array().unwrap();
    assert!(configs.len() >= 5 * 4);
    for w in configs {
        let group = w["group"].as_str().unwrap();
        assert!(mcp::group_exists(&conn, group).unwrap(), "{group}");
        let tool = Tool::ALL.into_iter().find(|t| t.key() == w["tool"]).unwrap();
        let c = mcp::config(tool, group, port, &stdio);
        let variants: Vec<Value> = c
            .variants
            .iter()
            .map(|v| {
                json!({
                    "label": v.label,
                    "scope": match v.scope { Scope::User => "user", Scope::Project => "project" },
                    "format": match v.format { Format::Command => "command", Format::Json => "json", Format::Toml => "toml" },
                    "path": v.path, "filename": v.filename, "content": v.content,
                })
            })
            .collect();
        let notes: Vec<Value> = c
            .notes
            .iter()
            .map(|n| json!({"severity": match n.severity { Severity::Info => "info", Severity::Warn => "warn" }, "text": n.text}))
            .collect();
        let got = json!({"group": group, "tool": tool.key(), "variants": variants, "env": c.env, "notes": notes});
        assert_eq!(&got, w, "{group} {}", tool.key());
    }
    let catalogs = want["catalogs"].as_object().unwrap();
    assert!(catalogs.len() >= 4);
    for (group, w) in catalogs {
        // stdio 的執行檔名稱是允許差異(spec 15.11):兩側用同一個名稱比對其餘內容
        let mut got = mcp::catalog(&conn, group, port, "spillway").unwrap();
        // 僅 Rust 版的錯誤碼(CHG-20261216-01 決策 7):Python 版沒有暫停,比對前移除
        got["errors"]["http"].as_array_mut().unwrap().retain(|e| e["code"] != "gateway_paused");
        assert_eq!(&got, w, "{group}");
    }
}

// ---------------------------------------------------------------- T4 合併計畫與寫入

use spillway_core::store::mcp::{DiffKind, Variant, WriteError, WritePlan};
use std::path::{Path, PathBuf};

const SECRET: &str = "sk-test-other-server-0000";

/// 暫存的專案資料夾;`body` 為既有的 `.mcp.json`。
fn project(tag: &str, body: Option<&str>) -> PathBuf {
    let d = std::env::temp_dir().join(format!("spillway-mcp-prj-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    if let Some(b) = body {
        std::fs::write(d.join(".mcp.json"), b).unwrap();
    }
    d
}

fn claude() -> Variant {
    mcp::config(Tool::ClaudeCode, "coding", 8787, &cmd()).variants.remove(0)
}

fn plan(d: &Path) -> Result<WritePlan, WriteError> {
    mcp::plan_write(d, "coding", &claude())
}

fn read(d: &Path) -> String {
    std::fs::read_to_string(d.join(".mcp.json")).unwrap()
}

fn names(d: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

/// 合併 `before` 後的全文。
fn merged(tag: &str, before: &str) -> String {
    let d = project(tag, Some(before));
    mcp::apply(&plan(&d).unwrap(), false).unwrap();
    let out = read(&d);
    std::fs::remove_dir_all(&d).ok();
    out
}

#[test]
fn new_file_gets_the_whole_content() {
    let d = project("new", None);
    let p = plan(&d).unwrap();
    assert!(names(&d).is_empty(), "只產生計畫時不寫任何檔案");
    assert!(p.diff.iter().all(|l| l.kind == DiffKind::Added));
    assert_eq!((p.added, p.removed, p.backup_name.as_deref()), (11, 0, None));
    let done = mcp::apply(&p, true).unwrap();
    assert_eq!((done.path, done.backup), (d.join(".mcp.json"), None));
    assert_eq!(read(&d), claude().content + "\n");
    assert_eq!(names(&d), [".mcp.json"]);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn other_servers_and_formatting_stay_byte_identical() {
    let before = "{\n    \"zeta\": 1,\n    \"mcpServers\": {\n        \"github\": {\"url\":   \"https://x\"}\n    },\n    \"alpha\": [1,2]\n}\n";
    let want = "{\n    \"zeta\": 1,\n    \"mcpServers\": {\n        \"github\": {\"url\":   \"https://x\"},\n        \"spillway-coding\": {\n            \"type\": \"http\",\n            \"url\": \"http://127.0.0.1:8787/mcp/coding\",\n            \"headers\": {\n                \"Authorization\": \"Bearer ${SPILLWAY_TOKEN}\"\n            }\n        }\n    },\n    \"alpha\": [1,2]\n}\n";
    assert_eq!(merged("indent4", before), want);
    // 換行與 BOM 照原檔
    let crlf = |s: &str| format!("\u{feff}{}", s.replace('\n', "\r\n"));
    assert_eq!(merged("crlf", &crlf(before)), crlf(want));
    let tab = |s: &str| s.replace("    ", "\t");
    assert_eq!(merged("tab", &tab(before)), tab(want));
}

#[test]
fn every_layout_merges_to_the_same_value() {
    let server = serde_json::from_str::<Value>(&claude().content).unwrap()["mcpServers"]["spillway-coding"].clone();
    for (i, before) in [
        "{}",
        "{ \n }\n",
        "{\"a\":{\"}\":\"\\\"}{\"}}",
        "{\"mcpServers\":{}}",
        "{\n  \"mcpServers\": {\n  }\n}",
        "{\"mcpServers\":{\"x\":{\"args\":[\"]\",\"\\\\\"]}},\"z\":null}",
        "{\n  \"a\": true\n}",
        "{\n  \"\\u006dcpServers\": {\"x\": {}}\n}",
    ]
    .iter()
    .enumerate()
    {
        let mut want: Value = serde_json::from_str(before).unwrap();
        want["mcpServers"]["spillway-coding"] = server.clone();
        let got = merged(&format!("layout{i}"), before);
        assert_eq!(serde_json::from_str::<Value>(&got).unwrap(), want, "{before} → {got}");
    }
    // 單行檔案維持單行
    assert!(!merged("oneline", "{\"mcpServers\":{\"x\":{}}}").contains('\n'));
}

#[test]
fn same_name_entry_is_replaced_and_second_write_is_a_no_op() {
    let d = project("replace", Some("{\n  \"mcpServers\": {\n    \"spillway-coding\": {\"url\": \"old\"},\n    \"x\": {}\n  }\n}"));
    let p = plan(&d).unwrap();
    assert!(!p.unchanged() && p.removed == 1);
    assert!(p.diff.iter().any(|l| l.kind == DiffKind::Removed && l.text.contains("old")));
    mcp::apply(&p, false).unwrap();
    assert!(read(&d).contains("\n    \"x\": {}\n") && !read(&d).contains("old"));
    let again = plan(&d).unwrap();
    assert!(again.unchanged() && again.added == 0 && again.removed == 0);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn diff_shows_only_lines_near_the_change() {
    let far = (0..20).map(|i| format!("  \"k{i}\": {i},\n")).collect::<String>();
    let d = project("near", Some(&format!("{{\n{far}  \"mcpServers\": {{\n    \"x\": {{}}\n  }}\n}}\n")));
    let p = plan(&d).unwrap();
    assert_eq!(p.diff[0].kind, DiffKind::Omitted);
    assert!(p.diff.iter().all(|l| !l.text.contains("\"k5\"")));
    assert!(p.diff.iter().any(|l| l.kind == DiffKind::Context && l.text.contains("\"mcpServers\"")));
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn unsafe_files_are_refused_and_left_alone() {
    type Check = fn(&WriteError) -> bool;
    let bad: [(&str, Vec<u8>, Check); 8] = [
        ("comment", b"{\n  // note\n}".to_vec(), |e| matches!(e, WriteError::Json { line: 2, .. })),
        ("trailing", b"{\"a\":1,}".to_vec(), |e| matches!(e, WriteError::Json { .. })),
        ("array", b"[]".to_vec(), |e| matches!(e, WriteError::RootNotObject)),
        ("servers", b"{\"mcpServers\": []}".to_vec(), |e| matches!(e, WriteError::ServersNotObject)),
        ("dup-root", b"{\"mcpServers\":{},\"mcpServers\":{}}".to_vec(), |e| matches!(e, WriteError::DuplicateKey)),
        (
            "dup-name",
            b"{\"mcpServers\":{\"spillway-coding\":1,\"spillway-coding\":2}}".to_vec(),
            |e| matches!(e, WriteError::DuplicateKey),
        ),
        ("utf8", vec![b'{', 0xff, b'}'], |e| matches!(e, WriteError::NotUtf8)),
        ("large", vec![b' '; 1024 * 1024 + 1], |e| matches!(e, WriteError::TooLarge)),
    ];
    for (tag, body, expected) in bad {
        let d = project(tag, None);
        std::fs::write(d.join(".mcp.json"), &body).unwrap();
        let e = plan(&d).unwrap_err();
        assert!(expected(&e), "{tag}: {e:?}");
        assert_eq!(std::fs::read(d.join(".mcp.json")).unwrap(), body);
        assert_eq!(names(&d), [".mcp.json"]);
        std::fs::remove_dir_all(&d).ok();
    }
    let d = project("dir", None);
    std::fs::create_dir(d.join(".mcp.json")).unwrap();
    assert!(matches!(plan(&d), Err(WriteError::NotRegularFile)));
    assert!(matches!(plan(&d.join("missing")), Err(WriteError::NoFolder)));
    assert!(!d.join("missing").exists());
    assert!(matches!(plan(Path::new(".")), Err(WriteError::NoFolder)), "相對路徑不接受");
    let user = mcp::config(Tool::Codex, "coding", 8787, &cmd()).variants.remove(0);
    assert!(matches!(mcp::plan_write(&d, "coding", &user), Err(WriteError::NotWritable)));
    std::fs::remove_dir_all(&d).ok();
}

#[cfg(unix)]
#[test]
fn symlink_is_refused_and_permissions_are_kept() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let d = project("link", None);
    std::fs::write(d.join("real.json"), "{}").unwrap();
    symlink(d.join("real.json"), d.join(".mcp.json")).unwrap();
    assert!(matches!(plan(&d), Err(WriteError::NotRegularFile)));
    std::fs::remove_file(d.join(".mcp.json")).unwrap();
    std::fs::write(d.join(".mcp.json"), "{}").unwrap();
    let mode = |n: &str| std::fs::metadata(d.join(n)).unwrap().permissions().mode() & 0o777;
    std::fs::set_permissions(d.join(".mcp.json"), PermissionsExt::from_mode(0o600)).unwrap();
    mcp::apply(&plan(&d).unwrap(), true).unwrap();
    assert_eq!((mode(".mcp.json"), mode(".mcp.json.bak")), (0o600, 0o600), "含金鑰的檔案不可變成他人可讀");
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn file_changed_after_preview_is_not_overwritten() {
    let d = project("changed", Some("{}"));
    let p = plan(&d).unwrap();
    std::fs::write(d.join(".mcp.json"), "{\"new\": 1}").unwrap();
    assert!(matches!(mcp::apply(&p, true), Err(WriteError::Changed)));
    assert_eq!((read(&d).as_str(), names(&d)), ("{\"new\": 1}", vec![".mcp.json".to_owned()]));
    // 預覽時不存在、之後才出現的檔案也一樣
    std::fs::remove_file(d.join(".mcp.json")).unwrap();
    let p = plan(&d).unwrap();
    std::fs::write(d.join(".mcp.json"), "{}").unwrap();
    assert!(matches!(mcp::apply(&p, true), Err(WriteError::Changed)));
    assert_eq!(read(&d), "{}");
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn backups_are_numbered_and_never_overwritten() {
    let d = project("backup", Some("{\"first\": 1}"));
    std::fs::write(d.join(".mcp.json.bak"), "mine").unwrap();
    let p = plan(&d).unwrap();
    assert_eq!(p.backup_name.as_deref(), Some(".mcp.json.bak.1"));
    let done = mcp::apply(&p, true).unwrap();
    assert_eq!(done.backup, Some(d.join(".mcp.json.bak.1")));
    assert_eq!(std::fs::read_to_string(d.join(".mcp.json.bak")).unwrap(), "mine");
    assert_eq!(std::fs::read_to_string(d.join(".mcp.json.bak.1")).unwrap(), "{\"first\": 1}");
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn cursor_folder_is_created_only_when_writing() {
    let d = project("cursor", None);
    let v = mcp::config(Tool::Cursor, "coding", 8787, &cmd()).variants.remove(1);
    let p = mcp::plan_write(&d, "coding", &v).unwrap();
    assert!(!d.join(".cursor").exists());
    mcp::apply(&p, true).unwrap();
    assert_eq!(std::fs::read_to_string(d.join(".cursor/mcp.json")).unwrap(), v.content + "\n");
    std::fs::remove_dir_all(&d).ok();
}

/// 預覽後專案資料夾消失:不可重新建出來(只有 `.cursor` 可由本程式建立)。
#[test]
fn project_folder_removed_after_preview_is_not_recreated() {
    for (tag, tool, variant) in [("gone", Tool::ClaudeCode, 0), ("gone-cursor", Tool::Cursor, 1)] {
        let d = project(tag, None);
        let v = mcp::config(tool, "coding", 8787, &cmd()).variants.remove(variant);
        let p = mcp::plan_write(&d, "coding", &v).unwrap();
        std::fs::remove_dir(&d).unwrap();
        assert_eq!(mcp::apply(&p, true), Err(WriteError::NoFolder));
        assert!(!d.exists());
    }
}

fn link_dir(to: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(at).arg(to).output().unwrap();
        assert!(out.status.success(), "建立 junction 失敗");
    }
}

/// `.cursor` 是連結時不寫到專案外;預覽後才換成連結也一樣。
#[test]
fn linked_cursor_folder_is_refused_before_and_after_preview() {
    let d = project("cursor-link", None);
    let outside = project("cursor-link-outside", None);
    let v = mcp::config(Tool::Cursor, "coding", 8787, &cmd()).variants.remove(1);
    let p = mcp::plan_write(&d, "coding", &v).unwrap();
    link_dir(&outside, &d.join(".cursor"));
    assert!(matches!(mcp::plan_write(&d, "coding", &v), Err(WriteError::NotRegularFile)));
    assert_eq!(mcp::apply(&p, true), Err(WriteError::NotRegularFile));
    assert!(names(&outside).is_empty());
    std::fs::remove_dir(d.join(".cursor")).or_else(|_| std::fs::remove_file(d.join(".cursor"))).unwrap();
    std::fs::remove_dir_all(&d).ok();
    std::fs::remove_dir_all(&outside).ok();
}

/// 無法取代目標時:原檔不變,不留暫存檔與備份。
#[test]
fn failed_write_leaves_nothing_behind() {
    let d = project("fail", Some("{}"));
    let p = plan(&d).unwrap();
    #[cfg(windows)]
    let _hold = {
        use std::os::windows::fs::OpenOptionsExt;
        // 只允許他人讀取:重讀會成功,取代會失敗
        std::fs::OpenOptions::new().read(true).share_mode(1).open(d.join(".mcp.json")).unwrap()
    };
    #[cfg(unix)]
    std::fs::set_permissions(&d, std::os::unix::fs::PermissionsExt::from_mode(0o555)).unwrap();
    let r = mcp::apply(&p, true);
    #[cfg(unix)]
    std::fs::set_permissions(&d, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    assert!(matches!(r, Err(WriteError::Io { .. })), "{r:?}");
    assert_eq!((read(&d).as_str(), names(&d)), ("{}", vec![".mcp.json".to_owned()]));
    #[cfg(windows)]
    drop(_hold);
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn errors_and_debug_output_do_not_contain_file_contents() {
    for body in [format!("{{\"k\": \"{SECRET}\" oops}}"), format!("{{\"mcpServers\": \"{SECRET}\"}}"), format!("{{{SECRET}")] {
        let d = project("secret", Some(&body));
        let e = plan(&d).unwrap_err();
        assert!(!format!("{e} {e:?}").contains("sk-test"), "錯誤訊息含檔案內容");
        std::fs::remove_dir_all(&d).ok();
    }
    let d = project("secret-ok", Some(&format!("{{\"mcpServers\": {{\"x\": {{\"key\": \"{SECRET}\"}}}}}}")));
    assert!(!format!("{:?}", plan(&d).unwrap()).contains("sk-test"), "Debug 含檔案內容");
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn save_copy_writes_the_content_only() {
    let d = project("save", None);
    let v = mcp::config(Tool::Codex, "coding", 8787, &cmd()).variants.remove(0);
    mcp::save_copy(&d.join("config.toml"), &v.content).unwrap();
    mcp::save_copy(&d.join("config.toml"), &v.content).unwrap();
    assert_eq!(std::fs::read_to_string(d.join("config.toml")).unwrap(), v.content + "\n");
    assert_eq!(names(&d), ["config.toml"]);
    std::fs::remove_dir_all(&d).ok();
}

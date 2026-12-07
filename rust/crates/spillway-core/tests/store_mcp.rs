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
        assert_eq!(&mcp::catalog(&conn, group, port, "spillway").unwrap(), w, "{group}");
    }
}

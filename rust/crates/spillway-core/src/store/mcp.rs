//! D-4 MCP 設定的資料(CHG-20261207-03;spec 8.2、10.3)。歸屬:D-4 MCP 設定 的分頁 CHG,只有該 CHG 修改本檔。
//!
//! - [`config`]:依群組與工具產生設定(等同 Python 版 `GET /api/mcp/config` 的內容)。
//! - [`catalog`]:MCP 介面目錄(等同 Python 版 `GET /api/mcp/catalog`)。
//!
//! 內容與 Python 版逐位元組相同,由 `tests/parity/test_cross_mcp.py` 驗證;跳脫規則照 Python(決策 3)。
//! token 只以環境變數 `SPILLWAY_TOKEN` 參照,本模組不讀 token 也不讀其雜湊(spec 8.2.2)。

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};

/// 暴露全部 route 的保留群組名(`/mcp/all`)。
pub const ALL_GROUP: &str = "all";
pub const TOKEN_ENV: &str = "SPILLWAY_TOKEN";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    ClaudeCode,
    Codex,
    Cursor,
    Gemini,
    Stdio,
}

impl Tool {
    pub const ALL: [Tool; 5] = [Tool::ClaudeCode, Tool::Codex, Tool::Cursor, Tool::Gemini, Tool::Stdio];

    /// spec 8.2.1 的 `tool` 值。
    pub fn key(self) -> &'static str {
        match self {
            Tool::ClaudeCode => "claude-code",
            Tool::Codex => "codex",
            Tool::Cursor => "cursor",
            Tool::Gemini => "gemini",
            Tool::Stdio => "stdio",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Tool::ClaudeCode => "Claude Code",
            Tool::Codex => "Codex",
            Tool::Cursor => "Cursor",
            Tool::Gemini => "Gemini CLI",
            Tool::Stdio => "通用 stdio",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    User,
    Project,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Command,
    Json,
    Toml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warn,
}

/// 一種放置方式(spec 8.2.1 的 `variants` 元素)。命令類沒有 `path`、`filename`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub label: &'static str,
    pub scope: Scope,
    pub format: Format,
    pub path: Option<&'static str>,
    pub filename: Option<&'static str>,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub severity: Severity,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub variants: Vec<Variant>,
    pub env: Vec<&'static str>,
    pub notes: Vec<Note>,
}

/// stdio 橋接的執行檔(絕對路徑)與固定在 `mcp-stdio` 之前的參數,由呼叫端決定(決策 4)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StdioCommand {
    pub command: String,
    pub args_prefix: Vec<String>,
}

/// 本機 MCP 端點。
pub fn url(port: u16, group: &str) -> String {
    format!("http://127.0.0.1:{port}/mcp/{}", url_quote(group))
}

/// 伺服器在用戶端設定中的名稱。
pub fn server_name(group: &str) -> String {
    format!("spillway-{group}")
}

/// 群組是否存在(`all` 恆為真)。
pub fn group_exists(conn: &Connection, group: &str) -> rusqlite::Result<bool> {
    if group == ALL_GROUP {
        return Ok(true);
    }
    Ok(conn.query_row("SELECT 1 FROM groups WHERE name = ?1", [group], |_| Ok(())).optional()?.is_some())
}

// ---------------------------------------------------------------- 設定輸出

/// `group` × `tool` 的設定。不檢查群組是否存在(見 [`group_exists`])。
pub fn config(tool: Tool, group: &str, port: u16, stdio: &StdioCommand) -> Config {
    use Format::{Command, Json, Toml};
    use Scope::{Project, User};
    const CURSOR_USER: &str = "~/.cursor/mcp.json";
    const CODEX_USER: &str = "~/.codex/config.toml";
    const GEMINI_USER: &str = "~/.gemini/settings.json";

    let name = server_name(group);
    let url = url(port, group);
    let mut args = stdio.args_prefix.clone();
    args.extend(["mcp-stdio", "--group", group, "--port"].map(str::to_owned));
    args.push(port.to_string());

    let file = |label, scope, format, path, filename, content| Variant {
        label,
        scope,
        format,
        path: Some(path),
        filename: Some(filename),
        content,
    };
    let command = |label, content| Variant { label, scope: User, format: Command, path: None, filename: None, content };
    let http_json = |url_key: &str, type_line: &str, token: &str| {
        json_server(
            &name,
            &format!(
                "{type_line}      \"{url_key}\": {},\n      \"headers\": {{\n        \"Authorization\": \"Bearer {token}\"\n      }}",
                json_str(&url)
            ),
        )
    };
    let stdio_json = |type_line: &str, token: &str| {
        let list: Vec<String> = args.iter().map(|a| json_str(a)).collect();
        json_server(
            &name,
            &format!(
                "{type_line}      \"command\": {},\n      \"args\": [{}],\n      \"env\": {{\n        \"{TOKEN_ENV}\": \"{token}\"\n      }}",
                json_str(&stdio.command),
                list.join(", ")
            ),
        )
    };
    let gemini_stdio = || stdio_json("", "$SPILLWAY_TOKEN");

    let variants = match tool {
        Tool::ClaudeCode => vec![
            file(
                "專案 .mcp.json",
                Project,
                Json,
                ".mcp.json",
                ".mcp.json",
                http_json("url", "      \"type\": \"http\",\n", "${SPILLWAY_TOKEN}"),
            ),
            command(
                "claude mcp add 命令",
                format!(
                    "claude mcp add --transport http {} {} --header 'Authorization: Bearer ${{SPILLWAY_TOKEN}}'",
                    sh_quote(&name),
                    sh_quote(&url)
                ),
            ),
        ],
        Tool::Codex => vec![
            file(
                CODEX_USER,
                User,
                Toml,
                CODEX_USER,
                "config.toml",
                format!(
                    "[mcp_servers.{}]\nurl = {}\nbearer_token_env_var = \"{TOKEN_ENV}\"\ntool_timeout_sec = 600",
                    toml_key(&name),
                    toml_str(&url)
                ),
            ),
            command(
                "codex mcp add 命令",
                format!("codex mcp add {} --url {} --bearer-token-env-var {TOKEN_ENV}", sh_quote(&name), sh_quote(&url)),
            ),
        ],
        Tool::Cursor => {
            let c = http_json("url", "", "${env:SPILLWAY_TOKEN}");
            vec![
                file(CURSOR_USER, User, Json, CURSOR_USER, "mcp.json", c.clone()),
                file("專案 .cursor/mcp.json", Project, Json, ".cursor/mcp.json", "mcp.json", c),
            ]
        }
        Tool::Gemini => vec![
            file(
                "~/.gemini/settings.json(HTTP)",
                User,
                Json,
                GEMINI_USER,
                "settings.json",
                http_json("httpUrl", "", "$SPILLWAY_TOKEN"),
            ),
            file("~/.gemini/settings.json(stdio)", User, Json, GEMINI_USER, "settings.json", gemini_stdio()),
        ],
        Tool::Stdio => vec![
            file(
                "Claude Code(專案 .mcp.json)",
                Project,
                Json,
                ".mcp.json",
                ".mcp.json",
                stdio_json("      \"type\": \"stdio\",\n", "${SPILLWAY_TOKEN}"),
            ),
            file(
                "Cursor(~/.cursor/mcp.json)",
                User,
                Json,
                CURSOR_USER,
                "mcp.json",
                stdio_json("", "${env:SPILLWAY_TOKEN}"),
            ),
            file(
                "Codex(~/.codex/config.toml)",
                User,
                Toml,
                CODEX_USER,
                "config.toml",
                format!(
                    "[mcp_servers.{}]\ncommand = {}\nargs = [{}]\nenv_vars = [\"{TOKEN_ENV}\"]",
                    toml_key(&name),
                    toml_str(&stdio.command),
                    args.iter().map(|a| toml_str(a)).collect::<Vec<_>>().join(", ")
                ),
            ),
            file("Gemini CLI(~/.gemini/settings.json)", User, Json, GEMINI_USER, "settings.json", gemini_stdio()),
        ],
    };
    Config { variants, env: vec![TOKEN_ENV], notes: notes(tool, stdio) }
}

fn json_server(name: &str, body: &str) -> String {
    format!("{{\n  \"mcpServers\": {{\n    {}: {{\n{body}\n    }}\n  }}\n}}", json_str(name))
}

fn notes(tool: Tool, stdio: &StdioCommand) -> Vec<Note> {
    let info = |text: &str| Note { severity: Severity::Info, text: text.to_owned() };
    let warn = |text: &str| Note { severity: Severity::Warn, text: text.to_owned() };
    let stdio_note = || {
        let mut full = vec![stdio.command.as_str()];
        full.extend(stdio.args_prefix.iter().map(String::as_str));
        info(&format!("stdio 的 command 是此台機器上的絕對路徑({});換機器或重裝後須重新產生。", full.join(" ")))
    };
    match tool {
        Tool::ClaudeCode => vec![warn(
            "命令中的 ${SPILLWAY_TOKEN} 以單引號傳入,local/user scope 是否在執行期展開官方文件未載明;\
             請以 `claude mcp get` 確認顯示的是字面 ${SPILLWAY_TOKEN}。",
        )],
        Tool::Codex => {
            vec![info("請先在 shell 環境設定 SPILLWAY_TOKEN;tool_timeout_sec 預設 60 秒,此處設為 600。")]
        }
        Tool::Cursor => vec![info("請先在啟動 Cursor 的環境設定 SPILLWAY_TOKEN。")],
        Tool::Gemini => {
            vec![warn("若 401 或 `gemini mcp list` 顯示未連線,改用 variants[1](stdio)。"), stdio_note()]
        }
        Tool::Stdio => vec![stdio_note()],
    }
}

// ---------------------------------------------------------------- 跳脫(與 Python 相同)

/// Jinja2 `tojson`:`json.dumps`(非 ASCII 轉 `\uXXXX`)後再把 `<`、`>`、`&`、`'` 轉為 `\u00XX`。
fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' if !matches!(ch, '<' | '>' | '&' | '\'') => out.push(ch),
            _ => {
                for u in ch.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

/// TOML 基本字串(Python `toml_str`)。
fn toml_str(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn toml_key(s: &str) -> String {
    let bare = !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if bare { s.to_owned() } else { toml_str(s) }
}

/// Python `shlex.quote`。
fn sh_quote(s: &str) -> String {
    let safe = |b: u8| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b);
    if !s.is_empty() && s.bytes().all(safe) { s.to_owned() } else { format!("'{}'", s.replace('\'', "'\"'\"'")) }
}

/// Python `urllib.parse.quote(s, safe="")`。
fn url_quote(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------- 介面目錄

/// 群組可見的 route 名稱(spec 8.1.4),依名稱排序;群組不存在時為空。
fn visible_routes(conn: &Connection, group: &str) -> rusqlite::Result<Vec<String>> {
    let mut st = conn.prepare("SELECT name, target FROM routes ORDER BY name")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (name, target) = row?;
        let in_group =
            || serde_json::from_str::<Value>(&target).is_ok_and(|t| t.get("group").and_then(Value::as_str) == Some(group));
        if group == ALL_GROUP || in_group() {
            out.push(name);
        }
    }
    Ok(out)
}

/// MCP 介面目錄:`{group, connection, tools, notifications, errors}`(design D37)。`stdio_command` 是橋接執行檔的名稱。
/// 群組不存在時 `tools` 為空陣列。
pub fn catalog(conn: &Connection, group: &str, port: u16, stdio_command: &str) -> rusqlite::Result<Value> {
    let mut groups = vec![json!({"name": ALL_GROUP, "url": url(port, ALL_GROUP)})];
    for g in super::catalog::groups(conn)? {
        groups.push(json!({"name": g.name, "url": url(port, &g.name)}));
    }
    let tools = if group_exists(conn, group)? { tool_definitions(group, &visible_routes(conn, group)?) } else { json!([]) };
    Ok(json!({
        "group": group,
        "connection": {
            "transport": "streamable-http",
            "url": url(port, group),
            "groups": groups,
            "auth": {"type": "Bearer", "header": "Authorization", "value": "Bearer ${SPILLWAY_TOKEN}", "env": TOKEN_ENV},
            "stdio": {
                "command": stdio_command,
                "args": ["mcp-stdio", "--group", group, "--port", port.to_string()],
                "env": [TOKEN_ENV],
                "description": "給不支援 HTTP 的工具:stdio 與本群組端點之間的轉送",
            },
        },
        "tools": tools,
        "notifications": [{
            "method": "notifications/tools/list_changed",
            "description": "route 或群組變更後送出;用戶端應重新呼叫 tools/list",
            "delivery": "只送達已開啟 GET 通知串流、且列過或呼叫過工具的 session",
        }],
        "errors": {"http": http_errors(), "tool": tool_errors(), "sdk_transport": sdk_transport_errors()},
    }))
}

fn tool_definitions(group: &str, routes: &[String]) -> Value {
    let route = if routes.is_empty() {
        json!({"type": "string", "description": "要使用的 route(本群組目前無 route)"})
    } else {
        json!({"type": "string", "enum": routes, "description": "要使用的 route(本群組可見者)"})
    };
    let listed = if routes.is_empty() { "目前無 route".to_owned() } else { routes.join("、") };
    let error = json!({"type": "object", "properties": {"code": {"type": "string"}, "message": {"type": "string"}}});
    let no_args = json!({"type": "object", "properties": {}, "additionalProperties": false});
    json!([
        {
            "name": "ask",
            "title": "Ask a route",
            "description": format!(
                "以群組 {group} 的 route 處理 prompt,回傳回應文字與實際處理的成員、slot、花費。可用 route:{listed}"
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "route": route,
                    "prompt": {"type": "string", "minLength": 1, "description": "交給 route 處理的 prompt"},
                    "effort": {
                        "type": "string",
                        "enum": ["none", "low", "medium", "high", "max"],
                        "description": "選填;推理強度(spec 6.1)",
                    },
                },
                "required": ["route", "prompt"],
                "additionalProperties": false,
            },
            "outputSchema": {
                "type": "object",
                "required": [],
                "properties": {
                    "text": {"type": "string", "description": "回應文字"},
                    "served_by": {"type": "string", "description": "實際處理的成員 id"},
                    "slot": {"type": ["integer", "null"], "description": "成員所在 slot"},
                    "cost_usd": {"type": ["number", "null"], "description": "本次花費(USD;無定價時為 null)"},
                    "tokens_in": {"type": ["integer", "null"]},
                    "tokens_out": {"type": ["integer", "null"]},
                    "error": error,
                    "attempts": {"type": "array", "items": {"type": "object", "properties": {
                        "deployment": {"type": "string"},
                        "status": {"type": "string"},
                        "slot": {"type": ["integer", "null"]},
                    }}},
                },
            },
        },
        {
            "name": "list_routes",
            "title": "List routes",
            "description": format!("列出群組 {group} 可見的 route、mode 與各 slot 的成員順序"),
            "inputSchema": no_args,
            "outputSchema": {
                "type": "object",
                "required": [],
                "properties": {
                    "routes": {"type": "array", "items": {"type": "object", "properties": {
                        "name": {"type": "string"},
                        "mode": {"type": "string"},
                        "ordered": {"type": "string", "enum": ["manual", "default"]},
                        "slots": {"type": "array", "items": {"type": "object", "properties": {
                            "slot": {"type": "integer"},
                            "members": {"type": "array", "items": {"type": "object", "properties": {
                                "id": {"type": "string"},
                                "effort": {"type": ["string", "null"]},
                                "weight": {"type": "string"},
                            }}},
                        }}},
                    }}},
                    "error": error,
                },
            },
            "annotations": {"readOnlyHint": true},
        },
        {
            "name": "quota_status",
            "title": "Quota status",
            "description": format!("列出群組 {group} 的成員額度類型、剩餘額度與冷卻狀態"),
            "inputSchema": no_args,
            "outputSchema": {
                "type": "object",
                "required": [],
                "properties": {
                    "members": {"type": "array", "items": {"type": "object", "properties": {
                        "id": {"type": "string"},
                        "kind": {"type": "string"},
                        "provider": {"type": "string"},
                        "budget_type": {"type": ["string", "null"]},
                        "remaining": {"type": ["number", "null"]},
                        "window": {"type": ["string", "null"]},
                        "cooling_until": {"type": ["string", "null"]},
                        "cooling_reason": {"type": ["string", "null"]},
                    }}},
                    "error": error,
                },
            },
            "annotations": {"readOnlyHint": true},
        },
    ])
}

fn http_errors() -> Value {
    let e = |code: &str, status: u16, description: &str| {
        json!({"code": code, "status": status, "format": "spec-9.1.2", "description": description})
    };
    json!([
        e("host_not_allowed", 403, "Host 不是 127.0.0.1 或 localhost(防 DNS rebinding)"),
        e("origin_not_allowed", 403, "帶了 Origin 且不是本機的 spillway 位址(跨站請求)"),
        e("recursion_blocked", 403, "X-Spillway-Depth 不是 0(遞迴防護,在驗證 token 之前判斷)"),
        e(
            "unauthorized",
            401,
            "缺少或錯誤的 Authorization: Bearer token,或尚未產生 token;帶 WWW-Authenticate: Bearer"
        ),
        e("shutting_down", 503, "閘道停機中或尚未啟動完成"),
        e("not_found", 404, "群組端點不存在(群組名不是既有群組也不是 all)"),
    ])
}

fn tool_errors() -> Value {
    let e = |code: &str, description: &str| json!({"code": code, "description": description});
    json!([
        e("route_not_found", "route 不存在,或 session 綁定的群組已被刪除"),
        e("no_candidate", "沒有可用的候選成員;structuredContent.attempts 列出每次嘗試"),
        e("shutting_down", "停機期滿,進行中的 ask 已取消"),
        e("internal_error", "工具執行時發生非預期錯誤(訊息只含例外型別)"),
        e("validation_error", "參數不合法:route 不是本群組可見的 route、prompt 為空、effort 不在五級內或多餘參數"),
    ])
}

fn sdk_transport_errors() -> Value {
    let e = |status: u16, message: &str, format: &str, description: &str| {
        json!({"status": status, "message": message, "format": format, "description": description})
    };
    json!([
        e(
            400,
            "Invalid Content-Type / Missing session ID",
            "json-rpc",
            "請求格式不符 Streamable HTTP(SDK 產生,不是 spec 9.1.2)"
        ),
        e(404, "Session not found", "json-rpc", "session 不存在、已結束,或以同一 session id 改打別的群組"),
        e(406, "Not Acceptable", "json-rpc", "Accept 未同時接受 application/json 與 text/event-stream"),
        e(413, "Request body too large", "text", "請求本體超過 SDK 上限"),
        e(503, "Too many open sessions", "json-rpc", "同時開啟的 session 已達上限(100)"),
    ])
}

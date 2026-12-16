//! D-4 MCP 設定的資料(CHG-20261207-03;spec 8.2、10.3)。歸屬:D-4 MCP 設定 的分頁 CHG,只有該 CHG 修改本檔。
//!
//! - [`config`]:依群組與工具產生設定(等同 Python 版 `GET /api/mcp/config` 的內容)。
//! - [`catalog`]:MCP 介面目錄(等同 Python 版 `GET /api/mcp/catalog`)。
//! - [`plan_write`]、[`apply`]:把設定併入專案資料夾的既有檔案;先算出差異,使用者確認後才寫入。
//!
//! 內容與 Python 版逐位元組相同,由 `tests/parity/test_cross_mcp.py` 驗證;跳脫規則照 Python(決策 3)。
//! token 只以環境變數 `SPILLWAY_TOKEN` 參照,本模組不讀 token 也不讀其雜湊(spec 8.2.2)。

use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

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
        // 僅 Rust 版(CHG-20261216-01 決策 7):桌面閘道的暫停(CHG-20261208-02);Python 版凍結、沒有暫停
        e("gateway_paused", 503, "桌面程式的閘道已暫停;在 Spillway 恢復閘道後再試"),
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

// ---------------------------------------------------------------- 合併計畫與寫入(決策 6–11)

/// 既有設定檔的大小上限。
pub const MAX_FILE: u64 = 1024 * 1024;
/// 差異前後保留的行數。
const CONTEXT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Context,
    Added,
    Removed,
    /// 省略的行(`text` 為說明)。
    Omitted,
}

#[derive(Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
}

/// 一次寫入的計畫:使用者看過 `diff` 並確認後交給 [`apply`]。內含既有檔案的內容(可能有其他服務的金鑰),`Debug` 不輸出內容。
#[derive(Clone)]
pub struct WritePlan {
    pub path: PathBuf,
    pub diff: Vec<DiffLine>,
    pub added: usize,
    pub removed: usize,
    /// 勾選備份時會用的檔名;目標檔不存在時沒有備份。
    pub backup_name: Option<String>,
    dir: PathBuf,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}

impl WritePlan {
    /// 既有檔案已含相同設定,不需要寫入。
    pub fn unchanged(&self) -> bool {
        self.before.as_deref() == Some(self.after.as_slice())
    }
}

impl std::fmt::Debug for WritePlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WritePlan")
            .field("path", &self.path)
            .field("added", &self.added)
            .field("removed", &self.removed)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub path: PathBuf,
    pub backup: Option<PathBuf>,
}

/// 不能寫入的原因。不含檔案內容,只有位置與作業系統的錯誤。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// 這種放置方式不是專案層級的 JSON 檔。
    NotWritable,
    NoFolder,
    NotRegularFile,
    TooLarge,
    NotUtf8,
    Json { line: usize, column: usize },
    RootNotObject,
    ServersNotObject,
    DuplicateKey,
    /// 預覽之後檔案被改過。
    Changed,
    /// 合併結果沒有通過自我檢查(程式錯誤,不寫入)。
    Internal,
    Io { action: &'static str, message: String },
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WriteError::NotWritable => f.write_str("這種放置方式不是專案內的設定檔,請改用複製"),
            WriteError::NoFolder => f.write_str("資料夾不存在,請選擇既有的專案資料夾"),
            WriteError::NotRegularFile => f.write_str("目標是資料夾或連結,不是一般檔案,不會寫入"),
            WriteError::TooLarge => f.write_str("既有檔案超過 1 MiB,不會寫入"),
            WriteError::NotUtf8 => f.write_str("既有檔案不是 UTF-8 編碼,不會寫入"),
            WriteError::Json { line, column } => {
                write!(f, "既有檔案不是標準 JSON(第 {line} 行第 {column} 字元;含註解也不支援),不會寫入;請複製內容後手動加入")
            }
            WriteError::RootNotObject => f.write_str("既有檔案的最外層不是物件,不會寫入"),
            WriteError::ServersNotObject => f.write_str("既有檔案的 mcpServers 不是物件,不會寫入"),
            WriteError::DuplicateKey => f.write_str("既有檔案有重複的 mcpServers 或同名伺服器,不會寫入"),
            WriteError::Changed => f.write_str("檔案在預覽後被改過,尚未寫入;請確認新的差異"),
            WriteError::Internal => f.write_str("內部錯誤:合併結果不正確,沒有寫入"),
            WriteError::Io { action, message } => write!(f, "{action}失敗:{message}"),
        }
    }
}

impl std::error::Error for WriteError {}

fn io_err(action: &'static str) -> impl Fn(std::io::Error) -> WriteError {
    move |e| WriteError::Io { action, message: e.to_string() }
}

/// 這種放置方式能否寫入專案資料夾(決策 6)。
pub fn writable(v: &Variant) -> bool {
    v.scope == Scope::Project && v.format == Format::Json && v.path.is_some()
}

/// 讀取 `dir` 下的既有檔案並算出合併結果;不寫任何東西。
pub fn plan_write(dir: &Path, group: &str, variant: &Variant) -> Result<WritePlan, WriteError> {
    let rel = variant.path.filter(|_| writable(variant)).ok_or(WriteError::NotWritable)?;
    let path = dir.join(rel);
    check_folders(dir, &path)?;
    let before = read_existing(&path)?;
    let after = match &before {
        None => fresh_file(&variant.content),
        Some(b) => {
            let text = std::str::from_utf8(b).map_err(|_| WriteError::NotUtf8)?;
            merge(text, &server_name(group), &variant.content)?.into_bytes()
        }
    };
    let (diff, added, removed) = diff_lines(before.as_deref().unwrap_or_default(), &after);
    let backup_name = before.is_some().then(|| backup_candidates(&path).find(|p| !exists(p))).flatten();
    Ok(WritePlan { diff, added, removed, backup_name: backup_name.as_deref().and_then(file_name), dir: dir.to_owned(), path, before, after })
}

/// 專案資料夾必須存在;其下的 `.cursor` 可以不存在,但不能是連結或檔案。預覽與寫入前各檢查一次。
fn check_folders(dir: &Path, path: &Path) -> Result<(), WriteError> {
    if !dir.is_absolute() || !dir.is_dir() {
        return Err(WriteError::NoFolder);
    }
    let parent = path.parent().unwrap_or(dir);
    if parent != dir && std::fs::symlink_metadata(parent).is_ok_and(|m| !m.is_dir()) {
        return Err(WriteError::NotRegularFile);
    }
    Ok(())
}

/// 依計畫寫入:檔案與預覽時不同就不寫([`WriteError::Changed`]);先寫同資料夾的暫存檔再取代。失敗時原檔不變,不留下本次建立的檔案。
pub fn apply(plan: &WritePlan, backup: bool) -> Result<Applied, WriteError> {
    check_folders(&plan.dir, &plan.path)?;
    if read_existing(&plan.path)? != plan.before {
        return Err(WriteError::Changed);
    }
    if plan.unchanged() {
        return Ok(Applied { path: plan.path.clone(), backup: None });
    }
    let parent = plan.path.parent().ok_or(WriteError::NoFolder)?;
    let made_dir = parent != plan.dir && !parent.exists();
    if made_dir {
        std::fs::create_dir(parent).map_err(io_err("建立資料夾"))?;
    }
    let mut saved = None;
    let r = (|| {
        if let (true, Some(b)) = (backup, &plan.before) {
            saved = Some(write_backup(&plan.path, b)?);
        }
        replace(&plan.path, &plan.after)
    })();
    if let Err(e) = r {
        if let Some(p) = &saved {
            let _ = std::fs::remove_file(p);
        }
        if made_dir {
            let _ = std::fs::remove_dir(parent);
        }
        return Err(e);
    }
    Ok(Applied { path: plan.path.clone(), backup: saved })
}

/// 另存新檔:只寫設定內容,不合併(是否覆寫由系統對話框詢問)。
pub fn save_copy(path: &Path, content: &str) -> Result<(), WriteError> {
    replace(path, &fresh_file(content))
}

fn fresh_file(content: &str) -> Vec<u8> {
    format!("{content}\n").into_bytes()
}

fn exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

fn file_name(p: &Path) -> Option<String> {
    p.file_name().map(|n| n.to_string_lossy().into_owned())
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut n = path.file_name().unwrap_or_default().to_owned();
    n.push(suffix);
    path.with_file_name(n)
}

fn read_existing(path: &Path) -> Result<Option<Vec<u8>>, WriteError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_err("讀取既有檔案")(e)),
    };
    if !meta.is_file() {
        return Err(WriteError::NotRegularFile);
    }
    if meta.len() > MAX_FILE {
        return Err(WriteError::TooLarge);
    }
    std::fs::read(path).map(Some).map_err(io_err("讀取既有檔案"))
}

/// `<檔名>.bak`、`.bak.1`、`.bak.2`……(Q5:不覆寫舊備份)。
fn backup_candidates(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    (0u32..10_000).map(|i| sibling(path, &if i == 0 { ".bak".to_owned() } else { format!(".bak.{i}") }))
}

/// 新建檔案並寫入;已存在時失敗。`like` 存在時沿用其權限(含金鑰的檔案不可變成他人可讀)。
fn create(path: &Path, bytes: &[u8], like: &Path) -> std::io::Result<()> {
    let mut opt = std::fs::OpenOptions::new();
    opt.write(true).create_new(true);
    let perm = std::fs::metadata(like).ok().map(|m| m.permissions());
    #[cfg(unix)]
    if perm.is_some() {
        std::os::unix::fs::OpenOptionsExt::mode(&mut opt, 0o600);
    }
    let mut f = opt.open(path)?;
    let r = f.write_all(bytes).and_then(|()| f.sync_all());
    drop(f);
    let r = r.and_then(|()| perm.map_or(Ok(()), |p| std::fs::set_permissions(path, p)));
    if r.is_err() {
        let _ = std::fs::remove_file(path);
    }
    r
}

fn write_backup(path: &Path, bytes: &[u8]) -> Result<PathBuf, WriteError> {
    for p in backup_candidates(path) {
        match create(&p, bytes, path) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io_err("備份")(e)),
        }
    }
    Err(WriteError::Io { action: "備份", message: "備份檔過多".to_owned() })
}

fn replace(path: &Path, bytes: &[u8]) -> Result<(), WriteError> {
    let tmp = sibling(path, &format!(".spillway-{}.tmp", std::process::id()));
    create(&tmp, bytes, path).map_err(io_err("寫入"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io_err("寫入")(e)
    })
}

/// 在原文中插入或取代 `mcpServers.<name>`,其餘位元組不變。`content` 是 [`config`] 產生的完整 JSON。
fn merge(original: &str, name: &str, content: &str) -> Result<String, WriteError> {
    let (bom, text) = original.strip_prefix('\u{feff}').map_or(("", original), |t| ("\u{feff}", t));
    if text.trim().is_empty() {
        return Ok(format!("{bom}{content}\n"));
    }
    let parse = |s: &str| {
        serde_json::from_str::<Value>(s).map_err(|e| WriteError::Json { line: e.line(), column: e.column() })
    };
    let mut want = parse(text)?;
    let server_value = parse(content)?["mcpServers"][name].clone();
    let root = object_at(text, skip_ws(text, 0)).ok_or(WriteError::RootNotObject)?;
    let content_root = object_at(content, 0).ok_or(WriteError::Internal)?;
    let content_servers = content_root.members.first().and_then(|m| object_at(content, m.value.start)).ok_or(WriteError::Internal)?;
    let server = &content[content_servers.members.first().ok_or(WriteError::Internal)?.value.clone()];
    let style = Style::of(text, &root);

    let merged = match root.unique("mcpServers")? {
        None => {
            let base = style.key_indent(text, &root);
            let servers = match &base {
                Some(b) => {
                    let inner = format!("{b}{}", style.unit);
                    format!("{{{nl}{inner}{}: {}{nl}{b}}}", json_str(name), style.render(server, Some(&inner)), nl = style.newline)
                }
                None => format!("{{ {}: {} }}", json_str(name), style.render(server, None)),
            };
            insert(text, &root, "\"mcpServers\"", &servers, base.as_deref(), "", &style)
        }
        Some(m) => {
            let servers = object_at(text, m.value.start).ok_or(WriteError::ServersNotObject)?;
            let outer = line_indent(text, m.key_start).unwrap_or_default();
            let base = if servers.members.is_empty() {
                line_indent(text, m.key_start).map(|o| format!("{o}{}", style.unit))
            } else {
                style.key_indent(text, &servers)
            };
            match servers.unique(name)? {
                Some(_) if want["mcpServers"][name] == server_value => text.to_owned(),
                Some(old) => {
                    let new = style.render(server, line_indent(text, old.key_start));
                    format!("{}{new}{}", &text[..old.value.start], &text[old.value.end..])
                }
                None => {
                    let new = style.render(server, base.as_deref());
                    insert(text, &servers, &json_str(name), &new, base.as_deref(), outer, &style)
                }
            }
        }
    };
    // 自我檢查:除了本項目,其他鍵與值都不變
    if want.get("mcpServers").is_none() {
        want["mcpServers"] = json!({});
    }
    want["mcpServers"][name] = server_value;
    if parse(&merged).ok().as_ref() != Some(&want) {
        return Err(WriteError::Internal);
    }
    Ok(format!("{bom}{merged}"))
}

/// 在物件尾端加一個成員。`indent` 為 `None` 時寫在同一行;`outer` 是物件為空時結尾括號的縮排。
fn insert(text: &str, obj: &Object, key: &str, value: &str, indent: Option<&str>, outer: &str, style: &Style) -> String {
    let nl = style.newline;
    match (obj.members.last(), indent) {
        (Some(last), Some(i)) => {
            format!("{},{nl}{i}{key}: {value}{}", &text[..last.value.end], &text[last.value.end..])
        }
        (Some(last), None) => format!("{}, {key}: {value}{}", &text[..last.value.end], &text[last.value.end..]),
        (None, Some(i)) => {
            format!("{}{{{nl}{i}{key}: {value}{nl}{outer}}}{}", &text[..obj.start], &text[obj.end..])
        }
        (None, None) => format!("{}{{ {key}: {value} }}{}", &text[..obj.start], &text[obj.end..]),
    }
}

/// 既有檔案的排版。
struct Style {
    newline: &'static str,
    unit: String,
}

impl Style {
    fn of(text: &str, root: &Object) -> Style {
        let unit = root.members.first().and_then(|m| line_indent(text, m.key_start)).filter(|i| !i.is_empty());
        Style { newline: if text.contains("\r\n") { "\r\n" } else { "\n" }, unit: unit.unwrap_or("  ").to_owned() }
    }

    /// 物件成員的縮排;成員與括號同一行時為 `None`。最外層的空物件一律展開成多行。
    fn key_indent(&self, text: &str, obj: &Object) -> Option<String> {
        match obj.members.last() {
            Some(m) => line_indent(text, m.key_start).map(str::to_owned),
            None => Some(self.unit.clone()),
        }
    }

    /// 伺服器物件的文字。輸入是 [`config`] 的輸出(每層 2 格,結尾括號縮排 4 格,字串內沒有換行)。
    fn render(&self, server: &str, indent: Option<&str>) -> String {
        let Some(base) = indent else {
            return server.lines().map(str::trim).collect::<Vec<_>>().join(" ");
        };
        let mut out = String::new();
        for (i, line) in server.lines().enumerate() {
            if i > 0 {
                let body = line.trim_start();
                let depth = (line.len() - body.len()).saturating_sub(4) / 2;
                out.push_str(self.newline);
                out.push_str(base);
                out.push_str(&self.unit.repeat(depth));
                out.push_str(body);
            } else {
                out.push_str(line);
            }
        }
        out
    }
}

/// `pos` 之前到行首全是空白時,回傳該段縮排。
fn line_indent(text: &str, pos: usize) -> Option<&str> {
    let start = text[..pos].rfind('\n')? + 1;
    let lead = &text[start..pos];
    lead.bytes().all(|b| b == b' ' || b == b'\t').then_some(lead)
}

struct Member {
    key: String,
    key_start: usize,
    value: Range<usize>,
}

struct Object {
    start: usize,
    end: usize,
    members: Vec<Member>,
}

impl Object {
    fn unique(&self, key: &str) -> Result<Option<&Member>, WriteError> {
        let mut it = self.members.iter().filter(|m| m.key == key);
        let first = it.next();
        if it.next().is_some() { Err(WriteError::DuplicateKey) } else { Ok(first) }
    }
}

// 以下只用在 `serde_json` 已驗證合法的文字上,所以掃描可以很簡單

fn skip_ws(t: &str, mut i: usize) -> usize {
    while t.as_bytes().get(i).is_some_and(|b| b" \t\r\n".contains(b)) {
        i += 1;
    }
    i
}

/// 字串結尾引號的下一個位置。
fn string_end(t: &str, start: usize) -> usize {
    let b = t.as_bytes();
    let mut i = start + 1;
    while i < b.len() && b[i] != b'"' {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    i + 1
}

fn value_end(t: &str, start: usize) -> usize {
    let b = t.as_bytes();
    match b.get(start) {
        Some(b'"') => string_end(t, start),
        Some(b'{' | b'[') => {
            let (mut depth, mut i) = (0usize, start);
            while i < b.len() {
                match b[i] {
                    b'"' => {
                        i = string_end(t, i);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return i + 1;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            b.len()
        }
        _ => {
            let mut i = start;
            while i < b.len() && !b" \t\r\n,]}".contains(&b[i]) {
                i += 1;
            }
            i
        }
    }
}

fn object_at(t: &str, start: usize) -> Option<Object> {
    let b = t.as_bytes();
    if b.get(start) != Some(&b'{') {
        return None;
    }
    let mut members = Vec::new();
    let mut i = skip_ws(t, start + 1);
    while b.get(i) == Some(&b'"') {
        let key_start = i;
        let key_end = string_end(t, i);
        let key = serde_json::from_str(t.get(key_start..key_end)?).ok()?;
        let v = skip_ws(t, skip_ws(t, key_end) + 1);
        let end = value_end(t, v);
        members.push(Member { key, key_start, value: v..end });
        i = skip_ws(t, end);
        if b.get(i) == Some(&b',') {
            i = skip_ws(t, i + 1);
        }
    }
    (b.get(i) == Some(&b'}')).then_some(Object { start, end: i + 1, members })
}

/// 變更只有一段連續的文字,以共同的開頭與結尾行得出差異(決策 10)。回傳(差異行, 新增行數, 刪除行數)。
fn diff_lines(before: &[u8], after: &[u8]) -> (Vec<DiffLine>, usize, usize) {
    let lines = |b: &[u8]| -> Vec<String> { String::from_utf8_lossy(b).lines().map(str::to_owned).collect() };
    let (old, new) = (lines(before), lines(after));
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (removed, added) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    if removed.is_empty() && added.is_empty() {
        return (Vec::new(), 0, 0);
    }
    let mut out = Vec::new();
    let mut push = |kind, ls: &[String]| out.extend(ls.iter().map(|t| DiffLine { kind, text: t.clone() }));
    let omitted = |n: usize| vec![format!("… 省略 {n} 行未變更")];
    let from = head.saturating_sub(CONTEXT);
    if from > 0 {
        push(DiffKind::Omitted, &omitted(from));
    }
    push(DiffKind::Context, &old[from..head]);
    push(DiffKind::Removed, removed);
    push(DiffKind::Added, added);
    let rest = &old[old.len() - tail..];
    let shown = rest.len().min(CONTEXT);
    push(DiffKind::Context, &rest[..shown]);
    if rest.len() > shown {
        push(DiffKind::Omitted, &omitted(rest.len() - shown));
    }
    (out, added.len(), removed.len())
}

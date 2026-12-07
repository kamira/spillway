//! 成員(D-2 分頁;CHG-20261207-01 T1–T3)。歸屬:D-2 成員的分頁 CHG。
//!
//! 移植自 Python 版,行為以它為準(`tests/parity/test_cross_members.py` 交叉驗證):
//! - 讀寫:`store/repo.py` 的 deployments、deployment_tags、budgets、cooldowns;
//! - 寫入驗證:`api/admin/models.py`、`secrets.py`、`adapters/base/signals.py`、`credentials.py`(桌面不經 HTTP,所以驗證放在寫入函式內);
//! - 剩餘額度:`quota.member_quota_rows` 的額度與冷卻欄位;
//! - 模組清單:五個內建模組的 manifest 欄位與 `models.yaml`(編譯期讀入,不複製第二份)。
//!
//! 刻意的差異:`update` 先比對載入時的內容,別處改過就拒絕(決策 13);JSON 欄未改時沿用原文(決策 14);
//! `id` 另外拒絕 `.` 與 `..`(同 Web UI);`signals` 的正規式只檢查是字串(已知限制 3)。
//!
//! 錯誤訊息只含欄位路徑與說明,不回顯可能是金鑰的輸入。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Map, Value};
use spillway_platform::credentials::KeyringRef;
use time::{Date, Duration, Month, OffsetDateTime, Time, UtcOffset};

pub const KINDS: [&str; 3] = ["cli", "api", "local"];
pub const EFFORTS: [&str; 5] = ["none", "low", "medium", "high", "max"];
pub const BUDGET_TYPES: [&str; 3] = ["usd", "credit_pool", "none"];
pub const WINDOWS: [&str; 4] = ["monthly", "weekly", "daily", "none"];
const MAX_NAME: usize = 200;

// ================================================================ 型別

#[derive(Debug, Clone, PartialEq)]
pub struct Budget {
    /// `usd`、`credit_pool`、`none`(欄位 `type`)。
    pub kind: String,
    /// `None` = 無上限。
    pub limit_amount: Option<f64>,
    pub window: String,
    pub reset_anchor: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub id: String,
    pub model_name: String,
    pub kind: String,
    pub provider: String,
    pub model: String,
    pub params: Map<String, Value>,
    pub credential_ref: Option<String>,
    pub capabilities: Map<String, Value>,
    pub enabled: bool,
    pub tags: Vec<String>,
    pub budget: Option<Budget>,
}

/// 資料庫中的成員,連同 JSON 欄的原文([`update`] 用來偵測別處的修改,並在未改時沿用原文)。
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    pub member: Member,
    params_raw: String,
    capabilities_raw: String,
    /// 不是 JSON 物件的欄位名;有值時成員不可編輯(對應的 map 為空)。
    pub problem: Option<&'static str>,
}

#[derive(Debug)]
pub enum MemberError {
    /// 欄位不合法;`field` 為路徑(例如 `budget.limit_amount`)。
    Invalid {
        field: String,
        message: String,
    },
    Exists,
    NotFound,
    /// `single` 模組的供應商已有成員(spec 7.6.5)。
    Single {
        existing: String,
    },
    /// 載入後被別處修改。
    Conflict,
    Sql(rusqlite::Error),
}

impl std::fmt::Display for MemberError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MemberError::Invalid { field, message } => write!(f, "{field}:{message}"),
            MemberError::Exists => f.write_str("已有同名的成員"),
            MemberError::NotFound => f.write_str("成員不存在,可能已被刪除"),
            MemberError::Single { existing } => write!(f, "此供應商僅限 1 個成員,已有:{existing}"),
            MemberError::Conflict => f.write_str("此成員已被別處修改,請重新載入後再編輯"),
            MemberError::Sql(e) => write!(f, "資料庫錯誤:{e}"),
        }
    }
}

impl std::error::Error for MemberError {}

impl From<rusqlite::Error> for MemberError {
    fn from(e: rusqlite::Error) -> Self {
        MemberError::Sql(e)
    }
}

fn invalid<T>(field: impl Into<String>, message: impl Into<String>) -> Result<T, MemberError> {
    Err(MemberError::Invalid { field: field.into(), message: message.into() })
}

// ================================================================ 讀取

const COLUMNS: &str = "id, model_name, kind, provider, model, params, credential_ref, capabilities, enabled";

fn object(raw: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str(raw) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

fn from_row(r: &Row) -> rusqlite::Result<Stored> {
    let params_raw: String = r.get(5)?;
    let capabilities_raw: String = r.get(7)?;
    let (p, c) = (object(&params_raw), object(&capabilities_raw));
    let problem = if p.is_none() {
        Some("params")
    } else if c.is_none() {
        Some("capabilities")
    } else {
        None
    };
    Ok(Stored {
        member: Member {
            id: r.get(0)?,
            model_name: r.get(1)?,
            kind: r.get(2)?,
            provider: r.get(3)?,
            model: r.get(4)?,
            params: p.unwrap_or_default(),
            credential_ref: r.get(6)?,
            capabilities: c.unwrap_or_default(),
            enabled: r.get::<_, i64>(8)? != 0,
            tags: Vec::new(),
            budget: None,
        },
        params_raw,
        capabilities_raw,
        problem,
    })
}

const BUDGET_COLUMNS: &str = "deployment_id, type, limit_amount, window, reset_anchor";

fn budget_from_row(r: &Row) -> rusqlite::Result<(String, Budget)> {
    Ok((r.get(0)?, Budget { kind: r.get(1)?, limit_amount: r.get(2)?, window: r.get(3)?, reset_anchor: r.get(4)? }))
}

/// 全部成員,依 id 排序(含停用)。
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<Stored>> {
    let mut tags: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut st = conn.prepare("SELECT deployment_id, tag FROM deployment_tags ORDER BY deployment_id, tag")?;
    for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, tag) = row?;
        tags.entry(id).or_default().push(tag);
    }
    let mut budgets: BTreeMap<String, Budget> = conn
        .prepare(&format!("SELECT {BUDGET_COLUMNS} FROM budgets"))?
        .query_map([], budget_from_row)?
        .collect::<rusqlite::Result<_>>()?;
    let mut out: Vec<Stored> = conn
        .prepare(&format!("SELECT {COLUMNS} FROM deployments ORDER BY id"))?
        .query_map([], from_row)?
        .collect::<rusqlite::Result<_>>()?;
    for s in &mut out {
        s.member.tags = tags.remove(&s.member.id).unwrap_or_default();
        s.member.budget = budgets.remove(&s.member.id);
    }
    Ok(out)
}

pub fn load(conn: &Connection, id: &str) -> rusqlite::Result<Option<Stored>> {
    let Some(mut s) =
        conn.query_row(&format!("SELECT {COLUMNS} FROM deployments WHERE id = ?1"), [id], from_row).optional()?
    else {
        return Ok(None);
    };
    s.member.tags = conn
        .prepare("SELECT tag FROM deployment_tags WHERE deployment_id = ?1 ORDER BY tag")?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    s.member.budget = conn
        .query_row(&format!("SELECT {BUDGET_COLUMNS} FROM budgets WHERE deployment_id = ?1"), [id], budget_from_row)
        .optional()?
        .map(|(_, b)| b);
    Ok(Some(s))
}

/// 手動排序中含此成員的 route 數(刪除確認用)。
pub fn route_usage(conn: &Connection, id: &str) -> rusqlite::Result<i64> {
    conn.query_row("SELECT count(*) FROM route_targets WHERE deployment_id = ?1", [id], |r| r.get(0))
}

/// 使用同一個 `credential_ref` 的其他成員數。
pub fn ref_users(conn: &Connection, credential_ref: &str, exclude_id: &str) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT count(*) FROM deployments WHERE credential_ref = ?1 AND id != ?2",
        [credential_ref, exclude_id],
        |r| r.get(0),
    )
}

// ================================================================ 寫入

/// 原子區塊:單獨呼叫時為 `BEGIN IMMEDIATE`;已在交易內時為 SAVEPOINT,隨外層提交或回滾。
fn atomic<T>(conn: &Connection, f: impl FnOnce() -> Result<T, MemberError>) -> Result<T, MemberError> {
    let (begin, commit, rollback) = if conn.is_autocommit() {
        ("BEGIN IMMEDIATE", "COMMIT", "ROLLBACK")
    } else {
        (
            "SAVEPOINT spillway_members",
            "RELEASE spillway_members",
            "ROLLBACK TO spillway_members; RELEASE spillway_members",
        )
    };
    conn.execute_batch(begin)?;
    let done = f().and_then(|v| conn.execute_batch(commit).map(|()| v).map_err(MemberError::from));
    if done.is_err() {
        let _ = conn.execute_batch(rollback);
    }
    done
}

/// 新增成員。驗證、同名與 `single` 檢查、寫入在同一交易內。
pub fn insert(conn: &Connection, m: &Member, modules: &[Module]) -> Result<(), MemberError> {
    validate(m)?;
    atomic(conn, || {
        if load(conn, &m.id)?.is_some() {
            return Err(MemberError::Exists);
        }
        check_cardinality(conn, m, modules)?;
        save(conn, m, &dumps(&m.params), &dumps(&m.capabilities))
    })
}

/// 整筆取代(tag、額度一併取代;冷卻與 route 排序不動)。`original` 是編輯前載入的內容,與資料庫不同時回 `Conflict`。
pub fn update(conn: &Connection, original: &Stored, m: &Member, modules: &[Module]) -> Result<(), MemberError> {
    if m.id != original.member.id {
        return invalid("id", "建立後不可變更");
    }
    if let Some(field) = original.problem {
        return invalid(field, "資料庫中的內容不是 JSON 物件,無法編輯");
    }
    validate(m)?;
    atomic(conn, || {
        match load(conn, &m.id)? {
            None => return Err(MemberError::NotFound),
            Some(now) if now != *original => return Err(MemberError::Conflict),
            Some(_) => {}
        }
        if m.provider != original.member.provider || m.kind != original.member.kind {
            check_cardinality(conn, m, modules)?;
        }
        let keep = |new: &Map<String, Value>, old: &Map<String, Value>, raw: &str| {
            if new == old { raw.to_owned() } else { dumps(new) }
        };
        let p = keep(&m.params, &original.member.params, &original.params_raw);
        let c = keep(&m.capabilities, &original.member.capabilities, &original.capabilities_raw);
        save(conn, m, &p, &c)
    })
}

fn save(conn: &Connection, m: &Member, params_json: &str, caps_json: &str) -> Result<(), MemberError> {
    // UPSERT,不用 INSERT OR REPLACE:後者先刪列,會把 route_targets 一起串聯刪除
    conn.execute(
        "INSERT INTO deployments (id, model_name, kind, provider, model, params, credential_ref, capabilities, enabled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(id) DO UPDATE SET model_name = excluded.model_name, kind = excluded.kind,
           provider = excluded.provider, model = excluded.model, params = excluded.params,
           credential_ref = excluded.credential_ref, capabilities = excluded.capabilities, enabled = excluded.enabled",
        params![
            m.id,
            m.model_name,
            m.kind,
            m.provider,
            m.model,
            params_json,
            m.credential_ref,
            caps_json,
            i64::from(m.enabled)
        ],
    )?;
    conn.execute("DELETE FROM deployment_tags WHERE deployment_id = ?1", [&m.id])?;
    for tag in m.tags.iter().collect::<BTreeSet<_>>() {
        conn.execute("INSERT INTO deployment_tags (deployment_id, tag) VALUES (?1, ?2)", [&m.id, tag])?;
    }
    match &m.budget {
        None => conn.execute("DELETE FROM budgets WHERE deployment_id = ?1", [&m.id])?,
        Some(b) => conn.execute(
            "INSERT INTO budgets (deployment_id, type, limit_amount, window, reset_anchor) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(deployment_id) DO UPDATE SET type = excluded.type, limit_amount = excluded.limit_amount,
               window = excluded.window, reset_anchor = excluded.reset_anchor",
            params![m.id, b.kind, b.limit_amount, b.window, b.reset_anchor],
        )?,
    };
    Ok(())
}

/// 只改 `enabled`;回傳成員是否存在。
pub fn set_enabled(conn: &Connection, id: &str, enabled: bool) -> rusqlite::Result<bool> {
    Ok(conn.execute("UPDATE deployments SET enabled = ?2 WHERE id = ?1", params![id, i64::from(enabled)])? > 0)
}

/// 刪除成員;tag、額度、冷卻、route 排序由外鍵串聯刪除,帳本保留。回傳是否有刪到。
pub fn delete(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM deployments WHERE id = ?1", [id])? > 0)
}

fn check_cardinality(conn: &Connection, m: &Member, modules: &[Module]) -> Result<(), MemberError> {
    if cardinality_of(modules, &m.kind, &m.provider) != Some(Cardinality::Single) {
        return Ok(());
    }
    let other: Option<String> = conn
        .query_row(
            "SELECT id FROM deployments WHERE provider = ?1 AND id != ?2 ORDER BY id LIMIT 1",
            [&m.provider, &m.id],
            |r| r.get(0),
        )
        .optional()?;
    other.map_or(Ok(()), |existing| Err(MemberError::Single { existing }))
}

// ---------------------------------------------------------------- JSON 輸出

/// 與 Python `json.dumps(value, ensure_ascii=False, sort_keys=True)` 相同的文字(`Map` 已依鍵排序)。
fn dumps(m: &Map<String, Value>) -> String {
    let mut out = String::new();
    write_object(&mut out, m);
    out
}

fn write_object(out: &mut String, m: &Map<String, Value>) {
    out.push('{');
    for (i, (k, v)) in m.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&Value::from(k.as_str()).to_string());
        out.push_str(": ");
        write_value(out, v);
    }
    out.push('}');
}

fn write_value(out: &mut String, v: &Value) {
    match v {
        Value::Object(m) => write_object(out, m),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_value(out, x);
            }
            out.push(']');
        }
        Value::Number(n) if n.is_f64() => out.push_str(&python_float(n.as_f64().unwrap_or_default())),
        other => out.push_str(&other.to_string()),
    }
}

/// Python `repr(float)`:最短可還原的位數;指數 < -4 或 ≥ 16 時用科學記號,指數至少兩位並帶正負號。
fn python_float(x: f64) -> String {
    let sci = format!("{x:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if x != 0.0 && !(-4..16).contains(&exp) {
        return format!("{mantissa}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs());
    }
    let plain = format!("{x}");
    if plain.contains('.') { plain } else { plain + ".0" }
}

// ================================================================ 寫入驗證

/// 欄位規則、`credential_ref` 格式、金鑰掃描與 `signals` 結構。`insert`、`update` 會自動呼叫。
pub fn validate(m: &Member) -> Result<(), MemberError> {
    let len = m.id.chars().count();
    if len == 0 || len > MAX_NAME {
        return invalid("id", "長度必須為 1–200 個字元");
    }
    if m.id.chars().any(|c| c.is_whitespace() || c == '/') || m.id == "." || m.id == ".." {
        return invalid("id", "不可含空白或 /,也不可為 . 或 ..");
    }
    for (name, v) in [("model_name", &m.model_name), ("provider", &m.provider), ("model", &m.model)] {
        if v.is_empty() {
            return invalid(name, "必填");
        }
    }
    if !KINDS.contains(&m.kind.as_str()) {
        return invalid("kind", "必須為 cli、api 或 local");
    }
    if m.tags.iter().any(|t| t.is_empty() || t.chars().count() > MAX_NAME) {
        return invalid("tags", "每個 tag 長度必須為 1–200 個字元");
    }
    if m.credential_ref.as_deref().is_some_and(|r| !valid_ref(r)) {
        return invalid("credential_ref", "格式無效,必須為 env:變數名 或 keyring:服務:帳號");
    }
    if let Some(b) = &m.budget {
        validate_budget(b)?;
    }
    validate_capabilities(&m.capabilities)?;
    no_secrets("params", &m.params)?;
    match m.params.get("signals") {
        None | Some(Value::Null) => Ok(()),
        Some(s) => validate_signals(s),
    }
}

/// `env:變數名`(ASCII)或 `keyring:服務:帳號`。
pub fn valid_ref(r: &str) -> bool {
    match r.strip_prefix("env:") {
        Some(var) => valid_env_name(var),
        None => KeyringRef::parse(r).is_ok(),
    }
}

pub fn valid_env_name(var: &str) -> bool {
    var.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && var.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn validate_budget(b: &Budget) -> Result<(), MemberError> {
    if !BUDGET_TYPES.contains(&b.kind.as_str()) {
        return invalid("budget.type", "必須為 usd、credit_pool 或 none");
    }
    if !WINDOWS.contains(&b.window.as_str()) {
        return invalid("budget.window", "必須為 monthly、weekly、daily 或 none");
    }
    if b.limit_amount.is_some_and(|x| !x.is_finite() || x < 0.0) {
        return invalid("budget.limit_amount", "必須是 0 以上的數字");
    }
    if b.reset_anchor.is_some_and(|a| !(1..=28).contains(&a)) {
        return invalid("budget.reset_anchor", "必須是 1–28 的整數");
    }
    Ok(())
}

fn validate_capabilities(caps: &Map<String, Value>) -> Result<(), MemberError> {
    let mut extra = Map::new();
    for (k, v) in caps {
        let (ok, why) = match k.as_str() {
            "ctx" => (v.as_u64().is_some_and(|n| n >= 1), "必須是正整數"),
            "tools" | "vision" => (v.is_boolean(), "必須是 true 或 false"),
            "efforts" => (
                v.as_array().is_some_and(|a| a.iter().all(|e| e.as_str().is_some_and(|e| EFFORTS.contains(&e)))),
                "只可含 none、low、medium、high、max",
            ),
            _ => {
                extra.insert(k.clone(), v.clone());
                continue;
            }
        };
        if !ok && !v.is_null() {
            return invalid(format!("capabilities.{k}"), why);
        }
    }
    no_secrets("capabilities", &extra)
}

fn no_secrets(root: &str, m: &Map<String, Value>) -> Result<(), MemberError> {
    let mut hits = Vec::new();
    scan_object(m, root, &mut hits);
    if hits.is_empty() {
        return Ok(());
    }
    invalid(root, format!("疑似金鑰,請改用憑證欄位(位置:{})", hits.join(", ")))
}

/// 逐字照抄 Python `api/admin/secrets.py`(CHG-20261101-02 決策 1);`key`、`token` 只做完全比對。
const CREDENTIAL_KEY_EXACT: [&str; 13] = [
    "apikey",
    "apikeys",
    "xapikey",
    "key",
    "token",
    "secret",
    "password",
    "passwd",
    "passphrase",
    "authorization",
    "bearer",
    "credential",
    "credentials",
];
const CREDENTIAL_KEY_SUFFIXES: [&str; 16] = [
    "apikey",
    "apikeys",
    "secret",
    "password",
    "passwd",
    "passphrase",
    "secretkey",
    "privatekey",
    "accesskey",
    "apitoken",
    "accesstoken",
    "authtoken",
    "sessiontoken",
    "refreshtoken",
    "idtoken",
    "bearertoken",
];

fn is_credential_key(name: &str) -> bool {
    let n: String = name.to_lowercase().chars().filter(|&c| !matches!(c, '-' | '_' | '.') && !py_space(c)).collect();
    CREDENTIAL_KEY_EXACT.contains(&n.as_str()) || CREDENTIAL_KEY_SUFFIXES.iter().any(|s| n.ends_with(s))
}

/// 收集疑似憑證的位置;只含鍵名,不含值。
fn scan(v: &Value, path: &str, hits: &mut Vec<String>) {
    match v {
        Value::String(s) if looks_secret(s) => hits.push(path.to_owned()),
        Value::Object(m) => scan_object(m, path, hits),
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                scan(v, &format!("{path}.{i}"), hits);
            }
        }
        _ => {}
    }
}

fn scan_object(m: &Map<String, Value>, path: &str, hits: &mut Vec<String>) {
    for (k, v) in m {
        if looks_secret(k) {
            hits.push(format!("{path}.<key>"));
        } else if is_credential_key(k) {
            hits.push(format!("{path}.{k}"));
        } else {
            scan(v, &format!("{path}.{k}"), hits);
        }
    }
}

/// Python `re` 的 `\s`(比 Rust 多 U+001C–U+001F)。
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// 同 Python `Redactor.matches`:`sk-` 或 `Bearer` 樣式(`redact.py`)。
pub fn looks_secret(text: &str) -> bool {
    let c: Vec<char> = text.chars().collect();
    (0..c.len()).any(|i| sk_at(&c, i) || bearer_at(&c, i))
}

fn sk_at(c: &[char], i: usize) -> bool {
    let body = |x: &&char| x.is_ascii_alphanumeric() || "_.+/=-".contains(**x);
    if !c[i..].starts_with(&['s', 'k', '-']) || c[i + 3..].iter().take_while(body).count() < 4 {
        return false;
    }
    let before = &c[..i];
    let n = before.len();
    let hex = |s: &[char]| s.iter().all(char::is_ascii_hexdigit);
    !before.last().is_some_and(char::is_ascii_alphanumeric)
        || (n >= 2 && before[n - 2] == '\\' && "nrtbf\"/".contains(before[n - 1]))
        || (n >= 6 && before[n - 6] == '\\' && before[n - 5] == 'u' && hex(&before[n - 4..]))
        || (n >= 3 && before[n - 3] == '%' && hex(&before[n - 2..]))
}

fn bearer_at(c: &[char], i: usize) -> bool {
    const WORD: &str = "bearer";
    const MASK: &str = "[REDACTED]";
    let Some(head) = c.get(i..i + WORD.len()) else { return false };
    if !head.iter().zip(WORD.chars()).all(|(a, b)| a.eq_ignore_ascii_case(&b))
        || (i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_'))
    {
        return false;
    }
    let stop = |x: &char| py_space(*x) || *x == '"' || *x == '\'';
    let masked = |rest: &[char]| {
        rest.len() >= MASK.len()
            && rest.iter().zip(MASK.chars()).all(|(a, b)| a.eq_ignore_ascii_case(&b)) // 整條正規式不分大小寫
            && rest.get(MASK.len()).is_none_or(stop)
    };
    // 分隔字元(空白、`:`、`=`)可以少吃(正規式回溯),所以逐一試每個長度
    let rest = &c[i + WORD.len()..];
    let seps = rest.iter().take_while(|x| py_space(**x) || matches!(**x, ':' | '=')).count();
    (1..=seps).any(|n| rest.get(n).is_some_and(|x| !stop(x)) && !masked(&rest[n..]))
}

fn validate_signals(signals: &Value) -> Result<(), MemberError> {
    const ROOT: &str = "params.signals";
    let Some(map) = signals.as_object() else {
        return invalid(ROOT, "必須是 {quota: [...], rate_limit: [...]}");
    };
    for (key, rules) in map {
        if key != "quota" && key != "rate_limit" {
            return invalid(ROOT, "只可含 quota、rate_limit");
        }
        let Some(rules) = rules.as_array() else {
            return invalid(format!("{ROOT}.{key}"), "必須是規則清單");
        };
        for (i, rule) in rules.iter().enumerate() {
            let field = format!("{ROOT}.{key}[{i}]");
            let Some(rule) = rule.as_object().filter(|r| !r.is_empty()) else {
                return invalid(field, "規則必須是非空物件");
            };
            for (cond, v) in rule {
                let one_or_many = |ok: fn(&Value) -> bool| match v {
                    Value::Array(a) => !a.is_empty() && a.iter().all(ok),
                    v => ok(v),
                };
                let ok = match cond.as_str() {
                    "http_status" | "exit_code" | "exit_code_not" => one_or_many(|x| x.is_i64() || x.is_u64()),
                    "error_code" => one_or_many(|x| x.as_str().is_some_and(|s| !s.is_empty())),
                    "match" => v.as_object().is_some_and(|m| !m.is_empty() && m.values().all(Value::is_string)),
                    "equals" => v.as_object().is_some_and(|m| !m.is_empty()),
                    _ => {
                        return invalid(
                            field,
                            "未知的條件,可用:http_status、error_code、exit_code、exit_code_not、match、equals",
                        );
                    }
                };
                if !ok {
                    return invalid(format!("{field}.{cond}"), "值的格式不正確");
                }
            }
        }
    }
    Ok(())
}

// ================================================================ 剩餘額度與冷卻(spec 5.1、5.3、9.2.4)

#[derive(Debug, Clone, PartialEq)]
pub struct QuotaRow {
    pub id: String,
    pub budget_type: Option<String>,
    pub limit_amount: Option<f64>,
    pub window: Option<String>,
    /// 本期起點與下一個重置點;`window = none` 時皆為 `None`。
    pub period_start: Option<String>,
    pub next_reset: Option<String>,
    pub period_spend: f64,
    /// 無上限時為 `None`。可為負值(已超支)。
    pub remaining: Option<f64>,
    pub unlimited: bool,
    /// 0–1;無上限為 1。
    pub ratio: f64,
    /// 冷卻尚未到期時有值。
    pub cooling_until: Option<String>,
    pub cooling_reason: Option<String>,
}

/// UTC ISO 8601,精度到秒(spec 2.1.2)。
pub fn iso(t: OffsetDateTime) -> String {
    let t = t.to_offset(UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// 本期 `[起點, 下一個重置點)`;`window = none` 為累計,回 `None`。
pub fn period(b: &Budget, now: OffsetDateTime) -> Option<(OffsetDateTime, OffsetDateTime)> {
    let today = now.to_offset(UtcOffset::UTC).date();
    let at = |d: Date| d.with_time(Time::MIDNIGHT).assume_utc();
    match b.window.as_str() {
        "daily" => Some((at(today), at(today) + Duration::DAY)),
        "weekly" => {
            let start = at(today) - Duration::days(today.weekday().number_days_from_monday().into());
            Some((start, start + Duration::WEEK))
        }
        "monthly" => {
            let anchor = b.reset_anchor.unwrap_or(1).clamp(1, 28) as u8;
            let day = |(y, m): (i32, Month)| Date::from_calendar_date(y, m, anchor).expect("1–28 日每個月都有");
            let this = (today.year(), today.month());
            let next = |(y, m): (i32, Month)| (if m == Month::December { y + 1 } else { y }, m.next());
            let prev = |(y, m): (i32, Month)| (if m == Month::January { y - 1 } else { y }, m.previous());
            let start = if day(this) > today { prev(this) } else { this };
            Some((at(day(start)), at(day(next(start)))))
        }
        _ => None,
    }
}

/// 每個成員的剩餘額度與冷卻(依 id);口徑同 Python `member_quota_rows`。查詢數只隨相異期間數增加,與成員數無關。
pub fn quota_rows(conn: &Connection, now: OffsetDateTime) -> rusqlite::Result<Vec<QuotaRow>> {
    type Raw = (String, Option<Budget>, Option<String>, Option<String>);
    let rows: Vec<Raw> = conn
        .prepare(
            "SELECT d.id, b.type, b.limit_amount, b.window, b.reset_anchor, c.exhausted_until, c.reason
             FROM deployments d LEFT JOIN budgets b ON b.deployment_id = d.id
             LEFT JOIN cooldowns c ON c.deployment_id = d.id ORDER BY d.id",
        )?
        .query_map([], |r| {
            let budget = match r.get::<_, Option<String>>(1)? {
                None => None,
                Some(kind) => {
                    Some(Budget { kind, limit_amount: r.get(2)?, window: r.get(3)?, reset_anchor: r.get(4)? })
                }
            };
            Ok((r.get(0)?, budget, r.get(5)?, r.get(6)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    // 沒有額度設定(或 schema v1 只為冷卻而建的列)時以日曆月計花費
    let default = Budget { kind: "none".into(), limit_amount: None, window: "monthly".into(), reset_anchor: Some(1) };
    let mut spends: BTreeMap<Option<(String, String)>, BTreeMap<String, f64>> = BTreeMap::new();
    let now_iso = iso(now);
    let mut out = Vec::with_capacity(rows.len());
    for (id, budget, until, reason) in rows {
        let budget = budget.filter(|b| !(b.kind == "none" && b.window == "none" && b.limit_amount.is_none()));
        let key = period(budget.as_ref().unwrap_or(&default), now).map(|(s, e)| (iso(s), iso(e)));
        if !spends.contains_key(&key) {
            spends.insert(key.clone(), spend(conn, key.as_ref())?);
        }
        let period_spend = spends[&key].get(&id).copied().unwrap_or(0.0);
        let limit = budget.as_ref().filter(|b| b.kind != "none").and_then(|b| b.limit_amount);
        let remaining = limit.map(|l| l - period_spend);
        let ratio = match (limit, remaining) {
            (Some(l), Some(r)) if l > 0.0 => (r / l).clamp(0.0, 1.0),
            (Some(_), _) => 0.0,
            _ => 1.0,
        };
        let cooling_until = until.filter(|u| *u > now_iso);
        let (period_start, next_reset) = key.unzip();
        out.push(QuotaRow {
            id,
            budget_type: budget.as_ref().map(|b| b.kind.clone()),
            limit_amount: budget.as_ref().and_then(|b| b.limit_amount),
            window: budget.map(|b| b.window),
            period_start,
            next_reset,
            period_spend,
            remaining,
            unlimited: limit.is_none(),
            ratio,
            cooling_reason: reason.filter(|_| cooling_until.is_some()),
            cooling_until,
        });
    }
    Ok(out)
}

/// 同 [`quota_rows`],以目前時間計算(呼叫端不必相依 `time`)。
pub fn quota_rows_now(conn: &Connection) -> rusqlite::Result<Vec<QuotaRow>> {
    quota_rows(conn, OffsetDateTime::now_utc())
}

/// 各成員在期間內的 `cost_usd` 加總(不分 status,NULL 不計)。
fn spend(conn: &Connection, range: Option<&(String, String)>) -> rusqlite::Result<BTreeMap<String, f64>> {
    let head = "SELECT deployment_id, TOTAL(cost_usd) FROM usage_ledger WHERE deployment_id IS NOT NULL";
    let tail = "GROUP BY deployment_id";
    let map = |r: &Row| Ok((r.get(0)?, r.get(1)?));
    match range {
        None => conn.prepare(&format!("{head} {tail}"))?.query_map([], map)?.collect(),
        Some((s, e)) => {
            conn.prepare(&format!("{head} AND ts >= ?1 AND ts < ?2 {tail}"))?.query_map([s, e], map)?.collect()
        }
    }
}

// ================================================================ 模組與可用模型(spec 7.6、10.2)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cardinality {
    Single,
    Multiple,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub id: String,
    pub label: String,
    /// 只有通用後備模組的模型會寫:成員要填的 provider。
    pub provider: Option<String>,
    pub capabilities: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub name: String,
    pub providers: Vec<String>,
    pub kinds: Vec<String>,
    pub access: Vec<String>,
    pub cardinality: Cardinality,
    /// 沒有模組宣告的 provider,依類型落到這個模組。
    pub fallback_for_kinds: Vec<String>,
    pub models: Vec<Model>,
    /// 不可用的原因(spec 7.6.7);內建模組恆為 `None`,留給之後的外掛模組。
    pub unavailable: Option<String>,
}

/// 內建模組,順序同 `GET /api/adapters`(依模組名)。adapter 外掛 CHG 會取代這份常數。
pub fn modules() -> &'static [Module] {
    static MODULES: OnceLock<Vec<Module>> = OnceLock::new();
    macro_rules! yaml {
        ($name:literal) => {
            include_str!(concat!("../../../../../src/spillway/adapters/", $name, "/models.yaml"))
        };
    }
    MODULES.get_or_init(|| {
        let own = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let m = |name: &str, provider, kinds: &[&str], access: &[&str], cardinality, fallback: &[&str], yaml| Module {
            name: name.to_owned(),
            providers: own(&[provider]),
            kinds: own(kinds),
            access: own(access),
            cardinality,
            fallback_for_kinds: own(fallback),
            // 編譯期內容,五個檔案都由測試解析過
            models: parse_models_yaml(yaml).unwrap_or_else(|e| panic!("{name}/models.yaml:{e}")),
            unavailable: None,
        };
        use Cardinality::{Multiple, Single};
        let (api, cli, both) = (&["api"][..], &["cli"][..], &["api", "local"][..]);
        let sub = &["subscription-cli"][..];
        vec![
            m("anthropic_api", "anthropic", api, api, Multiple, &[], yaml!("anthropic_api")),
            m("claude_cli", "claude-cli", cli, sub, Single, &[], yaml!("claude_cli")),
            m("codex_cli", "codex-cli", cli, sub, Single, &[], yaml!("codex_cli")),
            m("litellm", "litellm", both, both, Multiple, both, yaml!("litellm")),
            m("openai_api", "openai", api, api, Multiple, &[], yaml!("openai_api")),
        ]
    })
}

/// 宣告此供應商的模組,沒有時為該類型的後備模組。
fn resolve<'a>(modules: &'a [Module], kind: &str, provider: &str) -> Option<&'a Module> {
    modules.iter().find(|m| m.providers.iter().any(|p| p == provider)).or_else(|| {
        modules.iter().find(|m| m.unavailable.is_none() && m.fallback_for_kinds.iter().any(|k| k == kind))
    })
}

/// 處理此成員的模組;沒有時回原因(純文字)。
pub fn module_for<'a>(modules: &'a [Module], kind: &str, provider: &str) -> Result<&'a Module, String> {
    let m = resolve(modules, kind, provider).ok_or("沒有模組處理此供應商")?;
    if let Some(why) = &m.unavailable {
        return Err(why.clone());
    }
    if !m.kinds.iter().any(|k| k == kind) {
        return Err("此供應商的模組不支援這個類型".into());
    }
    Ok(m)
}

/// 同 Python `cardinality_of(provider, kind)`:不可用或無模組處理時回 `None`。
pub fn cardinality_of(modules: &[Module], kind: &str, provider: &str) -> Option<Cardinality> {
    resolve(modules, kind, provider).filter(|m| m.unavailable.is_none()).map(|m| m.cardinality)
}

/// `models.yaml` 的解析:只支援這幾個檔案實際使用的寫法(整行註解、`- id:` 開頭的項目、單行純量、單行的
/// `capabilities`);看不懂就回錯,不略過。
pub fn parse_models_yaml(text: &str) -> Result<Vec<Model>, String> {
    let mut items: Vec<(usize, Map<String, Value>)> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let body = if let Some(b) = line.strip_prefix("- ") {
            items.push((n, Map::new()));
            b
        } else {
            line.strip_prefix("  ").ok_or_else(|| format!("第 {n} 行:不支援的寫法"))?
        };
        let (key, value) = body.split_once(": ").ok_or_else(|| format!("第 {n} 行:不支援的寫法"))?;
        let value = match key {
            "id" | "label" | "provider" => {
                Value::from(plain(value).ok_or_else(|| format!("第 {n} 行:不支援的純量"))?)
            }
            "capabilities" => capabilities(value).ok_or_else(|| format!("第 {n} 行:capabilities 不合法"))?,
            _ => return Err(format!("第 {n} 行:未知的欄位 {key}")),
        };
        let item = &mut items.last_mut().ok_or_else(|| format!("第 {n} 行:不在清單項目內"))?.1;
        if item.insert(key.to_owned(), value).is_some() {
            return Err(format!("第 {n} 行:重複的欄位 {key}"));
        }
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (n, mut item) in items {
        let mut text = |k: &str| match item.remove(k) {
            Some(Value::String(s)) => Some(s),
            _ => None,
        };
        let (id, label, provider) = (text("id"), text("label"), text("provider"));
        let (Some(id), Some(label), Some(Value::Object(capabilities))) = (id, label, item.remove("capabilities"))
        else {
            return Err(format!("第 {n} 行的項目缺少 id、label 或 capabilities"));
        };
        if !seen.insert(id.clone()) {
            return Err(format!("重複的 id {id}"));
        }
        out.push(Model { id, label, provider, capabilities });
    }
    Ok(out)
}

/// YAML 純量(plain scalar):不含引號、錨點、行尾註解或巢狀冒號。
fn plain(s: &str) -> Option<&str> {
    let odd_start = s.starts_with(|c: char| "'\"&*!|>%@`{[]},#?-: ".contains(c));
    (!s.is_empty() && !odd_start && !s.contains(" #") && !s.contains(": ") && !s.ends_with(':')).then_some(s)
}

/// `{ctx: 正整數, tools: 布林, vision: 布林, efforts: [...]}`,`efforts` 在最後。
fn capabilities(s: &str) -> Option<Value> {
    let (head, efforts) = s.strip_prefix('{')?.strip_suffix("]}")?.split_once(", efforts: [")?;
    let efforts: Vec<&str> = if efforts.is_empty() { Vec::new() } else { efforts.split(", ").collect() };
    if !efforts.iter().all(|e| EFFORTS.contains(e)) {
        return None;
    }
    let mut m = Map::new();
    for pair in head.split(", ") {
        let (k, v) = pair.split_once(": ")?;
        let v = match k {
            "ctx" => Value::from(v.parse::<u64>().ok().filter(|n| *n > 0)?),
            "tools" | "vision" => Value::from(v.parse::<bool>().ok()?),
            _ => return None,
        };
        if m.insert(k.to_owned(), v).is_some() {
            return None;
        }
    }
    if m.len() != 3 {
        return None;
    }
    m.insert("efforts".into(), efforts.into());
    Some(Value::Object(m))
}

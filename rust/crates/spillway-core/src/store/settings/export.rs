//! 匯出設定檔(spec 3.1.6;Python `configio.dump` 與 `GET /api/config/export`)。省略規則見 `configio.py` 的模組說明。

use rusqlite::Connection;
use time::OffsetDateTime;
use time::macros::format_description;

use super::node::{Node, parse_json};
use super::{ContextSettings, context, emit, secrets};

#[derive(Debug)]
pub enum ExportError {
    /// 成員的 `params`、`capabilities` 含疑似憑證;只列位置。
    Secrets(Vec<String>),
    /// 資料庫內容不是預期的形狀;只列位置。
    Corrupt(String),
    Db(rusqlite::Error),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportError::Secrets(hits) => write!(f, "疑似金鑰,請先改用憑證參照再匯出:{}", hits.join("、")),
            ExportError::Corrupt(at) => write!(f, "資料庫內容無法解讀:{at}"),
            ExportError::Db(e) => write!(f, "資料庫錯誤:{e}"),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<rusqlite::Error> for ExportError {
    fn from(e: rusqlite::Error) -> Self {
        ExportError::Db(e)
    }
}

/// 預設檔名 `spillway-config-<UTC>.yaml`。
pub fn export_filename(now: OffsetDateTime) -> String {
    let t = now.to_offset(time::UtcOffset::UTC);
    t.format(format_description!("spillway-config-[year][month][day]T[hour][minute][second]Z.yaml")).expect("固定格式不會失敗")
}

/// 目前設定的 YAML。先掃描疑似憑證,命中就不匯出。全部讀取在同一個快照內。
pub fn export(conn: &Connection) -> Result<String, ExportError> {
    // 已在交易內時沿用;否則開讀交易,結束時(drop)回滾
    let _snapshot = if conn.is_autocommit() { Some(conn.unchecked_transaction()?) } else { None };
    let deployments = deployments(conn)?;
    let mut hits = Vec::new();
    for (id, doc) in &deployments {
        for field in ["params", "capabilities"] {
            if let Some(v) = doc.get(field) {
                secrets::scan(v, &format!("deployments[{id}].{field}"), &mut hits);
            }
        }
    }
    if !hits.is_empty() {
        return Err(ExportError::Secrets(hits.iter().map(|h| secrets::redact(h)).collect()));
    }
    let document = map([
        ("version", Node::Int(1)),
        ("settings", settings_doc(&context(conn)?)),
        ("deployments", Node::Seq(deployments.into_iter().map(|(_, doc)| doc).collect())),
        ("groups", groups(conn)?),
        ("routes", routes(conn)?),
    ]);
    Ok(emit::render(&document))
}

fn map<const N: usize>(entries: [(&str, Node); N]) -> Node {
    Node::Map(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn json(text: &str, at: impl FnOnce() -> String) -> Result<Node, ExportError> {
    parse_json(text).ok_or_else(|| ExportError::Corrupt(secrets::redact(&at())))
}

fn settings_doc(c: &ContextSettings) -> Node {
    let d = ContextSettings::default();
    let mut out = Vec::new();
    if c.record_default != d.record_default {
        out.push((super::KEY_RECORD.to_owned(), Node::Bool(c.record_default)));
    }
    if c.retention_days != d.retention_days {
        out.push((super::KEY_RETENTION.to_owned(), Node::Int(c.retention_days.into())));
    }
    if c.max_bytes != d.max_bytes {
        out.push((super::KEY_MAX_BYTES.to_owned(), Node::Int(c.max_bytes.into())));
    }
    Node::Map(out)
}

fn deployments(conn: &Connection) -> Result<Vec<(String, Node)>, ExportError> {
    let mut tags_of = conn.prepare("SELECT tag FROM deployment_tags WHERE deployment_id = ?1 ORDER BY tag")?;
    let mut st = conn.prepare(
        "SELECT d.id, d.model_name, d.kind, d.provider, d.model, d.params, d.credential_ref, d.capabilities, d.enabled,
                b.type, b.limit_amount, b.window, b.reset_anchor
         FROM deployments d LEFT JOIN budgets b ON b.deployment_id = d.id ORDER BY d.id",
    )?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let id: String = r.get(0)?;
        let mut doc: Vec<(String, Node)> = vec![("id".into(), Node::Str(id.clone()))];
        let mut put = |k: &str, v: Node| doc.push((k.to_owned(), v));
        for (i, k) in [(1, "model_name"), (2, "kind"), (3, "provider"), (4, "model")] {
            put(k, Node::Str(r.get(i)?));
        }
        let params = json(&r.get::<_, String>(5)?, || format!("deployments[{id}].params"))?;
        if !params.is_falsy() {
            put("params", params);
        }
        if let Some(reference) = r.get::<_, Option<String>>(6)? {
            put("credential_ref", Node::Str(reference));
        }
        let capabilities = json(&r.get::<_, String>(7)?, || format!("deployments[{id}].capabilities"))?;
        if !capabilities.is_falsy() {
            put("capabilities", capabilities);
        }
        if r.get::<_, i64>(8)? == 0 {
            put("enabled", Node::Bool(false));
        }
        let tags = tags_of.query_map([&id], |t| t.get(0).map(Node::Str))?.collect::<rusqlite::Result<Vec<_>>>()?;
        if !tags.is_empty() {
            put("tags", Node::Seq(tags));
        }
        if let Some(kind) = r.get::<_, Option<String>>(9)? {
            let mut budget = vec![("type".to_owned(), Node::Str(kind))];
            if let Some(limit) = r.get(10)? {
                budget.push(("limit_amount".into(), Node::Float(limit)));
            }
            budget.push(("window".into(), Node::Str(r.get(11)?)));
            if let Some(anchor) = r.get::<_, Option<i64>>(12)? {
                budget.push(("reset_anchor".into(), Node::Int(anchor.into())));
            }
            put("budget", Node::Map(budget));
        }
        out.push((id, Node::Map(doc)));
    }
    Ok(out)
}

/// `{all, any, none}`,空清單與缺鍵省略。
fn selector_doc(selector: &Node) -> Node {
    let keep = |k: &&str| selector.get(k).is_some_and(|v| !v.is_falsy());
    Node::Map(["all", "any", "none"].into_iter().filter(keep).map(|k| (k.to_owned(), selector.get(k).cloned().unwrap_or(Node::Null))).collect())
}

fn groups(conn: &Connection) -> Result<Node, ExportError> {
    let mut st = conn.prepare("SELECT name, selector FROM groups ORDER BY name")?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let name: String = r.get(0)?;
        let selector = json(&r.get::<_, String>(1)?, || format!("groups[{name}].selector"))?;
        out.push((name, selector_doc(&selector)));
    }
    Ok(Node::Map(out))
}

fn routes(conn: &Connection) -> Result<Node, ExportError> {
    let mut st = conn.prepare("SELECT name, target, mode, tags, record_context, budget_precheck FROM routes ORDER BY name")?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let name: String = r.get(0)?;
        let target = json(&r.get::<_, String>(1)?, || format!("routes[{name}].target"))?;
        let target = match (target.get("group"), target.get("tags")) {
            (Some(g), _) => map([("group", g.clone())]),
            (None, Some(t)) => map([("tags", selector_doc(t))]),
            // 管理 API 不會寫入其他形狀;照原樣輸出,匯入時拒絕
            (None, None) => target,
        };
        let mut doc = vec![("target".to_owned(), target)];
        let mode: String = r.get(2)?;
        if mode != "chat" {
            doc.push(("mode".into(), Node::Str(mode)));
        }
        let tags = json(&r.get::<_, String>(3)?, || format!("routes[{name}].tags"))?;
        if !tags.is_falsy() {
            doc.push(("tags".into(), tags));
        }
        if let Some(record) = r.get::<_, Option<i64>>(4)? {
            doc.push(("record_context".into(), Node::Bool(record != 0)));
        }
        if r.get::<_, i64>(5)? != 0 {
            doc.push(("budget_precheck".into(), Node::Bool(true)));
        }
        let slots = slots(conn, &name)?;
        if !slots.is_empty() {
            doc.push(("targets".into(), Node::Seq(slots)));
        }
        out.push((name, Node::Map(doc)));
    }
    Ok(Node::Map(out))
}

/// 手動排序:外層依 slot 遞增(空洞自然重新編號),內層依 position。
fn slots(conn: &Connection, route: &str) -> rusqlite::Result<Vec<Node>> {
    let mut st = conn.prepare(
        "SELECT slot, deployment_id, effort, weight FROM route_targets WHERE route_name = ?1 ORDER BY slot, position, deployment_id",
    )?;
    let mut rows = st.query([route])?;
    let mut groups: Vec<(i64, Vec<Node>)> = Vec::new();
    while let Some(r) = rows.next()? {
        let slot: i64 = r.get(0)?;
        let mut entry = vec![("deployment".to_owned(), Node::Str(r.get(1)?))];
        if let Some(effort) = r.get(2)? {
            entry.push(("effort".into(), Node::Str(effort)));
        }
        let weight: String = r.get(3)?;
        if weight != "medium" {
            entry.push(("weight".into(), Node::Str(weight)));
        }
        match groups.last_mut() {
            Some((s, entries)) if *s == slot => entries.push(Node::Map(entry)),
            _ => groups.push((slot, vec![Node::Map(entry)])),
        }
    }
    Ok(groups.into_iter().map(|(_, entries)| Node::Seq(entries)).collect())
}

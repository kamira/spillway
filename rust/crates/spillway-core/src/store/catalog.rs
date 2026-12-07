//! 跨頁共用的唯讀清單(CHG-20261204-01 T3,決策 6;協調檔,凍結)。
//!
//! 只給「選一個成員、route、群組」這類用途:id、顯示名稱、類型與啟用。需要更多欄位的分頁在自己的領域模組查。
//! 不讀 `credential_ref`、`params` 等欄位(安全影響:不經手秘密參照以外的任何東西,這裡連參照都不讀)。
//! 欄位對應 Python 版 schema v1/v2(`src/spillway/store/schema.sql`):成員 = `deployments`,群組 = `groups`,route = `routes`。

use rusqlite::Connection;

/// 成員(`deployments` 列)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberEntry {
    /// 成員 id(使用者取的名稱,主鍵)。
    pub id: String,
    /// 對外的模型名稱(`model_name`)。
    pub model_name: String,
    /// `cli`、`api` 或 `local`。
    pub kind: String,
    pub enabled: bool,
}

/// route(`routes` 列)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteEntry {
    pub name: String,
    /// `chat` 或 `task`。
    pub mode: String,
}

/// 群組(`groups` 列)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupEntry {
    pub name: String,
}

/// 全部成員,依 id 排序(停用的也列出)。
pub fn members(conn: &Connection) -> rusqlite::Result<Vec<MemberEntry>> {
    let mut st = conn.prepare("SELECT id, model_name, kind, enabled FROM deployments ORDER BY id")?;
    st.query_map([], |r| {
        Ok(MemberEntry { id: r.get(0)?, model_name: r.get(1)?, kind: r.get(2)?, enabled: r.get::<_, i64>(3)? != 0 })
    })?
    .collect()
}

/// 全部 route,依名稱排序。
pub fn routes(conn: &Connection) -> rusqlite::Result<Vec<RouteEntry>> {
    let mut st = conn.prepare("SELECT name, mode FROM routes ORDER BY name")?;
    st.query_map([], |r| Ok(RouteEntry { name: r.get(0)?, mode: r.get(1)? }))?.collect()
}

/// 全部群組,依名稱排序。
pub fn groups(conn: &Connection) -> rusqlite::Result<Vec<GroupEntry>> {
    let mut st = conn.prepare("SELECT name FROM groups ORDER BY name")?;
    st.query_map([], |r| Ok(GroupEntry { name: r.get(0)? }))?.collect()
}

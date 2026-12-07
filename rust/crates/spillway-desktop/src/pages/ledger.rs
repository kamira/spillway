//! D-5 帳本分頁(CHG-20261207-04)。歸屬:D-5 帳本 + D-9 Context 視窗 的分頁 CHG。
//!
//! 其他頁帶條件切到帳本:`ui.invoke_navigate(Page::Ledger.index() as i32, LedgerNav { … }.to_json().into())`;
//! 格式見 [`LedgerNav`] 與 spec 10.5。

use serde_json::{Map, Value};
use spillway_core::rusqlite::{self, Connection};
use spillway_core::store::ledger::{self, LedgerFilter, Period};

use super::{PageController, PageId};

/// 每頁筆數(決策 8)。
pub const PAGE_SIZE: i64 = 50;
const DASH: &str = "—";

// ================================================================ 跨頁篩選格式

/// 切到帳本時帶的條件(跨頁契約;鍵名同 `/api/ledger` 的參數)。沒給的欄位表示「全部」。
///
/// - `ledger_id`:顯示並選取該列;不得與其他欄位並用。
/// - `period` 不得與 `from`、`to` 並用;`from`(含)、`to`(不含)為 UTC `YYYY-MM-DDTHH:MM:SSZ`。
/// - `min_depth` 為 0–100。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LedgerNav {
    pub ledger_id: Option<i64>,
    pub deployment: Option<String>,
    pub route: Option<String>,
    pub status: Option<String>,
    pub period: Option<Period>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub min_depth: Option<i64>,
}

impl LedgerNav {
    /// 指定一列。
    pub fn row(id: i64) -> LedgerNav {
        LedgerNav { ledger_id: Some(id), ..LedgerNav::default() }
    }

    pub fn to_json(&self) -> String {
        let mut m = Map::new();
        let mut put = |k: &str, v: Option<Value>| {
            if let Some(v) = v {
                m.insert(k.to_owned(), v);
            }
        };
        put("ledger_id", self.ledger_id.map(Value::from));
        put("deployment", self.deployment.clone().map(Value::from));
        put("route", self.route.clone().map(Value::from));
        put("status", self.status.clone().map(Value::from));
        put("period", self.period.map(|p| Value::from(match p {
            Period::Last24Hours => "24h",
            Period::Last7Days => "7d",
        })));
        put("from", self.from.clone().map(Value::from));
        put("to", self.to.clone().map(Value::from));
        put("min_depth", self.min_depth.map(Value::from));
        Value::Object(m).to_string()
    }

    /// 有任何不認得的鍵、不合格的值或並用衝突就回 `None`:漏掉條件會顯示比預期更多的紀錄,使用者看不出來。
    pub fn parse(json: &str) -> Option<LedgerNav> {
        let Ok(Value::Object(map)) = serde_json::from_str(json) else { return None };
        let text = |v: &Value| v.as_str().map(str::to_owned);
        let mut n = LedgerNav::default();
        for (k, v) in &map {
            match k.as_str() {
                "ledger_id" => n.ledger_id = Some(v.as_i64().filter(|i| *i > 0)?),
                "deployment" => n.deployment = Some(text(v)?),
                "route" => n.route = Some(text(v)?),
                "status" => n.status = Some(text(v).filter(|s| ledger::STATUSES.contains(&s.as_str()))?),
                "period" => {
                    n.period = Some(match v.as_str()? {
                        "24h" => Period::Last24Hours,
                        "7d" => Period::Last7Days,
                        _ => return None,
                    })
                }
                "from" => n.from = Some(text(v).filter(|s| ledger::is_utc(s))?),
                "to" => n.to = Some(text(v).filter(|s| ledger::is_utc(s))?),
                "min_depth" => n.min_depth = Some(v.as_i64().filter(|d| (0..=100).contains(d))?),
                _ => return None,
            }
        }
        let clash = (n.ledger_id.is_some() && map.len() > 1) || (n.period.is_some() && (n.from.is_some() || n.to.is_some()));
        (!clash).then_some(n)
    }

    /// 換成查詢條件;期間在查詢當下換算(近 24 小時是滾動的)。
    pub(super) fn filter(&self, conn: &Connection, now: i64) -> rusqlite::Result<LedgerFilter> {
        let since = match self.period {
            Some(p) => Some(ledger::period_since(conn, now, p)?),
            None => self.from.clone(),
        };
        Ok(LedgerFilter {
            deployment: self.deployment.clone(),
            route: self.route.clone(),
            status: self.status.clone(),
            since,
            until: self.to.clone(),
            min_depth: self.min_depth,
        })
    }
}

// ================================================================ 顯示格式(決策 6)

/// 本機時間 `YYYY-MM-DD HH:MM:SS`:同日只留時間,同年省略年份。
pub fn short_time(local_ts: &str, local_now: &str) -> String {
    let same = |n: usize| local_ts.get(..n).is_some_and(|p| local_now.get(..n) == Some(p));
    let cut = if same(11) { 11 } else if same(5) { 5 } else { 0 };
    local_ts[cut..].to_owned()
}

/// 整數加千分位。
pub fn int(v: Option<i64>) -> String {
    let Some(v) = v else { return DASH.to_owned() };
    let digits = v.unsigned_abs().to_string();
    let mut out = if v < 0 { String::from("-") } else { String::new() };
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn cost(v: Option<f64>) -> String {
    v.map_or_else(|| DASH.to_owned(), |c| format!("${c:.4}"))
}

/// 毫秒以一位小數的秒顯示。
pub fn seconds(ms: Option<i64>, unit: &str) -> String {
    ms.map_or_else(|| DASH.to_owned(), |m| format!("{:.1} {unit}", m as f64 / 1000.0))
}

/// 頁碼夾在 1 到最後一頁之間(沒有資料時為 1)。
pub fn clamp_page(total: i64, page: i64) -> i64 {
    page.clamp(1, ((total + PAGE_SIZE - 1) / PAGE_SIZE).max(1))
}

pub fn range_text(total: i64, page: i64) -> String {
    if total == 0 {
        return "共 0 筆".to_owned();
    }
    format!("共 {} 筆,第 {}–{} 筆", int(Some(total)), (page - 1) * PAGE_SIZE + 1, (page * PAGE_SIZE).min(total))
}

// ================================================================ 控制器

#[derive(Default)]
pub struct LedgerController {}

impl PageController for LedgerController {
    fn id(&self) -> PageId {
        PageId::Ledger
    }
}

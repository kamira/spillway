//! PoC 共用資料與邏輯(CHG-20261201-02 T5(複製自 egui PoC);與 GUI 套件無關,三個 PoC 各自實作同一組輸入輸出案例)。
//!
//! - P1:200 列表格的排序(`sort_rows`)。
//! - P2:spec 10.1 的拖曳規則(`SlotBoard`)與 spec 9.3 的儲存格式(`SlotBoard::to_order_json`)。

use serde::Deserialize;
use serde_json::{Value, json};
use std::cmp::Ordering;

#[derive(Debug, Clone, Deserialize)]
pub struct Member {
    pub id: u32,
    pub name: String,
    pub kind: String,
    pub remaining: Option<f64>,
    pub est_days: Option<u32>,
    pub trend_7d: Vec<f64>,
    pub trend_unit: String,
    pub req_24h: u32,
    pub status: String,
    pub cooling_days: Vec<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Route {
    pub name: String,
    pub slots: Vec<Vec<u32>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Fixtures {
    pub members: Vec<Member>,
    pub route: Route,
}

/// `rust/poc/fixtures.json`(三個 PoC 共用)。
pub fn fixtures() -> Fixtures {
    serde_json::from_str(include_str!("../../fixtures.json")).expect("fixtures.json 格式錯誤")
}

/// P1 的表格列:以 20 位成員複製到 `n` 列,名稱加上 `#序號`,其餘欄位不變。
pub fn table_rows(f: &Fixtures, n: usize) -> Vec<Member> {
    (0..n)
        .map(|i| {
            let mut m = f.members[i % f.members.len()].clone();
            m.name = format!("{}#{:03}", m.name, i);
            m.id = i as u32 + 1;
            m
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Kind,
    Remaining,
    EstDays,
    Avg7d,
    Req24h,
    Status,
}

impl SortKey {
    pub const ALL: [SortKey; 7] = [
        SortKey::Name,
        SortKey::Kind,
        SortKey::Remaining,
        SortKey::EstDays,
        SortKey::Avg7d,
        SortKey::Req24h,
        SortKey::Status,
    ];

    /// 欄名(D-1 成員額度表)。
    pub fn title(self) -> &'static str {
        match self {
            SortKey::Name => "成員",
            SortKey::Kind => "類型",
            SortKey::Remaining => "剩餘額度",
            SortKey::EstDays => "預估可用",
            SortKey::Avg7d => "近7天",
            SortKey::Req24h => "24h",
            SortKey::Status => "狀態",
        }
    }
}

pub fn avg_7d(m: &Member) -> f64 {
    if m.trend_7d.is_empty() { 0.0 } else { m.trend_7d.iter().sum::<f64>() / m.trend_7d.len() as f64 }
}

fn cmp_opt<T: PartialOrd>(a: Option<T>, b: Option<T>) -> Ordering {
    // 沒有值的一律排最後(升冪與降冪皆然)
    match (a, b) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// 穩定排序;同值以名稱為次序;`None` 一律排最後。
pub fn sort_rows(rows: &mut [Member], key: SortKey, ascending: bool) {
    rows.sort_by(|a, b| {
        let primary = match key {
            SortKey::Name => a.name.cmp(&b.name),
            SortKey::Kind => a.kind.cmp(&b.kind),
            SortKey::Remaining => {
                let o = cmp_opt(a.remaining, b.remaining);
                if a.remaining.is_some() && b.remaining.is_some() && !ascending { o.reverse() } else { o }
            }
            SortKey::EstDays => {
                let o = cmp_opt(a.est_days, b.est_days);
                if a.est_days.is_some() && b.est_days.is_some() && !ascending { o.reverse() } else { o }
            }
            SortKey::Avg7d => avg_7d(a).partial_cmp(&avg_7d(b)).unwrap_or(Ordering::Equal),
            SortKey::Req24h => a.req_24h.cmp(&b.req_24h),
            SortKey::Status => a.status.cmp(&b.status),
        };
        let primary = match key {
            // Remaining、EstDays 已在上面處理方向(保持 None 在最後)
            SortKey::Remaining | SortKey::EstDays => primary,
            _ if ascending => primary,
            _ => primary.reverse(),
        };
        primary.then_with(|| a.name.cmp(&b.name))
    });
}

/// 拖曳的目標。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drop {
    /// 放進第 `slot` 個 slot 的最後。
    IntoSlot(usize),
    /// 放進「新 slot」區:在最後新增一個 slot。
    NewSlot,
}

/// spec 10.1 的 slot 編輯狀態:每個 slot 是成員名稱的有序清單。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotBoard {
    pub slots: Vec<Vec<String>>,
    /// 10.1.3:有未儲存的變更。
    pub dirty: bool,
}

impl SlotBoard {
    pub fn from_fixtures(f: &Fixtures) -> Self {
        let name = |id: u32| f.members.iter().find(|m| m.id == id).expect("slot 參照不存在的成員").name.clone();
        SlotBoard { slots: f.route.slots.iter().map(|s| s.iter().map(|&id| name(id)).collect()).collect(), dirty: false }
    }

    /// 10.1.1 移動成員;10.1.2 移動後空 slot 自動移除。索引不合法時不變更並回傳 false。
    pub fn move_member(&mut self, from_slot: usize, from_idx: usize, to: Drop) -> bool {
        if from_slot >= self.slots.len() || from_idx >= self.slots[from_slot].len() {
            return false;
        }
        if let Drop::IntoSlot(t) = to {
            if t >= self.slots.len() || (t == from_slot && from_idx + 1 == self.slots[t].len()) {
                return false;
            }
        }
        let m = self.slots[from_slot].remove(from_idx);
        match to {
            Drop::IntoSlot(t) => self.slots[t].push(m),
            Drop::NewSlot => self.slots.push(vec![m]),
        }
        self.slots.retain(|s| !s.is_empty());
        self.dirty = true;
        true
    }

    /// 10.1.1 slot 整列拖曳:把第 `from` 個 slot 移到第 `to` 個位置。
    pub fn move_slot(&mut self, from: usize, to: usize) -> bool {
        if from >= self.slots.len() || to >= self.slots.len() || from == to {
            return false;
        }
        let s = self.slots.remove(from);
        self.slots.insert(to, s);
        self.dirty = true;
        true
    }

    /// spec 9.3 的 `PUT /api/routes/<route>/order` body。
    pub fn to_order_json(&self) -> Value {
        json!({
            "slots": self.slots.iter().map(|s| s.iter().map(|n| json!({"deployment": n})).collect::<Vec<_>>()).collect::<Vec<_>>()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> SlotBoard {
        SlotBoard::from_fixtures(&fixtures())
    }

    #[test]
    fn fixtures_have_20_members_in_3_slots() {
        let f = fixtures();
        assert_eq!(f.members.len(), 20);
        assert_eq!(f.route.slots.iter().map(Vec::len).collect::<Vec<_>>(), vec![2, 12, 6]);
        assert_eq!(table_rows(&f, 200).len(), 200);
    }

    #[test]
    fn sort_by_name_ascending_then_descending() {
        let f = fixtures();
        let mut rows = table_rows(&f, 200);
        sort_rows(&mut rows, SortKey::Name, true);
        let first: Vec<_> = rows.iter().take(3).map(|m| m.name.as_str()).collect();
        assert_eq!(first, ["api-anthropic#002", "api-anthropic#022", "api-anthropic#042"]);
        sort_rows(&mut rows, SortKey::Name, false);
        assert_eq!(rows[0].name, "local-qwen#194");
    }

    #[test]
    fn missing_values_sort_last_in_both_directions() {
        let f = fixtures();
        let mut rows = table_rows(&f, 20);
        for asc in [true, false] {
            sort_rows(&mut rows, SortKey::Remaining, asc);
            assert_eq!(rows.last().unwrap().remaining, None, "asc={asc}");
            assert!(rows.first().unwrap().remaining.is_some());
        }
    }

    // 拖曳轉 JSON 的共用案例(三個 PoC 相同輸入、相同輸出)
    #[test]
    fn drag_cases_match_expected_order_json() {
        let mut b = board();
        // 案例 1:slot 1 的 claude-sub 拖到 slot 3
        assert!(b.move_member(0, 0, Drop::IntoSlot(2)));
        assert_eq!(b.slots[0], ["codex-sub"]);
        assert_eq!(b.slots[2].last().unwrap(), "claude-sub");
        // 案例 2:slot 1 只剩 codex-sub,拖到新 slot → slot 1 為空而移除(10.1.2)
        assert!(b.move_member(0, 0, Drop::NewSlot));
        assert_eq!(b.slots.len(), 3);
        assert_eq!(b.slots[2], ["codex-sub"]);
        // 案例 3:原 slot 3(現為第 2 個)整列移到最前
        assert!(b.move_slot(1, 0));
        assert!(b.dirty);
        let json = b.to_order_json();
        assert_eq!(json["slots"].as_array().unwrap().len(), 3);
        assert_eq!(json["slots"][0][0], json!({"deployment": "local-qwen"}));
        assert_eq!(json["slots"][0][6], json!({"deployment": "claude-sub"}));
        assert_eq!(json["slots"][1][0], json!({"deployment": "api-anthropic"}));
        assert_eq!(json["slots"][2], json!([{"deployment": "codex-sub"}]));
    }

    #[test]
    fn invalid_moves_change_nothing() {
        let mut b = board();
        let before = b.clone();
        assert!(!b.move_member(9, 0, Drop::NewSlot));
        assert!(!b.move_member(0, 9, Drop::NewSlot));
        assert!(!b.move_member(0, 1, Drop::IntoSlot(0))); // 已在最後,放回原處
        assert!(!b.move_slot(0, 0));
        assert_eq!(b, before);
    }
}

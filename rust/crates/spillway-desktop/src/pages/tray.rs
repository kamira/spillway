//! D-7 系統匣選單的控制器(CHG-20261207-05 T8)。歸屬:D-6 設定 + D-7 系統匣 的分頁 CHG——只有該 CHG 修改本檔。
//!
//! 選單內容在 `TrayApi`(決策 15–18)。原生選單只能顯示文字,額度以文字條表示(Q7)。

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::rc::{Rc, Weak};
use std::time::Duration;

use slint::{ModelRc, SharedString, Timer, TimerMode, VecModel};
use spillway_core::quota::{self, MemberQuota};
use spillway_core::rusqlite::{self, Connection};
use spillway_core::store::settings as store;
use spillway_core::time::OffsetDateTime;

use super::{PageContext, PageController, PageId};
use crate::data::{DataError, DataResult, DataService, Domain};
use crate::{DesktopTray, MainWindow, TrayApi};

/// 跨日與冷卻到期不會寫資料庫,所以另外定時重查。
const REFRESH: Duration = Duration::from_secs(60);
const MAX_ROWS: usize = 8;
const CELLS: usize = 10;

#[derive(Default)]
pub struct TrayController {
    state: RefCell<Option<Rc<State>>>,
}

impl PageController for TrayController {
    fn id(&self) -> PageId {
        PageId::Tray
    }

    fn attach(&self, _ui: &MainWindow, ctx: &PageContext) {
        let (Some(tray), Some(data)) = (&ctx.tray, &ctx.data) else { return };
        let Some(t) = tray.upgrade() else { return };
        let state = Rc::new(State {
            tray: tray.clone(),
            data: data.clone(),
            shown: RefCell::default(),
            loading: Cell::new(false),
            stale: Cell::new(false),
            timer: Timer::default(),
        });
        CURRENT.with(|c| *c.borrow_mut() = Rc::downgrade(&state));
        let api = t.global::<TrayApi>();
        api.set_has_data(true);
        let s = Rc::downgrade(&state);
        api.on_clear_cooldowns(move || {
            if let Some(s) = s.upgrade() {
                s.clear_cooldowns();
            }
        });
        let s = Rc::downgrade(&state);
        state.timer.start(TimerMode::Repeated, REFRESH, move || {
            if let Some(s) = s.upgrade() {
                s.reload();
            }
        });
        state.reload();
        *self.state.borrow_mut() = Some(state);
    }

    fn on_data_changed(&self, _ui: &MainWindow, domain: Domain) {
        let state = self.state.borrow().clone();
        if matches!(domain, Domain::Members | Domain::Ledger)
            && let Some(s) = state
        {
            s.reload();
        }
    }
}

thread_local! {
    /// 資料服務的 `done` 必須是 `Send`,不能帶 `Rc`;回到 GUI 執行緒後由此找到狀態。
    static CURRENT: RefCell<Weak<State>> = const { RefCell::new(Weak::new()) };
}

fn current() -> Option<Rc<State>> {
    CURRENT.with(|c| c.borrow().upgrade())
}

struct State {
    tray: slint::Weak<DesktopTray>,
    data: DataService,
    /// 目前顯示的成員列;相同時不重設,避免重建開啟中的選單。
    shown: RefCell<Vec<String>>,
    /// 查詢進行中;期間的變更只記在 `stale`,完成後再查一次。
    loading: Cell<bool>,
    stale: Cell<bool>,
    timer: Timer,
}

impl State {
    fn reload(&self) {
        if self.loading.replace(true) {
            self.stale.set(true);
            return;
        }
        self.data.query(
            |c| {
                let now = OffsetDateTime::now_utc();
                Ok((store::api_spend_today(c, now)?, member_rows(c, now)?))
            },
            |r| {
                if let Some(s) = current() {
                    s.loaded(r);
                }
            },
        );
    }

    fn loaded(&self, r: DataResult<(f64, MemberRows)>) {
        self.loading.set(false);
        let Some(tray) = self.tray.upgrade() else { return };
        let api = tray.global::<TrayApi>();
        match r {
            Ok((spend, m)) => {
                api.set_spend_text(format!("今日 API 花費 ${spend:.2}").into());
                api.set_note(SharedString::new());
                api.set_can_clear(m.cooling);
                self.show_rows(&api, m.rows);
            }
            Err(DataError::Closed) => return,
            // 不留下可能已過時的數字
            Err(_) => {
                api.set_spend_text(SharedString::new());
                api.set_note("無法讀取花費與額度".into());
                api.set_can_clear(false);
                self.show_rows(&api, Vec::new());
            }
        }
        if self.stale.replace(false) {
            self.reload();
        }
    }

    fn show_rows(&self, api: &TrayApi, rows: Vec<String>) {
        if *self.shown.borrow() == rows {
            return;
        }
        api.set_rows(ModelRc::new(VecModel::from(rows.iter().map(SharedString::from).collect::<Vec<_>>())));
        *self.shown.borrow_mut() = rows;
    }

    fn clear_cooldowns(&self) {
        // 成功時由 `Members` 事件觸發重查,更新選單
        self.data.write(Domain::Members, |tx| Ok(store::clear_all_cooldowns(tx)?), |r| {
            if let Err(e) = r
                && !matches!(e, DataError::Closed)
                && let Some(tray) = current().and_then(|s| s.tray.upgrade())
            {
                tray.global::<TrayApi>().set_note("無法清除冷卻,請稍後再試".into());
            }
        });
    }
}

// ---------------------------------------------------------------- 選單文字

/// 選單的成員列,以及是否有任何成員在冷卻中(含未列出與停用的)。
pub struct MemberRows {
    pub rows: Vec<String>,
    pub cooling: bool,
}

/// 啟用且有上限或冷卻中的成員;冷卻中優先,其次剩餘比例低者,最多 8 個(決策 16)。
pub fn member_rows(conn: &Connection, now: OffsetDateTime) -> rusqlite::Result<MemberRows> {
    let all = quota::member_quota_rows(conn, now)?;
    let cooling = all.iter().any(MemberQuota::cooling);
    let mut listed: Vec<MemberQuota> = all.into_iter().filter(|m| m.enabled && (m.cooling() || !m.unlimited)).collect();
    // 穩定排序:其餘相同時維持 id 順序
    listed.sort_by(|a, b| b.cooling().cmp(&a.cooling()).then(a.ratio.partial_cmp(&b.ratio).unwrap_or(Ordering::Equal)));
    let more = listed.len().saturating_sub(MAX_ROWS);
    let mut rows = Vec::new();
    for m in listed.iter().take(MAX_ROWS) {
        let state = match m.cooling_until {
            Some(until) => format!("冷卻至 {}", local_time(conn, until, now)?),
            None => bar(m.ratio),
        };
        // `&` 在 Windows 選單是快速鍵記號
        rows.push(format!("{}\t{state}", m.id.replace('&', "&&")));
    }
    if more > 0 {
        rows.push(format!("另有 {more} 個"));
    }
    Ok(MemberRows { rows, cooling })
}

/// 本機時間;不是今天時加上月日。時區由 SQLite 換算(決策 15)。
fn local_time(conn: &Connection, t: OffsetDateTime, now: OffsetDateTime) -> rusqlite::Result<String> {
    conn.query_row(
        "SELECT strftime(CASE WHEN date(?1, 'unixepoch', 'localtime') = date(?2, 'unixepoch', 'localtime')
                              THEN '%H:%M' ELSE '%m-%d %H:%M' END, ?1, 'unixepoch', 'localtime')",
        [t.unix_timestamp(), now.unix_timestamp()],
        |r| r.get(0),
    )
}

/// 十格文字條與百分比(捨去小數,剩餘不會顯示得比實際多);還有剩餘時至少一格。
pub fn bar(ratio: f64) -> String {
    let r = ratio.clamp(0.0, 1.0);
    let filled = if r > 0.0 { ((r * CELLS as f64).round() as usize).max(1) } else { 0 };
    // 0.29 * 100 為 28.999…,加上微小量再捨去
    let percent = (r * 100.0 + 1e-9).floor();
    format!("{}{} {percent}%", "█".repeat(filled), "░".repeat(CELLS - filled))
}

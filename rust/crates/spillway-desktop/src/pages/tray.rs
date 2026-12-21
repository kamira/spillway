//! D-7 系統匣選單的控制器(CHG-20261207-05 T8)。歸屬:D-6 設定 + D-7 系統匣 的分頁 CHG——只有該 CHG 修改本檔。
//!
//! 選單內容在 `TrayApi`(決策 15–18)。原生選單只能顯示文字,額度以文字條表示(Q7)。
//!
//! 低額度通知(T10,Q6,spec 10.7.5)也在這裡:選單已定時與在帳本、成員變更時重查額度,通知沿用同一份結果。
//! `notify` 可能等檔案總管回應,在背景執行緒呼叫;前一則返回前不送下一則,期間新偏低的成員併入下一則。
//! 已通知的成員與期間記在 `desktop.json`(重開程式不重送);檔案毀損時只記在記憶體,不覆寫原檔。

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use slint::{ModelRc, SharedString, Timer, TimerMode, VecModel};
use spillway_core::quota::{self, MemberQuota};
use spillway_core::rusqlite::{self, Connection};
use spillway_core::store::settings as store;
use spillway_core::time::OffsetDateTime;

use super::{PageContext, PageController, PageId};
use crate::data::{DataError, DataResult, DataService, Domain};
use crate::settings::SettingsFile;
use crate::view::{self, GatewayStatus};
use crate::{DesktopTray, MainWindow, TrayApi};

/// 跨日與冷卻到期不會寫資料庫,所以另外定時重查。
const REFRESH: Duration = Duration::from_secs(60);
const MAX_ROWS: usize = 8;
const CELLS: usize = 10;

/// 剩餘比例在此以下(含)就通知(Q6)。
pub const LOW_RATIO: f64 = 0.10;
/// `desktop.json` 內已通知紀錄的鍵:成員 id → 期間(見 [`Low::period`])。
pub const NOTIFIED_KEY: &str = "low_quota_notified";

/// 送出一則系統通知(標題、內文);會阻塞,只在背景執行緒呼叫。
pub type Notifier = Arc<dyn Fn(&str, &str) -> std::io::Result<()> + Send + Sync>;

/// 可注入的外部動作;`None` 用正式實作。
#[derive(Default)]
pub struct TrayDeps {
    pub notify: Option<Notifier>,
}

#[derive(Default)]
pub struct TrayController {
    deps: RefCell<TrayDeps>,
    state: RefCell<Option<Rc<State>>>,
    tray: RefCell<Option<slint::Weak<DesktopTray>>>,
}

impl TrayController {
    pub fn new(deps: TrayDeps) -> Self {
        Self { deps: RefCell::new(deps), ..Self::default() }
    }
}

impl PageController for TrayController {
    fn id(&self) -> PageId {
        PageId::Tray
    }

    fn attach(&self, _ui: &MainWindow, ctx: &PageContext) {
        let Some(tray) = &ctx.tray else { return };
        let Some(t) = tray.upgrade() else { return };
        *self.tray.borrow_mut() = Some(tray.clone());
        let api = t.global::<TrayApi>();
        api.set_has_gateway(ctx.gateway.is_some());
        if let Some(g) = &ctx.gateway {
            let g = g.clone();
            api.on_pause_toggled(move || if g.is_paused() { g.resume() } else { g.pause() });
        }
        let Some(data) = &ctx.data else { return };
        let notify = self.deps.take().notify.unwrap_or_else(|| Arc::new(|title: &str, body: &str| spillway_platform::notify(title, body)));
        let state = Rc::new(State {
            tray: tray.clone(),
            data: data.clone(),
            prefs: ctx.prefs.clone(),
            notify,
            low: RefCell::default(),
            sending: Cell::new(false),
            shown: RefCell::default(),
            loading: Cell::new(false),
            stale: Cell::new(false),
            timer: Timer::default(),
        });
        CURRENT.with(|c| *c.borrow_mut() = Rc::downgrade(&state));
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

    fn on_gateway_status(&self, _ui: &MainWindow, status: &GatewayStatus) {
        let Some(t) = self.tray.borrow().as_ref().and_then(slint::Weak::upgrade) else { return };
        let m = view::gateway_menu(status);
        let api = t.global::<TrayApi>();
        api.set_paused(m.paused);
        api.set_pause_enabled(m.pause_enabled);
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
    prefs: Rc<RefCell<SettingsFile>>,
    notify: Notifier,
    /// 最近一次查得的偏低成員。
    low: RefCell<Vec<Low>>,
    /// 通知送出中(背景執行緒尚未返回)。
    sending: Cell<bool>,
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
                let all = quota::member_quota_rows(c, now)?;
                let ids: BTreeSet<String> = all.iter().map(|m| m.id.clone()).collect();
                Ok((store::api_spend_today(c, now)?, rows_of(c, &all, now)?, low_members(&all), ids))
            },
            |r| {
                if let Some(s) = current() {
                    s.loaded(r);
                }
            },
        );
    }

    fn loaded(&self, r: DataResult<(f64, MemberRows, Vec<Low>, BTreeSet<String>)>) {
        self.loading.set(false);
        let Some(tray) = self.tray.upgrade() else { return };
        let api = tray.global::<TrayApi>();
        match r {
            Ok((spend, m, low, ids)) => {
                // F4(CHG-20261218-01 決策 10):已刪除成員的通知紀錄移除;有移除才寫回
                {
                    let mut prefs = self.prefs.borrow_mut();
                    if retain_notified(&mut prefs, &ids) {
                        let _ = prefs.save();
                    }
                }
                api.set_spend_text(format!("今日 API 花費 ${spend:.2}").into());
                api.set_note(SharedString::new());
                api.set_can_clear(m.cooling);
                self.show_rows(&api, m.rows);
                *self.low.borrow_mut() = low;
                self.notify_low();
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

    /// 開關開啟且有本期尚未通知的偏低成員時,合併成一則在背景送出。
    fn notify_low(&self) {
        if self.sending.get() || !self.prefs.borrow().values.low_quota_notify {
            return;
        }
        let due = due(&self.low.borrow(), &notified(&self.prefs.borrow()));
        if due.is_empty() {
            return;
        }
        self.sending.set(true);
        let (title, body) = low_message(&due);
        let (notify, data) = (self.notify.clone(), self.data.clone());
        std::thread::spawn(move || {
            let ok = notify(&title, &body).is_ok();
            // 經資料服務的派送回到 GUI 執行緒(它在關閉中也會回呼)
            data.query(|_| Ok(()), move |_| {
                if let Some(s) = current() {
                    s.notified(&due, ok);
                }
            });
        });
    }

    /// 送出成功才記為已通知;失敗時下次重查再試。
    fn notified(&self, due: &[Low], ok: bool) {
        self.sending.set(false);
        if !ok {
            return;
        }
        {
            let mut prefs = self.prefs.borrow_mut();
            let mut map = notified(&prefs);
            for l in due {
                map.insert(l.id.clone(), l.period.clone());
            }
            let value = map.into_iter().map(|(k, v)| (k, serde_json::Value::String(v))).collect();
            prefs.values.extra.insert(NOTIFIED_KEY.to_owned(), serde_json::Value::Object(value));
            // 毀損時 `save` 不寫檔;寫入失敗也只留在記憶體,本次執行不重送
            let _ = prefs.save();
        }
        self.notify_low();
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
    rows_of(conn, &quota::member_quota_rows(conn, now)?, now)
}

fn rows_of(conn: &Connection, all: &[MemberQuota], now: OffsetDateTime) -> rusqlite::Result<MemberRows> {
    let cooling = all.iter().any(MemberQuota::cooling);
    let mut listed: Vec<&MemberQuota> = all.iter().filter(|m| m.enabled && (m.cooling() || !m.unlimited)).collect();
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

// ---------------------------------------------------------------- 低額度通知

/// 偏低的成員與其計算期間。
#[derive(Debug, Clone, PartialEq)]
pub struct Low {
    pub id: String,
    /// 期間起點的 Unix 秒數;「不重置」的額度沒有期間,為 `none`(只通知一次)。
    pub period: String,
    pub ratio: f64,
}

/// 啟用、有上限且剩餘比例在 [`LOW_RATIO`] 以下(含)的成員,依 id 排序。
pub fn low_members(all: &[MemberQuota]) -> Vec<Low> {
    let mut v: Vec<Low> = all
        .iter()
        .filter(|m| m.enabled && !m.unlimited && m.limit_amount.is_some() && m.ratio <= LOW_RATIO)
        .map(|m| Low {
            id: m.id.clone(),
            period: m.period_start.map_or_else(|| "none".to_owned(), |t| t.unix_timestamp().to_string()),
            ratio: m.ratio,
        })
        .collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// 本期還沒通知過的成員。
pub fn due(low: &[Low], notified: &BTreeMap<String, String>) -> Vec<Low> {
    low.iter().filter(|l| notified.get(&l.id) != Some(&l.period)).cloned().collect()
}

/// 合併成一則:標題固定,內文列出各成員的剩餘百分比(與選單的文字條同樣捨去小數)。
pub fn low_message(due: &[Low]) -> (String, String) {
    let parts: Vec<String> = due.iter().map(|l| format!("{} 剩 {}%", l.id, (l.ratio.clamp(0.0, 1.0) * 100.0 + 1e-9).floor())).collect();
    ("Spillway:成員額度偏低".to_owned(), parts.join("、"))
}

/// 只留下 `ids` 內成員的已通知紀錄;有移除時回傳 true(呼叫端寫回 `desktop.json`)。
pub fn retain_notified(prefs: &mut SettingsFile, ids: &BTreeSet<String>) -> bool {
    let Some(serde_json::Value::Object(map)) = prefs.values.extra.get_mut(NOTIFIED_KEY) else { return false };
    let before = map.len();
    map.retain(|k, _| ids.contains(k));
    map.len() != before
}

/// `desktop.json` 的已通知紀錄;缺少或型別不符的項目略過。
pub fn notified(prefs: &SettingsFile) -> BTreeMap<String, String> {
    let Some(serde_json::Value::Object(map)) = prefs.values.extra.get(NOTIFIED_KEY) else { return BTreeMap::new() };
    map.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned()))).collect()
}

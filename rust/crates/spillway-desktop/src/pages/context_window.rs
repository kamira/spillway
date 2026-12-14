//! D-9 Context 視窗(CHG-20261207-04)。歸屬:D-5 帳本 + D-9 Context 視窗 的分頁 CHG。
//!
//! 帳本頁以 [`open`] 開啟;每次都是新視窗(決策 15)。上一筆、下一筆依帳本「目前」的篩選與排序,帳本改變時由
//! [`set_query`] 通知(決策 14)。每個視窗同時最多一個查詢,連按時依序移動,不會漏掉。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use slint::{CloseRequestResponse, ComponentHandle, PlatformError};
use spillway_core::rusqlite::Connection;
use spillway_core::store::ledger::{self, Location, PayloadView, Step};

use super::ledger::{
    Clock, Entry, LedgerQuery, LogCounter, cost, int, load_entry, open_related_logs, related_text, seconds, snapshot, status_kind,
};
use super::{PageController, PageId};
use crate::data::{DataResult, DataService, Domain};
use crate::{ContextWindow, ContextWindowApi, MainWindow};

#[derive(Default)]
pub struct ContextWindowController {}

impl PageController for ContextWindowController {
    fn id(&self) -> PageId {
        PageId::ContextWindow
    }

    fn on_data_changed(&self, _ui: &MainWindow, domain: Domain) {
        if matches!(domain, Domain::Ledger | Domain::Members | Domain::Settings) {
            refresh_all();
        }
    }
}

struct Win {
    key: u64,
    window: ContextWindow,
    main: slint::Weak<MainWindow>,
    data: DataService,
    counter: Option<LogCounter>,
    clock: Clock,
    /// 目前顯示的帳本列。
    id: Cell<i64>,
    /// 還沒執行的移動:正數往下、負數往上。
    pending: Cell<i32>,
    /// 需要重新讀取(資料或帳本的篩選改變)。
    stale: Cell<bool>,
    busy: Cell<bool>,
    /// 讀取的序號;相關日誌筆數回來時序號不同就丟棄。
    seq: Cell<u64>,
}

#[derive(Default)]
struct Windows {
    next_key: u64,
    query: LedgerQuery,
    list: Vec<Rc<Win>>,
}

thread_local! {
    static WINDOWS: RefCell<Windows> = RefCell::default();
}

fn all() -> Vec<Rc<Win>> {
    WINDOWS.with(|w| w.borrow().list.clone())
}

fn find(key: u64) -> Option<Rc<Win>> {
    all().into_iter().find(|w| w.key == key)
}

/// 開啟中的視窗,依開啟順序(測試用)。
pub fn windows() -> Vec<ContextWindow> {
    all().iter().map(|w| w.window.clone_strong()).collect()
}

/// 帳本的篩選或排序改變:已開的視窗更新位置。
pub(super) fn set_query(q: &LedgerQuery) {
    let changed = WINDOWS.with(|w| {
        let mut w = w.borrow_mut();
        let changed = w.query != *q;
        w.query = q.clone();
        changed
    });
    if changed {
        refresh_all();
    }
}

fn refresh_all() {
    for w in all() {
        w.stale.set(true);
        w.run();
    }
}

/// 重讀顯示中的內容,過了保存期限就收起(由帳本頁定時呼叫)。
pub(super) fn recheck_expiry() {
    for w in all().into_iter().filter(|w| w.window.global::<ContextWindowApi>().get_has_content()) {
        w.stale.set(true);
        w.run();
    }
}

/// 以新視窗顯示帳本列 `id`。
pub(super) fn open(
    main: &MainWindow,
    data: DataService,
    counter: Option<LogCounter>,
    clock: Clock,
    q: &LedgerQuery,
    id: i64,
) -> Result<(), PlatformError> {
    set_query(q);
    let window = ContextWindow::new()?;
    let key = WINDOWS.with(|w| {
        let mut w = w.borrow_mut();
        w.next_key += 1;
        w.next_key
    });
    let api = window.global::<ContextWindowApi>();
    api.on_step(move |d| {
        if let Some(w) = find(key) {
            w.pending.set(w.pending.get() + d);
            w.run();
        }
    });
    api.on_related_logs(move || {
        if let Some((w, main)) = find(key).and_then(|w| w.main.upgrade().map(|m| (w, m))) {
            // 主視窗可能已縮到系統匣或最小化;被本視窗蓋住時移到前面,等外殼的共用函式(CHG-20261208-03)
            let _ = main.show();
            main.window().set_minimized(false);
            open_related_logs(&main, w.id.get());
        }
    });
    window.window().on_close_requested(move || {
        close(key);
        CloseRequestResponse::HideWindow
    });
    window.show()?;
    let win = Rc::new(Win {
        key,
        window,
        main: main.as_weak(),
        data,
        counter,
        clock,
        id: Cell::new(id),
        pending: Cell::new(0),
        stale: Cell::new(true),
        busy: Cell::new(false),
        seq: Cell::new(0),
    });
    WINDOWS.with(|w| w.borrow_mut().list.push(win.clone()));
    win.run();
    Ok(())
}

/// 移出清單並釋放內容。正在執行該視窗的 callback,所以元件本身延到下一輪事件迴圈才釋放。
fn close(key: u64) {
    let removed = WINDOWS.with(|w| {
        let list = &mut w.borrow_mut().list;
        list.iter().position(|w| w.key == key).map(|i| list.remove(i))
    });
    if let Some(win) = removed {
        win.clear();
        slint::Timer::single_shot(Duration::ZERO, move || drop(win));
    }
}

struct View {
    entry: Option<Entry>,
    at: Option<Location>,
    total: i64,
    id: i64,
}

/// 讀取 `id`(或依篩選相鄰的一筆)與它在帳本目前篩選中的位置。
fn fetch(conn: &Connection, q: &LedgerQuery, id: i64, step: Option<Step>, now: i64) -> DataResult<View> {
    let filter = q.nav.filter(conn, now)?;
    let id = match step {
        Some(s) => ledger::neighbor(conn, &filter, q.order, id, s)?.unwrap_or(id),
        None => id,
    };
    Ok(View {
        entry: load_entry(conn, id, now)?,
        at: ledger::locate(conn, &filter, q.order, id)?,
        total: ledger::count(conn, &filter)?,
        id,
    })
}

impl Win {
    fn run(&self) {
        if self.busy.get() {
            return;
        }
        let pending = self.pending.get();
        let step = match pending {
            0 if !self.stale.get() => return,
            0 => None,
            1.. => Some(Step::Next),
            _ => Some(Step::Previous),
        };
        self.pending.set(pending - pending.signum());
        self.stale.set(false);
        self.busy.set(true);
        self.seq.set(self.seq.get() + 1);
        let (key, id, now) = (self.key, self.id.get(), (self.clock)());
        let q = WINDOWS.with(|w| w.borrow().query.clone());
        self.data.query(
            move |c| snapshot(c, |c| fetch(c, &q, id, step, now)),
            move |r| {
                // 視窗已關閉時找不到,結果直接丟棄
                if let Some(w) = find(key) {
                    w.busy.set(false);
                    w.show(r);
                    w.run();
                }
            },
        );
    }

    fn show(&self, r: DataResult<View>) {
        let api = self.window.global::<ContextWindowApi>();
        let view = match r {
            Ok(v) => v,
            Err(e) => {
                self.clear();
                api.set_message(format!("讀取內容失敗:{e}").into());
                return;
            }
        };
        // 只在換筆時捲回開頭;定時重讀同一筆不動使用者的捲動位置
        if self.id.replace(view.id) != view.id {
            api.set_entry(api.get_entry().wrapping_add(1));
            api.set_related_text(related_text(None, true).into());
        }
        let (Some(e), Some(at)) = (view.entry, view.at) else {
            self.clear();
            api.set_message(format!("找不到帳本列 #{}", view.id).into());
            return;
        };
        let after = view.total - at.before - i64::from(at.in_filter);
        api.set_has_prev(at.before > 0);
        api.set_has_next(after > 0);
        api.set_position_text(if at.in_filter {
            format!("依帳本目前的篩選:第 {} / {} 筆", int(Some(at.before + 1)), int(Some(view.total))).into()
        } else {
            "不在目前的篩選內".into()
        });
        let (row, payload) = (&e.row, match &e.payload {
            PayloadView::Ok(p) => Some(p),
            _ => None,
        });
        api.set_window_title(format!("Context — #{} {}", row.id, e.path()).into());
        api.set_has_row(true);
        api.set_route(row.route_name.as_deref().unwrap_or("—").into());
        api.set_member(match row.slot {
            Some(s) => format!("{}(slot {s})", e.member()).into(),
            None => e.member().into(),
        });
        api.set_status(row.status.as_str().into());
        api.set_kind(status_kind(&row.status));
        api.set_tokens(format!("{} 入 / {} 出", int(row.tokens_in), int(row.tokens_out)).into());
        api.set_cost(cost(row.cost_usd).into());
        api.set_latency(seconds(row.latency_ms, "秒").into());
        api.set_details(e.details().into());
        api.set_error(row.error.as_deref().unwrap_or_default().into());
        api.set_truncated(payload.is_some_and(|p| p.truncated));
        api.set_time_text(format!("{}(本機時間)", row.local_ts).into());
        api.set_redaction_text(payload.map_or("", |p| if p.redacted { "已遮罩" } else { "未遮罩" }).into());
        api.set_message(e.message().into());
        api.set_request(payload.map(|p| p.request_json.as_str()).unwrap_or_default().into());
        api.set_response(payload.and_then(|p| p.response_text.as_deref()).unwrap_or_default().into());
        api.set_has_content(payload.is_some());
        if let Some(counter) = &self.counter {
            let (key, seq, id) = (self.key, self.seq.get(), row.id);
            counter.count(id, move |n| {
                if let Some(w) = find(key).filter(|w| w.seq.get() == seq) {
                    w.window.global::<ContextWindowApi>().set_related_text(related_text(n, true).into());
                }
            });
        }
    }

    /// 清掉紀錄與內容(讀取失敗、關閉視窗)。
    fn clear(&self) {
        let api = self.window.global::<ContextWindowApi>();
        api.set_has_row(false);
        api.set_has_content(false);
        api.set_related_text(related_text(None, true).into());
        api.set_request("".into());
        api.set_response("".into());
        api.set_error("".into());
        api.set_position_text("".into());
        api.set_redaction_text("".into());
        api.set_time_text("".into());
    }
}

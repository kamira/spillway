//! D-1 總覽(CHG-20261216-02;spec 10.3 D-1、10.4)。歸屬:D-1 總覽 的分頁 CHG——只有該 CHG 修改本檔。
//! 契約見 `super::PageController`;UI 狀態放 `OverviewApi` global,資料經 `PageContext::data`。
//!
//! 數字來源:剩餘額度、冷卻、近 24 小時請求、預估可用天數取 `spillway_core::quota::member_quota_rows`(決策 1);
//! 趨勢線與摘要卡取 `store::ledger::{daily_usage, summary}`;清除冷卻用 `store::members::clear_cooldowns`(決策 11)。
//! 正在顯示時,`on_shown`、`Members`/`Ledger` 事件、每 30 秒各重查一次;查詢帶序號,較舊的結果丟棄(決策 6)。
//! 格式化函式為公開的純函式,供 `tests/page_overview.rs` 表列測試。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use slint::{ComponentHandle, ModelRc, VecModel};
use spillway_core::quota::{self, MemberQuota};
use spillway_core::rusqlite::Connection;
use spillway_core::store::ledger::{self, DailyUsage, Period, Summary};
use spillway_core::store::members;
use spillway_core::time::OffsetDateTime;

use super::ledger::LedgerNav;
use super::{PageContext, PageController, PageId};
use crate::data::{DataError, DataResult, DataService, Domain};
use crate::gateway::GatewayHost;
use crate::view::{GatewayStatus, Page};
use crate::{MainWindow, OverviewApi, OverviewCard, OverviewPoint, OverviewRow, ViewState};

/// 自動更新的間隔(mockup「每 30 秒自動更新」)。
pub const REFRESH: Duration = Duration::from_secs(30);
const DASH: &str = "—";

/// 趨勢線的畫布(mockup 84×22);點的 x 為 2 + 13i,y 介於 3(最大值)與 20(0)之間。
pub const TREND_W: f32 = 84.0;
pub const TREND_H: f32 = 22.0;

// ================================================================ 純函式(格式)

/// 類型欄。
pub fn kind_text(kind: &str) -> &str {
    match kind {
        "cli" => "訂閱 CLI",
        "api" => "API",
        "local" => "local",
        other => other,
    }
}

/// 整數,千分位。
pub fn int(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// 金額,兩位小數:`$1.42`、`-$0.30`。
pub fn usd(v: f64) -> String {
    if v < 0.0 && format!("{:.2}", -v) != "0.00" { format!("-${:.2}", -v) } else { format!("${:.2}", v.abs()) }
}

/// 剩餘額度欄(決策 8)。
#[derive(Debug, Clone, PartialEq)]
pub struct Remaining {
    pub text: String,
    /// 額度條的比例 0–1;`None` 不畫條。
    pub bar: Option<f32>,
    /// 0 綠、1 橘、2 紅。
    pub level: i32,
    /// 文字用紅色(負值)。
    pub negative: bool,
}

fn level(ratio: f64) -> i32 {
    if ratio <= 0.1 {
        2
    } else if ratio <= 0.3 {
        1
    } else {
        0
    }
}

fn pct(ratio: f64) -> String {
    format!("{}%", (ratio.clamp(0.0, 1.0) * 100.0).round() as i64)
}

pub fn remaining(q: &MemberQuota) -> Remaining {
    let ratio = q.ratio.clamp(0.0, 1.0);
    if q.cooling() {
        let r = if q.unlimited { 0.0 } else { ratio };
        return Remaining { text: pct(r), bar: Some(r as f32), level: level(r), negative: false };
    }
    if q.unlimited || q.remaining.is_none() {
        return if q.kind == "cli" {
            Remaining { text: "不回報".into(), bar: None, level: 0, negative: false }
        } else {
            Remaining { text: "無限制".into(), bar: Some(1.0), level: 0, negative: false }
        };
    }
    let rem = q.remaining.unwrap_or(0.0);
    let text = if q.budget_type.as_deref() == Some("credit_pool") { pct(ratio) } else { usd(rem) };
    Remaining { text, bar: Some(ratio as f32), level: level(ratio), negative: rem < 0.0 }
}

/// 預估可用欄。
pub fn days_text(est: Option<f64>) -> String {
    match est {
        None => DASH.into(),
        Some(d) if d.is_nan() => DASH.into(),
        Some(d) if d < 1.0 => "不到 1 天".into(),
        Some(d) if d > 90.0 => "90 天以上".into(),
        Some(d) => format!("約 {} 天", d.floor() as i64),
    }
}

/// 冷卻到期時間(本機 `YYYY-MM-DD HH:MM:SS`):今天為 `HH:MM`,不是今天為 `MM-DD HH:MM`。
/// 狀態欄與提示列共用(CHG-20261218-01 決策 13)。
pub fn until_text(t: &str, today: &str) -> String {
    let hm = t.get(11..16).unwrap_or(t);
    if t.get(..10) == Some(today) { hm.to_owned() } else { format!("{} {hm}", t.get(5..10).unwrap_or("")) }
}

/// 狀態欄的種類:0 可用、1 冷卻(紅)、2 停用(灰)。
pub fn status(cooling_local: Option<&str>, today: &str, enabled: bool) -> (String, i32) {
    if let Some(t) = cooling_local {
        return (format!("冷卻至 {}", until_text(t, today)), 1);
    }
    if !enabled {
        return ("已停用".into(), 2);
    }
    ("可用".into(), 0)
}

/// 冷卻原因的說明。
pub fn reason_text(reason: Option<&str>) -> &str {
    match reason {
        Some("quota_exhausted") => "上游回報額度用完",
        Some("rate_limited") => "上游回報速率限制",
        _ => "冷卻中",
    }
}

/// 一個成員的趨勢(spec 10.4)。
#[derive(Debug, Clone, PartialEq)]
pub struct Trend {
    /// 由舊到新 7 個值;花費(美元)或請求數。
    pub values: [f64; 7],
    pub cost: bool,
    pub cooled: [bool; 7],
}

impl Trend {
    /// 7 日內有 `cost_usd` 不為 NULL 的列就畫花費,否則畫請求數(10.4.2);沒有紀錄時全為 0 的請求數。
    pub fn from_usage(u: Option<&DailyUsage>) -> Trend {
        let mut t = Trend { values: [0.0; 7], cost: false, cooled: [false; 7] };
        let Some(u) = u else { return t };
        t.cost = u.days.iter().any(|d| d.has_cost);
        for (i, d) in u.days.iter().take(7).enumerate() {
            t.values[i] = if t.cost { d.cost } else { d.requests as f64 };
            t.cooled[i] = d.cooled;
        }
        t
    }

    /// 日均 = 7 個點加總 ÷ 7(決策 E1)。
    pub fn average(&self) -> f64 {
        self.values.iter().sum::<f64>() / 7.0
    }

    pub fn average_text(&self) -> String {
        let a = self.average();
        if self.cost {
            format!("日均 {}", usd(a))
        } else {
            let s = format!("{a:.1}");
            format!("日均 {} 次", s.strip_suffix(".0").unwrap_or(&s))
        }
    }

    /// 7 個點在畫布上的位置;每列各自縮放、不畫座標軸,最大值為 0 時都在底線(10.4.6)。
    pub fn points(&self) -> [(f32, f32); 7] {
        let max = self.values.iter().copied().fold(0.0_f64, f64::max);
        let mut out = [(0.0, 0.0); 7];
        for (i, v) in self.values.iter().enumerate() {
            let y = if max > 0.0 { 20.0 - (v.max(0.0) / max) as f32 * 17.0 } else { 20.0 };
            out[i] = (2.0 + 13.0 * i as f32, y);
        }
        out
    }

    /// Slint `Path` 的 `commands`。
    pub fn path(&self) -> String {
        let p = self.points();
        let mut s = format!("M {} {}", fmt_f(p[0].0), fmt_f(p[0].1));
        for (x, y) in &p[1..] {
            s.push_str(&format!(" L {} {}", fmt_f(*x), fmt_f(*y)));
        }
        s
    }

    /// 冷卻日的紅色菱形(半徑 3.5),一個 `Path` 畫全部;沒有冷卻日時為空字串(10.4.4)。
    pub fn cooled_path(&self) -> String {
        let p = self.points();
        let mut out = Vec::new();
        for (i, c) in self.cooled.iter().enumerate() {
            if *c {
                let (x, y) = p[i];
                let f = |v: f32| fmt_f(v);
                out.push(format!("M {} {} L {} {} L {} {} L {} {} Z", f(x), f(y - 3.5), f(x + 3.5), f(y), f(x), f(y + 3.5), f(x - 3.5), f(y)));
            }
        }
        out.join(" ")
    }

    /// 7 個值的文字(提示與無障礙),例如「$1.20、$0.00、…」。
    pub fn values_text(&self) -> String {
        let v: Vec<String> = self.values.iter().map(|v| if self.cost { usd(*v) } else { int(*v as i64) }).collect();
        v.join("、")
    }
}

fn fmt_f(v: f32) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_owned()
}

/// 摘要卡(決策 C1):標題、數字、小字。
pub fn cards(s: &Summary, cooling: &[String]) -> [(String, String, String); 4] {
    let diff = s.requests_24h - s.requests_prev_24h;
    let diff_text = match diff {
        0 => "與前 24 小時相同".to_owned(),
        d if d > 0 => format!("比前 24 小時多 {}", int(d)),
        d => format!("比前 24 小時少 {}", int(-d)),
    };
    let names = match cooling.len() {
        0 => "沒有成員冷卻中".to_owned(),
        n if n <= 3 => cooling.join("、"),
        n => format!("{} 等 {n} 個", cooling[..3].join("、")),
    };
    [
        ("近 24 小時請求".into(), int(s.requests_24h), diff_text),
        ("今日 API 花費".into(), usd(s.api_spend_today), format!("本月 {}", usd(s.api_spend_month))),
        ("分流到 API/local".into(), format!("{} / {}", int(s.overflow_api), int(s.overflow_local)), "近 24 小時".into()),
        ("冷卻中成員".into(), int(cooling.len() as i64), names),
    ]
}

/// 冷卻提示列(決策 10):標題、說明、按鈕文字。沒有冷卻中成員時為 `None`。
pub fn infobar(cooling: &[(String, Option<String>, String)], today: &str) -> Option<(String, String, String)> {
    match cooling {
        [] => None,
        [(id, reason, until)] => Some((
            format!("{id} 冷卻中"),
            format!("{},{} 自動恢復。", reason_text(reason.as_deref()), until_text(until, today)),
            "清除冷卻".into(),
        )),
        many => {
            let ids: Vec<&str> = many.iter().map(|(id, _, _)| id.as_str()).collect();
            Some((format!("{} 個成員冷卻中", many.len()), ids.join("、"), "清除所有冷卻".into()))
        }
    }
}

/// 跳到帳本:該成員、近 7 天(決策 12;AC-23)。
pub fn ledger_filter(member: &str) -> String {
    LedgerNav { deployment: Some(member.to_owned()), period: Some(Period::Last7Days), ..LedgerNav::default() }.to_json()
}

/// 跳到成員頁並選取(決策 13)。
pub fn member_filter(member: &str) -> String {
    serde_json::json!({ "member": member }).to_string()
}

// ================================================================ 查詢

/// 一次更新讀到的資料(資料執行緒產生,送回 GUI 執行緒)。
pub struct Loaded {
    pub quota: Vec<MemberQuota>,
    pub usage: Vec<DailyUsage>,
    pub summary: Summary,
    /// 本機今日 `YYYY-MM-DD`。
    pub today: String,
    /// 冷卻中成員的冷卻期限(本機 `YYYY-MM-DD HH:MM:SS`)。
    pub cooling_local: BTreeMap<String, String>,
}

/// 在同一個讀交易內讀出額度、每日彙總與摘要。
pub fn load(conn: &Connection, now: i64) -> DataResult<Loaded> {
    let tx = conn.unchecked_transaction()?; // 只讀;離開時回滾
    let t = OffsetDateTime::from_unix_timestamp(now).map_err(|e| DataError::Invalid(e.to_string()))?;
    let quota = quota::member_quota_rows(&tx, t)?;
    let usage = ledger::daily_usage(&tx, now)?;
    let summary = ledger::summary(&tx, now)?;
    let today = ledger::local_time(&tx, now)?.get(..10).unwrap_or_default().to_owned();
    let mut cooling_local = BTreeMap::new();
    for q in &quota {
        if let Some(until) = q.cooling_until {
            cooling_local.insert(q.id.clone(), ledger::local_time(&tx, until.unix_timestamp())?);
        }
    }
    Ok(Loaded { quota, usage, summary, today, cooling_local })
}

// ================================================================ 控制器

pub type Clock = fn() -> i64;

fn system_clock() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[derive(Default)]
struct State {
    ui: slint::Weak<MainWindow>,
    data: Option<DataService>,
    gateway: Option<GatewayHost>,
    /// 最近一次查詢的序號;結果的序號不同就丟棄。
    seq: u64,
    busy: bool,
    /// 查詢進行中又被觸發:結果回來後再查一次。
    again: bool,
    /// 目前顯示的列(已排序),供 callback 以列號找成員。
    ids: Vec<String>,
    cooling: Vec<String>,
    desc: bool,
    last: Option<Rc<Loaded>>,
    /// 按「✕」時的冷卻成員集合;集合改變才再顯示提示列。
    dismissed: Option<Vec<String>>,
    paused: bool,
}

struct Inner {
    clock: Clock,
    st: RefCell<State>,
    timer: slint::Timer,
}

thread_local! {
    static CURRENT: RefCell<Weak<Inner>> = const { RefCell::new(Weak::new()) };
}

fn with_current(f: impl FnOnce(&Rc<Inner>)) {
    if let Some(i) = CURRENT.with(|c| c.borrow().upgrade()) {
        f(&i);
    }
}

pub struct OverviewController {
    inner: Rc<Inner>,
}

impl Default for OverviewController {
    fn default() -> Self {
        Self::with_clock(system_clock)
    }
}

impl OverviewController {
    /// 指定時鐘(測試用)。
    pub fn with_clock(clock: Clock) -> Self {
        OverviewController { inner: Rc::new(Inner { clock, st: RefCell::default(), timer: slint::Timer::default() }) }
    }

    /// 自動更新的計時器是否在執行(測試用)。
    pub fn timer_running(&self) -> bool {
        self.inner.timer.running()
    }
}

impl PageController for OverviewController {
    fn id(&self) -> PageId {
        PageId::Overview
    }

    fn attach(&self, ui: &MainWindow, ctx: &PageContext) {
        let i = &self.inner;
        {
            let mut st = i.st.borrow_mut();
            st.ui = ui.as_weak();
            st.data = ctx.data.clone();
            st.gateway = ctx.gateway.clone();
            st.paused = ctx.gateway.as_ref().is_some_and(GatewayHost::is_paused);
        }
        CURRENT.with(|c| *c.borrow_mut() = Rc::downgrade(i));
        let api = ui.global::<OverviewApi>();
        api.on_refresh(|| with_current(|i| {
            i.notice("", false);
            i.reload();
        }));
        api.on_sort_clicked(|| with_current(|i| {
            let desc = !i.st.borrow().desc;
            i.st.borrow_mut().desc = desc;
            i.render();
        }));
        api.on_open_trend(|n| with_current(|i| i.go(n, Page::Ledger, ledger_filter)));
        api.on_open_member(|n| with_current(|i| i.go(n, Page::Members, member_filter)));
        api.on_go_members(|| with_current(|i| {
            if let Some(ui) = i.ui() {
                ui.invoke_navigate(Page::Members.index() as i32, "".into());
            }
        }));
        api.on_clear_row(|n| with_current(|i| {
            let id = i.st.borrow().ids.get(usize::try_from(n).unwrap_or(usize::MAX)).cloned();
            if let Some(id) = id {
                i.clear(vec![id]);
            }
        }));
        api.on_clear_all(|| with_current(|i| {
            let ids = i.st.borrow().cooling.clone();
            i.clear(ids);
        }));
        api.on_dismiss_infobar(|| with_current(|i| {
            let c = i.st.borrow().cooling.clone();
            i.st.borrow_mut().dismissed = Some(c);
            i.render();
        }));
        api.on_toggle_pause(|| with_current(|i| i.toggle_pause()));
        api.set_can_pause(ctx.gateway.is_some());
        api.set_paused(i.st.borrow().paused);
        if ctx.data.is_none() {
            api.set_state(ViewState::Error);
            api.set_message("資料服務未啟動,無法讀取額度".into());
        }
    }

    fn on_shown(&self, _ui: &MainWindow) {
        let i = &self.inner;
        if !i.timer.running() {
            i.timer.start(slint::TimerMode::Repeated, REFRESH, || with_current(|i| i.tick()));
        }
        i.reload();
    }

    fn on_data_changed(&self, ui: &MainWindow, domain: Domain) {
        if ui.get_page() == Page::Overview.index() as i32 && matches!(domain, Domain::Members | Domain::Ledger) {
            self.inner.reload();
        }
    }

    fn on_gateway_status(&self, ui: &MainWindow, status: &GatewayStatus) {
        let paused = matches!(status, GatewayStatus::Paused { .. });
        self.inner.st.borrow_mut().paused = paused;
        ui.global::<OverviewApi>().set_paused(paused);
    }
}

impl Inner {
    fn ui(&self) -> Option<MainWindow> {
        self.st.borrow().ui.upgrade()
    }

    fn shown(&self) -> bool {
        self.ui().is_some_and(|ui| ui.get_page() == Page::Overview.index() as i32)
    }

    /// 30 秒計時:不在本頁時停掉,切回來時 `on_shown` 再啟動。
    fn tick(&self) {
        if self.shown() {
            self.reload();
        } else {
            self.timer.stop();
        }
    }

    fn notice(&self, text: &str, error: bool) {
        if let Some(ui) = self.ui() {
            let api = ui.global::<OverviewApi>();
            api.set_notice(text.into());
            api.set_notice_error(error);
        }
    }

    fn reload(&self) {
        let (data, seq) = {
            let mut st = self.st.borrow_mut();
            let Some(data) = st.data.clone() else { return };
            if st.busy {
                st.again = true;
                return;
            }
            st.busy = true;
            st.seq += 1;
            (data, st.seq)
        };
        if self.st.borrow().last.is_none()
            && let Some(ui) = self.ui()
        {
            ui.global::<OverviewApi>().set_state(ViewState::Loading);
        }
        let now = (self.clock)();
        data.query(move |c| load(c, now), move |r| with_current(|i| i.loaded(seq, r)));
    }

    fn loaded(&self, seq: u64, r: DataResult<Loaded>) {
        let again = {
            let mut st = self.st.borrow_mut();
            st.busy = false;
            std::mem::take(&mut st.again)
        };
        if seq == self.st.borrow().seq {
            match r {
                Ok(l) => {
                    self.st.borrow_mut().last = Some(Rc::new(l));
                    self.render();
                }
                Err(e) => {
                    if let Some(ui) = self.ui() {
                        let api = ui.global::<OverviewApi>();
                        api.set_state(ViewState::Error);
                        api.set_message(format!("無法讀取額度:{e}").into());
                    }
                }
            }
        }
        if again {
            self.reload();
        }
    }

    /// 依最近一次的資料與排序設定畫面。
    fn render(&self) {
        let Some(ui) = self.ui() else { return };
        let Some(l) = self.st.borrow().last.clone() else { return };
        let api = ui.global::<OverviewApi>();
        let desc = self.st.borrow().desc;
        let mut quota: Vec<&MemberQuota> = l.quota.iter().collect();
        quota.sort_by(|a, b| if desc { b.id.cmp(&a.id) } else { a.id.cmp(&b.id) });

        let cooling: Vec<(String, Option<String>, String)> = l
            .quota
            .iter()
            .filter_map(|q| l.cooling_local.get(&q.id).map(|t| (q.id.clone(), q.cooling_reason.clone(), t.clone())))
            .collect();
        let cooling_ids: Vec<String> = cooling.iter().map(|c| c.0.clone()).collect();

        let rows: Vec<OverviewRow> = quota.iter().map(|q| row(q, &l)).collect();
        let cards: Vec<OverviewCard> = cards(&l.summary, &cooling_ids)
            .into_iter()
            .map(|(title, value, sub)| OverviewCard { title: title.into(), value: value.into(), sub: sub.into() })
            .collect();
        let bar = infobar(&cooling, &l.today);
        let dismissed = self.st.borrow().dismissed.as_ref() == Some(&cooling_ids);
        {
            let mut st = self.st.borrow_mut();
            st.ids = quota.iter().map(|q| q.id.clone()).collect();
            st.cooling = cooling_ids.clone();
            if !dismissed {
                st.dismissed = None;
            }
        }
        api.set_cards(ModelRc::new(VecModel::from(cards)));
        api.set_rows(ModelRc::new(VecModel::from(rows)));
        api.set_sort_desc(desc);
        api.set_can_clear_all(!cooling_ids.is_empty());
        match bar {
            Some((title, text, button)) if !dismissed => {
                api.set_info_visible(true);
                api.set_info_title(title.into());
                api.set_info_text(text.into());
                api.set_info_button(button.into());
            }
            _ => api.set_info_visible(false),
        }
        if l.quota.is_empty() {
            api.set_state(ViewState::Empty);
            api.set_message("尚未加入成員".into());
        } else {
            api.set_state(ViewState::Ready);
            api.set_message("".into());
        }
    }

    fn go(&self, n: i32, page: Page, filter: fn(&str) -> String) {
        let id = self.st.borrow().ids.get(usize::try_from(n).unwrap_or(usize::MAX)).cloned();
        if let (Some(ui), Some(id)) = (self.ui(), id) {
            ui.invoke_navigate(page.index() as i32, filter(&id).into());
        }
    }

    fn clear(&self, ids: Vec<String>) {
        let Some(data) = self.st.borrow().data.clone() else { return };
        if ids.is_empty() {
            return;
        }
        let done_text = if ids.len() == 1 { format!("已清除 {} 的冷卻", ids[0]) } else { format!("已清除 {} 個成員的冷卻", ids.len()) };
        data.write(
            [Domain::Members],
            move |tx| {
                let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
                Ok(members::clear_cooldowns(tx, &refs)?)
            },
            move |r: DataResult<usize>| {
                with_current(|i| match r {
                    Ok(_) => i.notice(&done_text, false),
                    Err(e) => i.notice(&format!("清除冷卻失敗:{e}"), true),
                })
            },
        );
    }

    fn toggle_pause(&self) {
        let (gw, paused) = {
            let st = self.st.borrow();
            (st.gateway.clone(), st.paused)
        };
        let Some(gw) = gw else { return };
        if paused { gw.resume() } else { gw.pause() }
    }
}

fn row(q: &MemberQuota, l: &Loaded) -> OverviewRow {
    let rem = remaining(q);
    let trend = Trend::from_usage(l.usage.iter().find(|u| u.deployment_id == q.id));
    let pts = trend.points();
    let (status_text, status_kind) = status(l.cooling_local.get(&q.id).map(String::as_str), &l.today, q.enabled);
    let point = |(x, y): (f32, f32)| OverviewPoint { x, y };
    let unit = if trend.cost { "每日花費" } else { "每日請求數" };
    let avg = trend.average_text();
    OverviewRow {
        id: q.id.as_str().into(),
        kind: kind_text(&q.kind).into(),
        remaining: rem.text.into(),
        bar: rem.bar.unwrap_or(-1.0),
        level: rem.level,
        negative: rem.negative,
        days: days_text(q.est_days_left).into(),
        trend: trend.path().into(),
        cooled: trend.cooled_path().into(),
        today: point(pts[6]),
        trend_label: format!("{} 近 7 天{unit},{avg}", q.id).into(),
        trend_values: format!("{unit}:{}", trend.values_text()).into(),
        avg: avg.into(),
        requests: int(q.requests_24h).into(),
        status: status_text.into(),
        status_kind,
        cooling: q.cooling(),
    }
}

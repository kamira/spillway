//! 匯入設定檔(spec 3.1.9–3.1.13;Python `api/admin/config_file.parse` 與 `configio.apply`)。
//!
//! - [`plan`] 讀取並驗證整份檔案,錯誤一次列出(最多 [`MAX_ERRORS`] 筆),不回顯輸入值;
//! - [`preview`] 在交易內做完全部步驟後回滾,回傳與套用相同的計數;
//! - [`apply`] 依 Python 版的順序套用——targets 參照的成員必須存在 → replace 先確認匯入前的設定可還原並寫備份
//!   → 依序寫入成員、群組、route、設定 → replace 刪除檔案外的項目並把缺少的 context 鍵還原 → 最後檢查
//!   route 的目標群組存在、`single` 模組的供應商至多 1 個成員。
//!
//! 欄位規則沿用 D-2 的 `members::validate` 與 D-3 的名稱、選擇器檢查;這裡只補檔案層的型別與形狀檢查。
//! 刻意比 Python 版嚴格的地方(各在下方註明「Rust 較嚴」):`budget.limit_amount` 不接受字串數字;
//! `params`、`capabilities` 不接受 NaN、無限大與超出 64 位元的整數;context 鍵的整數不可超出 64 位元。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};
use serde_json::{Map, Number, Value};
use time::OffsetDateTime;
use time::macros::format_description;

use super::node::Node;
use super::yaml::{ConfigError, Part, format_path, parse};
use super::{KEY_MAX_BYTES, KEY_RECORD, KEY_RETENTION, MAX_BYTES_MIN, RETENTION_DAYS_MAX, export, secrets};
use crate::store::members::{self, Budget, Cardinality, Member, MemberError};
use crate::store::routes::{
    self, Effort, Group, Mode, Route, RouteSettings, RouteTarget, RoutesError, Selector, Target, Weight,
};

/// 驗證錯誤一次最多列出的筆數(Python `config_file.MAX_ERRORS`)。
pub const MAX_ERRORS: usize = 20;
const NAME_MAX: usize = 200;
const RESTORE_PRECHECK_PREFIX: &str = "匯入前的設定不符現行規則,replace 的備份將無法還原;請先修正:";

// ================================================================ 型別

/// 已驗證的設定檔。
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub members: Vec<Member>,
    pub groups: Vec<Group>,
    /// `targets` 為空表示檔案沒列順序(回到預設順序)。
    pub routes: Vec<Route>,
    /// 只含檔案中出現(且不是 null)的鍵。
    pub settings: PlanSettings,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlanSettings {
    pub record_default: Option<bool>,
    pub retention_days: Option<i64>,
    pub max_bytes: Option<i64>,
}

/// 讀取或驗證失敗。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    /// YAML 層(語法、anchor、深度、重複鍵、`version` 等)。
    Syntax(ConfigError),
    /// 欄位驗證,每筆為「路徑: 原因」,最多 [`MAX_ERRORS`] 筆。
    Invalid(Vec<String>),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::Syntax(e) => e.fmt(f),
            PlanError::Invalid(errors) => f.write_str(&errors.join("; ")),
        }
    }
}

impl std::error::Error for PlanError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    /// 只新增或取代檔案中的項目。
    Merge,
    /// 檔案以外的成員、群組、route 刪除,缺少的 context 鍵回到預設;先寫備份。
    Replace,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub members: usize,
    pub groups: usize,
    pub routes: usize,
}

/// 匯入(或預覽)的結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSummary {
    pub mode: ImportMode,
    pub dry_run: bool,
    pub created: Counts,
    pub updated: Counts,
    pub deleted: Counts,
    /// replace 寫的備份檔名(不含目錄);merge 與預覽為 `None`。
    pub backup: Option<String>,
    /// 新增或改了 privileged 欄位(憑證參照、URL 類參數、CLI 的參數與工作目錄、既有成員的供應商)的成員,依 id 排序。
    pub privileged: Vec<String>,
    /// 匯入前後出現過的全部成員 id(呼叫端據此讓健康狀態失效)。
    pub affected_ids: BTreeSet<String>,
}

/// 套用失敗;交易已回滾,本次寫的備份已刪除。訊息只含位置、名稱與原因,不含設定值。
#[derive(Debug)]
pub enum ImportError {
    /// 422:targets 參照不存在的成員、route 的目標群組不存在、replace 前的設定無法還原。
    Invalid { path: String, message: String },
    /// 409:`single` 模組的供應商匯入後超過 1 個成員。
    Single { provider: String, ids: Vec<String> },
    /// 備份目錄或檔案無法寫入。
    Backup(String),
    Db(rusqlite::Error),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Invalid { path, message } if path.is_empty() => f.write_str(message),
            ImportError::Invalid { path, message } => write!(f, "{path}: {message}"),
            ImportError::Single { provider, ids } => write!(
                f,
                "deployments: provider {} 的模組僅允許 1 個成員,匯入後共有 {} 個:{}",
                secrets::redact(provider),
                ids.len(),
                secrets::redact(&ids.join(", "))
            ),
            ImportError::Backup(why) => f.write_str(why),
            ImportError::Db(e) => write!(f, "資料庫錯誤:{e}"),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<rusqlite::Error> for ImportError {
    fn from(e: rusqlite::Error) -> Self {
        ImportError::Db(e)
    }
}

impl From<RoutesError> for ImportError {
    fn from(e: RoutesError) -> Self {
        match e {
            RoutesError::Sql(e) => ImportError::Db(e),
            other => ImportError::Invalid { path: String::new(), message: secrets::redact(&other.to_string()) },
        }
    }
}

impl From<MemberError> for ImportError {
    fn from(e: MemberError) -> Self {
        match e {
            MemberError::Sql(e) => ImportError::Db(e),
            other => ImportError::Invalid { path: "deployments".into(), message: secrets::redact(&other.to_string()) },
        }
    }
}

// ================================================================ 讀取與驗證

/// 讀取並驗證設定檔(位元組;可帶 UTF-8 BOM,上限 1 MiB)。
pub fn plan(bytes: &[u8]) -> Result<Plan, PlanError> {
    let root = parse(bytes).map_err(PlanError::Syntax)?;
    let mut c = Checker::default();
    let plan = c.document(&root);
    if c.errors.is_empty() {
        Ok(plan)
    } else {
        c.errors.truncate(MAX_ERRORS);
        Err(PlanError::Invalid(c.errors))
    }
}

/// 收集錯誤的走訪器。模型層的錯誤(型別、形狀、範圍)先,名稱檢查後,與 Python 版相同。
#[derive(Default)]
struct Checker {
    errors: Vec<String>,
    names: Vec<String>,
}

fn path(parts: &[Part]) -> String {
    format_path(parts)
}

fn key(k: &str) -> Part {
    Part::Key(k.to_owned())
}

/// Python `re` 的 `\s`(`str.isspace`)比 `char::is_whitespace` 多了 U+001C–U+001F。
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

impl Checker {
    fn fail(&mut self, at: &[Part], reason: impl AsRef<str>) {
        let p = path(at);
        let reason = reason.as_ref();
        self.errors.push(if p.is_empty() { reason.to_owned() } else { format!("{p}: {reason}") });
    }

    fn name_fail(&mut self, at: &[Part], reason: impl AsRef<str>) {
        self.names.push(format!("{}: {}", path(at), reason.as_ref()));
    }

    /// 只允許列出的鍵(Pydantic `extra="forbid"`)。
    fn only<'a>(&mut self, at: &[Part], node: &'a Node, allowed: &[&str]) -> Option<&'a [(String, Node)]> {
        let Node::Map(entries) = node else {
            self.fail(at, "必須是 mapping");
            return None;
        };
        for (k, _) in entries {
            if !allowed.contains(&k.as_str()) {
                self.fail(&[at, &[key(k)][..]].concat(), "不允許的欄位");
            }
        }
        Some(entries)
    }

    fn document(&mut self, root: &Node) -> Plan {
        let entries = self.only(&[], root, &["version", "settings", "deployments", "groups", "routes"]).unwrap_or(&[]);
        let get = |k: &str| entries.iter().find(|(name, _)| name == k).map(|(_, v)| v);
        let settings = get("settings").map(|n| self.settings(n)).unwrap_or_default();
        let members = get("deployments").map(|n| self.deployments(n)).unwrap_or_default();
        let groups = get("groups").map(|n| self.groups(n)).unwrap_or_default();
        let routes = get("routes").map(|n| self.routes(n)).unwrap_or_default();
        let names = std::mem::take(&mut self.names);
        self.errors.extend(names);
        Plan { members, groups, routes, settings }
    }

    // ---------------------------------------------------------------- settings

    fn settings(&mut self, node: &Node) -> PlanSettings {
        let at = [key("settings")];
        let mut out = PlanSettings::default();
        let Some(entries) = self.only(&at, node, &[KEY_RECORD, KEY_RETENTION, KEY_MAX_BYTES]) else {
            return out;
        };
        for (k, v) in entries {
            let here = [key("settings"), key(k)];
            if *v == Node::Null {
                continue; // 未給或 null:不變
            }
            match k.as_str() {
                KEY_RECORD => match v {
                    Node::Bool(b) => out.record_default = Some(*b),
                    _ => self.fail(&here, "必須是 true 或 false"),
                },
                KEY_RETENTION => match int64(v) {
                    Some(n) if (0..=RETENTION_DAYS_MAX).contains(&n) => out.retention_days = Some(n),
                    _ => self.fail(&here, format!("必須是 0–{RETENTION_DAYS_MAX} 的整數")),
                },
                KEY_MAX_BYTES => match int64(v) {
                    // Rust 較嚴:超出 64 位元的整數拒絕(Python 版照存,之後讀取時才出錯)
                    Some(n) if n >= MAX_BYTES_MIN => out.max_bytes = Some(n),
                    _ => self.fail(&here, format!("必須是至少 {MAX_BYTES_MIN} 的整數")),
                },
                _ => {}
            }
        }
        out
    }

    // ---------------------------------------------------------------- deployments

    fn deployments(&mut self, node: &Node) -> Vec<Member> {
        let Node::Seq(items) = node else {
            self.fail(&[key("deployments")], "必須是 list");
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for (i, item) in items.iter().enumerate() {
            let at = [key("deployments"), Part::Index(i)];
            if let Some(Node::Str(id)) = item.get("id")
                && !seen.insert(id.clone())
            {
                self.name_fail(&[&at[..], &[key("id")][..]].concat(), format!("重複的成員 id:{}", secrets::redact(id)));
            }
            if let Some(m) = self.member(&at, item) {
                out.push(m);
            }
        }
        out
    }

    fn member(&mut self, at: &[Part], node: &Node) -> Option<Member> {
        const KEYS: [&str; 11] = [
            "id",
            "model_name",
            "kind",
            "provider",
            "model",
            "params",
            "credential_ref",
            "capabilities",
            "enabled",
            "tags",
            "budget",
        ];
        let before = self.errors.len();
        let entries = self.only(at, node, &KEYS)?;
        let get = |k: &str| entries.iter().find(|(name, _)| name == k).map(|(_, v)| v);
        let field = |k: &str| [at, &[key(k)][..]].concat();
        let text = |c: &mut Self, k: &str, required: bool| -> Option<String> {
            match get(k) {
                Some(Node::Str(s)) => Some(s.clone()),
                None if !required => None,
                None => {
                    c.fail(&field(k), "必填");
                    None
                }
                Some(_) => {
                    c.fail(&field(k), "必須是字串");
                    None
                }
            }
        };
        let id = text(self, "id", true);
        let model_name = text(self, "model_name", true);
        let kind = text(self, "kind", true);
        let provider = text(self, "provider", true);
        let model = text(self, "model", true);
        let credential_ref = match get("credential_ref") {
            None | Some(Node::Null) => None,
            Some(Node::Str(s)) => Some(s.clone()),
            Some(_) => {
                self.fail(&field("credential_ref"), "必須是字串或 null");
                None
            }
        };
        let params = match get("params") {
            None => Map::new(),
            Some(n) => self.object(&field("params"), n).unwrap_or_default(),
        };
        let capabilities = match get("capabilities") {
            None => Map::new(),
            Some(n) => self.object(&field("capabilities"), n).unwrap_or_default(),
        };
        let enabled = match get("enabled") {
            None => true,
            Some(Node::Bool(b)) => *b,
            Some(_) => {
                self.fail(&field("enabled"), "必須是 true 或 false");
                true
            }
        };
        let tags = match get("tags") {
            None => Vec::new(),
            Some(n) => self.tags(&field("tags"), n),
        };
        let budget = match get("budget") {
            None | Some(Node::Null) => None,
            Some(n) => self.budget(&field("budget"), n),
        };
        if self.errors.len() > before {
            return None;
        }
        let mut tags = tags;
        tags.sort();
        tags.dedup();
        let m = Member {
            id: id?,
            model_name: model_name?,
            kind: kind?,
            provider: provider?,
            model: model?,
            params,
            credential_ref,
            capabilities,
            enabled,
            tags,
            budget,
        };
        match members::validate(&m) {
            Ok(()) => Some(m),
            Err(MemberError::Invalid { field: f, message }) => {
                let p = path(at);
                self.errors.push(format!("{p}.{f}: {message}"));
                None
            }
            Err(e) => {
                self.fail(at, e.to_string());
                None
            }
        }
    }

    /// `params`、`capabilities`:JSON 物件。
    fn object(&mut self, at: &[Part], node: &Node) -> Option<Map<String, Value>> {
        match node {
            Node::Map(_) => match json(node) {
                Ok(Value::Object(m)) => Some(m),
                Ok(_) => None,
                Err(where_) => {
                    // Rust 較嚴:NaN、無限大、超出 64 位元的整數無法存成 JSON
                    self.fail(&[at, &where_[..]].concat(), "不支援 NaN、無限大或超出 64 位元的整數");
                    None
                }
            },
            _ => {
                self.fail(at, "必須是 mapping");
                None
            }
        }
    }

    fn tags(&mut self, at: &[Part], node: &Node) -> Vec<String> {
        let Node::Seq(items) = node else {
            self.fail(at, "必須是字串 list");
            return Vec::new();
        };
        let mut out = Vec::new();
        for (i, t) in items.iter().enumerate() {
            match t {
                Node::Str(s) if (1..=NAME_MAX).contains(&s.chars().count()) => out.push(s.clone()),
                Node::Str(_) => self.fail(&[at, &[Part::Index(i)][..]].concat(), format!("長度必須為 1–{NAME_MAX} 個字元")),
                _ => self.fail(&[at, &[Part::Index(i)][..]].concat(), "必須是字串"),
            }
        }
        out
    }

    fn budget(&mut self, at: &[Part], node: &Node) -> Option<Budget> {
        let before = self.errors.len();
        let entries = self.only(at, node, &["type", "limit_amount", "window", "reset_anchor"])?;
        let get = |k: &str| entries.iter().find(|(name, _)| name == k).map(|(_, v)| v);
        let field = |k: &str| [at, &[key(k)][..]].concat();
        let kind = match get("type") {
            Some(Node::Str(s)) if members::BUDGET_TYPES.contains(&s.as_str()) => Some(s.clone()),
            None => {
                self.fail(&field("type"), "必填");
                None
            }
            Some(_) => {
                self.fail(&field("type"), "必須為 usd、credit_pool 或 none");
                None
            }
        };
        let window = match get("window") {
            None => Some("monthly".to_owned()),
            Some(Node::Str(s)) if members::WINDOWS.contains(&s.as_str()) => Some(s.clone()),
            Some(_) => {
                self.fail(&field("window"), "必須為 monthly、weekly、daily 或 none");
                None
            }
        };
        // Pydantic 的寬鬆 float:整數與布林可;Rust 較嚴:字串數字拒絕
        let limit_amount = match get("limit_amount") {
            None | Some(Node::Null) => None,
            Some(Node::Float(x)) if *x >= 0.0 => Some(*x),
            Some(Node::Int(n)) if *n >= 0 && (*n as f64).is_finite() => Some(*n as f64),
            Some(Node::Bool(b)) => Some(if *b { 1.0 } else { 0.0 }),
            Some(Node::Str(_)) => {
                self.fail(&field("limit_amount"), "必須是 0 以上的數字,不接受字串形式的數字");
                None
            }
            Some(_) => {
                self.fail(&field("limit_amount"), "必須是 0 以上的數字");
                None
            }
        };
        let reset_anchor = match get("reset_anchor") {
            None | Some(Node::Null) => None,
            Some(Node::Int(n)) if (1..=28).contains(n) => Some(*n as i64),
            Some(_) => {
                self.fail(&field("reset_anchor"), "必須是 1–28 的整數");
                None
            }
        };
        if self.errors.len() > before {
            return None;
        }
        Some(Budget { kind: kind?, limit_amount, window: window?, reset_anchor })
    }

    // ---------------------------------------------------------------- groups

    fn groups(&mut self, node: &Node) -> Vec<Group> {
        let Node::Map(entries) = node else {
            self.fail(&[key("groups")], "必須是 mapping");
            return Vec::new();
        };
        let mut out = Vec::new();
        for (name, value) in entries {
            let at = [key("groups"), key(name)];
            let problem = routes::group_name_problem(name)
                .or_else(|| name.chars().any(|c| py_space(c) || c == '/').then_some("不可含空白與 /"));
            if let Some(p) = problem {
                self.name_fail(&at, p);
            }
            if let Some(selector) = self.selector(&at, value) {
                out.push(Group { name: name.clone(), selector });
            }
        }
        out
    }

    fn selector(&mut self, at: &[Part], node: &Node) -> Option<Selector> {
        let before = self.errors.len();
        let entries = self.only(at, node, &["all", "any", "none"])?;
        let pick = |c: &mut Self, k: &str| match entries.iter().find(|(name, _)| name == k) {
            None => Vec::new(),
            Some((_, v)) => c.tags(&[at, &[key(k)][..]].concat(), v),
        };
        let all = pick(self, "all");
        let any = pick(self, "any");
        let none = pick(self, "none");
        (self.errors.len() == before).then_some(Selector { all, any, none })
    }

    // ---------------------------------------------------------------- routes

    fn routes(&mut self, node: &Node) -> Vec<Route> {
        let Node::Map(entries) = node else {
            self.fail(&[key("routes")], "必須是 mapping");
            return Vec::new();
        };
        let mut out = Vec::new();
        for (name, value) in entries {
            let at = [key("routes"), key(name)];
            let n = name.chars().count();
            if !(1..=NAME_MAX).contains(&n) {
                self.name_fail(&at, format!("名稱長度必須為 1–{NAME_MAX} 個字元"));
            } else if let Some(p) = routes::route_name_problem(name)
                .or_else(|| name.chars().any(|c| py_space(c) || matches!(c, '/' | ':')).then_some("名稱不可含空白、/ 與 :"))
            {
                self.name_fail(&at, p);
            }
            if value.get("name").is_some() {
                self.name_fail(&[&at[..], &[key("name")][..]].concat(), "不允許的欄位");
            }
            if let Some(r) = self.route(&at, name, value) {
                out.push(r);
            }
        }
        out
    }

    fn route(&mut self, at: &[Part], name: &str, node: &Node) -> Option<Route> {
        const KEYS: [&str; 7] = ["name", "target", "mode", "tags", "record_context", "budget_precheck", "targets"];
        let before = self.errors.len();
        let entries = self.only(at, node, &KEYS)?;
        let get = |k: &str| entries.iter().find(|(n, _)| n == k).map(|(_, v)| v);
        let field = |k: &str| [at, &[key(k)][..]].concat();
        let target = match get("target") {
            None => {
                self.fail(&field("target"), "必填");
                None
            }
            Some(n) => self.target(&field("target"), n),
        };
        let mode = match get("mode") {
            None => Some(Mode::Chat),
            Some(Node::Str(s)) => Mode::parse(s).or_else(|| {
                self.fail(&field("mode"), "必須為 chat 或 task");
                None
            }),
            Some(_) => {
                self.fail(&field("mode"), "必須為 chat 或 task");
                None
            }
        };
        let tags = match get("tags") {
            None => Vec::new(),
            Some(n) => self.tags(&field("tags"), n),
        };
        let record_context = match get("record_context") {
            None | Some(Node::Null) => None,
            Some(Node::Bool(b)) => Some(*b),
            Some(_) => {
                self.fail(&field("record_context"), "必須是 true、false 或 null");
                None
            }
        };
        let budget_precheck = match get("budget_precheck") {
            None => false,
            Some(Node::Bool(b)) => *b,
            Some(_) => {
                self.fail(&field("budget_precheck"), "必須是 true 或 false");
                false
            }
        };
        let targets = match get("targets") {
            None | Some(Node::Null) => Vec::new(),
            Some(n) => self.targets(&field("targets"), n),
        };
        if self.errors.len() > before {
            return None;
        }
        Some(Route {
            name: name.to_owned(),
            target: target?,
            settings: RouteSettings { mode: mode?, tags, record_context, budget_precheck },
            targets,
        })
    }

    fn target(&mut self, at: &[Part], node: &Node) -> Option<Target> {
        let Node::Map(entries) = node else {
            self.fail(at, "必須是 {group} 或 {tags: {all, any, none}}");
            return None;
        };
        match entries.as_slice() {
            [(k, Node::Str(g))] if k == "group" && !g.is_empty() => Some(Target::Group(g.clone())),
            [(k, _)] if k == "group" => {
                self.fail(at, "group 必須是非空字串");
                None
            }
            [(k, sel)] if k == "tags" => self.selector(&[at, &[key("tags")][..]].concat(), sel).map(Target::Tags),
            _ => {
                self.fail(at, "必須是 {group} 或 {tags: {all, any, none}} 其中之一");
                None
            }
        }
    }

    fn targets(&mut self, at: &[Part], node: &Node) -> Vec<RouteTarget> {
        let Node::Seq(slots) = node else {
            self.fail(at, "必須是 list(slot)of list(成員)");
            return Vec::new();
        };
        let before = self.errors.len();
        let mut out = Vec::new();
        for (i, slot) in slots.iter().enumerate() {
            let slot_at = [at, &[Part::Index(i)][..]].concat();
            let entries = match slot {
                Node::Seq(e) if !e.is_empty() => e,
                Node::Seq(_) => {
                    self.fail(&slot_at, "至少要有 1 個成員");
                    continue;
                }
                _ => {
                    self.fail(&slot_at, "必須是 list");
                    continue;
                }
            };
            for (j, e) in entries.iter().enumerate() {
                let e_at = [&slot_at[..], &[Part::Index(j)][..]].concat();
                if let Some(t) = self.entry(&e_at, e, i, j) {
                    out.push(t);
                }
            }
        }
        if self.errors.len() == before {
            let mut seen = BTreeSet::new();
            let dup: BTreeSet<&str> =
                out.iter().filter(|t| !seen.insert(t.deployment.as_str())).map(|t| t.deployment.as_str()).collect();
            if !dup.is_empty() {
                let list: Vec<&str> = dup.into_iter().collect();
                self.fail(at, format!("同一成員出現多次:{}", secrets::redact(&list.join(", "))));
            }
        }
        out
    }

    fn entry(&mut self, at: &[Part], node: &Node, slot: usize, position: usize) -> Option<RouteTarget> {
        let before = self.errors.len();
        let entries = self.only(at, node, &["deployment", "effort", "weight"])?;
        let get = |k: &str| entries.iter().find(|(n, _)| n == k).map(|(_, v)| v);
        let field = |k: &str| [at, &[key(k)][..]].concat();
        let deployment = match get("deployment") {
            Some(Node::Str(s)) if !s.is_empty() => Some(s.clone()),
            None => {
                self.fail(&field("deployment"), "必填");
                None
            }
            Some(_) => {
                self.fail(&field("deployment"), "必須是非空字串");
                None
            }
        };
        let effort = match get("effort") {
            None | Some(Node::Null) => None,
            Some(Node::Str(s)) if Effort::parse(s).is_some() => Effort::parse(s),
            Some(_) => {
                self.fail(&field("effort"), "必須為 none、low、medium、high 或 max");
                None
            }
        };
        let weight = match get("weight") {
            None => Some(Weight::Medium),
            Some(Node::Str(s)) if Weight::parse(s).is_some() => Weight::parse(s),
            Some(_) => {
                self.fail(&field("weight"), "必須為 high、medium 或 low");
                None
            }
        };
        if self.errors.len() > before {
            return None;
        }
        Some(RouteTarget {
            deployment: deployment?,
            slot: slot as i64 + 1,
            position: position as i64,
            effort,
            weight: weight?,
        })
    }
}

/// 64 位元內的整數(布林不算)。
fn int64(node: &Node) -> Option<i64> {
    match node {
        Node::Int(n) => i64::try_from(*n).ok(),
        _ => None,
    }
}

/// 資料樹 → JSON;失敗時回傳出問題的相對位置。
fn json(node: &Node) -> Result<Value, Vec<Part>> {
    Ok(match node {
        Node::Null => Value::Null,
        Node::Bool(b) => Value::Bool(*b),
        Node::Int(n) => {
            if let Ok(v) = i64::try_from(*n) {
                Value::from(v)
            } else if let Ok(v) = u64::try_from(*n) {
                Value::from(v)
            } else {
                return Err(Vec::new());
            }
        }
        Node::Float(x) => Value::Number(Number::from_f64(*x).ok_or_else(Vec::new)?),
        Node::Str(s) => Value::String(s.clone()),
        Node::Seq(items) => Value::Array(
            items
                .iter()
                .enumerate()
                .map(|(i, v)| json(v).map_err(|rest| [vec![Part::Index(i)], rest].concat()))
                .collect::<Result<_, _>>()?,
        ),
        Node::Map(entries) => Value::Object(
            entries
                .iter()
                .map(|(k, v)| Ok((k.clone(), json(v).map_err(|rest| [vec![key(k)], rest].concat())?)))
                .collect::<Result<_, Vec<Part>>>()?,
        ),
    })
}

// ================================================================ 套用

/// 預覽:做完全部檢查與寫入後回滾,回傳與套用相同的計數(`backup` 為 `None`)。資料庫內容不變。
pub fn preview(conn: &Connection, plan: &Plan, mode: ImportMode) -> Result<ImportSummary, ImportError> {
    let mut written = None;
    let result = atomic(conn, false, || run(conn, plan, mode, None, &mut written));
    result.map(|mut s| {
        s.dry_run = true;
        s
    })
}

/// 套用。單獨呼叫時自成一個 `BEGIN IMMEDIATE` 交易;已在交易內時以 SAVEPOINT 包住,失敗時只回滾本次的寫入,
/// 成功時隨外層提交。replace 的備份寫在 `backup_dir`(以 0700 建立);失敗時本次寫的備份一併刪除。
///
/// 已知限制:在外層交易內呼叫時,外層之後提交失敗不會刪除備份檔(備份內容是匯入前的設定,留下無害)。
pub fn apply(
    conn: &Connection,
    plan: &Plan,
    mode: ImportMode,
    backup_dir: &Path,
    now: OffsetDateTime,
) -> Result<ImportSummary, ImportError> {
    let mut written: Option<PathBuf> = None;
    let result = atomic(conn, true, || run(conn, plan, mode, Some((backup_dir, now)), &mut written));
    if result.is_err()
        && let Some(p) = written
    {
        let _ = std::fs::remove_file(p);
    }
    result
}

/// `commit` 為假時一律回滾(預覽)。
fn atomic<T>(conn: &Connection, commit: bool, f: impl FnOnce() -> Result<T, ImportError>) -> Result<T, ImportError> {
    let outer = conn.is_autocommit();
    let (begin, ok, undo) = if outer {
        ("BEGIN IMMEDIATE", "COMMIT", "ROLLBACK")
    } else {
        ("SAVEPOINT spillway_import", "RELEASE spillway_import", "ROLLBACK TO spillway_import; RELEASE spillway_import")
    };
    conn.execute_batch(begin)?;
    let done = f();
    let finish = if done.is_ok() && commit { ok } else { undo };
    if let Err(e) = conn.execute_batch(finish) {
        let _ = conn.execute_batch(undo);
        return Err(e.into());
    }
    done
}

fn route_path(name: &str, rest: &[Part]) -> String {
    path(&[&[key("routes"), key(name)][..], rest].concat())
}

fn run(
    conn: &Connection,
    plan: &Plan,
    mode: ImportMode,
    backup: Option<(&Path, OffsetDateTime)>,
    written: &mut Option<PathBuf>,
) -> Result<ImportSummary, ImportError> {
    let replace = mode == ImportMode::Replace;
    let before: BTreeMap<String, Member> = members::list(conn)?.into_iter().map(|s| (s.member.id.clone(), s.member)).collect();
    let before_groups: BTreeSet<String> = routes::list_groups(conn)?.into_iter().map(|g| g.name).collect();
    let before_routes: BTreeSet<String> = routes::list_routes(conn)?.into_iter().map(|r| r.name).collect();
    let file_members: BTreeSet<String> = plan.members.iter().map(|m| m.id.clone()).collect();
    let file_groups: BTreeSet<String> = plan.groups.iter().map(|g| g.name.clone()).collect();
    let file_routes: BTreeSet<String> = plan.routes.iter().map(|r| r.name.clone()).collect();

    // 1. targets 參照的成員必須存在:replace 只看檔案,merge 另含資料庫
    for r in &plan.routes {
        for t in &r.targets {
            if !file_members.contains(&t.deployment) && (replace || !before.contains_key(&t.deployment)) {
                return Err(ImportError::Invalid {
                    path: route_path(
                        &r.name,
                        &[key("targets"), Part::Index((t.slot - 1) as usize), Part::Index(t.position as usize), key("deployment")],
                    ),
                    message: format!("成員 {} 不存在", secrets::redact(&t.deployment)),
                });
            }
        }
    }

    // 2. replace:匯入前的設定須能匯出並再讀回(預覽也檢查),再寫備份(刪除之前)
    let mut backup_name = None;
    if replace {
        let current = restorable(conn)?;
        if let Some((dir, now)) = backup {
            let (name, file) = write_backup(dir, now, &current)?;
            *written = Some(file);
            backup_name = Some(name);
        }
    }

    // 3. 依序寫入
    for m in &plan.members {
        members::upsert(conn, m).map_err(|e| member_error(plan, m, e))?;
    }
    for g in &plan.groups {
        routes::upsert_group(conn, g)?;
    }
    for r in &plan.routes {
        routes::upsert_route(conn, r)?;
    }
    let s = &plan.settings;
    if let Some(b) = s.record_default {
        super::set(conn, KEY_RECORD, if b { "1" } else { "0" })?;
    }
    if let Some(n) = s.retention_days {
        super::set(conn, KEY_RETENTION, &n.to_string())?;
    }
    if let Some(n) = s.max_bytes {
        super::set(conn, KEY_MAX_BYTES, &n.to_string())?;
    }

    // 4. replace:刪除檔案外的 route → 群組 → 成員,缺少的 context 鍵回到預設
    let mut deleted = Counts::default();
    if replace {
        let gone_routes: Vec<&String> = before_routes.difference(&file_routes).collect();
        let gone_groups: Vec<&String> = before_groups.difference(&file_groups).collect();
        let gone_members: Vec<&String> = before.keys().filter(|id| !file_members.contains(*id)).collect();
        for name in &gone_routes {
            routes::delete_route(conn, name)?;
        }
        for name in &gone_groups {
            match routes::delete_group(conn, name) {
                Ok(()) => {}
                // 檔案中的 route 仍指向這個群組:與 Python 版最後的檢查相同,回報群組不存在
                Err(RoutesError::GroupInUse { group, routes }) => return Err(missing_group(&routes[0], &group)),
                Err(e) => return Err(e.into()),
            }
        }
        for id in &gone_members {
            members::delete(conn, id)?;
        }
        for (k, given) in [
            (KEY_RECORD, s.record_default.is_some()),
            (KEY_RETENTION, s.retention_days.is_some()),
            (KEY_MAX_BYTES, s.max_bytes.is_some()),
        ] {
            if !given {
                conn.execute("DELETE FROM settings WHERE key = ?1", params![k])?;
            }
        }
        deleted = Counts { members: gone_members.len(), groups: gone_groups.len(), routes: gone_routes.len() };
    }

    // 5. 最終狀態:route 的目標群組存在;single 模組的供應商至多 1 個成員
    let groups_now: BTreeSet<String> = routes::list_groups(conn)?.into_iter().map(|g| g.name).collect();
    for r in routes::list_routes(conn)? {
        if let Target::Group(g) = &r.target
            && !groups_now.contains(g)
        {
            return Err(missing_group(&r.name, g));
        }
    }
    let after = members::list(conn)?;
    let mut by_provider: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for s in &after {
        by_provider.entry(s.member.provider.as_str()).or_default().push(s.member.id.as_str());
    }
    let modules = members::modules();
    let single: BTreeSet<&str> = after
        .iter()
        .filter(|s| members::cardinality_of(modules, &s.member.kind, &s.member.provider) == Some(Cardinality::Single))
        .map(|s| s.member.provider.as_str())
        .collect();
    for provider in single {
        let ids = &by_provider[provider];
        if ids.len() > 1 {
            return Err(ImportError::Single {
                provider: provider.to_owned(),
                ids: ids.iter().map(|s| (*s).to_owned()).collect(),
            });
        }
    }

    let count = |file: &BTreeSet<String>, before: &dyn Fn(&String) -> bool| {
        let old = file.iter().filter(|x| before(x)).count();
        (file.len() - old, old)
    };
    let (mc, mu) = count(&file_members, &|id| before.contains_key(id));
    let (gc, gu) = count(&file_groups, &|n| before_groups.contains(n));
    let (rc, ru) = count(&file_routes, &|n| before_routes.contains(n));
    let mut privileged: Vec<String> =
        plan.members.iter().filter(|m| is_privileged_change(before.get(&m.id), m)).map(|m| m.id.clone()).collect();
    privileged.sort();
    privileged.dedup();
    Ok(ImportSummary {
        mode,
        dry_run: false,
        created: Counts { members: mc, groups: gc, routes: rc },
        updated: Counts { members: mu, groups: gu, routes: ru },
        deleted,
        backup: backup_name,
        privileged,
        affected_ids: before.keys().cloned().chain(file_members).collect(),
    })
}

fn missing_group(route: &str, group: &str) -> ImportError {
    ImportError::Invalid {
        path: route_path(route, &[key("target"), key("group")]),
        message: format!("群組 {} 不存在", secrets::redact(group)),
    }
}

fn member_error(plan: &Plan, m: &Member, e: MemberError) -> ImportError {
    match e {
        MemberError::Invalid { field, message } => {
            let i = plan.members.iter().position(|x| x.id == m.id).unwrap_or(0);
            ImportError::Invalid { path: format!("deployments[{i}].{field}"), message }
        }
        other => other.into(),
    }
}

/// 匯入前的設定能否匯出,且匯出結果能否通過 [`plan`];可以時回傳匯出文字(即備份內容)。
fn restorable(conn: &Connection) -> Result<String, ImportError> {
    let problem = |why: String| ImportError::Invalid { path: String::new(), message: format!("{RESTORE_PRECHECK_PREFIX}{why}") };
    let text = match export(conn) {
        Ok(text) => text,
        Err(super::ExportError::Secrets(hits)) => {
            return Err(problem(hits.iter().map(|h| format!("{h}: 疑似金鑰,請先改用憑證參照")).collect::<Vec<_>>().join("; ")));
        }
        Err(super::ExportError::Corrupt(at)) => return Err(problem(format!("{at}: 資料庫內容無法解讀"))),
        Err(super::ExportError::Db(e)) => return Err(e.into()),
    };
    match plan(text.as_bytes()) {
        Ok(_) => Ok(text),
        Err(e) => Err(problem(e.to_string())),
    }
}

// ---------------------------------------------------------------- privileged 欄位

const URL_KEYS: [&str; 4] = ["api_base", "base_url", "url", "endpoint"];
const URL_SUFFIXES: [&str; 3] = ["_url", "_base", "_endpoint"];
const CLI_PRIVILEGED: [&str; 3] = ["extra_args", "effort_args", "cwd"];

fn is_url_key(k: &str) -> bool {
    let k = k.to_lowercase();
    URL_KEYS.contains(&k.as_str()) || URL_SUFFIXES.iter().any(|s| k.ends_with(s))
}

type View<'a> = (Option<&'a str>, Vec<(&'a str, &'a Value)>, Vec<(&'a str, &'a Value)>);

fn privileged_view(m: Option<&Member>) -> View<'_> {
    let Some(m) = m else {
        return (None, Vec::new(), Vec::new());
    };
    let urls = m.params.iter().filter(|(k, _)| is_url_key(k)).map(|(k, v)| (k.as_str(), v)).collect();
    let cli = if m.kind == "cli" {
        CLI_PRIVILEGED.iter().filter_map(|k| m.params.get(*k).map(|v| (*k, v))).collect()
    } else {
        Vec::new()
    };
    (m.credential_ref.as_deref(), urls, cli)
}

/// Python 的 `==`:數字依值比較,`True == 1`、`1 == 1.0`。
fn py_eq(a: &Value, b: &Value) -> bool {
    let int = |v: &Value| match v {
        Value::Bool(b) => Some(i128::from(*b)),
        Value::Number(n) => n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from)),
        _ => None,
    };
    let num = |v: &Value| match v {
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Number(n) => n.as_f64(),
        _ => None,
    };
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| py_eq(v, w)))
        }
        _ => match (int(a), int(b), num(a), num(b)) {
            (Some(p), Some(q), _, _) => p == q,
            (_, _, Some(p), Some(q)) => p == q,
            _ => a == b,
        },
    }
}

fn same_entries(a: &[(&str, &Value)], b: &[(&str, &Value)]) -> bool {
    a.len() == b.len() && a.iter().all(|(k, v)| b.iter().any(|(k2, w)| k == k2 && py_eq(v, w)))
}

fn is_privileged_change(before: Option<&Member>, after: &Member) -> bool {
    let (ra, ua, ca) = privileged_view(before);
    let (rb, ub, cb) = privileged_view(Some(after));
    if ra != rb || !same_entries(&ua, &ub) || !same_entries(&ca, &cb) {
        return true;
    }
    before.is_some_and(|b| b.provider != after.provider)
}

// ---------------------------------------------------------------- 備份

/// 寫入 `dir/config-<UTC>.yaml`(同名已存在時加 `-2`、`-3`…,不覆寫);`dir` 是連結或不是目錄時拒絕。
fn write_backup(dir: &Path, now: OffsetDateTime, text: &str) -> Result<(String, PathBuf), ImportError> {
    let fail = |what: &str, e: std::io::Error| ImportError::Backup(format!("{what}({:?})", e.kind()));
    #[allow(unused_mut)] // 只有 unix 設權限時需要 mut
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(fail("無法建立備份目錄", e)),
    }
    let meta = std::fs::symlink_metadata(dir).map_err(|e| fail("無法建立備份目錄", e))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(ImportError::Backup("備份目錄不是一般目錄(可能是連結),未匯入".into()));
    }
    let stamp = now
        .to_offset(time::UtcOffset::UTC)
        .format(format_description!("config-[year][month][day]T[hour][minute][second]Z"))
        .expect("固定格式不會失敗");
    for n in 1.. {
        let name = if n == 1 { format!("{stamp}.yaml") } else { format!("{stamp}-{n}.yaml") };
        let file = dir.join(&name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // create_new 即 O_CREAT|O_EXCL:最後一段是連結(含懸空連結)時也失敗,不會跟隨
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut f = match options.open(&file) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(fail("無法寫入備份", e)),
        };
        if let Err(e) = f.write_all(text.as_bytes()).and_then(|()| f.sync_all()) {
            drop(f);
            let _ = std::fs::remove_file(&file);
            return Err(fail("無法寫入備份", e));
        }
        return Ok((name, file));
    }
    unreachable!("檔名序號用盡")
}

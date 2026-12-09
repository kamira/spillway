//! Route、群組與手動順序(D-3;CHG-20261207-02)。歸屬:D-3 Route 與群組 的分頁 CHG。
//!
//! 移植自 Python 版 `store/repo.py`、`routing/target.py`、`routing/planner.py`、`routing/static_plan.py` 與 `api/admin` 的寫入規則。
//! 函式都收 `&Connection`,不自開交易:寫入一律在呼叫端的單一交易內執行(桌面程式為 `DataService::write`,9.3.2),
//! 回 `Err` 時呼叫端必須回滾。JSON 欄位依 spec 15.8.2 逐位元組寫出,與 Python 版相同。

use std::collections::{BTreeMap, BTreeSet};
use std::{fmt, io};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::Value;
use time::OffsetDateTime;

use super::catalog::{self, MemberEntry};
use crate::quota::{self, MemberQuota};

/// tag 條件(spec 1.2)。空清單不限制;`none` 排除。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Selector {
    // 欄位順序即 JSON 鍵的排序(15.8.2)
    pub all: Vec<String>,
    pub any: Vec<String>,
    pub none: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    Group(String),
    Tags(Selector),
}

macro_rules! text_enum {
    ($(#[$m:meta])* $name:ident { $($v:ident = $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($v),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            pub fn as_str(self) -> &'static str {
                match self { $($name::$v => $s),+ }
            }
            pub fn parse(s: &str) -> Option<$name> {
                match s { $($s => Some($name::$v),)+ _ => None }
            }
        }
    };
}

text_enum!(Mode { Chat = "chat", Task = "task" });
text_enum!(
    /// 內部 effort 等級(spec 6),由低到高。
    Effort { None = "none", Low = "low", Medium = "medium", High = "high", Max = "max" }
);
text_enum!(Weight { High = "high", Medium = "medium", Low = "low" });

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub selector: Selector,
}

/// route 的可編輯設定(目標與名稱建立後不改)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteSettings {
    pub mode: Mode,
    pub tags: Vec<String>,
    /// `None` = 沿用全域(spec 2.4.2)。
    pub record_context: Option<bool>,
    pub budget_precheck: bool,
}

/// `route_targets` 的一列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteTarget {
    pub deployment: String,
    pub slot: i64,
    pub position: i64,
    pub effort: Option<Effort>,
    pub weight: Weight,
}

/// 資料庫中的一條 route;同時是儲存時比對「是否已在別處變更」的快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub name: String,
    pub target: Target,
    pub settings: RouteSettings,
    /// 依 (slot, position, 成員 id);空 = 沒有手動排序。
    pub targets: Vec<RouteTarget>,
}

/// 儲存順序時的一個成員(spec 9.3);slot 與 position 由清單位置決定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderEntry {
    pub deployment: String,
    pub effort: Option<Effort>,
    pub weight: Weight,
}

#[derive(Debug)]
pub enum RoutesError {
    Sql(rusqlite::Error),
    /// 資料列的 JSON 或列舉值不合法(只帶表與欄名,不帶內容)。
    Corrupt(&'static str),
    Invalid(String),
    NotFound(String),
    Exists(String),
    GroupInUse { group: String, routes: Vec<String> },
    NotInTarget(Vec<String>),
    /// 載入之後已在別處變更,沒有寫入。
    Changed,
}

impl fmt::Display for RoutesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RoutesError::Sql(e) => write!(f, "資料庫錯誤:{e}"),
            RoutesError::Corrupt(column) => write!(f, "資料庫內容無法辨識({column})"),
            RoutesError::Invalid(why) => f.write_str(why),
            RoutesError::NotFound(what) => write!(f, "{what}不存在,可能已在別處刪除"),
            RoutesError::Exists(what) => write!(f, "{what}已存在"),
            RoutesError::GroupInUse { group, routes } => {
                write!(f, "群組 {group} 仍被 route 使用,不能刪除:{}", routes.join(", "))
            }
            RoutesError::NotInTarget(ids) => write!(f, "下列成員不在 route 的目標內:{}", ids.join(", ")),
            RoutesError::Changed => f.write_str("內容已在別處變更,沒有儲存"),
        }
    }
}

impl std::error::Error for RoutesError {}

impl From<rusqlite::Error> for RoutesError {
    fn from(e: rusqlite::Error) -> Self {
        RoutesError::Sql(e)
    }
}

pub type RoutesResult<T> = Result<T, RoutesError>;

// ---------------------------------------------------------------- JSON 欄位(15.8.2)

/// `json.dumps(ensure_ascii=False)` 的分隔:`", "` 與 `": "`。鍵序由型別的欄位順序決定。
struct PythonFormat;

impl serde_json::ser::Formatter for PythonFormat {
    fn begin_array_value<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if first { Ok(()) } else { w.write_all(b", ") }
    }
    fn begin_object_key<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if first { Ok(()) } else { w.write_all(b", ") }
    }
    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b": ")
    }
}

fn dumps<T: Serialize>(value: &T) -> String {
    let mut out = Vec::new();
    value
        .serialize(&mut serde_json::Serializer::with_formatter(&mut out, PythonFormat))
        .expect("字串與清單的序列化不會失敗");
    String::from_utf8(out).expect("serde_json 只輸出 UTF-8")
}

fn strings(v: &Value) -> Option<Vec<String>> {
    v.as_array()?.iter().map(|x| x.as_str().map(str::to_owned)).collect()
}

/// 缺鍵或 null 視為空清單,其他鍵捨去(Python `normalize_selector`)。
fn selector_from(v: &Value) -> Option<Selector> {
    let o = v.as_object()?;
    let list = |k: &str| match o.get(k) {
        None | Some(Value::Null) => Some(vec![]),
        Some(x) => strings(x),
    };
    Some(Selector { all: list("all")?, any: list("any")?, none: list("none")? })
}

fn target_from(v: &Value) -> Option<Target> {
    let o = v.as_object()?;
    if let Some(g) = o.get("group") {
        return Some(Target::Group(g.as_str()?.to_owned()));
    }
    match o.get("tags")? {
        Value::Null => Some(Target::Tags(Selector::default())),
        x => Some(Target::Tags(selector_from(x)?)),
    }
}

fn column<T>(text: &str, name: &'static str, parse: impl FnOnce(&Value) -> Option<T>) -> RoutesResult<T> {
    serde_json::from_str(text).ok().as_ref().and_then(parse).ok_or(RoutesError::Corrupt(name))
}

// ---------------------------------------------------------------- 驗證

const NAME_MAX: usize = 200;

fn bad_length(s: &str) -> bool {
    s.is_empty() || s.chars().count() > NAME_MAX
}

/// 控制、格式、私用、未指派與空白類字元(9.2.5)。`escape_debug` 跳脫不可列印的字元,也跳脫 `\`、引號與附加符號;
/// 前者與屬於字母的附加符號(泰文、天城文的母音等)放行,其餘附加符號(變體選擇符等)一併拒絕,比 9.2.5 嚴格。
fn unprintable_or_space(c: char) -> bool {
    let plain = c.is_alphanumeric() || matches!(c, '\\' | '"' | '\'');
    c.is_whitespace() || (!plain && c.escape_debug().count() > 1)
}

/// 可能讓字串不是 NFC 的字元:本身不是 NFC、組合類別不為 0,或會與前一字元合成(含諺文 V/T 字母)。
/// 全部拒絕,比 9.2.5 的「必須是 NFC」嚴格,換得不需要 Unicode 正規化套件。由 Unicode 15.0 產生。
const NFC_RISK: &[(u32, u32)] = &[
    (0x300, 0x34E), (0x350, 0x36F), (0x374, 0x374), (0x37E, 0x37E), (0x387, 0x387), (0x483, 0x487), (0x591, 0x5BD),
    (0x5BF, 0x5BF), (0x5C1, 0x5C2), (0x5C4, 0x5C5), (0x5C7, 0x5C7), (0x610, 0x61A), (0x64B, 0x65F), (0x670, 0x670),
    (0x6D6, 0x6DC), (0x6DF, 0x6E4), (0x6E7, 0x6E8), (0x6EA, 0x6ED), (0x711, 0x711), (0x730, 0x74A), (0x7EB, 0x7F3),
    (0x7FD, 0x7FD), (0x816, 0x819), (0x81B, 0x823), (0x825, 0x827), (0x829, 0x82D), (0x859, 0x85B), (0x898, 0x89F),
    (0x8CA, 0x8E1), (0x8E3, 0x8FF), (0x93C, 0x93C), (0x94D, 0x94D), (0x951, 0x954), (0x958, 0x95F), (0x9BC, 0x9BC),
    (0x9BE, 0x9BE), (0x9CD, 0x9CD), (0x9D7, 0x9D7), (0x9DC, 0x9DD), (0x9DF, 0x9DF), (0x9FE, 0x9FE), (0xA33, 0xA33),
    (0xA36, 0xA36), (0xA3C, 0xA3C), (0xA4D, 0xA4D), (0xA59, 0xA5B), (0xA5E, 0xA5E), (0xABC, 0xABC), (0xACD, 0xACD),
    (0xB3C, 0xB3C), (0xB3E, 0xB3E), (0xB4D, 0xB4D), (0xB56, 0xB57), (0xB5C, 0xB5D), (0xBBE, 0xBBE), (0xBCD, 0xBCD),
    (0xBD7, 0xBD7), (0xC3C, 0xC3C), (0xC4D, 0xC4D), (0xC55, 0xC56), (0xCBC, 0xCBC), (0xCC2, 0xCC2), (0xCCD, 0xCCD),
    (0xCD5, 0xCD6), (0xD3B, 0xD3C), (0xD3E, 0xD3E), (0xD4D, 0xD4D), (0xD57, 0xD57), (0xDCA, 0xDCA), (0xDCF, 0xDCF),
    (0xDDF, 0xDDF), (0xE38, 0xE3A), (0xE48, 0xE4B), (0xEB8, 0xEBA), (0xEC8, 0xECB), (0xF18, 0xF19), (0xF35, 0xF35),
    (0xF37, 0xF37), (0xF39, 0xF39), (0xF43, 0xF43), (0xF4D, 0xF4D), (0xF52, 0xF52), (0xF57, 0xF57), (0xF5C, 0xF5C),
    (0xF69, 0xF69), (0xF71, 0xF76), (0xF78, 0xF78), (0xF7A, 0xF7D), (0xF80, 0xF84), (0xF86, 0xF87), (0xF93, 0xF93),
    (0xF9D, 0xF9D), (0xFA2, 0xFA2), (0xFA7, 0xFA7), (0xFAC, 0xFAC), (0xFB9, 0xFB9), (0xFC6, 0xFC6), (0x102E, 0x102E),
    (0x1037, 0x1037), (0x1039, 0x103A), (0x108D, 0x108D), (0x1161, 0x1175), (0x11A8, 0x11C2), (0x135D, 0x135F),
    (0x1714, 0x1715), (0x1734, 0x1734), (0x17D2, 0x17D2), (0x17DD, 0x17DD), (0x18A9, 0x18A9), (0x1939, 0x193B),
    (0x1A17, 0x1A18), (0x1A60, 0x1A60), (0x1A75, 0x1A7C), (0x1A7F, 0x1A7F), (0x1AB0, 0x1ABD), (0x1ABF, 0x1ACE),
    (0x1B34, 0x1B35), (0x1B44, 0x1B44), (0x1B6B, 0x1B73), (0x1BAA, 0x1BAB), (0x1BE6, 0x1BE6), (0x1BF2, 0x1BF3),
    (0x1C37, 0x1C37), (0x1CD0, 0x1CD2), (0x1CD4, 0x1CE0), (0x1CE2, 0x1CE8), (0x1CED, 0x1CED), (0x1CF4, 0x1CF4),
    (0x1CF8, 0x1CF9), (0x1DC0, 0x1DFF), (0x1F71, 0x1F71), (0x1F73, 0x1F73), (0x1F75, 0x1F75), (0x1F77, 0x1F77),
    (0x1F79, 0x1F79), (0x1F7B, 0x1F7B), (0x1F7D, 0x1F7D), (0x1FBB, 0x1FBB), (0x1FBE, 0x1FBE), (0x1FC9, 0x1FC9),
    (0x1FCB, 0x1FCB), (0x1FD3, 0x1FD3), (0x1FDB, 0x1FDB), (0x1FE3, 0x1FE3), (0x1FEB, 0x1FEB), (0x1FEE, 0x1FEF),
    (0x1FF9, 0x1FF9), (0x1FFB, 0x1FFB), (0x1FFD, 0x1FFD), (0x2000, 0x2001), (0x20D0, 0x20DC), (0x20E1, 0x20E1),
    (0x20E5, 0x20F0), (0x2126, 0x2126), (0x212A, 0x212B), (0x2329, 0x232A), (0x2ADC, 0x2ADC), (0x2CEF, 0x2CF1),
    (0x2D7F, 0x2D7F), (0x2DE0, 0x2DFF), (0x302A, 0x302F), (0x3099, 0x309A), (0xA66F, 0xA66F), (0xA674, 0xA67D),
    (0xA69E, 0xA69F), (0xA6F0, 0xA6F1), (0xA806, 0xA806), (0xA82C, 0xA82C), (0xA8C4, 0xA8C4), (0xA8E0, 0xA8F1),
    (0xA92B, 0xA92D), (0xA953, 0xA953), (0xA9B3, 0xA9B3), (0xA9C0, 0xA9C0), (0xAAB0, 0xAAB0), (0xAAB2, 0xAAB4),
    (0xAAB7, 0xAAB8), (0xAABE, 0xAABF), (0xAAC1, 0xAAC1), (0xAAF6, 0xAAF6), (0xABED, 0xABED), (0xF900, 0xFA0D),
    (0xFA10, 0xFA10), (0xFA12, 0xFA12), (0xFA15, 0xFA1E), (0xFA20, 0xFA20), (0xFA22, 0xFA22), (0xFA25, 0xFA26),
    (0xFA2A, 0xFA6D), (0xFA70, 0xFAD9), (0xFB1D, 0xFB1F), (0xFB2A, 0xFB36), (0xFB38, 0xFB3C), (0xFB3E, 0xFB3E),
    (0xFB40, 0xFB41), (0xFB43, 0xFB44), (0xFB46, 0xFB4E), (0xFE20, 0xFE2F), (0x101FD, 0x101FD), (0x102E0, 0x102E0),
    (0x10376, 0x1037A), (0x10A0D, 0x10A0D), (0x10A0F, 0x10A0F), (0x10A38, 0x10A3A), (0x10A3F, 0x10A3F),
    (0x10AE5, 0x10AE6), (0x10D24, 0x10D27), (0x10EAB, 0x10EAC), (0x10EFD, 0x10EFF), (0x10F46, 0x10F50),
    (0x10F82, 0x10F85), (0x11046, 0x11046), (0x11070, 0x11070), (0x1107F, 0x1107F), (0x110B9, 0x110BA),
    (0x11100, 0x11102), (0x11127, 0x11127), (0x11133, 0x11134), (0x11173, 0x11173), (0x111C0, 0x111C0),
    (0x111CA, 0x111CA), (0x11235, 0x11236), (0x112E9, 0x112EA), (0x1133B, 0x1133C), (0x1133E, 0x1133E),
    (0x1134D, 0x1134D), (0x11357, 0x11357), (0x11366, 0x1136C), (0x11370, 0x11374), (0x11442, 0x11442),
    (0x11446, 0x11446), (0x1145E, 0x1145E), (0x114B0, 0x114B0), (0x114BA, 0x114BA), (0x114BD, 0x114BD),
    (0x114C2, 0x114C3), (0x115AF, 0x115AF), (0x115BF, 0x115C0), (0x1163F, 0x1163F), (0x116B6, 0x116B7),
    (0x1172B, 0x1172B), (0x11839, 0x1183A), (0x11930, 0x11930), (0x1193D, 0x1193E), (0x11943, 0x11943),
    (0x119E0, 0x119E0), (0x11A34, 0x11A34), (0x11A47, 0x11A47), (0x11A99, 0x11A99), (0x11C3F, 0x11C3F),
    (0x11D42, 0x11D42), (0x11D44, 0x11D45), (0x11D97, 0x11D97), (0x11F41, 0x11F42), (0x16AF0, 0x16AF4),
    (0x16B30, 0x16B36), (0x16FF0, 0x16FF1), (0x1BC9E, 0x1BC9E), (0x1D15E, 0x1D169), (0x1D16D, 0x1D172),
    (0x1D17B, 0x1D182), (0x1D185, 0x1D18B), (0x1D1AA, 0x1D1AD), (0x1D1BB, 0x1D1C0), (0x1D242, 0x1D244),
    (0x1E000, 0x1E006), (0x1E008, 0x1E018), (0x1E01B, 0x1E021), (0x1E023, 0x1E024), (0x1E026, 0x1E02A),
    (0x1E08F, 0x1E08F), (0x1E130, 0x1E136), (0x1E2AE, 0x1E2AE), (0x1E2EC, 0x1E2EF), (0x1E4EC, 0x1E4EF),
    (0x1E8D0, 0x1E8D6), (0x1E944, 0x1E94A), (0x2F800, 0x2FA1D),
];

fn nfc_risk(c: char) -> bool {
    let c = u32::from(c);
    let i = NFC_RISK.partition_point(|&(_, end)| end < c);
    NFC_RISK.get(i).is_some_and(|&(start, _)| start <= c)
}

/// 群組名稱的問題(9.2.5);`None` = 可用。
pub fn group_name_problem(name: &str) -> Option<&'static str> {
    if bad_length(name) {
        Some("群組名稱須為 1–200 字")
    } else if matches!(name, "." | ".." | "all") {
        Some("群組名稱不可為 .、.. 或 all")
    } else if name.contains('/') {
        Some("群組名稱不可含 /")
    } else if name.chars().any(unprintable_or_space) {
        Some("群組名稱不可含空白或不可見字元")
    } else if name.chars().any(nfc_risk) {
        Some("群組名稱不可含組合用字元,請改用單一字元的寫法")
    } else {
        None
    }
}

/// route 名稱的問題;`None` = 可用。
pub fn route_name_problem(name: &str) -> Option<&'static str> {
    if bad_length(name) {
        Some("route 名稱須為 1–200 字")
    } else if name.chars().any(|c| c.is_whitespace() || matches!(c, '/' | ':')) {
        Some("route 名稱不可含空白、/ 或 :")
    } else {
        None
    }
}

fn valid(problem: Option<&'static str>) -> RoutesResult<()> {
    problem.map_or(Ok(()), |p| Err(RoutesError::Invalid(p.into())))
}

/// tag 的長度規則;D-3 頁面與設定檔匯入共用。
pub fn check_tags<'a>(tags: impl IntoIterator<Item = &'a String>) -> RoutesResult<()> {
    valid(tags.into_iter().any(|t| bad_length(t)).then_some("每個 tag 須為 1–200 字"))
}

/// 選擇器內每個 tag 的規則;D-3 頁面與設定檔匯入共用。
pub fn check_selector(s: &Selector) -> RoutesResult<()> {
    check_tags(s.all.iter().chain(&s.any).chain(&s.none))
}

// ---------------------------------------------------------------- 選擇器比對

fn matches_selector(s: &Selector, tags: &BTreeSet<String>) -> bool {
    s.all.iter().all(|t| tags.contains(t))
        && (s.any.is_empty() || s.any.iter().any(|t| tags.contains(t)))
        && !s.none.iter().any(|t| tags.contains(t))
}

/// 符合選擇器的成員(含停用),依 id 排序。
pub fn preview_members(conn: &Connection, selector: &Selector) -> RoutesResult<Vec<MemberEntry>> {
    let mut tags: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut st = conn.prepare("SELECT deployment_id, tag FROM deployment_tags")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        tags.entry(r.get(0)?).or_default().insert(r.get(1)?);
    }
    let untagged = BTreeSet::new();
    let mut members = catalog::members(conn)?;
    members.retain(|m| matches_selector(selector, tags.get(&m.id).unwrap_or(&untagged)));
    Ok(members)
}

/// 目標的全部成員;參照的群組不存在時為空。
fn members_of(conn: &Connection, target: &Target) -> RoutesResult<Vec<MemberEntry>> {
    match target {
        Target::Tags(s) => preview_members(conn, s),
        Target::Group(name) => match find_group(conn, name)? {
            Some(g) => preview_members(conn, &g.selector),
            None => Ok(vec![]),
        },
    }
}

// ---------------------------------------------------------------- 群組

fn find_group(conn: &Connection, name: &str) -> RoutesResult<Option<Group>> {
    let text: Option<String> =
        conn.query_row("SELECT selector FROM groups WHERE name = ?1", [name], |r| r.get(0)).optional()?;
    text.map(|t| Ok(Group { name: name.to_owned(), selector: column(&t, "groups.selector", selector_from)? })).transpose()
}

/// 全部群組,依名稱排序。
pub fn list_groups(conn: &Connection) -> RoutesResult<Vec<Group>> {
    let mut st = conn.prepare("SELECT name, selector FROM groups ORDER BY name")?;
    let rows: Vec<(String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    rows.into_iter().map(|(name, t)| Ok(Group { name, selector: column(&t, "groups.selector", selector_from)? })).collect()
}

pub fn create_group(conn: &Connection, group: &Group) -> RoutesResult<()> {
    valid(group_name_problem(&group.name))?;
    check_selector(&group.selector)?;
    if find_group(conn, &group.name)?.is_some() {
        return Err(RoutesError::Exists(format!("群組 {} ", group.name)));
    }
    conn.execute("INSERT INTO groups (name, selector) VALUES (?1, ?2)", params![group.name, dumps(&group.selector)])?;
    Ok(())
}

/// 改群組的選擇器。`base` 為載入時的內容,與資料庫不同時回 `Changed`。
pub fn update_group(conn: &Connection, base: &Group, selector: &Selector) -> RoutesResult<()> {
    check_selector(selector)?;
    let now = find_group(conn, &base.name)?.ok_or_else(|| RoutesError::NotFound(format!("群組 {} ", base.name)))?;
    if now != *base {
        return Err(RoutesError::Changed);
    }
    conn.execute("UPDATE groups SET selector = ?2 WHERE name = ?1", params![base.name, dumps(selector)])?;
    Ok(())
}

/// 刪除群組;仍被 route 參照時拒絕並列出 route 名稱。
pub fn delete_group(conn: &Connection, name: &str) -> RoutesResult<()> {
    let routes: Vec<String> = list_routes(conn)?
        .into_iter()
        .filter(|r| matches!(&r.target, Target::Group(g) if g == name))
        .map(|r| r.name)
        .collect();
    if !routes.is_empty() {
        return Err(RoutesError::GroupInUse { group: name.to_owned(), routes });
    }
    match conn.execute("DELETE FROM groups WHERE name = ?1", [name])? {
        0 => Err(RoutesError::NotFound(format!("群組 {name} "))),
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------- route

type RouteRow = (String, String, String, String, Option<i64>, i64);

fn route_row(r: &Row) -> rusqlite::Result<RouteRow> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
}

const ROUTE_COLUMNS: &str = "SELECT name, target, mode, tags, record_context, budget_precheck FROM routes";

fn route_from(row: RouteRow, targets: Vec<RouteTarget>) -> RoutesResult<Route> {
    let (name, target, mode, tags, record_context, budget_precheck) = row;
    Ok(Route {
        name,
        target: column(&target, "routes.target", target_from)?,
        settings: RouteSettings {
            mode: Mode::parse(&mode).ok_or(RoutesError::Corrupt("routes.mode"))?,
            tags: column(&tags, "routes.tags", strings)?,
            record_context: record_context.map(|v| v != 0),
            budget_precheck: budget_precheck != 0,
        },
        targets,
    })
}

/// 各 route 的順序;`name` 為 `None` 時取全部。
fn targets_by_route(conn: &Connection, name: Option<&str>) -> RoutesResult<BTreeMap<String, Vec<RouteTarget>>> {
    let mut st = conn.prepare(
        "SELECT route_name, deployment_id, slot, position, effort, weight FROM route_targets \
         WHERE ?1 IS NULL OR route_name = ?1 ORDER BY route_name, slot, position, deployment_id",
    )?;
    let mut rows = st.query([name])?;
    let mut out: BTreeMap<String, Vec<RouteTarget>> = BTreeMap::new();
    while let Some(r) = rows.next()? {
        let effort = match r.get::<_, Option<String>>(4)? {
            None => None,
            Some(e) => Some(Effort::parse(&e).ok_or(RoutesError::Corrupt("route_targets.effort"))?),
        };
        let weight = Weight::parse(&r.get::<_, String>(5)?).ok_or(RoutesError::Corrupt("route_targets.weight"))?;
        out.entry(r.get(0)?).or_default().push(RouteTarget {
            deployment: r.get(1)?,
            slot: r.get(2)?,
            position: r.get(3)?,
            effort,
            weight,
        });
    }
    Ok(out)
}

/// 全部 route(含順序),依名稱排序。
pub fn list_routes(conn: &Connection) -> RoutesResult<Vec<Route>> {
    let mut targets = targets_by_route(conn, None)?;
    let mut st = conn.prepare(&format!("{ROUTE_COLUMNS} ORDER BY name"))?;
    let rows: Vec<RouteRow> = st.query_map([], route_row)?.collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|row| {
            let own = targets.remove(&row.0).unwrap_or_default();
            route_from(row, own)
        })
        .collect()
}

pub fn load_route(conn: &Connection, name: &str) -> RoutesResult<Route> {
    let row = conn
        .query_row(&format!("{ROUTE_COLUMNS} WHERE name = ?1"), [name], route_row)
        .optional()?
        .ok_or_else(|| RoutesError::NotFound(format!("route {name} ")))?;
    let own = targets_by_route(conn, Some(name))?.remove(name).unwrap_or_default();
    route_from(row, own)
}

pub fn create_route(conn: &Connection, name: &str, target: &Target, settings: &RouteSettings) -> RoutesResult<()> {
    valid(route_name_problem(name))?;
    check_tags(&settings.tags)?;
    match target {
        Target::Tags(s) => check_selector(s)?,
        Target::Group(g) if find_group(conn, g)?.is_none() => {
            return Err(RoutesError::Invalid(format!("群組 {g} 不存在")));
        }
        Target::Group(_) => {}
    }
    if conn.query_row("SELECT 1 FROM routes WHERE name = ?1", [name], |_| Ok(())).optional()?.is_some() {
        return Err(RoutesError::Exists(format!("route {name} ")));
    }
    conn.execute(
        "INSERT INTO routes (name, target, mode, tags, record_context, budget_precheck) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            name,
            dumps(target),
            settings.mode.as_str(),
            dumps(&settings.tags),
            settings.record_context,
            settings.budget_precheck
        ],
    )?;
    Ok(())
}

/// 儲存設定與順序。`base` 為載入時的內容,與資料庫不同時回 `Changed`。
/// `order` 的外層是 slot、內層是同 slot 的成員;`None` 不動順序,空清單 = 還原預設順序(4.3.4)。
pub fn save_route(
    conn: &Connection,
    base: &Route,
    settings: &RouteSettings,
    order: Option<&[Vec<OrderEntry>]>,
) -> RoutesResult<()> {
    check_tags(&settings.tags)?;
    if load_route(conn, &base.name)? != *base {
        return Err(RoutesError::Changed);
    }
    if let Some(slots) = order {
        check_order(conn, &base.target, slots)?;
    }
    conn.execute(
        "UPDATE routes SET mode = ?2, tags = ?3, record_context = ?4, budget_precheck = ?5 WHERE name = ?1",
        params![
            base.name,
            settings.mode.as_str(),
            dumps(&settings.tags),
            settings.record_context,
            settings.budget_precheck
        ],
    )?;
    let Some(slots) = order else { return Ok(()) };
    conn.execute("DELETE FROM route_targets WHERE route_name = ?1", [&base.name])?;
    let mut st = conn.prepare(
        "INSERT INTO route_targets (route_name, deployment_id, slot, position, effort, weight) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for (slot, entries) in (1i64..).zip(slots) {
        for (position, e) in (0i64..).zip(entries) {
            st.execute(params![
                base.name,
                e.deployment,
                slot,
                position,
                e.effort.map(Effort::as_str),
                e.weight.as_str()
            ])?;
        }
    }
    Ok(())
}

fn check_order(conn: &Connection, target: &Target, slots: &[Vec<OrderEntry>]) -> RoutesResult<()> {
    valid(slots.iter().any(Vec::is_empty).then_some("slot 不可為空"))?;
    let mut seen = BTreeSet::new();
    if let Some(dup) = slots.iter().flatten().find(|e| !seen.insert(e.deployment.as_str())) {
        return Err(RoutesError::Invalid(format!("成員 {} 重複出現", dup.deployment)));
    }
    let members: BTreeSet<String> = members_of(conn, target)?.into_iter().map(|m| m.id).collect();
    let outside: Vec<String> =
        slots.iter().flatten().filter(|e| !members.contains(&e.deployment)).map(|e| e.deployment.clone()).collect();
    if outside.is_empty() { Ok(()) } else { Err(RoutesError::NotInTarget(outside)) }
}

/// 刪除 route;順序由外鍵串聯刪除,用量帳本保留。
pub fn delete_route(conn: &Connection, name: &str) -> RoutesResult<()> {
    match conn.execute("DELETE FROM routes WHERE name = ?1", [name])? {
        0 => Err(RoutesError::NotFound(format!("route {name} "))),
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------- 設定檔匯入(CHG-20261207-05)

/// 匯入用:新增或取代群組的選擇器(Python `repo.save_group`)。
pub fn upsert_group(conn: &Connection, group: &Group) -> RoutesResult<()> {
    valid(group_name_problem(&group.name))?;
    check_selector(&group.selector)?;
    conn.execute(
        "INSERT INTO groups (name, selector) VALUES (?1, ?2) ON CONFLICT(name) DO UPDATE SET selector = excluded.selector",
        params![group.name, dumps(&group.selector)],
    )?;
    Ok(())
}

/// 匯入用:新增或整筆取代 route,含目標;順序以 `route.targets` 取代,空清單清除
/// (Python `repo.save_route` 加 `replace_route_targets`)。與頁面的 `save_route` 不同:目標可改,
/// 順序只檢查成員存在與不重複,不檢查是否在目標內,也不檢查群組是否存在(匯入在全部寫完後才檢查)。
pub fn upsert_route(conn: &Connection, route: &Route) -> RoutesResult<()> {
    valid(route_name_problem(&route.name))?;
    check_tags(&route.settings.tags)?;
    if let Target::Tags(s) = &route.target {
        check_selector(s)?;
    }
    let mut seen = BTreeSet::new();
    for t in &route.targets {
        if !seen.insert(t.deployment.as_str()) {
            return Err(RoutesError::Invalid(format!("成員 {} 重複出現", t.deployment)));
        }
        if conn.query_row("SELECT 1 FROM deployments WHERE id = ?1", [&t.deployment], |_| Ok(())).optional()?.is_none() {
            return Err(RoutesError::Invalid(format!("成員 {} 不存在", t.deployment)));
        }
    }
    let s = &route.settings;
    conn.execute(
        "INSERT INTO routes (name, target, mode, tags, record_context, budget_precheck) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(name) DO UPDATE SET target = excluded.target, mode = excluded.mode, tags = excluded.tags,
           record_context = excluded.record_context, budget_precheck = excluded.budget_precheck",
        params![route.name, dumps(&route.target), s.mode.as_str(), dumps(&s.tags), s.record_context, s.budget_precheck],
    )?;
    conn.execute("DELETE FROM route_targets WHERE route_name = ?1", [&route.name])?;
    let mut st = conn.prepare(
        "INSERT INTO route_targets (route_name, deployment_id, slot, position, effort, weight) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for t in &route.targets {
        st.execute(params![route.name, t.deployment, t.slot, t.position, t.effort.map(Effort::as_str), t.weight.as_str()])?;
    }
    Ok(())
}

// ---------------------------------------------------------------- 靜態順序(4.3、9.2.8)

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedEntry {
    pub member: MemberEntry,
    pub effort: Option<Effort>,
    pub weight: Weight,
    /// 有手動順序但這個成員不在其中(4.3.3)。
    pub unsorted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedSlot {
    /// 可能不連號。
    pub number: i64,
    pub entries: Vec<PlannedEntry>,
}

/// 目前生效的靜態順序(Python `static_plan`):含停用與冷卻中的成員,只有 chat 排除 cli。
/// 手動 slot 保留編號;其餘成員依 4.3.2 的層級接在最大 slot 之後。
pub fn effective_order(conn: &Connection, route: &Route) -> RoutesResult<Vec<PlannedSlot>> {
    let mut rest: BTreeMap<String, MemberEntry> =
        members_of(conn, &route.target)?.into_iter().map(|m| (m.id.clone(), m)).collect();
    let mut slots: BTreeMap<i64, Vec<PlannedEntry>> = BTreeMap::new();
    for t in &route.targets {
        if let Some(member) = rest.remove(&t.deployment) {
            let e = PlannedEntry { member, effort: t.effort, weight: t.weight, unsorted: false };
            slots.entry(t.slot).or_default().push(e);
        }
    }
    let unsorted = !route.targets.is_empty();
    let start = route.targets.iter().map(|t| t.slot).max().unwrap_or(0) + 1;
    let mut next_local = start + 2;
    for member in rest.into_values() {
        // 層級編號固定:沒有 cli 時 api 仍為第二層
        let number = match member.kind.as_str() {
            "cli" => start,
            "api" => start + 1,
            _ => {
                next_local += 1;
                next_local - 1
            }
        };
        let e = PlannedEntry { member, effort: None, weight: Weight::Medium, unsorted };
        slots.entry(number).or_default().push(e);
    }
    let chat = route.settings.mode == Mode::Chat;
    Ok(slots
        .into_iter()
        .map(|(number, mut entries)| {
            entries.retain(|e| !(chat && e.member.kind == "cli"));
            PlannedSlot { number, entries }
        })
        .filter(|s| !s.entries.is_empty())
        .collect())
}

// ---------------------------------------------------------------- 成員狀態與 dry-run(4.2、4.4、5.4.3)

/// 編輯器顯示用的成員狀態。
#[derive(Debug, Clone, PartialEq)]
pub struct MemberStatus {
    pub quota: MemberQuota,
    /// `capabilities.efforts` 中認得的等級,依原順序。
    pub efforts: Vec<Effort>,
    /// `capabilities.ctx`;不是數字時不限制。
    ctx: Option<f64>,
}

/// dry-run 能判斷的排除原因;代碼與 Python `EXCLUDE_REASONS` 相同。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExcludeReason {
    Disabled,
    ChatExcludesCli,
    CtxExceeded,
    Cooling,
    QuotaExhausted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DryRunEntry {
    pub deployment: String,
    pub unsorted: bool,
    /// 預估輸出 token(5.4.3)。
    pub out_p50: i64,
    pub out_p90: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DryRunSlot {
    pub number: i64,
    /// 依本次抽出的順序。
    pub entries: Vec<DryRunEntry>,
}

/// 模組是否可用、CLI 同時執行數、local 健康、預估花費都沒有檢查(CHG-20261207-02 決策 10)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DryRun {
    pub slots: Vec<DryRunSlot>,
    pub excluded: Vec<(String, ExcludeReason)>,
    /// route 勾選了預估額度檢查,但本次沒有套用。
    pub precheck_skipped: bool,
}

impl DryRun {
    pub fn first(&self) -> Option<&str> {
        self.slots.first()?.entries.first().map(|e| e.deployment.as_str())
    }
}

impl ExcludeReason {
    pub fn as_str(self) -> &'static str {
        match self {
            ExcludeReason::Disabled => "disabled",
            ExcludeReason::ChatExcludesCli => "mode_chat_excludes_cli",
            ExcludeReason::CtxExceeded => "ctx_exceeded",
            ExcludeReason::Cooling => "cooling",
            ExcludeReason::QuotaExhausted => "quota_exhausted",
        }
    }
}

/// 全部成員的狀態,依 id 排序。
pub fn member_status(conn: &Connection, now: OffsetDateTime) -> RoutesResult<Vec<MemberStatus>> {
    let mut st = conn.prepare("SELECT id, capabilities FROM deployments")?;
    let mut caps: BTreeMap<String, String> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    quota::member_quota_rows(conn, now)?
        .into_iter()
        .map(|quota| {
            // 兩次查詢之間才新增的成員視為沒有能力資料
            let text = caps.remove(&quota.id).unwrap_or_else(|| "{}".into());
            let caps = column(&text, "deployments.capabilities", |v| Some(v.clone()))?;
            let efforts = caps["efforts"].as_array().into_iter().flatten();
            let efforts = efforts.filter_map(|e| Effort::parse(e.as_str()?)).collect();
            Ok(MemberStatus { quota, efforts, ctx: caps["ctx"].as_f64() })
        })
        .collect()
}

/// 範例訊息「這是一則 dry-run 範例訊息。」的輸入 token 估計:18 字,每 4 字一個 token,進位(4.2.2)。
const SAMPLE_TOKENS: f64 = 5.0;

/// 依 4.2 的順序,第一個不符合的條件。範例訊息沒有 tools 與圖片,不會因此排除。
fn exclusion(m: &MemberStatus, mode: Mode) -> Option<ExcludeReason> {
    let cloud = m.quota.kind != "local";
    if !m.quota.enabled {
        Some(ExcludeReason::Disabled)
    } else if mode == Mode::Chat && m.quota.kind == "cli" {
        Some(ExcludeReason::ChatExcludesCli)
    } else if m.ctx.is_some_and(|ctx| SAMPLE_TOKENS > ctx) {
        Some(ExcludeReason::CtxExceeded)
    } else if cloud && m.quota.cooling() {
        Some(ExcludeReason::Cooling)
    } else if cloud && m.quota.remaining.is_some_and(|r| r <= 0.0) {
        Some(ExcludeReason::QuotaExhausted)
    } else {
        None
    }
}

/// 以範例訊息試算已儲存的 route:不呼叫上游、不寫入。`rng` 給 0 以上、小於 1 的亂數。
pub fn dry_run(conn: &Connection, name: &str, now: OffsetDateTime, rng: &mut dyn FnMut() -> f64) -> RoutesResult<DryRun> {
    let route = load_route(conn, name)?;
    let mode = route.settings.mode;
    let status: BTreeMap<String, MemberStatus> =
        member_status(conn, now)?.into_iter().map(|m| (m.quota.id.clone(), m)).collect();
    let mut excluded = vec![];
    let mut usable = BTreeSet::new();
    for m in members_of(conn, &route.target)?.iter().filter_map(|m| status.get(&m.id)) {
        match exclusion(m, mode) {
            Some(reason) => excluded.push((m.quota.id.clone(), reason)),
            None => {
                usable.insert(m.quota.id.as_str());
            }
        }
    }
    let mut slots = vec![];
    for mut slot in effective_order(conn, &route)? {
        slot.entries.retain(|e| usable.contains(e.member.id.as_str()));
        let mut entries = vec![];
        for e in draw_order(slot.entries, &status, rng) {
            let (out_p50, out_p90) = output_estimate(conn, name, &e.member.id)?;
            entries.push(DryRunEntry { deployment: e.member.id, unsorted: e.unsorted, out_p50, out_p90 });
        }
        if !entries.is_empty() {
            slots.push(DryRunSlot { number: slot.number, entries });
        }
    }
    Ok(DryRun { slots, excluded, precheck_skipped: route.settings.budget_precheck })
}

/// slot 內的嘗試順序(4.4):雲端成員依「權重 × 剩餘比例」逐次抽出,之後依序是 local 成員。
fn draw_order(
    entries: Vec<PlannedEntry>,
    status: &BTreeMap<String, MemberStatus>,
    rng: &mut dyn FnMut() -> f64,
) -> Vec<PlannedEntry> {
    let (cloud, local): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| e.member.kind != "local");
    let weight = |e: &PlannedEntry| {
        let base = match e.weight {
            Weight::High => 3.0,
            Weight::Medium => 2.0,
            Weight::Low => 1.0,
        };
        base * status.get(&e.member.id).map_or(1.0, |m| m.quota.ratio)
    };
    let mut pool: Vec<(f64, PlannedEntry)> = cloud.into_iter().map(|e| (weight(&e), e)).collect();
    let mut out = vec![];
    while !pool.is_empty() {
        let total: f64 = pool.iter().map(|(w, _)| w).sum();
        let mut pick = 0;
        if total > 0.0 {
            let r = rng() * total;
            let mut acc = 0.0;
            for (i, (w, _)) in pool.iter().enumerate().filter(|(_, (w, _))| *w > 0.0) {
                acc += w;
                pick = i;
                if r < acc {
                    break;
                }
            }
        }
        out.push(pool.remove(pick).1);
    }
    out.extend(local);
    out
}

/// 輸出 token 的 P50、P90(5.4.3):同 route 與成員最近 50 筆成功紀錄;不足 5 筆用 500、2000。
fn output_estimate(conn: &Connection, route: &str, member: &str) -> RoutesResult<(i64, i64)> {
    let mut st = conn.prepare(
        "SELECT tokens_out FROM usage_ledger WHERE deployment_id = ?1 AND status = 'ok' AND tokens_out IS NOT NULL \
         AND route_name = ?2 ORDER BY ts DESC, id DESC LIMIT 50",
    )?;
    let mut samples: Vec<i64> = st.query_map([member, route], |r| r.get(0))?.collect::<Result<_, _>>()?;
    if samples.len() < 5 {
        return Ok((500, 2000));
    }
    samples.sort_unstable();
    // nearest-rank:第 ceil(p / 100 × n) 個,1 起算
    let rank = |p: usize| samples[(p * samples.len()).div_ceil(100) - 1];
    Ok((rank(50), rank(90)))
}

/// 0 以上、小於 1 的亂數;作業系統不給亂數時回 0(試算照常,只是固定取第一個)。
pub fn random_unit() -> f64 {
    let mut b = [0u8; 4];
    if getrandom::fill(&mut b).is_err() {
        return 0.0;
    }
    f64::from(u32::from_le_bytes(b)) / 4_294_967_296.0
}

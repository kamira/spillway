//! 資料目錄(決策 6;CHG-20261108-01 AM-14、AM-15 ③;spec 13.1.2)。
//!
//! 演算法與 Python 版鎖定的 platformdirs 4.14 相同,手寫、不用 `dirs` crate:
//! - `SPILLWAY_HOME` 非空時就是資料目錄。
//! - POSIX:`$XDG_DATA_HOME` 去頭尾空白後是絕對路徑時為 `<它>/spillway`;否則家目錄為 `$HOME`
//!   (絕對路徑時;去掉結尾斜線),`$HOME` 未設、空字串或相對路徑時改用帳號家目錄(`getpwuid` 的 `pw_dir`),
//!   資料目錄為 `<家目錄>/.local/share/spillway`。
//! - Windows:`WIN_PD_OVERRIDE_LOCAL_APPDATA` 是完整路徑時用它,否則 Known Folder `FOLDERID_LocalAppData`;
//!   資料目錄為 `<它>\spillway\spillway`。
//!
//! 所有輸入集中在 [`DirInputs`],測試注入假的家目錄與 Known Folder,不碰真實預設位置。

use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

pub const ENV_HOME: &str = "SPILLWAY_HOME";
pub const APP_NAME: &str = "spillway";
pub const TEST_CONTROL_ENV: &str = "SPILLWAY_TEST_CONTROL";

/// 決定資料目錄所需的全部輸入。
#[derive(Debug, Clone, Default)]
pub struct DirInputs {
    pub spillway_home: Option<OsString>,
    /// POSIX `$XDG_DATA_HOME`。
    pub xdg_data_home: Option<OsString>,
    /// POSIX `$HOME`。
    pub home: Option<OsString>,
    /// 帳號家目錄(POSIX `pw_dir`;Windows `FOLDERID_Profile`),不受環境變數影響。
    pub account_home: Option<PathBuf>,
    /// Windows `FOLDERID_LocalAppData`。
    pub local_app_data: Option<PathBuf>,
    /// Windows `WIN_PD_OVERRIDE_LOCAL_APPDATA`(platformdirs 的覆寫變數)。
    pub local_app_data_override: Option<OsString>,
}

impl DirInputs {
    /// 由目前行程的環境變數與平台 API 取得。
    pub fn from_process() -> Self {
        DirInputs {
            spillway_home: std::env::var_os(ENV_HOME),
            xdg_data_home: std::env::var_os("XDG_DATA_HOME"),
            home: std::env::var_os("HOME"),
            account_home: spillway_platform::account_home(),
            local_app_data: spillway_platform::local_app_data(),
            local_app_data_override: std::env::var_os("WIN_PD_OVERRIDE_LOCAL_APPDATA"),
        }
    }
}

fn trimmed(s: &OsStr) -> PathBuf {
    match s.to_str() {
        Some(t) => PathBuf::from(t.trim()),
        None => PathBuf::from(s),
    }
}

/// 預設(擁有者)資料目錄;取不到家目錄或 Known Folder 時為 None。
pub fn default_data_dir(inp: &DirInputs) -> Option<PathBuf> {
    if cfg!(windows) {
        windows_base(inp).map(|b| b.join(APP_NAME).join(APP_NAME))
    } else {
        posix_base(inp).map(|b| b.join(APP_NAME))
    }
}

fn posix_base(inp: &DirInputs) -> Option<PathBuf> {
    if let Some(x) = inp.xdg_data_home.as_deref().map(trimmed).filter(|p| p.is_absolute()) {
        return Some(x);
    }
    let home = match inp.home.as_deref().map(PathBuf::from) {
        Some(h) if h.is_absolute() => h,
        _ => inp.account_home.clone()?,
    };
    // posixpath.expanduser:家目錄去掉結尾斜線後直接接上 "/.local/share"
    let mut s = home.into_os_string();
    while s.len() > 1 && s.to_string_lossy().ends_with('/') {
        let t = s.to_string_lossy();
        s = OsString::from(&t[..t.len() - 1]);
    }
    if s == "/" {
        s = OsString::new();
    }
    s.push("/.local/share");
    Some(PathBuf::from(s))
}

fn windows_base(inp: &DirInputs) -> Option<PathBuf> {
    if let Some(o) = inp.local_app_data_override.as_deref().map(trimmed).filter(|p| is_fully_qualified(p)) {
        return std::path::absolute(&o).ok().or(Some(o));
    }
    inp.local_app_data.clone()
}

fn is_fully_qualified(p: &Path) -> bool {
    p.is_absolute() && (cfg!(windows) || p.has_root())
}

/// 資料目錄:`SPILLWAY_HOME` 非空時用它,否則預設資料目錄。
pub fn data_dir(inp: &DirInputs) -> Option<PathBuf> {
    match inp.spillway_home.as_deref() {
        Some(h) if !h.is_empty() => Some(PathBuf::from(h)),
        _ => default_data_dir(inp),
    }
}

/// 可能是擁有者預設資料目錄的所有位置(spec 13.1.2;Python `_default_data_dirs`):
/// (a) 目前輸入下的預設目錄;(b) POSIX:把 (a) 相對於 `$HOME` 的部分接到帳號家目錄底下;
/// (c) Linux 另加 `<帳號家目錄>/.local/share/spillway`;Windows 另加未經覆寫的 Known Folder 位置。
pub fn default_data_dir_candidates(inp: &DirInputs) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let current = default_data_dir(inp);
    out.extend(current.clone());
    if cfg!(windows) {
        if let Some(l) = &inp.local_app_data {
            out.push(l.join(APP_NAME).join(APP_NAME));
        }
    } else if let Some(acct) = &inp.account_home {
        // Python Path.home():$HOME 原樣(空字串視為 "/"),未設時為帳號家目錄
        let home_now = match inp.home.as_deref() {
            Some(h) if h.is_empty() => PathBuf::from("/"),
            Some(h) => PathBuf::from(h),
            None => acct.clone(),
        };
        if let Some(rel) = current.as_deref().and_then(|c| c.strip_prefix(&home_now).ok()) {
            out.push(acct.join(rel));
        }
        if cfg!(target_os = "linux") {
            out.push(acct.join(".local").join("share").join(APP_NAME));
        }
    }
    let mut seen = Vec::new();
    out.retain(|p| {
        let dup = seen.contains(p);
        seen.push(p.clone());
        !dup
    });
    out
}

/// 路徑拆成「最近存在的上層目錄(已解開符號連結)」與其下尚不存在的各段(Python `Path.resolve()` 加
/// `_existing_ancestor`)。`..` 在存在的部分依實際目錄解開,在不存在的部分依字面解開。
fn split_existing(p: &Path) -> Option<(PathBuf, Vec<OsString>)> {
    let abs = std::path::absolute(p).ok()?;
    let mut cur = PathBuf::new();
    let mut tail: Vec<OsString> = Vec::new();
    for comp in abs.components() {
        match comp {
            // 只在磁碟代號與根目錄都接上後才解開:單獨的 `M:` 是「M 磁碟的目前目錄」,subst 磁碟會被
            // canonicalize 成另一個磁碟上的路徑,之後再 push 根目錄會跳回那個磁碟的根(subst 案的錯誤)
            Component::Prefix(_) => cur.push(comp.as_os_str()),
            Component::RootDir => {
                cur.push(comp.as_os_str());
                if let Ok(c) = std::fs::canonicalize(&cur) {
                    cur = c;
                }
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if tail.pop().is_none() {
                    cur.pop();
                }
            }
            Component::Normal(n) => {
                if tail.is_empty() {
                    match std::fs::canonicalize(cur.join(n)) {
                        Ok(c) => cur = c,
                        Err(_) => tail.push(n.to_owned()),
                    }
                } else {
                    tail.push(n.to_owned());
                }
            }
        }
    }
    Some((cur, tail))
}

fn fold(s: &OsStr) -> String {
    if cfg!(windows) { s.to_string_lossy().to_lowercase() } else { s.to_string_lossy().into_owned() }
}

/// 兩個路徑是否指同一個目錄位置(spec 13.1.2):最近存在的上層目錄是同一個檔案系統物件(檔案身分),
/// 且其下尚不存在的各段相同(Windows 不分大小寫)。涵蓋大小寫、符號連結、junction、`subst`、UNC、
/// `\\?\` 前綴、8.3 短檔名、結尾斜線與目錄尚不存在的情況;無法判定時回 false。
pub fn same_location(a: &Path, b: &Path) -> bool {
    let (Some((pa, ta)), Some((pb, tb))) = (split_existing(a), split_existing(b)) else {
        return false;
    };
    ta.len() == tb.len()
        && ta.iter().zip(&tb).all(|(x, y)| fold(x) == fold(y))
        && spillway_platform::same_file(&pa, &pb).unwrap_or(false)
}

/// spec 13.1.2:`SPILLWAY_TEST_CONTROL=1` 時 `SPILLWAY_HOME` 必須明確設定,且不是預設資料目錄;符合時回 None。
/// 訊息與 Python `_test_home_problem` 逐字相同。
pub fn test_home_problem(inp: &DirInputs) -> Option<String> {
    let home = match inp.spillway_home.as_deref() {
        Some(h) if !h.is_empty() => Path::new(h),
        _ => {
            return Some(format!("{TEST_CONTROL_ENV}=1 時必須明確設定 {ENV_HOME}(測試模式不使用預設資料目錄)"));
        }
    };
    if default_data_dir_candidates(inp).iter().any(|d| same_location(home, d)) {
        return Some(format!("{TEST_CONTROL_ENV}=1 時 {ENV_HOME} 不可為預設資料目錄"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("spillway-core-dirs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // 解開暫存目錄本身可能的符號連結或短檔名,讓斷言字串穩定
        Tmp(std::fs::canonicalize(&d).unwrap())
    }

    /// 假帳號:帳號家目錄在暫存目錄底下;Windows 的 Known Folder 也在其下。
    fn fake(t: &Tmp) -> DirInputs {
        let acct = t.0.join("acct");
        std::fs::create_dir_all(&acct).unwrap();
        DirInputs {
            spillway_home: None,
            xdg_data_home: None,
            home: Some(acct.clone().into_os_string()),
            account_home: Some(acct.clone()),
            local_app_data: Some(acct.join("AppData").join("Local")),
            local_app_data_override: None,
        }
    }

    fn with_home(mut i: DirInputs, h: impl Into<OsString>) -> DirInputs {
        i.spillway_home = Some(h.into());
        i
    }

    #[test]
    fn unset_and_empty_home_are_refused() {
        let t = tmp("unset");
        let i = fake(&t);
        assert!(test_home_problem(&i).unwrap().contains("必須明確設定"));
        assert!(test_home_problem(&with_home(i, "")).unwrap().contains("必須明確設定"));
    }

    #[test]
    fn spillway_home_wins_and_other_dir_is_accepted() {
        let t = tmp("other");
        let other = t.0.join("other");
        let i = with_home(fake(&t), other.clone().into_os_string());
        assert_eq!(data_dir(&i).unwrap(), other);
        assert_eq!(test_home_problem(&i), None);
    }

    #[test]
    fn default_dir_and_trailing_slash_are_refused() {
        let t = tmp("default");
        let i = fake(&t);
        let def = default_data_dir(&i).unwrap();
        assert_eq!(data_dir(&i).unwrap(), def);
        assert!(test_home_problem(&with_home(i.clone(), def.clone().into_os_string())).unwrap().contains("不可為預設"));
        let mut slash = def.clone().into_os_string();
        slash.push(std::path::MAIN_SEPARATOR_STR);
        assert!(test_home_problem(&with_home(i.clone(), slash)).is_some(), "結尾斜線");
        let dotted = def.parent().unwrap().join(".").join(def.file_name().unwrap());
        assert!(test_home_problem(&with_home(i, dotted.into_os_string())).is_some(), "多餘的 . 段");
    }

    #[test]
    fn missing_directory_compares_by_nearest_existing_ancestor() {
        let t = tmp("missing");
        let i = fake(&t);
        let def = default_data_dir(&i).unwrap();
        assert!(!def.exists());
        // 經由「不存在的段 + ..」的另一種寫法
        let detour = def.parent().unwrap().join("nope").join("..").join(def.file_name().unwrap());
        assert!(test_home_problem(&with_home(i.clone(), detour.into_os_string())).is_some());
        // 存在的上層經符號連結(或 junction)指過去,其下各段不存在
        let link = t.0.join("link");
        make_dir_link(&i.account_home.clone().unwrap(), &link);
        let rel = def.strip_prefix(i.account_home.as_ref().unwrap()).unwrap();
        assert!(test_home_problem(&with_home(i, link.join(rel).into_os_string())).is_some());
    }

    #[test]
    fn existing_default_dir_via_link_is_refused() {
        let t = tmp("link");
        let i = fake(&t);
        let def = default_data_dir(&i).unwrap();
        std::fs::create_dir_all(&def).unwrap();
        let link = t.0.join("to-default");
        make_dir_link(&def, &link);
        assert!(test_home_problem(&with_home(i, link.into_os_string())).is_some());
    }

    #[cfg(unix)]
    fn make_dir_link(target: &Path, link: &Path) {
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    /// Windows:junction 不需要系統管理員權限(符號連結需要開發人員模式)。
    #[cfg(windows)]
    fn make_dir_link(target: &Path, link: &Path) {
        let st = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(st.success(), "mklink /J 失敗");
    }

    #[cfg(unix)]
    mod posix {
        use super::*;

        #[test]
        fn xdg_data_home_absolute_trimmed_relative_ignored() {
            let t = tmp("xdg");
            let mut i = fake(&t);
            let acct = i.account_home.clone().unwrap();
            assert_eq!(default_data_dir(&i).unwrap(), acct.join(".local/share/spillway"));
            i.xdg_data_home = Some(format!("  {}/x  ", t.0.display()).into());
            assert_eq!(default_data_dir(&i).unwrap(), t.0.join("x/spillway"));
            i.xdg_data_home = Some("relative/x".into());
            assert_eq!(default_data_dir(&i).unwrap(), acct.join(".local/share/spillway"));
            i.xdg_data_home = Some("".into());
            assert_eq!(default_data_dir(&i).unwrap(), acct.join(".local/share/spillway"));
        }

        #[test]
        fn home_trailing_slash_empty_relative_and_unset() {
            let t = tmp("homevar");
            let mut i = fake(&t);
            let acct = i.account_home.clone().unwrap();
            i.home = Some(format!("{}//", t.0.join("h").display()).into());
            assert_eq!(default_data_dir(&i).unwrap(), t.0.join("h/.local/share/spillway"));
            for h in [Some(""), Some("rel/home"), None] {
                i.home = h.map(OsString::from);
                assert_eq!(default_data_dir(&i).unwrap(), acct.join(".local/share/spillway"), "{h:?}");
            }
            i.home = Some("/".into());
            assert_eq!(default_data_dir(&i).unwrap(), PathBuf::from("/.local/share/spillway"));
        }

        #[test]
        fn overridden_home_still_refuses_account_default() {
            let t = tmp("override");
            let mut i = fake(&t);
            let acct = i.account_home.clone().unwrap();
            let fake_home = t.0.join("fakehome");
            std::fs::create_dir_all(&fake_home).unwrap();
            i.home = Some(fake_home.clone().into_os_string());
            assert_eq!(default_data_dir(&i).unwrap(), fake_home.join(".local/share/spillway"));
            let real = acct.join(".local/share/spillway");
            assert!(default_data_dir_candidates(&i).contains(&real));
            assert!(test_home_problem(&with_home(i, real.into_os_string())).is_some());
        }

        #[test]
        fn xdg_elsewhere_still_refuses_linux_local_share() {
            let t = tmp("xdgelse");
            let mut i = fake(&t);
            i.xdg_data_home = Some(t.0.join("xdg").into_os_string());
            let local = i.account_home.clone().unwrap().join(".local/share/spillway");
            assert!(test_home_problem(&with_home(i.clone(), local.into_os_string())).is_some());
            assert!(test_home_problem(&with_home(i.clone(), t.0.join("xdg/spillway").into_os_string())).is_some());
            assert_eq!(test_home_problem(&with_home(i, t.0.join("xdg/other").into_os_string())), None);
        }

        #[test]
        fn case_variant_is_a_different_directory_on_linux() {
            // Linux 檔案系統區分大小寫:大小寫不同且兩者都存在時是不同目錄
            let t = tmp("case");
            let i = fake(&t);
            let def = default_data_dir(&i).unwrap();
            let upper = def.parent().unwrap().join("SPILLWAY");
            std::fs::create_dir_all(&def).unwrap();
            std::fs::create_dir_all(&upper).unwrap();
            assert_eq!(test_home_problem(&with_home(i, upper.into_os_string())), None);
        }
    }

    #[cfg(windows)]
    mod windows {
        use super::*;

        #[test]
        fn layout_is_local_app_data_spillway_spillway() {
            let t = tmp("layout");
            let mut i = fake(&t);
            let lad = i.local_app_data.clone().unwrap();
            assert_eq!(default_data_dir(&i).unwrap(), lad.join("spillway").join("spillway"));
            let o = t.0.join("ovr");
            i.local_app_data_override = Some(o.clone().into_os_string());
            assert_eq!(default_data_dir(&i).unwrap(), o.join("spillway").join("spillway"));
            assert!(default_data_dir_candidates(&i).contains(&lad.join("spillway").join("spillway")), "覆寫時仍比對 Known Folder");
            i.local_app_data_override = Some("relative".into());
            assert_eq!(default_data_dir(&i).unwrap(), lad.join("spillway").join("spillway"));
        }

        #[test]
        fn case_variants_are_refused_existing_or_not() {
            let t = tmp("wcase");
            let i = fake(&t);
            let def = default_data_dir(&i).unwrap();
            let upper = PathBuf::from(def.as_os_str().to_string_lossy().to_uppercase());
            assert!(test_home_problem(&with_home(i.clone(), upper.clone().into_os_string())).is_some(), "不存在");
            std::fs::create_dir_all(&def).unwrap();
            assert!(test_home_problem(&with_home(i, upper.into_os_string())).is_some(), "存在");
        }

        #[test]
        fn verbatim_prefix_and_forward_slashes_are_refused() {
            let t = tmp("verbatim");
            let i = fake(&t);
            let def = default_data_dir(&i).unwrap();
            let plain = def.to_string_lossy().trim_start_matches(r"\\?\").to_string();
            let verbatim = format!(r"\\?\{plain}");
            assert!(test_home_problem(&with_home(i.clone(), verbatim)).is_some(), r"\\?\ 前綴");
            assert!(test_home_problem(&with_home(i.clone(), plain.replace('\\', "/"))).is_some(), "正斜線");
            std::fs::create_dir_all(&def).unwrap();
            assert!(test_home_problem(&with_home(i, format!(r"\\?\{plain}"))).is_some(), r"存在時 \\?\ 前綴");
        }

        #[test]
        fn short_8_3_name_is_refused_when_available() {
            let t = tmp("short");
            let mut i = fake(&t);
            // 用長名稱的 Known Folder,8.3 短檔名才會不同
            let lad = t.0.join("LongLocalAppDataFolderName");
            i.local_app_data = Some(lad.clone());
            let def = default_data_dir(&i).unwrap();
            std::fs::create_dir_all(&def).unwrap();
            let short = spillway_platform::short_path_name(&def).unwrap();
            if short == def {
                eprintln!("此磁碟區未產生 8.3 短檔名,只驗證短檔名查詢本身可用");
                return;
            }
            assert!(test_home_problem(&with_home(i, short.clone().into_os_string())).is_some(), "{short:?}");
        }

        #[test]
        fn junction_to_default_is_refused() {
            let t = tmp("junction");
            let i = fake(&t);
            let def = default_data_dir(&i).unwrap();
            std::fs::create_dir_all(&def).unwrap();
            let j = t.0.join("j");
            make_dir_link(&def, &j);
            assert!(test_home_problem(&with_home(i, j.into_os_string())).is_some());
        }

        /// `subst` 改動整個登入工作階段的磁碟代號,擁有者手動跑:`cargo test -- --ignored subst`。
        #[test]
        #[ignore = "會建立工作階段層級的 subst 磁碟代號;擁有者手動執行"]
        fn subst_drive_is_refused() {
            let t = tmp("subst");
            let i = fake(&t);
            let def = default_data_dir(&i).unwrap();
            std::fs::create_dir_all(&def).unwrap();
            let letter = (b'M'..=b'Z').map(|c| format!("{}:", c as char)).find(|d| !Path::new(&format!(r"{d}\")).exists()).unwrap();
            let run = |args: &[&str]| std::process::Command::new("subst").args(args).status().unwrap().success();
            // tmp() 回傳 canonicalize 後的 `\\?\C:\…`;subst 不接受 verbatim 前綴,要給一般寫法
            let target = t.0.to_str().unwrap().trim_start_matches(r"\\?\").to_string();
            assert!(run(&[&letter, &target]), "subst {letter} {target} 失敗");
            let via = PathBuf::from(format!(r"{letter}\")).join(def.strip_prefix(&t.0).unwrap());
            let reachable = via.is_dir();
            let r = test_home_problem(&with_home(i, via.clone().into_os_string()));
            run(&[&letter, "/D"]);
            assert!(reachable, "經 subst 磁碟看不到預設目錄:{via:?}(subst 目標 {target})");
            assert!(r.is_some(), "{via:?}");
        }

        /// 經 `\\localhost\C$` 系統管理共用(需要系統管理員權限),擁有者手動跑:`cargo test -- --ignored unc`。
        #[test]
        #[ignore = "需要系統管理共用 C$ 的存取權;擁有者手動執行"]
        fn unc_admin_share_is_refused() {
            let t = tmp("unc");
            let i = fake(&t);
            let def = default_data_dir(&i).unwrap();
            std::fs::create_dir_all(&def).unwrap();
            let s = def.to_string_lossy().trim_start_matches(r"\\?\").to_string();
            let (drive, rest) = s.split_at(1);
            let unc = format!(r"\\localhost\{drive}${}", &rest[1..]);
            assert!(test_home_problem(&with_home(i, unc)).is_some());
        }
    }
}

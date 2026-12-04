//! 登入時自動啟動(CHG-20261201-02 T11;決策 10;spec 10.7.2):使用者層級、免系統管理員、預設關閉。
//!
//! Windows 寫 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下一個值 `Spillway`,內容為
//! `"<spillway-desktop.exe 完整路徑>" --autostart`;關閉時刪除該值。登錄子機碼可注入(測試只用
//! `HKCU\Software\spillway-test\<隨機>`,結束時刪除)。另有記憶體實作供 GUI 測試與非 Windows 使用。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "Spillway";
pub const AUTOSTART_ARG: &str = "--autostart";

/// Run 值的內容:路徑一律加雙引號(路徑含空白),後接 `--autostart`。
pub fn run_command(exe: &Path) -> String {
    format!("\"{}\" {AUTOSTART_ARG}", exe.display())
}

/// 反解 Run 值:必須是 `"<路徑>" --autostart`(本程式寫入的形式);其他形式回 None(視為不是本程式寫的)。
pub fn parse_run_command(cmd: &str) -> Option<PathBuf> {
    let rest = cmd.strip_prefix('"')?;
    let (path, tail) = rest.split_once('"')?;
    (!path.is_empty() && tail == format!(" {AUTOSTART_ARG}")).then(|| PathBuf::from(path))
}

/// 兩個執行檔路徑是否相同(Windows 不分大小寫;不解開連結,只比字串)。
pub fn same_exe(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutostartError(pub i32);

impl std::fmt::Display for AutostartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "無法存取登入啟動設定(系統錯誤碼 {})", self.0)
    }
}

impl std::error::Error for AutostartError {}

/// 登入啟動設定的狀態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutostartState {
    Disabled,
    /// 已開啟且指向這個執行檔。
    Enabled,
    /// 有 Run 值但指向別的路徑(執行檔搬移過)或不是本程式寫入的形式;D-6 提示使用者(提示文字屬 GUI CHG)。
    Mismatch(String),
}

pub trait Autostart: Send + Sync {
    /// 目前的 Run 值(未設定為 None)。
    fn command(&self) -> Result<Option<String>, AutostartError>;
    fn enable(&self, exe: &Path) -> Result<(), AutostartError>;
    /// 未設定時也成功。
    fn disable(&self) -> Result<(), AutostartError>;

    fn state(&self, exe: &Path) -> Result<AutostartState, AutostartError> {
        Ok(match self.command()? {
            None => AutostartState::Disabled,
            Some(cmd) => match parse_run_command(&cmd) {
                Some(p) if same_exe(&p, exe) => AutostartState::Enabled,
                _ => AutostartState::Mismatch(cmd),
            },
        })
    }
}

/// 記憶體實作。
#[derive(Default)]
pub struct MemoryAutostart(Mutex<Option<String>>);

impl Autostart for MemoryAutostart {
    fn command(&self) -> Result<Option<String>, AutostartError> {
        Ok(self.0.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }
    fn enable(&self, exe: &Path) -> Result<(), AutostartError> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(run_command(exe));
        Ok(())
    }
    fn disable(&self) -> Result<(), AutostartError> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }
}

/// Windows:`HKEY_CURRENT_USER\<subkey>` 下的字串值。
#[cfg(windows)]
pub struct RegistryAutostart {
    subkey: String,
    value: String,
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(windows)]
impl RegistryAutostart {
    /// 正式位置:`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`,值 `Spillway`。
    pub fn current_user() -> Self {
        Self::at(RUN_SUBKEY, RUN_VALUE)
    }

    /// 指定 HKCU 下的子機碼與值名(測試注入)。
    pub fn at(subkey: &str, value: &str) -> Self {
        RegistryAutostart { subkey: subkey.to_owned(), value: value.to_owned() }
    }
}

#[cfg(windows)]
impl Autostart for RegistryAutostart {
    fn command(&self) -> Result<Option<String>, AutostartError> {
        use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
        let (k, v) = (wide(&self.subkey), wide(&self.value));
        let mut size: u32 = 0;
        // SAFETY:先查大小(data 為 NULL),再以足夠的緩衝區讀取;字串皆以 NUL 結尾。
        unsafe {
            let rc = RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut size);
            if rc == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if rc != 0 {
                return Err(AutostartError(rc as i32));
            }
            let mut buf = vec![0u16; (size as usize).div_ceil(2)];
            let rc = RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size);
            if rc == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if rc != 0 {
                return Err(AutostartError(rc as i32));
            }
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Ok(Some(String::from_utf16_lossy(&buf[..len])))
        }
    }

    fn enable(&self, exe: &Path) -> Result<(), AutostartError> {
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW,
        };
        let (k, v) = (wide(&self.subkey), wide(&self.value));
        let data = wide(&run_command(exe));
        // SAFETY:hkey 由 RegCreateKeyExW 填入,用完關閉;data 含結尾 NUL,大小以位元組計。
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            let rc = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            );
            if rc != 0 {
                return Err(AutostartError(rc as i32));
            }
            let rc = RegSetValueExW(hkey, v.as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32);
            RegCloseKey(hkey);
            if rc != 0 {
                return Err(AutostartError(rc as i32));
            }
        }
        Ok(())
    }

    fn disable(&self) -> Result<(), AutostartError> {
        use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyValueW};
        let (k, v) = (wide(&self.subkey), wide(&self.value));
        // SAFETY:字串皆以 NUL 結尾。
        let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr()) };
        if rc == 0 || rc == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(AutostartError(rc as i32)) }
    }
}

/// **僅供測試**:刪除 `HKCU\<subkey>` 整棵樹(測試用的 `Software\spillway-test\<隨機>`)。
#[cfg(windows)]
#[doc(hidden)]
pub fn delete_test_tree(subkey: &str) -> Result<(), AutostartError> {
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
    assert!(subkey.starts_with(r"Software\spillway-test\"), "只能刪除測試用機碼");
    let k = wide(subkey);
    // SAFETY:字串以 NUL 結尾;只刪 HKCU 下的測試機碼(上面已檢查前綴)。
    let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) };
    if rc == 0 || rc == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(AutostartError(rc as i32)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_command_format_and_roundtrip() {
        let exe = Path::new(r"C:\Program Files\Spillway\spillway-desktop.exe");
        let cmd = run_command(exe);
        assert_eq!(cmd, r#""C:\Program Files\Spillway\spillway-desktop.exe" --autostart"#);
        assert_eq!(parse_run_command(&cmd).as_deref(), Some(exe));
        for bad in [
            r"C:\x.exe --autostart",
            r#""C:\x.exe""#,
            r#""C:\x.exe" --autostart --other"#,
            r#""" --autostart"#,
            r#""C:\x.exe --autostart"#,
            "",
        ] {
            assert_eq!(parse_run_command(bad), None, "{bad}");
        }
    }

    /// L2:同一組 trait 測試(開啟 → 讀出 → 狀態 → 關閉 → 不存在;路徑不同時為 Mismatch)。
    pub(crate) fn exercise(a: &dyn Autostart) {
        let exe = Path::new(r"C:\Apps\Spillway\spillway-desktop.exe");
        assert_eq!(a.command().unwrap(), None);
        assert_eq!(a.state(exe).unwrap(), AutostartState::Disabled);
        a.disable().unwrap();
        a.enable(exe).unwrap();
        assert_eq!(a.command().unwrap().as_deref(), Some(run_command(exe).as_str()));
        assert_eq!(a.state(exe).unwrap(), AutostartState::Enabled);
        let moved = Path::new(r"D:\Other\spillway-desktop.exe");
        assert!(matches!(a.state(moved).unwrap(), AutostartState::Mismatch(_)), "執行檔搬移過");
        a.disable().unwrap();
        assert_eq!(a.command().unwrap(), None);
        assert_eq!(a.state(exe).unwrap(), AutostartState::Disabled);
    }

    #[test]
    fn memory_autostart_passes_shared_suite() {
        exercise(&MemoryAutostart::default());
    }

    #[cfg(windows)]
    #[test]
    fn registry_autostart_passes_shared_suite_in_test_key() {
        let nonce = format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
        let subkey = format!(r"Software\spillway-test\{nonce}");
        let a = RegistryAutostart::at(&subkey, RUN_VALUE);
        let result = std::panic::catch_unwind(|| exercise(&a));
        delete_test_tree(&subkey).unwrap();
        if let Err(p) = result {
            std::panic::resume_unwind(p);
        }
        assert_eq!(a.command().unwrap(), None, "測試機碼已刪除");
        // 正式 Run 機碼在測試中從未被讀寫:只檢查本測試用的是不同路徑
        assert_ne!(subkey, RUN_SUBKEY);
    }

    #[cfg(windows)]
    #[test]
    fn same_exe_ignores_case_on_windows() {
        assert!(same_exe(Path::new(r"C:\A\b.exe"), Path::new(r"c:\a\B.EXE")));
    }

    /// 擁有者手動(L4):真實 Run 值的開關往返;會短暫寫入 HKCU\…\Run\Spillway 後刪除。
    #[cfg(windows)]
    #[test]
    #[ignore = "寫入真實的 HKCU Run 值;擁有者手動執行"]
    fn real_run_key_roundtrip() {
        let a = RegistryAutostart::current_user();
        let before = a.command().unwrap();
        assert!(before.is_none(), "Run\\Spillway 已存在,為避免覆寫使用者設定,不執行本測試");
        let exe = std::env::current_exe().unwrap();
        a.enable(&exe).unwrap();
        assert_eq!(a.state(&exe).unwrap(), AutostartState::Enabled);
        a.disable().unwrap();
        assert_eq!(a.command().unwrap(), None);
    }
}

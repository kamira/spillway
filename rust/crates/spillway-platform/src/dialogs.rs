//! 系統檔案對話框(CHG-20261207-07 T3,決策 10–12;協調檔)。
//!
//! 三個函式都會擋住呼叫的執行緒,直到使用者選好或取消:**不要在 GUI 執行緒直接呼叫**,桌面程式一律經
//! `spillway_desktop::dialogs`。回傳 `Ok(None)` 表示取消。對話框以本程式目前的前景視窗為擁有者(開啟期間該視窗不能操作)。
//! 非 Windows 回 `ErrorKind::Unsupported`。

use std::io;
use std::path::{Path, PathBuf};

/// 檔案類型:(顯示名稱, 樣式);樣式以分號分隔,例如 `("CSV 檔案 (*.csv)", "*.csv")`。
pub type Filter<'a> = (&'a str, &'a str);

/// 路徑緩衝區的長度(UTF-16 單位,含結尾 NUL);Windows 路徑的上限。
const PATH_UNITS: usize = 32_768;

/// 另存新檔。`default_name` 為預設檔名(可為空);同名檔案由系統詢問是否覆寫,使用者沒打副檔名時補上目前類型的副檔名。
/// 只選路徑,不建立檔案。
pub fn save_file(title: &str, default_name: &str, filters: &[Filter<'_>]) -> io::Result<Option<PathBuf>> {
    let (title, filter) = (wide(title)?, filter_units(filters)?);
    let (mut file, ext) = (name_buffer(default_name)?, default_ext(filters).map(wide).transpose()?);
    imp::file_dialog(true, &title, &filter, ext.as_deref(), &mut file)
}

/// 開啟舊檔(單選;檔案必須存在)。
pub fn open_file(title: &str, filters: &[Filter<'_>]) -> io::Result<Option<PathBuf>> {
    let (title, filter) = (wide(title)?, filter_units(filters)?);
    imp::file_dialog(false, &title, &filter, None, &mut name_buffer("")?)
}

/// 選資料夾。`initial` 為一開始選取的資料夾(不存在時由系統決定)。
pub fn pick_folder(title: &str, initial: Option<&Path>) -> io::Result<Option<PathBuf>> {
    let initial = initial.map(|p| wide(p.to_str().ok_or_else(|| invalid("起始資料夾含無法表示的字元"))?)).transpose()?;
    imp::folder_dialog(&wide(title)?, initial.as_deref())
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// UTF-16 加結尾 NUL;內含 NUL 時回錯誤(Win32 會在那裡截斷)。
fn wide(s: &str) -> io::Result<Vec<u16>> {
    if s.contains('\0') {
        return Err(invalid("文字含有 NUL 字元"));
    }
    Ok(s.encode_utf16().chain([0]).collect())
}

/// `lpstrFilter`:名稱 NUL 樣式 NUL … 再一個 NUL。沒有類型時為「所有檔案」。
fn filter_units(filters: &[Filter<'_>]) -> io::Result<Vec<u16>> {
    let all: [Filter<'_>; 1] = [("所有檔案 (*.*)", "*.*")];
    let mut out = Vec::new();
    for (name, pattern) in if filters.is_empty() { &all } else { filters } {
        if name.is_empty() || pattern.is_empty() {
            return Err(invalid("檔案類型的名稱與樣式不可為空")); // 空字串就是清單結尾
        }
        out.extend(wide(name)?);
        out.extend(wide(pattern)?);
    }
    out.push(0);
    Ok(out)
}

/// 第一個類型的副檔名(`*.csv;*.txt` → `csv`);樣式不是單純的副檔名時沒有。
fn default_ext<'a>(filters: &[Filter<'a>]) -> Option<&'a str> {
    let first = filters.first()?.1.split(';').next()?;
    first.trim().strip_prefix("*.").filter(|e| !e.is_empty() && !e.contains(['*', '?']))
}

/// 收路徑的緩衝區,開頭放預設檔名。放不下時回錯誤,不截斷。
fn name_buffer(default_name: &str) -> io::Result<Vec<u16>> {
    let mut buf = wide(default_name)?;
    if buf.len() > PATH_UNITS {
        return Err(invalid("預設檔名過長"));
    }
    buf.resize(PATH_UNITS, 0);
    Ok(buf)
}

#[cfg(windows)]
mod imp {
    use super::PATH_UNITS;
    use std::ffi::OsString;
    use std::io;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, FNERR_BUFFERTOOSMALL, GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST,
        OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    use windows_sys::Win32::UI::Shell::{
        BFFM_INITIALIZED, BFFM_SETSELECTIONW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, GPFIDL_DEFAULT, SHBrowseForFolderW,
        SHGetPathFromIDListEx,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, SendMessageW};

    /// COM 單執行緒公寓,離開時還原。
    struct Com(bool);

    impl Com {
        fn new() -> Com {
            // SAFETY:成功(含已初始化)時由 Drop 配對 CoUninitialize;失敗時不配對。
            Com(unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) } >= 0)
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY:與 new 的成功呼叫配對,同一執行緒。
                unsafe { CoUninitialize() }
            }
        }
    }

    /// 本程式的前景視窗;前景是別的程式時沒有擁有者。
    fn owner() -> HWND {
        // SAFETY:只查詢視窗屬於哪個行程。
        unsafe {
            let (h, mut pid) = (GetForegroundWindow(), 0);
            if !h.is_null() && GetWindowThreadProcessId(h, &mut pid) != 0 && pid == std::process::id() { h } else { null_mut() }
        }
    }

    fn path(buf: &[u16]) -> PathBuf {
        let n = buf.iter().position(|u| *u == 0).unwrap_or(buf.len());
        OsString::from_wide(&buf[..n]).into()
    }

    pub fn file_dialog(save: bool, title: &[u16], filter: &[u16], ext: Option<&[u16]>, file: &mut [u16]) -> io::Result<Option<PathBuf>> {
        let _com = Com::new();
        let mut o = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: owner(),
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrFile: file.as_mut_ptr(),
            nMaxFile: file.len() as u32,
            lpstrTitle: title.as_ptr(),
            lpstrDefExt: ext.map_or(null(), <[u16]>::as_ptr),
            // NOCHANGEDIR:另存新檔不改變本行程的目前目錄。對開啟舊檔可能無效,本程式不得依賴目前目錄
            Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_HIDEREADONLY | OFN_PATHMUSTEXIST | if save { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST },
            ..Default::default()
        };
        // SAFETY:所有指標在呼叫期間有效且以 NUL 結尾;file 的長度即 nMaxFile。
        let (ok, code) = unsafe {
            let ok = if save { GetSaveFileNameW(&mut o) } else { GetOpenFileNameW(&mut o) };
            (ok != 0, CommDlgExtendedError())
        };
        match (ok, code) {
            (true, _) => Ok(Some(path(file))),
            (false, 0) => Ok(None),
            (false, FNERR_BUFFERTOOSMALL) => Err(io::Error::other("選取的路徑過長")),
            (false, c) => Err(io::Error::other(format!("無法開啟檔案對話框(CommDlgExtendedError 0x{c:04X})"))),
        }
    }

    /// 對話框建好後選取起始資料夾;`data` 是以 NUL 結尾的路徑,沒有時為 0。
    unsafe extern "system" fn select_initial(hwnd: HWND, msg: u32, _: LPARAM, data: LPARAM) -> i32 {
        if msg == BFFM_INITIALIZED && data != 0 {
            // SAFETY:data 指向 folder_dialog 的 initial,對話框開啟期間有效。
            unsafe { SendMessageW(hwnd, BFFM_SETSELECTIONW, 1, data) };
        }
        0
    }

    pub fn folder_dialog(title: &[u16], initial: Option<&[u16]>) -> io::Result<Option<PathBuf>> {
        let _com = Com::new(); // BIF_NEWDIALOGSTYLE 需要 COM
        let mut name = [0u16; 260]; // MAX_PATH:只收顯示名稱,不使用
        let info = BROWSEINFOW {
            hwndOwner: owner(),
            pszDisplayName: name.as_mut_ptr(),
            lpszTitle: title.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            lpfn: Some(select_initial),
            lParam: initial.map_or(0, |p| p.as_ptr() as LPARAM),
            ..Default::default()
        };
        let mut buf = vec![0u16; PATH_UNITS];
        // SAFETY:info 的指標在呼叫期間有效;回傳的項目清單由 CoTaskMemFree 釋放一次。
        unsafe {
            let item = SHBrowseForFolderW(&info);
            if item.is_null() {
                return Ok(None);
            }
            let ok = SHGetPathFromIDListEx(item, buf.as_mut_ptr(), buf.len() as u32, GPFIDL_DEFAULT);
            CoTaskMemFree(item.cast());
            if ok == 0 {
                return Err(io::Error::other("無法取得所選資料夾的路徑"));
            }
        }
        Ok(Some(path(&buf)))
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::path::PathBuf;

    fn unsupported() -> io::Result<Option<PathBuf>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "此平台不支援系統檔案對話框"))
    }

    pub fn file_dialog(_: bool, _: &[u16], _: &[u16], _: Option<&[u16]>, _: &mut [u16]) -> io::Result<Option<PathBuf>> {
        unsupported()
    }

    pub fn folder_dialog(_: &[u16], _: Option<&[u16]>) -> io::Result<Option<PathBuf>> {
        unsupported()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_are_nul_separated_and_double_terminated() {
        let text = |f: &[Filter<'_>]| String::from_utf16(&filter_units(f).unwrap()).unwrap();
        assert_eq!(text(&[("CSV 檔案", "*.csv;*.txt"), ("所有", "*.*")]), "CSV 檔案\0*.csv;*.txt\0所有\0*.*\0\0");
        assert_eq!(text(&[]), "所有檔案 (*.*)\0*.*\0\0");
        for bad in [("", "*.csv"), ("CSV", ""), ("a\0b", "*.csv")] {
            assert_eq!(filter_units(&[bad]).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn default_extension_comes_from_the_first_pattern() {
        for (pattern, want) in [("*.csv", Some("csv")), ("*.jsonl;*.log", Some("jsonl")), ("*.tar.gz", Some("tar.gz")), ("*.*", None), ("spillway*", None), ("*.", None)] {
            assert_eq!(default_ext(&[("x", pattern)]), want, "{pattern}");
        }
        assert_eq!(default_ext(&[]), None);
    }

    #[test]
    fn default_name_keeps_unicode_and_is_never_truncated() {
        let buf = name_buffer("帳本 2026 年 12 月.csv").unwrap();
        assert_eq!(buf.len(), PATH_UNITS);
        let n = buf.iter().position(|u| *u == 0).unwrap();
        assert_eq!(String::from_utf16(&buf[..n]).unwrap(), "帳本 2026 年 12 月.csv");
        assert!(name_buffer(&"長".repeat(PATH_UNITS - 1)).is_ok());
        for bad in ["長".repeat(PATH_UNITS), "a\0.csv".to_owned()] {
            assert_eq!(name_buffer(&bad).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn unsupported_outside_windows() {
        for r in [save_file("t", "a.csv", &[]), open_file("t", &[]), pick_folder("t", None)] {
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::Unsupported);
        }
    }
}

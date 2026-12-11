//! 把本行程的視窗移到最前面(CHG-20261208-03 決策 2、3)。
//! Slint 1.19 沒有公開「移到前面」的介面,所以以標題與行程編號找到自己的視窗,再呼叫 `SetForegroundWindow`。
//! 系統拒絕時不強制搶焦點,也不回報錯誤(工作列會閃爍);非 Windows 不做任何事。

/// 列舉到的一個頂層視窗。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub pid: u32,
    pub visible: bool,
    pub title: String,
}

/// 從頂層視窗中挑出本行程、可見、標題完全相同的第一個(決策 2;L1)。找不到回 `None`。
pub fn pick(candidates: &[Candidate], own_pid: u32, title: &str) -> Option<usize> {
    candidates.iter().position(|c| c.pid == own_pid && c.visible && c.title == title)
}

/// 把本行程標題為 `title` 的可見頂層視窗移到最前面。找到並由系統接受時回 `true`;
/// 找不到或系統拒絕時回 `false`,不做其他事。
pub fn bring_to_foreground(title: &str) -> bool {
    imp::bring_to_foreground(title)
}

#[cfg(windows)]
mod imp {
    use super::{Candidate, pick};
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
        SetForegroundWindow,
    };

    struct Found {
        hwnds: Vec<HWND>,
        candidates: Vec<Candidate>,
    }

    unsafe extern "system" fn collect(hwnd: HWND, l: LPARAM) -> i32 {
        // SAFETY:`l` 是下方 `bring_to_foreground` 傳入的 `&mut Found`,列舉期間有效且只有這裡使用。
        let found = unsafe { &mut *(l as *mut Found) };
        let mut pid = 0u32;
        // SAFETY:hwnd 由 EnumWindows 提供;pid 是有效的輸出位置。
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        // SAFETY:同上。
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        let title = if len > 0 {
            let mut buf = vec![0u16; len as usize + 1];
            // SAFETY:緩衝區長度與傳入的長度一致。
            let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
            String::from_utf16_lossy(&buf[..n.max(0) as usize])
        } else {
            String::new()
        };
        // SAFETY:hwnd 由 EnumWindows 提供。
        let visible = unsafe { IsWindowVisible(hwnd) } != 0;
        found.hwnds.push(hwnd);
        found.candidates.push(Candidate { pid, visible, title });
        1
    }

    pub fn bring_to_foreground(title: &str) -> bool {
        let mut found = Found { hwnds: Vec::new(), candidates: Vec::new() };
        // SAFETY:回呼只在本呼叫期間使用 `found`。
        unsafe { EnumWindows(Some(collect), &mut found as *mut Found as LPARAM) };
        match pick(&found.candidates, std::process::id(), title) {
            // SAFETY:hwnd 是剛列舉到的本行程視窗。
            Some(i) => (unsafe { SetForegroundWindow(found.hwnds[i]) }) != 0,
            None => false,
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn bring_to_foreground(_title: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(pid: u32, visible: bool, title: &str) -> Candidate {
        Candidate { pid, visible, title: title.into() }
    }

    #[test]
    fn picks_only_own_visible_window_with_exact_title() {
        let list = [
            c(7, true, "Spillway 溢流閘"),      // 別的行程(例如第二個實例)
            c(42, false, "Spillway 溢流閘"),    // 本行程但隱藏
            c(42, true, "Spillway 溢流閘 - x"), // 標題不同(例如 Context 視窗)
            c(42, true, "Spillway 溢流閘"),
        ];
        assert_eq!(pick(&list, 42, "Spillway 溢流閘"), Some(3));
    }

    #[test]
    fn nothing_found_means_none() {
        assert_eq!(pick(&[], 42, "Spillway 溢流閘"), None);
        assert_eq!(pick(&[c(7, true, "Spillway 溢流閘")], 42, "Spillway 溢流閘"), None);
        assert_eq!(pick(&[c(42, true, "")], 42, "Spillway 溢流閘"), None);
    }

    #[test]
    fn missing_window_does_nothing_and_reports_false() {
        assert!(!bring_to_foreground("spillway-test 不存在的視窗 \u{1F6AB}"));
    }
}

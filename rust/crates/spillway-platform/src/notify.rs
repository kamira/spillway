//! 系統通知(CHG-20261208-02 T3,決策 9–11;協調檔)。
//!
//! 以 `Shell_NotifyIconW` 為這則通知暫時加一個系統匣圖示,通知消失後移除(至多 30 秒)。
//! 使用者關閉通知或開啟勿擾時 Windows 不顯示,不視為錯誤。非 Windows 回 `ErrorKind::Unsupported`。

use std::io;

/// 標題與內文的上限(UTF-16 單位,不含結尾 NUL);超過時截短並加「…」。
const TITLE_UNITS: usize = 63;
const BODY_UNITS: usize = 255;

/// 顯示一則通知。送出後返回,不等通知消失;但會等檔案總管接受,它沒有回應時呼叫端跟著等,所以請在背景執行緒呼叫。
/// 同時送多則時,後面的可能還沒顯示就被移除,請合併成一則。通知顯示期間結束程式,可能殘留圖示。
/// **內容不得含金鑰或 token**(通知會留在 Windows 的通知中心)。
/// 標題或內文為空、含 NUL 時回 `InvalidInput`。
pub fn notify(title: &str, body: &str) -> io::Result<()> {
    let msg = Message { title: field::<{ TITLE_UNITS + 1 }>(title)?, body: field::<{ BODY_UNITS + 1 }>(body)? };
    imp::spawn(msg)
}

#[cfg_attr(not(windows), allow(dead_code))]
struct Message {
    title: [u16; TITLE_UNITS + 1],
    body: [u16; BODY_UNITS + 1],
}

/// 固定長度、以 NUL 結尾的 UTF-16;放不下時在字元邊界截短並加「…」。
fn field<const N: usize>(text: &str) -> io::Result<[u16; N]> {
    let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidInput, m.to_owned());
    if text.is_empty() {
        return Err(bad("通知的標題與內文不可為空"));
    }
    if text.contains('\0') {
        return Err(bad("文字含有 NUL 字元"));
    }
    let mut out = [0u16; N];
    let fits = text.encode_utf16().count() < N;
    let limit = if fits { N - 1 } else { N - 2 }; // 截短時留一格給「…」
    let mut n = 0;
    for c in text.chars() {
        if n + c.len_utf16() > limit {
            break;
        }
        n += c.encode_utf16(&mut out[n..]).len();
    }
    if !fits {
        out[n] = '…' as u16;
    }
    Ok(out)
}

/// 一則通知的系統呼叫;測試以替身取代。
#[cfg_attr(not(windows), allow(dead_code))]
trait Shell {
    fn add(&mut self) -> io::Result<()>;
    fn show(&mut self, msg: &Message) -> io::Result<()>;
    /// 等通知消失或逾時。
    fn wait(&mut self);
    fn remove(&mut self);
}

/// 加入圖示 → 顯示 → 回報結果 → 等待 → 移除。顯示失敗時立即移除。
#[cfg_attr(not(windows), allow(dead_code))]
fn deliver(shell: &mut impl Shell, msg: &Message, report: impl FnOnce(io::Result<()>)) {
    if let Err(e) = shell.add() {
        return report(Err(e));
    }
    let shown = shell.show(msg);
    let ok = shown.is_ok();
    report(shown);
    if ok {
        shell.wait();
    }
    shell.remove();
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::ptr::{null, null_mut};
    use std::sync::mpsc;

    use windows_sys::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIN_BALLOONHIDE, NIN_BALLOONTIMEOUT,
        NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE, IDI_INFORMATION, LoadIconW, MSG,
        PostQuitMessage, RegisterClassW, SetTimer, WM_APP, WM_TIMER, WNDCLASSW,
    };
    use windows_sys::w;

    use super::{Message, Shell, deliver};

    const CLASS: *const u16 = w!("SpillwayNotify");
    const CALLBACK: u32 = WM_APP + 1;
    /// 圖示最多保留的秒數。
    const MAX_SHOWN_SECS: u32 = 30;

    pub fn spawn(msg: Message) -> io::Result<()> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("spillway-notify".into()).spawn(move || match Icon::new() {
            Ok(mut icon) => deliver(&mut icon, &msg, |r| {
                let _ = tx.send(r);
            }),
            Err(e) => {
                let _ = tx.send(Err(e));
            }
        })?;
        rx.recv().unwrap_or_else(|_| Err(io::Error::other("通知執行緒意外結束")))
    }

    /// 收圖示訊息的視窗與圖示;只在建立它的執行緒使用。
    struct Icon {
        hwnd: HWND,
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match (msg, l as u32) {
            // SAFETY:只結束本執行緒的訊息迴圈。
            (CALLBACK, NIN_BALLOONHIDE | NIN_BALLOONTIMEOUT | NIN_BALLOONUSERCLICK) | (WM_TIMER, _) => unsafe { PostQuitMessage(0) },
            // SAFETY:原樣轉交系統給的參數。
            _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
        }
        0
    }

    impl Icon {
        fn new() -> io::Result<Icon> {
            let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: CLASS, ..Default::default() };
            // SAFETY:類別名稱為靜態字串;純訊息視窗,不顯示。
            unsafe {
                if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                    return Err(io::Error::last_os_error());
                }
                let hwnd = CreateWindowExW(0, CLASS, null(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), null_mut(), null());
                if hwnd.is_null() { Err(io::Error::last_os_error()) } else { Ok(Icon { hwnd }) }
            }
        }

        fn data(&self, flags: u32) -> NOTIFYICONDATAW {
            NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hwnd, uID: 1, uFlags: flags, ..Default::default() }
        }
    }

    /// `Shell_NotifyIconW` 失敗時不保證設定錯誤碼。
    fn call(op: u32, data: &NOTIFYICONDATAW, what: &str) -> io::Result<()> {
        // SAFETY:data 在呼叫期間有效,cbSize 與結構相符。
        if unsafe { Shell_NotifyIconW(op, data) } != 0 { Ok(()) } else { Err(io::Error::other(format!("無法{what}"))) }
    }

    impl Shell for Icon {
        fn add(&mut self) -> io::Result<()> {
            let mut d = self.data(NIF_ICON | NIF_TIP | NIF_MESSAGE);
            d.uCallbackMessage = CALLBACK;
            // SAFETY:系統內建圖示,不需釋放。
            d.hIcon = unsafe { LoadIconW(null_mut(), IDI_INFORMATION) };
            for (to, from) in d.szTip.iter_mut().zip("Spillway".encode_utf16()) {
                *to = from;
            }
            call(NIM_ADD, &d, "加入通知圖示")
        }

        fn show(&mut self, msg: &Message) -> io::Result<()> {
            let mut d = self.data(NIF_INFO);
            d.szInfoTitle = msg.title;
            d.szInfo = msg.body;
            d.dwInfoFlags = NIIF_INFO;
            call(NIM_MODIFY, &d, "顯示通知")
        }

        fn wait(&mut self) {
            let mut m = MSG::default();
            // SAFETY:視窗屬於本執行緒;m 在迴圈期間有效。計時器隨視窗銷毀;設不成時不等待,否則可能永遠收不到結束訊息。
            unsafe {
                if SetTimer(self.hwnd, 1, MAX_SHOWN_SECS * 1000, None) == 0 {
                    return;
                }
                while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
                    DispatchMessageW(&m);
                }
            }
        }

        fn remove(&mut self) {
            let _ = call(NIM_DELETE, &self.data(0), "移除通知圖示");
        }
    }

    impl Drop for Icon {
        fn drop(&mut self) {
            // SAFETY:視窗由本執行緒建立,只銷毀一次。
            unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    pub fn spawn(_: super::Message) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "此平台不支援系統通知"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text<const N: usize>(s: &str) -> String {
        let f = field::<N>(s).unwrap();
        let n = f.iter().position(|u| *u == 0).expect("要以 NUL 結尾");
        assert!(f[n..].iter().all(|u| *u == 0));
        String::from_utf16(&f[..n]).expect("不得切在字元中間")
    }

    #[test]
    fn fields_are_shortened_at_character_boundaries() {
        assert_eq!(text::<8>("額度偏低"), "額度偏低");
        assert_eq!(text::<8>("1234567"), "1234567", "剛好放得下");
        assert_eq!(text::<8>("12345678"), "123456…");
        assert_eq!(text::<8>("12345😀8"), "12345…", "😀 占兩個單位,放不下就整個不要");
        assert_eq!(text::<8>("1234😀78"), "1234😀…");
    }

    #[test]
    fn empty_or_nul_text_is_rejected() {
        for (t, b) in [("", "b"), ("t", ""), ("a\0b", "b"), ("t", "a\0b")] {
            assert_eq!(notify(t, b).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[derive(Default)]
    struct Fake {
        calls: Vec<&'static str>,
        fail: &'static str,
    }

    impl Fake {
        fn step(&mut self, name: &'static str) -> io::Result<()> {
            self.calls.push(name);
            if self.fail == name { Err(io::Error::other(name)) } else { Ok(()) }
        }
    }

    impl Shell for Fake {
        fn add(&mut self) -> io::Result<()> {
            self.step("add")
        }
        fn show(&mut self, _: &Message) -> io::Result<()> {
            self.step("show")
        }
        fn wait(&mut self) {
            self.calls.push("wait");
        }
        fn remove(&mut self) {
            self.calls.push("remove");
        }
    }

    #[test]
    fn icon_is_removed_after_success_and_after_failure_to_show() {
        for (fail, want) in [("", &["add", "show", "wait", "remove"][..]), ("show", &["add", "show", "remove"]), ("add", &["add"])] {
            let mut f = Fake { fail, ..Default::default() };
            let mut reported = None;
            deliver(&mut f, &Message { title: field("t").unwrap(), body: field("b").unwrap() }, |r| reported = Some(r.is_ok()));
            assert_eq!((f.calls.as_slice(), reported), (want, Some(fail.is_empty())), "失敗點:{fail:?}");
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn unsupported_outside_windows() {
        assert_eq!(notify("t", "b").unwrap_err().kind(), io::ErrorKind::Unsupported);
    }
}

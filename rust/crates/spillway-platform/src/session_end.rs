//! 登出與關機(CHG-20261208-02 T2,決策 7、8;協調檔)。
//!
//! Windows 結束工作階段時,先對每個頂層視窗送 `WM_QUERYENDSESSION`,全部同意後再送 `WM_ENDSESSION`。
//! [`SessionEndWatcher`] 在建立它的執行緒上放一個隱藏的頂層視窗收這兩個訊息(純訊息視窗收不到),該執行緒要有訊息迴圈。
//! 詢問時一律同意,不擋登出;確定結束時同步呼叫 `on_end`,返回後行程隨時可能被終止。
//!
//! 時限:沒有可見視窗的程式(本程式縮到系統匣時)處理 `WM_ENDSESSION` 超過 5 秒會被終止
//! (Microsoft Learn「Application Shutdown Changes in Windows Vista」),`on_end` 必須在 5 秒內返回。
//! 非 Windows 不監看。

use std::io;

/// 見模組說明。丟棄時停止監看;不可移到其他執行緒。
pub struct SessionEndWatcher {
    #[cfg(windows)]
    window: imp::Window,
    _not_send: std::marker::PhantomData<*const ()>,
}

impl SessionEndWatcher {
    /// 開始監看。`on_end` 在本執行緒呼叫,至多一次;登出被取消時不呼叫。
    pub fn new(on_end: impl FnOnce() + 'static) -> io::Result<SessionEndWatcher> {
        #[cfg(not(windows))]
        drop(on_end);
        Ok(SessionEndWatcher {
            #[cfg(windows)]
            window: imp::Window::new(Box::new(on_end))?,
            _not_send: std::marker::PhantomData,
        })
    }

    /// 測試用:對自己的視窗送出與 Windows 相同的兩個訊息(`ending` 為 false 表示登出被取消);回傳詢問時是否同意。
    #[doc(hidden)]
    #[cfg(windows)]
    pub fn simulate(&self, ending: bool) -> bool {
        self.window.simulate(ending)
    }
}

#[cfg(windows)]
mod imp {
    use std::cell::Cell;
    use std::io;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, RegisterClassW, SendMessageW, SetWindowLongPtrW,
        WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW, WS_OVERLAPPED,
    };
    use windows_sys::w;

    const CLASS: *const u16 = w!("SpillwaySessionEnd");

    type OnEnd = Cell<Option<Box<dyn FnOnce()>>>;

    pub struct Window {
        hwnd: HWND,
        /// 視窗的 `GWLP_USERDATA` 指向它;視窗銷毀後才釋放。
        _on_end: Box<OnEnd>,
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match msg {
            WM_QUERYENDSESSION => 1,
            WM_ENDSESSION => {
                if w != 0 {
                    // SAFETY:指標由 Window::new 設定(之前為空),在視窗銷毀前有效;只在建立視窗的執行緒使用。
                    let on_end = unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const OnEnd).as_ref() };
                    if let Some(f) = on_end.and_then(Cell::take) {
                        f();
                    }
                }
                0
            }
            // SAFETY:原樣轉交系統給的參數。
            _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
        }
    }

    impl Window {
        pub fn new(on_end: Box<dyn FnOnce()>) -> io::Result<Window> {
            let on_end: Box<OnEnd> = Box::new(Cell::new(Some(on_end)));
            let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: CLASS, ..Default::default() };
            // SAFETY:類別名稱為靜態字串;視窗不顯示、沒有父視窗;GWLP_USERDATA 指向的 Box 活得比視窗久(見 Drop)。
            unsafe {
                if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                    return Err(io::Error::last_os_error());
                }
                let hwnd = CreateWindowExW(0, CLASS, null(), WS_OVERLAPPED, 0, 0, 0, 0, null_mut(), null_mut(), null_mut(), null());
                if hwnd.is_null() {
                    return Err(io::Error::last_os_error());
                }
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, &*on_end as *const OnEnd as isize);
                Ok(Window { hwnd, _on_end: on_end })
            }
        }

        pub fn simulate(&self, ending: bool) -> bool {
            // SAFETY:視窗由本執行緒建立且還在。
            unsafe {
                let agreed = SendMessageW(self.hwnd, WM_QUERYENDSESSION, 0, 0) != 0;
                SendMessageW(self.hwnd, WM_ENDSESSION, usize::from(ending), 0);
                agreed
            }
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            // SAFETY:視窗由本執行緒建立(型別不可移到其他執行緒),只銷毀一次。
            unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    fn watcher() -> (SessionEndWatcher, Rc<Cell<u32>>) {
        let n = Rc::new(Cell::new(0));
        let m = n.clone();
        (SessionEndWatcher::new(move || m.set(m.get() + 1)).unwrap(), n)
    }

    #[test]
    fn agrees_and_calls_once_only_when_really_ending() {
        let (w, n) = watcher();
        assert!(w.simulate(false), "詢問時同意");
        assert_eq!(n.get(), 0, "登出被取消時不呼叫");
        assert!(w.simulate(true));
        assert_eq!(n.get(), 1);
        assert!(w.simulate(true));
        assert_eq!(n.get(), 1, "只呼叫一次");
    }

    /// 同一行程可以有多個(視窗類別重複登錄不算錯);丟棄後視窗消失、回呼釋放。
    #[test]
    fn several_watchers_and_drop_releases_callback() {
        let (a, n) = watcher();
        let (b, _) = watcher();
        drop(a);
        assert_eq!((Rc::strong_count(&n), n.get()), (1, 0));
        drop(b);
    }
}

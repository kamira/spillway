//! 平台服務(CHG-20261201-02 T8;決策 6、7):資料目錄鎖、檔案身分比對、帳號家目錄與 Windows Known Folder。
//! T9 加入試綁埠與結束訊號;T11 加入認證管理員(`credentials`)與登入啟動(`autostart`)、秘密型別(`Secret`)。
//! CHG-20261208-02 加入系統通知(`notify`)與登出、關機的監看(`SessionEndWatcher`)。
//! CHG-20261208-03 加入把自己的視窗移到最前面(`foreground`)。

pub mod autostart;
pub mod credentials;
pub mod dialogs;
pub mod foreground;
mod notify;
mod secret;
mod session_end;

pub use notify::notify;
pub use secret::Secret;
pub use session_end::SessionEndWatcher;

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// 資料目錄鎖檔名(data.md;spec 10.7.4、14.1)。
pub const LOCK_FILENAME: &str = "spillway.lock";

/// 取得資料目錄鎖失敗的原因。
#[derive(Debug)]
pub enum LockError {
    /// 其他行程(或本行程另一處)已持有鎖。
    Busy,
    /// 無法建立或開啟鎖檔。
    Io(io::Error),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Busy => write!(f, "資料目錄鎖 {LOCK_FILENAME} 已被其他行程持有"),
            LockError::Io(e) => write!(f, "無法建立資料目錄鎖 {LOCK_FILENAME}:{e}"),
        }
    }
}

impl std::error::Error for LockError {}

/// 持有中的資料目錄鎖;drop 時釋放(關閉檔案即釋放 flock / LockFileEx)。
#[derive(Debug)]
pub struct DataDirLock {
    _file: File,
    path: PathBuf,
}

impl DataDirLock {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// 取得 `<dir>/spillway.lock` 的獨占鎖,非阻塞:取不到即 `LockError::Busy`,不等待。
///
/// - POSIX:`flock(LOCK_EX | LOCK_NB)`,檔案權限 0600;std 開檔一律帶 `O_CLOEXEC`,子行程不繼承。
/// - Windows:`LockFileEx(LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY)` 鎖第 0 位元組起 1 位元組;
///   std 開出的 handle 不可繼承。
///
/// 兩種鎖都以開檔為單位:同一行程對同一鎖檔再取一次也會得到 `Busy`(AM-14「同行程不得重開」)。
/// WSL 的 Python 版與 Windows 的 Rust 版之間不互斥(決策 7,已知限制)。
pub fn acquire_data_dir_lock(dir: &Path) -> Result<DataDirLock, LockError> {
    let path = dir.join(LOCK_FILENAME);
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&path).map_err(LockError::Io)?;
    lock_exclusive_nonblocking(&file)?;
    Ok(DataDirLock { _file: file, path })
}

#[cfg(unix)]
fn lock_exclusive_nonblocking(file: &File) -> Result<(), LockError> {
    use std::os::fd::AsRawFd;
    // SAFETY:fd 在 `file` 存活期間有效;flock 不取得 fd 的所有權。
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EWOULDBLOCK) { Err(LockError::Busy) } else { Err(LockError::Io(err)) }
}

#[cfg(windows)]
fn lock_exclusive_nonblocking(file: &File) -> Result<(), LockError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx};
    use windows_sys::Win32::System::IO::OVERLAPPED;
    // SAFETY:handle 在 `file` 存活期間有效;OVERLAPPED 以零初始化表示自位移 0 起鎖定。
    let ok = unsafe {
        let mut ov: OVERLAPPED = std::mem::zeroed();
        LockFileEx(file.as_raw_handle(), LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &mut ov)
    };
    if ok != 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) { Err(LockError::Busy) } else { Err(LockError::Io(err)) }
}

/// serve 的前置檢查(spec 14.1 結束碼 1):試綁 `addr` 後立即關閉,**不 listen**——
/// 開始監聽之前不得有連線被接受(TOKEN_NOTICE 必須先於監聽寫出,spec 14.2.2)。
/// POSIX 與 Python 版相同(`SO_REUSEADDR` + `bind`);Windows 的 std 沒有「只綁不聽」,改用綁定後立即關閉的
/// `TcpListener`(期間極短;Windows 不設 `SO_REUSEADDR`,否則可能搶到他人的埠)。
pub fn probe_bind(addr: std::net::SocketAddrV4) -> io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY:所有指標指向本函式的區域變數;fd 在每條路徑都關閉。
        unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let one: libc::c_int = 1;
            let mut sa: libc::sockaddr_in = std::mem::zeroed();
            sa.sin_family = libc::AF_INET as libc::sa_family_t;
            sa.sin_port = addr.port().to_be();
            sa.sin_addr = libc::in_addr { s_addr: u32::from(*addr.ip()).to_be() };
            let rc = if libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_REUSEADDR,
                (&one as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            ) != 0
            {
                -1
            } else {
                libc::bind(fd, (&sa as *const libc::sockaddr_in).cast(), std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t)
            };
            let err = io::Error::last_os_error();
            libc::close(fd);
            if rc != 0 { Err(err) } else { Ok(()) }
        }
    }
    #[cfg(windows)]
    {
        std::net::TcpListener::bind(addr).map(drop)
    }
}

/// 原生訊息框(資訊圖示、只有「確定」)。Windows 用 `MessageBoxW`;其他平台寫到 stderr。
/// 桌面程式的單一實例提示(CHG-20261201-02 決策 13)用它,不必在桌面 crate 另加 `windows-sys` 相依。
pub fn message_box(title: &str, text: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MessageBoxW};
        let t: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let m: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY:兩個字串皆以 NUL 結尾;沒有擁有者視窗。
        unsafe {
            MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("{title}: {text}");
    }
}

/// POSIX:正常關閉後以 SIGTERM 結束自己(spec 14.1:shell 看到 143,`subprocess` 看到 −15)。
/// 先把處置改回預設(tokio 已裝 handler),再送出訊號;不會返回。
#[cfg(unix)]
pub fn exit_by_sigterm() -> ! {
    // SAFETY:只改本行程的訊號處置並對自己送訊號。
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_DFL);
        libc::raise(libc::SIGTERM);
    }
    // 理論上到不了;保底以 143 結束
    std::process::exit(143)
}

/// **僅供測試**(T9 L4 `win_exit.rs`):對 `pid` 所在的主控台送 Ctrl-C 或 Ctrl-Break。
/// 本行程暫時脫離自己的主控台、附加到目標主控台,先裝一個吞掉所有事件的 handler 保護自己,
/// 對整個主控台送事件,再脫離。目標必須有自己的主控台(例如以 `CREATE_NO_WINDOW` 啟動)。
#[cfg(windows)]
#[doc(hidden)]
pub fn send_console_ctrl(pid: u32, ctrl_break: bool) -> io::Result<()> {
    use windows_sys::Win32::System::Console::{
        AttachConsole, CTRL_BREAK_EVENT, CTRL_C_EVENT, FreeConsole, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler,
    };
    unsafe extern "system" fn swallow(_: u32) -> i32 {
        1
    }
    // SAFETY:僅呼叫主控台 API;handler 為靜態函式。
    unsafe {
        FreeConsole();
        if AttachConsole(pid) == 0 {
            return Err(io::Error::last_os_error());
        }
        SetConsoleCtrlHandler(Some(swallow), 1);
        let ok = GenerateConsoleCtrlEvent(if ctrl_break { CTRL_BREAK_EVENT } else { CTRL_C_EVENT }, 0);
        let err = io::Error::last_os_error();
        // 事件是非同步送達;稍等再脫離,避免脫離時自己的 handler 還沒處理完
        std::thread::sleep(std::time::Duration::from_millis(200));
        FreeConsole();
        if ok == 0 { Err(err) } else { Ok(()) }
    }
}

/// 兩個既存路徑是否指向同一個檔案或目錄(POSIX:裝置號 + inode;Windows:磁碟區序號 + 檔案索引)。
/// 會解開符號連結、junction、subst 磁碟與 8.3 短檔名;任一不存在或無法開啟時回傳 `Err`。
pub fn same_file(a: &Path, b: &Path) -> io::Result<bool> {
    Ok(file_identity(a)? == file_identity(b)?)
}

#[cfg(unix)]
fn file_identity(p: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(p)?;
    Ok((m.dev(), m.ino()))
}

#[cfg(windows)]
fn file_identity(p: &Path) -> io::Result<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetFileInformationByHandle,
    };
    // 目錄也要能開:FILE_FLAG_BACKUP_SEMANTICS;不要求任何存取權(access_mode 0)只為取得身分
    let f = OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(p)?;
    // SAFETY:handle 在 `f` 存活期間有效;info 由 API 填寫。
    let (ok, info) = unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        (GetFileInformationByHandle(f.as_raw_handle(), &mut info), info)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(info.dwVolumeSerialNumber), (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)))
}

/// 目前帳號的家目錄(POSIX:`getpwuid_r(getuid())` 的 `pw_dir`,不受 `$HOME` 覆寫影響)。
#[cfg(unix)]
pub fn account_home() -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0u8; 16 * 1024];
    // SAFETY:passwd 與 buf 由我們持有;getpwuid_r 只寫入 buf 範圍內;result 指向 pwd 或 NULL。
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let rc = libc::getpwuid_r(libc::getuid(), &mut pwd, buf.as_mut_ptr().cast(), buf.len(), &mut result);
        if rc != 0 || result.is_null() || pwd.pw_dir.is_null() {
            return None;
        }
        let dir = CStr::from_ptr(pwd.pw_dir).to_bytes();
        Some(PathBuf::from(OsStr::from_bytes(dir)))
    }
}

#[cfg(windows)]
pub fn account_home() -> Option<PathBuf> {
    known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Profile)
}

/// Windows:目前帳號的 `FOLDERID_LocalAppData`(不受環境變數 `LOCALAPPDATA` 覆寫影響)。
#[cfg(windows)]
pub fn local_app_data() -> Option<PathBuf> {
    known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData)
}

#[cfg(not(windows))]
pub fn local_app_data() -> Option<PathBuf> {
    None
}

/// Windows:路徑的 8.3 短檔名形式(`GetShortPathNameW`);磁碟區未產生短檔名時與原路徑相同。路徑必須存在。
#[cfg(windows)]
pub fn short_path_name(p: &Path) -> io::Result<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    let mut buf = vec![0u16; 32 * 1024];
    // SAFETY:wide 以 NUL 結尾;buf 長度如實傳入,API 只寫入其範圍內。
    let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])))
}

#[cfg(windows)]
fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    // SAFETY:成功時 path 指向以 NUL 結尾的 UTF-16 字串,由我們以 CoTaskMemFree 釋放(失敗時也要釋放)。
    unsafe {
        let mut path: windows_sys::core::PWSTR = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut path);
        let out = if hr >= 0 && !path.is_null() {
            let len = (0..).take_while(|&i| *path.add(i) != 0).count();
            Some(PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(path, len))))
        } else {
            None
        };
        CoTaskMemFree(path as *const _);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("spillway-platform-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn lock_is_exclusive_and_released_on_drop() {
        let d = tempdir("lock");
        let first = acquire_data_dir_lock(&d).expect("第一次取鎖");
        assert!(matches!(acquire_data_dir_lock(&d), Err(LockError::Busy)), "同行程第二次取鎖必須失敗");
        assert_eq!(first.path(), d.join(LOCK_FILENAME));
        drop(first);
        acquire_data_dir_lock(&d).expect("釋放後可再取得");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn lock_in_missing_directory_is_io_error() {
        let d = tempdir("missing").join("no-such-dir");
        assert!(matches!(acquire_data_dir_lock(&d), Err(LockError::Io(_))));
    }

    #[cfg(unix)]
    #[test]
    fn lock_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempdir("perm");
        let _l = acquire_data_dir_lock(&d).unwrap();
        let mode = std::fs::metadata(d.join(LOCK_FILENAME)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn same_file_sees_through_alternate_spellings() {
        let d = tempdir("same");
        let sub = d.join("Sub");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(same_file(&sub, &d.join("Sub").join(".")).unwrap());
        assert!(same_file(&sub, &d.join("Sub").join("..").join("Sub")).unwrap());
        assert!(!same_file(&sub, &d).unwrap());
        #[cfg(windows)]
        assert!(same_file(&sub, &d.join("SUB")).unwrap(), "Windows 不分大小寫");
        #[cfg(unix)]
        {
            let link = d.join("link");
            std::os::unix::fs::symlink(&sub, &link).unwrap();
            assert!(same_file(&sub, &link).unwrap(), "符號連結");
        }
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn account_home_exists() {
        let home = account_home().expect("帳號家目錄");
        assert!(home.is_dir(), "{home:?}");
    }

    #[cfg(windows)]
    #[test]
    fn local_app_data_is_known_folder() {
        let p = local_app_data().expect("FOLDERID_LocalAppData");
        assert!(p.is_dir());
        assert!(p.ends_with(r"AppData\Local"), "{p:?}");
    }
}

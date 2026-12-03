//! 認證管理員(CHG-20261201-02 T11;決策 9;spec 2.1.3)。
//!
//! `credential_ref` 的 `keyring:服務:帳號` 形式:服務不可含 `:` 且不可為空,帳號是第二個 `:` 之後的全部(可含 `:`),
//! 不可為空(與 Python `spillway.credentials` 的 `keyring:([^:]+):(.+)` 相同)。
//!
//! 存放格式採決策 9 命名 A,與 Python `keyring` 25.7 的 Windows 後端(`WinVaultKeyring`)相同,兩邊互讀:
//! - 類型 `CRED_TYPE_GENERIC`;值以 UTF-16LE(無 BOM)寫入,讀取時先試 UTF-16 再退 UTF-8。
//! - 讀取:先讀 TargetName `<服務>`,其 UserName 等於帳號才採用;否則讀 `<帳號>@<服務>`。
//! - 寫入:`<服務>` 已有項目時,先把它原樣搬到 `<該項目的帳號>@<服務>`,再把新值寫到 `<服務>`。
//! - 刪除:`<服務>` 與 `<帳號>@<服務>` 中 UserName 等於帳號者都刪除。
//!
//! 演算法寫一次(`KeyringStore`),底下接記憶體(`MemoryCredentials`,測試與非 Windows)或 Windows
//! `Cred*`(`WindowsCredentials`)。錯誤訊息與 `Debug` 不含秘密值,也不回顯參照字串。

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::Secret;

pub const KEYRING_PREFIX: &str = "keyring:";

/// 已解析的 `keyring:服務:帳號`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyringRef {
    pub service: String,
    pub account: String,
}

/// 參照格式錯誤。訊息不回顯參照本體(格式錯誤的參照可能就是誤貼的金鑰)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefError {
    NotKeyring,
    MissingService,
    MissingAccount,
}

impl std::fmt::Display for RefError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RefError::NotKeyring => "credential_ref 不是 keyring:服務:帳號 形式",
            RefError::MissingService => "keyring 參照缺服務名",
            RefError::MissingAccount => "keyring 參照缺帳號",
        })
    }
}

impl std::error::Error for RefError {}

impl KeyringRef {
    pub fn parse(r: &str) -> Result<Self, RefError> {
        let rest = r.strip_prefix(KEYRING_PREFIX).ok_or(RefError::NotKeyring)?;
        let (service, account) = rest.split_once(':').ok_or(RefError::MissingAccount)?;
        if service.is_empty() {
            return Err(RefError::MissingService);
        }
        if account.is_empty() {
            return Err(RefError::MissingAccount);
        }
        Ok(KeyringRef { service: service.to_owned(), account: account.to_owned() })
    }

    /// 主要 TargetName:`<服務>`。
    pub fn primary_target(&self) -> &str {
        &self.service
    }

    /// 同服務多帳號時的 TargetName:`<帳號>@<服務>`。
    pub fn compound_target(&self) -> String {
        compound(&self.account, &self.service)
    }
}

fn compound(account: &str, service: &str) -> String {
    format!("{account}@{service}")
}

/// 認證管理員操作失敗;只帶系統錯誤碼。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredError {
    /// 作業系統錯誤碼(Windows `GetLastError`)。
    Os(i32),
    /// 讀到的值無法解碼為 UTF-16 或 UTF-8。
    Undecodable,
    /// 值過長(Windows 上限 2560 位元組)。
    TooLarge,
}

impl std::fmt::Display for CredError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CredError::Os(code) => write!(f, "認證管理員操作失敗(系統錯誤碼 {code})"),
            CredError::Undecodable => f.write_str("認證管理員中的值無法解碼"),
            CredError::TooLarge => f.write_str("憑證值過長"),
        }
    }
}

impl std::error::Error for CredError {}

/// 依 TargetName 讀寫的原始項目:(UserName, CredentialBlob)。
pub trait RawCredentials: Send + Sync {
    fn read(&self, target: &str) -> Result<Option<(String, Vec<u8>)>, CredError>;
    fn write(&self, target: &str, user: &str, blob: &[u8]) -> Result<(), CredError>;
    /// 不存在時也成功。
    fn remove(&self, target: &str) -> Result<(), CredError>;
}

/// `keyring:` 參照的讀寫(決策 9 命名 A)。
pub trait CredentialStore: Send + Sync {
    fn get(&self, r: &KeyringRef) -> Result<Option<Secret>, CredError>;
    fn set(&self, r: &KeyringRef, value: &Secret) -> Result<(), CredError>;
    /// 有刪到任何項目時回 true。
    fn delete(&self, r: &KeyringRef) -> Result<bool, CredError>;
}

/// 值的編碼:UTF-16LE,無 BOM(與 pywin32 `CredWrite` 寫入 `str` 相同)。
pub fn encode_value(value: &str) -> Vec<u8> {
    value.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// 值的解碼:先 UTF-16(去掉 BOM),失敗退 UTF-8(與 Python `DecodingCredential.value` 相同)。
pub fn decode_value(blob: &[u8]) -> Result<String, CredError> {
    if blob.len().is_multiple_of(2) {
        let mut units: Vec<u16> = blob.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        if units.first() == Some(&0xFEFF) {
            units.remove(0);
        }
        let decoded = String::from_utf16(&units);
        units.fill(0);
        if let Ok(s) = decoded {
            return Ok(s);
        }
    }
    String::from_utf8(blob.to_vec()).map_err(|_| CredError::Undecodable)
}

/// 命名 A 的演算法,接任何 `RawCredentials`。
pub struct KeyringStore<R: RawCredentials>(pub R);

impl<R: RawCredentials> KeyringStore<R> {
    fn resolve(&self, r: &KeyringRef) -> Result<Option<Vec<u8>>, CredError> {
        match self.0.read(r.primary_target())? {
            Some((user, blob)) if user == r.account => Ok(Some(blob)),
            _ => Ok(self.0.read(&r.compound_target())?.map(|(_, blob)| blob)),
        }
    }
}

impl<R: RawCredentials> CredentialStore for KeyringStore<R> {
    fn get(&self, r: &KeyringRef) -> Result<Option<Secret>, CredError> {
        let Some(mut blob) = self.resolve(r)? else { return Ok(None) };
        let value = decode_value(&blob);
        blob.fill(0);
        value.map(|v| Some(Secret::new(v)))
    }

    fn set(&self, r: &KeyringRef, value: &Secret) -> Result<(), CredError> {
        if let Some((existing_user, mut existing_blob)) = self.0.read(r.primary_target())? {
            // 與 keyring 相同:既有項目(不論帳號是否相同)先搬到 `<既有帳號>@<服務>`
            let moved = self.0.write(&compound(&existing_user, &r.service), &existing_user, &existing_blob);
            existing_blob.fill(0);
            moved?;
        }
        let mut blob = encode_value(value.expose());
        let written = self.0.write(r.primary_target(), &r.account, &blob);
        blob.fill(0);
        written
    }

    fn delete(&self, r: &KeyringRef) -> Result<bool, CredError> {
        let mut deleted = false;
        for target in [r.primary_target().to_owned(), r.compound_target()] {
            if let Some((user, mut blob)) = self.0.read(&target)? {
                blob.fill(0);
                if user == r.account {
                    self.0.remove(&target)?;
                    deleted = true;
                }
            }
        }
        Ok(deleted)
    }
}

/// 記憶體實作(測試、非 Windows、GUI 無頭測試)。
#[derive(Default)]
pub struct MemoryCredentials(Mutex<BTreeMap<String, (String, Vec<u8>)>>);

impl MemoryCredentials {
    /// 目前存在的 TargetName(測試用)。
    pub fn targets(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect()
    }
}

impl RawCredentials for MemoryCredentials {
    fn read(&self, target: &str) -> Result<Option<(String, Vec<u8>)>, CredError> {
        Ok(self.0.lock().unwrap_or_else(|e| e.into_inner()).get(target).cloned())
    }
    fn write(&self, target: &str, user: &str, blob: &[u8]) -> Result<(), CredError> {
        if blob.len() > MAX_BLOB {
            return Err(CredError::TooLarge);
        }
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(target.to_owned(), (user.to_owned(), blob.to_vec()));
        Ok(())
    }
    fn remove(&self, target: &str) -> Result<(), CredError> {
        if let Some((_, mut blob)) = self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(target) {
            blob.fill(0);
        }
        Ok(())
    }
}

/// Windows `CRED_MAX_CREDENTIAL_BLOB_SIZE`(5 × 512 位元組)。
pub const MAX_BLOB: usize = 5 * 512;

/// Windows 認證管理員(`CredReadW` / `CredWriteW` / `CredDeleteW`,`CRED_TYPE_GENERIC`,`CRED_PERSIST_LOCAL_MACHINE`)。
#[cfg(windows)]
#[derive(Default)]
pub struct WindowsCredentials;

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(windows)]
impl RawCredentials for WindowsCredentials {
    fn read(&self, target: &str) -> Result<Option<(String, Vec<u8>)>, CredError> {
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
        use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW};
        let t = wide(target);
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY:t 以 NUL 結尾;成功時 p 指向系統配置的 CREDENTIALW,讀完以 CredFree 釋放。
        unsafe {
            if CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) == 0 {
                let code = GetLastError();
                return if code == ERROR_NOT_FOUND { Ok(None) } else { Err(CredError::Os(code as i32)) };
            }
            let c = &*p;
            let user = if c.UserName.is_null() {
                String::new()
            } else {
                let len = (0..).take_while(|&i| *c.UserName.add(i) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(c.UserName, len))
            };
            let blob = if c.CredentialBlob.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
            };
            CredFree(p as *const _);
            Ok(Some((user, blob)))
        }
    }

    fn write(&self, target: &str, user: &str, blob: &[u8]) -> Result<(), CredError> {
        use windows_sys::Win32::Foundation::GetLastError;
        use windows_sys::Win32::Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
        };
        if blob.len() > MAX_BLOB {
            return Err(CredError::TooLarge);
        }
        let mut t = wide(target);
        let mut u = wide(user);
        let mut comment = wide("Stored by spillway");
        let mut data = blob.to_vec();
        // SAFETY:所有指標指向本函式持有、存活到 CredWriteW 返回的緩衝區。
        let ok = unsafe {
            let mut cred: CREDENTIALW = std::mem::zeroed();
            cred.Type = CRED_TYPE_GENERIC;
            cred.TargetName = t.as_mut_ptr();
            cred.Comment = comment.as_mut_ptr();
            cred.CredentialBlobSize = data.len() as u32;
            cred.CredentialBlob = data.as_mut_ptr();
            cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
            cred.UserName = u.as_mut_ptr();
            CredWriteW(&cred, 0)
        };
        data.fill(0);
        if ok == 0 {
            // SAFETY:讀取本執行緒的最後錯誤碼。
            return Err(CredError::Os(unsafe { GetLastError() } as i32));
        }
        Ok(())
    }

    fn remove(&self, target: &str) -> Result<(), CredError> {
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
        use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
        let t = wide(target);
        // SAFETY:t 以 NUL 結尾。
        unsafe {
            if CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0) == 0 {
                let code = GetLastError();
                if code != ERROR_NOT_FOUND {
                    return Err(CredError::Os(code as i32));
                }
            }
        }
        Ok(())
    }
}

/// 這個平台的預設認證管理員:Windows 為系統的認證管理員;其他平台沒有(回 None)。
#[cfg(windows)]
pub fn system_store() -> Option<KeyringStore<WindowsCredentials>> {
    Some(KeyringStore(WindowsCredentials))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kr(s: &str) -> KeyringRef {
        KeyringRef::parse(s).unwrap()
    }

    #[test]
    fn parse_rules_match_python() {
        assert_eq!(kr("keyring:spillway:deepseek"), KeyringRef { service: "spillway".into(), account: "deepseek".into() });
        assert_eq!(kr("keyring:svc:a:b:c").account, "a:b:c", "帳號可含冒號");
        assert_eq!(kr("keyring:服務:帳號"), KeyringRef { service: "服務".into(), account: "帳號".into() });
        assert_eq!(kr("keyring:s:line1\nline2").account, "line1\nline2");
        assert_eq!(KeyringRef::parse("keyring:svc"), Err(RefError::MissingAccount));
        assert_eq!(KeyringRef::parse("keyring:svc:"), Err(RefError::MissingAccount));
        assert_eq!(KeyringRef::parse("keyring::acct"), Err(RefError::MissingService));
        assert_eq!(KeyringRef::parse("keyring:"), Err(RefError::MissingAccount));
        assert_eq!(KeyringRef::parse(""), Err(RefError::NotKeyring));
        assert_eq!(KeyringRef::parse("env:X"), Err(RefError::NotKeyring));
        assert_eq!(KeyringRef::parse("KEYRING:s:a"), Err(RefError::NotKeyring));
        let r = kr("keyring:svc:user@host");
        assert_eq!((r.primary_target(), r.compound_target().as_str()), ("svc", "user@host@svc"));
    }

    #[test]
    fn errors_do_not_echo_input() {
        let secretish = "keyring::sk-REALKEY-123";
        let e = KeyringRef::parse(secretish).unwrap_err();
        assert!(!format!("{e} {e:?}").contains("sk-REALKEY"));
        for e in [CredError::Os(5), CredError::Undecodable, CredError::TooLarge] {
            assert!(!format!("{e} {e:?}").contains("sk-"));
        }
    }

    #[test]
    fn value_encoding_matches_pywin32() {
        assert_eq!(encode_value("Ab"), vec![b'A', 0, b'b', 0]);
        assert_eq!(decode_value(&encode_value("金鑰 sk-1")).unwrap(), "金鑰 sk-1");
        assert_eq!(decode_value(&[0xFF, 0xFE, b'x', 0]).unwrap(), "x", "去掉 BOM");
        assert_eq!(decode_value(b"abc").unwrap(), "abc", "奇數長度退 UTF-8");
        assert!(decode_value(&[0x00, 0xD8]).is_err(), "孤立代理字元且非 UTF-8");
        assert!(decode_value(&[0xFF, 0xFF, 0xFF]).is_err());
    }

    /// L2:同一組 trait 測試(寫入 → 讀出 → 刪除 → 讀出為不存在,含同服務多帳號)。
    pub(crate) fn exercise(store: &dyn CredentialStore, service: &str) {
        let a = kr(&format!("keyring:{service}:alice"));
        let b = kr(&format!("keyring:{service}:bob"));
        assert!(store.get(&a).unwrap().is_none());
        store.set(&a, &Secret::new("sk-fake-alice".into())).unwrap();
        assert_eq!(store.get(&a).unwrap().unwrap().expose(), "sk-fake-alice");
        // 同服務第二個帳號:alice 搬到 alice@<服務>,兩者都讀得到
        store.set(&b, &Secret::new("sk-fake-bob".into())).unwrap();
        assert_eq!(store.get(&a).unwrap().unwrap().expose(), "sk-fake-alice");
        assert_eq!(store.get(&b).unwrap().unwrap().expose(), "sk-fake-bob");
        // 覆寫
        store.set(&b, &Secret::new("sk-fake-bob2".into())).unwrap();
        assert_eq!(store.get(&b).unwrap().unwrap().expose(), "sk-fake-bob2");
        assert!(store.delete(&a).unwrap());
        assert!(store.get(&a).unwrap().is_none());
        assert!(!store.delete(&a).unwrap(), "再刪一次:沒有項目");
        assert!(store.delete(&b).unwrap());
        assert!(store.get(&b).unwrap().is_none());
        let long = Secret::new("x".repeat(MAX_BLOB));
        assert_eq!(store.set(&a, &long).unwrap_err(), CredError::TooLarge);
    }

    #[test]
    fn memory_store_passes_shared_suite_and_uses_keyring_targets() {
        let store = KeyringStore(MemoryCredentials::default());
        exercise(&store, "svc");
        // TargetName 佈局:先寫 alice 再寫 bob 後,alice 在 alice@svc、bob 在 svc
        let s = KeyringStore(MemoryCredentials::default());
        s.set(&kr("keyring:svc:alice"), &Secret::new("1".into())).unwrap();
        s.set(&kr("keyring:svc:bob"), &Secret::new("2".into())).unwrap();
        assert_eq!(s.0.targets(), vec!["alice@svc".to_string(), "svc".to_string()]);
        assert_eq!(s.0.read("svc").unwrap().unwrap().0, "bob");
    }

    #[cfg(windows)]
    #[test]
    fn windows_store_passes_shared_suite_with_test_prefix() {
        // 只用 spillway-test-<隨機> 服務名(服務名不可含 `:`,故 T11 寫的 `spillway-test:` 前綴改為 `-`);
        // 結束時把可能殘留的 TargetName 一律刪除
        let nonce = format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
        let service = format!("spillway-test-{nonce}");
        let raw = WindowsCredentials;
        let cleanup = |raw: &WindowsCredentials| {
            for t in [service.clone(), format!("alice@{service}"), format!("bob@{service}")] {
                let _ = raw.remove(&t);
            }
        };
        let result = std::panic::catch_unwind(|| exercise(&KeyringStore(WindowsCredentials), &service));
        cleanup(&raw);
        if let Err(p) = result {
            std::panic::resume_unwind(p);
        }
        for t in [service.clone(), format!("alice@{service}"), format!("bob@{service}")] {
            assert!(raw.read(&t).unwrap().is_none(), "殘留 {t}");
        }
    }

    /// 擁有者手動(L4,決策 9 命名 A):先在 Windows 以 Python keyring 寫入
    /// `python -c "import keyring; keyring.set_password('spillway-l4', 'probe', 'sk-fake-l4')"`,
    /// 再執行本測試讀出,最後以 `keyring.delete_password('spillway-l4', 'probe')` 刪除。
    #[cfg(windows)]
    #[test]
    #[ignore = "讀取擁有者以 Python keyring 寫入的真實項目;擁有者手動執行"]
    fn real_python_keyring_entry_is_readable() {
        let store = system_store().unwrap();
        let v = store.get(&kr("keyring:spillway-l4:probe")).unwrap().expect("找不到 Python keyring 寫入的項目");
        assert_eq!(v.expose(), "sk-fake-l4");
    }
}

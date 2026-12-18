//! `desktop.json`(資料目錄內;CHG-20261201-02 決策 12 的檔案位置):桌面程式自己的偏好。
//!
//! - 缺檔:用預設值。
//! - 未知欄位:讀入後原樣保留,寫回時一併寫出(之後版本新增的欄位不會被舊版刪掉)。
//! - 毀損(不是 JSON 物件或欄位型別錯):用預設值,並標記為毀損;之後一律**不覆寫原檔**(使用者可自行檢查或刪除)。
//! - 寫入先寫暫存檔再改名,避免寫到一半留下截斷的檔案。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "desktop.json";

/// 整數設定的範圍與預設值。
pub struct Range {
    pub min: u32,
    pub max: u32,
    pub default: u32,
}

/// `log_retention_days`、`log_max_file_mb`(CHG-20261207-05 決策 7;D-8 讀取)。
pub const LOG_DAYS: Range = Range { min: 1, max: 365, default: 14 };
pub const LOG_FILE_MB: Range = Range { min: 1, max: 100, default: 10 };

impl Range {
    /// 型別不符或超出範圍時取預設值:單一日誌設定寫錯,不該讓整個檔案被當成毀損。
    fn read<'de, D: serde::Deserializer<'de>>(&self, d: D) -> Result<u32, D::Error> {
        let v = serde_json::Value::deserialize(d)?.as_u64();
        Ok(v.and_then(|v| u32::try_from(v).ok()).filter(|v| (self.min..=self.max).contains(v)).unwrap_or(self.default))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopSettings {
    /// 側欄摺疊成只剩圖示(mockup 預設摺疊)。
    pub sidebar_collapsed: bool,
    /// 上次所在的頁面(`view::Page::key`)。
    pub last_page: String,
    /// 關閉主視窗時縮到系統匣(spec 10.7.1;D-6 可調)。
    pub close_to_tray: bool,
    /// 閘道埠號。
    pub port: u16,
    /// 日誌保存天數。
    #[serde(deserialize_with = "log_days")]
    pub log_retention_days: u32,
    /// 日誌單檔大小上限(MB)。
    #[serde(deserialize_with = "log_file_mb")]
    pub log_max_file_mb: u32,
    /// 成員額度偏低時通知(尚無通知功能,只保存值)。
    pub low_quota_notify: bool,
    /// 不認得的欄位,原樣保留。
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

fn log_days<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    LOG_DAYS.read(d)
}

fn log_file_mb<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    LOG_FILE_MB.read(d)
}

impl Default for DesktopSettings {
    fn default() -> Self {
        DesktopSettings {
            sidebar_collapsed: true,
            last_page: "overview".to_owned(),
            close_to_tray: true,
            port: 8787,
            log_retention_days: LOG_DAYS.default,
            log_max_file_mb: LOG_FILE_MB.default,
            low_quota_notify: true,
            extra: serde_json::Map::new(),
        }
    }
}

impl DesktopSettings {
    /// 日誌寫入端用的保存設定(CHG-20261218-01 決策 6:啟動時與設定儲存後套用)。
    pub fn log_policy(&self) -> spillway_core::store::logs::LogPolicy {
        spillway_core::store::logs::LogPolicy {
            retention_days: self.log_retention_days,
            max_file_bytes: u64::from(self.log_max_file_mb) * 1024 * 1024,
        }
    }
}

/// 讀檔結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Missing,
    Loaded,
    /// 原檔毀損:值為預設,且不再寫回。
    Corrupt,
}

#[derive(Debug)]
pub struct SettingsFile {
    pub path: PathBuf,
    pub values: DesktopSettings,
    pub origin: Origin,
}

impl SettingsFile {
    pub fn load(data_dir: &Path) -> SettingsFile {
        let path = data_dir.join(FILE_NAME);
        let (values, origin) = match std::fs::read(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (DesktopSettings::default(), Origin::Missing),
            Err(_) => (DesktopSettings::default(), Origin::Corrupt),
            Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(v @ serde_json::Value::Object(_)) => match serde_json::from_value::<DesktopSettings>(v) {
                    Ok(s) => (s, Origin::Loaded),
                    Err(_) => (DesktopSettings::default(), Origin::Corrupt),
                },
                _ => (DesktopSettings::default(), Origin::Corrupt),
            },
        };
        SettingsFile { path, values, origin }
    }

    /// 寫回;原檔毀損時不寫(回 Ok(false))。
    pub fn save(&self) -> std::io::Result<bool> {
        if self.origin == Origin::Corrupt {
            return Ok(false);
        }
        let mut text = serde_json::to_string_pretty(&self.values).map_err(std::io::Error::other)?;
        text.push('\n');
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("spillway-desktop-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn missing_file_uses_defaults_and_save_creates_it() {
        let d = tmp("missing");
        let mut f = SettingsFile::load(&d);
        assert_eq!((f.origin.clone(), f.values.clone()), (Origin::Missing, DesktopSettings::default()));
        f.values.last_page = "ledger".into();
        assert!(f.save().unwrap());
        let again = SettingsFile::load(&d);
        assert_eq!((again.origin, again.values.last_page.as_str()), (Origin::Loaded, "ledger"));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn unknown_fields_are_kept_on_save() {
        let d = tmp("unknown");
        std::fs::write(d.join(FILE_NAME), r#"{"port": 9000, "future_flag": {"a": [1, 2]}, "theme": "dark"}"#).unwrap();
        let mut f = SettingsFile::load(&d);
        assert_eq!(f.origin, Origin::Loaded);
        assert_eq!(f.values.port, 9000);
        assert!(f.values.sidebar_collapsed, "缺的欄位取預設");
        f.values.sidebar_collapsed = false;
        f.save().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join(FILE_NAME)).unwrap()).unwrap();
        assert_eq!(v["future_flag"], serde_json::json!({"a": [1, 2]}));
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["sidebar_collapsed"], false);
        std::fs::remove_dir_all(&d).ok();
    }

    /// 舊檔沒有日誌設定時取預設;寫錯的日誌設定不影響其他欄位。
    #[test]
    fn log_settings_fall_back_one_by_one() {
        let d = tmp("log-keys");
        for (text, days, mb) in [
            (r#"{"port": 9000}"#, 14, 10),
            (r#"{"port": 9000, "log_retention_days": 365, "log_max_file_mb": 1}"#, 365, 1),
            (r#"{"port": 9000, "log_retention_days": 366, "log_max_file_mb": 100}"#, 14, 100),
            (r#"{"port": 9000, "log_retention_days": -1, "log_max_file_mb": "5"}"#, 14, 10),
            (r#"{"port": 9000, "log_retention_days": 1, "log_max_file_mb": null}"#, 1, 10),
        ] {
            std::fs::write(d.join(FILE_NAME), text).unwrap();
            let f = SettingsFile::load(&d);
            assert_eq!(f.origin, Origin::Loaded, "{text}");
            let v = &f.values;
            assert_eq!((v.port, v.log_retention_days, v.log_max_file_mb), (9000, days, mb), "{text}");
        }
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn corrupt_file_falls_back_and_is_never_overwritten() {
        let d = tmp("corrupt");
        for bad in [&b"{not json"[..], b"[1,2]", br#"{"port": "abc"}"#, b"\xff\xfe"] {
            std::fs::write(d.join(FILE_NAME), bad).unwrap();
            let mut f = SettingsFile::load(&d);
            assert_eq!(f.origin, Origin::Corrupt, "{bad:?}");
            assert_eq!(f.values, DesktopSettings::default());
            f.values.last_page = "logs".into();
            assert!(!f.save().unwrap());
            assert_eq!(std::fs::read(d.join(FILE_NAME)).unwrap(), bad, "原檔不得被覆寫");
        }
        std::fs::remove_dir_all(&d).ok();
    }
}

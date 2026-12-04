//! 測試控制開關與啟動期旋鈕(spec 13.1、13.2;與 Python `cli._read_test_control` 相同)。
//! 只讀呼叫端給的環境查詢函式,不直接讀 `std::env`,方便測試。

use time::OffsetDateTime;

use crate::clock::parse_time;

pub const CONTROL_ENV: &str = "SPILLWAY_TEST_CONTROL";
pub const START_TIME_ENV: &str = "SPILLWAY_TEST_START_TIME";
pub const RNG_SEED_ENV: &str = "SPILLWAY_TEST_RNG_SEED";
pub const ADAPTER_PATHS_ENV: &str = "SPILLWAY_TEST_ADAPTER_PATHS";
pub const RETENTION_POLL_ENV: &str = "SPILLWAY_TEST_RETENTION_POLL_SECONDS";
pub const RETENTION_STEPPED_ENV: &str = "SPILLWAY_TEST_RETENTION_STEPPED";
pub const NO_TOKEN_ENV: &str = "SPILLWAY_TEST_NO_TOKEN";
pub const LOG_LEVEL_ENV: &str = "SPILLWAY_TEST_LOG_LEVEL";
/// 13.2 表的順序(「已忽略測試旋鈕」行依此順序列名)。
pub const KNOB_ENVS: [&str; 7] =
    [START_TIME_ENV, RNG_SEED_ENV, ADAPTER_PATHS_ENV, RETENTION_POLL_ENV, RETENTION_STEPPED_ENV, NO_TOKEN_ENV, LOG_LEVEL_ENV];
/// 13.2.2 的例外:不受 CONTROL 限制。
pub const GRACEFUL_TIMEOUT_ENV: &str = "SPILLWAY_TEST_GRACEFUL_TIMEOUT";

pub const CONTROL_WARNING: &str =
    "spillway: 警告:測試控制介面已開啟(SPILLWAY_TEST_CONTROL=1),/__test__/* 可改寫狀態;僅供測試,正式使用請勿設定";
pub const KNOBS_IGNORED_PREFIX: &str = "spillway: 未設 SPILLWAY_TEST_CONTROL=1,已忽略測試旋鈕: ";
pub const LOG_LEVELS: [&str; 2] = ["DEBUG", "INFO"];

/// `SPILLWAY_TEST_CONTROL=1` 時解析出的旋鈕。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TestControl {
    pub start_time: Option<OffsetDateTime>,
    pub rng_seed: Option<i64>,
    /// Python 版專屬(15.11);Rust 版接受但不使用。
    pub adapter_paths: Vec<String>,
    pub retention_poll_seconds: Option<f64>,
    pub retention_stepped: bool,
    pub no_token: bool,
    pub log_level: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Knobs {
    /// 未開啟;`ignored` 為有設定(非空)的旋鈕名稱,呼叫端印 13.2.1 的一行。
    Off { ignored: Vec<&'static str> },
    On(TestControl),
}

impl Knobs {
    /// 13.2.1 的那一行;沒有被忽略的旋鈕時為 None。
    pub fn ignored_line(&self) -> Option<String> {
        match self {
            Knobs::Off { ignored } if !ignored.is_empty() => Some(format!("{KNOBS_IGNORED_PREFIX}{}", ignored.join(", "))),
            _ => None,
        }
    }
}

fn all_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// 讀開關與旋鈕;值不合法時回錯誤訊息(只含變數名與原因,不含值)。空字串等同未設定。
pub fn read_test_control(get: impl Fn(&str) -> Option<String>) -> Result<Knobs, String> {
    let val = |name: &str| get(name).filter(|v| !v.is_empty());
    if get(CONTROL_ENV).as_deref() != Some("1") {
        return Ok(Knobs::Off { ignored: KNOB_ENVS.iter().copied().filter(|n| val(n).is_some()).collect() });
    }
    let mut tc = TestControl::default();
    if let Some(raw) = val(START_TIME_ENV) {
        tc.start_time = Some(parse_time(&raw).ok_or_else(|| format!("{START_TIME_ENV} 必須是 YYYY-MM-DDTHH:MM:SSZ"))?);
    }
    if let Some(raw) = val(RNG_SEED_ENV) {
        let body = raw.strip_prefix('-').unwrap_or(&raw);
        let parsed = if all_ascii_digits(body) { raw.parse::<i64>().ok() } else { None };
        tc.rng_seed = Some(parsed.ok_or_else(|| format!("{RNG_SEED_ENV} 必須是 -2^63 到 2^63-1 的十進位整數"))?);
    }
    if let Some(raw) = val(RETENTION_POLL_ENV) {
        let ok = match raw.split_once('.') {
            Some((a, b)) => all_ascii_digits(a) && all_ascii_digits(b),
            None => all_ascii_digits(&raw),
        };
        let v = if ok { raw.parse::<f64>().ok() } else { None };
        match v {
            Some(v) if v.is_finite() && v > 0.0 => tc.retention_poll_seconds = Some(v),
            _ => return Err(format!("{RETENTION_POLL_ENV} 必須是正的十進位數(秒)")),
        }
    }
    if let Some(raw) = val(LOG_LEVEL_ENV) {
        if !LOG_LEVELS.contains(&raw.as_str()) {
            return Err(format!("{LOG_LEVEL_ENV} 只接受 {}", LOG_LEVELS.join("、")));
        }
        tc.log_level = Some(raw);
    }
    tc.adapter_paths = get(ADAPTER_PATHS_ENV)
        .unwrap_or_default()
        .split(if cfg!(windows) { ';' } else { ':' })
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    let flag = |name: &str| -> Result<bool, String> {
        match val(name) {
            None => Ok(false),
            Some(v) if v == "1" => Ok(true),
            Some(_) => Err(format!("{name} 只接受 1")),
        }
    };
    tc.retention_stepped = flag(RETENTION_STEPPED_ENV)?;
    tc.no_token = flag(NO_TOKEN_ENV)?;
    Ok(Knobs::On(tc))
}

/// 13.2.2 `SPILLWAY_TEST_GRACEFUL_TIMEOUT`(秒):與 Python `float()` 相同接受前後空白、指數與 `inf`;
/// 不是數字或 ≤ 0 時忽略(None)。`inf` 等同不設上限。
pub fn graceful_timeout(raw: Option<&str>) -> Option<std::time::Duration> {
    let v: f64 = raw?.trim().parse().ok()?;
    if v.is_nan() || v <= 0.0 {
        return None;
    }
    Some(std::time::Duration::try_from_secs_f64(v).unwrap_or(std::time::Duration::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn read(pairs: &[(&str, &str)]) -> Result<Knobs, String> {
        let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        read_test_control(|k| m.get(k).cloned())
    }

    #[test]
    fn off_lists_only_non_empty_knobs_in_table_order() {
        let k = read(&[(NO_TOKEN_ENV, "1"), (START_TIME_ENV, "x"), (RETENTION_POLL_ENV, ""), (CONTROL_ENV, "true")]).unwrap();
        assert_eq!(k.ignored_line().unwrap(), format!("{KNOBS_IGNORED_PREFIX}{START_TIME_ENV}, {NO_TOKEN_ENV}"));
        for v in ["0", "", " 1", "1 ", "01", "+1", "１", "true"] {
            assert!(matches!(read(&[(CONTROL_ENV, v)]).unwrap(), Knobs::Off { .. }), "{v:?}");
        }
        assert_eq!(read(&[]).unwrap().ignored_line(), None);
    }

    #[test]
    fn valid_values() {
        let k = read(&[
            (CONTROL_ENV, "1"),
            (START_TIME_ENV, "2026-11-01T12:00:00Z"),
            (RNG_SEED_ENV, "-9223372036854775808"),
            (RETENTION_POLL_ENV, "0.5"),
            (RETENTION_STEPPED_ENV, "1"),
            (NO_TOKEN_ENV, "1"),
            (LOG_LEVEL_ENV, "INFO"),
        ])
        .unwrap();
        let Knobs::On(tc) = k else { panic!() };
        assert_eq!(tc.rng_seed, Some(i64::MIN));
        assert_eq!(tc.retention_poll_seconds, Some(0.5));
        assert!(tc.retention_stepped && tc.no_token);
        assert_eq!(tc.log_level.as_deref(), Some("INFO"));
    }

    #[test]
    fn invalid_values_name_the_variable_but_not_the_value() {
        for (name, value) in [
            (RNG_SEED_ENV, "12x34"),
            (RNG_SEED_ENV, "+5"),
            (RNG_SEED_ENV, "9223372036854775808"),
            (RNG_SEED_ENV, "--5"),
            (START_TIME_ENV, "2026-11-01 12:00:00"),
            (RETENTION_POLL_ENV, "1e3"),
            (RETENTION_POLL_ENV, "inf"),
            (RETENTION_POLL_ENV, "0"),
            (RETENTION_POLL_ENV, "-1"),
            (RETENTION_POLL_ENV, "1."),
            (RETENTION_POLL_ENV, "1_0"),
            (LOG_LEVEL_ENV, "debug"),
            (RETENTION_STEPPED_ENV, "true"),
            (NO_TOKEN_ENV, "true"),
        ] {
            let e = read(&[(CONTROL_ENV, "1"), (name, value)]).unwrap_err();
            assert!(e.contains(name), "{name}: {e}");
            assert!(!e.replace(name, "").contains(value), "{name}={value}: {e}");
        }
    }

    #[test]
    fn graceful_timeout_grammar() {
        use std::time::Duration;
        assert_eq!(graceful_timeout(Some("3.0")), Some(Duration::from_secs(3)));
        assert_eq!(graceful_timeout(Some(" 1e1 ")), Some(Duration::from_secs(10)));
        assert_eq!(graceful_timeout(Some("inf")), Some(Duration::MAX));
        for bad in [None, Some(""), Some("0"), Some("-1"), Some("abc"), Some("nan")] {
            assert_eq!(graceful_timeout(bad), None, "{bad:?}");
        }
    }
}

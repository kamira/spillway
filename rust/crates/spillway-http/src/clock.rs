//! 時鐘與時間文法(spec 2.1.2、13.3.2、13.4.1)。
//!
//! 時間一律 `YYYY-MM-DDTHH:MM:SSZ`(UTC、到秒、ASCII 數字、每欄位數固定)。可表示範圍寫死為
//! `0001-01-01T00:00:00Z` 到 `9999-12-31T23:59:59Z`(與 Python `datetime` 相同;CHG-20261108-01 AM-13);
//! 推進後超出時呼叫端回 422。

use std::sync::Mutex;

use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};

pub const MIN_YEAR: i32 = 1;
pub const MAX_YEAR: i32 = 9999;

/// 解析 `YYYY-MM-DDTHH:MM:SSZ`;格式不符、不存在的日期或超出範圍時為 None。
pub fn parse_time(s: &str) -> Option<OffsetDateTime> {
    let b = s.as_bytes();
    if b.len() != 20 {
        return None;
    }
    let digits = |r: std::ops::Range<usize>| -> Option<u32> {
        let mut v = 0u32;
        for &c in &b[r] {
            if !c.is_ascii_digit() {
                return None;
            }
            v = v * 10 + u32::from(c - b'0');
        }
        Some(v)
    };
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' || b[19] != b'Z' {
        return None;
    }
    let year = digits(0..4)? as i32;
    let month = Month::try_from(u8::try_from(digits(5..7)?).ok()?).ok()?;
    let day = u8::try_from(digits(8..10)?).ok()?;
    let (h, m, sec) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
    if year < MIN_YEAR {
        return None;
    }
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let time = Time::from_hms(u8::try_from(h).ok()?, u8::try_from(m).ok()?, u8::try_from(sec).ok()?).ok()?;
    Some(PrimitiveDateTime::new(date, time).assume_utc())
}

/// `YYYY-MM-DDTHH:MM:SSZ`(捨去秒以下)。
pub fn format_time(t: OffsetDateTime) -> String {
    let t = t.to_offset(time::UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

fn in_range(t: OffsetDateTime) -> bool {
    (MIN_YEAR..=MAX_YEAR).contains(&t.year())
}

/// 系統時鐘或可控(凍結)時鐘。
pub enum Clock {
    System,
    Fake(Mutex<OffsetDateTime>),
}

impl Clock {
    pub fn new(start: Option<OffsetDateTime>) -> Self {
        match start {
            Some(t) => Clock::Fake(Mutex::new(t)),
            None => Clock::System,
        }
    }

    pub fn controllable(&self) -> bool {
        matches!(self, Clock::Fake(_))
    }

    pub fn now(&self) -> OffsetDateTime {
        match self {
            Clock::System => OffsetDateTime::now_utc(),
            Clock::Fake(m) => *m.lock().unwrap_or_else(|e| e.into_inner()),
        }
    }

    /// 可控時鐘才可設定;系統時鐘回 false。
    pub fn set(&self, t: OffsetDateTime) -> bool {
        match self {
            Clock::System => false,
            Clock::Fake(m) => {
                *m.lock().unwrap_or_else(|e| e.into_inner()) = t;
                true
            }
        }
    }

    /// 往後推進 `seconds`(非負);超出可表示範圍時回 None 且不改變時鐘。系統時鐘回 None(呼叫端先檢查)。
    pub fn advance(&self, seconds: i64) -> Option<OffsetDateTime> {
        let Clock::Fake(m) = self else { return None };
        let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
        let next = g.checked_add(time::Duration::seconds(seconds)).filter(|t| in_range(*t))?;
        *g = next;
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grammar_accepts_only_exact_form() {
        assert_eq!(format_time(parse_time("2026-11-01T12:00:00Z").unwrap()), "2026-11-01T12:00:00Z");
        for bad in [
            "2026-11-01T12:00:00",
            "2026-11-01T12:00:00+00:00",
            "2026-11-01T12:00:00.5Z",
            "2026-11-01",
            "2026-13-01T00:00:00Z",
            "2026-02-30T00:00:00Z",
            "2026-11-01T24:00:00Z",
            "2026-11-01T23:59:60Z",
            "２０２６-11-01T12:00:00Z",
            "2026-11-01 12:00:00Z",
            "0000-01-01T00:00:00Z",
            "+2026-11-01T12:00:00Z",
        ] {
            assert!(parse_time(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn range_bounds() {
        let lo = parse_time("0001-01-01T00:00:00Z").unwrap();
        let hi = parse_time("9999-12-31T23:59:59Z").unwrap();
        assert_eq!(format_time(lo), "0001-01-01T00:00:00Z");
        let c = Clock::new(Some(hi));
        assert!(c.advance(1).is_none(), "超出上限");
        assert_eq!(format_time(c.now()), "9999-12-31T23:59:59Z", "失敗時不改變");
        assert!(c.advance(0).is_some());
        assert!(c.advance(i64::MAX).is_none());
        let c = Clock::new(Some(parse_time("9999-12-31T23:59:58Z").unwrap()));
        assert_eq!(format_time(c.advance(1).unwrap()), "9999-12-31T23:59:59Z");
    }

    #[test]
    fn fake_clock_is_frozen_and_settable_backwards() {
        let c = Clock::new(parse_time("2026-11-01T12:00:00Z"));
        assert!(c.controllable());
        assert_eq!(format_time(c.advance(90).unwrap()), "2026-11-01T12:01:30Z");
        assert!(c.set(parse_time("2026-10-01T00:00:00Z").unwrap()));
        assert_eq!(format_time(c.now()), "2026-10-01T00:00:00Z");
        let s = Clock::new(None);
        assert!(!s.controllable() && !s.set(c.now()) && s.advance(1).is_none());
    }
}

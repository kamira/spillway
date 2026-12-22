//! `/__test__/clock`、`/__test__/rng`(spec 13.3、13.4.1、13.4.2)。
//! 順序依 13.3.4:先檢查 body 格式(422),再檢查狀態(409)。body 中值為 null 的欄位等同未給;不接受未知欄位。

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Serialize;
use serde_json::Value;

use crate::clock::{format_time, parse_time};
use crate::error::ApiError;
use crate::{AppState, ControlState};

#[derive(Serialize)]
pub(crate) struct ClockOut {
    controllable: bool,
    now: String,
}

#[derive(Serialize)]
pub(crate) struct NowOut {
    now: String,
}

#[derive(Serialize)]
pub(crate) struct RngOut {
    seeded: bool,
    seed: Option<i64>,
}

fn ctl(st: &AppState) -> &ControlState {
    // 路由只在 control 開啟時掛載
    st.control.as_ref().expect("控制端點只在測試控制開啟時掛載")
}

pub(crate) async fn clock_get(State(st): State<Arc<AppState>>) -> Json<ClockOut> {
    let c = &ctl(&st).clock;
    Json(ClockOut { controllable: c.controllable(), now: format_time(c.now()) })
}

pub(crate) async fn rng(State(st): State<Arc<AppState>>) -> Json<RngOut> {
    let seed = ctl(&st).rng_seed;
    Json(RngOut { seeded: seed.is_some(), seed })
}

enum ClockReq {
    Set(time::OffsetDateTime),
    Advance(i64),
}

/// JSON 數字中的非負整數(i64 範圍;拒絕布林、字串、小數與超出範圍)。
fn non_neg_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) if n.is_i64() || n.is_u64() => n.as_i64().filter(|x| *x >= 0),
        _ => None,
    }
}

fn parse_clock_body(body: &[u8]) -> Result<ClockReq, ApiError> {
    let v: Value = serde_json::from_slice(body).map_err(|_| ApiError::validation("body: 必須是 JSON 物件"))?;
    let Value::Object(map) = v else { return Err(ApiError::validation("body: 必須是 JSON 物件")) };
    let mut set = None;
    let mut advance = None;
    for (k, val) in &map {
        match k.as_str() {
            "set" if val.is_null() => {}
            "set" => {
                let t = val.as_str().and_then(parse_time);
                set = Some(t.ok_or_else(|| ApiError::validation("body.set: 時間必須是 YYYY-MM-DDTHH:MM:SSZ"))?);
            }
            "advance_seconds" if val.is_null() => {}
            "advance_seconds" => {
                advance = Some(non_neg_int(val).ok_or_else(|| {
                    ApiError::validation("body.advance_seconds: 必須是 0 到 2^63-1 的整數")
                })?);
            }
            _ => return Err(ApiError::validation("body: 不接受未知欄位")),
        }
    }
    match (set, advance) {
        (Some(t), None) => Ok(ClockReq::Set(t)),
        (None, Some(n)) => Ok(ClockReq::Advance(n)),
        _ => Err(ApiError::validation("body 必須剛好含 set 或 advance_seconds 其中一個")),
    }
}

pub(crate) async fn clock_post(State(st): State<Arc<AppState>>, body: Bytes) -> Result<Json<NowOut>, ApiError> {
    let req = parse_clock_body(&body)?;
    let c = &ctl(&st).clock;
    if !c.controllable() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "clock_not_controllable",
            "目前是系統時鐘,無法設定或推進(未設 SPILLWAY_TEST_START_TIME)",
        ));
    }
    match req {
        ClockReq::Set(t) => {
            c.set(t);
        }
        ClockReq::Advance(n) => {
            c.advance(n).ok_or_else(|| ApiError::validation("advance_seconds 超出時間範圍"))?;
        }
    }
    Ok(Json(NowOut { now: format_time(c.now()) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RUSTSEC-2026-0650 的特製輸入:以 `$serde_json::private::RawValue` 包住多層巢狀,
    /// 1.0.154 會繞過 128 層限制而堆疊溢位(測試行程當掉);1.0.157 起應回驗證錯誤。
    fn rawvalue_nesting_payload(layers: usize) -> String {
        let mut nested = "1".to_string();
        for _ in 0..layers {
            let text = format!("{}{nested}{}", "[".repeat(120), "]".repeat(120))
                .replace('\\', "\\u005c")
                .replace('"', "\\u0022");
            nested = format!(r#"{{"$serde_json::private::RawValue":"{text}"}}"#);
        }
        nested
    }

    #[test]
    fn crafted_rawvalue_nesting_is_rejected_not_a_crash() {
        let body = rawvalue_nesting_payload(400);
        assert!(parse_clock_body(body.as_bytes()).is_err());
    }

    #[test]
    fn clock_body_rules() {
        let ok = |s: &str| parse_clock_body(s.as_bytes()).is_ok();
        assert!(ok(r#"{"set": "2026-11-01T12:00:00Z"}"#));
        assert!(ok(r#"{"advance_seconds": 0}"#));
        assert!(ok(r#"{"advance_seconds": 9223372036854775807}"#));
        assert!(ok(r#"{"set": null, "advance_seconds": 1}"#), "null 等同未給");
        for bad in [
            "",
            "[]",
            "{}",
            r#"{"set": "2026-11-01T12:00:00Z", "advance_seconds": 1}"#,
            r#"{"advance_seconds": -1}"#,
            r#"{"advance_seconds": "1"}"#,
            r#"{"advance_seconds": 1.5}"#,
            r#"{"advance_seconds": 1.0}"#,
            r#"{"advance_seconds": true}"#,
            r#"{"advance_seconds": 9223372036854775808}"#,
            r#"{"advance_seconds": 1e3}"#,
            r#"{"set": 0}"#,
            r#"{"set": "2026-11-01"}"#,
            r#"{"unknown": 1}"#,
            r#"{"set": null, "advance_seconds": null}"#,
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }
}

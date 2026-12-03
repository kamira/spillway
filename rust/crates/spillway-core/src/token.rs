//! 存取 token(spec 14.2;與 Python `spillway.settings` 相同):32 個隨機位元組 → URL-safe base64 無補齊
//! (43 個字元,字元集 `A-Z a-z 0-9 - _`);資料庫 settings 表只存 SHA-256 十六進位(`access_token_sha256`)。

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::db::immediate;
use spillway_platform::Secret;

pub const ACCESS_TOKEN_KEY: &str = "access_token_sha256";
pub const ACCESS_TOKEN_BYTES: usize = 32;

#[derive(Debug)]
pub enum TokenError {
    Rng(getrandom::Error),
    Db(rusqlite::Error),
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TokenError::Rng(e) => write!(f, "無法取得作業系統亂數:{e}"),
            TokenError::Db(e) => write!(f, "資料庫錯誤:{e}"),
        }
    }
}

impl std::error::Error for TokenError {}

impl From<rusqlite::Error> for TokenError {
    fn from(e: rusqlite::Error) -> Self {
        TokenError::Db(e)
    }
}

/// 新的 token 明文(等同 Python `secrets.token_urlsafe(32)`)。
pub fn generate_access_token() -> Result<Secret, TokenError> {
    let mut bytes = [0u8; ACCESS_TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(TokenError::Rng)?;
    let token = Secret::new(URL_SAFE_NO_PAD.encode(bytes));
    bytes.fill(0);
    Ok(token)
}

/// token 的 SHA-256 小寫十六進位(64 個字元)。
pub fn hash_access_token(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// settings 表的 `access_token_sha256`;尚未產生時為 None。
pub fn get_access_token_hash(conn: &Connection) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [ACCESS_TOKEN_KEY], |r| r.get(0)).optional()
}

/// 產生新 token、只把雜湊寫入資料庫(覆寫舊值),回傳明文(呼叫端只顯示這一次)。
pub fn rotate_access_token(conn: &Connection) -> Result<Secret, TokenError> {
    let token = generate_access_token()?;
    let hash = hash_access_token(token.expose());
    immediate(conn, |c| write_hash(c, &hash))?;
    Ok(token)
}

/// 資料庫還沒有 token 雜湊時產生一個並回傳明文;已有時回 None。檢查與寫入在同一個 `BEGIN IMMEDIATE` 交易
/// (亂數先在交易外取得,已有雜湊時直接丟棄)。
pub fn ensure_access_token(conn: &Connection) -> Result<Option<Secret>, TokenError> {
    let token = generate_access_token()?;
    let hash = hash_access_token(token.expose());
    let issued = immediate(conn, |c| {
        if get_access_token_hash(c)?.is_some() {
            return Ok(false);
        }
        write_hash(c, &hash)?;
        Ok(true)
    })?;
    Ok(issued.then_some(token))
}

fn write_hash(conn: &Connection, hash: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [ACCESS_TOKEN_KEY, hash],
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_shape_matches_python_token_urlsafe_32() {
        for _ in 0..50 {
            let t = generate_access_token().unwrap();
            assert_eq!(t.expose().len(), 43);
            assert!(t.expose().bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        }
    }

    #[test]
    fn hash_is_lowercase_sha256_hex() {
        assert_eq!(hash_access_token("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}

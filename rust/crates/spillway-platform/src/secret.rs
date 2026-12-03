//! 秘密值型別(CHG-20261108-01 AM-15 ⑤;Global Constraint):`Debug` 手寫遮罩、不實作 `Display`,
//! drop 時盡力把記憶體清為 0。明文只能經 `expose()` 明確取用。

/// 存取 token、供應商金鑰等秘密字串。
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Secret(value)
    }

    /// 取用明文;呼叫端負責不把它寫進日誌。
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // SAFETY:寫入 0 位元組仍是合法 UTF-8;volatile 寫入避免被最佳化掉。
        unsafe {
            for b in self.0.as_bytes_mut() {
                std::ptr::write_volatile(b, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Secret;

    #[test]
    fn debug_is_masked() {
        let s = Secret::new("tok-PLAINTEXT-123".into());
        let out = format!("{s:?} {s:#?} {:?}", Some(&s));
        assert!(!out.contains("PLAINTEXT"), "{out}");
        assert!(out.contains("***"));
        assert_eq!(s.expose(), "tok-PLAINTEXT-123");
    }
}

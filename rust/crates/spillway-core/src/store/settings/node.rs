//! 設定檔的資料樹,以及資料庫 JSON 欄位的讀取。
//!
//! 不用 `serde_json::Value`:它不保留鍵順序,也會把超過 64 位元的整數變成浮點數。匯出要與 Python 版逐位元組相同。

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Null,
    Bool(bool),
    Int(i128),
    Float(f64),
    Str(String),
    Seq(Vec<Node>),
    /// 依出現順序;鍵不重複。
    Map(Vec<(String, Node)>),
}

impl Node {
    /// 對應 Python 的 `bool(value)` 為假(省略規則用)。
    pub(super) fn is_falsy(&self) -> bool {
        match self {
            Node::Null => true,
            Node::Bool(b) => !b,
            Node::Int(i) => *i == 0,
            Node::Float(f) => *f == 0.0,
            Node::Str(s) => s.is_empty(),
            Node::Seq(v) => v.is_empty(),
            Node::Map(m) => m.is_empty(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Map(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

impl From<&str> for Node {
    fn from(s: &str) -> Self {
        Node::Str(s.to_owned())
    }
}

const MAX_JSON_DEPTH: usize = 128;

/// 讀取資料庫的 JSON 欄位;不合法、太深或整數超出 `i128` 時為 `None`。重複鍵取後者(同 Python)。
pub(super) fn parse_json(text: &str) -> Option<Node> {
    let mut p = Json { text, pos: 0 };
    let v = p.value(0)?;
    p.space();
    (p.pos == text.len()).then_some(v)
}

struct Json<'a> {
    text: &'a str,
    pos: usize,
}

impl Json<'_> {
    fn rest(&self) -> &str {
        &self.text[self.pos..]
    }

    fn space(&mut self) {
        self.pos = self.text.len() - self.rest().trim_start_matches([' ', '\t', '\n', '\r']).len();
    }

    fn eat(&mut self, token: &str) -> bool {
        let hit = self.rest().starts_with(token);
        if hit {
            self.pos += token.len();
        }
        hit
    }

    fn value(&mut self, depth: usize) -> Option<Node> {
        if depth > MAX_JSON_DEPTH {
            return None;
        }
        self.space();
        match self.rest().bytes().next()? {
            b'"' => self.string().map(Node::Str),
            b'[' => {
                self.pos += 1;
                let mut out = Vec::new();
                self.space();
                if self.eat("]") {
                    return Some(Node::Seq(out));
                }
                loop {
                    out.push(self.value(depth + 1)?);
                    self.space();
                    if self.eat("]") {
                        return Some(Node::Seq(out));
                    }
                    self.eat(",").then_some(())?;
                }
            }
            b'{' => {
                self.pos += 1;
                let mut out: Vec<(String, Node)> = Vec::new();
                self.space();
                if self.eat("}") {
                    return Some(Node::Map(out));
                }
                loop {
                    self.space();
                    let key = self.string()?;
                    self.space();
                    self.eat(":").then_some(())?;
                    let v = self.value(depth + 1)?;
                    match out.iter_mut().find(|(k, _)| *k == key) {
                        Some(slot) => slot.1 = v,
                        None => out.push((key, v)),
                    }
                    self.space();
                    if self.eat("}") {
                        return Some(Node::Map(out));
                    }
                    self.eat(",").then_some(())?;
                }
            }
            _ => self.literal(),
        }
    }

    fn string(&mut self) -> Option<String> {
        let rest = self.rest();
        if !rest.starts_with('"') {
            return None;
        }
        let mut escaped = false;
        let end = rest.bytes().enumerate().skip(1).find_map(|(i, b)| {
            let close = b == b'"' && !escaped;
            escaped = b == b'\\' && !escaped;
            close.then_some(i + 1)
        })?;
        let s = serde_json::from_str(&rest[..end]).ok()?;
        self.pos += end;
        Some(s)
    }

    fn literal(&mut self) -> Option<Node> {
        // NaN 與 Infinity 不是標準 JSON,但 Python 的 json 模組會寫出也會讀回
        for (token, v) in [
            ("null", Node::Null),
            ("true", Node::Bool(true)),
            ("false", Node::Bool(false)),
            ("NaN", Node::Float(f64::NAN)),
            ("Infinity", Node::Float(f64::INFINITY)),
            ("-Infinity", Node::Float(f64::NEG_INFINITY)),
        ] {
            if self.eat(token) {
                return Some(v);
            }
        }
        let rest = self.rest();
        let len = rest.find(|c: char| !matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E')).unwrap_or(rest.len());
        let token = &rest[..len];
        let digits = token.strip_prefix('-').unwrap_or(token);
        let int_len = digits.bytes().take_while(u8::is_ascii_digit).count();
        if int_len == 0 || (int_len > 1 && digits.starts_with('0')) {
            return None;
        }
        let v = if int_len == digits.len() {
            Node::Int(token.parse().ok()?)
        } else {
            // 小數點與指數後面必須有數字;Rust 的 parse 比 JSON 寬鬆
            let after = &digits[int_len..];
            let (frac, exp) = after.find(['e', 'E']).map_or((after, None), |i| (&after[..i], Some(&after[i + 1..])));
            let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            let frac_ok = frac.is_empty() || frac.strip_prefix('.').is_some_and(all_digits);
            if !frac_ok || !exp.is_none_or(|e| all_digits(e.strip_prefix(['+', '-']).unwrap_or(e))) {
                return None;
            }
            Node::Float(token.parse().ok()?)
        };
        self.pos += len;
        Some(v)
    }
}

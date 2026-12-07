//! YAML 1.1 隱含型別的文法(PyYAML `resolver.py` 的正規式;不引入 regex)。輸出與讀取共用。

struct Cur<'a>(&'a [u8]);

impl Cur<'_> {
    fn eat(&mut self, f: impl Fn(u8) -> bool) -> bool {
        match self.0.first() {
            Some(&b) if f(b) => {
                self.0 = &self.0[1..];
                true
            }
            _ => false,
        }
    }

    fn run(&mut self, f: impl Fn(u8) -> bool) -> usize {
        let n = self.0.iter().take_while(|b| f(**b)).count();
        self.0 = &self.0[n..];
        n
    }

    fn sign(&mut self) -> bool {
        self.eat(|b| b == b'-' || b == b'+')
    }

    fn digit(&mut self) -> bool {
        self.eat(|b| b.is_ascii_digit())
    }

    fn lit(&mut self, c: u8) -> bool {
        self.eat(|b| b == c)
    }

    /// `(?::[0-5]?[0-9])+`
    fn sexagesimal(&mut self) -> bool {
        let mut any = false;
        while self.lit(b':') {
            let first = self.0.first().copied();
            if !self.digit() {
                return false;
            }
            if first.is_some_and(|b| b <= b'5') {
                self.digit();
            }
            any = true;
        }
        any
    }

    /// `(?:[eE][-+][0-9]+)?$`
    fn exponent_end(&mut self) -> bool {
        self.0.is_empty() || (self.eat(|b| b | 0x20 == b'e') && self.sign() && self.run(|b| b.is_ascii_digit()) > 0 && self.0.is_empty())
    }
}

fn digit_or_underscore(b: u8) -> bool {
    b.is_ascii_digit() || b == b'_'
}

fn unsigned(s: &str) -> &[u8] {
    s.strip_prefix(['-', '+']).unwrap_or(s).as_bytes()
}

pub(super) fn is_int(s: &str) -> bool {
    let b = unsigned(s);
    let all = |rest: &[u8], f: fn(u8) -> bool| !rest.is_empty() && rest.iter().all(|b| f(*b) || *b == b'_');
    match b {
        [b'0'] => true,
        [b'0', b'b', rest @ ..] => all(rest, |b| matches!(b, b'0' | b'1')),
        [b'0', b'x', rest @ ..] => all(rest, |b| b.is_ascii_hexdigit()),
        [b'0', rest @ ..] => all(rest, |b| matches!(b, b'0'..=b'7')),
        [b'1'..=b'9', ..] => {
            let mut c = Cur(b);
            c.run(digit_or_underscore);
            c.0.is_empty() || (c.sexagesimal() && c.0.is_empty())
        }
        _ => false,
    }
}

pub(super) fn is_float(s: &str) -> bool {
    if matches!(s, ".nan" | ".NaN" | ".NAN") {
        return true;
    }
    let b = unsigned(s);
    if matches!(b, b".inf" | b".Inf" | b".INF") {
        return true;
    }
    let mut c = Cur(b);
    if c.lit(b'.') {
        // `\.[0-9][0-9_]*` 這一支不允許正負號
        return b.len() == s.len() && c.digit() && {
            c.run(digit_or_underscore);
            c.exponent_end()
        };
    }
    if !c.digit() {
        return false;
    }
    c.run(digit_or_underscore);
    if c.lit(b'.') {
        c.run(digit_or_underscore);
        return c.exponent_end();
    }
    c.sexagesimal() && c.lit(b'.') && {
        c.run(digit_or_underscore);
        c.0.is_empty()
    }
}

pub(super) fn is_null(s: &str) -> bool {
    matches!(s, "" | "~" | "null" | "Null" | "NULL")
}

/// PyYAML 預設的 bool(匯出時避開);匯入只認 true/false。
pub(super) fn is_bool_11(s: &str) -> bool {
    ["yes", "no", "true", "false", "on", "off"].iter().any(|w| {
        s == *w || s == w.to_ascii_uppercase() || (s[..].eq_ignore_ascii_case(w) && s.as_bytes()[0].is_ascii_uppercase() && s[1..] == w[1..])
    })
}

pub(super) fn is_timestamp(s: &str) -> bool {
    let mut c = Cur(s.as_bytes());
    if !(c.digit() && c.digit() && c.digit() && c.digit() && c.lit(b'-')) {
        return false;
    }
    let month = c.run(|b| b.is_ascii_digit());
    if !c.lit(b'-') {
        return false;
    }
    let day = c.run(|b| b.is_ascii_digit());
    if c.0.is_empty() {
        return (month, day) == (2, 2);
    }
    let blank = |b| b == b' ' || b == b'\t';
    if !(1..=2).contains(&month) || !(1..=2).contains(&day) || !(c.eat(|b| b | 0x20 == b't') || c.run(blank) > 0) {
        return false;
    }
    if !(1..=2).contains(&c.run(|b| b.is_ascii_digit())) {
        return false;
    }
    if !(c.lit(b':') && c.digit() && c.digit() && c.lit(b':') && c.digit() && c.digit()) {
        return false;
    }
    if c.lit(b'.') {
        c.run(|b| b.is_ascii_digit());
    }
    if c.0.is_empty() {
        return true;
    }
    c.run(blank);
    if c.lit(b'Z') {
        return c.0.is_empty();
    }
    c.sign()
        && (1..=2).contains(&c.run(|b| b.is_ascii_digit()))
        && (c.0.is_empty() || (c.lit(b':') && c.digit() && c.digit() && c.0.is_empty()))
}

/// 以 plain 寫出時會被 PyYAML 讀成字串以外的型別。
pub(super) fn needs_quotes(s: &str) -> bool {
    is_null(s) || is_bool_11(s) || is_int(s) || is_float(s) || is_timestamp(s) || s == "<<" || s == "="
}

pub(super) const OUT_OF_RANGE: &str = "數字超出範圍";
const MALFORMED: &str = "無法解讀的數字";

fn split_sign(s: &str) -> (bool, &str) {
    match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    }
}

/// `construct_yaml_int`;`s` 須已通過 [`is_int`]。`0b_` 這類沒有數字的寫法在 Python 版也是錯誤。
pub(super) fn int_value(s: &str) -> Result<i128, &'static str> {
    let text = s.replace('_', "");
    let (negative, digits) = split_sign(&text);
    let radix = |d: &str, r: u32| {
        i128::from_str_radix(d, r)
            .map_err(|e| if matches!(e.kind(), std::num::IntErrorKind::PosOverflow) { OUT_OF_RANGE } else { MALFORMED })
    };
    let value = if let Some(d) = digits.strip_prefix("0b") {
        radix(d, 2)?
    } else if let Some(d) = digits.strip_prefix("0x") {
        radix(d, 16)?
    } else if digits.starts_with('0') {
        radix(digits, 8)?
    } else {
        let mut total = 0i128;
        for part in digits.split(':') {
            total = total.checked_mul(60).and_then(|t| t.checked_add(radix(part, 10).ok()?)).ok_or(OUT_OF_RANGE)?;
        }
        total
    };
    Ok(if negative { -value } else { value })
}

/// `construct_yaml_float`;`s` 須已通過 [`is_float`]。
pub(super) fn float_value(s: &str) -> Result<f64, &'static str> {
    let text = s.replace('_', "").to_ascii_lowercase();
    let (negative, digits) = split_sign(&text);
    let value = match digits {
        ".inf" => f64::INFINITY,
        ".nan" => f64::NAN,
        _ => {
            let (mut total, mut base) = (0.0, 1.0);
            for (i, part) in digits.split(':').rev().enumerate() {
                // 60 的 13 次方以內 f64 可精確表示;更長的六十進位數不接受
                if i > 13 {
                    return Err(OUT_OF_RANGE);
                }
                total += part.parse::<f64>().map_err(|_| MALFORMED)? * base;
                base *= 60.0;
            }
            total
        }
    };
    Ok(if negative { -value } else { value })
}

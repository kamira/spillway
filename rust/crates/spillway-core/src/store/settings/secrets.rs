//! 疑似憑證的掃描(Python `api/admin/secrets.py` 與 `redact.py` 的規則)。清單逐字照抄,修改須經修改治理。

use super::node::Node;

const MASK: &str = "[REDACTED]";
const KEY_EXACT: [&str; 13] = [
    "apikey", "apikeys", "xapikey", "key", "token", "secret", "password", "passwd", "passphrase", "authorization", "bearer",
    "credential", "credentials",
];
const KEY_SUFFIXES: [&str; 16] = [
    "apikey", "apikeys", "secret", "password", "passwd", "passphrase", "secretkey", "privatekey", "accesskey", "apitoken",
    "accesstoken", "authtoken", "sessiontoken", "refreshtoken", "idtoken", "bearertoken",
];

/// Python 正規式的 `\s`:比 `char::is_whitespace` 多 U+001C–U+001F。
fn py_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1C}'..='\u{1F}')
}

fn is_credential_key(name: &str) -> bool {
    let n: String = name.to_lowercase().chars().filter(|c| !matches!(c, '-' | '_' | '.') && !py_space(*c)).collect();
    KEY_EXACT.contains(&n.as_str()) || KEY_SUFFIXES.iter().any(|s| n.ends_with(s))
}

/// `i` 處的 `sk-…`;回傳結尾。
fn sk_at(c: &[char], i: usize) -> Option<usize> {
    if !c[i..].starts_with(&['s', 'k', '-']) {
        return None;
    }
    let before = &c[..i];
    let hex = |s: &[char]| s.iter().all(char::is_ascii_hexdigit);
    let boundary = before.last().is_none_or(|p| !p.is_ascii_alphanumeric())
        || matches!(before, [.., '\\', 'n' | 'r' | 't' | 'b' | 'f' | '"' | '/'])
        || matches!(before, [.., '\\', 'u', a, b, d, e] if hex(&[*a, *b, *d, *e]))
        || matches!(before, [.., '%', a, b] if hex(&[*a, *b]));
    let len = c[i + 3..].iter().take_while(|x| x.is_ascii_alphanumeric() || "_.+/=-".contains(**x)).count();
    (boundary && len >= 4).then_some(i + 3 + len)
}

/// `i` 處的 `Bearer <值>`;回傳值的起訖。
fn bearer_at(c: &[char], i: usize) -> Option<(usize, usize)> {
    let word = "bearer";
    if c.len() < i + word.len() || !word.chars().zip(&c[i..]).all(|(w, x)| x.eq_ignore_ascii_case(&w)) {
        return None;
    }
    if i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_') {
        return None;
    }
    let start = i + word.len();
    let stop = |x: char| py_space(x) || x == '"' || x == '\'';
    let seps = c[start..].iter().take_while(|x| py_space(**x) || matches!(x, ':' | '=')).count();
    // 分隔字元可以回退(`[\s:=]+` 的回溯):`bearer:=[REDACTED]` 仍算命中
    (1..=seps).rev().find_map(|n| {
        let from = start + n;
        let len = c[from..].iter().take_while(|x| !stop(**x)).count();
        // 整條正規式不分大小寫,遮罩字樣也是
        let masked = len == MASK.len() && c[from..from + len].iter().zip(MASK.chars()).all(|(a, b)| a.eq_ignore_ascii_case(&b));
        (len > 0 && !masked).then_some((from, from + len))
    })
}

pub(super) fn looks_secret(text: &str) -> bool {
    let c: Vec<char> = text.chars().collect();
    (0..c.len()).any(|i| sk_at(&c, i).is_some() || bearer_at(&c, i).is_some())
}

/// 把 `find` 命中的每一段(起訖)換成遮罩字樣。
fn mask(text: &str, find: impl Fn(&[char], usize) -> Option<(usize, usize)>) -> String {
    let c: Vec<char> = text.chars().collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < c.len() {
        if let Some((from, to)) = find(&c, i) {
            out.extend(&c[i..from]);
            out.push_str(MASK);
            i = to;
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// 遮罩要回顯的文字(成員 id、鍵名)。
pub(super) fn redact(text: &str) -> String {
    mask(&mask(text, |c, i| sk_at(c, i).map(|to| (i, to))), bearer_at)
}

/// 疑似憑證的位置(只含鍵名與索引,不含值;鍵名本身像金鑰時寫成 `<key>`)。
pub(super) fn scan(value: &Node, path: &str, hits: &mut Vec<String>) {
    match value {
        Node::Str(s) if looks_secret(s) => hits.push(path.to_owned()),
        Node::Map(m) => {
            for (k, v) in m {
                if looks_secret(k) {
                    hits.push(format!("{path}.<key>"));
                } else if is_credential_key(k) {
                    hits.push(format!("{path}.{k}"));
                } else {
                    scan(v, &format!("{path}.{k}"), hits);
                }
            }
        }
        Node::Seq(v) => {
            for (i, item) in v.iter().enumerate() {
                scan(item, &format!("{path}.{i}"), hits);
            }
        }
        _ => {}
    }
}

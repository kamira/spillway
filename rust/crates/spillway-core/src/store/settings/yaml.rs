//! 嚴格的 YAML 讀取(spec 3.1.8;決策 14)。
//!
//! `Scanner` 與 `Parser` 依 PyYAML 的 `scanner.py`、`parser.py` 移植,縮排、簡單鍵與折行的判斷必須和它相同:兩邊都接受的
//! 文件要得到相同的值,Python 版拒絕的也要拒絕(`tests/parity/test_cross_settings.py` 以語料與隨機改寫的文件比對)。
//! 拿掉的部分一律拒絕:anchor、alias、tag、`%` 指示詞。比 Python 版嚴的只有 `%` 指示詞與過大的數字(整數超出 `i128`、六十進位超過 14 段)。
//! 錯誤只含行列、路徑與原因,不含輸入的值。

use std::collections::HashSet;

use super::node::Node;
use super::{scalar, secrets};

pub const MAX_CONFIG_BYTES: usize = 1_048_576;
const MAX_DEPTH: usize = 32;
/// 簡單鍵(`key: value`)的長度上限,字元數。
const MAX_SIMPLE_KEY: usize = 1024;

/// 設定檔的錯誤。`path` 為欄位路徑(語法錯誤且還不在任何欄位內時為空字串);行列自 1 起算。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub path: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub reason: String,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.path.is_empty() {
            write!(f, "{}:", self.path)?;
        }
        if let (Some(l), Some(c)) = (self.line, self.column) {
            write!(f, "第 {l} 行第 {c} 欄:")?;
        }
        f.write_str(&self.reason)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone)]
pub(super) enum Part {
    Key(String),
    Index(usize),
}

/// 欄位路徑(spec 3.1.9):`deployments[1].kind`、`routes["a.b"].targets[0]`。看起來像金鑰的鍵名會被遮罩。
pub(super) fn format_path(parts: &[Part]) -> String {
    let mut out = String::new();
    for part in parts {
        match part {
            Part::Index(i) => out += &format!("[{i}]"),
            Part::Key(k) => {
                let k = secrets::redact(k);
                if !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out += &k;
                } else {
                    out += &format!("[\"{}\"]", escape(&k));
                }
            }
        }
    }
    out
}

/// JSON 字串跳脫,另把看不見的字元寫成 `\uXXXX`(`escape_debug` 判斷為不可列印者)。
fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\'' => out.push(c),
            ' ' => out += "\\u0020",
            _ if c.escape_debug().count() == 1 => out.push(c),
            _ => c.encode_utf16(&mut [0; 2]).iter().for_each(|u| out += &format!("\\u{u:04x}")),
        }
    }
    out
}

/// 從檔案讀設定檔內容,最多讀 [`MAX_CONFIG_BYTES`](CHG-20261218-01 決策 8,ACC-20261207-05 F1):
/// 檔案大小超過上限時不讀內容,直接回錯誤;讀的途中檔案變大也只多讀一個位元組就停。
/// 錯誤訊息是給使用者看的文字。
pub fn read_config_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let too_large = || format!("設定檔超過上限 {MAX_CONFIG_BYTES} 位元組");
    let cannot = |e: std::io::Error| format!("無法讀取 {}:{e}", path.display());
    let file = std::fs::File::open(path).map_err(cannot)?;
    if file.metadata().map_err(cannot)?.len() > MAX_CONFIG_BYTES as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(cannot)?;
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// 讀取設定檔:頂層必須是 mapping,`version` 必須是整數 1。
pub fn parse(bytes: &[u8]) -> Result<Node, ConfigError> {
    let plain = |path: &str, reason: String| ConfigError { path: path.into(), line: None, column: None, reason };
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(plain("", format!("設定檔超過上限 {MAX_CONFIG_BYTES} 位元組")));
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| plain("", "設定檔必須是 UTF-8 文字".into()))?;
    let tokens = Scanner::new(text)?.run().map_err(|(at, reason)| at.error("", reason))?;
    let root = Parser { tokens, pos: 0, path: Vec::new() }.document()?;
    if !matches!(root, Node::Map(_)) {
        return Err(plain("", "頂層必須是 mapping".into()));
    }
    if root.get("version") != Some(&Node::Int(1)) {
        return Err(plain("version", "必須為 1".into()));
    }
    Ok(root)
}

#[derive(Debug, Clone, Copy)]
struct Mark {
    line: usize,
    column: usize,
}

impl Mark {
    fn error(self, path: impl Into<String>, reason: impl Into<String>) -> ConfigError {
        ConfigError { path: path.into(), line: Some(self.line + 1), column: Some(self.column + 1), reason: reason.into() }
    }
}

#[derive(Debug, PartialEq)]
enum Tok {
    DocStart,
    DocEnd,
    BlockSeqStart,
    BlockMapStart,
    BlockEnd,
    FlowSeqStart,
    FlowSeqEnd,
    FlowMapStart,
    FlowMapEnd,
    BlockEntry,
    FlowEntry,
    Key,
    Value,
    /// anchor、alias 或 tag;交給 `Parser` 報錯,錯誤才帶得到欄位路徑。
    Unsupported(&'static str),
    Scalar { text: String, plain: bool },
    End,
}

struct Token {
    tok: Tok,
    at: Mark,
}

struct SimpleKey {
    token: usize,
    required: bool,
    index: usize,
    at: Mark,
}

type Scan<T> = Result<T, (Mark, &'static str)>;

struct Scanner {
    buf: Vec<char>,
    index: usize,
    line: usize,
    column: usize,
    tokens: Vec<Token>,
    indent: isize,
    indents: Vec<isize>,
    allow_simple_key: bool,
    /// 每個 flow 層一格;長度減一即 flow 層數。
    keys: Vec<Option<SimpleKey>>,
}

fn is_break(c: char) -> bool {
    matches!(c, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// PyYAML 的 `'\0\r\n\x85  '`。
fn is_breakz(c: char) -> bool {
    c == '\0' || is_break(c)
}

/// PyYAML 的 `'\0 \t\r\n\x85  '`。
fn is_blankz(c: char) -> bool {
    c == ' ' || c == '\t' || is_breakz(c)
}

impl Scanner {
    fn new(text: &str) -> Result<Self, ConfigError> {
        let mut s = Self {
            buf: text.chars().collect(),
            index: 0,
            line: 0,
            column: 0,
            tokens: Vec::new(),
            indent: -1,
            indents: Vec::new(),
            allow_simple_key: true,
            keys: vec![None],
        };
        let printable = |c: &char| {
            matches!(c, '\t' | '\n' | '\r' | ' '..='~' | '\u{85}' | '\u{A0}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
        };
        if let Some(bad) = s.buf.iter().position(|c| !printable(c)) {
            s.forward(bad);
            return Err(s.mark().error("", "不允許的字元"));
        }
        Ok(s)
    }

    /// 文件結尾之後一律是 `'\0'`(輸入本身不會有,已檢查)。
    fn peek(&self, n: usize) -> char {
        self.buf.get(self.index + n).copied().unwrap_or('\0')
    }

    fn forward(&mut self, n: usize) {
        for _ in 0..n {
            let c = self.peek(0);
            self.index += 1;
            if matches!(c, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}') || (c == '\r' && self.peek(0) != '\n') {
                self.line += 1;
                self.column = 0;
            } else if c != '\u{FEFF}' {
                self.column += 1;
            }
        }
    }

    fn mark(&self) -> Mark {
        Mark { line: self.line, column: self.column }
    }

    fn fail<T>(&self, reason: &'static str) -> Scan<T> {
        Err((self.mark(), reason))
    }

    fn in_flow(&self) -> bool {
        self.keys.len() > 1
    }

    fn push(&mut self, tok: Tok) {
        let at = self.mark();
        self.tokens.push(Token { tok, at });
    }

    /// `---` 或 `...` 後接空白。
    fn at_document_indicator(&self) -> bool {
        let c = self.peek(0);
        (c == '-' || c == '.') && self.peek(1) == c && self.peek(2) == c && is_blankz(self.peek(3))
    }

    fn run(mut self) -> Scan<Vec<Token>> {
        while self.tokens.last().is_none_or(|t| t.tok != Tok::End) {
            self.fetch()?;
        }
        Ok(self.tokens)
    }

    fn fetch(&mut self) -> Scan<()> {
        self.skip_to_next_token();
        self.drop_stale_keys()?;
        self.unwind_indent(self.column as isize);
        let c = self.peek(0);
        let next_blank = is_blankz(self.peek(1));
        match c {
            '\0' => {
                self.end_block_context()?;
                self.push(Tok::End);
            }
            '%' if self.column == 0 => return self.fail("不支援 % 指示詞"),
            '-' | '.' if self.column == 0 && self.at_document_indicator() => {
                self.end_block_context()?;
                self.push(if c == '-' { Tok::DocStart } else { Tok::DocEnd });
                self.forward(3);
            }
            '[' | '{' => {
                // 每個 flow 層都是一層巢狀,超過上限就不必再掃(避免層數過多時變慢)
                if self.keys.len() > MAX_DEPTH {
                    return self.fail("巢狀深度超過 32 層");
                }
                self.save_key()?;
                self.keys.push(None);
                self.allow_simple_key = true;
                self.push(if c == '[' { Tok::FlowSeqStart } else { Tok::FlowMapStart });
                self.forward(1);
            }
            ']' | '}' => {
                if !self.in_flow() {
                    return self.fail("多餘的結尾括號");
                }
                self.remove_key()?;
                self.keys.pop();
                self.allow_simple_key = false;
                self.push(if c == ']' { Tok::FlowSeqEnd } else { Tok::FlowMapEnd });
                self.forward(1);
            }
            ',' => {
                self.allow_simple_key = true;
                self.remove_key()?;
                self.push(Tok::FlowEntry);
                self.forward(1);
            }
            '-' if next_blank => {
                self.block_start(Tok::BlockSeqStart, "這裡不能有清單項目")?;
                self.allow_simple_key = true;
                self.remove_key()?;
                self.push(Tok::BlockEntry);
                self.forward(1);
            }
            '?' if self.in_flow() || next_blank => {
                self.block_start(Tok::BlockMapStart, "這裡不能有鍵")?;
                self.allow_simple_key = !self.in_flow();
                self.remove_key()?;
                self.push(Tok::Key);
                self.forward(1);
            }
            ':' if self.in_flow() || next_blank => self.fetch_value()?,
            '*' | '&' => self.unsupported("不支援 anchor/alias")?,
            '!' => self.unsupported("不支援明確 tag")?,
            '|' | '>' if !self.in_flow() => {
                self.allow_simple_key = true;
                self.remove_key()?;
                let at = self.mark();
                let text = self.block_scalar(c == '>')?;
                self.tokens.push(Token { tok: Tok::Scalar { text, plain: false }, at });
            }
            '\'' | '"' => {
                self.save_key()?;
                self.allow_simple_key = false;
                let at = self.mark();
                let text = self.quoted_scalar(c == '"')?;
                self.tokens.push(Token { tok: Tok::Scalar { text, plain: false }, at });
            }
            _ => {
                let starts_plain = !(is_blankz(c) || "-?:,[]{}#&*!|>'\"%@`".contains(c))
                    || (!next_blank && (c == '-' || (!self.in_flow() && (c == '?' || c == ':'))));
                if !starts_plain {
                    return self.fail("這個字元不能作為值的開頭");
                }
                self.save_key()?;
                self.allow_simple_key = false;
                let at = self.mark();
                let text = self.plain_scalar();
                self.tokens.push(Token { tok: Tok::Scalar { text, plain: true }, at });
            }
        }
        Ok(())
    }

    fn unsupported(&mut self, reason: &'static str) -> Scan<()> {
        self.push(Tok::Unsupported(reason));
        // 後面的內容不必再看:`Parser` 讀到這裡一定報錯
        self.push(Tok::End);
        Ok(())
    }

    fn end_block_context(&mut self) -> Scan<()> {
        self.unwind_indent(-1);
        self.remove_key()?;
        self.allow_simple_key = false;
        Ok(())
    }

    fn fetch_value(&mut self) -> Scan<()> {
        let level = self.keys.len() - 1;
        if let Some(key) = self.keys[level].take() {
            self.tokens.insert(key.token, Token { tok: Tok::Key, at: key.at });
            if !self.in_flow() && self.add_indent(key.at.column as isize) {
                self.tokens.insert(key.token, Token { tok: Tok::BlockMapStart, at: key.at });
            }
            self.allow_simple_key = false;
        } else {
            self.block_start(Tok::BlockMapStart, "這裡不能有「:」")?;
            self.allow_simple_key = !self.in_flow();
            self.remove_key()?;
        }
        self.push(Tok::Value);
        self.forward(1);
        Ok(())
    }

    /// 區塊樣式的 `-`、`?`、`:`:必要時開始新的區塊集合。
    fn block_start(&mut self, start: Tok, misplaced: &'static str) -> Scan<()> {
        if !self.in_flow() {
            if !self.allow_simple_key {
                return self.fail(misplaced);
            }
            if self.add_indent(self.column as isize) {
                self.push(start);
            }
        }
        Ok(())
    }

    fn drop_stale_keys(&mut self) -> Scan<()> {
        for slot in &mut self.keys {
            if slot.as_ref().is_some_and(|k| k.at.line != self.line || self.index - k.index > MAX_SIMPLE_KEY) {
                let key = slot.take().expect("剛檢查過");
                if key.required {
                    return Err((key.at, "找不到鍵後面的「:」"));
                }
            }
        }
        Ok(())
    }

    fn save_key(&mut self) -> Scan<()> {
        if self.allow_simple_key {
            let required = !self.in_flow() && self.indent == self.column as isize;
            self.remove_key()?;
            let key = SimpleKey { token: self.tokens.len(), required, index: self.index, at: self.mark() };
            *self.keys.last_mut().expect("至少一層") = Some(key);
        }
        Ok(())
    }

    fn remove_key(&mut self) -> Scan<()> {
        match self.keys.last_mut().expect("至少一層").take() {
            Some(key) if key.required => Err((key.at, "找不到鍵後面的「:」")),
            _ => Ok(()),
        }
    }

    fn unwind_indent(&mut self, column: isize) {
        while !self.in_flow() && self.indent > column {
            self.indent = self.indents.pop().expect("與 add_indent 成對");
            self.push(Tok::BlockEnd);
        }
    }

    fn add_indent(&mut self, column: isize) -> bool {
        let deeper = self.indent < column;
        if deeper {
            self.indents.push(self.indent);
            self.indent = column;
        }
        deeper
    }

    fn skip_to_next_token(&mut self) {
        if self.index == 0 && self.peek(0) == '\u{FEFF}' {
            self.forward(1);
        }
        loop {
            self.skip_spaces_and_comment();
            if self.line_break().is_none() {
                return;
            }
            if !self.in_flow() {
                self.allow_simple_key = true;
            }
        }
    }

    fn skip_spaces_and_comment(&mut self) {
        while self.peek(0) == ' ' {
            self.forward(1);
        }
        if self.peek(0) == '#' {
            while !is_breakz(self.peek(0)) {
                self.forward(1);
            }
        }
    }

    /// 讀過一個換行;`\r\n`、`\r`、U+0085 正規化為 `\n`,U+2028、U+2029 保留。
    fn line_break(&mut self) -> Option<char> {
        match self.peek(0) {
            '\r' if self.peek(1) == '\n' => {
                self.forward(2);
                Some('\n')
            }
            '\r' | '\n' | '\u{85}' => {
                self.forward(1);
                Some('\n')
            }
            c @ ('\u{2028}' | '\u{2029}') => {
                self.forward(1);
                Some(c)
            }
            _ => None,
        }
    }

    fn take_while(&mut self, out: &mut String, f: impl Fn(char) -> bool) {
        while f(self.peek(0)) {
            out.push(self.peek(0));
            self.forward(1);
        }
    }

    fn block_scalar(&mut self, folded: bool) -> Scan<String> {
        self.forward(1);
        let (mut keep, mut increment) = (None, None);
        for _ in 0..2 {
            match self.peek(0) {
                c @ ('+' | '-') if keep.is_none() => keep = Some(c == '+'),
                '0' if increment.is_none() => return self.fail("區塊純量的縮排必須為 1–9"),
                c @ '1'..='9' if increment.is_none() => increment = Some(c as isize - '0' as isize),
                _ => break,
            }
            self.forward(1);
        }
        if !(self.peek(0) == ' ' || is_breakz(self.peek(0))) {
            return self.fail("區塊純量的標頭不正確");
        }
        self.skip_spaces_and_comment();
        if !is_breakz(self.peek(0)) {
            return self.fail("區塊純量的標頭不正確");
        }
        self.line_break();

        let min_indent = (self.indent + 1).max(1);
        let mut breaks = String::new();
        let indent = match increment {
            Some(n) => {
                let indent = (min_indent + n - 1) as usize;
                self.block_breaks(indent, &mut breaks);
                indent
            }
            None => {
                let mut widest = 0;
                loop {
                    if self.peek(0) == ' ' {
                        self.forward(1);
                        widest = widest.max(self.column);
                    } else if let Some(b) = self.line_break() {
                        breaks.push(b);
                    } else {
                        break;
                    }
                }
                widest.max(min_indent as usize)
            }
        };
        let mut out = String::new();
        let mut line_break = None;
        while self.column == indent && self.peek(0) != '\0' {
            out += &breaks;
            let starts_with_text = !matches!(self.peek(0), ' ' | '\t');
            self.take_while(&mut out, |c| !is_breakz(c));
            line_break = self.line_break();
            breaks.clear();
            self.block_breaks(indent, &mut breaks);
            if self.column != indent || self.peek(0) == '\0' {
                break;
            }
            if folded && line_break == Some('\n') && starts_with_text && !matches!(self.peek(0), ' ' | '\t') {
                if breaks.is_empty() {
                    out.push(' ');
                }
            } else {
                out.extend(line_break);
            }
        }
        if keep != Some(false) {
            out.extend(line_break);
        }
        if keep == Some(true) {
            out += &breaks;
        }
        Ok(out)
    }

    fn block_breaks(&mut self, indent: usize, breaks: &mut String) {
        loop {
            while self.column < indent && self.peek(0) == ' ' {
                self.forward(1);
            }
            match self.line_break() {
                Some(b) => breaks.push(b),
                None => return,
            }
        }
    }

    fn quoted_scalar(&mut self, double: bool) -> Scan<String> {
        let quote = self.peek(0);
        self.forward(1);
        let mut out = String::new();
        self.quoted_text(double, &mut out)?;
        while self.peek(0) != quote {
            let mut spaces = String::new();
            self.take_while(&mut spaces, |c| c == ' ' || c == '\t');
            if self.peek(0) == '\0' {
                return self.fail("引號沒有結束");
            }
            match self.line_break() {
                Some(b) => self.folded_breaks(b, &mut out)?,
                None => out += &spaces,
            }
            self.quoted_text(double, &mut out)?;
        }
        self.forward(1);
        Ok(out)
    }

    /// 引號內換行的折疊:單一換行變空白,之後每個空行保留一個換行。
    fn folded_breaks(&mut self, first: char, out: &mut String) -> Scan<()> {
        let mut breaks = String::new();
        self.quoted_breaks(&mut breaks)?;
        if first != '\n' {
            out.push(first);
        } else if breaks.is_empty() {
            out.push(' ');
        }
        *out += &breaks;
        Ok(())
    }

    fn quoted_breaks(&mut self, breaks: &mut String) -> Scan<()> {
        loop {
            if self.at_document_indicator() {
                return self.fail("引號內出現文件分隔符號");
            }
            while matches!(self.peek(0), ' ' | '\t') {
                self.forward(1);
            }
            match self.line_break() {
                Some(b) => breaks.push(b),
                None => return Ok(()),
            }
        }
    }

    fn quoted_text(&mut self, double: bool, out: &mut String) -> Scan<()> {
        loop {
            self.take_while(out, |c| !(is_blankz(c) || matches!(c, '\'' | '"' | '\\')));
            match self.peek(0) {
                '\'' if !double && self.peek(1) == '\'' => {
                    out.push('\'');
                    self.forward(2);
                }
                c @ '\'' if double => {
                    out.push(c);
                    self.forward(1);
                }
                c @ ('"' | '\\') if !double => {
                    out.push(c);
                    self.forward(1);
                }
                '\\' => {
                    self.forward(1);
                    self.escape_sequence(out)?;
                }
                _ => return Ok(()),
            }
        }
    }

    fn escape_sequence(&mut self, out: &mut String) -> Scan<()> {
        let digits = match self.peek(0) {
            'x' => 2,
            'u' => 4,
            'U' => 8,
            c if is_break(c) => {
                self.line_break();
                return self.quoted_breaks(out);
            }
            c => {
                out.push(match c {
                    '0' => '\0',
                    'a' => '\u{07}',
                    'b' => '\u{08}',
                    't' | '\t' => '\t',
                    'n' => '\n',
                    'v' => '\u{0B}',
                    'f' => '\u{0C}',
                    'r' => '\r',
                    'e' => '\u{1B}',
                    ' ' | '"' | '\\' | '/' => c,
                    'N' => '\u{85}',
                    '_' => '\u{A0}',
                    'L' => '\u{2028}',
                    'P' => '\u{2029}',
                    _ => return self.fail("未知的跳脫字元"),
                });
                self.forward(1);
                return Ok(());
            }
        };
        self.forward(1);
        let mut code = 0u32;
        for k in 0..digits {
            match self.peek(k).to_digit(16) {
                Some(d) => code = (code << 4) | d,
                None => return self.fail("跳脫序列的十六進位位數不足"),
            }
        }
        match char::from_u32(code) {
            Some(c) => out.push(c),
            None => return self.fail("跳脫序列不是有效的字元"),
        }
        self.forward(digits);
        Ok(())
    }

    fn plain_scalar(&mut self) -> String {
        let indent = self.indent + 1;
        let flow = self.in_flow();
        let mut out = String::new();
        let mut spaces = String::new();
        while self.peek(0) != '#' {
            let mut n = 0;
            loop {
                let c = self.peek(n);
                let after = self.peek(n + 1);
                if is_blankz(c)
                    || (c == ':' && (is_blankz(after) || (flow && ",[]{}".contains(after))))
                    || (flow && ",?[]{}".contains(c))
                {
                    break;
                }
                n += 1;
            }
            if n == 0 {
                break;
            }
            self.allow_simple_key = false;
            out += &spaces;
            out.extend(&self.buf[self.index..self.index + n]);
            self.forward(n);
            spaces = self.plain_spaces();
            if spaces.is_empty() || self.peek(0) == '#' || (!flow && (self.column as isize) < indent) {
                break;
            }
        }
        out
    }

    /// 兩段文字之間的空白或換行;空字串表示純量到此為止。
    fn plain_spaces(&mut self) -> String {
        let mut out = String::new();
        self.take_while(&mut out, |c| c == ' ');
        let Some(first) = self.line_break() else { return out };
        self.allow_simple_key = true;
        out.clear();
        if self.at_document_indicator() {
            return out;
        }
        let mut breaks = String::new();
        loop {
            if self.peek(0) == ' ' {
                self.forward(1);
            } else if let Some(b) = self.line_break() {
                breaks.push(b);
                if self.at_document_indicator() {
                    return out;
                }
            } else {
                break;
            }
        }
        if first != '\n' {
            out.push(first);
        } else if breaks.is_empty() {
            out.push(' ');
        }
        out + &breaks
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    path: Vec<Part>,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.tokens[self.pos].tok
    }

    fn at(&self) -> Mark {
        self.tokens[self.pos].at
    }

    /// `Tok::End` 永遠是最後一個,不會被讀過頭。
    fn eat(&mut self, tok: &Tok) -> bool {
        let hit = self.peek() == tok;
        if hit {
            self.pos += 1;
        }
        hit
    }

    fn next_is(&self, any: &[Tok]) -> bool {
        any.contains(self.peek())
    }

    fn error(&self, at: Mark, reason: impl Into<String>) -> ConfigError {
        at.error(format_path(&self.path), reason)
    }

    /// 目前的 token 不在預期之內;不支援的語法報自己的原因。
    fn unexpected<T>(&self, reason: &str) -> Result<T, ConfigError> {
        let reason = if let Tok::Unsupported(r) = self.peek() { r } else { reason };
        Err(self.error(self.at(), reason))
    }

    fn document(mut self) -> Result<Node, ConfigError> {
        let explicit = self.eat(&Tok::DocStart);
        if self.next_is(&[Tok::End]) || (explicit && self.next_is(&[Tok::DocStart, Tok::DocEnd])) {
            return Err(self.error(self.at(), "設定檔沒有內容"));
        }
        let root = self.node(true, false, 0)?;
        while self.eat(&Tok::DocEnd) {}
        if !self.next_is(&[Tok::End]) {
            return self.unexpected("只能有一份文件,或縮排不一致");
        }
        Ok(root)
    }

    fn node(&mut self, block: bool, indentless: bool, depth: usize) -> Result<Node, ConfigError> {
        let at = self.at();
        if let Tok::Scalar { text, plain } = &mut self.tokens[self.pos].tok {
            let (text, plain) = (std::mem::take(text), *plain);
            self.pos += 1;
            return if plain { resolve(text).map_err(|reason| self.error(at, reason)) } else { Ok(Node::Str(text)) };
        }
        let start = match self.peek() {
            Tok::FlowSeqStart => Tok::FlowSeqStart,
            Tok::FlowMapStart => Tok::FlowMapStart,
            Tok::BlockSeqStart if block => Tok::BlockSeqStart,
            Tok::BlockMapStart if block => Tok::BlockMapStart,
            Tok::BlockEntry if indentless => Tok::BlockEntry,
            _ => return self.unexpected("這裡應該有值"),
        };
        if depth >= MAX_DEPTH {
            return Err(self.error(at, format!("巢狀深度超過 {MAX_DEPTH} 層")));
        }
        if start != Tok::BlockEntry {
            self.pos += 1;
        }
        match start {
            Tok::FlowSeqStart => self.flow_seq(depth + 1),
            Tok::FlowMapStart => self.flow_map(depth + 1),
            Tok::BlockMapStart => self.block_map(depth + 1),
            _ => self.block_seq(start == Tok::BlockEntry, depth + 1),
        }
    }

    /// 下一個 token 在 `empty` 內時是空值(null),否則讀一個節點。
    fn node_or_null(&mut self, empty: &[Tok], block: bool, indentless: bool, depth: usize) -> Result<Node, ConfigError> {
        if self.next_is(empty) { Ok(Node::Null) } else { self.node(block, indentless, depth) }
    }

    /// `indentless`:mapping 的值是沒有多縮排的清單,結尾沒有 `BlockEnd`。
    fn block_seq(&mut self, indentless: bool, depth: usize) -> Result<Node, ConfigError> {
        let empty: &[Tok] = if indentless {
            &[Tok::BlockEntry, Tok::Key, Tok::Value, Tok::BlockEnd]
        } else {
            &[Tok::BlockEntry, Tok::BlockEnd]
        };
        let mut out = Vec::new();
        while self.eat(&Tok::BlockEntry) {
            self.path.push(Part::Index(out.len()));
            out.push(self.node_or_null(empty, true, false, depth)?);
            self.path.pop();
        }
        if !indentless && !self.eat(&Tok::BlockEnd) {
            return self.unexpected("清單的縮排不正確");
        }
        Ok(Node::Seq(out))
    }

    fn block_map(&mut self, depth: usize) -> Result<Node, ConfigError> {
        const EMPTY: [Tok; 3] = [Tok::Key, Tok::Value, Tok::BlockEnd];
        let mut out = MapBuilder::default();
        while self.eat(&Tok::Key) {
            let at = self.at();
            let key = self.node_or_null(&EMPTY, true, true, depth)?;
            self.enter(&mut out, key, at)?;
            let value = if self.eat(&Tok::Value) { self.node_or_null(&EMPTY, true, true, depth)? } else { Node::Null };
            self.leave(&mut out, value);
        }
        if !self.eat(&Tok::BlockEnd) {
            return self.unexpected("鍵的縮排不正確");
        }
        Ok(Node::Map(out.entries))
    }

    fn flow_seq(&mut self, depth: usize) -> Result<Node, ConfigError> {
        const EMPTY: [Tok; 3] = [Tok::Value, Tok::FlowEntry, Tok::FlowSeqEnd];
        let mut out = Vec::new();
        while !self.next_is(&[Tok::FlowSeqEnd]) {
            if !out.is_empty() && !self.eat(&Tok::FlowEntry) {
                return self.unexpected("清單項目之間應為「,」或「]」");
            }
            if self.next_is(&[Tok::FlowSeqEnd]) {
                break;
            }
            self.path.push(Part::Index(out.len()));
            let at = self.at();
            let item = if self.eat(&Tok::Key) {
                // `[a: b]` 是只有一個鍵的 mapping
                if depth >= MAX_DEPTH {
                    return Err(self.error(at, format!("巢狀深度超過 {MAX_DEPTH} 層")));
                }
                let mut pair = MapBuilder::default();
                let key = self.node_or_null(&EMPTY, false, false, depth + 1)?;
                self.enter(&mut pair, key, at)?;
                let value = if self.eat(&Tok::Value) { self.node_or_null(&EMPTY[1..], false, false, depth + 1)? } else { Node::Null };
                self.leave(&mut pair, value);
                Node::Map(pair.entries)
            } else {
                self.node(false, false, depth)?
            };
            self.path.pop();
            out.push(item);
        }
        self.pos += 1;
        Ok(Node::Seq(out))
    }

    fn flow_map(&mut self, depth: usize) -> Result<Node, ConfigError> {
        const EMPTY: [Tok; 3] = [Tok::Value, Tok::FlowEntry, Tok::FlowMapEnd];
        let mut out = MapBuilder::default();
        while !self.next_is(&[Tok::FlowMapEnd]) {
            if !out.entries.is_empty() && !self.eat(&Tok::FlowEntry) {
                return self.unexpected("鍵值之間應為「,」或「}」");
            }
            if self.next_is(&[Tok::FlowMapEnd]) {
                break;
            }
            let explicit = self.eat(&Tok::Key);
            let at = self.at();
            let key = if explicit { self.node_or_null(&EMPTY, false, false, depth)? } else { self.node(false, false, depth)? };
            self.enter(&mut out, key, at)?;
            // 沒有 `Key` 的項目(`{a}`)值為空,後面不會接 `Value`
            let value =
                if explicit && self.eat(&Tok::Value) { self.node_or_null(&EMPTY[1..], false, false, depth)? } else { Node::Null };
            self.leave(&mut out, value);
        }
        self.pos += 1;
        Ok(Node::Map(out.entries))
    }

    /// 檢查鍵並把它加入路徑;讀完值後以 `leave` 收回。
    fn enter(&mut self, map: &mut MapBuilder, key: Node, at: Mark) -> Result<(), ConfigError> {
        let Node::Str(key) = key else { return Err(self.error(at, "鍵必須是字串")) };
        self.path.push(Part::Key(key.clone()));
        if !map.seen.insert(key) {
            return Err(self.error(at, "重複的鍵"));
        }
        Ok(())
    }

    fn leave(&mut self, map: &mut MapBuilder, value: Node) {
        if let Some(Part::Key(key)) = self.path.pop() {
            map.entries.push((key, value));
        }
    }
}

#[derive(Default)]
struct MapBuilder {
    entries: Vec<(String, Node)>,
    seen: HashSet<String>,
}

/// plain 純量的型別:bool 只認 true/false,日期與 `<<` 是字串;其餘依 YAML 1.1。
fn resolve(text: String) -> Result<Node, &'static str> {
    if scalar::is_null(&text) {
        Ok(Node::Null)
    } else if text.eq_ignore_ascii_case("true") {
        Ok(Node::Bool(true))
    } else if text.eq_ignore_ascii_case("false") {
        Ok(Node::Bool(false))
    } else if scalar::is_float(&text) {
        scalar::float_value(&text).map(Node::Float)
    } else if scalar::is_int(&text) {
        scalar::int_value(&text).map(Node::Int)
    } else if text == "=" {
        Err("不支援單獨的「=」,請加引號")
    } else {
        Ok(Node::Str(text))
    }
}

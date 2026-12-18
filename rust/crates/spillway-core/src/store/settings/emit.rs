//! YAML 輸出:PyYAML `emitter.py` 在 `configio.DUMP_KWARGS` 下會走到的部分(區塊樣式、不折行、清單縮排、沒有 alias)。
//! 輸出必須與 Python 版逐位元組相同(決策 10),狀態變數與原始碼一一對應。

use super::node::Node;
use super::scalar;

const INDENT: usize = 2;
/// `check_simple_key` 以「縮寫 tag `!!str` 加鍵長 < 128」判斷能否寫成 `key: value`。
const SIMPLE_KEY_MAX: usize = 128 - "!!str".len();

pub(super) fn render(root: &Node) -> String {
    let mut e = Emitter { out: String::new(), column: 0, whitespace: true, indention: true, indent: None };
    e.node(root, false);
    e.indent = None;
    e.write_indent();
    e.out
}

struct Emitter {
    out: String,
    column: usize,
    whitespace: bool,
    indention: bool,
    indent: Option<usize>,
}

fn is_break(c: char) -> bool {
    matches!(c, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn is_blank(c: Option<&char>) -> bool {
    c.is_none_or(|c| is_break(*c) || matches!(c, '\0' | ' ' | '\t' | '\r'))
}

struct Analysis {
    multiline: bool,
    plain: bool,
    single: bool,
}

/// `analyze_scalar` 中區塊樣式用得到的結果。
fn analyze(s: &[char]) -> Analysis {
    if s.is_empty() {
        return Analysis { multiline: false, plain: true, single: true };
    }
    let first = s[0];
    let mut indicators = s.starts_with(&['-', '-', '-'])
        || s.starts_with(&['.', '.', '.'])
        || "#,[]{}&*!|>'\"%@`".contains(first)
        || ("?:-".contains(first) && is_blank(s.get(1)));
    let (mut multiline, mut special, mut break_space, mut space_break) = (false, false, false, false);
    for (i, &c) in s.iter().enumerate() {
        let prev = (i > 0).then(|| s[i - 1]);
        if i > 0 && ((c == ':' && is_blank(s.get(i + 1))) || (c == '#' && is_blank(prev.as_ref()))) {
            indicators = true;
        }
        multiline |= is_break(c);
        let printable = c == '\n'
            || matches!(c, ' '..='~' | '\u{85}' | '\u{A0}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFE}') && c != '\u{FEFF}';
        special |= !printable;
        break_space |= c == ' ' && prev.is_some_and(is_break);
        space_break |= is_break(c) && prev == Some(' ');
    }
    let edge = |c: char| c == ' ' || is_break(c);
    let plain = !(edge(first) || edge(s[s.len() - 1]) || break_space || space_break || special || multiline || indicators);
    Analysis { multiline, plain, single: !(break_space || space_break || special) }
}

impl Emitter {
    fn put(&mut self, s: &str) {
        self.column += s.chars().count();
        self.out.push_str(s);
    }

    fn indicator(&mut self, s: &str, need_whitespace: bool, indention: bool) {
        if need_whitespace && !self.whitespace {
            self.put(" ");
        }
        self.put(s);
        self.whitespace = false;
        self.indention &= indention;
    }

    fn line_break(&mut self) {
        self.out.push('\n');
        self.whitespace = true;
        self.indention = true;
        self.column = 0;
    }

    fn write_indent(&mut self) {
        let indent = self.indent.unwrap_or(0);
        if !self.indention || self.column > indent || (self.column == indent && !self.whitespace) {
            self.line_break();
        }
        if self.column < indent {
            self.whitespace = true;
            self.put(&" ".repeat(indent - self.column));
        }
    }

    fn node(&mut self, node: &Node, simple_key: bool) {
        match node {
            Node::Null => self.plain("null"),
            Node::Bool(b) => self.plain(if *b { "true" } else { "false" }),
            Node::Int(i) => self.plain(&i.to_string()),
            Node::Float(f) => self.plain(&float_text(*f)),
            Node::Str(s) => self.string(s, simple_key),
            Node::Seq(v) if v.is_empty() => self.empty("[", "]"),
            Node::Map(m) if m.is_empty() => self.empty("{", "}"),
            Node::Seq(v) => {
                let outer = self.push_block();
                for item in v {
                    self.write_indent();
                    self.indicator("-", true, true);
                    self.node(item, false);
                }
                self.indent = outer;
            }
            Node::Map(m) => {
                let outer = self.push_block();
                for (key, value) in m {
                    self.write_indent();
                    if simple(key) {
                        self.string(key, true);
                        self.indicator(":", false, false);
                    } else {
                        self.indicator("?", true, true);
                        self.string(key, false);
                        self.write_indent();
                        self.indicator(":", true, true);
                    }
                    self.node(value, false);
                }
                self.indent = outer;
            }
        }
    }

    fn push_block(&mut self) -> Option<usize> {
        let outer = self.indent;
        self.indent = Some(outer.map_or(0, |i| i + INDENT));
        outer
    }

    fn empty(&mut self, open: &str, close: &str) {
        self.indicator(open, true, false);
        self.indicator(close, false, false);
    }

    fn plain(&mut self, text: &str) {
        if !self.whitespace {
            self.put(" ");
        }
        self.whitespace = false;
        self.indention = false;
        self.put(text);
    }

    fn string(&mut self, text: &str, simple_key: bool) {
        let chars: Vec<char> = text.chars().collect();
        let a = analyze(&chars);
        // `configio._represent_str`:含這三個字元的字串一律雙引號
        let forced = chars.iter().any(|c| matches!(c, '\u{85}' | '\u{2028}' | '\u{2029}'));
        if !forced && a.plain && !scalar::needs_quotes(text) {
            self.plain(text);
        } else if !forced && a.single && !(simple_key && a.multiline) {
            self.single_quoted(&chars);
        } else {
            self.double_quoted(&chars);
        }
    }

    fn single_quoted(&mut self, text: &[char]) {
        // 純量的續行比所在層多縮一層(`expect_scalar` 的 `increase_indent(flow=True)`)
        let outer = self.indent;
        self.indent = Some(outer.map_or(INDENT, |i| i + INDENT));
        self.indicator("'", true, false);
        let mut i = 0;
        while i < text.len() {
            match text[i] {
                '\n' => {
                    // 單引號內 n 個換行要寫成 n + 1 個
                    self.line_break();
                    while text.get(i) == Some(&'\n') {
                        self.line_break();
                        i += 1;
                    }
                    self.write_indent();
                    continue;
                }
                '\'' => self.put("''"),
                c => self.put(c.encode_utf8(&mut [0; 4])),
            }
            i += 1;
        }
        self.indicator("'", false, false);
        self.indent = outer;
    }

    fn double_quoted(&mut self, text: &[char]) {
        self.indicator("\"", true, false);
        for &c in text {
            let short = match c {
                '\0' => '0',
                '\u{07}' => 'a',
                '\u{08}' => 'b',
                '\t' => 't',
                '\n' => 'n',
                '\u{0B}' => 'v',
                '\u{0C}' => 'f',
                '\r' => 'r',
                '\u{1B}' => 'e',
                '"' => '"',
                '\\' => '\\',
                '\u{85}' => 'N',
                '\u{2028}' => 'L',
                '\u{2029}' => 'P',
                _ => {
                    let n = c as u32;
                    if matches!(c, ' '..='~' | '\u{A0}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}') && c != '\u{FEFF}' {
                        self.put(c.encode_utf8(&mut [0; 4]));
                    } else if n <= 0xFF {
                        self.put(&format!("\\x{n:02X}"));
                    } else if n <= 0xFFFF {
                        self.put(&format!("\\u{n:04X}"));
                    } else {
                        self.put(&format!("\\U{n:08X}"));
                    }
                    continue;
                }
            };
            self.put(&format!("\\{short}"));
        }
        self.indicator("\"", false, false);
    }
}

fn simple(key: &str) -> bool {
    !key.is_empty() && !key.chars().any(is_break) && key.chars().count() < SIMPLE_KEY_MAX
}

/// `represent_float`:Python `repr(float)`,指數形式沒有小數點時補 `.0`。
fn float_text(x: f64) -> String {
    if x.is_nan() {
        return ".nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { ".inf" } else { "-.inf" }.into();
    }
    let sci = format!("{x:e}");
    let (mantissa, exp) = sci.split_once('e').expect("`{:e}` 一定有指數");
    let exp: i32 = exp.parse().expect("`{:e}` 的指數是整數");
    if x == 0.0 || (-4..16).contains(&exp) {
        let s = x.to_string();
        return if s.contains('.') { s } else { s + ".0" };
    }
    let dot = if mantissa.contains('.') { "" } else { ".0" };
    format!("{mantissa}{dot}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
}

//! GUI 測試第 4 層(CHG-20261201-02 T13;決策 14;design D47):在 Windows 互動式桌面工作階段啟動真實的
//! `spillway-desktop.exe`,經 UI Automation 走訪與操作。
//!
//! UIA 由 Windows 內建的 .NET `UIAutomationClient` 驅動(`src/uia.ps1`,執行時寫到暫存檔再以 `powershell -File` 執行):
//! `windows-sys` 只提供 UIA COM 介面的不透明指標,決策 17 的相依清單也沒有 UIA crate,改走系統內建元件,不新增相依
//! (施工偏差 X9)。本 crate 的純函式(走訪紀錄格式化)在兩個 OS 都編譯與測試。

use serde_json_free::Node;

/// 不引入 serde:走訪結果的 JSON 以極小的手寫解析器讀入(只需要 role、name、children 三個欄位)。
pub mod serde_json_free {
    /// UIA 控制檢視樹的一個節點。
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Node {
        pub role: String,
        pub name: String,
        pub children: Vec<Node>,
    }

    /// 解析 `uia.ps1 walk` 的輸出(`{"role":..,"name":..,"children":[..]}`,字串含 JSON 跳脫)。
    pub fn parse(s: &str) -> Result<Node, String> {
        let mut p = P { b: s.as_bytes(), i: 0 };
        let v = p.value()?;
        p.ws();
        if p.i != p.b.len() {
            return Err(format!("多餘的內容於位置 {}", p.i));
        }
        to_node(&v)
    }

    #[derive(Debug, Clone)]
    enum V {
        S(String),
        A(Vec<V>),
        O(Vec<(String, V)>),
        Other,
    }

    fn to_node(v: &V) -> Result<Node, String> {
        let V::O(fields) = v else { return Err("節點必須是物件".into()) };
        let get = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v);
        let text = |k: &str| match get(k) {
            Some(V::S(s)) => s.clone(),
            _ => String::new(),
        };
        let children = match get("children") {
            Some(V::A(items)) => items.iter().map(to_node).collect::<Result<_, _>>()?,
            Some(o @ V::O(_)) => vec![to_node(o)?], // PowerShell 把單一元素的陣列展開成物件
            _ => Vec::new(),
        };
        Ok(Node { role: text("role"), name: text("name"), children })
    }

    struct P<'a> {
        b: &'a [u8],
        i: usize,
    }

    impl P<'_> {
        fn ws(&mut self) {
            while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
        }
        fn peek(&mut self) -> Option<u8> {
            self.ws();
            self.b.get(self.i).copied()
        }
        fn expect(&mut self, c: u8) -> Result<(), String> {
            if self.peek() == Some(c) {
                self.i += 1;
                Ok(())
            } else {
                Err(format!("位置 {} 應為 {:?}", self.i, c as char))
            }
        }
        fn value(&mut self) -> Result<V, String> {
            match self.peek() {
                Some(b'{') => {
                    self.i += 1;
                    let mut out = Vec::new();
                    if self.peek() == Some(b'}') {
                        self.i += 1;
                        return Ok(V::O(out));
                    }
                    loop {
                        let k = match self.value()? {
                            V::S(s) => s,
                            _ => return Err("物件的鍵必須是字串".into()),
                        };
                        self.expect(b':')?;
                        out.push((k, self.value()?));
                        match self.peek() {
                            Some(b',') => self.i += 1,
                            Some(b'}') => {
                                self.i += 1;
                                return Ok(V::O(out));
                            }
                            _ => return Err(format!("位置 {} 物件未結束", self.i)),
                        }
                    }
                }
                Some(b'[') => {
                    self.i += 1;
                    let mut out = Vec::new();
                    if self.peek() == Some(b']') {
                        self.i += 1;
                        return Ok(V::A(out));
                    }
                    loop {
                        out.push(self.value()?);
                        match self.peek() {
                            Some(b',') => self.i += 1,
                            Some(b']') => {
                                self.i += 1;
                                return Ok(V::A(out));
                            }
                            _ => return Err(format!("位置 {} 陣列未結束", self.i)),
                        }
                    }
                }
                Some(b'"') => self.string().map(V::S),
                Some(_) => {
                    while self.i < self.b.len() && !matches!(self.b[self.i], b',' | b'}' | b']') && !self.b[self.i].is_ascii_whitespace() {
                        self.i += 1;
                    }
                    Ok(V::Other)
                }
                None => Err("輸入提前結束".into()),
            }
        }
        fn string(&mut self) -> Result<String, String> {
            self.expect(b'"')?;
            let mut units: Vec<u16> = Vec::new();
            let mut out = String::new();
            let flush = |units: &mut Vec<u16>, out: &mut String| {
                out.push_str(&String::from_utf16_lossy(units));
                units.clear();
            };
            loop {
                let Some(&c) = self.b.get(self.i) else { return Err("字串未結束".into()) };
                self.i += 1;
                match c {
                    b'"' => {
                        flush(&mut units, &mut out);
                        return Ok(out);
                    }
                    b'\\' => {
                        let e = *self.b.get(self.i).ok_or("跳脫未結束")?;
                        self.i += 1;
                        match e {
                            b'u' => {
                                let hex = std::str::from_utf8(self.b.get(self.i..self.i + 4).ok_or("\\u 不完整")?).map_err(|_| "\\u")?;
                                units.push(u16::from_str_radix(hex, 16).map_err(|_| "\\u 不是十六進位")?);
                                self.i += 4;
                            }
                            _ => {
                                flush(&mut units, &mut out);
                                out.push(match e {
                                    b'n' => '\n',
                                    b't' => '\t',
                                    b'r' => '\r',
                                    b'b' => '\u{8}',
                                    b'f' => '\u{c}',
                                    other => other as char,
                                });
                            }
                        }
                    }
                    _ => {
                        flush(&mut units, &mut out);
                        // 原樣的 UTF-8 位元組:找出這個字元的完整長度
                        let start = self.i - 1;
                        let len = match c {
                            0x00..=0x7f => 1,
                            0xc0..=0xdf => 2,
                            0xe0..=0xef => 3,
                            _ => 4,
                        };
                        let end = (start + len).min(self.b.len());
                        out.push_str(&String::from_utf8_lossy(&self.b[start..end]));
                        self.i = end;
                    }
                }
            }
        }
    }
}

/// 走訪紀錄的文字格式:每個元件一行,`兩個空白 × 深度` + `角色 "名稱"`。
pub fn format_walk(root: &Node) -> String {
    fn go(n: &Node, depth: usize, out: &mut String) {
        out.push_str(&"  ".repeat(depth));
        out.push_str(&n.role);
        out.push_str(" \"");
        out.push_str(&n.name);
        out.push_str("\"\n");
        for c in &n.children {
            go(c, depth + 1, out);
        }
    }
    let mut out = String::new();
    go(root, 0, &mut out);
    out
}

/// 樹中是否有指定角色與名稱的元件。
pub fn contains(root: &Node, role: &str, name: &str) -> bool {
    (root.role == role && root.name == name) || root.children.iter().any(|c| contains(c, role, name))
}

/// UIA 驅動腳本的內容(測試時寫到暫存檔)。
pub const UIA_SCRIPT: &str = include_str!("uia.ps1");

#[cfg(test)]
mod tests {
    use super::serde_json_free::{Node, parse};
    use super::*;

    fn n(role: &str, name: &str, children: Vec<Node>) -> Node {
        Node { role: role.into(), name: name.into(), children }
    }

    #[test]
    fn format_fixed_tree() {
        let t = n("Window", "Spillway 溢流閘", vec![n("Button", "總覽", vec![]), n("Group", "", vec![n("Text", "資料目錄 C:\\x", vec![])])]);
        assert_eq!(format_walk(&t), "Window \"Spillway 溢流閘\"\n  Button \"總覽\"\n  Group \"\"\n    Text \"資料目錄 C:\\x\"\n");
        assert!(contains(&t, "Text", "資料目錄 C:\\x"));
        assert!(!contains(&t, "Button", "成員"));
    }

    #[test]
    fn parse_powershell_json_shapes() {
        // ConvertTo-Json:中文可能被跳脫成 \uXXXX;單一子節點被展開成物件;空陣列為 []
        let s = r#"{"role":"Window","name":"Spillway \u6ea2\u6d41\u9598","children":[{"role":"Button","name":"總覽","children":[]},{"role":"Pane","name":"a\"b\\c","children":{"role":"Text","name":"x","children":[]}}]}"#;
        let t = parse(s).unwrap();
        assert_eq!(t.name, "Spillway 溢流閘");
        assert_eq!(t.children[0].name, "總覽");
        assert_eq!(t.children[1].name, "a\"b\\c");
        assert_eq!(t.children[1].children, vec![n("Text", "x", vec![])]);
        assert!(parse("{").is_err());
        assert!(parse(r#"{"role":"X"} trailing"#).is_err());
    }
}

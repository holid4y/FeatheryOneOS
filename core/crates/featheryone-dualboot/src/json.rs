//! JSON that preserves key order and writes text exactly as Python's `json` does. The files
//! shared with the Windows side (`state.json`, `discord.json`, Equicord's `settings.json`)
//! are written and re-read by Python scripts and compared byte for byte against a frozen
//! reference, so `serde_json` (which sorts by key) will not do here.

use std::fmt;

use featheryone::python_json;

#[derive(Debug, thiserror::Error)]
pub enum JsonError {
    #[error("invalid JSON: {message}")]
    Invalid { message: String },
}

/// A JSON value: a number keeps its text as it came, so it round-trips unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Json {
    Null,
    Bool(bool),
    /// The literal as it appeared in the file (integers and decimals round-trip byte for byte).
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    /// Keys in the order they are in (or were added), like a Python `dict`.
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn str(value: impl Into<String>) -> Json {
        Json::Str(value.into())
    }

    pub fn num(value: i64) -> Json {
        Json::Num(value.to_string())
    }

    pub fn obj(pairs: impl IntoIterator<Item = (&'static str, Json)>) -> Json {
        Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// The number's literal, as it came.
    pub fn as_num(&self) -> Option<&str> {
        match self {
            Json::Num(n) => Some(n),
            _ => None,
        }
    }

    /// The integer value of the literal (the `time` in discord.json, the sync's `int(wid)`).
    pub fn as_i64(&self) -> Option<i64> {
        self.as_num()?.parse().ok()
    }

    /// Python dict assignment: replaces the value in place and keeps the order; a new key
    /// goes to the end.
    pub fn set(&mut self, key: &str, value: Json) {
        if let Json::Obj(pairs) = self {
            for pair in pairs.iter_mut() {
                if pair.0 == key {
                    pair.1 = value;
                    return;
                }
            }
            pairs.push((key.to_owned(), value));
        }
    }

    /// Python truthiness (`if data.get(...)`): empty, zero, `false` and `null` are falsy.
    pub fn truthy(&self) -> bool {
        match self {
            Json::Null | Json::Bool(false) => false,
            Json::Bool(true) => true,
            Json::Num(n) => n.parse::<f64>().is_ok_and(|v| v != 0.0),
            Json::Str(s) => !s.is_empty(),
            Json::Arr(items) => !items.is_empty(),
            Json::Obj(pairs) => !pairs.is_empty(),
        }
    }

    /// The text as Python's `json.dumps` writes it: space indentation, `ensure_ascii` when
    /// requested and the same punctuation.
    pub fn dump(&self, indent: Option<usize>, ascii_only: bool) -> String {
        let mut out = String::new();
        self.write(&mut out, indent, ascii_only, 0);
        out
    }

    fn write(&self, out: &mut String, indent: Option<usize>, ascii_only: bool, depth: usize) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(true) => out.push_str("true"),
            Json::Bool(false) => out.push_str("false"),
            Json::Num(n) => out.push_str(n),
            Json::Str(s) => out.push_str(&python_json::string(s, ascii_only)),
            Json::Arr(items) => {
                if items.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    separate(out, indent, depth + 1, i == 0);
                    item.write(out, indent, ascii_only, depth + 1);
                }
                close(out, indent, depth);
                out.push(']');
            }
            Json::Obj(pairs) => {
                if pairs.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push('{');
                for (i, (key, value)) in pairs.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    separate(out, indent, depth + 1, i == 0);
                    out.push_str(&python_json::string(key, ascii_only));
                    out.push_str(": ");
                    value.write(out, indent, ascii_only, depth + 1);
                }
                close(out, indent, depth);
                out.push('}');
            }
        }
    }

    /// Python's `repr`, which is what `discord-vc status` prints for the JS result.
    pub fn py_repr(&self) -> String {
        match self {
            Json::Null => "None".into(),
            Json::Bool(true) => "True".into(),
            Json::Bool(false) => "False".into(),
            Json::Num(n) => n.clone(),
            Json::Str(s) => repr_string(s),
            Json::Arr(items) => {
                let parts: Vec<String> = items.iter().map(Json::py_repr).collect();
                format!("[{}]", parts.join(", "))
            }
            Json::Obj(pairs) => {
                let parts: Vec<String> = pairs
                    .iter()
                    .map(|(k, v)| format!("{}: {}", repr_string(k), v.py_repr()))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
        }
    }
}

/// Between one item and the next: with indentation, a line break; without it, the space of
/// Python's `", "` separator (the first item sits right against the opening bracket).
fn separate(out: &mut String, indent: Option<usize>, depth: usize, first: bool) {
    match indent {
        Some(width) => {
            out.push('\n');
            for _ in 0..depth * width {
                out.push(' ');
            }
        }
        None if first => {}
        None => out.push(' '),
    }
}

/// The closing of an object or array: it only goes to a new line when indenting.
fn close(out: &mut String, indent: Option<usize>, depth: usize) {
    if let Some(width) = indent {
        out.push('\n');
        for _ in 0..depth * width {
            out.push(' ');
        }
    }
}

/// Python's string repr: single quotes, unless the string has an apostrophe and no double
/// quotes (then it switches); control characters become escapes.
fn repr_string(value: &str) -> String {
    let has_single = value.contains('\'');
    let has_double = value.contains('"');
    let quote = if has_single && !has_double { '"' } else { '\'' };
    let mut out = String::with_capacity(value.len() + 2);
    out.push(quote);
    for c in value.chars() {
        let escaped = match c {
            '\\' => Some("\\\\".to_owned()),
            '\n' => Some("\\n".to_owned()),
            '\r' => Some("\\r".to_owned()),
            '\t' => Some("\\t".to_owned()),
            c if (c as u32) < 0x20 => Some(format!("\\x{:02x}", c as u32)),
            _ => None,
        };
        match escaped {
            Some(text) => out.push_str(&text),
            None if c == quote => {
                out.push('\\');
                out.push(c);
            }
            None => out.push(c),
        }
    }
    out.push(quote);
    out
}

impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.dump(None, false))
    }
}

struct Parser<'a> {
    text: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn fail(message: &str) -> JsonError {
        JsonError::Invalid {
            message: message.into(),
        }
    }

    fn skip_space(&mut self) {
        while let Some(&b) = self.text.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.pos).copied()
    }

    fn expect(&mut self, word: &str) -> Result<(), JsonError> {
        if self.text[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(())
        } else {
            Err(Self::fail("expected a value"))
        }
    }

    fn value(&mut self) -> Result<Json, JsonError> {
        self.skip_space();
        match self.peek() {
            None => Err(Self::fail("end of input before a value")),
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.expect("true").map(|_| Json::Bool(true)),
            Some(b'f') => self.expect("false").map(|_| Json::Bool(false)),
            Some(b'n') => self.expect("null").map(|_| Json::Null),
            Some(b'-') | Some(b'0'..=b'9') => self.number(),
            _ => Err(Self::fail("expected a value")),
        }
    }

    fn object(&mut self) -> Result<Json, JsonError> {
        self.pos += 1;
        let mut pairs = Vec::new();
        self.skip_space();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(pairs));
        }
        loop {
            self.skip_space();
            if self.peek() != Some(b'"') {
                return Err(Self::fail("expected a key name"));
            }
            let key = self.string()?;
            self.skip_space();
            if self.peek() != Some(b':') {
                return Err(Self::fail("expected ':' after the key"));
            }
            self.pos += 1;
            let value = self.value()?;
            pairs.push((key, value));
            self.skip_space();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(pairs));
                }
                _ => return Err(Self::fail("expected ',' or '}'")),
            }
        }
    }

    fn array(&mut self) -> Result<Json, JsonError> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_space();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.value()?);
            self.skip_space();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(Self::fail("expected ',' or ']'")),
            }
        }
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(&b) = self.text.get(self.pos) else {
                return Err(Self::fail("unterminated string"));
            };
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => out.push_str(&self.escape()?),
                0x00..=0x1f => return Err(Self::fail("control character in string")),
                _ => self.push_utf8(b, &mut out)?,
            }
        }
    }

    /// Continues a UTF-8 character from the first byte read.
    fn push_utf8(&mut self, first: u8, out: &mut String) -> Result<(), JsonError> {
        let len = match first {
            0x00..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Err(Self::fail("invalid byte in UTF-8")),
        };
        let start = self.pos - 1;
        let end = start + len;
        let slice = self
            .text
            .get(start..end)
            .ok_or_else(|| Self::fail("incomplete UTF-8 character"))?;
        let text = std::str::from_utf8(slice).map_err(|_| Self::fail("invalid byte in UTF-8"))?;
        out.push_str(text);
        self.pos = end;
        Ok(())
    }

    fn escape(&mut self) -> Result<String, JsonError> {
        let Some(&b) = self.text.get(self.pos) else {
            return Err(Self::fail("escape with no character"));
        };
        self.pos += 1;
        let text = match b {
            b'"' => "\"".to_owned(),
            b'\\' => "\\".to_owned(),
            b'/' => "/".to_owned(),
            b'b' => "\u{8}".to_owned(),
            b'f' => "\u{c}".to_owned(),
            b'n' => "\n".to_owned(),
            b'r' => "\r".to_owned(),
            b't' => "\t".to_owned(),
            b'u' => {
                let unit = self.hex4()?;
                if (0xd800..0xdc00).contains(&unit) {
                    // Surrogate pair: the following \uXXXX completes the character.
                    if self.text.get(self.pos..self.pos + 2) != Some(&b"\\u"[..]) {
                        return Err(Self::fail("surrogate without its pair"));
                    }
                    self.pos += 2;
                    let low = self.hex4()?;
                    if !(0xdc00..0xe000).contains(&low) {
                        return Err(Self::fail("invalid low surrogate"));
                    }
                    let c = 0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00);
                    char::from_u32(c)
                        .ok_or_else(|| Self::fail("character outside Unicode"))?
                        .to_string()
                } else if (0xdc00..0xe000).contains(&unit) {
                    return Err(Self::fail("lone low surrogate"));
                } else {
                    char::from_u32(unit)
                        .ok_or_else(|| Self::fail("character outside Unicode"))?
                        .to_string()
                }
            }
            _ => return Err(Self::fail("unknown escape")),
        };
        Ok(text)
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let slice = self
            .text
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| Self::fail("\\u with too few digits"))?;
        let text = std::str::from_utf8(slice).map_err(|_| Self::fail("\\u with too few digits"))?;
        let value =
            u32::from_str_radix(text, 16).map_err(|_| Self::fail("\\u with invalid digits"))?;
        self.pos += 4;
        Ok(value)
    }

    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let digits = |p: &mut Self| {
            while matches!(p.peek(), Some(b'0'..=b'9')) {
                p.pos += 1;
            }
        };
        digits(self);
        if self.peek() == Some(b'.') {
            self.pos += 1;
            digits(self);
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            digits(self);
        }
        let literal = std::str::from_utf8(&self.text[start..self.pos])
            .map_err(|_| Self::fail("invalid number"))?;
        if literal.is_empty() || literal == "-" {
            return Err(Self::fail("number without digits"));
        }
        Ok(Json::Num(literal.to_owned()))
    }
}

pub fn parse(text: &str) -> Result<Json, JsonError> {
    let mut parser = Parser {
        text: text.as_bytes(),
        pos: 0,
    };
    let value = parser.value()?;
    parser.skip_space();
    if parser.pos != parser.text.len() {
        return Err(JsonError::Invalid {
            message: "trailing content after the value".into(),
        });
    }
    Ok(value)
}

impl Json {
    pub fn parse(text: &str) -> Result<Json, JsonError> {
        parse(text)
    }
}

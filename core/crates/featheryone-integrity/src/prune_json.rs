//! JSON read and written the way Python's `json.dumps` does, preserving key order and using
//! `separators=(', ', ':')`: this is how the existing `wireplumber-state-prune` rewrites the
//! line of a pinned app (drops `target` and rewrites the rest of the value). `serde_json`
//! sorts keys, which would change the line; here the original write order is kept.

use std::fmt::Write;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    /// `None` means a syntax error: the caller keeps the line as it is.
    pub fn parse(text: &str) -> Option<Json> {
        let bytes = text.as_bytes();
        let mut at = 0;
        let value = value(text, &mut at)?;
        skip_space(bytes, &mut at);
        (at == bytes.len()).then_some(value)
    }

    /// Like `json.dumps(value, separators=(', ', ':'))`, with `ensure_ascii`.
    pub fn dumps(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => {
                let _ = write!(out, "{b}");
            }
            Json::Int(n) => {
                let _ = write!(out, "{n}");
            }
            // The debug format of f64 is the shortest representation that round-trips to the
            // same value, like Python's `repr`: 1.0 stays "1.0", 0.681483 stays "0.681483".
            Json::Float(f) => {
                let _ = write!(out, "{f:?}");
            }
            Json::Str(s) => out.push_str(&featheryone::python_json::string(s, true)),
            Json::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Object(fields) => {
                out.push('{');
                for (i, (key, value)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&featheryone::python_json::string(key, true));
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn skip_space(bytes: &[u8], at: &mut usize) {
    while *at < bytes.len() && bytes[*at].is_ascii_whitespace() {
        *at += 1;
    }
}

fn value(text: &str, at: &mut usize) -> Option<Json> {
    let bytes = text.as_bytes();
    skip_space(bytes, at);
    let byte = *bytes.get(*at)?;
    *at += 1;
    match byte {
        b'{' => {
            let mut fields = Vec::new();
            skip_space(bytes, at);
            if bytes.get(*at) == Some(&b'}') {
                *at += 1;
                return Some(Json::Object(fields));
            }
            loop {
                let key = string(text, at)?;
                skip_space(bytes, at);
                if bytes.get(*at) != Some(&b':') {
                    return None;
                }
                *at += 1;
                fields.push((key, value(text, at)?));
                skip_space(bytes, at);
                match bytes.get(*at) {
                    Some(b',') => *at += 1,
                    Some(b'}') => {
                        *at += 1;
                        return Some(Json::Object(fields));
                    }
                    _ => return None,
                }
            }
        }
        b'[' => {
            let mut items = Vec::new();
            skip_space(bytes, at);
            if bytes.get(*at) == Some(&b']') {
                *at += 1;
                return Some(Json::Array(items));
            }
            loop {
                items.push(value(text, at)?);
                skip_space(bytes, at);
                match bytes.get(*at) {
                    Some(b',') => *at += 1,
                    Some(b']') => {
                        *at += 1;
                        return Some(Json::Array(items));
                    }
                    _ => return None,
                }
            }
        }
        b'"' => Some(Json::Str(string_at(text, at)?)),
        b't' => (bytes[*at..].starts_with(b"rue")).then(|| {
            *at += 3;
            Json::Bool(true)
        }),
        b'f' => (bytes[*at..].starts_with(b"alse")).then(|| {
            *at += 4;
            Json::Bool(false)
        }),
        b'n' => (bytes[*at..].starts_with(b"ull")).then(|| {
            *at += 3;
            Json::Null
        }),
        b'-' | b'0'..=b'9' => number(text, at),
        _ => None,
    }
}

/// The contents of a string whose opening quote has already been consumed.
fn string_at(text: &str, at: &mut usize) -> Option<String> {
    let bytes = text.as_bytes();
    if !bytes[*at..].contains(&b'\\') {
        let end = bytes[*at..].iter().position(|&b| b == b'"')? + *at;
        let plain = text.get(*at..end)?;
        *at = end + 1;
        return Some(plain.to_owned());
    }
    let mut out = String::new();
    while *at < bytes.len() {
        let byte = bytes[*at];
        if byte == b'"' {
            *at += 1;
            return Some(out);
        }
        if byte == b'\\' {
            *at += 1;
            let escape = *bytes.get(*at)?;
            *at += 1;
            match escape {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{8}'),
                b'f' => out.push('\u{c}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    let hex = bytes.get(*at..*at + 4)?;
                    *at += 4;
                    let unit = u16::from_str_radix(&String::from_utf8_lossy(hex), 16).ok()?;
                    out.push(char::from_u32(u32::from(unit))?);
                }
                _ => return None,
            }
            continue;
        }
        if byte < 0x80 {
            out.push(byte as char);
            *at += 1;
            continue;
        }
        let c = text[*at..].chars().next()?;
        out.push(c);
        *at += c.len_utf8();
    }
    None
}

/// An object key, in quotes.
fn string(text: &str, at: &mut usize) -> Option<String> {
    let bytes = text.as_bytes();
    skip_space(bytes, at);
    (bytes.get(*at) == Some(&b'"')).then(|| *at += 1)?;
    string_at(text, at)
}

fn number(text: &str, at: &mut usize) -> Option<Json> {
    let bytes = text.as_bytes();
    let start = *at - 1;
    while *at < bytes.len() {
        match bytes[*at] {
            b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-' => *at += 1,
            _ => break,
        }
    }
    let literal = &bytes[start..*at];
    let parsed = std::str::from_utf8(literal).ok()?;
    if parsed.contains(['.', 'e', 'E']) {
        parsed.parse::<f64>().ok().map(Json::Float)
    } else {
        parsed.parse::<i64>().ok().map(Json::Int)
    }
}

#[cfg(test)]
mod tests {
    use super::Json;

    #[test]
    fn float_and_order_follow_json_dumps() {
        let value = Json::parse(
            "{\"channelMap\": [\"MONO\"], \"mute\": false, \"channelVolumes\": [1.000000, 0.681483], \"volume\": 1.000000}",
        )
        .unwrap();
        let without_volume = match value {
            Json::Object(fields) => {
                Json::Object(fields.into_iter().filter(|(k, _)| k != "volume").collect())
            }
            other => panic!("expected an object, got {other:?}"),
        };
        assert_eq!(
            without_volume.dumps(),
            "{\"channelMap\":[\"MONO\"], \"mute\":false, \"channelVolumes\":[1.0, 0.681483]}"
        );
    }

    #[test]
    fn broken_json_is_none() {
        assert_eq!(Json::parse("{\"target\": broken"), None);
        assert_eq!(Json::parse("{"), None);
    }

    #[test]
    fn escapes_round_trip() {
        let value = Json::parse(r#""a\"b\\cCafé🎮""#).unwrap();
        assert_eq!(value.dumps(), "\"a\\\"b\\\\cCaf\\u00e9\\ud83c\\udfae\"");
    }
}

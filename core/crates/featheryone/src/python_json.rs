//! JSON text written the way Python's `json.dumps` writes it: the existing scripts write and
//! pass on this format, and the output has to be identical byte for byte.

/// A JSON string as `json.dumps(value, ensure_ascii=ascii_only)`.
pub fn string(value: &str, ascii_only: bool) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if ascii_only && (c as u32) > 0x7f => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::string;

    #[test]
    fn control_characters_follow_python() {
        assert_eq!(
            string("a\"b\\c\n\r\t\u{8}\u{c}\u{1}", false),
            r#""a\"b\\c\n\r\t\b\f\u0001""#
        );
    }

    #[test]
    fn ascii_only_escapes_like_ensure_ascii_true() {
        assert_eq!(string("café 🎮", true), r#""caf\u00e9 \ud83c\udfae""#);
        assert_eq!(string("café 🎮", false), "\"café 🎮\"");
    }
}

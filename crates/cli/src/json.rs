//! The JSON lines of `--json`, all ASCII.

use std::fmt::Write;

/// `text` as a JSON string.
fn quote(text: &str, to: &mut String) {
    to.push('"');
    for c in text.chars() {
        match c {
            '"' => to.push_str("\\\""),
            '\\' => to.push_str("\\\\"),
            '\n' => to.push_str("\\n"),
            '\r' => to.push_str("\\r"),
            '\t' => to.push_str("\\t"),
            ' '..='~' => to.push(c),
            _ => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    let _ = write!(to, "\\u{unit:04x}");
                }
            }
        }
    }
    to.push('"');
}

/// One line, built key by key in the order given.
pub struct Object(String);

impl Object {
    pub fn new(kind: &str) -> Self {
        let object = Self(String::from("{"));
        object.text("type", kind)
    }

    fn key(mut self, key: &str) -> Self {
        if self.0.len() > 1 {
            self.0.push(',');
        }
        quote(key, &mut self.0);
        self.0.push(':');
        self
    }

    fn raw(self, key: &str, value: impl std::fmt::Display) -> Self {
        let mut object = self.key(key);
        let _ = write!(object.0, "{value}");
        object
    }

    pub fn text(self, key: &str, value: &str) -> Self {
        let mut object = self.key(key);
        quote(value, &mut object.0);
        object
    }

    pub fn maybe_text(self, key: &str, value: Option<&str>) -> Self {
        match value {
            Some(value) => self.text(key, value),
            None => self.raw(key, "null"),
        }
    }

    pub fn number(self, key: &str, value: u64) -> Self {
        self.raw(key, value)
    }

    pub fn maybe_number(self, key: &str, value: Option<u64>) -> Self {
        match value {
            Some(value) => self.raw(key, value),
            None => self.raw(key, "null"),
        }
    }

    pub fn flag(self, key: &str, value: bool) -> Self {
        self.raw(key, value)
    }

    pub fn maybe_flag(self, key: &str, value: Option<bool>) -> Self {
        match value {
            Some(value) => self.raw(key, value),
            None => self.raw(key, "null"),
        }
    }

    pub fn texts(self, key: &str, values: &[String]) -> Self {
        let mut object = self.key(key);
        object.0.push('[');
        for (i, value) in values.iter().enumerate() {
            if i > 0 {
                object.0.push(',');
            }
            quote(value, &mut object.0);
        }
        object.0.push(']');
        object
    }

    pub fn finish(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

/// RFC 4648 base64 with padding, for names that are not text.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut group = [0; 3];
        group[..chunk.len()].copy_from_slice(chunk);
        let value = u32::from_be_bytes([0, group[0], group[1], group[2]]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(value >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_ascii_and_keep_their_order() {
        let line = Object::new("x")
            .text("path", "caf\u{e9} \u{1f600} \"\\\x1b\n")
            .maybe_number("size", None)
            .number("big", u64::MAX)
            .texts("volumes", &["a".into(), "b".into()])
            .finish();
        assert_eq!(
            line,
            "{\"type\":\"x\",\"path\":\"caf\\u00e9 \\ud83d\\ude00 \\\"\\\\\\u001b\\n\",\
             \"size\":null,\"big\":18446744073709551615,\"volumes\":[\"a\",\"b\"]}"
        );
        assert!(line.is_ascii());
    }

    #[test]
    fn base64_of_names() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"caf\xe9.txt"), "Y2Fm6S50eHQ=");
    }
}

//! Restricted JSON parsing for untrusted documents and D12 snapshots.
//!
//! Contract source: `docs/migration/core-contracts.md` §14.2.1/§14.3.1.
//!
//! `serde_json::Value` cannot detect duplicate object keys: the last occurrence
//! wins. This parser rejects duplicate keys (including escaped-equivalent keys
//! such as `"a"` and `"\u0061"`), invalid UTF-8, lone surrogates, non-finite
//! numbers, excessive nesting and oversized input before a `Value` is built.
//! It is intentionally private: the public surface is `api`.

#![allow(dead_code)]

use serde_json::{Map, Number, Value};
use std::collections::BTreeSet;

/// Maximum accepted document/input byte size before parsing. Callers pass the
/// contract limit (20 MiB for documents, 1 MiB for canonical snapshots).
pub(crate) const DOCUMENT_MAX_BYTES: usize = 20 * 1024 * 1024;
/// Contract nesting limit for JSON structures.
pub(crate) const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JsonParseError {
    TooLarge,
    InvalidUtf8,
    DepthExceeded,
    DuplicateKey,
    NonFiniteNumber,
    Syntax,
}

impl JsonParseError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::TooLarge => "JSON 超出体积上限",
            Self::InvalidUtf8 => "JSON 不是合法 UTF-8",
            Self::DepthExceeded => "JSON 嵌套层级超限",
            Self::DuplicateKey => "JSON 对象存在重复键",
            Self::NonFiniteNumber => "JSON 数字必须是有限值",
            Self::Syntax => "JSON 语法无效",
        }
    }
}

/// Parse a UTF-8 JSON byte slice under the contract limits.
pub(crate) fn parse_bounded(
    bytes: &[u8],
    max_bytes: usize,
    max_depth: usize,
) -> Result<Value, JsonParseError> {
    if bytes.len() > max_bytes {
        return Err(JsonParseError::TooLarge);
    }
    let input = std::str::from_utf8(bytes).map_err(|_| JsonParseError::InvalidUtf8)?;
    Parser {
        input,
        bytes,
        pos: 0,
        max_depth,
    }
    .parse_document()
}

/// Parse a `&str` with a byte bound (UTF-8 is already established).
pub(crate) fn parse_str_bounded(
    input: &str,
    max_bytes: usize,
    max_depth: usize,
) -> Result<Value, JsonParseError> {
    parse_bounded(input.as_bytes(), max_bytes, max_depth)
}

struct Parser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
    max_depth: usize,
}

impl<'a> Parser<'a> {
    fn parse_document(mut self) -> Result<Value, JsonParseError> {
        self.skip_whitespace();
        let value = self.parse_value(0)?;
        self.skip_whitespace();
        if self.pos != self.bytes.len() {
            return Err(JsonParseError::Syntax);
        }
        Ok(value)
    }

    fn parse_value(&mut self, depth: usize) -> Result<Value, JsonParseError> {
        if depth > self.max_depth {
            return Err(JsonParseError::DepthExceeded);
        }
        self.skip_whitespace();
        let byte = *self.bytes.get(self.pos).ok_or(JsonParseError::Syntax)?;
        match byte {
            b'{' => self.parse_object(depth),
            b'[' => self.parse_array(depth),
            b'"' => self.parse_string().map(Value::String),
            b't' => {
                self.expect_literal(b"true")?;
                Ok(Value::Bool(true))
            }
            b'f' => {
                self.expect_literal(b"false")?;
                Ok(Value::Bool(false))
            }
            b'n' => {
                self.expect_literal(b"null")?;
                Ok(Value::Null)
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(JsonParseError::Syntax),
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<Value, JsonParseError> {
        let depth = depth + 1;
        if depth > self.max_depth {
            return Err(JsonParseError::DepthExceeded);
        }
        self.pos += 1; // {
        let mut object = Map::new();
        let mut seen = BTreeSet::new();
        self.skip_whitespace();
        if self.consume(b'}') {
            return Ok(Value::Object(object));
        }
        loop {
            self.skip_whitespace();
            if *self.bytes.get(self.pos).ok_or(JsonParseError::Syntax)? != b'"' {
                return Err(JsonParseError::Syntax);
            }
            let key = self.parse_string()?;
            if !seen.insert(key.clone()) {
                return Err(JsonParseError::DuplicateKey);
            }
            self.skip_whitespace();
            if !self.consume(b':') {
                return Err(JsonParseError::Syntax);
            }
            let value = self.parse_value(depth)?;
            object.insert(key, value);
            self.skip_whitespace();
            if self.consume(b'}') {
                return Ok(Value::Object(object));
            }
            if !self.consume(b',') {
                return Err(JsonParseError::Syntax);
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<Value, JsonParseError> {
        let depth = depth + 1;
        if depth > self.max_depth {
            return Err(JsonParseError::DepthExceeded);
        }
        self.pos += 1; // [
        let mut array = Vec::new();
        self.skip_whitespace();
        if self.consume(b']') {
            return Ok(Value::Array(array));
        }
        loop {
            array.push(self.parse_value(depth)?);
            self.skip_whitespace();
            if self.consume(b']') {
                return Ok(Value::Array(array));
            }
            if !self.consume(b',') {
                return Err(JsonParseError::Syntax);
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, JsonParseError> {
        if !self.consume(b'"') {
            return Err(JsonParseError::Syntax);
        }
        let mut out = String::new();
        loop {
            let rest = &self.input[self.pos..];
            let ch = rest.chars().next().ok_or(JsonParseError::Syntax)?;
            match ch {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\\' => {
                    self.pos += 1;
                    self.parse_escape(&mut out)?;
                }
                c if (c as u32) < 0x20 => return Err(JsonParseError::Syntax),
                c => {
                    self.pos += c.len_utf8();
                    out.push(c);
                }
            }
        }
    }

    fn parse_escape(&mut self, out: &mut String) -> Result<(), JsonParseError> {
        let escaped = *self.bytes.get(self.pos).ok_or(JsonParseError::Syntax)?;
        self.pos += 1;
        match escaped {
            b'"' => out.push('"'),
            b'\\' => out.push('\\'),
            b'/' => out.push('/'),
            b'b' => out.push('\u{0008}'),
            b'f' => out.push('\u{000c}'),
            b'n' => out.push('\n'),
            b'r' => out.push('\r'),
            b't' => out.push('\t'),
            b'u' => {
                let first = self.parse_hex4()?;
                let code = if (0xD800..=0xDBFF).contains(&first) {
                    if !self.consume(b'\\') || !self.consume(b'u') {
                        return Err(JsonParseError::Syntax);
                    }
                    let second = self.parse_hex4()?;
                    if !(0xDC00..=0xDFFF).contains(&second) {
                        return Err(JsonParseError::Syntax);
                    }
                    0x10000 + (((first - 0xD800) as u32) << 10) + (second - 0xDC00) as u32
                } else if (0xDC00..=0xDFFF).contains(&first) {
                    return Err(JsonParseError::Syntax);
                } else {
                    first as u32
                };
                out.push(char::from_u32(code).ok_or(JsonParseError::Syntax)?);
            }
            _ => return Err(JsonParseError::Syntax),
        }
        Ok(())
    }

    fn parse_hex4(&mut self) -> Result<u16, JsonParseError> {
        let mut value = 0u16;
        for _ in 0..4 {
            let byte = *self.bytes.get(self.pos).ok_or(JsonParseError::Syntax)?;
            let digit = match byte {
                b'0'..=b'9' => (byte - b'0') as u16,
                b'a'..=b'f' => (byte - b'a' + 10) as u16,
                b'A'..=b'F' => (byte - b'A' + 10) as u16,
                _ => return Err(JsonParseError::Syntax),
            };
            value = (value << 4) | digit;
            self.pos += 1;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<Value, JsonParseError> {
        let start = self.pos;
        if self.consume(b'-') && self.pos >= self.bytes.len() {
            return Err(JsonParseError::Syntax);
        }
        match *self.bytes.get(self.pos).ok_or(JsonParseError::Syntax)? {
            b'0' => {
                self.pos += 1;
                if self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    return Err(JsonParseError::Syntax);
                }
            }
            b'1'..=b'9' => {
                self.pos += 1;
                while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            _ => return Err(JsonParseError::Syntax),
        }
        let mut is_float = false;
        if self.consume(b'.') {
            is_float = true;
            if !self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                return Err(JsonParseError::Syntax);
            }
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                return Err(JsonParseError::Syntax);
            }
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        let token = &self.input[start..self.pos];
        if !is_float {
            if let Ok(value) = token.parse::<i64>() {
                return Ok(Value::Number(Number::from(value)));
            }
            if let Ok(value) = token.parse::<u64>() {
                return Ok(Value::Number(Number::from(value)));
            }
        }
        let value = token.parse::<f64>().map_err(|_| JsonParseError::Syntax)?;
        if !value.is_finite() {
            return Err(JsonParseError::NonFiniteNumber);
        }
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or(JsonParseError::NonFiniteNumber)
    }

    fn expect_literal(&mut self, literal: &[u8]) -> Result<(), JsonParseError> {
        if self.bytes.get(self.pos..self.pos + literal.len()) == Some(literal) {
            self.pos += literal.len();
            Ok(())
        } else {
            Err(JsonParseError::Syntax)
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn consume(&mut self, byte: u8) -> bool {
        if self.bytes.get(self.pos) == Some(&byte) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.pos += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str) -> Result<Value, JsonParseError> {
        parse_str_bounded(input, 1024 * 1024, MAX_DEPTH)
    }

    #[test]
    fn parses_basic_values() {
        let value = parse(r#"{"a":1,"b":[true,null,"x"],"c":-0.5e2}"#).unwrap();
        assert_eq!(value["a"], 1);
        assert_eq!(value["b"][2], "x");
    }

    #[test]
    fn rejects_duplicate_keys_and_escaped_equivalents() {
        assert_eq!(parse(r#"{"a":1,"a":2}"#), Err(JsonParseError::DuplicateKey));
        assert_eq!(
            parse(r#"{"a":1,"\u0061":2}"#),
            Err(JsonParseError::DuplicateKey)
        );
        assert_eq!(
            parse(r#"{"outer":{"b":1,"b":2}}"#),
            Err(JsonParseError::DuplicateKey)
        );
    }

    #[test]
    fn enforces_depth_limit() {
        fn nested_arrays(depth: usize, tail: &str) -> String {
            let mut value = String::new();
            for _ in 0..depth {
                value.push('[');
            }
            value.push_str(tail);
            for _ in 0..depth {
                value.push(']');
            }
            value
        }

        fn nested_objects(depth: usize, tail: &str) -> String {
            let mut value = String::new();
            for _ in 0..depth {
                value.push_str("{\"a\":");
            }
            value.push_str(tail);
            for _ in 0..depth {
                value.push('}');
            }
            value
        }

        fn mixed_containers(depth: usize, tail: &str) -> String {
            let mut value = String::new();
            for index in 0..depth {
                if index % 2 == 0 {
                    value.push('[');
                } else {
                    value.push_str("{\"a\":");
                }
            }
            value.push_str(tail);
            for index in (0..depth).rev() {
                if index % 2 == 0 {
                    value.push(']');
                } else {
                    value.push('}');
                }
            }
            value
        }

        // The limit counts container layers, including empty containers.
        assert!(parse(&nested_arrays(64, "0")).is_ok());
        assert_eq!(
            parse(&nested_arrays(65, "0")),
            Err(JsonParseError::DepthExceeded)
        );
        assert!(parse(&nested_arrays(64, "")).is_ok());
        assert_eq!(
            parse(&nested_arrays(65, "")),
            Err(JsonParseError::DepthExceeded)
        );

        // `nested_objects(63, "{}")` is 64 object layers with an empty leaf.
        assert!(parse(&nested_objects(64, "0")).is_ok());
        assert_eq!(
            parse(&nested_objects(65, "0")),
            Err(JsonParseError::DepthExceeded)
        );
        assert!(parse(&nested_objects(63, "{}")).is_ok());
        assert_eq!(
            parse(&nested_objects(64, "{}")),
            Err(JsonParseError::DepthExceeded)
        );

        // Mixed array/object containers with an empty leaf and with a scalar.
        assert!(parse(&mixed_containers(63, "{}")).is_ok());
        assert_eq!(
            parse(&mixed_containers(64, "{}")),
            Err(JsonParseError::DepthExceeded)
        );
        assert!(parse(&mixed_containers(64, "0")).is_ok());
        assert_eq!(
            parse(&mixed_containers(65, "0")),
            Err(JsonParseError::DepthExceeded)
        );
    }

    #[test]
    fn rejects_invalid_utf8() {
        assert_eq!(
            parse_bounded(&[b'"', 0xff, b'"'], 1024, MAX_DEPTH),
            Err(JsonParseError::InvalidUtf8)
        );
    }

    #[test]
    fn rejects_lone_surrogates_and_accepts_pairs() {
        assert_eq!(parse(r#""\ud800""#), Err(JsonParseError::Syntax));
        assert_eq!(parse(r#""\udc00""#), Err(JsonParseError::Syntax));
        assert_eq!(parse(r#""\ud83d\ude00""#).unwrap(), "😀");
    }

    #[test]
    fn rejects_non_finite_and_bad_numbers() {
        assert_eq!(parse("1e400"), Err(JsonParseError::NonFiniteNumber));
        assert_eq!(parse("01"), Err(JsonParseError::Syntax));
        assert_eq!(parse("+1"), Err(JsonParseError::Syntax));
        assert_eq!(parse("1."), Err(JsonParseError::Syntax));
        assert_eq!(parse("1e"), Err(JsonParseError::Syntax));
        assert!(parse("-0").is_ok());
        assert!(parse("9007199254740991").is_ok());
    }

    #[test]
    fn enforces_byte_limit() {
        assert_eq!(
            parse_bounded(b"{\"a\":1}", 4, MAX_DEPTH),
            Err(JsonParseError::TooLarge)
        );
    }

    #[test]
    fn rejects_raw_control_characters() {
        assert_eq!(parse("\"a\nb\""), Err(JsonParseError::Syntax));
    }
}

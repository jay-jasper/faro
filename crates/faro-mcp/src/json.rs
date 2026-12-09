use std::collections::BTreeMap;
use std::fmt::Write;

use faro_diag::escape_json_str;

const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

impl Json {
    pub fn obj<I, K>(entries: I) -> Self
    where
        I: IntoIterator<Item = (K, Json)>,
        K: Into<String>,
    {
        let mut map = BTreeMap::new();
        for (k, v) in entries {
            map.insert(k.into(), v);
        }
        Json::Object(map)
    }

    pub fn as_obj(&self) -> Option<&BTreeMap<String, Json>> {
        match self {
            Json::Object(map) => Some(map),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Int(n) if *n >= 0 => Some(*n as u64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(map) => map.get(key),
            _ => None,
        }
    }

    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out);
        out
    }

    fn write_json(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(n) => {
                let _ = write!(out, "{n}");
            }
            Json::Float(v) => {
                if !v.is_finite() {
                    out.push_str("null");
                } else {
                    let mut buf = format!("{v}");
                    if !buf.contains('.') && !buf.contains('e') && !buf.contains('E') {
                        buf.push_str(".0");
                    }
                    out.push_str(&buf);
                }
            }
            Json::Str(s) => out.push_str(&escape_json_str(s)),
            Json::Array(items) => {
                out.push('[');
                for (idx, item) in items.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    item.write_json(out);
                }
                out.push(']');
            }
            Json::Object(map) => {
                out.push('{');
                for (idx, (k, v)) in map.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    out.push_str(&escape_json_str(k));
                    out.push(':');
                    v.write_json(out);
                }
                out.push('}');
            }
        }
    }
}

pub fn parse_json(input: &str) -> Result<Json, String> {
    let mut parser = Parser::new(input);
    let value = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(format!(
            "unexpected trailing token at byte offset {}",
            parser.pos
        ));
    }
    Ok(value)
}

struct Parser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn peek_byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek_byte() {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn expect_bytes(&mut self, expected: &[u8]) -> Result<(), String> {
        if self.bytes.get(self.pos..self.pos + expected.len()) == Some(expected) {
            self.pos += expected.len();
            Ok(())
        } else {
            Err(format!("unexpected token at byte offset {}", self.pos))
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<Json, String> {
        self.skip_ws();
        match self.peek_byte() {
            Some(b'n') => {
                self.expect_bytes(b"null")?;
                Ok(Json::Null)
            }
            Some(b't') => {
                self.expect_bytes(b"true")?;
                Ok(Json::Bool(true))
            }
            Some(b'f') => {
                self.expect_bytes(b"false")?;
                Ok(Json::Bool(false))
            }
            Some(b'"') => self.parse_string().map(Json::Str),
            Some(b'[') => self.parse_array(depth),
            Some(b'{') => self.parse_object(depth),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(b) => Err(format!(
                "unexpected byte 0x{b:02x} at byte offset {}",
                self.pos
            )),
            None => Err("unexpected end of JSON input".to_string()),
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<Json, String> {
        if depth >= MAX_DEPTH {
            return Err(format!("maximum JSON nesting depth ({MAX_DEPTH}) exceeded"));
        }
        self.pos += 1; // '['
        self.skip_ws();
        if self.peek_byte() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Array(Vec::new()));
        }

        let mut items = Vec::new();
        loop {
            items.push(self.parse_value(depth + 1)?);
            self.skip_ws();
            match self.peek_byte() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                Some(b) => {
                    return Err(format!(
                        "expected `,` or `]` in array, found 0x{b:02x} at offset {}",
                        self.pos
                    ));
                }
                None => return Err("unterminated JSON array".to_string()),
            }
        }
        Ok(Json::Array(items))
    }

    fn parse_object(&mut self, depth: usize) -> Result<Json, String> {
        if depth >= MAX_DEPTH {
            return Err(format!("maximum JSON nesting depth ({MAX_DEPTH}) exceeded"));
        }
        self.pos += 1; // '{'
        self.skip_ws();
        if self.peek_byte() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Object(BTreeMap::new()));
        }

        let mut map = BTreeMap::new();
        loop {
            self.skip_ws();
            if self.peek_byte() != Some(b'"') {
                return Err(format!(
                    "expected string key in object at byte offset {}",
                    self.pos
                ));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek_byte() != Some(b':') {
                return Err(format!(
                    "expected `:` after object key at byte offset {}",
                    self.pos
                ));
            }
            self.pos += 1;
            let value = self.parse_value(depth + 1)?;
            map.insert(key, value);
            self.skip_ws();
            match self.peek_byte() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(b) => {
                    return Err(format!(
                        "expected `,` or `}}` in object, found 0x{b:02x} at offset {}",
                        self.pos
                    ));
                }
                None => return Err("unterminated JSON object".to_string()),
            }
        }
        Ok(Json::Object(map))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.pos += 1; // opening '"'
        let mut out = String::new();
        loop {
            match self.peek_byte() {
                None => return Err("unterminated JSON string".to_string()),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.pos += 1;
                    self.parse_escape(&mut out)?;
                }
                Some(b) if b < 0x20 => {
                    return Err(format!(
                        "unescaped control character 0x{b:02x} in JSON string at offset {}",
                        self.pos
                    ));
                }
                Some(b) if b < 0x80 => {
                    out.push(b as char);
                    self.pos += 1;
                }
                Some(_) => {
                    let ch = self.input[self.pos..]
                        .chars()
                        .next()
                        .ok_or_else(|| "invalid UTF-8 in JSON string".to_string())?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
    }

    fn parse_escape(&mut self, out: &mut String) -> Result<(), String> {
        match self.peek_byte() {
            Some(b'"') => {
                out.push('"');
                self.pos += 1;
            }
            Some(b'\\') => {
                out.push('\\');
                self.pos += 1;
            }
            Some(b'/') => {
                out.push('/');
                self.pos += 1;
            }
            Some(b'b') => {
                out.push('\u{0008}');
                self.pos += 1;
            }
            Some(b'f') => {
                out.push('\u{000C}');
                self.pos += 1;
            }
            Some(b'n') => {
                out.push('\n');
                self.pos += 1;
            }
            Some(b'r') => {
                out.push('\r');
                self.pos += 1;
            }
            Some(b't') => {
                out.push('\t');
                self.pos += 1;
            }
            Some(b'u') => {
                self.pos += 1;
                let code = self.parse_hex4()?;
                if (0xD800..=0xDBFF).contains(&code) {
                    if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                        return Err(format!(
                            "unpaired high UTF-16 surrogate \\u{code:04X} at offset {}",
                            self.pos
                        ));
                    }
                    self.pos += 2;
                    let low = self.parse_hex4()?;
                    if !(0xDC00..=0xDFFF).contains(&low) {
                        return Err(format!(
                            "expected low UTF-16 surrogate after \\u{code:04X}, got \\u{low:04X}"
                        ));
                    }
                    let cp =
                        0x10000 + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                    let ch = char::from_u32(cp)
                        .ok_or_else(|| "invalid Unicode scalar value".to_string())?;
                    out.push(ch);
                } else if (0xDC00..=0xDFFF).contains(&code) {
                    return Err(format!("unpaired low UTF-16 surrogate \\u{code:04X}"));
                } else {
                    let ch = char::from_u32(u32::from(code))
                        .ok_or_else(|| "invalid Unicode scalar value".to_string())?;
                    out.push(ch);
                }
            }
            Some(b) => {
                return Err(format!(
                    "invalid escape `\\{}` at byte offset {}",
                    b as char, self.pos
                ));
            }
            None => return Err("unterminated escape sequence in JSON string".to_string()),
        }
        Ok(())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let Some(slice) = self.bytes.get(self.pos..self.pos + 4) else {
            return Err("incomplete \\uXXXX escape in JSON string".to_string());
        };
        let mut value: u16 = 0;
        for &b in slice {
            let digit = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => {
                    return Err(format!(
                        "invalid hex digit `{}` in \\uXXXX escape",
                        b as char
                    ));
                }
            };
            value = (value << 4) | u16::from(digit);
        }
        self.pos += 4;
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        if self.peek_byte() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek_byte() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                    return Err(format!(
                        "leading zero in JSON number at byte offset {start}"
                    ));
                }
            }
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid JSON number at byte offset {start}")),
        }

        let mut is_float = false;
        if self.peek_byte() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                return Err(format!(
                    "expected digit after decimal point at byte offset {}",
                    self.pos
                ));
            }
            while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }

        if matches!(self.peek_byte(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek_byte(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                return Err(format!(
                    "expected digit in exponent at byte offset {}",
                    self.pos
                ));
            }
            while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }

        let slice = &self.input[start..self.pos];
        if !is_float {
            if let Ok(n) = slice.parse::<i64>() {
                return Ok(Json::Int(n));
            }
        }
        let value = slice
            .parse::<f64>()
            .map_err(|e| format!("invalid JSON number `{slice}`: {e}"))?;
        if !value.is_finite() {
            return Err(format!("non-finite JSON number `{slice}`"));
        }
        Ok(Json::Float(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_primitives_and_integers() {
        let cases = [
            Json::Null,
            Json::Bool(true),
            Json::Bool(false),
            Json::Int(0),
            Json::Int(42),
            Json::Int(-17),
            Json::Int(i64::MIN),
            Json::Int(i64::MAX),
            Json::Float(0.5),
            Json::Float(-3.25),
            Json::Float(1.0),
        ];

        for val in &cases {
            let encoded = val.to_json_string();
            let decoded = parse_json(&encoded)
                .unwrap_or_else(|err| panic!("failed to parse `{encoded}`: {err}"));
            assert_eq!(&decoded, val, "round-trip mismatch for `{encoded}`");
        }
    }

    #[test]
    fn parse_scientific_notation_and_negative_zero() {
        assert_eq!(parse_json("1e2").unwrap(), Json::Float(100.0));
        assert_eq!(parse_json("1.5E-2").unwrap(), Json::Float(0.015));
        assert_eq!(parse_json("-2.5e+1").unwrap(), Json::Float(-25.0));
        assert_eq!(parse_json("-0").unwrap(), Json::Int(0));
    }

    #[test]
    fn round_trip_strings_escapes_and_surrogate_pairs() {
        let raw_input = r#""quote:\" slash:\\ fwd:\/ nl:\n tab:\t cr:\r bs:\b ff:\f hex:\u0041 emoji:\uD83D\uDE00""#;
        let parsed = parse_json(raw_input).expect("valid escaped string should parse");
        let expected =
            "quote:\" slash:\\ fwd:/ nl:\n tab:\t cr:\r bs:\u{0008} ff:\u{000C} hex:A emoji:😀";
        assert_eq!(parsed.as_str(), Some(expected));

        let reencoded = parsed.to_json_string();
        let reparsed = parse_json(&reencoded).expect("reencoded string should parse");
        assert_eq!(reparsed, parsed);

        assert_eq!(
            parse_json(r#""\uD83D\uDE00""#).unwrap().as_str(),
            Some("😀")
        );
        assert_eq!(parse_json(r#""\u0041""#).unwrap().as_str(), Some("A"));
        assert_eq!(
            parse_json(r#""\u006a\u004A""#).unwrap().as_str(),
            Some("jJ")
        );
    }

    #[test]
    fn round_trip_arrays_and_deterministic_objects() {
        let obj = Json::obj([
            ("z", Json::Int(3)),
            (
                "a",
                Json::Array(vec![Json::Null, Json::Bool(true), Json::Str("hi".into())]),
            ),
            ("m", Json::obj([("nested", Json::Float(2.5))])),
        ]);

        let serialized = obj.to_json_string();
        assert_eq!(
            serialized,
            r#"{"a":[null,true,"hi"],"m":{"nested":2.5},"z":3}"#
        );

        let parsed = parse_json(&serialized).expect("serialized object should parse");
        assert_eq!(parsed, obj);
    }

    #[test]
    fn helpers_work_on_all_variants() {
        let obj = Json::obj([
            ("str", Json::Str("hello".into())),
            ("pos", Json::Int(99)),
            ("neg", Json::Int(-5)),
            ("flag", Json::Bool(true)),
            ("arr", Json::Array(vec![Json::Int(1), Json::Int(2)])),
            ("nil", Json::Null),
        ]);

        assert!(obj.as_obj().is_some());
        assert_eq!(obj.as_obj().unwrap().len(), 6);
        assert_eq!(obj.get("str").and_then(Json::as_str), Some("hello"));
        assert_eq!(obj.get("pos").and_then(Json::as_i64), Some(99));
        assert_eq!(obj.get("pos").and_then(Json::as_u64), Some(99));
        assert_eq!(obj.get("neg").and_then(Json::as_i64), Some(-5));
        assert_eq!(obj.get("neg").and_then(Json::as_u64), None);
        assert_eq!(obj.get("flag").and_then(Json::as_bool), Some(true));
        assert_eq!(
            obj.get("arr").and_then(Json::as_array),
            Some([Json::Int(1), Json::Int(2)].as_slice())
        );
        assert_eq!(obj.get("missing"), None);

        assert_eq!(Json::Null.as_obj(), None);
        assert_eq!(Json::Null.as_array(), None);
        assert_eq!(Json::Null.as_str(), None);
        assert_eq!(Json::Null.as_i64(), None);
        assert_eq!(Json::Null.as_u64(), None);
        assert_eq!(Json::Null.as_bool(), None);
        assert_eq!(Json::Null.get("x"), None);
        assert_eq!(Json::Float(1.0).as_i64(), None);
    }

    #[test]
    fn non_finite_floats_serialize_as_null_and_reject_overflow_parse() {
        assert_eq!(Json::Float(f64::NAN).to_json_string(), "null");
        assert_eq!(Json::Float(f64::INFINITY).to_json_string(), "null");
        assert_eq!(Json::Float(f64::NEG_INFINITY).to_json_string(), "null");

        assert!(parse_json("1e1000").is_err());
        assert!(parse_json("-1e1000").is_err());
    }

    #[test]
    fn rejects_strict_rfc8259_syntax_errors() {
        let invalid_inputs = [
            "",
            "   \t\r\n  ",
            "{} {}",
            "123 456",
            "true false",
            "\"ok\" null",
            "[1,]",
            "[1, 2, ]",
            "{\"a\":1,}",
            "[,]",
            "{,}",
            "01",
            "00",
            "-01",
            "-00",
            "+1",
            "-",
            ".5",
            "-.5",
            "1.",
            "1e",
            "1e+",
            "1e-",
            "0x10",
            "NaN",
            "Infinity",
            "\"\x00\"",
            "\"\n\"",
            "\"\r\"",
            "\"\t\"",
            "\"\x1f\"",
            r#""\a""#,
            r#""\x41""#,
            r#""\u123""#,
            r#""\u123G""#,
            r#""\uD800""#,
            r#""\uDBFF""#,
            r#""\uDC00""#,
            r#""\uDFFF""#,
            r#""\uD800abc""#,
            r#""\uD800\u0041""#,
            r#""\uD800\uD800""#,
            r#""\uDC00\uD800""#,
            "\"unterminated",
            "[1, 2",
            "{\"a\": 1",
            "{\"a\"}",
            "{1: 2}",
            "\x0bnull",
            "\x0cnull",
        ];

        for bad in invalid_inputs {
            assert!(
                parse_json(bad).is_err(),
                "expected parse_json to reject invalid input: {bad:?}"
            );
        }
    }

    #[test]
    fn nesting_depth_limit_128_enforced_without_stack_overflow() {
        let ok_arr = format!("{}1{}", "[".repeat(128), "]".repeat(128));
        assert!(
            parse_json(&ok_arr).is_ok(),
            "depth 128 array should succeed"
        );

        let too_deep_arr = format!("{}1{}", "[".repeat(129), "]".repeat(129));
        assert!(
            parse_json(&too_deep_arr).is_err(),
            "depth 129 array should fail"
        );

        let ok_obj = format!("{}null{}", "{\"a\":".repeat(128), "}".repeat(128));
        assert!(
            parse_json(&ok_obj).is_ok(),
            "depth 128 object should succeed"
        );

        let too_deep_obj = format!("{}null{}", "{\"a\":".repeat(129), "}".repeat(129));
        assert!(
            parse_json(&too_deep_obj).is_err(),
            "depth 129 object should fail"
        );

        let huge = format!("{}1{}", "[".repeat(10_000), "]".repeat(10_000));
        assert!(parse_json(&huge).is_err());
    }
}

// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/common/serialize/json.py` and `.../serialize/yaml.py`.
//
// JSON here is a hand-rolled reader/writer rather than serde_json, because
// upstream is Python's `json` module with LibreLane-specific hooks:
//
// * Loading uses `parse_float=Decimal` — float literals keep their exact
//   decimal value (json.py:60).
// * Python's encoder emits bare `Infinity` / `-Infinity` / `NaN` tokens and
//   reads them back; these occur in real metric files.
// * Strings are `ensure_ascii`-escaped; indent mode uses Python's exact
//   layout (`", "` / `": "` separators when compact).
// * `GenericDictEncoder` (generic_dict.py:46-61): Decimal → int when
//   integral & finite, else float. `LibreLaneJSONEncoder` (json.py:37-49):
//   Decimal → float always.
// * Floats are rendered like Python's `repr(float)` (e.g. `1e-05`, `10.0`).
//
// YAML: YAML core schema; floats parse as Decimals; dumping renders Decimals
// with a forced `.0` when integral (yaml.py:38-50) and preserves order.

use crate::common::value::{Dec, DecimalJsonMode, Value};
use indexmap::IndexMap;
use rust_decimal::Decimal;
use std::fmt::Write as _;
use std::path::Path as StdPath;

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

/// Mirrors `json.JSONDecodeError`'s message shape.
#[derive(Debug, Clone)]
pub struct JSONError {
    pub msg: String,
    pub pos: usize,
    doc: Option<String>,
}

impl JSONError {
    fn at(msg: impl Into<String>, pos: usize) -> Self {
        Self {
            msg: msg.into(),
            pos,
            doc: None,
        }
    }

    fn with_doc(mut self, doc: &str) -> Self {
        self.doc = Some(doc.to_string());
        self
    }
}

impl std::fmt::Display for JSONError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.doc {
            Some(doc) => {
                let consumed: String = doc.chars().take(self.pos).collect();
                let line = consumed.matches('\n').count() + 1;
                let col = consumed.chars().count() - consumed.rfind('\n').map(|i| i + 1).unwrap_or(0) + 1;
                write!(f, "{}: line {} column {} (char {})", self.msg, line, col, self.pos)
            }
            None => write!(f, "{} (char {})", self.msg, self.pos),
        }
    }
}

impl std::error::Error for JSONError {}

pub fn json_loads(s: &str) -> Result<Value, JSONError> {
    let mut parser = Parser {
        s: s.as_bytes(),
        i: 0,
    };
    let value = parser.parse_value().map_err(|e| e.with_doc(s))?;
    parser.skip_ws();
    if parser.i != parser.s.len() {
        return Err(JSONError::at("Extra data", parser.i).with_doc(s));
    }
    Ok(value)
}

pub fn json_load(mut reader: impl std::io::Read) -> Result<Value, JSONError> {
    let mut s = String::new();
    reader
        .read_to_string(&mut s)
        .map_err(|e| JSONError::at(e.to_string(), 0))?;
    json_loads(&s)
}

pub fn json_loadp(p: impl AsRef<StdPath>) -> Result<Value, JSONError> {
    let s = std::fs::read_to_string(p.as_ref()).map_err(|e| JSONError::at(e.to_string(), 0))?;
    json_loads(&s)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn err(&self, msg: &str, pos: usize) -> JSONError {
        JSONError::at(msg, pos)
    }

    fn skip_ws(&mut self) {
        while let Some(&c) = self.s.get(self.i) {
            if matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
                self.i += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn expect_word(&mut self, word: &str) -> Result<(), JSONError> {
        if self.s[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Ok(())
        } else {
            Err(self.err("Expecting value", self.i))
        }
    }

    fn parse_value(&mut self) -> Result<Value, JSONError> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(Value::Str),
            Some(b't') => self.expect_word("true").map(|_| Value::Bool(true)),
            Some(b'f') => self.expect_word("false").map(|_| Value::Bool(false)),
            Some(b'n') => self.expect_word("null").map(|_| Value::Null),
            Some(b'N') => self.expect_word("NaN").map(|_| Value::Decimal(Dec::NaN)),
            Some(b'I') => self.expect_word("Infinity").map(|_| Value::Decimal(Dec::Inf)),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            _ => Err(self.err("Expecting value", self.i)),
        }
    }

    fn parse_object(&mut self) -> Result<Value, JSONError> {
        self.i += 1; // '{'
        let mut map = IndexMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Value::Dict(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.err("Expecting property name enclosed in double quotes", self.i));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.err("Expecting ':' delimiter", self.i));
            }
            self.i += 1;
            let value = self.parse_value()?;
            map.insert(key, value);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Value::Dict(map));
                }
                _ => return Err(self.err("Expecting ',' delimiter", self.i)),
            }
        }
    }

    fn parse_array(&mut self) -> Result<Value, JSONError> {
        self.i += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Value::List(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b']') => {
                    self.i += 1;
                    return Ok(Value::List(items));
                }
                _ => return Err(self.err("Expecting ',' delimiter", self.i)),
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, JSONError> {
        let start = self.i;
        let end = (start + 4).min(self.s.len());
        let hex = std::str::from_utf8(&self.s[start..end]).unwrap_or("");
        let v = u32::from_str_radix(hex, 16).map_err(|_| self.err("Invalid \\uXXXX escape", start))?;
        self.i = end;
        Ok(v)
    }

    fn parse_string(&mut self) -> Result<String, JSONError> {
        self.i += 1; // opening quote
        let mut bytes: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.s.get(self.i) else {
                return Err(self.err("Unterminated string starting at", self.i));
            };
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(String::from_utf8_lossy(&bytes).into_owned());
                }
                b'\\' => {
                    self.i += 1;
                    let Some(&e) = self.s.get(self.i) else {
                        return Err(self.err("Invalid \\escape", self.i));
                    };
                    self.i += 1;
                    match e {
                        b'"' => bytes.push(b'"'),
                        b'\\' => bytes.push(b'\\'),
                        b'/' => bytes.push(b'/'),
                        b'b' => bytes.push(0x08),
                        b'f' => bytes.push(0x0c),
                        b'n' => bytes.push(b'\n'),
                        b'r' => bytes.push(b'\r'),
                        b't' => bytes.push(b'\t'),
                        b'u' => {
                            let mut cp = self.parse_hex4()?;
                            // surrogate pair
                            if (0xD800..0xDC00).contains(&cp)
                                && self.s.get(self.i) == Some(&b'\\')
                                && self.s.get(self.i + 1) == Some(&b'u')
                            {
                                self.i += 2;
                                let low = self.parse_hex4()?;
                                if (0xDC00..0xE000).contains(&low) {
                                    cp = 0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00);
                                }
                            }
                            let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
                            let mut buf = [0u8; 4];
                            bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return Err(self.err("Invalid \\escape", self.i - 1)),
                    }
                }
                c => {
                    bytes.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn parse_number(&mut self) -> Result<Value, JSONError> {
        let start = self.i;
        if self.s[start..].starts_with(b"-Infinity") {
            self.i += "-Infinity".len();
            return Ok(Value::Decimal(Dec::NegInf));
        }
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.i += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            is_float = true;
            self.i += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.i += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        let literal = std::str::from_utf8(&self.s[start..self.i]).unwrap_or("");
        if literal.is_empty() || literal == "-" {
            return Err(self.err("Expecting value", start));
        }
        if !is_float {
            if let Ok(i) = literal.parse::<i64>() {
                return Ok(Value::Int(i));
            }
        }
        match Decimal::from_str_exact(literal) {
            Ok(d) => Ok(Value::Decimal(Dec::Finite(d))),
            // More precision than rust_decimal's 28 digits: fall back to f64.
            Err(_) => Ok(Value::Decimal(
                Dec::from_f64(literal.parse::<f64>().unwrap_or(f64::NAN)),
            )),
        }
    }
}

/// Python `repr(float)`: shortest round-trip digits, switching to
/// scientific notation when the decimal exponent is < -4 or > 16, always
/// with a `.0` for integral values in fixed notation.
pub fn py_float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    let neg = f.is_sign_negative();
    let a = f.abs();
    // `{:e}` yields shortest-digits scientific notation, e.g. "1.5e-7".
    let sci = format!("{a:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let decpt = exp + 1; // value == 0.<digits> * 10^decpt

    let body = if a == 0.0 {
        "0.0".to_string()
    } else if decpt <= -4 || decpt > 16 {
        // scientific: d[.ddd]e±XX
        let e = decpt - 1;
        let mant = if digits.len() == 1 {
            digits.to_string()
        } else {
            format!("{}.{}", &digits[..1], &digits[1..])
        };
        let sign = if e < 0 { '-' } else { '+' };
        format!("{mant}e{sign}{:02}", e.abs())
    } else if decpt <= 0 {
        format!("0.{}{}", "0".repeat((-decpt) as usize), digits)
    } else if (decpt as usize) >= digits.len() {
        format!("{}{}.0", digits, "0".repeat(decpt as usize - digits.len()))
    } else {
        format!("{}.{}", &digits[..decpt as usize], &digits[decpt as usize..])
    };
    if neg {
        format!("-{body}")
    } else {
        body
    }
}

/// Python `json.dumps` default string escaping (`ensure_ascii=True`).
pub fn py_json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || c as u32 > 0x7e => {
                let cp = c as u32;
                if cp > 0xffff {
                    let v = cp - 0x10000;
                    let _ = write!(out, "\\u{:04x}\\u{:04x}", 0xd800 + (v >> 10), 0xdc00 + (v & 0x3ff));
                } else {
                    let _ = write!(out, "\\u{cp:04x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn dump_value(
    out: &mut String,
    value: &Value,
    mode: DecimalJsonMode,
    indent: Option<usize>,
    depth: usize,
) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(i) => {
            let _ = write!(out, "{i}");
        }
        Value::Decimal(d) => dump_decimal(out, d, mode),
        Value::Str(s) => out.push_str(&py_json_escape(s)),
        Value::Path(p) => out.push_str(&py_json_escape(p.as_str())),
        Value::List(items) | Value::Tuple(items) => dump_seq(out, items.iter(), mode, indent, depth),
        Value::Dict(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (n, (k, v)) in map.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                write_indent(out, indent, depth + 1);
                out.push_str(&py_json_escape(k));
                out.push_str(if indent.is_some() { ": " } else { ": " });
                dump_value(out, v, mode, indent, depth + 1);
            }
            write_indent(out, indent, depth);
            out.push('}');
        }
        Value::Dataclass(dc) => {
            // dataclasses.asdict
            if dc.fields.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (n, (k, v)) in dc.fields.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                write_indent(out, indent, depth + 1);
                out.push_str(&py_json_escape(k));
                out.push_str(": ");
                dump_value(out, v, mode, indent, depth + 1);
            }
            write_indent(out, indent, depth);
            out.push('}');
        }
    }
}

fn dump_seq<'a>(
    out: &mut String,
    items: impl ExactSizeIterator<Item = &'a Value>,
    mode: DecimalJsonMode,
    indent: Option<usize>,
    depth: usize,
) {
    if items.len() == 0 {
        out.push_str("[]");
        return;
    }
    out.push('[');
    for (n, v) in items.enumerate() {
        if n > 0 {
            out.push(',');
        }
        write_indent(out, indent, depth + 1);
        dump_value(out, v, mode, indent, depth + 1);
    }
    write_indent(out, indent, depth);
    out.push(']');
}

fn write_indent(out: &mut String, indent: Option<usize>, depth: usize) {
    if let Some(n) = indent {
        out.push('\n');
        out.push_str(&" ".repeat(n * depth));
    }
}

fn dump_decimal(out: &mut String, d: &Dec, mode: DecimalJsonMode) {
    if d.is_nan() {
        out.push_str("NaN");
    } else if *d == Dec::Inf {
        out.push_str("Infinity");
    } else if *d == Dec::NegInf {
        out.push_str("-Infinity");
    } else if matches!(mode, DecimalJsonMode::IntIfIntegral) && d.is_integer() {
        let _ = write!(out, "{}", d.to_i64().unwrap_or_default());
    } else {
        out.push_str(&py_float_repr(d.to_f64()));
    }
}

/// `GenericDict.dumps()` / `Config.dumps()`: GenericDictEncoder semantics
/// (integral Decimals as ints).
pub fn json_dumps(value: &Value, indent: Option<usize>) -> String {
    let mut out = String::new();
    dump_value(&mut out, value, DecimalJsonMode::IntIfIntegral, indent, 0);
    out
}

/// `json_dumps` (json.py:105-121): LibreLaneJSONEncoder semantics (all
/// Decimals as floats).
pub fn json_dumps_float(value: &Value, indent: Option<usize>) -> String {
    let mut out = String::new();
    dump_value(&mut out, value, DecimalJsonMode::AlwaysFloat, indent, 0);
    out
}

/// `json_dumpp` (json.py:124-141).
pub fn json_dump_float(value: &Value, p: impl AsRef<StdPath>, indent: Option<usize>) -> std::io::Result<()> {
    std::fs::write(p, json_dumps_float(value, indent))
}

// ---------------------------------------------------------------------------
// YAML
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct YamlError(pub String);

impl std::fmt::Display for YamlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for YamlError {}

pub fn yaml_loads(s: &str) -> Result<Value, YamlError> {
    let v: serde_yaml::Value =
        serde_yaml::from_str(s).map_err(|e| YamlError(e.to_string()))?;
    Ok(Value::from_yaml(v))
}

pub fn yaml_loadp(p: impl AsRef<StdPath>) -> Result<Value, YamlError> {
    let s = std::fs::read_to_string(p.as_ref()).map_err(|e| YamlError(e.to_string()))?;
    yaml_loads(&s)
}

/// `_yaml_dumps` (yaml.py:124-125): order-preserving, Decimals as floats with
/// a forced `.0` when integral.
pub fn yaml_dumps(value: &Value) -> String {
    match serde_yaml::to_string(&value_to_yaml_value(value)) {
        Ok(s) => s,
        Err(_) => String::new(),
    }
}

pub fn yaml_dumpp(value: &Value, p: impl AsRef<StdPath>) -> std::io::Result<()> {
    std::fs::write(p, yaml_dumps(value))
}

pub fn value_to_yaml_value(value: &Value) -> serde_yaml::Value {
    use serde_yaml::Value as Y;
    match value {
        Value::Null => Y::Null,
        Value::Bool(b) => Y::Bool(*b),
        Value::Int(i) => Y::Number((*i).into()),
        Value::Decimal(d) => Y::Number(
            match d {
                Dec::Finite(dec) => {
                    if dec.is_integer() {
                        dec.to_i64().map(|i| i as f64).unwrap_or(0.0)
                    } else {
                        use rust_decimal::prelude::ToPrimitive;
                        dec.to_f64().unwrap_or(0.0)
                    }
                }
                Dec::Inf => f64::INFINITY,
                Dec::NegInf => f64::NEG_INFINITY,
                Dec::NaN => f64::NAN,
            }
            .into(),
        ),
        Value::Str(s) => Y::String(s.clone()),
        Value::Path(p) => Y::String(p.as_str().to_string()),
        Value::List(items) | Value::Tuple(items) => {
            Y::Sequence(items.iter().map(value_to_yaml_value).collect())
        }
        Value::Dict(map) => {
            let mut out = serde_yaml::Mapping::new();
            for (k, v) in map {
                out.insert(Y::String(k.clone()), value_to_yaml_value(v));
            }
            Y::Mapping(out)
        }
        Value::Dataclass(dc) => {
            let mut out = serde_yaml::Mapping::new();
            for (k, v) in &dc.fields {
                out.insert(Y::String(k.clone()), value_to_yaml_value(v));
            }
            Y::Mapping(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_repr_matches_python() {
        assert_eq!(py_float_repr(10.0), "10.0");
        assert_eq!(py_float_repr(0.23), "0.23");
        assert_eq!(py_float_repr(1e-5), "1e-05");
        assert_eq!(py_float_repr(1.5e-7), "1.5e-07");
        assert_eq!(py_float_repr(1e16), "1e+16");
        assert_eq!(py_float_repr(1e15), "1000000000000000.0");
        assert_eq!(py_float_repr(123456789.123), "123456789.123");
        assert_eq!(py_float_repr(0.0), "0.0");
        assert_eq!(py_float_repr(-0.0), "-0.0");
    }

    #[test]
    fn dumps_layout() {
        let mut map = IndexMap::new();
        map.insert("a".to_string(), Value::Decimal(Dec::from_i64(10)));
        map.insert("b".to_string(), Value::dec(Dec::from_str_exact("0.23").unwrap()));
        map.insert("list".to_string(), Value::List(vec![Value::Int(1), Value::Int(2)]));
        map.insert("empty".to_string(), Value::List(vec![]));
        let v = Value::Dict(map);

        let compact = json_dumps(&v, None);
        assert_eq!(
            compact,
            r#"{"a": 10, "b": 0.23, "list": [1, 2], "empty": []}"#
        );

        let indented = json_dumps(&v, Some(4));
        assert_eq!(
            indented,
            "{\n    \"a\": 10,\n    \"b\": 0.23,\n    \"list\": [\n        1,\n        2\n    ],\n    \"empty\": []\n}"
        );

        let floats = json_dumps_float(&v, None);
        assert_eq!(floats, r#"{"a": 10.0, "b": 0.23, "list": [1, 2], "empty": []}"#);
    }

    #[test]
    fn nonfinite_tokens() {
        let mut map = IndexMap::new();
        map.insert("ws".to_string(), Value::Decimal(Dec::Inf));
        map.insert("n".to_string(), Value::Decimal(Dec::NaN));
        let s = json_dumps(&Value::Dict(map), None);
        assert_eq!(s, r#"{"ws": Infinity, "n": NaN}"#);
        let back = json_loads(&s).unwrap();
        let d = back.as_dict().unwrap();
        assert_eq!(d["ws"], Value::Decimal(Dec::Inf));
        assert!(matches!(d["n"], Value::Decimal(Dec::NaN)));
    }

    #[test]
    fn loads_exact_decimals_and_errors() {
        let v = json_loads(r#"{"a": 0.1, "b": 1e-3, "c": -7, "s": "héllo \ud83d\ude00", "t": true}"#).unwrap();
        let d = v.as_dict().unwrap();
        assert_eq!(d["a"], Value::Decimal(Dec::from_str_exact("0.1").unwrap()));
        assert_eq!(d["b"], Value::Decimal(Dec::from_str_exact("0.001").unwrap()));
        assert_eq!(d["c"], Value::Int(-7));
        assert_eq!(d["s"].as_str().unwrap(), "héllo \u{1F600}");

        let err = json_loads("{\"a\": }").unwrap_err();
        assert!(err.to_string().contains("line 1 column 7"), "{err}");

        assert!(json_loads(r#"{"a": 1} x"#).is_err());
    }

    #[test]
    fn ensure_ascii() {
        assert_eq!(py_json_escape("é\n\""), "\"\\u00e9\\n\\\"\"");
    }

    #[test]
    fn yaml_roundtrip() {
        assert_eq!(yaml_dumps(&Value::str_("hello")), "hello\n");
        assert_eq!(yaml_loads("hello").unwrap(), Value::str_("hello"));
        assert_eq!(
            yaml_loads("a: 0.23\n").unwrap().as_dict().unwrap()["a"],
            Value::Decimal(Dec::from_str_exact("0.23").unwrap())
        );
    }
}

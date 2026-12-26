// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// The dynamic value type used across config, state and metrics — the Rust
// counterpart of Python's untyped values in `GenericDict`.
//
// `Dec` wraps `rust_decimal::Decimal` (which cannot represent non-finite
// values) with Inf/NegInf/NaN variants, because Python's `Decimal` supports
// them and they occur in real flows (e.g. `timing__*__ws` metrics are
// `Infinity` when no paths exist, and metric JSON emitted by Python's
// `json` module contains bare `Infinity`/`NaN` tokens).
//
// Arithmetic is checked: invalid operations (overflow, division by zero,
// Inf−Inf, Inf×0, NaN operands) yield `NaN` from the infallible helpers and
// `None` from the `checked_*` variants, mirroring Python's `Decimal`, which
// returns quiet NaN/raises for the same cases.

use crate::common::types::Path;
use indexmap::IndexMap;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cmp::Ordering;
use std::fmt;
use std::ops::{Add, Div, Mul, Neg, Sub};

/// Python-`Decimal`-alike numeric value with non-finite support.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dec {
    Finite(Decimal),
    Inf,
    NegInf,
    NaN,
}

impl Dec {
    pub const ZERO: Dec = Dec::Finite(Decimal::ZERO);
    pub const ONE: Dec = Dec::Finite(Decimal::ONE);

    pub fn finite(d: Decimal) -> Self {
        Dec::Finite(d)
    }

    /// Accepts plain decimal literals plus `Infinity`, `-Infinity`, `NaN`,
    /// `inf`, `-inf`, `nan` (the spellings Python's decimal accepts).
    pub fn from_str_exact(s: &str) -> Option<Self> {
        match s.trim() {
            "Infinity" | "inf" | "+inf" | "+Infinity" => Some(Dec::Inf),
            "-Infinity" | "-inf" => Some(Dec::NegInf),
            "NaN" | "nan" | "-NaN" | "+NaN" => Some(Dec::NaN),
            other => Decimal::from_str_exact(other).ok().map(Dec::Finite),
        }
    }

    pub fn from_i64(i: i64) -> Self {
        Dec::Finite(Decimal::from(i))
    }

    pub fn from_f64(f: f64) -> Self {
        if f.is_nan() {
            Dec::NaN
        } else if f.is_infinite() {
            if f > 0.0 {
                Dec::Inf
            } else {
                Dec::NegInf
            }
        } else {
            // shortest-round-trip formatting keeps typical decimal literals
            // (0.23, 15, 1e-3) exact through the string round-trip.
            match Decimal::from_str_exact(&format!("{f}")) {
                Ok(d) => Dec::Finite(d),
                Err(_) => match Decimal::from_scientific(&format!("{f:e}")) {
                    Ok(d) => Dec::Finite(d),
                    Err(_) => Dec::NaN,
                },
            }
        }
    }

    pub fn is_nan(&self) -> bool {
        matches!(self, Dec::NaN)
    }

    pub fn is_infinite(&self) -> bool {
        matches!(self, Dec::Inf | Dec::NegInf)
    }

    pub fn is_finite(&self) -> bool {
        matches!(self, Dec::Finite(_))
    }

    pub fn is_zero(&self) -> bool {
        matches!(self, Dec::Finite(d) if d.is_zero())
    }

    /// True only for finite integral values (non-finite → false, as
    /// `Decimal('Infinity').is_integer()` would raise upstream; callers
    /// guard with `is_finite()`).
    pub fn is_integer(&self) -> bool {
        matches!(self, Dec::Finite(d) if d.is_integer())
    }

    pub fn is_sign_negative(&self) -> bool {
        match self {
            Dec::Finite(d) => d.is_sign_negative() && !d.is_zero(),
            Dec::NegInf => true,
            _ => false,
        }
    }

    pub fn to_f64(&self) -> f64 {
        match self {
            Dec::Finite(d) => d.to_f64().unwrap_or(f64::NAN),
            Dec::Inf => f64::INFINITY,
            Dec::NegInf => f64::NEG_INFINITY,
            Dec::NaN => f64::NAN,
        }
    }

    /// Truncating conversion (Python `int(Decimal)`).
    pub fn to_i64(&self) -> Option<i64> {
        match self {
            Dec::Finite(d) => d.to_i64(),
            _ => None,
        }
    }

    pub fn round_dp(&self, dp: u32) -> Self {
        match self {
            Dec::Finite(d) => Dec::Finite(d.round_dp(dp)),
            other => *other,
        }
    }

    /// IEEE-like partial ordering: NaN compares unordered; infinities order
    /// beyond everything.
    pub fn partial_cmp_dec(&self, other: &Dec) -> Option<Ordering> {
        match (self, other) {
            (Dec::NaN, _) | (_, Dec::NaN) => None,
            (Dec::NegInf, Dec::NegInf) | (Dec::Inf, Dec::Inf) => Some(Ordering::Equal),
            (Dec::NegInf, _) => Some(Ordering::Less),
            (_, Dec::NegInf) => Some(Ordering::Greater),
            (Dec::Inf, _) => Some(Ordering::Greater),
            (_, Dec::Inf) => Some(Ordering::Less),
            (Dec::Finite(x), Dec::Finite(y)) => Some(x.cmp(y)),
        }
    }

    /// Python `min([self, other])` (NaN → `other`, as ordering is undefined).
    pub fn min(self, other: Dec) -> Dec {
        match self.partial_cmp_dec(&other) {
            Some(Ordering::Greater) => other,
            Some(_) => self,
            None => other,
        }
    }

    /// Python `max([self, other])`.
    pub fn max(self, other: Dec) -> Dec {
        match self.partial_cmp_dec(&other) {
            Some(Ordering::Less) => other,
            Some(_) => self,
            None => other,
        }
    }

    fn sign_of_inf(d: &Dec) -> Option<bool> {
        match d {
            Dec::Inf => Some(false),
            Dec::NegInf => Some(true),
            _ => None,
        }
    }

    pub fn checked_add(&self, other: &Dec) -> Option<Dec> {
        match (self, other) {
            (Dec::NaN, _) | (_, Dec::NaN) => None,
            (Dec::Inf, Dec::NegInf) | (Dec::NegInf, Dec::Inf) => None, // Inf + -Inf
            (a @ (Dec::Inf | Dec::NegInf), _) => Some(*a),
            (_, b @ (Dec::Inf | Dec::NegInf)) => Some(*b),
            (Dec::Finite(x), Dec::Finite(y)) => x.checked_add(*y).map(Dec::Finite),
        }
    }

    pub fn checked_sub(&self, other: &Dec) -> Option<Dec> {
        self.checked_add(&other.negated())
    }

    pub fn checked_mul(&self, other: &Dec) -> Option<Dec> {
        match (self, other) {
            (Dec::NaN, _) | (_, Dec::NaN) => None,
            (a, b) => {
                let sa = Self::sign_of_inf(a);
                let sb = Self::sign_of_inf(b);
                match (sa, sb) {
                    (Some(x), Some(y)) => Some(if x ^ y { Dec::NegInf } else { Dec::Inf }),
                    (Some(x), None) => {
                        if b.is_zero() {
                            None // Inf * 0
                        } else {
                            Some(if x ^ b.is_sign_negative() { Dec::NegInf } else { Dec::Inf })
                        }
                    }
                    (None, Some(y)) => {
                        if a.is_zero() {
                            None
                        } else {
                            Some(if y ^ a.is_sign_negative() { Dec::NegInf } else { Dec::Inf })
                        }
                    }
                    _ => match (a, b) {
                        (Dec::Finite(x), Dec::Finite(y)) => x.checked_mul(*y).map(Dec::Finite),
                        _ => None,
                    },
                }
            }
        }
    }

    pub fn checked_div(&self, other: &Dec) -> Option<Dec> {
        match (self, other) {
            (Dec::NaN, _) | (_, Dec::NaN) => None,
            (a, b) if b.is_zero() => None, // x / 0 (DivisionByZero)
            (Dec::Inf | Dec::NegInf, Dec::Inf | Dec::NegInf) => None,
            (Dec::Inf | Dec::NegInf, _) => {
                // inf / finite nonzero
                Some(if self.is_sign_negative() ^ other.is_sign_negative() {
                    Dec::NegInf
                } else {
                    Dec::Inf
                })
            }
            (_, Dec::Inf | Dec::NegInf) => Some(Dec::Finite(Decimal::ZERO)),
            (Dec::Finite(a), Dec::Finite(b)) => a.checked_div(*b).map(Dec::Finite),
            _ => None,
        }
    }

    /// Integer power (Python `Decimal ** int`); non-integral exponents fall
    /// back to f64. Used by the config `expr::` evaluator.
    pub fn pow(&self, exp: &Dec) -> Option<Dec> {
        match (self, exp) {
            (Dec::Finite(base), Dec::Finite(e)) if e.is_integer() => {
                let n = e.to_i64()?;
                let mut result = Decimal::ONE;
                let neg = n < 0;
                for _ in 0..n.unsigned_abs().min(10_000) {
                    result = result.checked_mul(*base)?;
                }
                if neg {
                    Decimal::ONE.checked_div(result).map(Dec::Finite)
                } else {
                    Some(Dec::Finite(result))
                }
            }
            _ => Some(Dec::from_f64(self.to_f64().powf(exp.to_f64()))),
        }
    }

    pub fn negated(&self) -> Dec {
        match self {
            Dec::Finite(d) => Dec::Finite(-*d),
            Dec::Inf => Dec::NegInf,
            Dec::NegInf => Dec::Inf,
            Dec::NaN => Dec::NaN,
        }
    }

    // Infallible helpers (NaN on invalid operations).

    pub fn add(&self, other: &Dec) -> Dec {
        self.checked_add(other).unwrap_or(Dec::NaN)
    }

    pub fn sub(&self, other: &Dec) -> Dec {
        self.checked_sub(other).unwrap_or(Dec::NaN)
    }

    pub fn mul(&self, other: &Dec) -> Dec {
        self.checked_mul(other).unwrap_or(Dec::NaN)
    }

    pub fn div(&self, other: &Dec) -> Dec {
        self.checked_div(other).unwrap_or(Dec::NaN)
    }
}

impl fmt::Display for Dec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Dec::Finite(d) => {
                if let Some(prec) = f.precision() {
                    write!(f, "{d:.prec$}")
                } else {
                    write!(f, "{d}")
                }
            }
            Dec::Inf => f.write_str("Infinity"),
            Dec::NegInf => f.write_str("-Infinity"),
            Dec::NaN => f.write_str("NaN"),
        }
    }
}

impl Neg for Dec {
    type Output = Dec;
    fn neg(self) -> Dec {
        self.negated()
    }
}

impl Add for Dec {
    type Output = Dec;
    fn add(self, rhs: Dec) -> Dec {
        Dec::add(&self, &rhs)
    }
}

impl Sub for Dec {
    type Output = Dec;
    fn sub(self, rhs: Dec) -> Dec {
        Dec::sub(&self, &rhs)
    }
}

impl Mul for Dec {
    type Output = Dec;
    fn mul(self, rhs: Dec) -> Dec {
        Dec::mul(&self, &rhs)
    }
}

impl Div for Dec {
    type Output = Dec;
    fn div(self, rhs: Dec) -> Dec {
        Dec::div(&self, &rhs)
    }
}

impl PartialOrd for Dec {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.partial_cmp_dec(other)
    }
}

impl From<i64> for Dec {
    fn from(i: i64) -> Dec {
        Dec::Finite(Decimal::from(i))
    }
}

impl From<Decimal> for Dec {
    fn from(d: Decimal) -> Dec {
        Dec::Finite(d)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Decimal(Dec),
    Str(String),
    Path(Path),
    List(Vec<Value>),
    Tuple(Vec<Value>),
    Dict(IndexMap<String, Value>),
    Dataclass(Dataclass),
}

/// Dynamic dataclass values (`Macro`, `Instance`, `InstanceArray` in
/// config/variable.py:86-121).
#[derive(Debug, Clone, PartialEq)]
pub struct Dataclass {
    pub kind: String,
    pub fields: IndexMap<String, Value>,
}

impl Dataclass {
    pub fn new(kind: &str, fields: IndexMap<String, Value>) -> Self {
        Self {
            kind: kind.to_string(),
            fields,
        }
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.fields.get(name)
    }

    pub fn field_pairs(&self) -> Vec<(String, Value)> {
        self.fields
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            Value::Path(p) => Some(p.as_str()),
            _ => None,
        }
    }

    pub fn as_path(&self) -> Option<&Path> {
        match self {
            Value::Path(p) => Some(p),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Decimal(d) if d.is_integer() => d.to_i64(),
            _ => None,
        }
    }

    pub fn as_decimal(&self) -> Option<Dec> {
        match self {
            Value::Int(i) => Some(Dec::Finite(Decimal::from(*i))),
            Value::Decimal(d) => Some(*d),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(items) | Value::Tuple(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&IndexMap<String, Value>> {
        match self {
            Value::Dict(map) => Some(map),
            Value::Dataclass(dc) => Some(&dc.fields),
            _ => None,
        }
    }

    pub fn as_dataclass(&self) -> Option<&Dataclass> {
        match self {
            Value::Dataclass(dc) => Some(dc),
            _ => None,
        }
    }

    /// Python `isinstance(x, str)` (incl. `UserString`, which `Path` is).
    pub fn is_string(&self) -> bool {
        matches!(self, Value::Str(_) | Value::Path(_))
    }

    /// Python `isinstance(x, numbers.Number)` for the types in play.
    pub fn is_number(&self) -> bool {
        matches!(self, Value::Int(_) | Value::Decimal(_))
    }

    /// Python truthiness for `if value:` — used by gating config vars.
    pub fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Decimal(d) => match d {
                Dec::Finite(_) => !d.is_zero(),
                Dec::NaN => true,
                _ => true,
            },
            Value::Str(s) => !s.is_empty(),
            Value::Path(p) => !p.as_str().is_empty(),
            Value::List(items) | Value::Tuple(items) => !items.is_empty(),
            Value::Dict(map) => !map.is_empty(),
            Value::Dataclass(_) => true,
        }
    }

    /// Python `==` for the dynamic values: numbers compare numerically
    /// across Int/Decimal, everything else structurally.
    pub fn py_eq(&self, other: &Value) -> bool {
        if let (Some(a), Some(b)) = (self.as_decimal(), other.as_decimal()) {
            return a == b;
        }
        match (self, other) {
            (Value::List(a), Value::List(b))
            | (Value::Tuple(a), Value::Tuple(b))
            | (Value::List(a), Value::Tuple(b))
            | (Value::Tuple(a), Value::List(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.py_eq(y))
            }
            (Value::Dict(a), Value::Dict(b)) => {
                a.len() == b.len()
                    && a.iter().all(|(k, v)| b.get(k).map(|w| v.py_eq(w)).unwrap_or(false))
            }
            (Value::Str(a), Value::Str(b)) | (Value::Str(a), Value::Path(b)) | (Value::Path(a), Value::Str(b)) => {
                a == b.as_str()
            }
            (Value::Path(a), Value::Path(b)) => a.as_str() == b.as_str(),
            _ => self == other,
        }
    }

    /// Python `str(value)`.
    pub fn py_str(&self) -> String {
        match self {
            Value::Null => "None".to_string(),
            Value::Bool(b) => if *b { "True" } else { "False" }.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Decimal(d) => d.to_string(),
            Value::Str(s) => s.clone(),
            Value::Path(p) => p.as_str().to_string(),
            Value::List(items) => format!(
                "[{}]",
                items.iter().map(|v| v.py_repr()).collect::<Vec<_>>().join(", ")
            ),
            Value::Tuple(items) => {
                if items.len() == 1 {
                    format!("({},)", items[0].py_repr())
                } else {
                    format!(
                        "({})",
                        items.iter().map(|v| v.py_repr()).collect::<Vec<_>>().join(", ")
                    )
                }
            }
            Value::Dict(map) => format!(
                "{{{}}}",
                map.iter()
                    .map(|(k, v)| format!("{}: {}", python_str_literal(k), v.py_repr()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Value::Dataclass(dc) => format!(
                "{}({})",
                dc.kind,
                dc.fields
                    .iter()
                    .map(|(k, v)| format!("{k}={}", v.py_repr()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// Python `repr(value)`.
    pub fn py_repr(&self) -> String {
        match self {
            Value::Str(s) => python_str_literal(s),
            Value::Path(p) => format!("Path({})", python_str_literal(p.as_str())),
            Value::List(_) | Value::Tuple(_) | Value::Dict(_) | Value::Dataclass(_) => self.py_str(),
            other => other.py_str(),
        }
    }

    /// Deep-convert into a "raw" value: dataclasses become dicts
    /// (`copy_recursive` semantics, generic_dict.py:274-317), tuples become
    /// lists.
    pub fn to_raw(&self) -> Value {
        match self {
            Value::Dataclass(dc) => {
                let mut map = IndexMap::new();
                for (k, v) in &dc.fields {
                    map.insert(k.clone(), v.to_raw());
                }
                Value::Dict(map)
            }
            Value::List(items) => Value::List(items.iter().map(|v| v.to_raw()).collect()),
            Value::Tuple(items) => Value::List(items.iter().map(|v| v.to_raw()).collect()),
            Value::Dict(map) => {
                let mut out = IndexMap::new();
                for (k, v) in map {
                    out.insert(k.clone(), v.to_raw());
                }
                Value::Dict(out)
            }
            other => other.clone(),
        }
    }

    pub fn str_(s: impl Into<String>) -> Value {
        Value::Str(s.into())
    }

    pub fn path_(p: impl Into<Path>) -> Value {
        Value::Path(p.into())
    }

    pub fn dec(d: impl Into<Dec>) -> Value {
        Value::Decimal(d.into())
    }

    pub fn list(items: impl IntoIterator<Item = Value>) -> Value {
        Value::List(items.into_iter().collect())
    }

    pub fn strings(items: impl IntoIterator<Item = String>) -> Value {
        Value::List(items.into_iter().map(Value::Str).collect())
    }

    pub fn paths(items: impl IntoIterator<Item = Path>) -> Value {
        Value::List(items.into_iter().map(Value::Path).collect())
    }
}

/// Python `repr(str)`: prefers single quotes, switching to double quotes
/// when the string contains a single quote and no double quote.
pub fn python_str_literal(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// `Decimal` JSON rendering control:
/// * `IntIfIntegral` mirrors `GenericDictEncoder` (used by `.dumps()` on
///   configs/states/metrics).
/// * `AlwaysFloat` mirrors `LibreLaneJSONEncoder` (used by `json_dumpp`).
#[derive(Clone, Copy, PartialEq)]
pub enum DecimalJsonMode {
    IntIfIntegral,
    AlwaysFloat,
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value(DecimalJsonMode::IntIfIntegral)
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde_json::Value::deserialize(deserializer).map(Value::from_json)
    }
}

impl Value {
    /// Intermediate serde_json form (for consumers that need
    /// `serde_json::Value`). Non-finite decimals become `null`, as
    /// serde_json has no representation for them; LibreLane's own files go
    /// through `serialize::json_dumps`.
    pub fn to_json_value(&self, decimal_mode: DecimalJsonMode) -> serde_json::Value {
        match self {
            Value::Null => serde_json::Value::Null,
            Value::Bool(b) => serde_json::Value::Bool(*b),
            Value::Int(i) => serde_json::Value::from(*i),
            Value::Decimal(d) => {
                if matches!(decimal_mode, DecimalJsonMode::IntIfIntegral) && d.is_integer() {
                    serde_json::Value::from(d.to_i64().unwrap_or_default())
                } else {
                    serde_json::Value::from(d.to_f64())
                }
            }
            Value::Str(s) => serde_json::Value::from(s.clone()),
            Value::Path(p) => serde_json::Value::from(p.as_str().to_string()),
            Value::List(items) | Value::Tuple(items) => serde_json::Value::Array(
                items.iter().map(|v| v.to_json_value(decimal_mode)).collect(),
            ),
            Value::Dict(map) => {
                let mut out = serde_json::Map::new();
                for (k, v) in map {
                    out.insert(k.clone(), v.to_json_value(decimal_mode));
                }
                serde_json::Value::Object(out)
            }
            Value::Dataclass(dc) => {
                let mut out = serde_json::Map::new();
                for (k, v) in &dc.fields {
                    out.insert(k.clone(), v.to_json_value(decimal_mode));
                }
                serde_json::Value::Object(out)
            }
        }
    }

    pub fn from_json(v: serde_json::Value) -> Value {
        use serde_json::Value as J;
        match v {
            J::Null => Value::Null,
            J::Bool(b) => Value::Bool(b),
            J::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Value::Int(i)
                } else {
                    Value::dec(Dec::from_f64(n.as_f64().unwrap_or(f64::NAN)))
                }
            }
            J::String(s) => Value::Str(s),
            J::Array(items) => Value::List(items.into_iter().map(Value::from_json).collect()),
            J::Object(map) => {
                let mut out = IndexMap::new();
                for (k, v) in map {
                    out.insert(k, Value::from_json(v));
                }
                Value::Dict(out)
            }
        }
    }

    pub fn from_yaml(v: serde_yaml::Value) -> Value {
        use serde_yaml::Value as Y;
        match v {
            Y::Null => Value::Null,
            Y::Bool(b) => Value::Bool(b),
            Y::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Value::Int(i)
                } else {
                    Value::dec(Dec::from_f64(n.as_f64().unwrap_or(f64::NAN)))
                }
            }
            Y::String(s) => Value::Str(s),
            Y::Sequence(items) => Value::List(items.into_iter().map(Value::from_yaml).collect()),
            Y::Mapping(map) => {
                let mut out = IndexMap::new();
                for (k, v) in map {
                    out.insert(yaml_key_to_string(k), Value::from_yaml(v));
                }
                Value::Dict(out)
            }
            Y::Tagged(t) => Value::from_yaml(t.value),
        }
    }
}

fn yaml_key_to_string(k: serde_yaml::Value) -> String {
    match k {
        serde_yaml::Value::String(s) => s,
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Null => "null".to_string(),
        other => serde_yaml::to_string(&other).unwrap_or_default().trim_end().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Dec {
        Dec::from_str_exact(s).unwrap()
    }

    #[test]
    fn dec_arithmetic() {
        assert_eq!(d("10.5").add(&d("2")), d("12.5"));
        assert_eq!(d("10.5").sub(&d("2.5")), d("8.0"));
        assert_eq!(d("3").mul(&d("0.5")), d("1.5"));
        assert_eq!(d("1").div(&d("3")), d("0.3333333333333333333333333333"));
        assert_eq!(d("1").div(&d("4")), d("0.25"));
    }

    #[test]
    fn dec_nonfinite() {
        assert_eq!(Dec::Inf.sub(&Dec::Inf), Dec::NaN);
        assert_eq!(Dec::Inf.add(&Dec::from_i64(1)), Dec::Inf);
        assert_eq!(Dec::Inf.mul(&Dec::ZERO), Dec::NaN);
        assert_eq!(d("1").div(&Dec::ZERO), Dec::NaN);
        assert_eq!(d("1").div(&Dec::Inf), Dec::ZERO);
        assert_eq!(Dec::NegInf.partial_cmp_dec(&d("1")), Some(Ordering::Less));
        assert!(Dec::NaN.partial_cmp_dec(&d("1")).is_none());
        assert_eq!(Dec::Inf.min(d("3")), d("3"));
        assert_eq!(Dec::NegInf.max(d("3")), d("3"));
    }

    #[test]
    fn dec_pow() {
        assert_eq!(d("2").pow(&d("10")), Some(d("1024")));
        assert_eq!(d("2").pow(&d("-1")), Some(d("0.5")));
    }

    #[test]
    fn dec_display_and_f64() {
        assert_eq!(d("0.23").to_string(), "0.23");
        assert_eq!(Dec::Inf.to_string(), "Infinity");
        assert_eq!(format!("{:.3}", d("1.5")), "1.500");
        assert_eq!(Dec::from_f64(0.23), d("0.23"));
        assert_eq!(Dec::from_f64(1e-7), d("0.0000001"));
    }

    #[test]
    fn decimal_json_int_if_integral() {
        let v = Value::Decimal(Dec::from_i64(10));
        assert_eq!(v.to_json_value(DecimalJsonMode::IntIfIntegral), serde_json::json!(10));
        assert_eq!(v.to_json_value(DecimalJsonMode::AlwaysFloat), serde_json::json!(10.0));

        let v = Value::Decimal(d("10.5"));
        assert_eq!(v.to_json_value(DecimalJsonMode::IntIfIntegral), serde_json::json!(10.5));
    }

    #[test]
    fn json_roundtrip_float_as_decimal() {
        let v = Value::from_json(serde_json::json!({"a": 0.23, "b": 3}));
        let map = v.as_dict().unwrap();
        assert_eq!(map["a"], Value::Decimal(d("0.23")));
        assert_eq!(map["b"], Value::Int(3));
    }

    #[test]
    fn truthiness() {
        assert!(!Value::Null.truthy());
        assert!(!Value::Bool(false).truthy());
        assert!(!Value::Str(String::new()).truthy());
        assert!(Value::str_("x").truthy());
    }

    #[test]
    fn python_str_and_repr() {
        assert_eq!(Value::Bool(true).py_str(), "True");
        assert_eq!(Value::Int(-3).py_str(), "-3");
        assert_eq!(Value::Decimal(d("10.50")).py_str(), "10.50");
        assert_eq!(Value::Decimal(Dec::Inf).py_str(), "Infinity");
        assert_eq!(Value::list(vec![Value::str_("a"), Value::Int(1)]).py_str(), "['a', 1]");
        assert_eq!(Value::str_("it's").py_repr(), "\"it's\"");
        assert_eq!(Value::str_("a\nb").py_repr(), "'a\\nb'");
    }

    #[test]
    fn python_equality_across_numbers() {
        assert!(Value::Int(3).py_eq(&Value::Decimal(d("3.0"))));
        assert!(!Value::Int(3).py_eq(&Value::Decimal(d("3.5"))));
        assert!(Value::path_("/a/b").py_eq(&Value::str_("/a/b")));
    }
}

//! The dynamic value model used by YAML documents and flag values.
//!
//! SnakeYAML's `SafeConstructor` produces plain Java `Object`s (`String`,
//! `Integer`, `Long`, `Double`, `Boolean`, `List`, `Map`, `null`), which is
//! exactly the set modelled here.

use std::collections::BTreeMap;
use std::fmt;

/// A YAML scalar or collection.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// YAML `null` (SnakeYAML dumps it as an empty scalar).
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Seq(Vec<Value>),
    /// Map keys are ordered so that output is deterministic. SnakeYAML uses
    /// `LinkedHashMap` for the same reason.
    Map(BTreeMap<String, Value>),
}

impl Default for Value {
    fn default() -> Self {
        Value::Null
    }
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// The YAML type name, for error messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Int(_) => "integer",
            Value::Float(_) => "number",
            Value::Str(_) => "string",
            Value::Seq(_) => "list",
            Value::Map(_) => "map",
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) => Some(i64::from(java_int_value(*f))),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    pub fn as_seq(&self) -> Option<&[Value]> {
        match self {
            Value::Seq(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Value::Map(map) => Some(map),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_map().and_then(|m| m.get(key))
    }

    /// Build a map from key/value pairs.
    pub fn map<I, K>(entries: I) -> Value
    where
        I: IntoIterator<Item = (K, Value)>,
        K: Into<String>,
    {
        Value::Map(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    /// Build a sequence of strings.
    pub fn seq<I, S>(items: I) -> Value
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Value::Seq(items.into_iter().map(|s| Value::Str(s.into())).collect())
    }

    /// Dotted-path lookup, mirroring `YAMLNode#getProperty`.
    pub fn get_path(&self, path: &str) -> Option<&Value> {
        let mut current = self;
        for part in path.split('.') {
            current = current.get(part)?;
        }
        Some(current)
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}

impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Value::Int(i64::from(v))
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Value::Int(v)
    }
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Float(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Str(v.to_string())
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::Str(v)
    }
}

/// Java's `Double#intValue`: round toward zero, clamp to the `int` range and
/// map `NaN` to `0`.
///
/// `YAMLNode#castInt` hands every `Number` to `intValue()`, so a coordinate an
/// operator wrote as `1.0` still loads rather than falling back to a default.
fn java_int_value(value: f64) -> i32 {
    if value.is_nan() {
        0
    } else if value >= f64::from(i32::MAX) {
        i32::MAX
    } else if value <= f64::from(i32::MIN) {
        i32::MIN
    } else {
        value as i32
    }
}

impl fmt::Display for Value {
    /// Java's `String.valueOf`, used by the blacklist's "toString" actions.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => f.write_str("null"),
            Value::Bool(b) => f.write_str(if *b { "true" } else { "false" }),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(v) => f.write_str(&crate::util::format::format_f64(*v)),
            Value::Str(s) => f.write_str(s),
            Value::Seq(_) | Value::Map(_) => f.write_str(&super::emit::to_flow(self)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_accessors() {
        assert_eq!(Value::Bool(true).as_bool(), Some(true));
        assert_eq!(Value::Int(7).as_i64(), Some(7));
        assert_eq!(Value::Float(1.5).as_f64(), Some(1.5));
        assert_eq!(Value::from("x").as_str(), Some("x"));
        assert!(Value::Null.is_null());
    }

    #[test]
    fn floats_truncate_like_java_int_value() {
        // `YAMLNode#castInt` hands any `Number` to `Number#intValue`, so a
        // `Double` is truncated rather than rejected.
        assert_eq!(Value::Float(4.0).as_i64(), Some(4));
        assert_eq!(Value::Float(4.5).as_i64(), Some(4));
        assert_eq!(Value::Float(3.7).as_i64(), Some(3));
        assert_eq!(Value::Float(-3.7).as_i64(), Some(-3));
        // `Double#intValue` is `NaN` -> 0 and saturates at the `int` range.
        assert_eq!(Value::Float(f64::NAN).as_i64(), Some(0));
        assert_eq!(
            Value::Float(f64::INFINITY).as_i64(),
            Some(i64::from(i32::MAX))
        );
        assert_eq!(
            Value::Float(f64::NEG_INFINITY).as_i64(),
            Some(i64::from(i32::MIN))
        );
    }

    #[test]
    fn dotted_path_lookup() {
        let doc = Value::map([(
            "regions",
            Value::map([("spawn", Value::map([("priority", Value::Int(3))]))]),
        )]);
        assert_eq!(doc.get_path("regions.spawn.priority"), Some(&Value::Int(3)));
        assert_eq!(doc.get_path("regions.missing.priority"), None);
    }

    #[test]
    fn display_uses_java_spelling() {
        assert_eq!(Value::Null.to_string(), "null");
        assert_eq!(Value::Bool(false).to_string(), "false");
        assert_eq!(Value::Float(1.5).to_string(), "1.5");
    }
}

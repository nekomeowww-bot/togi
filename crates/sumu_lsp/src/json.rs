//! A minimal JSON value for the LSP server logic.
//!
//! The internal enum stays (numbers written without a fraction stay
//! integers so request ids round-trip exactly, and object field order
//! is insertion order); conversion to and from the wire
//! `serde_json::Value` happens only at the framing boundary, and
//! parsing/serialization is `lsp-server`'s.

/// One JSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
  /// `null`.
  Null,
  /// `true` / `false`.
  Bool(bool),
  /// An integer number.
  Int(i64),
  /// A fractional/exponential number.
  Float(f64),
  /// A string.
  Str(String),
  /// An array.
  Array(Vec<Self>),
  /// An object, in insertion order.
  Object(Vec<(String, Self)>),
}

impl Json {
  /// The field `key` of an object value, if present.
  #[must_use]
  pub fn get(&self, key: &str) -> Option<&Self> {
    match self {
      Self::Object(fields) => fields
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value),
      _ => None,
    }
  }

  /// This value as a string, if it is one.
  #[must_use]
  pub fn as_str(&self) -> Option<&str> {
    match self {
      Self::Str(text) => Some(text),
      _ => None,
    }
  }

  /// This value as an integer, if it is a number without a fraction.
  #[must_use]
  pub const fn as_i64(&self) -> Option<i64> {
    match self {
      Self::Int(value) => Some(*value),
      _ => None,
    }
  }

  /// Converts a wire `serde_json::Value` into this enum (the
  /// inbound boundary conversion).
  #[must_use]
  pub fn from_value(value: serde_json::Value) -> Self {
    match value {
      serde_json::Value::Null => Self::Null,
      serde_json::Value::Bool(value) => Self::Bool(value),
      serde_json::Value::Number(number) => number.as_i64().map_or_else(
        || Self::Float(number.as_f64().unwrap_or(f64::NAN)),
        Self::Int,
      ),
      serde_json::Value::String(text) => Self::Str(text),
      serde_json::Value::Array(items) =>
        Self::Array(items.into_iter().map(Self::from_value).collect()),
      serde_json::Value::Object(fields) => Self::Object(
        fields
          .into_iter()
          .map(|(key, value)| (key, Self::from_value(value)))
          .collect(),
      ),
    }
  }

  /// Converts this value into a wire `serde_json::Value` (the
  /// outbound boundary conversion).
  #[must_use]
  pub fn into_value(self) -> serde_json::Value {
    match self {
      Self::Null => serde_json::Value::Null,
      Self::Bool(value) => serde_json::Value::Bool(value),
      Self::Int(value) => serde_json::Value::Number(value.into()),
      Self::Float(value) => serde_json::Number::from_f64(value)
        .map_or(serde_json::Value::Null, serde_json::Value::Number),
      Self::Str(text) => serde_json::Value::String(text),
      Self::Array(items) =>
        serde_json::Value::Array(items.into_iter().map(Self::into_value).collect()),
      Self::Object(fields) => serde_json::Value::Object(
        fields
          .into_iter()
          .map(|(key, value)| (key, value.into_value()))
          .collect(),
      ),
    }
  }
}

/// Builds an object value from `key`/`value` pairs.
pub fn object(fields: Vec<(&str, Json)>) -> Json {
  Json::Object(
    fields
      .into_iter()
      .map(|(key, value)| (key.to_owned(), value))
      .collect(),
  )
}

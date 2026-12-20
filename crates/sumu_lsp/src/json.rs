//! A minimal JSON value for the LSP server, with parsing and
//! serialization delegated to `serde_json`.
//!
//! The internal enum stays (numbers written without a fraction stay
//! integers so request ids round-trip exactly, and object field order
//! is insertion order); only the codec changed.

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

  /// Parses one complete JSON text.
  #[must_use]
  pub fn parse(text: &str) -> Option<Self> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    Some(Self::from_value(value))
  }

  /// Serializes this value as compact JSON.
  #[must_use]
  pub fn stringify(&self) -> String {
    serde_json::to_string(&self.to_value()).unwrap_or_else(|_| "null".to_owned())
  }

  fn from_value(value: serde_json::Value) -> Self {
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

  fn to_value(&self) -> serde_json::Value {
    match self {
      Self::Null => serde_json::Value::Null,
      Self::Bool(value) => serde_json::Value::Bool(*value),
      Self::Int(value) => serde_json::Value::Number((*value).into()),
      Self::Float(value) => serde_json::Number::from_f64(*value)
        .map_or(serde_json::Value::Null, serde_json::Value::Number),
      Self::Str(text) => serde_json::Value::String(text.clone()),
      Self::Array(items) => serde_json::Value::Array(items.iter().map(Self::to_value).collect()),
      Self::Object(fields) => serde_json::Value::Object(
        fields
          .iter()
          .map(|(key, value)| (key.clone(), value.to_value()))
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

#[cfg(test)]
mod tests {
  use super::Json;

  #[test]
  fn round_trips_nested_values_and_escapes() {
    let text =
      r#"{"id":1,"method":"initialize","params":{"s":"a\nbé\"x","n":-2.5,"a":[true,null]}}"#;
    let value = Json::parse(text).expect("parse");
    assert_eq!(value.get("id").and_then(Json::as_i64), Some(1));
    assert_eq!(
      value.stringify(),
      r#"{"id":1,"method":"initialize","params":{"s":"a\nbé\"x","n":-2.5,"a":[true,null]}}"#
    );
  }

  #[test]
  fn parses_surrogate_pairs() {
    let value = Json::parse(r#""\ud83d\ude00""#).expect("parse");
    assert_eq!(value.as_str(), Some("\u{1f600}"));
  }

  #[test]
  fn rejects_trailing_garbage() {
    assert_eq!(Json::parse("{} x"), None);
    assert_eq!(Json::parse("{"), None);
  }
}

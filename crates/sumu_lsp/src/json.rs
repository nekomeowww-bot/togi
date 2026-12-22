//! The JSON value used by the LSP server logic.
//!
//! This is `serde_json::Value` directly (with `preserve_order`, so
//! object fields stay in insertion order): the wire format already
//! was `serde_json::Value` at the `lsp-server` framing boundary, so
//! inbound params and outbound results now pass through unchanged.

pub use serde_json::Value as Json;

/// Builds an object value from `key`/`value` pairs.
pub fn object(fields: Vec<(&str, Json)>) -> Json {
  Json::Object(
    fields
      .into_iter()
      .map(|(key, value)| (key.to_owned(), value))
      .collect(),
  )
}

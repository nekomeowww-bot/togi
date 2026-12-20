//! JSON reading for `package.json` rule loading, via `serde_json`.

/// A parsed JSON value.
pub use serde_json::Value as Json;

/// Parses JSON text; `None` when invalid (or trailing content follows).
#[must_use]
pub fn parse_json(text: &str) -> Option<Json> {
  serde_json::from_str(text).ok()
}

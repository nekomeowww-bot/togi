//! JSON reading for `package.json` rule loading, via `serde_json`.

/// A parsed JSON value.
pub use serde_json::Value as Json;

/// Parses JSON text; `None` when invalid (or trailing content follows).
///
/// A leading byte-order mark is accepted and stripped: editors that
/// write one produce a readable `package.json`, so its rules are
/// honoured rather than silently dropped.
#[must_use]
pub fn parse_json(text: &str) -> Option<Json> {
  parse_json_strict(text).ok()
}

/// Parses JSON text, reporting the parse error on failure.
pub fn parse_json_strict(text: &str) -> Result<Json, String> {
  let text = text.strip_prefix('\u{feff}').unwrap_or(text);
  serde_json::from_str(text).map_err(|error| error.to_string())
}

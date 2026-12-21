//! JSONC parsing for `tsconfig.json`, as a thin adapter over
//! `serde_json::Value` (parsed via `jsonc-parser`).

/// A parsed JSON value.
pub(super) type JsonValue = serde_json::Value;

/// A parsed JSON object.
pub(super) type JsonObject = serde_json::Map<String, JsonValue>;

/// Parses JSONC text (comments and trailing commas tolerated);
/// anything else malformed is `None`. `parse_to_serde_value`
/// deserializes empty input as `null`, which callers reject when
/// expecting an object, matching the old parser's `None`.
pub(super) fn parse_jsonc(text: &str) -> Option<JsonValue> {
  jsonc_parser::parse_to_serde_value(text, &PARSE_OPTIONS).ok()
}

/// JSONC only: every other loose-JSON extension stays off, so
/// malformed input keeps yielding `None` instead of being
/// silently accepted.
const PARSE_OPTIONS: jsonc_parser::ParseOptions = jsonc_parser::ParseOptions {
  allow_comments: true,
  allow_loose_object_property_names: false,
  allow_trailing_commas: true,
  allow_missing_commas: false,
  allow_single_quoted_strings: false,
  allow_hexadecimal_numbers: false,
  allow_unary_plus_numbers: false,
  allow_bare_decimal_point_numbers: false,
  allow_non_finite_numbers: false,
  allow_extended_string_escapes: false,
};

pub(super) fn object_get<'a>(object: &'a JsonObject, key: &str) -> Option<&'a JsonValue> {
  object.get(key)
}

pub(super) fn as_object(value: &JsonValue) -> Option<&JsonObject> {
  value.as_object()
}

pub(super) fn as_str(value: &JsonValue) -> Option<&str> {
  value.as_str()
}

/// The string items of an array value, or `None` when `value` is
/// not an array of strings.
pub(super) fn as_string_array(value: &JsonValue) -> Option<Vec<String>> {
  value
    .as_array()?
    .iter()
    .map(|item| item.as_str().map(ToOwned::to_owned))
    .collect()
}

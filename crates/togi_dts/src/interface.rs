/// A parsed ADR-0028 `@togi` `.d.ts` interface: the interface-format
/// version from the `/** @togi-interface <n> */` header and every
/// exported declaration's `@togi` tag, in source order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TogiDtsInterface {
  /// Interface-format version (the `<n>` in `@togi-interface <n>`).
  pub version: u32,
  /// Every `@togi …` declaration tag, in source order.
  pub items: Vec<TogiDtsItem>,
}

/// One declaration recovered from an `@togi` tag: the exact togi
/// signature text after `@togi`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TogiDtsItem {
  /// An exported function or method (`fn name(…) -> …`).
  Fn {
    /// Exact togi signature.
    signature: String,
  },
  /// An exported struct (`struct Name …`).
  Struct {
    /// Exact togi signature.
    signature: String,
  },
  /// An exported enum (`enum Name …`).
  Enum {
    /// Exact togi signature.
    signature: String,
  },
  /// An exported effect (`effect Name …`).
  Effect {
    /// Exact togi signature.
    signature: String,
  },
  /// An exported type alias (`type Name = …`).
  TypeAlias {
    /// Exact togi signature.
    signature: String,
  },
}

impl TogiDtsItem {
  /// The exact togi signature text of this declaration.
  #[must_use]
  pub fn signature(&self) -> &str {
    match self {
      Self::Fn { signature }
      | Self::Struct { signature }
      | Self::Enum { signature }
      | Self::Effect { signature }
      | Self::TypeAlias { signature } => signature,
    }
  }

  /// The declaration's name (the identifier after its keyword,
  /// skipping any leading `#[…]` attributes), if parseable.
  #[must_use]
  pub fn name(&self) -> Option<&str> {
    let body = strip_togi_attributes(self.signature());
    let after_keyword = body
      .split_whitespace()
      .next()
      .and_then(|keyword| body.get(keyword.len() ..))?;
    let after_keyword = after_keyword.trim_start();
    let end = after_keyword
      .find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '$'))
      .unwrap_or(after_keyword.len());
    let name = &after_keyword[.. end];
    if name.is_empty() { None } else { Some(name) }
  }

  /// The effect names in a function's `with …` row (generic
  /// arguments dropped), in written order. Empty for non-function
  /// items and for functions without a row.
  #[must_use]
  pub fn effects(&self) -> Vec<String> {
    if !matches!(self, Self::Fn { .. }) {
      return Vec::new();
    }
    let Some(row) = fn_effect_row_text(self.signature()) else {
      return Vec::new();
    };
    split_top_level(row, '+')
      .into_iter()
      .filter_map(|part| {
        let part = part.trim_start();
        let end = part
          .find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '$'))
          .unwrap_or(part.len());
        let name = &part[.. end];
        if name.is_empty() {
          None
        } else {
          Some(name.to_owned())
        }
      })
      .collect()
  }
}

/// Parses an emitted `.d.ts` back into structured declarations.
///
/// Returns `None` without an `@togi-interface <n>` header;
/// otherwise every `@togi …` tag in source order. Unknown tag
/// shapes (not `fn`/`struct`/`enum`/`effect`/`type`) are skipped.
#[must_use]
pub fn parse_togi_dts_interface(dts: &str) -> Option<TogiDtsInterface> {
  let version = togi_interface_version(dts)?;
  let mut items = Vec::new();
  let mut rest = dts;
  while let Some(index) = rest.find("@togi") {
    let after = &rest[index + "@togi".len() ..];
    // The `@togi-interface <n>` header is not a declaration tag, and
    // a longer identifier starting with `@togi` is not one either.
    if after.starts_with('-')
      || after
        .chars()
        .next()
        .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
    {
      rest = after;
      continue;
    }
    let line_end = after.find('\n').unwrap_or(after.len());
    let comment_end = after.find("*/").unwrap_or(after.len());
    let end = line_end.min(comment_end);
    let text = after[.. end].trim().trim_start_matches('*').trim();
    if !text.is_empty()
      && let Some(item) = classify_togi_signature(text)
    {
      items.push(item);
    }
    rest = &after[end ..];
  }
  Some(TogiDtsInterface { version, items })
}

/// The `<n>` of the first `@togi-interface <n>` header, if any.
fn togi_interface_version(dts: &str) -> Option<u32> {
  let after = dts.split("@togi-interface").nth(1)?;
  let digits: String = after
    .trim_start()
    .chars()
    .take_while(char::is_ascii_digit)
    .collect();
  if digits.is_empty() {
    None
  } else {
    digits.parse().ok()
  }
}

/// Classifies one `@togi` tag body by its leading keyword (after any
/// `#[derive(…)]`/`#[tag(…)]` attributes).
fn classify_togi_signature(signature: &str) -> Option<TogiDtsItem> {
  let body = strip_togi_attributes(signature);
  let signature = signature.trim().to_owned();
  if starts_with_keyword(body, "fn") {
    Some(TogiDtsItem::Fn { signature })
  } else if starts_with_keyword(body, "struct") {
    Some(TogiDtsItem::Struct { signature })
  } else if starts_with_keyword(body, "enum") {
    Some(TogiDtsItem::Enum { signature })
  } else if starts_with_keyword(body, "effect") {
    Some(TogiDtsItem::Effect { signature })
  } else if starts_with_keyword(body, "type") {
    Some(TogiDtsItem::TypeAlias { signature })
  } else {
    None
  }
}

/// Whether `text` begins with `keyword` followed by whitespace.
fn starts_with_keyword(text: &str, keyword: &str) -> bool {
  text
    .strip_prefix(keyword)
    .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

/// Drops leading `#[…]` attribute groups from a signature.
fn strip_togi_attributes(signature: &str) -> &str {
  let mut body = signature.trim_start();
  while let Some(rest) = body.strip_prefix("#[")
    && let Some(end) = rest.find(']')
  {
    body = rest[end + 1 ..].trim_start();
  }
  body
}

/// Splits `text` on `separator` occurrences at bracket depth zero
/// (inside `<>`, `()`, `{}`, `[]` separators do not split).
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
  let mut parts = Vec::new();
  let mut depth: i32 = 0;
  let mut start = 0_usize;
  for (index, ch) in text.char_indices() {
    match ch {
      '<' | '(' | '{' | '[' => depth += 1,
      '>' | ')' | '}' | ']' => depth -= 1,
      _ if ch == separator && depth <= 0 => {
        parts.push(&text[start .. index]);
        start = index + ch.len_utf8();
      },
      _ => {},
    }
  }
  parts.push(&text[start ..]);
  parts
}

/// The `with …` row text of a `fn` signature: the text after the
/// top-level ` with ` following the return type, if any.
fn fn_effect_row_text(signature: &str) -> Option<&str> {
  let body = strip_togi_attributes(signature);
  // Skip the parameter list so a nested function type's row in a
  // parameter is not mistaken for this function's row.
  let open = body.find('(')?;
  let mut depth: i32 = 0;
  let mut close = None;
  for (index, ch) in body[open ..].char_indices() {
    match ch {
      '(' => depth += 1,
      ')' => {
        depth -= 1;
        if depth == 0 {
          close = Some(open + index + ch.len_utf8());
          break;
        }
      },
      _ => {},
    }
  }
  let after_params = &body[close? ..];
  let arrow = after_params.find("->")?;
  let ret = &after_params[arrow + "->".len() ..];
  let mut depth: i32 = 0;
  let mut index = 0_usize;
  while index < ret.len() {
    let ch = ret[index ..].chars().next()?;
    match ch {
      '<' | '(' | '{' | '[' => depth += 1,
      '>' | ')' | '}' | ']' => depth -= 1,
      _ if depth <= 0 && ret[index ..].starts_with(" with ") => {
        return Some(ret[index + " with ".len() ..].trim());
      },
      _ => {},
    }
    index += ch.len_utf8();
  }
  None
}

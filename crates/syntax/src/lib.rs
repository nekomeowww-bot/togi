//! Lexer, parser, and lossless CST for `.tg` / `.tgx` sources.

/// Crate name.
pub const NAME: &str = "togi_syntax";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

#[cfg(test)]
mod tests {
  use super::name;

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "togi_syntax");
  }
}

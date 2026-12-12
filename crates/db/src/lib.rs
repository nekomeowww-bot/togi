//! Shared incremental database used by the compiler and tooling.

/// Crate name.
pub const NAME: &str = "togi_db";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

/// Returns the name of the `togi_syntax` dependency.
#[must_use]
pub const fn togi_syntax_name() -> &'static str {
  togi_syntax::name()
}

#[cfg(test)]
mod tests {
  use super::name;

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "togi_db");
  }
}

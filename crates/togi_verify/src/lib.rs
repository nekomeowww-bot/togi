//! Verification of lowering, types, and generated output.

/// Crate name.
pub const NAME: &str = "togi_verify";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

/// Returns the name of the `togi_hir` dependency.
#[must_use]
pub const fn togi_hir_name() -> &'static str {
  togi_hir::name()
}

/// Returns the name of the `togi_types` dependency.
#[must_use]
pub const fn togi_types_name() -> &'static str {
  togi_types::name()
}

#[cfg(test)]
mod tests {
  use super::name;

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "togi_verify");
  }
}

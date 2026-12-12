//! Type checking and inference over HIR.

/// Crate name.
pub const NAME: &str = "togi_types";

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

#[cfg(test)]
mod tests {
  use super::name;

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "togi_types");
  }
}

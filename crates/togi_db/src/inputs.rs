//! The salsa inputs: the mutable roots every query derives from.

/// One `.tg` / `.tgx` source file: the mutable root of every derived query.
///
/// `path` is package-relative and `/`-separated (ADR-0033: output, including
/// source maps, never contains absolute paths). `text` is the whole file.
// The salsa macro generates the getters, setters and constructor; the field
// docs above document them.
#[salsa::input(debug)]
pub struct SourceFile {
  /// Package-relative, `/`-separated path, also used in diagnostics and
  /// source maps.
  #[returns(deref)]
  pub path: String,
  /// The full source text.
  #[returns(deref)]
  pub text: String,
  /// Which dialect the file is written in.
  #[returns(copy)]
  pub kind: togi_syntax::FileKind,
}

/// A package: the set of source files compiled together. A single-file build
/// is a package with one file; later tickets read the package root for
/// directory builds and module resolution.
#[salsa::input(debug)]
pub struct Package {
  /// The package root the file paths are relative to (empty for one file).
  #[returns(deref)]
  pub root: String,
  /// Every source file in the package.
  pub files: Vec<SourceFile>,
}

//! The NAPI surface (ADR-0036): a long-lived `Compiler` class
//! over one persistent salsa database, plus its output object.

use napi_derive::napi;

use crate::core::{CompiledOutput, PersistentCompiler};

/// The result of one compilation: emitted JavaScript, its
/// TypeScript declarations, and its source map JSON.
#[derive(Debug)]
#[napi(object)]
pub struct CompileOutput {
  /// The emitted JavaScript.
  pub code: String,
  /// The emitted TypeScript declarations.
  pub dts: String,
  /// The source map JSON.
  pub map: String,
  /// Whether the code preserves native JSX (`"jsx": "preserve"`),
  /// so consumers should treat it as `.jsx` rather than `.js`.
  /// Exposed to JavaScript as `jsxPreserved`.
  pub jsx_preserved: bool,
}

impl From<CompiledOutput> for CompileOutput {
  fn from(output: CompiledOutput) -> Self {
    Self {
      code: output.code,
      dts: output.dts,
      map: output.map,
      jsx_preserved: output.jsx_preserved,
    }
  }
}

/// A long-lived togi compiler holding one persistent salsa
/// database. Create one per project (or bundler plugin instance)
/// and reuse it across files: unchanged files stay memoized.
#[napi]
pub struct Compiler {
  inner: PersistentCompiler,
}

#[napi]
impl Compiler {
  /// Create a compiler with an empty incremental database.
  #[must_use]
  #[napi(constructor)]
  pub fn new() -> Self {
    Self {
      inner: PersistentCompiler::default(),
    }
  }

  /// Compile the `.tg`/`.tgx` file at `file_path` plus its local
  /// togi dependencies. Rejects with the rendered diagnostics
  /// when any error-severity diagnostic exists.
  ///
  /// # Errors
  ///
  /// Propagates the core compiler's rendered diagnostics (or a
  /// plain I/O message) as a NAPI error.
  #[allow(
    clippy::needless_pass_by_value,
    reason = "NAPI-RS passes owned `String` arguments from JavaScript"
  )]
  #[napi]
  pub fn compile_file(&mut self, file_path: String) -> napi::Result<CompileOutput> {
    self
      .inner
      .compile_file(&file_path)
      .map(CompileOutput::from)
      .map_err(napi::Error::from_reason)
  }

  /// Mark `file_path` so the next `compileFile` re-reads it from
  /// disk.
  #[allow(
    clippy::needless_pass_by_value,
    reason = "NAPI-RS passes owned `String` arguments from JavaScript"
  )]
  #[napi]
  pub fn invalidate(&mut self, file_path: String) {
    self.inner.invalidate(&file_path);
  }

  /// Clear every cached file timestamp, forcing the next
  /// `compileFile` to re-read its files from disk.
  #[napi]
  pub fn invalidate_all(&mut self) {
    self.inner.invalidate_all();
  }
}

impl Default for Compiler {
  fn default() -> Self {
    Self::new()
  }
}

//! NAPI-RS native binding for the togi compiler (ADR-0036): a
//! persistent salsa-backed `Compiler` class so bundler plugins
//! compile `.tg`/`.tgx` files in-process instead of spawning a
//! `togi` subprocess per file.

use napi_derive::napi;

mod compiler;
mod core;

pub use compiler::{CompileOutput, Compiler};

/// Compile one `.tg`/`.tgx` file (plus its local togi
/// dependencies) with a throwaway compiler; prefer the
/// [`Compiler`] class to reuse the incremental database.
///
/// # Errors
///
/// Propagates rendered diagnostics (or a plain I/O message) as a
/// NAPI error.
#[napi]
pub fn compile_file(file_path: String) -> napi::Result<CompileOutput> {
  Compiler::new().compile_file(file_path)
}

/// Crate name.
pub const NAME: &str = "togi_napi";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

#[cfg(test)]
mod tests;

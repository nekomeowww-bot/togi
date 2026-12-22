//! Operational (non-diagnostic) CLI failures, printed as miette reports.
//!
//! Usage errors (unknown flags, missing arguments) stay plain one-line
//! `error: …` messages at their call sites, like clap's. Everything that
//! wraps an underlying failure — an I/O error, a spawned tool failing to
//! start, a rule that does not parse — goes through here so the context
//! and its cause chain print the same way everywhere. Exit codes are the
//! callers' business and unchanged.
//!
//! Contexts and causes routinely embed file paths, so both are escaped
//! with [`togi_syntax::escape_terminal_controls`] before printing: a
//! crafted file name cannot inject terminal sequences here either. The
//! cause chain is flattened into one escaped message (joined with
//! `: `), which for the usual single-level I/O errors is unchanged.

use std::fmt;

use miette::{IntoDiagnostic as _, WrapErr as _};

/// An error whose display text is already terminal-escaped.
#[derive(Debug)]
struct SanitisedError(String);

impl fmt::Display for SanitisedError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.0)
  }
}

impl std::error::Error for SanitisedError {}

/// The escaped display texts of `error` and its sources, joined.
fn sanitised_chain<E: std::error::Error + 'static>(error: &E) -> String {
  let mut parts: Vec<String> = Vec::new();
  let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
  while let Some(cause) = current {
    parts.push(togi_syntax::escape_terminal_controls(&cause.to_string()));
    current = cause.source();
  }
  parts.join(": ")
}

/// Prints `context` as the report title with `error` as its cause.
#[allow(
  clippy::needless_pass_by_value,
  reason = "callers build the context string; escaping borrows it but the owned signature is the established API"
)]
pub fn print_error<E>(context: String, error: E)
where
  E: std::error::Error + Send + Sync + 'static,
{
  togi_syntax::install_terminal_hook();
  let context = togi_syntax::escape_terminal_controls(&context);
  let report = Err::<(), SanitisedError>(SanitisedError(sanitised_chain(&error)))
    .into_diagnostic()
    .wrap_err(context)
    .unwrap_err();
  print_report(&report);
}

/// Prints a standalone operational failure with no underlying cause.
pub fn print_message(message: &str) {
  let message = togi_syntax::escape_terminal_controls(message);
  print_report(&miette::miette!("{message}"));
}

fn print_report(report: &miette::Report) {
  togi_syntax::install_terminal_hook();
  let rendered = format!("{report:?}");
  eprint!("{rendered}");
  if !rendered.ends_with('\n') {
    eprintln!();
  }
}

//! Operational (non-diagnostic) CLI failures, printed as miette reports.
//!
//! Usage errors (unknown flags, missing arguments) stay plain one-line
//! `error: …` messages at their call sites, like clap's. Everything that
//! wraps an underlying failure — an I/O error, a spawned tool failing to
//! start, a rule that does not parse — goes through here so the context
//! and its cause chain print the same way everywhere. Exit codes are the
//! callers' business and unchanged.

use miette::{IntoDiagnostic as _, WrapErr as _};

/// Prints `context` as the report title with `error` as its cause.
pub fn print_error<E>(context: String, error: E)
where
  E: std::error::Error + Send + Sync + 'static,
{
  togi_syntax::install_terminal_hook();
  let report = Err::<(), E>(error)
    .into_diagnostic()
    .wrap_err(context)
    .unwrap_err();
  print_report(&report);
}

/// Prints a standalone operational failure with no underlying cause.
pub fn print_message(message: &str) {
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

//! The `sumu` tooling CLI.
//!
//! Subcommands:
//!
//! - `sumu fmt [--check] <file-or-dir>...` formats `.tg`/`.tgx` sources
//!   in place (walking directories recursively). With `--check` nothing
//!   is written and the exit code is 1 when any file differs from its
//!   formatted form. Parse errors are reported and exit 1; usage and I/O
//!   errors exit 2.
//! - `sumu lint [--json] [--deny-warnings] <file-or-dir>...` lints
//!   `.tg`/`.tgx` sources (walking directories recursively) with
//!   `sumu_lint`, printing human-readable diagnostics or, with `--json`,
//!   a JSON array for CI/agents. Exit 1 when any error is reported, or
//!   (with `--deny-warnings`) when any warning is; usage and I/O errors
//!   exit 2.
//! - `sumu lsp` runs the stdio language server (`sumu_lsp`) until an
//!   LSP `exit` notification or EOF: exit 0 after a `shutdown`
//!   request, 1 without one, 2 on I/O errors.
//! - `sumu migrate [--list] <name> [--check] [--from <old> --to <new>] \
//!   <file-or-dir>...` applies a `sumu_migrate` codemod in place (or,
//!   with `--check`, only reports drift with exit 1).

use std::process::ExitCode;

const USAGE: &str = "usage: sumu <command> [args]\n\ncommands:\n  fmt [--check] [--stdin [--ext tg|tgx]] <file-or-dir>...   format .tg/.tgx sources\n  lint [--json] [--deny-warnings] <file-or-dir>...   lint .tg/.tgx sources\n  migrate [--list] [--check] [--from <old> --to <new>] <name> <file-or-dir>...   run a codemod migration\n  lsp                              run the stdio language server\n  help                             show this help";

fn main() -> ExitCode {
  let args: Vec<String> = std::env::args().skip(1).collect();
  run(&args)
}

fn run(args: &[String]) -> ExitCode {
  match args.first().map(String::as_str) {
    None => {
      println!(
        "sumu {} (fmt: {}, lint: {}, migrate: {}, lsp: {}, db: {})",
        env!("CARGO_PKG_VERSION"),
        sumu_fmt::name(),
        sumu_lint::name(),
        sumu_migrate::name(),
        sumu_lsp::name(),
        togi_db::name()
      );
      ExitCode::SUCCESS
    },
    Some("help" | "--help" | "-h") => {
      println!("{USAGE}");
      ExitCode::SUCCESS
    },
    Some("fmt") => fmt::fmt(&args[1 ..]),
    Some("lint") => lint::lint(&args[1 ..]),
    Some("migrate") => migrate::migrate(&args[1 ..]),
    Some("lsp") => lsp(&args[1 ..]),
    Some(other) => {
      eprintln!("error: unknown command '{other}'\n{USAGE}");
      ExitCode::from(2)
    },
  }
}

/// `sumu lsp`: runs the stdio LSP server until `exit` or EOF.
fn lsp(args: &[String]) -> ExitCode {
  match args.first().map(String::as_str) {
    None => {},
    Some("-h" | "--help") => {
      println!("usage: sumu lsp");
      return ExitCode::SUCCESS;
    },
    Some(other) => {
      eprintln!("error: unexpected argument '{other}'\nusage: sumu lsp");
      return ExitCode::from(2);
    },
  }
  match sumu_lsp::serve_stdio() {
    Ok(0) => ExitCode::SUCCESS,
    Ok(_) => ExitCode::FAILURE,
    Err(error) => {
      eprintln!("error: sumu lsp: {error}");
      ExitCode::from(2)
    },
  }
}

mod fmt;
mod lint;
mod migrate;

#[cfg(test)]
mod tests;

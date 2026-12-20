//! The `togi` compiler CLI: the lean `rustc`-style driver.
//!
//! Only `parse`, `check`, and `build` live here; the everyday
//! developer workflow (`run`, `test`, `verify`, `--watch`, formatting,
//! linting) is `sumu`, which reuses this crate's library modules.

use std::{fs, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use togi_cli::{build::build, check::check};
use togi_syntax::{FileKind, parse};

#[derive(Parser)]
#[command(name = "togi", version, about = "The togi compiler")]
struct Cli {
  #[command(subcommand)]
  command: Command,
}

#[derive(Subcommand)]
enum Command {
  /// Parse a `.tg` / `.tgx` file and print its syntax tree. Diagnostics go to
  /// stderr; the exit code is 1 when there are any.
  Parse {
    /// The file to parse.
    file: PathBuf,
  },
  /// Compile a `.tg`/`.tgx` file (or a package directory: every `.tg`/`.tgx` file under
  /// `src/`, mirrored into `dist/`) to JavaScript and TypeScript
  /// declarations (`.d.ts`, written alongside each `.js`). Diagnostics go
  /// to stderr; the exit code is 1 when there are any (nothing is written,
  /// and stale outputs from an earlier build are removed), 2 on usage or
  /// I/O errors.
  Build {
    /// The `.tg`/`.tgx` file, or the package directory, to build.
    path: PathBuf,
    /// Write output here instead of next to the source file (single-file
    /// builds) or `dist/` (directory builds).
    #[arg(long)]
    out_dir: Option<PathBuf>,
    /// Print diagnostics as a JSON array on stdout (the same shape as
    /// `sumu lint --json`) instead of human-readable frames on stderr.
    /// Exit codes are unchanged.
    #[arg(long)]
    json: bool,
  },
  /// Type-check a `.tg`/`.tgx` file (or a package directory: every `.tg`/`.tgx` file
  /// under `src/`) through the whole compiler without emitting anything.
  /// Diagnostics go to stderr; the exit code is 1 when there are any, 2
  /// on usage or I/O errors.
  Check {
    /// The `.tg`/`.tgx` file, or the package directory, to check.
    path: PathBuf,
    /// Also dump the inferred/declared type of every signature and
    /// `let` binding to stdout.
    #[arg(long)]
    types: bool,
    /// Print diagnostics as a JSON array on stdout (the same shape as
    /// `sumu lint --json`) instead of human-readable frames on stderr.
    /// Exit codes are unchanged; `--json` takes stdout, so `--types`
    /// is not dumped alongside it.
    #[arg(long)]
    json: bool,
  },
}

fn main() -> ExitCode {
  match Cli::parse().command {
    Command::Parse { file } => parse_file(&file),
    Command::Build {
      path,
      out_dir,
      json,
    } => build(&path, out_dir.as_deref(), json),
    Command::Check { path, types, json } => check(&path, types, json),
  }
}

fn parse_file(file: &PathBuf) -> ExitCode {
  let Some(file_kind) = file
    .extension()
    .and_then(|it| it.to_str())
    .and_then(FileKind::from_extension)
  else {
    eprintln!("error: {} is not a .tg or .tgx file", file.display());
    return ExitCode::from(2);
  };
  let source = match fs::read_to_string(file) {
    Ok(source) => source,
    Err(error) => {
      togi_cli::report::print_error(format!("cannot read {}", file.display()), error);
      return ExitCode::from(2);
    },
  };
  let parse = parse(&source, file_kind);
  println!("{:#?}", parse.syntax());
  let path = file.display().to_string();
  for diagnostic in parse.diagnostics() {
    eprint!("{}", diagnostic.render_terminal(&path, &source));
  }
  if parse.has_errors() {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}

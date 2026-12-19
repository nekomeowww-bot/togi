//! The `togi` compiler CLI.

use std::{fs, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use togi_syntax::{FileKind, parse};

mod build;
mod check;
mod json;
mod paths;
mod proptest;
mod run;
mod test_cmd;
mod verify;
mod watch;
mod workspace;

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
    /// Rebuild whenever a `.tg`/`.tgx` source under the target changes
    /// (polled every 200ms). Runs until interrupted (Ctrl-C).
    #[arg(long)]
    watch: bool,
    /// Stop watching after this many poll cycles (hidden; for tests).
    #[arg(long, hide = true)]
    max_cycles: Option<usize>,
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
  /// Compile a `.tg`/`.tgx` file (and the relative `.tg`/`.tgx` modules it imports)
  /// into a temporary directory and execute the entry point with
  /// `node`, inheriting stdout/stderr and the current working
  /// directory. Compilation diagnostics go to stderr and exit 1
  /// without invoking `node`; otherwise the exit code is `node`'s.
  Run {
    /// The `.tg`/`.tgx` file to run.
    file: PathBuf,
    /// Arguments passed through to the program (`process.argv`).
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
  },
  /// Run the `#[test]` functions of a `.tg`/`.tgx` file (or a package
  /// directory: every file under `src/`) compiled in test mode with
  /// `node`. Prints `ok <name>` / `FAIL <name>: <error>` per test and
  /// a `<passed> passed, <failed> failed` summary; exits 1 when any
  /// test fails or any compile diagnostic exists. A `#[test]` function
  /// with parameters is a property test (ADR-0032): it runs 20
  /// deterministic edge/seeded cases, printing `ok <name> (20 cases)`
  /// or `FAIL <name> (counterexample: <args>)`.
  Test {
    /// The `.tg`/`.tgx` file, or the package directory, to test.
    path: PathBuf,
    /// Run only `#[test]` functions whose name contains this pattern
    /// (case-sensitive substring, ADR-0032).
    #[arg(long)]
    filter: Option<String>,
  },
  /// Verify a `.tg`/`.tgx` file (or a package directory: every
  /// `.tg`/`.tgx` file under `src/`) and print a verification receipt
  /// for its `#[requires]` / `#[ensures]` contracts (ADR-0029).
  /// Obligations are discharged with SMT-LIB 2 via `z3`
  /// (`TOGI_Z3_BIN` overrides the binary); without a solver they stay
  /// `runtime-guarded`. Exits 0 when there are no diagnostics, 1 when
  /// there are any (or, with `--strict`, when any obligation is not
  /// proven), 2 on usage or I/O errors.
  Verify {
    /// The `.tg`/`.tgx` file, or the package directory, to verify.
    path: PathBuf,
    /// Only list contract obligations whose file path or function name
    /// starts with this prefix.
    #[arg(long)]
    only: Option<String>,
    /// Print the receipt as JSON on stdout.
    #[arg(long)]
    json: bool,
    /// Exit 1 unless every obligation is proven by the solver.
    #[arg(long)]
    strict: bool,
    /// Write one `<file>.<fn>.<clause>.smt2` proof obligation per
    /// ensures clause into this directory.
    #[arg(long = "emit-smt")]
    emit_smt: Option<PathBuf>,
    /// Write one `<file>.lean` per source file plus `axioms.json`
    /// into this directory.
    #[arg(long = "emit-lean")]
    emit_lean: Option<PathBuf>,
  },
}

fn main() -> ExitCode {
  match Cli::parse().command {
    Command::Parse { file } => parse_file(&file),
    Command::Build {
      path,
      out_dir,
      json,
      watch,
      max_cycles,
    } =>
      if watch {
        watch::build_watch(&path, out_dir.as_deref(), json, max_cycles)
      } else {
        build::build(&path, out_dir.as_deref(), json)
      },
    Command::Check { path, types, json } => check::check(&path, types, json),
    Command::Run { file, args } => run::run_file(&file, &args),
    Command::Test { path, filter } => test_cmd::test_command(&path, filter.as_deref()),
    Command::Verify {
      path,
      only,
      json,
      strict,
      emit_smt,
      emit_lean,
    } => verify::verify_command(
      &path,
      only.as_deref(),
      json,
      strict,
      emit_smt.as_deref(),
      emit_lean.as_deref(),
    ),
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
      eprintln!("error: cannot read {}: {error}", file.display());
      return ExitCode::from(2);
    },
  };
  let parse = parse(&source, file_kind);
  println!("{:#?}", parse.syntax());
  let path = file.display().to_string();
  for diagnostic in parse.diagnostics() {
    eprint!("{}", diagnostic.render(&path, &source));
  }
  if parse.has_errors() {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}

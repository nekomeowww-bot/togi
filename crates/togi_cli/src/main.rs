//! The `togi` compiler CLI.

use std::{
  collections::BTreeSet,
  fmt::Write as _,
  fs,
  path::{Component, Path, PathBuf},
  process::{Command as ProcessCommand, ExitCode},
  time::{SystemTime, UNIX_EPOCH},
};

use clap::{Parser, Subcommand};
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
        build_watch(&path, out_dir.as_deref(), json, max_cycles)
      } else {
        build(&path, out_dir.as_deref(), json)
      },
    Command::Check { path, types, json } => check(&path, types, json),
    Command::Run { file, args } => run_file(&file, &args),
    Command::Test { path, filter } => test_command(&path, filter.as_deref()),
    Command::Verify {
      path,
      only,
      json,
      strict,
      emit_smt,
      emit_lean,
    } => verify_command(
      &path,
      only.as_deref(),
      json,
      strict,
      emit_smt.as_deref(),
      emit_lean.as_deref(),
    ),
  }
}

fn build(path: &Path, out_dir: Option<&Path>, json: bool) -> ExitCode {
  if path.is_dir() {
    build_package_dir(path, out_dir, json)
  } else {
    build_single_file(path, out_dir, json)
  }
}

/// The directory whose `.tg`/`.tgx` files a watch watches: a package's
/// `src/`, a directory itself, or a single file's parent directory.
fn watch_root(path: &Path) -> PathBuf {
  if path.is_dir() {
    let src = path.join("src");
    if src.is_dir() {
      src
    } else {
      path.to_path_buf()
    }
  } else {
    path
      .parent()
      .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
  }
}

/// A snapshot of every `.tg`/`.tgx` file under `root`: absolute path to
/// `(len, mtime)`. Unreadable entries are skipped, so a file vanishing
/// mid-scan reads as a change on the next poll rather than an error.
fn watch_snapshot(root: &Path) -> std::collections::BTreeMap<PathBuf, (u64, Option<SystemTime>)> {
  fn walk(
    current: &Path,
    out: &mut std::collections::BTreeMap<PathBuf, (u64, Option<SystemTime>)>,
  ) {
    let Ok(entries) = fs::read_dir(current) else {
      return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
      if path.is_dir() {
        walk(&path, out);
      } else if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| FileKind::from_extension(ext).is_some())
        && let Ok(metadata) = fs::metadata(&path)
      {
        let modified = metadata.modified().ok();
        out.insert(path, (metadata.len(), modified));
      }
    }
  }
  let mut snapshot = std::collections::BTreeMap::new();
  walk(root, &mut snapshot);
  snapshot
}

/// `togi build --watch`: build once, print `watching <path>...`, then
/// poll the discovered `.tg`/`.tgx` files every 200ms and rebuild on
/// any mtime/size change or newly added file. With `--max-cycles n`
/// the loop stops after `n` polls and exits with the last build's
/// exit code (0 polls: exit right after the initial build).
fn build_watch(
  path: &Path,
  out_dir: Option<&Path>,
  json: bool,
  max_cycles: Option<usize>,
) -> ExitCode {
  use std::io::Write as _;

  // Snapshot before the first build, so a change landing during it is
  // still picked up by the first poll instead of being baked in.
  let root = watch_root(path);
  let mut snapshot = watch_snapshot(&root);
  let mut last = build(path, out_dir, json);
  let label = if path.is_dir() {
    root.clone()
  } else {
    path.to_path_buf()
  };
  println!("watching {}...", label.display());
  let _ = std::io::stdout().flush();
  if max_cycles == Some(0) {
    return last;
  }
  let mut cycles = 0_usize;
  loop {
    std::thread::sleep(std::time::Duration::from_millis(200));
    cycles += 1;
    let current = watch_snapshot(&root);
    if current != snapshot {
      snapshot = current;
      last = build(path, out_dir, json);
      println!("rebuilt {}...", label.display());
      let _ = std::io::stdout().flush();
    }
    if max_cycles.is_some_and(|max| cycles >= max) {
      break;
    }
  }
  last
}

fn check(path: &Path, types: bool, json: bool) -> ExitCode {
  if path.is_dir() {
    check_package_dir(path, types, json)
  } else {
    check_single_file(path, types, json)
  }
}

/// One diagnostic collected for `--json` output.
struct CollectedDiagnostic {
  file: String,
  code: String,
  severity: &'static str,
  message: String,
  line: usize,
  column: usize,
  start: u32,
  end: u32,
  hint: Option<String>,
}

/// Where diagnostics go: human-readable frames on stderr (the default),
/// or collected for a `--json` array on stdout (`sumu lint --json`
/// shape). Exit-code logic in the `report_*` functions is unchanged.
enum DiagSink {
  Stderr,
  Json(Vec<CollectedDiagnostic>),
}

impl DiagSink {
  const fn new(json: bool) -> Self {
    if json {
      Self::Json(Vec::new())
    } else {
      Self::Stderr
    }
  }

  fn emit(&mut self, file: &str, source: &str, diagnostic: &togi_db::Diagnostic) {
    match self {
      Self::Stderr => eprint!("{}", diagnostic.render(file, source)),
      Self::Json(collected) => {
        let (start, end) = diagnostic.range().map_or((0, 0), |range| {
          (u32::from(range.start()), u32::from(range.end()))
        });
        let (line, column) = line_column(source, start);
        collected.push(CollectedDiagnostic {
          file: file.to_owned(),
          code: diagnostic.code().to_owned(),
          severity: if diagnostic.is_warning() {
            "warning"
          } else {
            "error"
          },
          message: diagnostic.message().to_owned(),
          line,
          column,
          start,
          end,
          hint: diagnostic.fixes().first().map(|fix| fix.message.clone()),
        });
      },
    }
  }

  /// Prints the collected JSON array when this sink is a JSON sink.
  fn finish(self) {
    if let Self::Json(collected) = self {
      println!("{}", render_diagnostics_json(&collected));
    }
  }
}

/// 1-based line/column of byte offset `start` in `source`.
fn line_column(source: &str, start: u32) -> (usize, usize) {
  let upto = usize::try_from(start)
    .unwrap_or(usize::MAX)
    .min(source.len());
  let prefix = &source[.. upto];
  let line = prefix.matches('\n').count() + 1;
  let column = prefix
    .rsplit('\n')
    .next()
    .map_or(1, |last| last.chars().count() + 1);
  (line, column)
}

fn json_escape(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  for ch in text.chars() {
    match ch {
      '"' => out.push_str("\\\""),
      '\\' => out.push_str("\\\\"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      ch if (ch as u32) < 0x20 => {
        let _ = write!(out, "\\u{:04x}", ch as u32);
      },
      ch => out.push(ch),
    }
  }
  out
}

fn json_string(text: &str) -> String {
  format!("\"{}\"", json_escape(text))
}

/// The `--json` shape shared with `sumu lint --json`: an array of
/// `{file, code, severity, message, line, column, range:{start,end},
/// hint}` objects.
fn render_diagnostics_json(diagnostics: &[CollectedDiagnostic]) -> String {
  let mut out = String::from("[");
  for (index, diagnostic) in diagnostics.iter().enumerate() {
    if index > 0 {
      out.push(',');
    }
    let hint = diagnostic
      .hint
      .as_ref()
      .map_or_else(|| "null".to_owned(), |hint| json_string(hint));
    let _ = write!(
      out,
      "{{\"file\":{},\"code\":{},\"severity\":{},\"message\":{},\"line\":{},\"column\":{},\"range\":{{\"start\":{},\"end\":{}}},\"hint\":{hint}}}",
      json_string(&diagnostic.file),
      json_string(&diagnostic.code),
      json_string(diagnostic.severity),
      json_string(&diagnostic.message),
      diagnostic.line,
      diagnostic.column,
      diagnostic.start,
      diagnostic.end,
    );
  }
  out.push(']');
  out
}

/// Prints the `--types` dump of every file: a `--- <path>` header, then
/// the signatures and binding types from `togi_types::dump_types`.
fn print_types(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
) {
  for (disk, file) in files.iter().zip(file_ids) {
    println!("--- {}", disk.rel);
    print!("{}", togi_types::dump_types(db, package, *file));
  }
}

fn check_package_dir(dir: &Path, types: bool, json: bool) -> ExitCode {
  let src = dir.join("src");
  if !src.is_dir() {
    eprintln!("error: {} has no src/ directory to check", dir.display());
    return ExitCode::from(2);
  }
  let files = match collect_disk_files(&src) {
    Ok(files) => files,
    Err((path, error)) => {
      eprintln!("error: cannot read {}: {error}", path.display());
      return ExitCode::from(2);
    },
  };
  if files.is_empty() {
    eprintln!("error: no .tg/.tgx files under {}", src.display());
    return ExitCode::from(2);
  }
  let db = togi_db::Database::default();
  let file_ids: Vec<togi_db::SourceFile> = files
    .iter()
    .map(|file| togi_db::SourceFile::new(&db, file.rel.clone(), file.text.clone(), file.kind))
    .collect();
  let package = togi_db::Package::new(&db, String::new(), file_ids.clone());
  let mut sink = DiagSink::new(json);
  let mut any = report_diagnostics(&db, package, &files, &file_ids, &mut sink);
  if !any {
    any = report_extern_diagnostics(&db, package, &files, &file_ids, dir, &mut sink);
  }
  if types && !json {
    print_types(&db, package, &files, &file_ids);
  }
  sink.finish();
  if any {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}

fn check_single_file(file: &Path, types: bool, json: bool) -> ExitCode {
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
  let entry_abs = absolute_normalized(file);
  let entry_dir = entry_abs
    .parent()
    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
  let entry_rel = file
    .file_name()
    .and_then(|name| name.to_str())
    .unwrap_or("main.tg")
    .to_owned();
  let db = togi_db::Database::default();
  let (disk_files, file_ids) =
    match discover_single_package(&db, &entry_rel, &entry_abs, &entry_dir, source, file_kind) {
      Ok(found) => found,
      Err(code) => return code,
    };
  let mut order: Vec<usize> = (0 .. disk_files.len()).collect();
  order.sort_by(|a, b| disk_files[*a].rel.cmp(&disk_files[*b].rel).then(a.cmp(b)));
  let sorted_files: Vec<DiskFile> = order
    .iter()
    .map(|i| DiskFile {
      rel: disk_files[*i].rel.clone(),
      text: disk_files[*i].text.clone(),
      kind: disk_files[*i].kind,
    })
    .collect();
  let sorted_ids: Vec<togi_db::SourceFile> = order.iter().map(|i| file_ids[*i]).collect();
  let package = togi_db::Package::new(&db, String::new(), sorted_ids.clone());
  let mut sink = DiagSink::new(json);
  let mut any = report_diagnostics(&db, package, &sorted_files, &sorted_ids, &mut sink);
  if !any {
    any = report_extern_diagnostics(
      &db,
      package,
      &sorted_files,
      &sorted_ids,
      &entry_dir,
      &mut sink,
    );
  }
  if types && !json {
    print_types(&db, package, &sorted_files, &sorted_ids);
  }
  sink.finish();
  if any {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}

/// One source file read from disk, with its package-relative path.
struct DiskFile {
  rel: String,
  text: String,
  kind: FileKind,
}

/// Every `.tg`/`.tgx` file under `root`, recursively, sorted by
/// package-relative (`/`-separated) path. An unreadable file is an I/O
/// error (exit 2 at the caller).
fn collect_disk_files(root: &Path) -> Result<Vec<DiskFile>, (PathBuf, std::io::Error)> {
  fn walk(
    base: &Path,
    current: &Path,
    out: &mut Vec<(String, PathBuf)>,
  ) -> Result<(), (PathBuf, std::io::Error)> {
    let entries = fs::read_dir(current).map_err(|error| (current.to_path_buf(), error))?;
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
      if path.is_dir() {
        walk(base, &path, out)?;
      } else if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| FileKind::from_extension(ext).is_some())
      {
        let rel = path
          .strip_prefix(base)
          .unwrap_or(&path)
          .to_string_lossy()
          .replace('\\', "/");
        out.push((rel, path));
      }
    }
    Ok(())
  }
  let mut found = Vec::new();
  walk(root, root, &mut found)?;
  found.sort();
  let mut files = Vec::new();
  for (rel, path) in found {
    let text = fs::read_to_string(&path).map_err(|error| (path.clone(), error))?;
    let kind = path
      .extension()
      .and_then(|ext| ext.to_str())
      .and_then(FileKind::from_extension)
      .expect("collect_disk_files only keeps .tg/.tgx files");
    files.push(DiskFile { rel, text, kind });
  }
  Ok(files)
}

/// Prints every diagnostic of every file (in path order) to `sink`
/// (stderr frames, or collected for `--json`) and reports whether any
/// error existed (warnings print but do not fail).
fn report_diagnostics(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  sink: &mut DiagSink,
) -> bool {
  let mut any = false;
  for (disk, file) in files.iter().zip(file_ids) {
    let diagnostics = togi_types::module_diagnostics(db, package, *file);
    if diagnostics
      .iter()
      .any(|diagnostic| !diagnostic.is_warning())
    {
      any = true;
    }
    for diagnostic in &diagnostics {
      sink.emit(&disk.rel, &disk.text, diagnostic);
    }
  }
  any
}

/// Prints the codegen-stage effect diagnostics of every file (in path
/// order) and reports whether any exist. Builds run this after the
/// type gate: `fn` operations and `handle` emit by evidence passing,
/// so only `ctl` operations fail here with `togi/unsupported`.
fn report_effect_diagnostics(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  sink: &mut DiagSink,
) -> bool {
  let mut any = false;
  for (disk, file) in files.iter().zip(file_ids) {
    let diagnostics = togi_codegen::effect_codegen_diagnostics(db, package, *file);
    any |= !diagnostics.is_empty();
    for diagnostic in &diagnostics {
      sink.emit(&disk.rel, &disk.text, diagnostic);
    }
  }
  any
}

/// Prints the shadow-TypeScript extern diagnostics of every file
/// (in path order) and reports whether any exist (ADR-0019 slice
/// B). Callers run this only when the core diagnostics are clean,
/// so syntax/HIR/type errors are never drowned in shadow noise.
fn report_extern_diagnostics(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  project_root: &Path,
  sink: &mut DiagSink,
) -> bool {
  let mut any = false;
  for (disk, file) in files.iter().zip(file_ids) {
    let diagnostics = togi_dts::check_module_externs(db, package, *file, project_root);
    any |= !diagnostics.is_empty();
    for diagnostic in &diagnostics {
      sink.emit(&disk.rel, &disk.text, diagnostic);
    }
  }
  any
}

fn write_output(path: &Path, contents: &str) -> Result<(), std::io::Error> {
  if let Some(parent) = path.parent() {
    fs::create_dir_all(parent)?;
  }
  fs::write(path, contents)
}

/// Deletes a stale output file a failed build would have written, so
/// `togi build; node out/x.js` cannot silently run the previous build,
/// and says so. A file that does not exist is not mentioned.
fn remove_stale_output(path: &Path) -> Result<(), std::io::Error> {
  match fs::remove_file(path) {
    Ok(()) => {
      eprintln!("removed stale output {}", path.display());
      Ok(())
    },
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
    Err(error) => Err(error),
  }
}

fn build_package_dir(dir: &Path, out_dir: Option<&Path>, json: bool) -> ExitCode {
  let src = dir.join("src");
  if !src.is_dir() {
    eprintln!("error: {} has no src/ directory to build", dir.display());
    return ExitCode::from(2);
  }
  let files = match collect_disk_files(&src) {
    Ok(files) => files,
    Err((path, error)) => {
      eprintln!("error: cannot read {}: {error}", path.display());
      return ExitCode::from(2);
    },
  };
  if files.is_empty() {
    eprintln!("error: no .tg/.tgx files under {}", src.display());
    return ExitCode::from(2);
  }
  let db = togi_db::Database::default();
  let file_ids: Vec<togi_db::SourceFile> = files
    .iter()
    .map(|file| togi_db::SourceFile::new(&db, file.rel.clone(), file.text.clone(), file.kind))
    .collect();
  let package = togi_db::Package::new(&db, String::new(), file_ids.clone());
  let out_root = out_dir.map_or_else(|| dir.join("dist"), Path::to_path_buf);
  // Nothing is written while any diagnostic exists anywhere in the
  // package; the stale outputs of an earlier build are deleted instead.
  let mut sink = DiagSink::new(json);
  if report_diagnostics(&db, package, &files, &file_ids, &mut sink)
    || report_effect_diagnostics(&db, package, &files, &file_ids, &mut sink)
    || report_extern_diagnostics(&db, package, &files, &file_ids, dir, &mut sink)
  {
    for disk in &files {
      let rel_path = Path::new(&disk.rel);
      for stale in [
        out_root.join(rel_path.with_extension("js")),
        out_root.join(rel_path.with_extension("js.map")),
        out_root.join(rel_path.with_extension("d.ts")),
      ] {
        if let Err(error) = remove_stale_output(&stale) {
          eprintln!(
            "error: cannot remove stale output {}: {error}",
            stale.display()
          );
          return ExitCode::from(2);
        }
      }
    }
    sink.finish();
    return ExitCode::FAILURE;
  }
  for (disk, file) in files.iter().zip(&file_ids) {
    let emitted = togi_codegen::emit_js(&db, package, *file);
    let (Some(code), Some(source_map)) = (emitted.code, emitted.source_map) else {
      eprintln!(
        "error: internal error: emission produced no code for {}",
        disk.rel
      );
      return ExitCode::from(2);
    };
    let rel_path = Path::new(&disk.rel);
    let js_path = out_root.join(rel_path.with_extension("js"));
    if let Err(error) = write_output(&js_path, &code) {
      eprintln!("error: cannot write {}: {error}", js_path.display());
      return ExitCode::from(2);
    }
    let map_path = out_root.join(rel_path.with_extension("js.map"));
    if let Err(error) = write_output(&map_path, &source_map) {
      eprintln!("error: cannot write {}: {error}", map_path.display());
      return ExitCode::from(2);
    }
    let Some(declarations) = togi_dts::emit_dts(&db, package, *file) else {
      eprintln!(
        "error: internal error: declaration emission produced nothing for {}",
        disk.rel
      );
      return ExitCode::from(2);
    };
    let dts_path = out_root.join(rel_path.with_extension("d.ts"));
    if let Err(error) = write_output(&dts_path, &declarations) {
      eprintln!("error: cannot write {}: {error}", dts_path.display());
      return ExitCode::from(2);
    }
  }
  sink.finish();
  ExitCode::SUCCESS
}

/// Folds `.`/`..` components lexically (no filesystem access).
fn normalize_path(path: &Path) -> PathBuf {
  let mut absolute = false;
  let mut parts: Vec<std::ffi::OsString> = Vec::new();
  for component in path.components() {
    match component {
      Component::RootDir | Component::Prefix(_) => {
        absolute = true;
      },
      Component::ParentDir =>
        if parts.last().is_some_and(|last| last != "..") {
          parts.pop();
        } else if !absolute {
          parts.push(std::ffi::OsString::from(".."));
        },
      Component::CurDir => {},
      Component::Normal(part) => parts.push(part.to_owned()),
    }
  }
  let mut out = if absolute {
    PathBuf::from("/")
  } else {
    PathBuf::new()
  };
  out.extend(parts);
  if out.as_os_str().is_empty() {
    out.push(".");
  }
  out
}

fn absolute_normalized(path: &Path) -> PathBuf {
  if path.is_absolute() {
    normalize_path(path)
  } else {
    normalize_path(&std::env::current_dir().unwrap_or_default().join(path))
  }
}

/// The lowest common ancestor directory of `paths` (their parent
/// directories' common prefix; `/` when there is nothing to share).
fn common_ancestor(paths: &[PathBuf]) -> PathBuf {
  let dirs: Vec<PathBuf> = paths
    .iter()
    .filter_map(|path| path.parent().map(Path::to_path_buf))
    .collect();
  let Some(first) = dirs.first() else {
    return PathBuf::from("/");
  };
  let mut absolute = first.is_absolute();
  let mut prefix: Vec<std::ffi::OsString> = Vec::new();
  for component in first.components() {
    match component {
      Component::Normal(part) => prefix.push(part.to_owned()),
      Component::RootDir | Component::Prefix(_) => absolute = true,
      Component::CurDir | Component::ParentDir => {},
    }
  }
  for dir in &dirs[1 ..] {
    let mut common: Vec<std::ffi::OsString> = Vec::new();
    let mut components = dir.components().filter_map(|component| match component {
      Component::Normal(part) => Some(part.to_owned()),
      _ => None,
    });
    for part in &prefix {
      match components.next() {
        Some(next) if &next == part => common.push(part.clone()),
        _ => break,
      }
    }
    prefix = common;
  }
  let mut out = if absolute {
    PathBuf::from("/")
  } else {
    PathBuf::new()
  };
  out.extend(prefix);
  if out.as_os_str().is_empty() {
    return PathBuf::from("/");
  }
  out
}

/// `path` relative to `root` as a `/`-separated string (the mirrored
/// package-relative form); `path` itself when it is not under `root`.
fn mirror_rel(path: &Path, root: &Path) -> String {
  path.strip_prefix(root).map_or_else(
    |_| path.to_string_lossy().into_owned(),
    |rel| rel.to_string_lossy().replace('\\', "/"),
  )
}

/// Existing relative non-togi import targets (`.js`/`.mjs`/`.cjs`/`.json`
/// FFI modules) of `files`, resolved against each importer's absolute
/// path. They take part in the common-ancestor computation for
/// `togi run`/`togi test` so a `../ffi.js` import mirrors inside the
/// temp directory like a `../lib.tg` one.
fn local_dependency_sources(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  abs_paths: &[PathBuf],
) -> Vec<PathBuf> {
  let mut out = Vec::new();
  for ((_, file_id), abs) in files.iter().zip(file_ids).zip(abs_paths) {
    let Some(importer_dir) = abs.parent() else {
      continue;
    };
    let tree = togi_hir::module_item_tree(db, *file_id);
    for item in &tree.items {
      let specifier = match item {
        togi_hir::Item::Import(item) => item.source.as_deref(),
        togi_hir::Item::ExportNamed(item) => item.source.as_deref(),
        togi_hir::Item::ExportAll(item) => item.source.as_deref(),
        _ => None,
      };
      let Some(specifier) = specifier else {
        continue;
      };
      if !(specifier.starts_with("./") || specifier.starts_with("../"))
        || togi_hir::is_togi_specifier(specifier)
      {
        continue;
      }
      let is_dependency = Path::new(specifier)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
          ["js", "mjs", "cjs", "json"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
        });
      if !is_dependency {
        continue;
      }
      let source = normalize_path(&importer_dir.join(specifier));
      if source.is_file() {
        out.push(source);
      }
    }
  }
  out
}

/// Rebases a package onto its common ancestor: the lowest common
/// ancestor directory of every file (and every existing relative JS/JSON
/// dependency it names) becomes the new package root, so a file that
/// imports `../lib.tg` is mirrored at e.g. `sub/main.tg` beside
/// `lib.tg` instead of escaping the entry directory. Returns the
/// rebased files (same order), their fresh source ids, and the common
/// ancestor. Module resolution is unaffected: `../lib.tg` from
/// `sub/main.tg` resolves to `lib.tg`, exactly as before rebasing.
fn rebase_to_common_ancestor(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  abs_paths: &[PathBuf],
) -> (Vec<DiskFile>, Vec<togi_db::SourceFile>, PathBuf) {
  let mut all: Vec<PathBuf> = abs_paths.to_vec();
  all.extend(local_dependency_sources(db, files, file_ids, abs_paths));
  let root = common_ancestor(&all);
  let mut rebased_files = Vec::with_capacity(files.len());
  let mut rebased_ids = Vec::with_capacity(files.len());
  for (disk, abs) in files.iter().zip(abs_paths) {
    let rel = abs.strip_prefix(&root).map_or_else(
      |_| disk.rel.clone(),
      |rel| rel.to_string_lossy().replace('\\', "/"),
    );
    rebased_ids.push(togi_db::SourceFile::new(
      db,
      rel.clone(),
      disk.text.clone(),
      disk.kind,
    ));
    rebased_files.push(DiskFile {
      rel,
      text: disk.text.clone(),
      kind: disk.kind,
    });
  }
  (rebased_files, rebased_ids, root)
}

/// The files of a single-file build's package: the entry plus every
/// `.tg` module it (transitively) names relatively, discovered
/// breadth-first from the entry's imports and re-exports. A named file
/// that cannot be read is an I/O error (exit 2 at the caller); a named
/// file that does not exist is left to module resolution to report.
fn discover_single_package(
  db: &togi_db::Database,
  entry_rel: &str,
  entry_abs: &Path,
  entry_dir: &Path,
  source: String,
  file_kind: FileKind,
) -> Result<(Vec<DiskFile>, Vec<togi_db::SourceFile>), ExitCode> {
  let mut disk_files: Vec<DiskFile> = Vec::new();
  let mut file_ids: Vec<togi_db::SourceFile> = Vec::new();
  let mut seen: BTreeSet<PathBuf> = BTreeSet::from([entry_abs.to_path_buf()]);
  let mut queue: Vec<(String, PathBuf, String, FileKind)> = vec![(
    entry_rel.to_owned(),
    entry_abs.to_path_buf(),
    source,
    file_kind,
  )];
  while let Some((rel, _abs, text, kind)) = queue.first().cloned() {
    queue.remove(0);
    let source_id = togi_db::SourceFile::new(db, rel.clone(), text.clone(), kind);
    let tree = togi_hir::module_item_tree(db, source_id);
    disk_files.push(DiskFile {
      rel: rel.clone(),
      text,
      kind,
    });
    file_ids.push(source_id);
    for item in &tree.items {
      let specifier = match item {
        togi_hir::Item::Import(item) => item.source.as_deref(),
        togi_hir::Item::ExportNamed(item) => item.source.as_deref(),
        togi_hir::Item::ExportAll(item) => item.source.as_deref(),
        _ => None,
      };
      let Some(specifier) = specifier else {
        continue;
      };
      let Some(target_rel) = togi_hir::resolve_togi_specifier(&rel, specifier) else {
        continue;
      };
      let target_abs = normalize_path(&entry_dir.join(&target_rel));
      if seen.contains(&target_abs) {
        continue;
      }
      let Some(target_kind) = target_abs
        .extension()
        .and_then(|ext| ext.to_str())
        .and_then(FileKind::from_extension)
      else {
        continue;
      };
      if !target_abs.is_file() {
        continue;
      }
      let target_text = match fs::read_to_string(&target_abs) {
        Ok(text) => text,
        Err(error) => {
          eprintln!("error: cannot read {}: {error}", target_abs.display());
          return Err(ExitCode::from(2));
        },
      };
      seen.insert(target_abs.clone());
      queue.push((target_rel, target_abs, target_text, target_kind));
    }
  }
  Ok((disk_files, file_ids))
}

fn build_single_file(file: &Path, out_dir: Option<&Path>, json: bool) -> ExitCode {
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
  let entry_abs = absolute_normalized(file);
  let entry_dir = entry_abs
    .parent()
    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
  let entry_rel = file
    .file_name()
    .and_then(|name| name.to_str())
    .unwrap_or("main.tg")
    .to_owned();

  // The entry and every relative module it (transitively) imports
  // are emitted (see the output loop below).
  let db = togi_db::Database::default();
  let (disk_files, file_ids) =
    match discover_single_package(&db, &entry_rel, &entry_abs, &entry_dir, source, file_kind) {
      Ok(found) => found,
      Err(code) => return code,
    };
  // Deterministic diagnostic order (the entry's own name is its file name).
  let mut order: Vec<usize> = (0 .. disk_files.len()).collect();
  order.sort_by(|a, b| disk_files[*a].rel.cmp(&disk_files[*b].rel).then(a.cmp(b)));
  let sorted_files: Vec<DiskFile> = order
    .iter()
    .map(|i| DiskFile {
      rel: disk_files[*i].rel.clone(),
      text: disk_files[*i].text.clone(),
      kind: disk_files[*i].kind,
    })
    .collect();
  let sorted_ids: Vec<togi_db::SourceFile> = order.iter().map(|i| file_ids[*i]).collect();
  let package = togi_db::Package::new(&db, String::new(), sorted_ids.clone());
  let out_dir = out_dir.map_or_else(
    || {
      file
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
    },
    Path::to_path_buf,
  );
  // Every discovered module is emitted, mirroring its
  // package-relative path under the output directory, so the
  // rewritten `./dep.js` specifiers resolve and `node <built.js>`
  // works immediately. Without `--out-dir` that is beside the
  // sources, including `..` relatives.
  let outputs: Vec<(PathBuf, PathBuf, PathBuf)> = sorted_files
    .iter()
    .map(|disk| {
      let rel_path = Path::new(&disk.rel);
      (
        out_dir.join(rel_path.with_extension("js")),
        out_dir.join(rel_path.with_extension("js.map")),
        out_dir.join(rel_path.with_extension("d.ts")),
      )
    })
    .collect();
  // Nothing is written while any diagnostic exists; the stale outputs of
  // an earlier build are deleted instead.
  let mut sink = DiagSink::new(json);
  if report_diagnostics(&db, package, &sorted_files, &sorted_ids, &mut sink)
    || report_effect_diagnostics(&db, package, &sorted_files, &sorted_ids, &mut sink)
    || report_extern_diagnostics(
      &db,
      package,
      &sorted_files,
      &sorted_ids,
      &entry_dir,
      &mut sink,
    )
  {
    for (js_path, map_path, dts_path) in &outputs {
      for stale in [js_path, map_path, dts_path] {
        if let Err(error) = remove_stale_output(stale) {
          eprintln!(
            "error: cannot remove stale output {}: {error}",
            stale.display()
          );
          return ExitCode::from(2);
        }
      }
    }
    sink.finish();
    return ExitCode::FAILURE;
  }
  for ((disk, file_id), (js_path, map_path, dts_path)) in
    sorted_files.iter().zip(&sorted_ids).zip(&outputs)
  {
    if let Err(code) = write_emitted_file(
      &db, package, *file_id, &disk.rel, js_path, map_path, dts_path,
    ) {
      return code;
    }
  }
  sink.finish();
  ExitCode::SUCCESS
}

/// Emits one module's `.js` + `.js.map` + `.d.ts` to its output paths.
fn write_emitted_file(
  db: &togi_db::Database,
  package: togi_db::Package,
  file_id: togi_db::SourceFile,
  rel: &str,
  js_path: &Path,
  map_path: &Path,
  dts_path: &Path,
) -> Result<(), ExitCode> {
  let emitted = togi_codegen::emit_js(db, package, file_id);
  let Some(code) = emitted.code else {
    eprintln!("error: internal error: emission produced no code for {rel}");
    return Err(ExitCode::from(2));
  };
  if let Err(error) = write_output(js_path, &code) {
    eprintln!("error: cannot write {}: {error}", js_path.display());
    return Err(ExitCode::from(2));
  }
  if let Some(source_map) = emitted.source_map
    && let Err(error) = write_output(map_path, &source_map)
  {
    eprintln!("error: cannot write {}: {error}", map_path.display());
    return Err(ExitCode::from(2));
  }
  let Some(declarations) = togi_dts::emit_dts(db, package, file_id) else {
    eprintln!("error: internal error: declaration emission produced nothing for {rel}");
    return Err(ExitCode::from(2));
  };
  if let Err(error) = write_output(dts_path, &declarations) {
    eprintln!("error: cannot write {}: {error}", dts_path.display());
    return Err(ExitCode::from(2));
  }
  Ok(())
}

/// The nearest `node_modules` directory at or above `start`, if any.
fn find_node_modules(start: &Path) -> Option<PathBuf> {
  let mut current = Some(start);
  while let Some(dir) = current {
    let candidate = dir.join("node_modules");
    if candidate.is_dir() {
      return Some(candidate);
    }
    current = dir.parent();
  }
  None
}

/// Links the project's nearest `node_modules` into the temp run
/// directory, so Node ESM resolves bare npm imports from the
/// emitted files there (which otherwise walk up from `/tmp/` and
/// find nothing).
fn link_node_modules(temp: &Path, start: &Path) -> Result<(), ExitCode> {
  let Some(source) = find_node_modules(start) else {
    return Ok(());
  };
  let link = temp.join("node_modules");
  if fs::symlink_metadata(&link).is_ok() {
    return Ok(());
  }
  #[cfg(unix)]
  match std::os::unix::fs::symlink(&source, &link) {
    Ok(()) => Ok(()),
    Err(error) => {
      eprintln!(
        "error: cannot link {} into {}: {error}",
        source.display(),
        link.display()
      );
      Err(ExitCode::from(2))
    },
  }
  #[cfg(not(unix))]
  {
    let _ = source;
    Ok(())
  }
}

/// Links (or, off unix, copies) every relative non-togi import target
/// of the emitted modules (`./ffi.js`, `./sub/bar.mjs`, …) from the
/// source tree into the matching relative path inside the temp run
/// directory, so Node resolves the emitted files' relative JS FFI
/// imports there. `base_dir` is the directory the modules'
/// package-relative paths are rooted at: the common ancestor of the
/// entry and every discovered local dependency (see
/// [`rebase_to_common_ancestor`]).
/// Relative togi imports are skipped (they are emitted); a target
/// that escapes the temp directory even after the common-ancestor
/// rebase is an error (exit 2); a missing target is left alone
/// (module resolution reports it).
fn link_relative_imports(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  base_dir: &Path,
  temp: &Path,
) -> Result<(), ExitCode> {
  for (disk, file_id) in files.iter().zip(file_ids) {
    let tree = togi_hir::module_item_tree(db, *file_id);
    let importer_dir = Path::new(&disk.rel)
      .parent()
      .map_or_else(PathBuf::new, Path::to_path_buf);
    for item in &tree.items {
      let specifier = match item {
        togi_hir::Item::Import(item) => item.source.as_deref(),
        togi_hir::Item::ExportNamed(item) => item.source.as_deref(),
        togi_hir::Item::ExportAll(item) => item.source.as_deref(),
        _ => None,
      };
      let Some(specifier) = specifier else {
        continue;
      };
      if !(specifier.starts_with("./") || specifier.starts_with("../"))
        || togi_hir::is_togi_specifier(specifier)
      {
        continue;
      }
      let source = normalize_path(&base_dir.join(&importer_dir).join(specifier));
      if !source.is_file() {
        continue;
      }
      let dest_rel = normalize_path(&importer_dir.join(specifier));
      if dest_rel
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::RootDir))
      {
        eprintln!(
          "error: import path escapes the common root: {specifier} (in {})",
          disk.rel
        );
        return Err(ExitCode::from(2));
      }
      let dest = temp.join(&dest_rel);
      if fs::symlink_metadata(&dest).is_ok() {
        continue;
      }
      if let Some(parent) = dest.parent()
        && let Err(error) = fs::create_dir_all(parent)
      {
        eprintln!("error: cannot create {}: {error}", parent.display());
        return Err(ExitCode::from(2));
      }
      let linked = {
        #[cfg(unix)]
        {
          std::os::unix::fs::symlink(&source, &dest).is_ok()
        }
        #[cfg(not(unix))]
        {
          false
        }
      };
      if !linked && let Err(error) = fs::copy(&source, &dest) {
        eprintln!(
          "error: cannot link {} into {}: {error}",
          source.display(),
          dest.display()
        );
        return Err(ExitCode::from(2));
      }
    }
  }
  Ok(())
}

/// A temporary directory removed on drop.
struct TempDir {
  path: PathBuf,
}

impl TempDir {
  fn new() -> Result<Self, std::io::Error> {
    let nanos = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |duration| duration.as_nanos());
    let pid = std::process::id();
    for attempt in 0_u32 .. 100 {
      let path = std::env::temp_dir().join(format!("togi-run-{pid}-{nanos}-{attempt}"));
      match fs::create_dir(&path) {
        Ok(()) => return Ok(Self { path }),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {},
        Err(error) => return Err(error),
      }
    }
    Err(std::io::Error::new(
      std::io::ErrorKind::AlreadyExists,
      "cannot create a unique temporary directory",
    ))
  }

  fn path(&self) -> &Path {
    &self.path
  }
}

impl Drop for TempDir {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.path);
  }
}

#[allow(
  clippy::too_many_lines,
  reason = "one linear pipeline: discover, rebase, check, emit, execute"
)]
fn run_file(file: &Path, args: &[String]) -> ExitCode {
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
  let entry_abs = absolute_normalized(file);
  let entry_dir = entry_abs
    .parent()
    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
  let entry_rel = file
    .file_name()
    .and_then(|name| name.to_str())
    .unwrap_or("main.tg")
    .to_owned();
  let db = togi_db::Database::default();
  let (disk_files, file_ids) =
    match discover_single_package(&db, &entry_rel, &entry_abs, &entry_dir, source, file_kind) {
      Ok(found) => found,
      Err(code) => return code,
    };
  // Parent-directory imports (`../lib.tg`): rebase the package onto
  // the common ancestor of the entry and everything it transitively
  // imports, so the temp layout below mirrors `sub/main.js` beside
  // `lib.js` and the rewritten `../lib.js` specifier resolves there.
  let abs_paths: Vec<PathBuf> = disk_files
    .iter()
    .map(|file| normalize_path(&entry_dir.join(&file.rel)))
    .collect();
  let (disk_files, file_ids, common_root) =
    rebase_to_common_ancestor(&db, &disk_files, &file_ids, &abs_paths);
  let entry_rel = mirror_rel(&entry_abs, &common_root);
  let mut order: Vec<usize> = (0 .. disk_files.len()).collect();
  order.sort_by(|a, b| disk_files[*a].rel.cmp(&disk_files[*b].rel).then(a.cmp(b)));
  let sorted_files: Vec<DiskFile> = order
    .iter()
    .map(|i| DiskFile {
      rel: disk_files[*i].rel.clone(),
      text: disk_files[*i].text.clone(),
      kind: disk_files[*i].kind,
    })
    .collect();
  let sorted_ids: Vec<togi_db::SourceFile> = order.iter().map(|i| file_ids[*i]).collect();
  let package = togi_db::Package::new(&db, String::new(), sorted_ids.clone());
  // Nothing is executed while any diagnostic exists.
  let mut sink = DiagSink::Stderr;
  if report_diagnostics(&db, package, &sorted_files, &sorted_ids, &mut sink)
    || report_effect_diagnostics(&db, package, &sorted_files, &sorted_ids, &mut sink)
    || report_extern_diagnostics(
      &db,
      package,
      &sorted_files,
      &sorted_ids,
      &common_root,
      &mut sink,
    )
  {
    return ExitCode::FAILURE;
  }
  let temp = match TempDir::new() {
    Ok(temp) => temp,
    Err(error) => {
      eprintln!("error: cannot create temporary directory: {error}");
      return ExitCode::from(2);
    },
  };
  // Node must execute the built `.js` as ESM regardless of any
  // `package.json` around the caller's working directory.
  let package_json = temp.path().join("package.json");
  if let Err(error) = write_output(&package_json, "{ \"type\": \"module\" }\n") {
    eprintln!("error: cannot write {}: {error}", package_json.display());
    return ExitCode::from(2);
  }
  if let Err(code) = link_node_modules(temp.path(), &common_root) {
    return code;
  }
  let entry_js = match emit_package_and_link(
    &db,
    package,
    &sorted_files,
    &sorted_ids,
    &entry_rel,
    temp.path(),
    false,
    &common_root,
  ) {
    Ok(entry_js) => entry_js,
    Err(code) => return code,
  };
  // Inherit stdout/stderr (and stdin) and keep the caller's working
  // directory, so relative paths in the program mean what the caller
  // wrote. The temp directory is removed when `temp` drops.
  match ProcessCommand::new("node")
    .arg(&entry_js)
    .args(args)
    .status()
  {
    Ok(status) => match status.code() {
      Some(code) if (0 ..= 255).contains(&code) =>
        ExitCode::from(u8::try_from(code).unwrap_or(u8::MAX)),
      Some(code) => {
        eprintln!("error: node exited with code {code}");
        ExitCode::FAILURE
      },
      None => {
        eprintln!("error: node was terminated by a signal");
        ExitCode::FAILURE
      },
    },
    Err(error) => {
      eprintln!("error: cannot run node: {error}");
      ExitCode::from(2)
    },
  }
}

/// [`emit_package_to_temp`], then links the relative JS FFI targets
/// into the temp tree (after emission, never through a symlink into
/// the sources) beside the emitted modules that import them.
#[allow(
  clippy::too_many_arguments,
  reason = "the emit inputs plus test mode and the source root, like emit_package_to_temp's"
)]
fn emit_package_and_link(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  entry_rel: &str,
  temp: &Path,
  test_mode: bool,
  base_dir: &Path,
) -> Result<PathBuf, ExitCode> {
  let entry_js = emit_package_to_temp(db, package, files, file_ids, entry_rel, temp, test_mode)?;
  link_relative_imports(db, files, file_ids, base_dir, temp)?;
  Ok(entry_js)
}

/// Emits every file of the package into `temp`, mirroring the
/// package-relative paths so rewritten `.js` specifiers resolve, and
/// returns the entry's `.js` path.
fn emit_package_to_temp(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  entry_rel: &str,
  temp: &Path,
  test_mode: bool,
) -> Result<PathBuf, ExitCode> {
  let mut entry_js = temp.join(Path::new(entry_rel).with_extension("js"));
  for (disk, file_id) in files.iter().zip(file_ids) {
    let rel_path = Path::new(&disk.rel);
    if rel_path
      .components()
      .any(|component| matches!(component, Component::ParentDir))
    {
      eprintln!("error: module path escapes the common root: {}", disk.rel);
      return Err(ExitCode::from(2));
    }
    let emitted = if test_mode {
      togi_codegen::emit_js_test(db, package, *file_id)
    } else {
      togi_codegen::emit_js(db, package, *file_id)
    };
    let Some(code) = emitted.code else {
      eprintln!(
        "error: internal error: emission produced no code for {}",
        disk.rel
      );
      return Err(ExitCode::from(2));
    };
    let js_path = temp.join(rel_path.with_extension("js"));
    if let Err(error) = write_output(&js_path, &code) {
      eprintln!("error: cannot write {}: {error}", js_path.display());
      return Err(ExitCode::from(2));
    }
    if disk.rel == entry_rel {
      entry_js = js_path;
    }
  }
  Ok(entry_js)
}

fn test_command(path: &Path, filter: Option<&str>) -> ExitCode {
  if path.is_dir() {
    let src = path.join("src");
    if !src.is_dir() {
      eprintln!("error: {} has no src/ directory to test", path.display());
      return ExitCode::from(2);
    }
    let files = match collect_disk_files(&src) {
      Ok(files) => files,
      Err((path, error)) => {
        eprintln!("error: cannot read {}: {error}", path.display());
        return ExitCode::from(2);
      },
    };
    if files.is_empty() {
      eprintln!("error: no .tg/.tgx files under {}", src.display());
      return ExitCode::from(2);
    }
    let db = togi_db::Database::default();
    let file_ids: Vec<togi_db::SourceFile> = files
      .iter()
      .map(|file| togi_db::SourceFile::new(&db, file.rel.clone(), file.text.clone(), file.kind))
      .collect();
    let src_abs = absolute_normalized(&src);
    let abs_paths: Vec<PathBuf> = files
      .iter()
      .map(|file| normalize_path(&src_abs.join(&file.rel)))
      .collect();
    let (files, file_ids, common_root) =
      rebase_to_common_ancestor(&db, &files, &file_ids, &abs_paths);
    run_tests(&db, &files, &file_ids, &common_root, filter)
  } else {
    let Some(file_kind) = path
      .extension()
      .and_then(|it| it.to_str())
      .and_then(FileKind::from_extension)
    else {
      eprintln!("error: {} is not a .tg or .tgx file", path.display());
      return ExitCode::from(2);
    };
    let source = match fs::read_to_string(path) {
      Ok(source) => source,
      Err(error) => {
        eprintln!("error: cannot read {}: {error}", path.display());
        return ExitCode::from(2);
      },
    };
    let entry_abs = absolute_normalized(path);
    let entry_dir = entry_abs
      .parent()
      .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
    let entry_rel = path
      .file_name()
      .and_then(|name| name.to_str())
      .unwrap_or("main.tg")
      .to_owned();
    let db = togi_db::Database::default();
    let (disk_files, file_ids) =
      match discover_single_package(&db, &entry_rel, &entry_abs, &entry_dir, source, file_kind) {
        Ok(found) => found,
        Err(code) => return code,
      };
    // Parent-directory imports: rebase onto the common ancestor (see
    // `run_file`) so the temp layout mirrors every module inside it.
    let abs_paths: Vec<PathBuf> = disk_files
      .iter()
      .map(|file| normalize_path(&entry_dir.join(&file.rel)))
      .collect();
    let (disk_files, file_ids, common_root) =
      rebase_to_common_ancestor(&db, &disk_files, &file_ids, &abs_paths);
    let mut order: Vec<usize> = (0 .. disk_files.len()).collect();
    order.sort_by(|a, b| disk_files[*a].rel.cmp(&disk_files[*b].rel).then(a.cmp(b)));
    let sorted_files: Vec<DiskFile> = order
      .iter()
      .map(|i| DiskFile {
        rel: disk_files[*i].rel.clone(),
        text: disk_files[*i].text.clone(),
        kind: disk_files[*i].kind,
      })
      .collect();
    let sorted_ids: Vec<togi_db::SourceFile> = order.iter().map(|i| file_ids[*i]).collect();
    run_tests(&db, &sorted_files, &sorted_ids, &common_root, filter)
  }
}

/// Reports `#[test]` functions whose effect row carries a custom
/// (non-native) effect: the runner supplies no handlers, so such a
/// test would crash on the missing `$h` evidence at runtime
/// (`Cannot read properties of undefined`). Returns true when any
/// test is affected.
fn report_unhandled_test_effects(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
) -> bool {
  let mut reported = false;
  for (disk, file_id) in files.iter().zip(file_ids) {
    let tree = togi_hir::module_item_tree(db, *file_id);
    for item in &tree.items {
      let togi_hir::Item::Function(item) = item else {
        continue;
      };
      if !item.is_test {
        continue;
      }
      if filter.is_some_and(|pattern| !item.name.contains(pattern)) {
        continue;
      }
      let row = togi_types::fn_effect_row(db, package, *file_id, item.id);
      let custom: Vec<String> = row
        .sorted_effects()
        .iter()
        .filter(|app| !app.is_native())
        .map(togi_types::EffectApp::display)
        .collect();
      if !custom.is_empty() {
        eprintln!(
          "error: {}: test `{}` performs unhandled effect(s) {} \
           ('togi test' supplies no handlers; handle the effect inside the test)",
          disk.rel,
          item.name,
          custom.join(", ")
        );
        reported = true;
      }
    }
  }
  reported
}

/// How many deterministic cases a property test runs (ADR-0032).
const PROPERTY_CASES: usize = 20;

/// The property-test argument shapes `togi test` generates values for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PropArgType {
  Int,
  Number,
  Bool,
  String,
  Option(Box<Self>),
  Array(Box<Self>),
  /// Anything else (custom types, `Unknown`, …): a single `undefined`
  /// argument, which fails inside the test rather than silently passing.
  Unsupported,
}

/// One generated argument value: its JavaScript expression and how it
/// reads in a counterexample report.
struct PropValue {
  js: String,
  display: String,
}

fn prop_arg_type(tree: &togi_hir::ModuleItemTree, ty: &togi_hir::Type) -> PropArgType {
  let togi_hir::Type::Reference { names, args } = ty else {
    return PropArgType::Unsupported;
  };
  if names.len() != 1 {
    return PropArgType::Unsupported;
  }
  match names[0].as_str() {
    "Int" => PropArgType::Int,
    "Number" => PropArgType::Number,
    "Bool" => PropArgType::Bool,
    "String" => PropArgType::String,
    "Option" if args.len() == 1 =>
      PropArgType::Option(Box::new(prop_arg_type(tree, tree.ty(args[0])))),
    "Array" if args.len() == 1 =>
      PropArgType::Array(Box::new(prop_arg_type(tree, tree.ty(args[0])))),
    _ => PropArgType::Unsupported,
  }
}

fn prop_value(js: impl Into<String>, display: impl Into<String>) -> PropValue {
  PropValue {
    js: js.into(),
    display: display.into(),
  }
}

/// Deterministic candidate values for one argument type: canonical
/// edge cases first, then a spread of ordinary values. `Some(v)` is
/// the JavaScript value `v` and `None` is `undefined` (the exported
/// `Option` boundary representation), so `Option<T>` candidates are
/// those of `T` plus `undefined`.
fn prop_candidates(ty: &PropArgType) -> Vec<PropValue> {
  match ty {
    PropArgType::Int => [
      "0", "1", "-1", "42", "-100", "2", "-2", "100", "-1000", "7", "-7", "123456", "-999", "3",
      "-3", "10", "-10", "999999", "5", "-5",
    ]
    .iter()
    .map(|value| prop_value(*value, *value))
    .collect(),
    PropArgType::Number => [
      "0", "1", "-1", "42", "-100", "0.5", "-0.5", "3.14", "1e10", "-1e10", "2.5", "-2.5", "100",
      "-100", "0.1", "123.456", "-999.9", "7.25", "1e-10", "999999",
    ]
    .iter()
    .map(|value| prop_value(*value, *value))
    .collect(),
    PropArgType::Bool => ["true", "false"]
      .iter()
      .map(|value| prop_value(*value, *value))
      .collect(),
    PropArgType::String => [
      "",
      "a",
      "hello",
      "Ada",
      "x",
      "hello world",
      "0",
      "true",
      "\n",
      "a b c",
      "zzzz",
      "long string for property tests",
      "A",
      "aa",
      "é",
      "  spaces  ",
      "42",
      "-1",
      "\t",
      "property",
    ]
    .iter()
    .map(|value| prop_value(json_string(value), json_string(value)))
    .collect(),
    PropArgType::Option(inner) => {
      let mut out = vec![prop_value("undefined", "None")];
      out.extend(
        prop_candidates(inner)
          .into_iter()
          .take(9)
          .map(|value| prop_value(value.js, format!("Some({})", value.display))),
      );
      out
    },
    PropArgType::Array(inner) => {
      let candidates = prop_candidates(inner);
      let at = |index: usize| {
        candidates.get(index).map_or_else(
          || prop_value("undefined", "undefined"),
          |value| prop_value(value.js.clone(), value.display.clone()),
        )
      };
      let build = |values: &[PropValue]| {
        let js = values
          .iter()
          .map(|value| value.js.as_str())
          .collect::<Vec<_>>()
          .join(", ");
        let display = values
          .iter()
          .map(|value| value.display.as_str())
          .collect::<Vec<_>>()
          .join(", ");
        prop_value(format!("[{js}]"), format!("[{display}]"))
      };
      vec![
        build(&[]),
        build(&[at(0)]),
        build(&[at(0), at(2)]),
        build(&[at(1), at(2), at(3)]),
        build(&[at(4)]),
      ]
    },
    PropArgType::Unsupported => vec![prop_value("undefined", "undefined")],
  }
}

/// One property-test case: JavaScript argument expressions plus the
/// counterexample display of the whole argument tuple.
struct PropTestCase {
  args: Vec<String>,
  display: String,
}

/// `PROPERTY_CASES` deterministic cases: case `i` takes candidate
/// `(i + 7 * param_index) mod len` of each parameter, so the edge
/// candidates lead for the first parameter and every parameter still
/// cycles through many distinct pairings.
fn prop_cases(param_types: &[PropArgType]) -> Vec<PropTestCase> {
  let candidates: Vec<Vec<PropValue>> = param_types.iter().map(prop_candidates).collect();
  (0 .. PROPERTY_CASES)
    .map(|case| {
      let mut args = Vec::with_capacity(candidates.len());
      let mut displays = Vec::with_capacity(candidates.len());
      for (index, list) in candidates.iter().enumerate() {
        let value = &list[(case + index * 7) % list.len()];
        args.push(value.js.clone());
        displays.push(value.display.clone());
      }
      PropTestCase {
        args,
        display: displays.join(", "),
      }
    })
    .collect()
}

/// A parameterized `#[test]` function (ADR-0032): its generated cases
/// and whether a `false` return is a failure.
struct PropTestMeta {
  name: String,
  returns_bool: bool,
  cases: Vec<PropTestCase>,
}

fn collect_property_tests(
  db: &togi_db::Database,
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
) -> Vec<PropTestMeta> {
  let mut metas = Vec::new();
  for file_id in file_ids {
    let tree = togi_hir::module_item_tree(db, *file_id);
    for item in &tree.items {
      let togi_hir::Item::Function(item) = item else {
        continue;
      };
      if !item.is_test || item.params.is_empty() {
        continue;
      }
      if filter.is_some_and(|pattern| !item.name.contains(pattern)) {
        continue;
      }
      let param_types: Vec<PropArgType> = item
        .params
        .iter()
        .map(|param| {
          param.ty.map_or(PropArgType::Unsupported, |id| {
            prop_arg_type(&tree, tree.ty(id))
          })
        })
        .collect();
      let returns_bool = item.return_type.is_some_and(|id| {
        matches!(
          tree.ty(id),
          togi_hir::Type::Reference { names, .. } if names.len() == 1 && names[0] == "Bool"
        )
      });
      metas.push(PropTestMeta {
        name: item.name.clone(),
        returns_bool,
        cases: prop_cases(&param_types),
      });
    }
  }
  metas
}

/// Renders the property-test metadata as the runner's `propTests`
/// JavaScript object: name -> `{bool, cases, displays}`.
fn render_prop_tests(metas: &[PropTestMeta]) -> String {
  let mut out = String::from("const propTests = {");
  for (index, meta) in metas.iter().enumerate() {
    if index > 0 {
      out.push(',');
    }
    let mut cases = String::from("[");
    for (case_index, case) in meta.cases.iter().enumerate() {
      if case_index > 0 {
        cases.push(',');
      }
      let _ = write!(cases, "[{}]", case.args.join(", "));
    }
    cases.push(']');
    let displays = meta
      .cases
      .iter()
      .map(|case| json_string(&case.display))
      .collect::<Vec<_>>()
      .join(",");
    let _ = write!(
      out,
      "{}:{{\"bool\":{},\"cases\":{cases},\"displays\":[{displays}]}}",
      json_string(&meta.name),
      meta.returns_bool,
    );
  }
  out.push_str("};\n");
  out
}

/// Compiles `files` in test mode into a temp directory and runs every
/// exported `$test_<name>` with `node` (ADR-0032): prints
/// `ok <name>` / `FAIL <name>: <error>` per test and a final
/// `<passed> passed, <failed> failed` summary. With `--filter`, only
/// tests whose name contains the pattern run (and count). Diagnostics
/// exit 1 without invoking `node`; the exit code is the runner's (0
/// when all pass, 1 when any fail).
#[allow(
  clippy::too_many_lines,
  reason = "one linear pipeline: check, emit, build the JS runner (incl. property cases), execute"
)]
fn run_tests(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  origin_dir: &Path,
  filter: Option<&str>,
) -> ExitCode {
  let package = togi_db::Package::new(db, String::new(), file_ids.to_vec());
  let mut sink = DiagSink::Stderr;
  if report_diagnostics(db, package, files, file_ids, &mut sink)
    || report_effect_diagnostics(db, package, files, file_ids, &mut sink)
    || report_extern_diagnostics(db, package, files, file_ids, origin_dir, &mut sink)
    || report_unhandled_test_effects(db, package, files, file_ids, filter)
  {
    return ExitCode::FAILURE;
  }
  let temp = match TempDir::new() {
    Ok(temp) => temp,
    Err(error) => {
      eprintln!("error: cannot create temporary directory: {error}");
      return ExitCode::from(2);
    },
  };
  let package_json = temp.path().join("package.json");
  if let Err(error) = write_output(&package_json, "{ \"type\": \"module\" }\n") {
    eprintln!("error: cannot write {}: {error}", package_json.display());
    return ExitCode::from(2);
  }
  if let Err(code) = link_node_modules(temp.path(), origin_dir) {
    return code;
  }
  // The entry argument is unused for the runner; every emitted module
  // is imported by it.
  let entry_rel = files.first().map_or("main.tg", |file| file.rel.as_str());
  if let Err(code) = emit_package_and_link(
    db,
    package,
    files,
    file_ids,
    entry_rel,
    temp.path(),
    true,
    origin_dir,
  ) {
    return code;
  }
  let mut imports = String::new();
  for disk in files {
    let js_rel = Path::new(&disk.rel).with_extension("js");
    let _ = writeln!(
      imports,
      "  await import('./{}'),",
      js_rel.to_string_lossy().replace('\\', "/")
    );
  }
  let filter_js = filter.map_or_else(|| "null".to_owned(), json_string);
  let prop_js = render_prop_tests(&collect_property_tests(db, file_ids, filter));
  let runner = format!(
    "{prop_js}const filter = {filter_js};\n\
     const modules = [\n{imports}];\n\
     let passed = 0;\n\
     let failed = 0;\n\
     for (const mod of modules) {{\n\
       for (const [name, fn] of Object.entries(mod)) {{\n\
         if (!name.startsWith('$test_') || typeof fn !== 'function') {{\n\
           continue;\n\
         }}\n\
         const testName = name.slice('$test_'.length);\n\
         if (filter !== null && !testName.includes(filter)) {{\n\
           continue;\n\
         }}\n\
         const meta = Object.prototype.hasOwnProperty.call(propTests, testName) ? propTests[testName] : null;\n\
         if (meta !== null) {{\n\
           let caseFailed = false;\n\
           for (let i = 0; i < meta.cases.length; i += 1) {{\n\
             try {{\n\
               const result = await fn(...meta.cases[i]);\n\
               if (meta.bool && result === false) {{\n\
                 failed += 1;\n\
                 caseFailed = true;\n\
                 console.log(`FAIL ${{testName}} (counterexample: ${{meta.displays[i]}})`);\n\
                 break;\n\
               }}\n\
             }} catch (error) {{\n\
               failed += 1;\n\
               caseFailed = true;\n\
               const message = error && error.message ? error.message : String(error);\n\
               console.log(`FAIL ${{testName}} (counterexample: ${{meta.displays[i]}}): ${{message}}`);\n\
               break;\n\
             }}\n\
           }}\n\
           if (!caseFailed) {{\n\
             console.log(`ok ${{testName}} (${{meta.cases.length}} cases)`);\n\
             passed += 1;\n\
           }}\n\
           continue;\n\
         }}\n\
         try {{\n\
           await fn();\n\
           console.log(`ok ${{testName}}`);\n\
           passed += 1;\n\
         }} catch (error) {{\n\
           failed += 1;\n\
           const message = error && error.message ? error.message : String(error);\n\
           console.log(`FAIL ${{testName}}: ${{message}}`);\n\
         }}\n\
       }}\n\
     }}\n\
     console.log(`${{passed}} passed, ${{failed}} failed`);\n\
     process.exit(failed === 0 ? 0 : 1);\n"
  );
  let runner_path = temp.path().join("run-tests.mjs");
  if let Err(error) = write_output(&runner_path, &runner) {
    eprintln!("error: cannot write {}: {error}", runner_path.display());
    return ExitCode::from(2);
  }
  match ProcessCommand::new("node").arg(&runner_path).status() {
    Ok(status) => match status.code() {
      Some(code) if (0 ..= 255).contains(&code) =>
        ExitCode::from(u8::try_from(code).unwrap_or(u8::MAX)),
      Some(code) => {
        eprintln!("error: node exited with code {code}");
        ExitCode::FAILURE
      },
      None => {
        eprintln!("error: node was terminated by a signal");
        ExitCode::FAILURE
      },
    },
    Err(error) => {
      eprintln!("error: cannot run node: {error}");
      ExitCode::from(2)
    },
  }
}

/// Assembles the package `verify` checks: `src/` of a directory, or a
/// single file plus the relative modules it imports. `None` (after an
/// `error:` line on stderr) is exit 2 at the caller.
#[allow(
  clippy::type_complexity,
  reason = "the assembled package: db handle, package, disk files and their ids"
)]
fn verify_package_inputs(
  path: &Path,
) -> Option<(
  togi_db::Database,
  togi_db::Package,
  Vec<DiskFile>,
  Vec<togi_db::SourceFile>,
)> {
  if path.is_dir() {
    let src = path.join("src");
    if !src.is_dir() {
      eprintln!("error: {} has no src/ directory to verify", path.display());
      return None;
    }
    let files = match collect_disk_files(&src) {
      Ok(files) => files,
      Err((path, error)) => {
        eprintln!("error: cannot read {}: {error}", path.display());
        return None;
      },
    };
    if files.is_empty() {
      eprintln!("error: no .tg/.tgx files under {}", src.display());
      return None;
    }
    let db = togi_db::Database::default();
    let file_ids: Vec<togi_db::SourceFile> = files
      .iter()
      .map(|file| togi_db::SourceFile::new(&db, file.rel.clone(), file.text.clone(), file.kind))
      .collect();
    let package = togi_db::Package::new(&db, String::new(), file_ids.clone());
    Some((db, package, files, file_ids))
  } else {
    let Some(file_kind) = path
      .extension()
      .and_then(|ext| ext.to_str())
      .and_then(FileKind::from_extension)
    else {
      eprintln!("error: {} is not a .tg or .tgx file", path.display());
      return None;
    };
    let source = match fs::read_to_string(path) {
      Ok(source) => source,
      Err(error) => {
        eprintln!("error: cannot read {}: {error}", path.display());
        return None;
      },
    };
    let entry_abs = absolute_normalized(path);
    let entry_dir = entry_abs
      .parent()
      .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
    let entry_rel = path
      .file_name()
      .and_then(|name| name.to_str())
      .unwrap_or("main.tg")
      .to_owned();
    let db = togi_db::Database::default();
    let (disk_files, file_ids) =
      match discover_single_package(&db, &entry_rel, &entry_abs, &entry_dir, source, file_kind) {
        Ok(found) => found,
        Err(code) => {
          let _ = code;
          return None;
        },
      };
    let mut order: Vec<usize> = (0 .. disk_files.len()).collect();
    order.sort_by(|a, b| disk_files[*a].rel.cmp(&disk_files[*b].rel).then(a.cmp(b)));
    let sorted_files: Vec<DiskFile> = order
      .iter()
      .map(|i| DiskFile {
        rel: disk_files[*i].rel.clone(),
        text: disk_files[*i].text.clone(),
        kind: disk_files[*i].kind,
      })
      .collect();
    let sorted_ids: Vec<togi_db::SourceFile> = order.iter().map(|i| file_ids[*i]).collect();
    let package = togi_db::Package::new(&db, String::new(), sorted_ids.clone());
    Some((db, package, sorted_files, sorted_ids))
  }
}

fn render_diagnostics_json_items(diagnostics: &[togi_verify::VerificationDiagnostic]) -> String {
  let mut out = String::from("[");
  for (index, diagnostic) in diagnostics.iter().enumerate() {
    if index > 0 {
      out.push(',');
    }
    let _ = write!(
      out,
      "{{\"file\":{},\"code\":{},\"severity\":{},\"message\":{},\"range\":{{\"start\":{},\"end\":{}}}}}",
      json_string(&diagnostic.file),
      json_string(&diagnostic.code),
      json_string(&diagnostic.severity),
      json_string(&diagnostic.message),
      diagnostic.start,
      diagnostic.end,
    );
  }
  out.push(']');
  out
}

fn render_receipt_json(receipt: &togi_verify::VerificationReceipt) -> String {
  let mut obligations = String::from("[");
  for (index, obligation) in receipt.obligations.iter().enumerate() {
    if index > 0 {
      obligations.push(',');
    }
    let name = obligation
      .name
      .as_ref()
      .map_or_else(|| "null".to_owned(), |name| json_string(name));
    let counterexample = obligation
      .counterexample
      .as_ref()
      .map_or_else(|| "null".to_owned(), |model| json_string(model));
    let solver_status = obligation
      .solver_status
      .as_ref()
      .map_or_else(|| "null".to_owned(), |status| json_string(status));
    let unsupported = obligation
      .unsupported_reason
      .as_ref()
      .map_or_else(|| "null".to_owned(), |reason| json_string(reason));
    let _ = write!(
      obligations,
      "{{\"file\":{},\"function\":{},\"kind\":{},\"name\":{name},\"status\":{},\"counterexample\":{counterexample},\"solver_status\":{solver_status},\"unsupported_reason\":{unsupported}}}",
      json_string(&obligation.file),
      json_string(&obligation.function),
      json_string(&obligation.kind),
      json_string(&obligation.status),
    );
  }
  obligations.push(']');
  let mut axioms = String::from("[");
  for (index, axiom) in receipt.axioms.iter().enumerate() {
    if index > 0 {
      axioms.push(',');
    }
    let _ = write!(
      axioms,
      "{{\"file\":{},\"function\":{},\"callee\":{},\"reason\":{}}}",
      json_string(&axiom.file),
      json_string(&axiom.function),
      json_string(&axiom.callee),
      json_string(&axiom.reason),
    );
  }
  axioms.push(']');
  let mut open_goals = String::from("[");
  for (index, goal) in receipt.open_goals.iter().enumerate() {
    if index > 0 {
      open_goals.push(',');
    }
    let hypotheses: Vec<String> = goal
      .hypotheses
      .iter()
      .map(|hypothesis| json_string(hypothesis))
      .collect();
    let _ = write!(
      open_goals,
      "{{\"file\":{},\"function\":{},\"goal_name\":{},\"hypotheses\":[{}],\"target\":{},\"lean_skeleton\":{}}}",
      json_string(&goal.file),
      json_string(&goal.function),
      json_string(&goal.goal_name),
      hypotheses.join(","),
      json_string(&goal.target),
      json_string(&goal.lean_skeleton),
    );
  }
  open_goals.push(']');
  let diagnostics = render_diagnostics_json_items(&receipt.diagnostics);
  let spec_slop = render_diagnostics_json_items(&receipt.spec_slop);
  format!(
    "{{\"obligations\":{obligations},\"proven\":{},\"counterexamples\":{},\"runtime_guarded\":{},\"errors\":{},\"summary\":{{\"obligations\":{},\"proven\":{},\"counterexamples\":{},\"runtime_guarded\":{},\"errors\":{},\"diagnostics\":{}}},\"diagnostics\":{diagnostics},\"axioms\":{axioms},\"open_goals\":{open_goals},\"spec_slop\":{spec_slop}}}",
    receipt.proven,
    receipt.counterexamples,
    receipt.runtime_guarded,
    receipt.errors,
    receipt.obligation_count(),
    receipt.proven,
    receipt.counterexamples,
    receipt.runtime_guarded,
    receipt.errors,
    receipt.diagnostic_count(),
  )
}

/// Writes the `--emit-smt` files for `receipt` into `dir`.
fn emit_smt_files(receipt: &togi_verify::VerificationReceipt, dir: &Path) -> Result<(), ExitCode> {
  if let Err(error) = fs::create_dir_all(dir) {
    eprintln!("error: cannot create {}: {error}", dir.display());
    return Err(ExitCode::from(2));
  }
  for function in &receipt.functions {
    for obligation in togi_verify::smt::emit_obligations(function) {
      let filename = togi_verify::smt::obligation_filename(
        &function.file,
        &function.function,
        &obligation.kind,
        obligation.name.as_deref(),
        obligation.index,
      );
      let path = dir.join(filename);
      if let Err(error) = write_output(&path, &obligation.content) {
        eprintln!("error: cannot write {}: {error}", path.display());
        return Err(ExitCode::from(2));
      }
    }
  }
  Ok(())
}

/// Writes the `--emit-lean` files (`<file>.lean` plus `axioms.json`)
/// for `receipt` into `dir`.
fn emit_lean_files(receipt: &togi_verify::VerificationReceipt, dir: &Path) -> Result<(), ExitCode> {
  if let Err(error) = fs::create_dir_all(dir) {
    eprintln!("error: cannot create {}: {error}", dir.display());
    return Err(ExitCode::from(2));
  }
  let mut files: Vec<String> = Vec::new();
  for function in &receipt.functions {
    if !files.contains(&function.file) {
      files.push(function.file.clone());
    }
  }
  for file in &files {
    let lean_path = {
      let rel = Path::new(file);
      let stem = rel.with_extension("lean");
      dir.join(stem)
    };
    let content = togi_verify::lean::emit_lean_for_file(receipt, &receipt.functions, file);
    if let Err(error) = write_output(&lean_path, &content) {
      eprintln!("error: cannot write {}: {error}", lean_path.display());
      return Err(ExitCode::from(2));
    }
  }
  let axioms_path = dir.join("axioms.json");
  if let Err(error) = write_output(
    &axioms_path,
    &togi_verify::lean::axioms_json(&receipt.axioms),
  ) {
    eprintln!("error: cannot write {}: {error}", axioms_path.display());
    return Err(ExitCode::from(2));
  }
  Ok(())
}

fn verify_command(
  path: &Path,
  only: Option<&str>,
  json: bool,
  strict: bool,
  emit_smt: Option<&Path>,
  emit_lean: Option<&Path>,
) -> ExitCode {
  let Some((db, package, _files, _file_ids)) = verify_package_inputs(path) else {
    return ExitCode::from(2);
  };
  let receipt = togi_verify::verify_package(&db, package, only);
  if let Some(dir) = emit_smt
    && let Err(code) = emit_smt_files(&receipt, dir)
  {
    return code;
  }
  if let Some(dir) = emit_lean
    && let Err(code) = emit_lean_files(&receipt, dir)
  {
    return code;
  }
  if json {
    println!("{}", render_receipt_json(&receipt));
  } else {
    println!("verification receipt");
    println!(
      "  contract obligations: {} ({} runtime-guarded, {} proven, {} counterexample, {} errors)",
      receipt.obligation_count(),
      receipt.runtime_guarded,
      receipt.proven,
      receipt.counterexamples,
      receipt.errors,
    );
    println!(
      "  verified: {} proven, {} runtime-guarded contract(s)",
      receipt.proven, receipt.runtime_guarded
    );
    println!("  diagnostics: {}", receipt.diagnostic_count());
    if !receipt.axioms.is_empty() {
      println!("  axioms: {}", receipt.axioms.len());
      for axiom in &receipt.axioms {
        println!(
          "  axiom {}: {} ({})",
          axiom.function, axiom.callee, axiom.reason
        );
      }
    }
    for obligation in &receipt.obligations {
      let name = obligation
        .name
        .as_ref()
        .map_or_else(String::new, |name| format!(" ({name})"));
      println!(
        "  {}: {} {}{} [{}]",
        obligation.file, obligation.function, obligation.kind, name, obligation.status,
      );
      if let Some(model) = &obligation.counterexample {
        println!(
          "  counterexample for {} {}{}: {}",
          obligation.function, obligation.kind, name, model
        );
      }
    }
    for diagnostic in &receipt.spec_slop {
      println!(
        "  spec-slop {}: {} ({})",
        diagnostic.file, diagnostic.message, diagnostic.code
      );
    }
    if !receipt.open_goals.is_empty() {
      println!("  open goals:");
      for goal in &receipt.open_goals {
        println!("  open goal {}:", goal.goal_name);
        println!("{}", goal.lean_skeleton);
      }
    }
    for diagnostic in &receipt.diagnostics {
      println!(
        "  {} {}: {} ({})",
        diagnostic.severity, diagnostic.file, diagnostic.message, diagnostic.code,
      );
    }
  }
  let has_error_diagnostic = receipt
    .diagnostics
    .iter()
    .any(|diagnostic| diagnostic.severity == "error");
  if strict {
    if receipt.is_strictly_proven() && !has_error_diagnostic {
      ExitCode::SUCCESS
    } else {
      ExitCode::FAILURE
    }
  } else if receipt.diagnostics.is_empty() && receipt.errors == 0 {
    ExitCode::SUCCESS
  } else {
    ExitCode::FAILURE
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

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
  /// test fails or any compile diagnostic exists.
  Test {
    /// The `.tg`/`.tgx` file, or the package directory, to test.
    path: PathBuf,
  },
}

fn main() -> ExitCode {
  match Cli::parse().command {
    Command::Parse { file } => parse_file(&file),
    Command::Build { path, out_dir } => build(&path, out_dir.as_deref()),
    Command::Check { path, types } => check(&path, types),
    Command::Run { file, args } => run_file(&file, &args),
    Command::Test { path } => test_command(&path),
  }
}

fn build(path: &Path, out_dir: Option<&Path>) -> ExitCode {
  if path.is_dir() {
    build_package_dir(path, out_dir)
  } else {
    build_single_file(path, out_dir)
  }
}

fn check(path: &Path, types: bool) -> ExitCode {
  if path.is_dir() {
    check_package_dir(path, types)
  } else {
    check_single_file(path, types)
  }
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

fn check_package_dir(dir: &Path, types: bool) -> ExitCode {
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
  let mut any = report_diagnostics(&db, package, &files, &file_ids);
  if !any {
    any = report_extern_diagnostics(&db, package, &files, &file_ids, dir);
  }
  if types {
    print_types(&db, package, &files, &file_ids);
  }
  if any {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}

fn check_single_file(file: &Path, types: bool) -> ExitCode {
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
  let mut any = report_diagnostics(&db, package, &sorted_files, &sorted_ids);
  if !any {
    any = report_extern_diagnostics(&db, package, &sorted_files, &sorted_ids, &entry_dir);
  }
  if types {
    print_types(&db, package, &sorted_files, &sorted_ids);
  }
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

/// Prints every diagnostic of every file (in path order) to stderr and
/// reports whether any error existed (warnings print but do not fail).
fn report_diagnostics(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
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
      eprint!("{}", diagnostic.render(&disk.rel, &disk.text));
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
) -> bool {
  let mut any = false;
  for (disk, file) in files.iter().zip(file_ids) {
    let diagnostics = togi_codegen::effect_codegen_diagnostics(db, package, *file);
    any |= !diagnostics.is_empty();
    for diagnostic in &diagnostics {
      eprint!("{}", diagnostic.render(&disk.rel, &disk.text));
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
) -> bool {
  let mut any = false;
  for (disk, file) in files.iter().zip(file_ids) {
    let diagnostics = togi_dts::check_module_externs(db, package, *file, project_root);
    any |= !diagnostics.is_empty();
    for diagnostic in &diagnostics {
      eprint!("{}", diagnostic.render(&disk.rel, &disk.text));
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

fn build_package_dir(dir: &Path, out_dir: Option<&Path>) -> ExitCode {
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
  if report_diagnostics(&db, package, &files, &file_ids)
    || report_effect_diagnostics(&db, package, &files, &file_ids)
    || report_extern_diagnostics(&db, package, &files, &file_ids, dir)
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

fn build_single_file(file: &Path, out_dir: Option<&Path>) -> ExitCode {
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
  if report_diagnostics(&db, package, &sorted_files, &sorted_ids)
    || report_effect_diagnostics(&db, package, &sorted_files, &sorted_ids)
    || report_extern_diagnostics(&db, package, &sorted_files, &sorted_ids, &entry_dir)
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
/// package-relative paths are rooted at (the entry file's directory
/// for a single-file package, `src/` for a package directory).
/// Relative togi imports are skipped (they are emitted); a target
/// that escapes the temp directory is an error (exit 2), like a togi
/// module escaping the entry directory; a missing target is left
/// alone (module resolution reports it).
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
          "error: import path escapes the entry directory: {specifier} (in {})",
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
  if report_diagnostics(&db, package, &sorted_files, &sorted_ids)
    || report_effect_diagnostics(&db, package, &sorted_files, &sorted_ids)
    || report_extern_diagnostics(&db, package, &sorted_files, &sorted_ids, &entry_dir)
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
  if let Err(code) = link_node_modules(temp.path(), &entry_dir) {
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
    &entry_dir,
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
      eprintln!(
        "error: module path escapes the entry directory: {}",
        disk.rel
      );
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

fn test_command(path: &Path) -> ExitCode {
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
    run_tests(&db, &files, &file_ids, &absolute_normalized(&src))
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
    run_tests(&db, &sorted_files, &sorted_ids, &entry_dir)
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

/// Compiles `files` in test mode into a temp directory and runs every
/// exported `$test_<name>` with `node` (ADR-0032): prints
/// `ok <name>` / `FAIL <name>: <error>` per test and a final
/// `<passed> passed, <failed> failed` summary. Diagnostics exit 1
/// without invoking `node`; the exit code is the runner's (0 when all
/// pass, 1 when any fail).
fn run_tests(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  origin_dir: &Path,
) -> ExitCode {
  let package = togi_db::Package::new(db, String::new(), file_ids.to_vec());
  if report_diagnostics(db, package, files, file_ids)
    || report_effect_diagnostics(db, package, files, file_ids)
    || report_extern_diagnostics(db, package, files, file_ids, origin_dir)
    || report_unhandled_test_effects(db, package, files, file_ids)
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
  let runner = format!(
    "const modules = [\n{imports}];\n\
     let passed = 0;\n\
     let failed = 0;\n\
     for (const mod of modules) {{\n\
       for (const [name, fn] of Object.entries(mod)) {{\n\
         if (!name.startsWith('$test_') || typeof fn !== 'function') {{\n\
           continue;\n\
         }}\n\
         const testName = name.slice('$test_'.length);\n\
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

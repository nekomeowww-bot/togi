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

use std::{
  collections::BTreeSet,
  fs,
  io::{Read as _, Write as _},
  path::{Path, PathBuf},
  process::ExitCode,
};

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
    Some("fmt") => fmt(&args[1 ..]),
    Some("lint") => lint(&args[1 ..]),
    Some("migrate") => migrate(&args[1 ..]),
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

#[allow(
  clippy::too_many_lines,
  reason = "one pass: flags, stdin, walk, format"
)]
fn fmt(args: &[String]) -> ExitCode {
  let mut check = false;
  let mut stdin = false;
  let mut ext: Option<String> = None;
  let mut paths: Vec<PathBuf> = Vec::new();
  let mut iter = args.iter();
  while let Some(arg) = iter.next() {
    match arg.as_str() {
      "--check" => check = true,
      "--stdin" => stdin = true,
      "--ext" => {
        let Some(value) = iter.next() else {
          eprintln!("error: --ext needs a value (tg or tgx)");
          return ExitCode::from(2);
        };
        ext = Some(value.clone());
      },
      "-h" | "--help" => {
        println!("usage: sumu fmt [--check] [--stdin [--ext tg|tgx]] <file-or-dir>...");
        return ExitCode::SUCCESS;
      },
      other if other.starts_with("--ext=") => {
        ext = Some(other["--ext=".len() ..].to_owned());
      },
      other if other.starts_with('-') => {
        eprintln!(
          "error: unknown flag '{other}'\nusage: sumu fmt [--check] [--stdin [--ext tg|tgx]] \
           <file-or-dir>..."
        );
        return ExitCode::from(2);
      },
      other => paths.push(PathBuf::from(other)),
    }
  }
  let kind = match ext.as_deref() {
    None | Some("tg") => sumu_fmt::FileKind::Tg,
    Some("tgx") => sumu_fmt::FileKind::Tgx,
    Some(other) => {
      eprintln!("error: unknown extension '{other}' (expected tg or tgx)");
      return ExitCode::from(2);
    },
  };
  if stdin {
    if !paths.is_empty() {
      eprintln!("error: --stdin cannot be combined with file arguments");
      return ExitCode::from(2);
    }
    let mut source = String::new();
    if let Err(error) = std::io::stdin().read_to_string(&mut source) {
      eprintln!("error: cannot read stdin: {error}");
      return ExitCode::from(2);
    }
    let (code, output) = fmt_stdin_source(&source, kind, check);
    if let Some(output) = output {
      print!("{output}");
      let _ = std::io::stdout().flush();
    }
    return code;
  }
  if ext.is_some() {
    eprintln!("error: --ext is only valid with --stdin");
    return ExitCode::from(2);
  }
  if paths.is_empty() {
    eprintln!(
      "error: no files given\nusage: sumu fmt [--check] [--stdin [--ext tg|tgx]] <file-or-dir>..."
    );
    return ExitCode::from(2);
  }

  // Collect the files to format (deduplicated, in argument order).
  let mut files: Vec<PathBuf> = Vec::new();
  let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
  let mut io_error = false;
  for path in &paths {
    if path.is_dir() {
      match collect_dir(path) {
        Ok(found) =>
          for file in found {
            if seen.insert(dedupe_key(&file)) {
              files.push(file);
            }
          },
        Err(error) => {
          eprintln!("error: cannot read {}: {error}", path.display());
          io_error = true;
        },
      }
    } else if path.is_file() {
      if file_kind_for(path).is_none() {
        eprintln!("error: {} is not a .tg or .tgx file", path.display());
        return ExitCode::from(2);
      }
      if seen.insert(dedupe_key(path)) {
        files.push(path.clone());
      }
    } else {
      eprintln!("error: {} does not exist", path.display());
      io_error = true;
    }
  }
  if files.is_empty() {
    eprintln!("error: no .tg or .tgx files found");
    return ExitCode::from(2);
  }

  let mut failed = false;
  let mut differs = false;
  for file in &files {
    let source = match fs::read_to_string(file) {
      Ok(source) => source,
      Err(error) => {
        eprintln!("error: cannot read {}: {error}", file.display());
        io_error = true;
        continue;
      },
    };
    let Some(kind) = file_kind_for(file) else {
      eprintln!("error: {} is not a .tg or .tgx file", file.display());
      io_error = true;
      continue;
    };
    let formatted = match sumu_fmt::format_source(&source, kind) {
      Ok(formatted) => formatted,
      Err(error) => {
        for message in &error.messages {
          eprintln!("{}: {message}", file.display());
        }
        failed = true;
        continue;
      },
    };
    if formatted == source {
      continue;
    }
    if check {
      eprintln!("error: {} is not formatted", file.display());
      differs = true;
    } else if let Err(error) = fs::write(file, &formatted) {
      eprintln!("error: cannot write {}: {error}", file.display());
      io_error = true;
    }
  }

  if io_error {
    ExitCode::from(2)
  } else if failed || differs {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}

/// Pure core of `sumu fmt --stdin`: formats `source`, returning the
/// exit code and, outside `--check`, the formatted output to print.
fn fmt_stdin_source(
  source: &str,
  kind: sumu_fmt::FileKind,
  check: bool,
) -> (ExitCode, Option<String>) {
  match sumu_fmt::format_source(source, kind) {
    Ok(formatted) =>
      if check {
        (
          if formatted == source {
            ExitCode::SUCCESS
          } else {
            ExitCode::FAILURE
          },
          None,
        )
      } else {
        (ExitCode::SUCCESS, Some(formatted))
      },
    Err(error) => {
      for message in &error.messages {
        eprintln!("{message}");
      }
      (ExitCode::FAILURE, None)
    },
  }
}

/// Collects `.tg`/`.tgx` files from file/dir arguments (deduplicated,
/// in argument order), reporting problems on stderr. `Err(())` means
/// an I/O error was already reported (exit 2).
fn collect_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, ()> {
  let mut files: Vec<PathBuf> = Vec::new();
  let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
  let mut io_error = false;
  for path in paths {
    if path.is_dir() {
      match collect_dir(path) {
        Ok(found) =>
          for file in found {
            if seen.insert(dedupe_key(&file)) {
              files.push(file);
            }
          },
        Err(error) => {
          eprintln!("error: cannot read {}: {error}", path.display());
          io_error = true;
        },
      }
    } else if path.is_file() {
      if file_kind_for(path).is_none() {
        eprintln!("error: {} is not a .tg or .tgx file", path.display());
        return Err(());
      }
      if seen.insert(dedupe_key(path)) {
        files.push(path.clone());
      }
    } else {
      eprintln!("error: {} does not exist", path.display());
      io_error = true;
    }
  }
  if io_error { Err(()) } else { Ok(files) }
}

fn print_migrate_help() {
  println!(
    "usage: sumu migrate [--list] [--check] [--from <old> --to <new>] <name> <file-or-dir>..."
  );
  println!("\nbuilt-in migrations:");
  for migration in sumu_migrate::available_migrations() {
    println!("  {}  {}", migration.name, migration.description);
  }
  println!("  rename  alias for rename-ident");
}

#[allow(
  clippy::too_many_lines,
  reason = "one pass: flags, walk, migrate, report"
)]
fn migrate(args: &[String]) -> ExitCode {
  let mut check = false;
  let mut list = false;
  let mut from: Option<String> = None;
  let mut to: Option<String> = None;
  let mut positional: Vec<String> = Vec::new();
  let mut iter = args.iter();
  while let Some(arg) = iter.next() {
    match arg.as_str() {
      "--check" => check = true,
      "--list" => list = true,
      "-h" | "--help" => {
        print_migrate_help();
        return ExitCode::SUCCESS;
      },
      "--from" => {
        let Some(value) = iter.next() else {
          eprintln!("error: --from needs a value");
          return ExitCode::from(2);
        };
        from = Some(value.clone());
      },
      "--to" => {
        let Some(value) = iter.next() else {
          eprintln!("error: --to needs a value");
          return ExitCode::from(2);
        };
        to = Some(value.clone());
      },
      other if other.starts_with("--from=") => {
        from = Some(other["--from=".len() ..].to_owned());
      },
      other if other.starts_with("--to=") => {
        to = Some(other["--to=".len() ..].to_owned());
      },
      other if other.starts_with('-') => {
        eprintln!("error: unknown flag '{other}'\nusage: sumu migrate <name> <file-or-dir>...");
        return ExitCode::from(2);
      },
      other => positional.push(other.to_owned()),
    }
  }
  if list {
    for migration in sumu_migrate::available_migrations() {
      println!("{}  {}", migration.name, migration.description);
    }
    println!("rename  alias for rename-ident");
    return ExitCode::SUCCESS;
  }
  let Some(name) = positional.first() else {
    eprintln!("error: no migration given\nusage: sumu migrate <name> <file-or-dir>...");
    return ExitCode::from(2);
  };
  let canonical = if name == "rename" {
    "rename-ident"
  } else {
    name.as_str()
  };
  if sumu_migrate::migration_by_name(canonical).is_none() {
    eprintln!("error: unknown migration '{name}' (run `sumu migrate --list`)");
    return ExitCode::from(2);
  }
  if canonical == "rename-ident" && (from.is_none() || to.is_none()) {
    eprintln!("error: rename-ident needs --from <old> --to <new>");
    return ExitCode::from(2);
  }
  let paths: Vec<PathBuf> = positional[1 ..].iter().map(PathBuf::from).collect();
  if paths.is_empty() {
    eprintln!("error: no files given\nusage: sumu migrate <name> <file-or-dir>...");
    return ExitCode::from(2);
  }
  let Ok(files) = collect_files(&paths) else {
    return ExitCode::from(2);
  };
  if files.is_empty() {
    eprintln!("error: no .tg or .tgx files found");
    return ExitCode::from(2);
  }
  let options = sumu_migrate::MigrationOptions { from, to };
  let mut io_error = false;
  let mut differs = false;
  for file in &files {
    let source = match fs::read_to_string(file) {
      Ok(source) => source,
      Err(error) => {
        eprintln!("error: cannot read {}: {error}", file.display());
        io_error = true;
        continue;
      },
    };
    let Some(kind) = file_kind_for(file) else {
      eprintln!("error: {} is not a .tg or .tgx file", file.display());
      io_error = true;
      continue;
    };
    let Some(result) =
      sumu_migrate::apply_migration_with_options(canonical, &source, kind, &options)
    else {
      eprintln!("error: unknown migration '{name}'");
      return ExitCode::from(2);
    };
    if !result.changed {
      continue;
    }
    if check {
      eprintln!(
        "error: {} needs migration '{}' ({} edit(s))",
        file.display(),
        canonical,
        result.edits
      );
      differs = true;
    } else if let Err(error) = fs::write(file, &result.output) {
      eprintln!("error: cannot write {}: {error}", file.display());
      io_error = true;
    } else {
      println!(
        "{}: migrated ({canonical}, {} edit(s))",
        file.display(),
        result.edits
      );
    }
  }
  if io_error {
    ExitCode::from(2)
  } else if differs {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}

struct LintFinding {
  file: String,
  code: String,
  severity: sumu_lint::Severity,
  message: String,
  start: u32,
  end: u32,
  hint: Option<String>,
}

#[allow(clippy::too_many_lines, reason = "one pass: flags, walk, lint, render")]
fn lint(args: &[String]) -> ExitCode {
  let mut json = false;
  let mut deny_warnings = false;
  let mut paths: Vec<PathBuf> = Vec::new();
  for arg in args {
    match arg.as_str() {
      "--json" => json = true,
      "--deny-warnings" => deny_warnings = true,
      "-h" | "--help" => {
        println!("usage: sumu lint [--json] [--deny-warnings] <file-or-dir>...");
        return ExitCode::SUCCESS;
      },
      other if other.starts_with('-') => {
        eprintln!(
          "error: unknown flag '{other}'\nusage: sumu lint [--json] [--deny-warnings] <file-or-dir>..."
        );
        return ExitCode::from(2);
      },
      other => paths.push(PathBuf::from(other)),
    }
  }
  if paths.is_empty() {
    eprintln!(
      "error: no files given\nusage: sumu lint [--json] [--deny-warnings] <file-or-dir>..."
    );
    return ExitCode::from(2);
  }

  let mut files: Vec<PathBuf> = Vec::new();
  let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
  let mut io_error = false;
  for path in &paths {
    if path.is_dir() {
      match collect_dir(path) {
        Ok(found) =>
          for file in found {
            if seen.insert(dedupe_key(&file)) {
              files.push(file);
            }
          },
        Err(error) => {
          eprintln!("error: cannot read {}: {error}", path.display());
          io_error = true;
        },
      }
    } else if path.is_file() {
      if file_kind_for(path).is_none() {
        eprintln!("error: {} is not a .tg or .tgx file", path.display());
        return ExitCode::from(2);
      }
      if seen.insert(dedupe_key(path)) {
        files.push(path.clone());
      }
    } else {
      eprintln!("error: {} does not exist", path.display());
      io_error = true;
    }
  }
  if files.is_empty() {
    eprintln!("error: no .tg or .tgx files found");
    return ExitCode::from(2);
  }

  let mut findings: Vec<LintFinding> = Vec::new();
  let mut sources: Vec<String> = Vec::new();
  let db = togi_db::Database::default();
  let common = package_root_for(&common_parent(&files));
  let mut file_ids: Vec<togi_db::SourceFile> = Vec::new();
  let mut read_ok: Vec<bool> = Vec::new();
  for file in &files {
    let (source, ok) = match fs::read_to_string(file) {
      Ok(source) => (source, true),
      Err(error) => {
        eprintln!("error: cannot read {}: {error}", file.display());
        (String::new(), false)
      },
    };
    read_ok.push(ok);
    sources.push(source.clone());
    let rel = relative_path(&common, file);
    let kind = file_kind_for(file).unwrap_or(sumu_fmt::FileKind::Tg);
    file_ids.push(togi_db::SourceFile::new(&db, rel, source, kind));
  }
  if read_ok.contains(&false) {
    io_error = true;
  }
  let package = togi_db::Package::new(&db, common.to_string_lossy().into_owned(), file_ids.clone());
  for (index, file) in files.iter().enumerate() {
    if !read_ok[index] {
      continue;
    }
    let file_id = file_ids[index];
    let display = file.display().to_string();
    for diagnostic in togi_db::parse(&db, file_id).diagnostics() {
      findings.push(LintFinding {
        file: display.clone(),
        code: diagnostic.code().to_owned(),
        severity: sumu_lint::Severity::Error,
        message: diagnostic.message().to_owned(),
        start: diagnostic
          .range()
          .map_or(0, |range| u32::from(range.start())),
        end: diagnostic.range().map_or(0, |range| u32::from(range.end())),
        hint: None,
      });
    }
    let config = sumu_lint::LintConfig {
      architecture_rules: sumu_lint::architecture_rules_for_path(file),
    };
    for diagnostic in sumu_lint::lint_file(&db, package, file_id, &config) {
      findings.push(LintFinding {
        file: display.clone(),
        code: diagnostic.code().to_owned(),
        severity: diagnostic.severity,
        message: diagnostic.message.clone(),
        start: u32::from(diagnostic.range.start()),
        end: u32::from(diagnostic.range.end()),
        hint: diagnostic.hint.clone(),
      });
    }
  }

  if json {
    println!("{}", render_json(&findings, &files, &sources));
  } else {
    for finding in &findings {
      let source = sources
        .iter()
        .zip(&files)
        .find(|(_, path)| path.display().to_string() == finding.file)
        .map_or("", |(text, _)| text.as_str());
      let (line, column) = line_column(source, finding.start);
      println!(
        "{}:{line}:{column}: {} {}: {}",
        finding.file, finding.severity, finding.code, finding.message
      );
      if let Some(hint) = &finding.hint {
        println!("  hint: {hint}");
      }
    }
  }

  let has_error = findings
    .iter()
    .any(|finding| finding.severity == sumu_lint::Severity::Error);
  let has_warning = findings
    .iter()
    .any(|finding| finding.severity == sumu_lint::Severity::Warning);
  if io_error {
    ExitCode::from(2)
  } else if has_error || (deny_warnings && has_warning) {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}

fn common_parent(files: &[PathBuf]) -> PathBuf {
  let mut common: Vec<std::path::Component<'_>> = files
    .first()
    .and_then(|file| file.parent())
    .map_or_else(Vec::new, |parent| parent.components().collect());
  for file in &files[1 ..] {
    let parent: Vec<std::path::Component<'_>> = file
      .parent()
      .map_or_else(Vec::new, |parent| parent.components().collect());
    let keep = common
      .iter()
      .zip(&parent)
      .take_while(|(a, b)| a == b)
      .count();
    common.truncate(keep);
  }
  common.iter().collect()
}

/// The nearest ancestor containing a `package.json`, so package-relative
/// paths (`src/domain/main.tg`) keep the shape architecture globs expect;
/// falls back to the files' common parent.
fn package_root_for(common: &Path) -> PathBuf {
  let start = if common.as_os_str().is_empty() {
    Path::new(".")
  } else {
    common
  };
  for dir in start.ancestors() {
    if dir.join("package.json").is_file() {
      return dir.to_path_buf();
    }
  }
  common.to_path_buf()
}

fn relative_path(common: &Path, file: &Path) -> String {
  let relative = file.strip_prefix(common).unwrap_or(file);
  relative
    .components()
    .filter_map(|component| match component {
      std::path::Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
      _ => None,
    })
    .collect::<Vec<_>>()
    .join("/")
}

fn line_column(source: &str, offset: u32) -> (usize, usize) {
  let end = (offset as usize).min(source.len());
  let prefix = &source[.. end];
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
        use std::fmt::Write as _;
        let _ = write!(out, "\\u{:04x}", ch as u32);
      },
      ch => out.push(ch),
    }
  }
  out
}

fn render_json(findings: &[LintFinding], files: &[PathBuf], sources: &[String]) -> String {
  use std::fmt::Write as _;
  let mut out = String::from("[");
  for (index, finding) in findings.iter().enumerate() {
    if index > 0 {
      out.push(',');
    }
    let source = files
      .iter()
      .zip(sources)
      .find(|(path, _)| path.display().to_string() == finding.file)
      .map_or("", |(_, text)| text.as_str());
    let (line, column) = line_column(source, finding.start);
    let hint = finding.hint.as_ref().map_or_else(
      || "null".to_owned(),
      |hint| format!("\"{}\"", json_escape(hint)),
    );
    let _ = write!(
      out,
      "{{\"file\":\"{}\",\"code\":\"{}\",\"severity\":\"{}\",\"message\":\"{}\",\"line\":{line},\"column\":{column},\"range\":{{\"start\":{},\"end\":{}}},\"hint\":{hint}}}",
      json_escape(&finding.file),
      json_escape(&finding.code),
      finding.severity.as_str(),
      json_escape(&finding.message),
      finding.start,
      finding.end,
    );
  }
  out.push(']');
  out
}

fn file_kind_for(path: &Path) -> Option<sumu_fmt::FileKind> {
  path
    .extension()
    .and_then(|ext| ext.to_str())
    .and_then(sumu_fmt::FileKind::from_extension)
}

fn dedupe_key(path: &Path) -> PathBuf {
  fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn collect_dir(root: &Path) -> Result<Vec<PathBuf>, std::io::Error> {
  let mut found = Vec::new();
  let mut stack = vec![root.to_path_buf()];
  while let Some(current) = stack.pop() {
    let mut entries: Vec<PathBuf> = fs::read_dir(&current)?
      .filter_map(Result::ok)
      .map(|entry| entry.path())
      .collect();
    entries.sort();
    for path in entries {
      let hidden = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.'));
      if hidden {
        continue;
      }
      if path.is_dir() {
        stack.push(path);
      } else if file_kind_for(&path).is_some() {
        found.push(path);
      }
    }
  }
  found.sort();
  Ok(found)
}

#[cfg(test)]
mod tests {
  use std::{fs, path::PathBuf};

  use super::{ExitCode, fmt, lint, lsp, run};

  fn arg_strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
  }

  fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sumu-cli-test-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
  }

  #[test]
  fn runs_without_args() {
    assert_eq!(run(&[]), ExitCode::SUCCESS);
  }

  #[test]
  fn unknown_command_and_flag_are_usage_errors() {
    assert_eq!(run(&arg_strings(&["frobnicate"])), ExitCode::from(2));
    assert_eq!(fmt(&arg_strings(&["--nope", "x.tg"])), ExitCode::from(2));
    assert_eq!(fmt(&[]), ExitCode::from(2));
  }

  #[test]
  fn lsp_rejects_arguments_and_shows_help_without_serving() {
    assert_eq!(lsp(&arg_strings(&["--help"])), ExitCode::SUCCESS);
    assert_eq!(lsp(&arg_strings(&["--nope"])), ExitCode::from(2));
    assert_eq!(lsp(&arg_strings(&["extra"])), ExitCode::from(2));
  }

  #[test]
  fn fmt_formats_in_place_and_check_detects_drift() {
    let dir = temp_dir("fmt");
    let file = dir.join("main.tg");
    fs::write(&file, "fn   double( x:Int )->Int=x*2\n").expect("write fixture");
    let file_arg = file.to_string_lossy().into_owned();

    // --check reports drift and writes nothing.
    assert_eq!(
      fmt(&arg_strings(&["--check", &file_arg])),
      ExitCode::FAILURE
    );
    assert_eq!(
      fs::read_to_string(&file).expect("read back"),
      "fn   double( x:Int )->Int=x*2\n"
    );

    // Plain fmt rewrites in place.
    assert_eq!(fmt(&arg_strings(&[&file_arg])), ExitCode::SUCCESS);
    assert_eq!(
      fs::read_to_string(&file).expect("read back"),
      "fn double(x: Int) -> Int = x * 2\n"
    );

    // Now --check passes.
    assert_eq!(
      fmt(&arg_strings(&["--check", &file_arg])),
      ExitCode::SUCCESS
    );
    let _ = fs::remove_dir_all(&dir);
  }

  #[test]
  fn lint_exit_codes_follow_severity_and_deny_warnings() {
    let dir = temp_dir("lint");
    let clean = dir.join("clean.tg");
    let warning = dir.join("warning.tg");
    fs::write(&clean, "fn goodName() = 1\n").expect("write clean");
    fs::write(&warning, "fn bad_name() = 1\n").expect("write warning");
    let clean_arg = clean.to_string_lossy().into_owned();
    let warning_arg = warning.to_string_lossy().into_owned();

    assert_eq!(lint(&arg_strings(&[&clean_arg])), ExitCode::SUCCESS);
    // Warnings alone pass without --deny-warnings...
    assert_eq!(lint(&arg_strings(&[&warning_arg])), ExitCode::SUCCESS);
    // ...and fail with it.
    assert_eq!(
      lint(&arg_strings(&["--deny-warnings", &warning_arg])),
      ExitCode::FAILURE
    );
    assert_eq!(
      lint(&arg_strings(&["--json", &warning_arg])),
      ExitCode::SUCCESS
    );
    assert_eq!(
      lint(&arg_strings(&["--nope", &warning_arg])),
      ExitCode::from(2)
    );
    assert_eq!(lint(&[]), ExitCode::from(2));
    let _ = fs::remove_dir_all(&dir);
  }

  #[test]
  fn lint_reports_architecture_errors_from_package_json() {
    let dir = temp_dir("lint-arch");
    let domain = dir.join("src/domain");
    fs::create_dir_all(&domain).expect("create domain");
    fs::write(
      dir.join("package.json"),
      r#"{"togi":{"rules":[{"files":"src/domain/**","denyImports":["react"],"denyEffects":["Js"]}]}}"#,
    )
    .expect("write package.json");
    let file = domain.join("main.tg");
    fs::write(
      &file,
      "import React from 'react'\nfn fetchIt() -> String with Js = React\n",
    )
    .expect("write fixture");
    let file_arg = file.to_string_lossy().into_owned();
    // Architecture violations are errors: they fail even without
    // --deny-warnings.
    assert_eq!(lint(&arg_strings(&[&file_arg])), ExitCode::FAILURE);
    let _ = fs::remove_dir_all(&dir);
  }

  #[test]
  fn fmt_walks_directories_and_refuses_broken_files() {
    let dir = temp_dir("walk");
    let nested = dir.join("sub");
    fs::create_dir_all(&nested).expect("create nested dir");
    let good = nested.join("good.tg");
    let broken = dir.join("broken.tg");
    fs::write(&good, "let   xs=[1,2]\n").expect("write good");
    fs::write(&broken, "fn broken( {\n").expect("write broken");
    let dir_arg = dir.to_string_lossy().into_owned();

    assert_eq!(fmt(&arg_strings(&[&dir_arg])), ExitCode::FAILURE);
    // The good file was formatted; the broken one left untouched.
    assert_eq!(
      fs::read_to_string(&good).expect("read good"),
      "let xs = [1, 2]\n"
    );
    assert_eq!(
      fs::read_to_string(&broken).expect("read broken"),
      "fn broken( {\n"
    );
    let _ = fs::remove_dir_all(&dir);
  }
}

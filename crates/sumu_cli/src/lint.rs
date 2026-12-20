//! The `sumu lint` subcommand.

use std::{
  fs,
  path::{Path, PathBuf},
  process::ExitCode,
};

use crate::fmt::{collect_target_files, file_kind_for};

pub struct LintFinding {
  file: String,
  code: String,
  severity: sumu_lint::Severity,
  message: String,
  start: u32,
  end: u32,
  hint: Option<String>,
  related: Vec<togi_db::RelatedLocation>,
}

fn finding(file: &str, diagnostic: &togi_db::Diagnostic) -> LintFinding {
  let (start, end) = diagnostic.range().map_or((0, 0), |range| {
    (u32::from(range.start()), u32::from(range.end()))
  });
  LintFinding {
    file: file.to_owned(),
    code: diagnostic.code().to_owned(),
    severity: if diagnostic.is_warning() {
      sumu_lint::Severity::Warning
    } else {
      sumu_lint::Severity::Error
    },
    message: diagnostic.message().to_owned(),
    start,
    end,
    hint: diagnostic
      .hint()
      .map(ToOwned::to_owned)
      .or_else(|| diagnostic.fixes().first().map(|fix| fix.message.clone())),
    related: diagnostic.related().to_vec(),
  }
}

struct LintArgs {
  json: bool,
  deny_warnings: bool,
  paths: Vec<PathBuf>,
}

fn parse_lint_args(args: &[String]) -> Result<LintArgs, ExitCode> {
  let mut json = false;
  let mut deny_warnings = false;
  let mut paths: Vec<PathBuf> = Vec::new();
  for arg in args {
    match arg.as_str() {
      "--json" => json = true,
      "--deny-warnings" => deny_warnings = true,
      "-h" | "--help" => {
        println!("usage: sumu lint [--json] [--deny-warnings] <file-or-dir>...");
        return Err(ExitCode::SUCCESS);
      },
      other if other.starts_with('-') => {
        eprintln!(
          "error: unknown flag '{other}'\nusage: sumu lint [--json] [--deny-warnings] <file-or-dir>..."
        );
        return Err(ExitCode::from(2));
      },
      other => paths.push(PathBuf::from(other)),
    }
  }
  Ok(LintArgs {
    json,
    deny_warnings,
    paths,
  })
}

fn load_files(
  db: &togi_db::Database,
  files: &[PathBuf],
) -> (PathBuf, Vec<String>, Vec<togi_db::SourceFile>, Vec<bool>) {
  let common = package_root_for(&common_parent(files));
  let mut sources: Vec<String> = Vec::new();
  let mut file_ids: Vec<togi_db::SourceFile> = Vec::new();
  let mut read_ok: Vec<bool> = Vec::new();
  for file in files {
    let (source, ok) = match fs::read_to_string(file) {
      Ok(source) => (source, true),
      Err(error) => {
        togi_cli::report::print_error(format!("cannot read {}", file.display()), error);
        (String::new(), false)
      },
    };
    read_ok.push(ok);
    sources.push(source.clone());
    let rel = relative_path(&common, file);
    let kind = file_kind_for(file).unwrap_or(sumu_fmt::FileKind::Tg);
    file_ids.push(togi_db::SourceFile::new(db, rel, source, kind));
  }
  (common, sources, file_ids, read_ok)
}

fn collect_findings(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[PathBuf],
  file_ids: &[togi_db::SourceFile],
  read_ok: &[bool],
) -> Vec<LintFinding> {
  let mut findings: Vec<LintFinding> = Vec::new();
  for (index, file) in files.iter().enumerate() {
    if !read_ok[index] {
      continue;
    }
    let file_id = file_ids[index];
    let display = file.display().to_string();
    for diagnostic in togi_db::parse(db, file_id).diagnostics() {
      findings.push(finding(&display, diagnostic));
    }
    let config = sumu_lint::LintConfig {
      architecture_rules: sumu_lint::architecture_rules_for_path(file),
      grit_rules: Vec::new(),
    };
    for diagnostic in sumu_lint::lint_file(db, package, file_id, &config) {
      findings.push(finding(&display, &diagnostic.into_diagnostic()));
    }
  }
  findings
}

pub fn lint(args: &[String]) -> ExitCode {
  let LintArgs {
    json,
    deny_warnings,
    paths,
  } = match parse_lint_args(args) {
    Ok(args) => args,
    Err(code) => return code,
  };
  if paths.is_empty() {
    eprintln!(
      "error: no files given\nusage: sumu lint [--json] [--deny-warnings] <file-or-dir>..."
    );
    return ExitCode::from(2);
  }
  let (files, mut io_error) = match collect_target_files(&paths) {
    Ok(collected) => collected,
    Err(code) => return code,
  };
  if files.is_empty() {
    eprintln!("error: no .tg or .tgx files found");
    return ExitCode::from(2);
  }

  let db = togi_db::Database::default();
  let (common, sources, file_ids, read_ok) = load_files(&db, &files);
  if read_ok.contains(&false) {
    io_error = true;
  }
  let package = togi_db::Package::new(&db, common.to_string_lossy().into_owned(), file_ids.clone());
  let findings = collect_findings(&db, package, &files, &file_ids, &read_ok);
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
    let mut related = String::from("[");
    for (related_index, location) in finding.related.iter().enumerate() {
      if related_index > 0 {
        related.push(',');
      }
      let range = location.range();
      let _ = write!(
        related,
        "{{\"message\":\"{}\",\"range\":{{\"start\":{},\"end\":{}}}}}",
        json_escape(location.message()),
        u32::from(range.start()),
        u32::from(range.end()),
      );
    }
    related.push(']');
    let _ = write!(
      out,
      "{{\"file\":\"{}\",\"code\":\"{}\",\"severity\":\"{}\",\"message\":\"{}\",\"line\":{line},\"column\":{column},\"range\":{{\"start\":{},\"end\":{}}},\"hint\":{hint},\"related\":{related}}}",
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

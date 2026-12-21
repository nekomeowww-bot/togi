//! The `sumu migrate` subcommand.

use std::{
  fs,
  path::{Path, PathBuf},
  process::ExitCode,
};

use crate::fmt::{collect_files, file_kind_for};

/// Run a codemod migration (built-in name or `.grit` rule file).
#[derive(clap::Args)]
pub struct MigrateArgs {
  /// Only report files that would change (exit 1)
  #[arg(long)]
  pub check: bool,
  /// List built-in migrations and exit
  #[arg(long)]
  pub list: bool,
  /// Old name (`rename-ident` only)
  #[arg(long)]
  pub from: Option<String>,
  /// New name (`rename-ident` only)
  #[arg(long)]
  pub to: Option<String>,
  /// Migration name or `.grit` rule file; a `.tg`/`.tgx` file or an
  /// existing directory here instead discovers `@deprecated`
  /// replacements in the targets (bare `sumu migrate <path>`)
  pub name: Option<String>,
  /// Files or directories to migrate
  #[arg(value_name = "FILE_OR_DIR")]
  pub files: Vec<PathBuf>,
}

#[allow(
  clippy::needless_pass_by_value,
  reason = "clap dispatch consumes the parsed args"
)]
pub fn migrate(args: MigrateArgs) -> ExitCode {
  let MigrateArgs {
    check,
    list,
    from,
    to,
    name,
    files: paths,
  } = args;
  if list {
    for migration in sumu_migrate::available_migrations() {
      println!("{}  {}", migration.name, migration.description);
    }
    println!("rename  alias for rename-ident");
    return ExitCode::SUCCESS;
  }
  let Some(name) = name else {
    eprintln!("error: no migration given");
    return ExitCode::from(2);
  };
  // Bare `sumu migrate <path>...`: when the first positional is a
  // `.tg`/`.tgx` path or an existing directory rather than a migration
  // name or `.grit` rule file, there is no migration to name — the
  // `@deprecated` replacements declared in the targets themselves are
  // discovered and applied. Built-in names (and the `rename` alias)
  // keep their meaning even if a same-named path exists, and `.grit`
  // rule files are never source targets, so the named and rule-file
  // invocations are unchanged.
  let (name, paths) = if is_bare_migrate_target(&name) {
    let mut discovered = Vec::with_capacity(paths.len() + 1);
    discovered.push(PathBuf::from(&name));
    discovered.extend(paths);
    (
      sumu_migrate::DEPRECATED_REPLACEMENTS_NAME.to_owned(),
      discovered,
    )
  } else {
    (name, paths)
  };
  let name = &name;
  let canonical = if name == "rename" {
    "rename-ident"
  } else {
    name.as_str()
  };
  let grit_rule = if sumu_migrate::migration_by_name(canonical).is_none()
    && (Path::new(name.as_str())
      .extension()
      .is_some_and(|ext| ext.eq_ignore_ascii_case("grit"))
      || Path::new(name.as_str()).is_file())
  {
    let rule_text = match fs::read_to_string(name.as_str()) {
      Ok(text) => text,
      Err(error) => {
        togi_cli::report::print_error(format!("cannot read grit rule {name}"), error);
        return ExitCode::from(2);
      },
    };
    match sumu_migrate::parse_grit_rule(&rule_text) {
      Ok(rule) => Some(rule),
      Err(error) => {
        togi_cli::report::print_message(&format!("cannot parse grit rule {name}: {error}"));
        return ExitCode::from(2);
      },
    }
  } else {
    None
  };
  if grit_rule.is_none() && sumu_migrate::migration_by_name(canonical).is_none() {
    eprintln!("error: unknown migration '{name}' (run `sumu migrate --list`)");
    return ExitCode::from(2);
  }
  if canonical == "rename-ident" && (from.is_none() || to.is_none()) {
    eprintln!("error: rename-ident needs --from <old> --to <new>");
    return ExitCode::from(2);
  }
  if paths.is_empty() {
    eprintln!("error: no files given");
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
    match migrate_file(file, canonical, name, &options, grit_rule.as_ref(), check) {
      Ok(MigrateOutcome::Clean) => {},
      Ok(MigrateOutcome::Differs | MigrateOutcome::Refused) => differs = true,
      Ok(MigrateOutcome::IoError) => io_error = true,
      Err(code) => return code,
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

/// Whether the first positional already names a migration target — a
/// `.tg`/`.tgx` file path or an existing directory — rather than a
/// built-in migration name, its `rename` alias, or a `.grit` rule
/// file, so `sumu migrate <path>` runs in bare discovery mode.
fn is_bare_migrate_target(name: &str) -> bool {
  if sumu_migrate::migration_by_name(name).is_some() {
    return false;
  }
  let path = Path::new(name);
  path.extension().is_some_and(|extension| {
    extension.eq_ignore_ascii_case("tg") || extension.eq_ignore_ascii_case("tgx")
  }) || path.is_dir()
}

enum MigrateOutcome {
  Clean,
  Differs,
  /// The rewrite would not parse; the file was left as it was.
  Refused,
  IoError,
}

fn migrate_file(
  file: &Path,
  canonical: &str,
  name: &str,
  options: &sumu_migrate::MigrationOptions,
  grit_rule: Option<&sumu_migrate::GritRule>,
  check: bool,
) -> Result<MigrateOutcome, ExitCode> {
  let source = match fs::read_to_string(file) {
    Ok(source) => source,
    Err(error) => {
      togi_cli::report::print_error(format!("cannot read {}", file.display()), error);
      return Ok(MigrateOutcome::IoError);
    },
  };
  let Some(kind) = file_kind_for(file) else {
    eprintln!("error: {} is not a .tg or .tgx file", file.display());
    return Ok(MigrateOutcome::IoError);
  };
  let result = if let Some(rule) = grit_rule {
    sumu_migrate::apply_grit_rule(rule, &source, kind)
  } else if let Some(result) =
    sumu_migrate::apply_migration_with_options(canonical, &source, kind, options)
  {
    result
  } else {
    eprintln!("error: unknown migration '{name}'");
    return Err(ExitCode::from(2));
  };
  if !result.changed {
    Ok(MigrateOutcome::Clean)
  } else if let Some(diagnostic) =
    sumu_migrate::syntax_regression(&file.to_string_lossy(), &source, &result.output, kind)
  {
    eprintln!(
      "error: {}: migration '{canonical}' would produce code that does not parse; file left \
       unchanged. The first syntax error in the rewritten text:",
      file.display()
    );
    eprintln!("{diagnostic}");
    Ok(MigrateOutcome::Refused)
  } else if check {
    eprintln!(
      "error: {} needs migration '{}' ({} edit(s))",
      file.display(),
      canonical,
      result.edits
    );
    Ok(MigrateOutcome::Differs)
  } else if let Err(error) = crate::atomic::replace_file(file, &result.output) {
    togi_cli::report::print_error(format!("cannot write {}", file.display()), error);
    Ok(MigrateOutcome::IoError)
  } else {
    println!(
      "{}: migrated ({canonical}, {} edit(s))",
      file.display(),
      result.edits
    );
    Ok(MigrateOutcome::Clean)
  }
}

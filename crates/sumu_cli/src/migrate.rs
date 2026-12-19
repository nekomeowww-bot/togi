//! The `sumu migrate` subcommand.

use std::{
  fs,
  path::{Path, PathBuf},
  process::ExitCode,
};

use crate::fmt::{collect_files, file_kind_for};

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

struct MigrateArgs {
  check: bool,
  list: bool,
  from: Option<String>,
  to: Option<String>,
  positional: Vec<String>,
}

fn parse_migrate_args(args: &[String]) -> Result<MigrateArgs, ExitCode> {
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
        return Err(ExitCode::SUCCESS);
      },
      "--from" => {
        let Some(value) = iter.next() else {
          eprintln!("error: --from needs a value");
          return Err(ExitCode::from(2));
        };
        from = Some(value.clone());
      },
      "--to" => {
        let Some(value) = iter.next() else {
          eprintln!("error: --to needs a value");
          return Err(ExitCode::from(2));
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
        return Err(ExitCode::from(2));
      },
      other => positional.push(other.to_owned()),
    }
  }
  Ok(MigrateArgs {
    check,
    list,
    from,
    to,
    positional,
  })
}

pub fn migrate(args: &[String]) -> ExitCode {
  let MigrateArgs {
    check,
    list,
    from,
    to,
    positional,
  } = match parse_migrate_args(args) {
    Ok(args) => args,
    Err(code) => return code,
  };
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
    match migrate_file(file, canonical, name, &options, check) {
      Ok(MigrateOutcome::Clean) => {},
      Ok(MigrateOutcome::Differs) => differs = true,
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

enum MigrateOutcome {
  Clean,
  Differs,
  IoError,
}

fn migrate_file(
  file: &Path,
  canonical: &str,
  name: &str,
  options: &sumu_migrate::MigrationOptions,
  check: bool,
) -> Result<MigrateOutcome, ExitCode> {
  let source = match fs::read_to_string(file) {
    Ok(source) => source,
    Err(error) => {
      eprintln!("error: cannot read {}: {error}", file.display());
      return Ok(MigrateOutcome::IoError);
    },
  };
  let Some(kind) = file_kind_for(file) else {
    eprintln!("error: {} is not a .tg or .tgx file", file.display());
    return Ok(MigrateOutcome::IoError);
  };
  let Some(result) = sumu_migrate::apply_migration_with_options(canonical, &source, kind, options)
  else {
    eprintln!("error: unknown migration '{name}'");
    return Err(ExitCode::from(2));
  };
  if !result.changed {
    Ok(MigrateOutcome::Clean)
  } else if check {
    eprintln!(
      "error: {} needs migration '{}' ({} edit(s))",
      file.display(),
      canonical,
      result.edits
    );
    Ok(MigrateOutcome::Differs)
  } else if let Err(error) = fs::write(file, &result.output) {
    eprintln!("error: cannot write {}: {error}", file.display());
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

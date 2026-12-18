//! The `sumu` tooling CLI.
//!
//! Subcommands:
//!
//! - `sumu fmt [--check] <file-or-dir>...` formats `.tg`/`.tgx` sources
//!   in place (walking directories recursively). With `--check` nothing
//!   is written and the exit code is 1 when any file differs from its
//!   formatted form. Parse errors are reported and exit 1; usage and I/O
//!   errors exit 2.

use std::{
  collections::BTreeSet,
  fs,
  path::{Path, PathBuf},
  process::ExitCode,
};

const USAGE: &str = "usage: sumu <command> [args]\n\ncommands:\n  fmt [--check] <file-or-dir>...   format .tg/.tgx sources\n  help                             show this help";

fn main() -> ExitCode {
  let args: Vec<String> = std::env::args().skip(1).collect();
  run(&args)
}

fn run(args: &[String]) -> ExitCode {
  match args.first().map(String::as_str) {
    None => {
      println!(
        "sumu {} (fmt: {}, lint: {}, db: {})",
        env!("CARGO_PKG_VERSION"),
        sumu_fmt::name(),
        sumu_lint::name(),
        togi_db::name()
      );
      ExitCode::SUCCESS
    },
    Some("help" | "--help" | "-h") => {
      println!("{USAGE}");
      ExitCode::SUCCESS
    },
    Some("fmt") => fmt(&args[1 ..]),
    Some(other) => {
      eprintln!("error: unknown command '{other}'\n{USAGE}");
      ExitCode::from(2)
    },
  }
}

fn fmt(args: &[String]) -> ExitCode {
  let mut check = false;
  let mut paths: Vec<PathBuf> = Vec::new();
  for arg in args {
    match arg.as_str() {
      "--check" => check = true,
      "-h" | "--help" => {
        println!("usage: sumu fmt [--check] <file-or-dir>...");
        return ExitCode::SUCCESS;
      },
      other if other.starts_with('-') => {
        eprintln!("error: unknown flag '{other}'\nusage: sumu fmt [--check] <file-or-dir>...");
        return ExitCode::from(2);
      },
      other => paths.push(PathBuf::from(other)),
    }
  }
  if paths.is_empty() {
    eprintln!("error: no files given\nusage: sumu fmt [--check] <file-or-dir>...");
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

  use super::{ExitCode, fmt, run};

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

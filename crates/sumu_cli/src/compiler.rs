use std::{path::PathBuf, process::ExitCode};

use togi_cli::{build::build, check::check};

use crate::{run::run_file, test_cmd::test_command, verify::verify_command, watch::build_watch};

const BUILD_USAGE: &str = "usage: sumu build <path> [--out-dir <dir>] [--json] [--watch]";
const CHECK_USAGE: &str = "usage: sumu check <path> [--types] [--json]";
const RUN_USAGE: &str = "usage: sumu run <file> [args...]";
const TEST_USAGE: &str = "usage: sumu test <path> [--filter <pattern>]";
const VERIFY_USAGE: &str = "usage: sumu verify <path> [--only <prefix>] [--json] [--strict] \
  [--emit-smt <dir>] [--emit-lean <dir>] [--check-lean]";

fn usage_error(message: &str, usage: &str) -> ExitCode {
  eprintln!("error: {message}\n{usage}");
  ExitCode::from(2)
}

fn flag_value(
  args: &[String],
  index: &mut usize,
  arg: &str,
  flag: &str,
) -> Result<String, ExitCode> {
  if let Some(value) = arg.strip_prefix(&format!("{flag}=")) {
    return Ok(value.to_owned());
  }
  *index += 1;
  args
    .get(*index)
    .map_or_else(|| Err(ExitCode::from(2)), |value| Ok(value.clone()))
}

fn missing_value(flag: &str, usage: &str) -> ExitCode {
  usage_error(&format!("{flag} needs a value"), usage)
}

pub fn build_command(args: &[String]) -> ExitCode {
  let mut path: Option<PathBuf> = None;
  let mut out_dir: Option<PathBuf> = None;
  let mut json = false;
  let mut watch = false;
  let mut max_cycles: Option<usize> = None;
  let mut index = 0;
  while index < args.len() {
    let arg = &args[index];
    match arg.as_str() {
      "-h" | "--help" => {
        println!("{BUILD_USAGE}");
        return ExitCode::SUCCESS;
      },
      "--json" => json = true,
      "--watch" => watch = true,
      "--out-dir" | "--max-cycles" => {
        let flag = arg.clone();
        match flag_value(args, &mut index, arg, &flag) {
          Ok(value) =>
            if flag == "--out-dir" {
              out_dir = Some(PathBuf::from(value));
            } else {
              match value.parse() {
                Ok(cycles) => max_cycles = Some(cycles),
                Err(_) => return usage_error("--max-cycles needs a number", BUILD_USAGE),
              }
            },
          Err(_) => return missing_value(&flag, BUILD_USAGE),
        }
      },
      other if other.starts_with("--out-dir=") || other.starts_with("--max-cycles=") => {
        let flag = other.split('=').next().unwrap_or_default().to_owned();
        match flag_value(args, &mut index, arg, &flag) {
          Ok(value) =>
            if flag == "--out-dir" {
              out_dir = Some(PathBuf::from(value));
            } else {
              match value.parse() {
                Ok(cycles) => max_cycles = Some(cycles),
                Err(_) => return usage_error("--max-cycles needs a number", BUILD_USAGE),
              }
            },
          Err(_) => return missing_value(&flag, BUILD_USAGE),
        }
      },
      other if other.starts_with('-') => {
        return usage_error(&format!("unknown flag '{other}'"), BUILD_USAGE);
      },
      other => {
        if path.is_some() {
          return usage_error("unexpected argument", BUILD_USAGE);
        }
        path = Some(PathBuf::from(other));
      },
    }
    index += 1;
  }
  let Some(path) = path else {
    return usage_error("no path given", BUILD_USAGE);
  };
  if watch {
    build_watch(&path, out_dir.as_deref(), json, max_cycles)
  } else {
    build(&path, out_dir.as_deref(), json)
  }
}

pub fn check_command(args: &[String]) -> ExitCode {
  let mut path: Option<PathBuf> = None;
  let mut types = false;
  let mut json = false;
  for arg in args {
    match arg.as_str() {
      "-h" | "--help" => {
        println!("{CHECK_USAGE}");
        return ExitCode::SUCCESS;
      },
      "--types" => types = true,
      "--json" => json = true,
      other if other.starts_with('-') => {
        return usage_error(&format!("unknown flag '{other}'"), CHECK_USAGE);
      },
      other => {
        if path.is_some() {
          return usage_error("unexpected argument", CHECK_USAGE);
        }
        path = Some(PathBuf::from(other));
      },
    }
  }
  let Some(path) = path else {
    return usage_error("no path given", CHECK_USAGE);
  };
  check(&path, types, json)
}

pub fn run_command(args: &[String]) -> ExitCode {
  let Some((file, rest)) = args.split_first() else {
    return usage_error("no file given", RUN_USAGE);
  };
  if file == "-h" || file == "--help" {
    println!("{RUN_USAGE}");
    return ExitCode::SUCCESS;
  }
  let rest = match rest.first().map(String::as_str) {
    Some("--") => &rest[1 ..],
    _ => rest,
  };
  run_file(&PathBuf::from(file), rest)
}

pub fn test_command_entry(args: &[String]) -> ExitCode {
  let mut path: Option<PathBuf> = None;
  let mut filter: Option<String> = None;
  let mut index = 0;
  while index < args.len() {
    let arg = &args[index];
    match arg.as_str() {
      "-h" | "--help" => {
        println!("{TEST_USAGE}");
        return ExitCode::SUCCESS;
      },
      "--filter" => match flag_value(args, &mut index, arg, "--filter") {
        Ok(value) => filter = Some(value),
        Err(_) => return missing_value("--filter", TEST_USAGE),
      },
      other if other.starts_with("--filter=") => {
        match flag_value(args, &mut index, arg, "--filter") {
          Ok(value) => filter = Some(value),
          Err(_) => return missing_value("--filter", TEST_USAGE),
        }
      },
      other if other.starts_with('-') => {
        return usage_error(&format!("unknown flag '{other}'"), TEST_USAGE);
      },
      other => {
        if path.is_some() {
          return usage_error("unexpected argument", TEST_USAGE);
        }
        path = Some(PathBuf::from(other));
      },
    }
    index += 1;
  }
  let Some(path) = path else {
    return usage_error("no path given", TEST_USAGE);
  };
  test_command(&path, filter.as_deref())
}

pub fn verify_command_entry(args: &[String]) -> ExitCode {
  let mut path: Option<PathBuf> = None;
  let mut only: Option<String> = None;
  let mut json = false;
  let mut strict = false;
  let mut check_lean = false;
  let mut emit_smt: Option<PathBuf> = None;
  let mut emit_lean: Option<PathBuf> = None;
  let mut index = 0;
  while index < args.len() {
    let arg = &args[index];
    match arg.as_str() {
      "-h" | "--help" => {
        println!("{VERIFY_USAGE}");
        return ExitCode::SUCCESS;
      },
      "--json" => json = true,
      "--strict" => strict = true,
      "--check-lean" => check_lean = true,
      "--only" | "--emit-smt" | "--emit-lean" => {
        let flag = arg.clone();
        match flag_value(args, &mut index, arg, &flag) {
          Ok(value) => match flag.as_str() {
            "--only" => only = Some(value),
            "--emit-smt" => emit_smt = Some(PathBuf::from(value)),
            _ => emit_lean = Some(PathBuf::from(value)),
          },
          Err(_) => return missing_value(&flag, VERIFY_USAGE),
        }
      },
      other
        if other.starts_with("--only=")
          || other.starts_with("--emit-smt=")
          || other.starts_with("--emit-lean=") =>
      {
        let flag = other.split('=').next().unwrap_or_default().to_owned();
        match flag_value(args, &mut index, arg, &flag) {
          Ok(value) => match flag.as_str() {
            "--only" => only = Some(value),
            "--emit-smt" => emit_smt = Some(PathBuf::from(value)),
            _ => emit_lean = Some(PathBuf::from(value)),
          },
          Err(_) => return missing_value(&flag, VERIFY_USAGE),
        }
      },
      other if other.starts_with('-') => {
        return usage_error(&format!("unknown flag '{other}'"), VERIFY_USAGE);
      },
      other => {
        if path.is_some() {
          return usage_error("unexpected argument", VERIFY_USAGE);
        }
        path = Some(PathBuf::from(other));
      },
    }
    index += 1;
  }
  let Some(path) = path else {
    return usage_error("no path given", VERIFY_USAGE);
  };
  verify_command(
    &path,
    only.as_deref(),
    json,
    strict,
    emit_smt.as_deref(),
    emit_lean.as_deref(),
    check_lean,
  )
}

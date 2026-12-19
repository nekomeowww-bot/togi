use std::{fs, path::PathBuf};

use crate::{ExitCode, fmt::fmt, lint::lint, lsp, run};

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

  assert_eq!(
    fmt(&arg_strings(&["--check", &file_arg])),
    ExitCode::FAILURE
  );
  assert_eq!(
    fs::read_to_string(&file).expect("read back"),
    "fn   double( x:Int )->Int=x*2\n"
  );

  assert_eq!(fmt(&arg_strings(&[&file_arg])), ExitCode::SUCCESS);
  assert_eq!(
    fs::read_to_string(&file).expect("read back"),
    "fn double(x: Int) -> Int = x * 2\n"
  );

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
  assert_eq!(lint(&arg_strings(&[&warning_arg])), ExitCode::SUCCESS);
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

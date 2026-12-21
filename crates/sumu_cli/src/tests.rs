use std::{fs, path::PathBuf};

use crate::{
  ExitCode,
  fmt::{FmtArgs, fmt},
  lint::{LintArgs, lint},
  run,
};

fn arg_strings(args: &[&str]) -> Vec<String> {
  args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn fmt_args(paths: Vec<PathBuf>, check: bool) -> FmtArgs {
  FmtArgs {
    check,
    stdin: false,
    ext: None,
    paths,
  }
}

fn lint_args(paths: Vec<PathBuf>, json: bool, deny_warnings: bool) -> LintArgs {
  LintArgs {
    json,
    deny_warnings,
    paths,
  }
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
  assert_eq!(
    run(&arg_strings(&["fmt", "--nope", "x.tg"])),
    ExitCode::from(2)
  );
  assert_eq!(fmt(fmt_args(Vec::new(), false)), ExitCode::from(2));
}

#[test]
fn lsp_rejects_arguments_and_shows_help_without_serving() {
  assert_eq!(run(&arg_strings(&["lsp", "--help"])), ExitCode::SUCCESS);
  assert_eq!(run(&arg_strings(&["lsp", "--nope"])), ExitCode::from(2));
  assert_eq!(run(&arg_strings(&["lsp", "extra"])), ExitCode::from(2));
}

#[test]
fn fmt_formats_in_place_and_check_detects_drift() {
  let dir = temp_dir("fmt");
  let file = dir.join("main.tg");
  fs::write(&file, "fn   double( x:Int )->Int=x*2\n").expect("write fixture");

  assert_eq!(fmt(fmt_args(vec![file.clone()], true)), ExitCode::FAILURE);
  assert_eq!(
    fs::read_to_string(&file).expect("read back"),
    "fn   double( x:Int )->Int=x*2\n"
  );

  assert_eq!(fmt(fmt_args(vec![file.clone()], false)), ExitCode::SUCCESS);
  assert_eq!(
    fs::read_to_string(&file).expect("read back"),
    "fn double(x: Int) -> Int = x * 2\n"
  );

  assert_eq!(fmt(fmt_args(vec![file], true)), ExitCode::SUCCESS);
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lint_exit_codes_follow_severity_and_deny_warnings() {
  let dir = temp_dir("lint");
  let clean = dir.join("clean.tg");
  let warning = dir.join("warning.tg");
  fs::write(&clean, "fn goodName() = 1\n").expect("write clean");
  fs::write(&warning, "fn bad_name() = 1\n").expect("write warning");

  assert_eq!(
    lint(lint_args(vec![clean], false, false)),
    ExitCode::SUCCESS
  );
  assert_eq!(
    lint(lint_args(vec![warning.clone()], false, false)),
    ExitCode::SUCCESS
  );
  assert_eq!(
    lint(lint_args(vec![warning.clone()], false, true)),
    ExitCode::FAILURE
  );
  assert_eq!(
    lint(lint_args(vec![warning.clone()], true, false)),
    ExitCode::SUCCESS
  );
  assert_eq!(
    run(&arg_strings(&[
      "lint",
      "--nope",
      &warning.to_string_lossy()
    ])),
    ExitCode::from(2)
  );
  assert_eq!(lint(lint_args(Vec::new(), false, false)), ExitCode::from(2));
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
  assert_eq!(lint(lint_args(vec![file], false, false)), ExitCode::FAILURE);
  let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bare_migrate_applies_deprecated_replacements_and_named_modes_still_work() {
  let dir = temp_dir("migrate");
  let file = dir.join("main.tg");
  let source = "/** @deprecated use newFn instead */\n\
                export fn oldFn(x: Int) -> Int = x\n\
                export fn newFn(x: Int) -> Int = x\n\
                export fn useIt() -> Int = oldFn(1)\n";
  fs::write(&file, source).expect("write fixture");
  let path = file.to_string_lossy().into_owned();

  // `--check` reports drift without writing.
  assert_eq!(
    run(&arg_strings(&["migrate", "--check", &path])),
    ExitCode::FAILURE
  );
  assert_eq!(fs::read_to_string(&file).expect("read back"), source);

  // Bare `sumu migrate <path>` discovers the replacement and rewrites
  // the call site, leaving the declaration untouched.
  assert_eq!(run(&arg_strings(&["migrate", &path])), ExitCode::SUCCESS);
  let migrated = fs::read_to_string(&file).expect("read back");
  assert!(migrated.contains("= newFn(1)"), "{migrated}");
  assert!(migrated.contains("fn oldFn(x: Int)"), "{migrated}");

  // A second bare run is clean.
  assert_eq!(run(&arg_strings(&["migrate", &path])), ExitCode::SUCCESS);

  // The named mode keeps its meaning: `rename-ident` with --from/--to.
  let renamed = dir.join("renamed.tg");
  fs::write(&renamed, "fn oldName() = 1\nfn useIt() = oldName()\n").expect("write fixture");
  assert_eq!(
    run(&arg_strings(&[
      "migrate",
      "rename-ident",
      "--from",
      "oldName",
      "--to",
      "newName",
      &renamed.to_string_lossy()
    ])),
    ExitCode::SUCCESS
  );
  assert_eq!(
    fs::read_to_string(&renamed).expect("read back"),
    "fn newName() = 1\nfn useIt() = newName()\n"
  );

  // Unknown migration names and a missing migration are still exit 2.
  assert_eq!(
    run(&arg_strings(&["migrate", "no-such-migration", &path])),
    ExitCode::from(2)
  );
  assert_eq!(run(&arg_strings(&["migrate"])), ExitCode::from(2));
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

  assert_eq!(fmt(fmt_args(vec![dir.clone()], false)), ExitCode::FAILURE);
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

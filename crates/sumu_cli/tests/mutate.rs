//! `sumu test --mutate` (ADR-0032): a weak test leaves surviving
//! mutants named with source locations and exits 1; a strong test
//! kills every mutant and exits 0; reruns name identical survivors.

use std::{
  env,
  fs,
  path::{Path, PathBuf},
  process::Command,
};

fn bin() -> PathBuf {
  PathBuf::from(env!("CARGO_BIN_EXE_sumu"))
}

fn root(name: &str) -> PathBuf {
  let dir = env::temp_dir().join(format!("togi-cli-mutate-{name}-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).unwrap();
  dir
}

fn write(root: &Path, rel: &str, text: &str) {
  let path = root.join(rel);
  fs::create_dir_all(path.parent().unwrap()).unwrap();
  fs::write(path, text).unwrap();
}

fn has_node() -> bool {
  Command::new("node")
    .arg("--version")
    .output()
    .is_ok_and(|output| output.status.success())
}

fn run_mutate(dir: &Path, target: &Path) -> (i32, String, String) {
  let output = Command::new(bin())
    .current_dir(dir)
    .arg("test")
    .arg(target)
    .arg("--mutate")
    .output()
    .unwrap();
  (
    output.status.code().unwrap_or(-1),
    String::from_utf8_lossy(&output.stdout).into_owned(),
    String::from_utf8_lossy(&output.stderr).into_owned(),
  )
}

/// Only ever checks `inc(0) > 0`: the literal `1 -> 2` mutant passes
/// it, so at least one mutant must survive.
const WEAK: &str = "\
export fn inc(x: Int) -> Int = x + 1\n\n\
#[test]\n\
fn weak() { inspect(inc(0) > 0, 'true') }\n";

/// Pins exact results of both the arithmetic and the comparison
/// mutant sites, so every generated mutant fails the suite.
const STRONG: &str = "\
export fn inc(x: Int) -> Int = x + 1\n\
export fn pos(x: Int) -> Bool = x > 0\n\n\
#[test]\n\
fn strongInc() {\n  inspect(inc(0), '1')\n  inspect(inc(41), '42')\n}\n\n\
#[test]\n\
fn strongPos() {\n  inspect(pos(1), 'true')\n  inspect(pos(0), 'false')\n  inspect(pos(-1), 'false')\n}\n";

fn survivor_lines(stdout: &str) -> Vec<&str> {
  stdout
    .lines()
    .filter(|line| line.starts_with("surviving mutant:"))
    .collect()
}

#[test]
fn mutate_weak_test_reports_survivor_with_location_and_exits_1() {
  if !has_node() {
    eprintln!("skipping --mutate execution test: no node on PATH");
    return;
  }
  let dir = root("weak");
  write(&dir, "m.tg", WEAK);
  let src = dir.join("m.tg");

  let (status, stdout, stderr) = run_mutate(&dir, &src);
  assert_eq!(
    status, 1,
    "surviving mutants must exit 1, got:\n{stdout}\n{stderr}"
  );
  let survivors = survivor_lines(&stdout);
  assert!(
    !survivors.is_empty(),
    "a surviving mutant must be named, got:\n{stdout}"
  );
  assert!(
    survivors.iter().any(|line| line.contains("m.tg:1:")),
    "the survivor must carry the m.tg:<line> location of the `1` in `x + 1`:\n{stdout}"
  );

  // Determinism: a second run names identical survivors.
  let (status2, stdout2, stderr2) = run_mutate(&dir, &src);
  assert_eq!(status2, 1, "rerun must also exit 1:\n{stdout2}\n{stderr2}");
  assert_eq!(
    survivor_lines(&stdout2),
    survivors,
    "both --mutate runs must name identical survivors"
  );
}

#[test]
fn mutate_strong_test_reports_no_survivors_and_exits_0() {
  if !has_node() {
    eprintln!("skipping --mutate execution test: no node on PATH");
    return;
  }
  let dir = root("strong");
  write(&dir, "m.tg", STRONG);
  let src = dir.join("m.tg");

  let (status, stdout, stderr) = run_mutate(&dir, &src);
  assert_eq!(
    status, 0,
    "killing every mutant must exit 0, got:\n{stdout}\n{stderr}"
  );
  assert!(
    stdout.contains("no survivors") && stdout.contains("no surviving mutants"),
    "the strong companion must report no survivors:\n{stdout}"
  );
  assert!(
    stdout.contains("killed") && stdout.contains("cap 50"),
    "the summary must report killed counts and the mutant cap:\n{stdout}"
  );
  assert!(
    survivor_lines(&stdout).is_empty(),
    "no surviving mutant may be named:\n{stdout}"
  );
}

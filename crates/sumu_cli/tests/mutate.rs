//! `sumu test --mutate` (ADR-0032): a weak test leaves surviving
//! mutants named with source locations and exits 1; a strong test
//! kills every mutant and exits 0; reruns name identical survivors.

use std::{
  env,
  fs,
  path::{Path, PathBuf},
  process::Command,
  time::{Duration, Instant},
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

/// Two identical literals on one line (`x + 2 * 2`): the `f(0) ==
/// f(0)` test is invariant under every mutant, so all survive —
/// including both `2` bumps, which must be distinguishable by
/// column (first `2` at column 34, second at column 38).
const IDENTICAL_LITERALS_WEAK: &str = "\
export fn f(x: Int) -> Int = x + 2 * 2\n\n\
#[test]\n\
fn weakIdentical() { inspect(f(0) == f(0), 'true') }\n";

/// A `+` inside a comment between the operands: the operator
/// mutant must edit the real `+`, not the comment (editing the
/// comment would leave the suite passing and falsely survive).
const COMMENT_BETWEEN_OPERANDS: &str = "\
export fn inc(x: Int) -> Int = x /* + */ + 1\n\n\
#[test]\n\
fn strongInc() {\n  inspect(inc(0), '1')\n  inspect(inc(41), '42')\n}\n";

/// A countdown whose literal `1 -> 0` mutant loops forever
/// (`i -= 0` never reaches the `while` exit): the mutant run must
/// be killed by the per-run timeout instead of hanging `--mutate`.
const LOOPING_MUTANT: &str = "\
export fn down(n: Int) -> Int {\n\
  let mut i = n\n\
  while i > 0 {\n\
    i -= 1\n\
  }\n\
  i\n\
}\n\n\
#[test]\n\
fn countsDown() { inspect(down(3), '0') }\n";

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
    survivors.iter().any(|line| line.contains("m.tg:1:36:")),
    "the survivor must carry the m.tg:<line>:<col> location of the `1` in `x + 1` (column 36):\n{stdout}"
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
fn mutate_identical_literals_on_one_line_have_distinguishable_survivors() {
  if !has_node() {
    eprintln!("skipping --mutate execution test: no node on PATH");
    return;
  }
  let dir = root("identical");
  write(&dir, "m.tg", IDENTICAL_LITERALS_WEAK);
  let src = dir.join("m.tg");

  let (status, stdout, stderr) = run_mutate(&dir, &src);
  assert_eq!(
    status, 1,
    "surviving mutants must exit 1, got:\n{stdout}\n{stderr}"
  );
  let bumps: Vec<&str> = survivor_lines(&stdout)
    .into_iter()
    .filter(|line| line.contains("integer literal 2 -> 0"))
    .collect();
  assert_eq!(
    bumps.len(),
    2,
    "both `2` literals must survive and be named:\n{stdout}"
  );
  assert_ne!(
    bumps[0], bumps[1],
    "the two survivors must differ:\n{stdout}"
  );
  assert!(
    bumps.iter().any(|line| line.contains("m.tg:1:34:")),
    "the first `2` survivor must carry column 34:\n{stdout}"
  );
  assert!(
    bumps.iter().any(|line| line.contains("m.tg:1:38:")),
    "the second `2` survivor must carry column 38:\n{stdout}"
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

#[test]
fn mutate_comment_between_operands_strong_test_reports_no_survivors() {
  if !has_node() {
    eprintln!("skipping --mutate execution test: no node on PATH");
    return;
  }
  let dir = root("comment");
  write(&dir, "m.tg", COMMENT_BETWEEN_OPERANDS);
  let src = dir.join("m.tg");

  let (status, stdout, stderr) = run_mutate(&dir, &src);
  assert_eq!(
    status, 0,
    "mutating the real `+` (not the comment) must be killed by the strong test, got:\n{stdout}\n{stderr}"
  );
  assert!(
    stdout.contains("no survivors") && survivor_lines(&stdout).is_empty(),
    "no survivor may be reported for the comment `+`:\n{stdout}"
  );
  assert!(
    stdout.contains("3 killed"),
    "both literal mutants and the real operator mutant must run and be killed:\n{stdout}"
  );
}

#[test]
fn mutate_looping_mutant_times_out_as_killed_within_bounded_time() {
  if !has_node() {
    eprintln!("skipping --mutate execution test: no node on PATH");
    return;
  }
  let dir = root("looping");
  write(&dir, "m.tg", LOOPING_MUTANT);
  let src = dir.join("m.tg");

  // The timeout path itself is the test: the `1 -> 0` countdown
  // mutant never terminates, so `--mutate` can only finish by
  // killing that run at the per-run timeout.
  let started = Instant::now();
  let (status, stdout, stderr) = run_mutate(&dir, &src);
  let elapsed = started.elapsed();
  assert!(
    elapsed < Duration::from_secs(30),
    "--mutate over a looping mutant must stay bounded, took {elapsed:?}:\n{stdout}\n{stderr}"
  );
  assert_eq!(
    status, 0,
    "a timed-out mutant counts as killed, so with every mutant killed the exit is 0, got:\n{stdout}\n{stderr}"
  );
  assert!(
    stdout.contains("timeout mutant:") && stdout.contains("by timeout"),
    "the timeout kill must be reported distinctly:\n{stdout}"
  );
  assert!(
    stdout.contains("timeout per mutant run"),
    "the summary must disclose the per-run timeout bound:\n{stdout}"
  );
  assert!(
    survivor_lines(&stdout).is_empty(),
    "the looping mutant is killed by timeout, not a survivor:\n{stdout}"
  );
}

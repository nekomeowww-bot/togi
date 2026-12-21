//! `sumu run --record/--replay <trace> <file>` (ADR-0007, row
//! 7.15): recording wraps the live `std` handlers and appends one
//! JSONL entry per intercepted `Random`/`Clock`/`Task.sleep` call;
//! replaying answers from the trace alone and reproduces stdout
//! byte-identically. Divergence (wrong call, exhausted trace,
//! unconsumed entries) fails loudly instead of fabricating values.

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
  let dir = env::temp_dir().join(format!(
    "togi-record-replay-test-{name}-{}",
    std::process::id()
  ));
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

fn run_sumu(dir: &Path, args: &[&str]) -> (i32, String, String) {
  let output = Command::new(bin())
    .current_dir(dir)
    .args(args)
    .output()
    .unwrap();
  (
    output.status.code().unwrap_or(-1),
    String::from_utf8_lossy(&output.stdout).into_owned(),
    String::from_utf8_lossy(&output.stderr).into_owned(),
  )
}

#[test]
fn record_then_replay_reproduces_stdout_byte_identically() {
  if !has_node() {
    eprintln!("skipping record/replay test: no node on PATH");
    return;
  }
  let dir = root("basic");
  write(&dir, "m.tg", "console.log(randomInt(0, 100))\n");
  let trace = dir.join("trace.jsonl");
  let trace_text = trace.to_string_lossy().into_owned();
  let prog = dir.join("m.tg");
  let prog_text = prog.to_string_lossy().into_owned();

  let (status, stdout, stderr) = run_sumu(&dir, &["run", "--record", &trace_text, &prog_text]);
  assert_eq!(status, 0, "recording run failed:\n{stdout}\n{stderr}");
  assert!(!stdout.trim().is_empty(), "recorded run printed nothing");
  let recorded = fs::read_to_string(&trace).expect("trace file was written");
  assert!(
    recorded.contains("randomInt") && recorded.contains("\"effect\":\"Random\""),
    "trace does not list the recorded call:\n{recorded}"
  );
  assert!(
    recorded.contains("\"args\":[0,100]"),
    "trace entry lacks the call args:\n{recorded}"
  );

  let (status, replay_stdout, stderr) =
    run_sumu(&dir, &["run", "--replay", &trace_text, &prog_text]);
  assert_eq!(status, 0, "replay run failed:\n{replay_stdout}\n{stderr}");
  assert_eq!(
    replay_stdout, stdout,
    "replay stdout differs from the recorded run"
  );
}

#[test]
fn record_replay_covers_clock_and_task_sleep_in_order() {
  if !has_node() {
    eprintln!("skipping record/replay test: no node on PATH");
    return;
  }
  let dir = root("clock-task");
  write(
    &dir,
    "m.tg",
    "export fn main2() -> () with Task + Random + Clock + Js {\n\
     \x20 sleep(10)\n\
     \x20 console.log(randomInt(0, 100))\n\
     \x20 console.log(now() > 0)\n\
     \x20 let xs = allMap([1, 2, 3], x => randomInt(0, x))\n\
     \x20 console.log(xs.length)\n\
     }\n\
     main2()\n",
  );
  let trace = dir.join("trace.jsonl");
  let trace_text = trace.to_string_lossy().into_owned();
  let prog = dir.join("m.tg");
  let prog_text = prog.to_string_lossy().into_owned();

  let (status, stdout, stderr) = run_sumu(&dir, &["run", "--record", &trace_text, &prog_text]);
  assert_eq!(status, 0, "recording run failed:\n{stdout}\n{stderr}");
  let recorded = fs::read_to_string(&trace).expect("trace file was written");
  let lines: Vec<&str> = recorded
    .lines()
    .filter(|line| !line.trim().is_empty())
    .collect();
  assert_eq!(lines.len(), 6, "expected 6 recorded calls:\n{recorded}");
  assert!(
    lines[0].contains("\"effect\":\"Task\""),
    "first call is Task.sleep:\n{recorded}"
  );
  assert!(
    lines[2].contains("\"effect\":\"Clock\""),
    "third call is Clock.now:\n{recorded}"
  );

  let (status, replay_stdout, stderr) =
    run_sumu(&dir, &["run", "--replay", &trace_text, &prog_text]);
  assert_eq!(status, 0, "replay run failed:\n{replay_stdout}\n{stderr}");
  assert_eq!(
    replay_stdout, stdout,
    "replay stdout differs from the recorded run"
  );
}

#[test]
fn replay_divergence_and_leftover_entries_fail_loudly() {
  if !has_node() {
    eprintln!("skipping record/replay test: no node on PATH");
    return;
  }
  let dir = root("divergence");
  write(
    &dir,
    "m.tg",
    "console.log(randomInt(0, 100))\nconsole.log(randomInt(0, 100))\n",
  );
  let trace = dir.join("trace.jsonl");
  let trace_text = trace.to_string_lossy().into_owned();
  let prog = dir.join("m.tg");
  let prog_text = prog.to_string_lossy().into_owned();
  let (status, _stdout, stderr) = run_sumu(&dir, &["run", "--record", &trace_text, &prog_text]);
  assert_eq!(status, 0, "recording run failed:\n{stderr}");

  // A program calling with different arguments than recorded.
  write(&dir, "other.tg", "console.log(randomInt(0, 999))\n");
  let other = dir.join("other.tg");
  let other_text = other.to_string_lossy().into_owned();
  let (status, _stdout, stderr) = run_sumu(&dir, &["run", "--replay", &trace_text, &other_text]);
  assert_ne!(status, 0, "divergent replay unexpectedly passed");
  assert!(
    stderr.contains("replay divergence"),
    "divergent replay must name the divergence, got:\n{stderr}"
  );

  // A program consuming fewer calls than recorded.
  write(&dir, "short.tg", "console.log(randomInt(0, 100))\n");
  let short = dir.join("short.tg");
  let short_text = short.to_string_lossy().into_owned();
  let (status, _stdout, stderr) = run_sumu(&dir, &["run", "--replay", &trace_text, &short_text]);
  assert_ne!(
    status, 0,
    "replay with leftover entries unexpectedly passed"
  );
  assert!(
    stderr.contains("replay divergence") && stderr.contains("unconsumed"),
    "leftover replay must report unconsumed entries, got:\n{stderr}"
  );
}

#[test]
fn replay_of_missing_trace_is_a_usage_error() {
  if !has_node() {
    eprintln!("skipping record/replay test: no node on PATH");
    return;
  }
  let dir = root("missing");
  write(&dir, "m.tg", "console.log(randomInt(0, 100))\n");
  let prog = dir.join("m.tg");
  let prog_text = prog.to_string_lossy().into_owned();
  let trace = dir.join("absent.jsonl");
  let trace_text = trace.to_string_lossy().into_owned();
  let (status, _stdout, stderr) = run_sumu(&dir, &["run", "--replay", &trace_text, &prog_text]);
  assert_eq!(
    status, 2,
    "missing trace must be a usage error, got:\n{stderr}"
  );
  assert!(
    stderr.contains("no such file"),
    "stderr must name the problem:\n{stderr}"
  );
}

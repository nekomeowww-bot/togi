//! `sumu build --watch` end-to-end: help advertises `--watch` and a
//! change under the target triggers a rebuild.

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
  let dir = env::temp_dir().join(format!("sumu-cli-watch-{name}-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).unwrap();
  dir
}

fn write(root: &Path, rel: &str, text: &str) {
  let path = root.join(rel);
  fs::create_dir_all(path.parent().unwrap()).unwrap();
  fs::write(path, text).unwrap();
}

#[test]
fn build_help_shows_watch() {
  let output = Command::new(bin())
    .args(["build", "--help"])
    .output()
    .unwrap();
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  assert!(output.status.success(), "build --help must succeed");
  assert!(
    stdout.contains("--watch"),
    "help must show --watch:\n{stdout}"
  );
}

#[test]
fn build_watch_rebuilds_on_change_and_exits_after_max_cycles() {
  let dir = root("watch");
  write(&dir, "src/main.tg", "console.log('v1')\n");
  let source = dir.join("src/main.tg");
  let writer = std::thread::spawn(move || {
    // Slack, not budget: `--max-cycles 1` below counts rebuilds, so
    // idle polls before this write must not consume it.
    std::thread::sleep(std::time::Duration::from_millis(400));
    fs::write(&source, "console.log('v2')\n").unwrap();
  });
  let output = Command::new(bin())
    .arg("build")
    .arg(&dir)
    .arg("--watch")
    .arg("--max-cycles")
    .arg("1")
    .output()
    .unwrap();
  writer.join().unwrap();
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
  assert_eq!(
    output.status.code(),
    Some(0),
    "watch with --max-cycles must exit cleanly: {stdout}\n{stderr}"
  );
  assert!(
    stdout.contains("watching"),
    "watch must announce itself:\n{stdout}"
  );
  assert!(
    stdout.contains("rebuilt"),
    "a change must trigger a rebuild:\n{stdout}"
  );
  let js = fs::read_to_string(dir.join("dist/main.js")).unwrap();
  assert!(
    js.contains("v2"),
    "dist must hold the rebuilt output:\n{js}"
  );
  assert!(!js.contains("v1"), "stale output must be gone:\n{js}");
}

#[test]
fn build_watch_rebuilds_on_second_inplace_overwrite() {
  let dir = root("watch-twice");
  write(&dir, "src/main.tg", "console.log('v1')\n");
  let source = dir.join("src/main.tg");
  let writer = std::thread::spawn(move || {
    // Slack, not budget (see above): this slow pace is the regression
    // case — under tick counting the watcher exited before v2 landed.
    // `--max-cycles 2` allows exactly the two rebuilds below.
    std::thread::sleep(std::time::Duration::from_millis(400));
    fs::write(&source, "console.log('v2')\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1000));
    fs::write(&source, "console.log('v3')\n").unwrap();
  });
  let output = Command::new(bin())
    .arg("build")
    .arg(&dir)
    .arg("--watch")
    .arg("--max-cycles")
    .arg("2")
    .output()
    .unwrap();
  writer.join().unwrap();
  let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
  let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
  assert_eq!(
    output.status.code(),
    Some(0),
    "watch with --max-cycles must exit cleanly: {stdout}\n{stderr}"
  );
  let js = fs::read_to_string(dir.join("dist/main.js")).unwrap();
  assert!(
    js.contains("v3"),
    "dist must hold the second in-place overwrite:\n{js}\n{stdout}\n{stderr}"
  );
  assert!(!js.contains("v1"), "stale output must be gone:\n{js}");
}

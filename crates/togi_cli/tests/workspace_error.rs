//! `togi build <dir>` with no `src/` directory: the error must explain
//! what to pass instead.

use std::{
  env,
  fs,
  path::{Path, PathBuf},
  process::Command,
};

fn bin() -> PathBuf {
  PathBuf::from(env!("CARGO_BIN_EXE_togi"))
}

fn root(name: &str) -> PathBuf {
  let dir = env::temp_dir().join(format!("togi-cli-workspace-{name}-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).unwrap();
  dir
}

fn write(root: &Path, rel: &str, text: &str) {
  let path = root.join(rel);
  fs::create_dir_all(path.parent().unwrap()).unwrap();
  fs::write(path, text).unwrap();
}

fn run_build(target: &Path) -> (i32, String, String) {
  let output = Command::new(bin())
    .arg("build")
    .arg(target)
    .output()
    .unwrap();
  (
    output.status.code().unwrap_or(-1),
    String::from_utf8_lossy(&output.stdout).into_owned(),
    String::from_utf8_lossy(&output.stderr).into_owned(),
  )
}

#[test]
fn build_src_dir_without_src_child_suggests_parent() {
  let dir = root("src-named");
  write(&dir, "src/main.tg", "fn main() -> Int = 1\n");
  let src = dir.join("src");
  let (status, _stdout, stderr) = run_build(&src);
  assert_eq!(status, 2, "missing src/ must exit 2: {stderr}");
  assert!(
    stderr.contains("has no src/ directory to build"),
    "{stderr}"
  );
  assert!(
    stderr.contains("pass a package root directory containing src/"),
    "{stderr}"
  );
  assert!(stderr.contains("or a single .tg/.tgx file"), "{stderr}");
  assert!(stderr.contains("looks like a src/ directory"), "{stderr}");
  assert!(
    stderr.contains(&format!(
      "pass its parent directory {} instead",
      dir.display()
    )),
    "{stderr}"
  );
}

#[test]
fn build_relative_src_dir_suggests_dot_parent() {
  let dir = root("relative-src");
  write(&dir, "src/main.tg", "fn main() -> Int = 1\n");
  // Invoke with the relative path `src` (parent is the empty path):
  // the suggestion must print `.`, not an empty string.
  let output = Command::new(bin())
    .arg("build")
    .arg("src")
    .current_dir(&dir)
    .output()
    .unwrap();
  let status = output.status.code().unwrap_or(-1);
  let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
  assert_eq!(status, 2, "missing src/ must exit 2: {stderr}");
  assert!(
    stderr.contains("pass its parent directory . instead"),
    "relative src must suggest '.' as parent, got:\n{stderr}"
  );
  assert!(
    !stderr.contains("directory  instead"),
    "parent must not be printed as an empty string, got:\n{stderr}"
  );
}

#[test]
fn build_plain_dir_without_src_explains_expected_argument() {
  let dir = root("plain");
  write(&dir, "main.tg", "fn main() -> Int = 1\n");
  let (status, _stdout, stderr) = run_build(&dir);
  assert_eq!(status, 2, "missing src/ must exit 2: {stderr}");
  assert!(
    stderr.contains("pass a package root directory containing src/"),
    "{stderr}"
  );
  assert!(stderr.contains("or a single .tg/.tgx file"), "{stderr}");
}

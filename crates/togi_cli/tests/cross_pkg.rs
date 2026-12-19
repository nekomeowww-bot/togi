//! Cross-package bare imports (ADR-0028, ADR-0031): a togi dep's
//! emitted `.d.ts` `@togi` interface gives its functions real types
//! and effect rows; a package's `exports` field blocks subpaths it
//! does not export.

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
  let dir = env::temp_dir().join(format!("togi-cli-cross-pkg-{name}-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).unwrap();
  dir
}

fn write(root: &Path, rel: &str, text: &str) {
  let path = root.join(rel);
  fs::create_dir_all(path.parent().unwrap()).unwrap();
  fs::write(path, text).unwrap();
}

fn run_togi(dir: &Path, verb: &str, arg: &str) -> (i32, String, String) {
  let output = Command::new(bin())
    .arg(verb)
    .arg(dir.join(arg))
    .output()
    .unwrap();
  (
    output.status.code().unwrap_or(-1),
    String::from_utf8_lossy(&output.stdout).into_owned(),
    String::from_utf8_lossy(&output.stderr).into_owned(),
  )
}

/// Builds a tiny togi dep (`double`) and installs the result as
/// `node_modules/dep-togi` in `app` with a `types`-rooted `exports`.
fn install_dep_togi(app: &Path) {
  let dep = app.parent().unwrap().join("cross-pkg-dep-src");
  let _ = fs::remove_dir_all(&dep);
  fs::create_dir_all(dep.join("src")).unwrap();
  write(
    &dep,
    "src/lib.tg",
    "export fn double(x: Int) -> Int = x * 2\n",
  );
  let (status, stdout, stderr) = run_togi(&dep, "build", ".");
  assert_eq!(status, 0, "dep build must pass: {stdout}\n{stderr}");
  let dts = fs::read_to_string(dep.join("dist/lib.d.ts"))
    .unwrap_or_else(|_| panic!("dep .d.ts missing: {}", dep.join("dist/lib.d.ts").display()));
  assert!(
    dts.contains("@togi-interface") && dts.contains("@togi fn double"),
    "dep .d.ts must carry the @togi interface:\n{dts}"
  );
  write(
    app,
    "node_modules/dep-togi/package.json",
    "{\n  \"name\": \"dep-togi\",\n  \"exports\": {\n    \".\": {\n      \"types\": \"./dist/index.d.ts\",\n      \"import\": \"./dist/index.js\"\n    }\n  }\n}\n",
  );
  write(app, "node_modules/dep-togi/dist/index.d.ts", &dts);
  write(
    app,
    "node_modules/dep-togi/dist/index.js",
    "export function double(x) { return x * 2; }\n",
  );
}

#[test]
fn cross_pkg_togi_interface_types_and_pure_row() {
  let app = root("iface");
  install_dep_togi(&app);

  // Pure (no `with Js`): `double` has an empty effect row.
  write(
    &app,
    "good.tg",
    "import { double } from 'dep-togi'\n\nexport fn good() -> Int = double(21)\n",
  );
  let (status, _stdout, stderr) = run_togi(&app, "check", "good.tg");
  assert_eq!(
    status, 0,
    "double(21) must pass with no Js effect: {stderr}"
  );

  write(
    &app,
    "bad.tg",
    "import { double } from 'dep-togi'\n\nexport fn bad() -> Int = double('oops')\n",
  );
  let (status, _stdout, stderr) = run_togi(&app, "check", "bad.tg");
  assert_eq!(status, 1, "double('oops') must be rejected: {stderr}");
  assert!(
    stderr.contains("togi/type-mismatch"),
    "stderr must name the type mismatch: {stderr}"
  );
}

#[test]
fn cross_pkg_exports_boundary_blocks_unexported_subpath() {
  let dir = root("exports");
  write(
    &dir,
    "node_modules/encap/package.json",
    "{\n  \"name\": \"encap\",\n  \"exports\": { \".\": \"./index.js\" }\n}\n",
  );
  write(&dir, "node_modules/encap/index.js", "export const x = 1;\n");
  write(
    &dir,
    "node_modules/encap/dist/secret.js",
    "export const secret = 1;\n",
  );
  write(
    &dir,
    "main.tg",
    "import { secret } from 'encap/dist/secret.js'\n\nconsole.log(secret)\n",
  );
  let (status, _stdout, stderr) = run_togi(&dir, "check", "main.tg");
  assert_eq!(
    status, 1,
    "an unexported subpath must be rejected: {stderr}"
  );
  assert!(
    stderr.contains("togi/unresolved-module") && stderr.contains("package.json"),
    "stderr must name the exports boundary: {stderr}"
  );
  assert!(
    stderr.contains("./dist/secret.js") && stderr.contains("encap"),
    "stderr must name the blocked subpath and package: {stderr}"
  );
}

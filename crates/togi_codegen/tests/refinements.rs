//! Refinement types (ADR-0029): `Int where 0 <= self` guards throw
//! `new Error("refinement violation: …")` at runtime (entry for
//! parameters, return for return types), directly or through a `type`
//! alias; functions without refinements emit unchanged. Also covers
//! `#[allow(...)]` suppressions compiling cleanly (ADR-0002).

use std::{env, fs, path::PathBuf, process::Command};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

fn module(name: &str, source: &str) -> (Database, Package, SourceFile) {
  let db = Database::default();
  let file = SourceFile::new(&db, name.to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  (db, package, file)
}

fn emit(name: &str, source: &str) -> String {
  let (db, package, file) = module(name, source);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    diagnostics.is_empty(),
    "{name} must compile cleanly, got:\n{}",
    diagnostics
      .iter()
      .map(|d| d.render(name, source))
      .collect::<String>()
  );
  togi_codegen::emit_js(&db, package, file)
    .code
    .unwrap_or_else(|| panic!("{name} must emit code"))
}

fn node() -> Option<PathBuf> {
  let paths = env::var_os("PATH")?;
  env::split_paths(&paths)
    .map(|dir| dir.join("node"))
    .find(|candidate| candidate.is_file())
}

fn run_with_node(test: &str, code: &str, driver: &str) -> Option<String> {
  let node = node()?;
  let dir = env::temp_dir().join(format!("togi-refinements-{test}-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  fs::create_dir_all(&dir).unwrap();
  fs::write(dir.join("package.json"), "{\"type\":\"module\"}\n").unwrap();
  fs::write(dir.join("main.js"), code).unwrap();
  fs::write(dir.join("driver.mjs"), driver).unwrap();
  let output = Command::new(node)
    .arg("driver.mjs")
    .current_dir(&dir)
    .output()
    .unwrap();
  Some(
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr),
  )
}

const SOURCE: &str = "\
export type Count = Int where 0 <= self\n\
export fn requirePositive(x: Int where 0 <= self) -> Int = x + 1\n\
export fn double(c: Count) -> Count = c * 2\n\
export fn make() -> Int where 0 <= self = 0 - 1\n\
export fn plain(x: Int) -> Int = x\n";

#[test]
fn refinements_guard_parameters_and_returns_at_runtime() {
  let code = emit("refinements.tg", SOURCE);
  assert!(
    code.contains("refinement violation"),
    "refined functions emit runtime guards:\n{code}"
  );
  let Some(out) = run_with_node(
    "guards",
    &code,
    "\
import { requirePositive, double, make, plain } from './main.js'\n\
console.log(requirePositive(1))\n\
console.log(double(3))\n\
console.log(plain(-5))\n\
for (const call of [() => requirePositive(-1), () => double(-1), () => make()]) {\n\
  try { call(); console.log('NO THROW') } catch (error) { console.log(String(error)) }\n\
}\n",
  ) else {
    return;
  };
  assert!(
    out.contains("2\n6\n-5\n") && !out.contains("NO THROW"),
    "passing calls run and every violated guard throws:\n{out}"
  );
  assert_eq!(
    out.matches("refinement violation").count(),
    3,
    "all three violations report as refinement violations:\n{out}"
  );
}

#[test]
fn functions_without_refinements_emit_no_guards() {
  let code = emit("plain.tg", "export fn plain(x: Int) -> Int = x + 1\n");
  assert!(
    !code.contains("refinement violation"),
    "no refinement type means zero output change:\n{code}"
  );
}

#[test]
fn allow_suppressions_compile_cleanly() {
  let source = "\
#[allow('sumu/no-unwrap', reason: 'checked above')]\n\
export fn first(opt: Option<Int>) -> Int = opt.unwrap()\n\
#[allow('sumu/naming', reason: 'legacy')]\n\
export struct Legacy { x: Int }\n\
#[allow('sumu/naming', reason: 'legacy')]\n\
export type LegacyAlias = Int\n\
#[allow('sumu/naming', reason: 'legacy')]\n\
export enum LegacyEnum { #[allow('sumu/naming', reason: 'legacy')] A }\n";
  let code = emit("allow.tg", source);
  assert!(
    code.contains("function first"),
    "the suppressed function still emits:\n{code}"
  );
}

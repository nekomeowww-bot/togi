//! P0-1: effect-polymorphic higher-order functions (`with e`) called
//! with a `ctl` callback must not leak unstarted generators. The same
//! `mapEff` runs with a `ctl` callback inside a `handle` (abort and
//! resumed paths), a pure callback from plain code, and a `fn`-effect
//! callback inside a `fn` handler — all under node.

use std::{env, fs, path::PathBuf, process::Command};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

fn node_path() -> PathBuf {
  if let Some(paths) = env::var_os("PATH") {
    for dir in env::split_paths(&paths) {
      let candidate = dir.join("node");
      if candidate.is_file() {
        return candidate;
      }
    }
  }
  panic!("node is not on PATH: install Node.js or run through the nix dev shell (`nix develop`)");
}

fn rendered(diagnostics: &[togi_db::Diagnostic], name: &str, source: &str) -> String {
  diagnostics
    .iter()
    .map(|diagnostic| diagnostic.render(name, source))
    .collect()
}

fn compile_and_run(case: &str, source: &str) -> (String, String) {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    diagnostics.is_empty(),
    "{case} must compile cleanly, got:\n{}",
    rendered(&diagnostics, "main.tg", source)
  );
  let emitted = togi_codegen::emit_js(&db, package, file);
  let code = emitted
    .code
    .unwrap_or_else(|| panic!("{case} must emit code"));
  let source_map = emitted.source_map.expect("emission includes a source map");

  let dir = env::temp_dir().join(format!("togi-poly-ctl-{}-{case}", std::process::id()));
  fs::create_dir_all(&dir).unwrap();
  fs::write(dir.join("package.json"), "{\"type\":\"module\"}\n").unwrap();
  let js_path = dir.join("main.js");
  fs::write(&js_path, &code).unwrap();
  fs::write(dir.join("main.js.map"), &source_map).unwrap();
  let output = Command::new(node_path()).arg(&js_path).output().unwrap();
  assert!(
    output.status.success(),
    "{case}: node must run the emitted JavaScript, stderr:\n{}",
    String::from_utf8_lossy(&output.stderr)
  );
  (
    code,
    String::from_utf8(output.stdout).expect("node stdout is UTF-8"),
  )
}

const SOURCE: &str = "\
effect Fail {
  ctl fail(msg: String) -> Never
  ctl ask() -> Int
}

effect Log {
  fn log(message: String) -> ()
}

fn mapEff<A, B, e>(xs: Array<A>, f: fn(A) -> B with e) -> Array<B> with e {
  let mut out: Array<B> = []
  for x in xs {
    out.push(f(x))
  }
  out
}

fn check(n: Int) -> Int with Fail {
  if n < 0 {
    Fail::fail('neg {n}')
  } else {
    n * 10
  }
}

fn askOr(n: Int) -> Int with Fail {
  if n < 0 {
    ask()
  } else {
    n * 10
  }
}

console.log(JSON.stringify(handle mapEff([-1, 2], check) {
  fail(msg) => {
    console.log('failed: {msg}')
    [-1]
  }
  ask() => resume(0)
}))

console.log(JSON.stringify(handle mapEff([2, -1], askOr) {
  ask() => resume(99)
  fail(_) => [-1]
}))

console.log(JSON.stringify(mapEff([1, 2, 3], x => x * 2)))

console.log(JSON.stringify(handle mapEff([1, 2], x => {
  log('got {x}')
  x * 3
}) {
  log(message) => {
    console.log('LOG: {message}')
  }
}))
";

#[test]
fn poly_ctl_abort_resume_pure_and_fn_log() {
  let (code, stdout) = compile_and_run("main", SOURCE);
  assert_eq!(
    stdout, "failed: neg -1\n[-1]\n[20,99]\n[2,4,6]\nLOG: got 1\nLOG: got 2\n[3,6]\n",
    "abort, resumed, pure and Log instantiations of mapEff"
  );
  assert!(
    code.contains("function* mapEff"),
    "the polymorphic function must emit as a generator, got:\n{code}"
  );
  assert!(
    code.contains("typeof _togi_poly.next === 'function'"),
    "the var-row callee must be runtime-checked, got:\n{code}"
  );
  assert!(
    code.contains(".next().value"),
    "the pure call site must drive the generator, got:\n{code}"
  );
  assert!(
    !stdout.contains("undefined::undefined"),
    "no leaked generator may reach the ctl trampoline, got:\n{stdout}"
  );
}

/// A polymorphic caller (`with e` calling `mapEff`) instantiated with
/// a `ctl` callback: the inner call delegates inside the outer
/// generator.
#[test]
fn poly_nested_caller_with_ctl_callback() {
  let source = format!(
    "{SOURCE_PREFIX}\
fn twice<A, B, e>(xs: Array<A>, f: fn(A) -> B with e) -> Array<B> with e =
  mapEff(xs, f)

console.log(JSON.stringify(handle twice([2, -1], askOr) {{
  ask() => resume(7)
  fail(_) => [-1]
}}))

console.log(JSON.stringify(twice([1, 2], x => x + 1)))
"
  );
  let (_code, stdout) = compile_and_run("nested", &source);
  assert_eq!(stdout, "[20,7]\n[2,3]\n", "nested polymorphic caller");
}

const SOURCE_PREFIX: &str = "\
effect Fail {
  ctl fail(msg: String) -> Never
  ctl ask() -> Int
}

fn mapEff<A, B, e>(xs: Array<A>, f: fn(A) -> B with e) -> Array<B> with e {
  let mut out: Array<B> = []
  for x in xs {
    out.push(f(x))
  }
  out
}

fn askOr(n: Int) -> Int with Fail {
  if n < 0 {
    ask()
  } else {
    n * 10
  }
}

";

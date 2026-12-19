use salsa::Setter as _;
use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

use super::{
  super::{dump_types, infer_body},
  check,
  diagnostics_of,
};
use crate::signatures::item_signature;

#[test]
fn non_exhaustive_match_lists_missing_variants() {
  let diagnostics = check(
    "enum Shape {\n  Circle { radius: Number },\n  Rect { width: Number, height: Number },\n  Empty,\n}\n\nfn area(shape: Shape) -> Number = match shape {\n  Circle { radius } => radius\n}\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/non-exhaustive-match")
        && d.contains("`Rect { .. }`")
        && d.contains("`Empty`")),
    "{diagnostics:?}"
  );
}

#[test]
fn wrong_argument_names_the_parameter() {
  let diagnostics =
    check("fn greet(name: String) -> String = 'hi {name}'\n\nconsole.log(greet(42))\n");
  assert!(
    diagnostics.iter().any(|d| d.contains("togi/type-mismatch")
      && d.contains("expected String, found Int")
      && d.contains("parameter `name` of `greet`")),
    "{diagnostics:?}"
  );
}

#[test]
fn missing_and_unknown_fields_are_named() {
  // A constructor call omitting a required field: the error
  // names the field and shows the full construction.
  let diagnostics =
    check("struct User { name: String, age: Int }\n\nlet user = User { name: 'Ada' }\n");
  assert!(
    diagnostics.iter().any(|d| d.contains("togi/no-field")
      && d.contains("missing field `age`")
      && d.contains("User { name: …, age: … }")),
    "{diagnostics:?}"
  );
  // A record literal missing a declared field.
  let diagnostics = check(
    "fn greet(user: { name: String, age: Int }) -> String = user.name\n\nlet x = greet({ name: 'Ada' })\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/no-field") && d.contains("missing field `age`")),
    "{diagnostics:?}"
  );
  // A misspelled field access names the fields that exist
  // (and suggests the intended one when it is close).
  let diagnostics = check(
    "struct User { name: String, age: Int }\n\nlet user = User { name: 'Ada', age: 36 }\nconsole.log(user.naem)\n",
  );
  assert!(
    diagnostics.iter().any(|d| d.contains("togi/no-field")
      && d.contains("has no field `naem`")
      && d.contains("its fields are `name`, `age`")),
    "{diagnostics:?}"
  );
  let diagnostics = check(
    "struct User { name: String, age: Int }\n\nlet user = User { name: 'Ada', age: 36 }\nconsole.log(user.nam)\n",
  );
  assert!(
    diagnostics.iter().any(|d| d.contains("togi/no-field")
      && d.contains("has no field `nam`")
      && d.contains("did you mean `name`")),
    "{diagnostics:?}"
  );
}

#[test]
fn propagate_in_a_plain_function_says_how_to_handle_it() {
  let diagnostics =
    check("fn load(result: Result<Int, String>) -> Int {\n  let value = result?\n  value\n}\n");
  assert!(
    diagnostics.iter().any(|d| d.contains("togi/type-mismatch")
      && d.contains("must return a Result")
      && d.contains("handle the error here")),
    "{diagnostics:?}"
  );
  let diagnostics = check("fn load(opt: Option<Int>) -> Int {\n  let value = opt?\n  value\n}\n");
  assert!(
    diagnostics.iter().any(|d| d.contains("togi/type-mismatch")
      && d.contains("must return an Option")
      && d.contains("handle the absent case here")),
    "{diagnostics:?}"
  );
}

#[test]
fn guarded_arm_does_not_cover_and_unknown_needs_a_catch_all() {
  // A guarded arm never counts towards coverage: `true` is still
  // missing here.
  let diagnostics = check(
    "fn f(flag: Bool) -> String = match flag {\n  v if v == true => 'on'\n  false => 'off'\n}\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/non-exhaustive-match") && d.contains("`true`")),
    "{diagnostics:?}"
  );
  // An `Unknown` subject needs a catch-all arm (`_`).
  let diagnostics = check(
    "fn f(value: Unknown) -> String = match value {\n  Ok(v) => 'ok'\n  Err(e) => 'err'\n}\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/non-exhaustive-match") && d.contains("`_`")),
    "{diagnostics:?}"
  );
  let diagnostics =
    check("fn f(value: Unknown) -> String = match value {\n  Ok(v) => 'ok'\n  _ => 'other'\n}\n");
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn unreachable_arm_is_a_warning() {
  let diagnostics = diagnostics_of(
    "fn f(flag: Bool) -> String = match flag {\n  true => 'on'\n  false => 'off'\n  _ => 'other'\n}\n",
  );
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  assert_eq!(diagnostics[0].code(), "togi/unreachable-arm");
  assert!(diagnostics[0].is_warning(), "{diagnostics:?}");
}

#[test]
fn shared_variant_names_resolve_by_expected_type() {
  let source = "enum Shape {\n  Circle { radius: Number },\n}\n\nenum Coin {\n  Circle { label: String },\n}\n\nfn takeShape(shape: Shape) -> Shape = shape\n\nfn takeCoin(coin: Coin) -> Coin = coin\n\nlet a = takeShape(Circle { radius: 1 })\n\nlet b = takeCoin(Circle { label: 'x' })\n";
  let diagnostics = check(source);
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  // Without an expected type the same name is ambiguous.
  let diagnostics = check(
    "enum Shape {\n  Circle { radius: Number },\n}\n\nenum Coin {\n  Circle { label: String },\n}\n\nconsole.log(Circle { radius: 1 })\n",
  );
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/ambiguous-variant")),
    "{diagnostics:?}"
  );
}

#[test]
fn generic_call_infers_the_argument_type() {
  let source = "fn id<T>(x: T) -> T = x\n\nlet picked = id('a')\n";
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let dump = dump_types(&db, package, file);
  assert!(dump.contains("let picked: String"), "{dump}");
}

#[test]
fn dump_shows_inferred_types() {
  let source = "fn double(x: Int) = x * 2\n\nlet y: Int = double(21)\n";
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let dump = dump_types(&db, package, file);
  assert!(dump.contains("fn double(x: Int) -> Int"), "{dump}");
  assert!(dump.contains("let y: Int"), "{dump}");
}

#[test]
fn iterator_members_return_extern_not_array() {
  // `Array`/`Set` `keys`/`values`/`entries` return JavaScript
  // iterators at runtime, so they must not be typed `Array<…>`
  // (the `Map` precedent): honestly `Extern`.
  let source = "\
let xs = [1, 2]\n\
let ks = xs.keys()\n\
let vs = xs.values()\n\
let es = xs.entries()\n\
let seen: Set<Int> = Set::new()\n\
let sk = seen.keys()\n\
let sv = seen.values()\n\
let se = seen.entries()\n";
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let dump = dump_types(&db, package, file);
  for name in ["ks", "vs", "es", "sk", "sv", "se"] {
    assert!(
      dump.contains(&format!("let {name}: Extern")),
      "{name} must be Extern (a JS iterator), got:\n{dump}"
    );
    assert!(
      !dump.contains(&format!("let {name}: Array")),
      "{name} must not be typed Array, got:\n{dump}"
    );
  }
}

#[test]
fn native_collection_members_type_without_extern() {
  // The expanded `Array`/`String`/`Map`/`Set` member table, the
  // `Map::new()`/`Set::new()` constructors (turbofish included),
  // `new Map()`/`new Set()`, and ranges as values: none of these
  // may leak `Extern` (which would also perform a spurious `Js`).
  let source = r"
fn collections(xs: Array<Int>, words: Array<Array<Int>>, text: String) -> String {
let a = xs.flatMap(x => [x, x])
let b = words.flat()
let c = xs.findIndex(x => x > 2)
let d = xs.findLast(x => x > 2)
let e = xs.reduce((acc, x) => acc + x, 0)
let f = xs.reduceRight((acc, x) => acc + x, 0)
let g = xs.slice(1)
let h = xs.slice()
let i = xs.join()
let j = xs.some(x => x > 0)
let k = xs.every(x => x > 0)
let l = xs.sort((p, q) => p - q)
let m = xs.sort()
let n = xs.toSorted((p, q) => p - q)
let o = xs.concat([9])
let p = xs.includes(2)
let q = xs.indexOf(2)
let r = xs.reverse()
let s = xs.toReversed()
let t = xs.at(0)
let u = text.replaceAll('a', 'A')
let v = text.replace('a', 'A')
let w = text.trimStart()
let x1 = text.trimEnd()
let x2 = text.repeat(2)
let x3 = text.substring(0, 2)
let x4 = text.slice(1)
let x5 = text.charAt(0)
let x6 = text.charCodeAt(0)
let x7 = text.split(',')
let x8 = text.startsWith('a')
let x9 = text.endsWith('a')
let x10 = text.includes('a')
let x11 = text.indexOf('a')
let x12 = text.toLowerCase()
let x13 = text.toUpperCase()
let x14 = text.padStart(5, '0')
let x15 = text.padEnd(5, '0')
'{a.length} {b.length} {c} {d.unwrapOr(0)} {e} {f} {g.length} {h.length} {i} {j} {k} {l.length} {m.length} {n.length} {o.length} {p} {q} {r.length} {s.length} {t.unwrapOr(0)} {u} {v} {w} {x1} {x2} {x3} {x4} {x5} {x6} {x7.length} {x8} {x9} {x10} {x11} {x12} {x13} {x14} {x15}'
}

fn maps() -> String {
let counts: Map<String, Int> = Map::new()
counts.set('a', 1)
let hasA = counts.has('a')
let size1 = counts.size
let gone = counts.delete('a')
counts.clear()
let seen: Set<String> = Set::new()
seen.add('x')
let hasX = seen.has('x')
let size2 = seen.size
let gone2 = seen.delete('x')
seen.clear()
let turbo: Map<String, Int> = Map::new::<String, Int>()
turbo.set('x', 2)
let turboSet: Set<Int> = Set::new::<Int>()
turboSet.add(3)
let freshMap = new Map()
freshMap.set(1, 'one')
let freshSet = new Set()
freshSet.add('y')
'{hasA} {size1} {gone} {counts.size} {hasX} {size2} {gone2} {seen.size} {turbo.get('x').unwrapOr(0)} {turboSet.has(3)} {freshMap.get(1).unwrapOr('?')} {freshSet.has('y')}'
}

fn ranges(n: Int) -> Array<Int> {
let asc = 0..n
let inc = (1..=n).filter(x => x % 2 == 0)
let total = asc.reduce((acc, x) => acc + x, 0)
let piped = (0..3) |> xs => xs.map(x => x + total)
if (5..2).length == 0 { piped } else { inc }
}
";
  let diagnostics = check(source);
  assert!(diagnostics.is_empty(), "{diagnostics:?}");
  let db = Database::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let dump = dump_types(&db, package, file);
  assert!(!dump.contains("Extern"), "{dump}");
  assert!(dump.contains("let freshMap: Map<Int, String>"), "{dump}");
  assert!(dump.contains("let asc: Array<Int>"), "{dump}");
  assert!(dump.contains("let l: Array<Int>"), "{dump}");
  assert!(dump.contains("let b: Array<Int>"), "{dump}");
}

#[test]
fn range_value_needs_int_bounds() {
  let diagnostics = check("let r = 'a'..3\n");
  assert!(
    diagnostics.iter().any(|d| d.contains("togi/int-expected")),
    "{diagnostics:?}"
  );
}

#[test]
fn builtin_new_turbofish_arity_is_checked() {
  let diagnostics = check("let m: Map<String, Int> = Map::new::<String>()\n");
  assert!(
    diagnostics
      .iter()
      .any(|d| d.contains("togi/type-mismatch") && d.contains("expected 2 type arguments")),
    "{diagnostics:?}"
  );
}

/// A database that records salsa events, for the incrementality test.
#[salsa::db]
#[derive(Clone)]
struct EventDatabase {
  storage: salsa::Storage<Self>,
  log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl Default for EventDatabase {
  fn default() -> Self {
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    Self {
      storage: salsa::Storage::new(Some(Box::new({
        let log = log.clone();
        move |event| {
          log
            .lock()
            .expect("log lock")
            .push(format!("{:?}", event.kind));
        }
      }))),
      log,
    }
  }
}

#[salsa::db]
impl togi_db::Db for EventDatabase {}

#[salsa::db]
impl salsa::Database for EventDatabase {}

impl EventDatabase {
  fn clear_log(&self) {
    self.log.lock().expect("log lock").clear();
  }

  fn will_execute(&self) -> Vec<String> {
    self
      .log
      .lock()
      .expect("log lock")
      .iter()
      .filter(|entry| entry.contains("WillExecute"))
      .cloned()
      .collect()
  }
}

#[test]
fn body_edit_does_not_reexecute_other_signatures_or_bodies() {
  let source = "fn first(x: Int) -> Int = x + 1\n\nfn second(y: Int) -> Int = y + 2\n";
  let mut db = EventDatabase::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let tree = togi_hir::module_item_tree(&db, file);
  let first = tree.items[0].id();
  let second = tree.items[1].id();
  assert_eq!(item_signature(&db, package, file, first).name, "first");
  let _ = infer_body(&db, package, file, first);
  assert_eq!(item_signature(&db, package, file, second).name, "second");

  db.clear_log();
  file
    .set_text(&mut db)
    .to("fn first(x: Int) -> Int = x + 1\n\nfn second(y: Int) -> Int = y + 3\n".to_owned());

  assert_eq!(item_signature(&db, package, file, first).name, "first");
  let _ = infer_body(&db, package, file, first);
  let executed = db.will_execute();
  // Neither signature query re-executes (the plain queries read only
  // the position-free item tree, which a body edit leaves equal), and
  // inferring the untouched first body does not re-execute either.
  assert!(
    !executed
      .iter()
      .any(|entry| entry.contains("item_signature")),
    "a signature query re-executed after a body edit: {executed:?}"
  );
  assert!(
    !executed.iter().any(|entry| entry.contains("infer_body")),
    "infer_body re-executed for the untouched item after a body edit: {executed:?}"
  );
}

#[test]
fn private_body_edit_with_unchanged_return_reruns_no_other_body() {
  // `outer` sees `inner`'s inferred return type through
  // `fn_return_type`; editing `inner`'s body without changing that
  // type must not re-run `outer`'s inference (ticket 02).
  let source = "fn inner(x: Int) = x + 1\n\nfn outer(y: Int) -> Int = inner(y) * 2\n";
  let mut db = EventDatabase::default();
  let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let tree = togi_hir::module_item_tree(&db, file);
  let inner = tree.items[0].id();
  let outer = tree.items[1].id();
  let _ = infer_body(&db, package, file, inner);
  let _ = infer_body(&db, package, file, outer);

  db.clear_log();
  file
    .set_text(&mut db)
    .to("fn inner(x: Int) = x + 2\n\nfn outer(y: Int) -> Int = inner(y) * 2\n".to_owned());

  let _ = infer_body(&db, package, file, outer);
  let executed = db.will_execute();
  let infer_executions = executed
    .iter()
    .filter(|entry| entry.contains("infer_body"))
    .count();
  assert_eq!(
    infer_executions, 1,
    "only inner's body should re-run after its edit (outer's inferred input is unchanged): \
     {executed:?}"
  );
}

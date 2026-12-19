use std::sync::atomic::{AtomicU32, Ordering};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

use super::{EXTERN_TYPE_ERROR_CODE, check_module_externs};

/// Runs the extern shadow check over a one-file module in a fresh
/// temporary project root (bundled TS libs only).
fn check(source: &str) -> Vec<togi_db::Diagnostic> {
  static COUNTER: AtomicU32 = AtomicU32::new(0);
  let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
  let root = std::env::temp_dir().join(format!(
    "togi-dts-extern-test-{}-{unique}",
    std::process::id()
  ));
  let _ = std::fs::remove_dir_all(&root);
  std::fs::create_dir_all(&root).expect("create temp project root");
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let diagnostics = check_module_externs(&db, package, file, &root);
  let _ = std::fs::remove_dir_all(&root);
  diagnostics
}

#[test]
fn promise_then_callback_param_is_contextually_typed() {
  // `x` is inferred `number` from `Promise<number>.then`, so
  // `x.toUpperCase()` is a TS2339 extern-type-error, mapped once.
  let diagnostics = check("Promise.resolve(1).then(x => x.toUpperCase())\n");
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  let diagnostic = &diagnostics[0];
  assert_eq!(diagnostic.code(), EXTERN_TYPE_ERROR_CODE);
  assert!(
    diagnostic.message().contains("TS2339"),
    "expected TS2339, got {}",
    diagnostic.message()
  );
  assert!(
    diagnostic.message().contains("toUpperCase"),
    "expected the member name in the message, got {}",
    diagnostic.message()
  );

  // The same body over `Promise<string>` checks cleanly.
  let diagnostics = check("Promise.resolve('hi').then(x => x.toUpperCase())\n");
  assert!(
    diagnostics.is_empty(),
    "string callback must pass, got {diagnostics:?}"
  );
}

/// Runs the shadow check over a `.tgx` file in a temp project root
/// carrying a minimal mocked JSX type environment: a `@types/react`
/// with a global `JSX.IntrinsicElements` (`mesh`/`meshStandardMaterial`
/// a la R3F), `jsx: "preserve"` in tsconfig, and a sibling
/// `external.d.ts` exporting `ExternalButton`.
fn check_tgx(source: &str) -> Vec<togi_db::Diagnostic> {
  check_tgx_in(source, true)
}

fn check_tgx_plain(source: &str) -> Vec<togi_db::Diagnostic> {
  check_tgx_in(source, false)
}

fn check_tgx_extends(source: &str) -> Vec<togi_db::Diagnostic> {
  check_tgx_mode(source, true, true)
}

fn check_tgx_in(source: &str, mock_jsx: bool) -> Vec<togi_db::Diagnostic> {
  check_tgx_mode(source, mock_jsx, false)
}

fn check_tgx_mode(source: &str, mock_jsx: bool, via_extends: bool) -> Vec<togi_db::Diagnostic> {
  static COUNTER: AtomicU32 = AtomicU32::new(0);
  let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
  let root = std::env::temp_dir().join(format!(
    "togi-dts-extern-jsx-test-{}-{unique}",
    std::process::id()
  ));
  let _ = std::fs::remove_dir_all(&root);
  std::fs::create_dir_all(&root).expect("create temp project root");
  if mock_jsx {
    let types_dir = root.join("node_modules/@types/react");
    std::fs::create_dir_all(&types_dir).expect("create @types/react");
    std::fs::write(
      types_dir.join("index.d.ts"),
      "declare global {\n\
         namespace JSX {\n\
           interface Element {}\n\
           interface ElementClass {}\n\
           type ElementType = string | ((props: any) => Element);\n\
           interface IntrinsicElements {\n\
             mesh: { position?: [number, number, number]; children?: any };\n\
             meshStandardMaterial: { color?: string; children?: any };\n\
             div: { className?: string; children?: any };\n\
             span: { children?: any };\n\
           }\n\
           type LibraryManagedAttributes<C, P> = P;\n\
         }\n\
       }\n\
       export {};\n",
    )
    .expect("write jsx types");
    if via_extends {
      std::fs::write(
        root.join("tsconfig.base.json"),
        "{\"compilerOptions\":{\"jsx\":\"preserve\",\"jsxImportSource\":\"react\",\
         \"types\":[\"react\"]}}\n",
      )
      .expect("write tsconfig.base.json");
      std::fs::write(
        root.join("tsconfig.json"),
        "{\"extends\":\"./tsconfig.base.json\"}\n",
      )
      .expect("write tsconfig.json");
    } else {
      std::fs::write(
        root.join("tsconfig.json"),
        "{\"compilerOptions\":{\"jsx\":\"preserve\",\"types\":[\"react\"]}}\n",
      )
      .expect("write tsconfig");
    }
    std::fs::write(
      root.join("external.d.ts"),
      "export declare function ExternalButton(props: { label: string }): JSX.Element;\n\
       export declare function For<T>(props: { each: T[]; children: (item: T) => JSX.Element }): JSX.Element;\n",
    )
    .expect("write external.d.ts");
  }
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tgx".to_owned(), source.to_owned(), FileKind::Tgx);
  let package = Package::new(&db, String::new(), vec![file]);
  let diagnostics = check_module_externs(&db, package, file, &root);
  let _ = std::fs::remove_dir_all(&root);
  diagnostics
}

fn offset_of(source: &str, needle: &str) -> u32 {
  u32::try_from(source.find(needle).expect("needle in source")).expect("offset fits")
}

#[test]
fn jsx_valid_intrinsic_and_extern_component_pass() {
  let diagnostics = check_tgx("export fn View() -> Jsx = <mesh position={[1, 2, 3]} />\n");
  assert!(
    diagnostics.is_empty(),
    "valid mesh must pass, got {diagnostics:?}"
  );
  let diagnostics = check_tgx(
    "import { ExternalButton } from './external.js'\n\
     export fn View() -> Jsx = <ExternalButton label=\"ok\" />\n",
  );
  assert!(
    diagnostics.is_empty(),
    "valid ExternalButton must pass, got {diagnostics:?}"
  );
}

#[test]
fn jsx_intrinsic_wrong_prop_type_maps_to_value() {
  let source = "export fn View() -> Jsx = <mesh position=\"wrong-type\" />\n";
  let diagnostics = check_tgx(source);
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  let diagnostic = &diagnostics[0];
  assert_eq!(diagnostic.code(), EXTERN_TYPE_ERROR_CODE);
  assert!(
    diagnostic.message().contains("TS2322"),
    "expected TS2322, got {}",
    diagnostic.message()
  );
  assert_eq!(
    u32::from(diagnostic.range().expect("range").start()),
    offset_of(source, "\"wrong-type\""),
    "diagnostic must point at the attribute value: {diagnostic:?}"
  );
}

#[test]
fn jsx_intrinsic_wrong_type_and_unknown_prop_both_report() {
  let source =
    "export fn View() -> Jsx = <meshStandardMaterial color={123456} nonExistentProp=\"oops\" />\n";
  let diagnostics = check_tgx(source);
  assert_eq!(
    diagnostics.len(),
    2,
    "expected exactly 1 diagnostic for color and 1 for unknown prop (deduped by span+code), got {diagnostics:?}"
  );
  let color = diagnostics
    .iter()
    .find(|diagnostic| {
      u32::from(diagnostic.range().expect("range").start()) == offset_of(source, "123456")
    })
    .unwrap_or_else(|| panic!("color diagnostic must map to 123456: {diagnostics:?}"));
  assert!(
    color.message().contains("TS2322"),
    "expected TS2322 for color, got {}",
    color.message()
  );
  let unknown = diagnostics
    .iter()
    .find(|diagnostic| diagnostic.message().contains("nonExistentProp"))
    .unwrap_or_else(|| panic!("unknown-prop diagnostic missing: {diagnostics:?}"));
  assert_eq!(
    u32::from(unknown.range().expect("range").start()),
    offset_of(source, "\"oops\""),
    "unknown-prop diagnostic must map to the attribute value: {unknown:?}"
  );
}

#[test]
fn jsx_extern_component_wrong_prop_type_maps_to_value() {
  let source = "import { ExternalButton } from './external.js'\n\
                export fn View() -> Jsx = <ExternalButton label={42} />\n";
  let diagnostics = check_tgx(source);
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  let diagnostic = &diagnostics[0];
  assert!(
    diagnostic.message().contains("TS2322"),
    "expected TS2322, got {}",
    diagnostic.message()
  );
  assert_eq!(
    u32::from(diagnostic.range().expect("range").start()),
    offset_of(source, "42"),
    "diagnostic must point at the attribute value: {diagnostic:?}"
  );
}

#[test]
fn jsx_via_tsconfig_extends_wrong_prop_type_reports() {
  // Finding #4: a child tsconfig that only extends a base carrying
  // `jsx`/`types` must still enable JSX prop checking.
  let source = "export fn View() -> Jsx = <mesh position=\"wrong-type\" />\n";
  let diagnostics = check_tgx_extends(source);
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  let diagnostic = &diagnostics[0];
  assert_eq!(diagnostic.code(), EXTERN_TYPE_ERROR_CODE);
  assert!(
    diagnostic.message().contains("TS2322"),
    "expected TS2322, got {}",
    diagnostic.message()
  );
  assert_eq!(
    u32::from(diagnostic.range().expect("range").start()),
    offset_of(source, "\"wrong-type\""),
    "diagnostic must point at the attribute value: {diagnostic:?}"
  );
}

#[test]
fn jsx_without_jsx_types_installed_is_silent() {
  // No tsconfig, no node_modules: plain tests must not gain spurious
  // errors from a missing JSX namespace/runtime.
  let diagnostics = check_tgx_plain("export fn View() -> Jsx = <mesh position=\"wrong-type\" />\n");
  assert!(
    diagnostics.is_empty(),
    "no JSX types installed must stay silent, got {diagnostics:?}"
  );
}

#[test]
fn jsx_render_prop_children_contextually_typed() {
  // Solid `<For>` / React render-props: children must satisfy the
  // required `children` prop and contextually type callback params.
  let source = "import { For } from './external.js'\n\
                export fn List(items: String[]) -> Jsx = <For each={items}>{item => <span>{item}</span>}</For>\n";
  let diagnostics = check_tgx(source);
  assert!(
    diagnostics.is_empty(),
    "render-prop <For> with contextual param must pass cleanly, got {diagnostics:?}"
  );
}

/// Runs the shadow check with a sibling `external.d.ts` declaring a
/// Zod-`safeParse`-style discriminated union and a nullable ref
/// cell, so guard narrowing (`if !parsed.success`, `if cur`) is
/// exercised end to end.
fn check_external(source: &str) -> Vec<togi_db::Diagnostic> {
  check_external_titled(source, "string")
}

/// Like [`check_external`], but `data.title` is a `number`, so a
/// `String`-typed return/binding over it mismatches.
fn check_external_numeric_title(source: &str) -> Vec<togi_db::Diagnostic> {
  check_external_titled(source, "number")
}

fn check_external_titled(source: &str, title_ty: &str) -> Vec<togi_db::Diagnostic> {
  static COUNTER: AtomicU32 = AtomicU32::new(0);
  let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
  let root = std::env::temp_dir().join(format!(
    "togi-dts-extern-guard-test-{}-{unique}",
    std::process::id()
  ));
  let _ = std::fs::remove_dir_all(&root);
  std::fs::create_dir_all(&root).expect("create temp project root");
  std::fs::write(
    root.join("external.d.ts"),
    format!(
      "export declare const schema: {{ safeParse(raw: unknown): {{ success: true; data: {{ title: {title_ty} }} }} | {{ success: false; error: string }} }};\n\
       export declare const ref: {{ current: {{ rotation: {{ y: number }} }} | null }};\n"
    ),
  )
  .expect("write external types");
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  let diagnostics = check_module_externs(&db, package, file, &root);
  let _ = std::fs::remove_dir_all(&root);
  diagnostics
}

#[test]
fn discriminated_union_else_branch_is_narrowed() {
  // `parsed.data` exists only on the `success: true` arm: the else
  // branch of `if !parsed.success` must narrow (no TS18048).
  let diagnostics = check_external(
    "import { schema } from './external.js'\n\
     export fn title() -> String {\n\
     \x20 let parsed = schema.safeParse('raw')\n\
     \x20 if !parsed.success { 'err' } else { parsed.data.title }\n\
     }\n",
  );
  assert!(
    diagnostics.is_empty(),
    "narrowed discriminated union must pass, got {diagnostics:?}"
  );

  // A missing property on the narrowed data still reports TS2339,
  // mapped to the whole member access.
  let source = "import { schema } from './external.js'\n\
                export fn title() -> String {\n\
                \x20 let parsed = schema.safeParse('raw')\n\
                \x20 if !parsed.success { 'err' } else { parsed.data.missingProp }\n\
                }\n";
  let diagnostics = check_external(source);
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  let diagnostic = &diagnostics[0];
  assert_eq!(diagnostic.code(), EXTERN_TYPE_ERROR_CODE);
  assert!(
    diagnostic.message().contains("TS2339"),
    "expected TS2339, got {}",
    diagnostic.message()
  );
  assert!(
    diagnostic.message().contains("missingProp"),
    "expected the member name in the message, got {}",
    diagnostic.message()
  );
  assert_eq!(
    u32::from(diagnostic.range().expect("range").start()),
    offset_of(source, "parsed.data.missingProp"),
    "diagnostic must point at the member access: {diagnostic:?}"
  );
}

#[test]
fn discriminated_union_early_return_guard_narrows() {
  // `if !parsed.success { return … }` followed by a use of
  // `parsed.data` in the same block must narrow after the guard.
  let diagnostics = check_external(
    "import { schema } from './external.js'\n\
     export fn title() -> String {\n\
     \x20 let parsed = schema.safeParse('raw')\n\
     \x20 if !parsed.success { return 'err' }\n\
     \x20 parsed.data.title\n\
     }\n",
  );
  assert!(
    diagnostics.is_empty(),
    "early-return guard must narrow, got {diagnostics:?}"
  );
}

#[test]
fn guarded_sequence_wrong_typed_tail_reports_ts2322() {
  // Finding #7: `data.title` is a `number` here, so the narrowed
  // tail of a `String` function must be boundary-checked inside
  // the guard sequence instead of silently passing.
  let source = "import { schema } from './external.js'\n\
                export fn title() -> String {\n\
                \x20 let parsed = schema.safeParse('raw')\n\
                \x20 if !parsed.success { return 'err' }\n\
                \x20 parsed.data.title\n\
                }\n";
  let diagnostics = check_external_numeric_title(source);
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  let diagnostic = &diagnostics[0];
  assert_eq!(diagnostic.code(), EXTERN_TYPE_ERROR_CODE);
  assert!(
    diagnostic.message().contains("TS2322"),
    "expected TS2322, got {}",
    diagnostic.message()
  );
  assert_eq!(
    u32::from(diagnostic.range().expect("range").start()),
    offset_of(source, "parsed.data.title"),
    "diagnostic must point at the tail: {diagnostic:?}"
  );

  // The same mismatch as an `if`/`else` tail reports once.
  let source = "import { schema } from './external.js'\n\
                export fn title() -> String {\n\
                \x20 let parsed = schema.safeParse('raw')\n\
                \x20 if !parsed.success { 'err' } else { parsed.data.title }\n\
                }\n";
  let diagnostics = check_external_numeric_title(source);
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  assert!(
    diagnostics[0].message().contains("TS2322"),
    "expected TS2322, got {}",
    diagnostics[0].message()
  );
  assert_eq!(
    u32::from(diagnostics[0].range().expect("range").start()),
    offset_of(source, "parsed.data.title"),
    "diagnostic must point at the branch tail: {diagnostics:?}"
  );

  // An explicit `return` of the wrong-typed value inside the
  // compound `if` is boundary-checked too.
  let source = "import { schema } from './external.js'\n\
                export fn title() -> String {\n\
                \x20 let parsed = schema.safeParse('raw')\n\
                \x20 if parsed.success { return parsed.data.title }\n\
                \x20 'err'\n\
                }\n";
  let diagnostics = check_external_numeric_title(source);
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  assert!(
    diagnostics[0].message().contains("TS2322"),
    "expected TS2322, got {}",
    diagnostics[0].message()
  );
  assert_eq!(
    u32::from(diagnostics[0].range().expect("range").start()),
    offset_of(source, "parsed.data.title"),
    "diagnostic must point at the returned value: {diagnostics:?}"
  );

  // A `let label: String = …` binding inside the guarded sequence
  // is boundary-checked against its annotation.
  let source = "import { schema } from './external.js'\n\
                export fn title() -> String {\n\
                \x20 let parsed = schema.safeParse('raw')\n\
                \x20 if !parsed.success { return 'err' }\n\
                \x20 let label: String = parsed.data.title\n\
                \x20 label\n\
                }\n";
  let diagnostics = check_external_numeric_title(source);
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  assert!(
    diagnostics[0].message().contains("TS2322"),
    "expected TS2322, got {}",
    diagnostics[0].message()
  );
  assert_eq!(
    u32::from(diagnostics[0].range().expect("range").start()),
    offset_of(source, "parsed.data.title"),
    "diagnostic must point at the initializer: {diagnostics:?}"
  );
}

#[test]
fn sibling_branches_same_let_name_pass() {
  // Finding #8: both branches declare `x`; each block scope must
  // emit its own `let x` (no dropped declaration / TS2304).
  let diagnostics = check_external(
    "import { schema } from './external.js'\n\
     fn pick() {\n\
     \x20 let parsed = schema.safeParse('raw')\n\
     \x20 if parsed.success {\n\
     \x20\x20 let x = parsed.data.title\n\
     \x20\x20 x\n\
     \x20 } else {\n\
     \x20\x20 let x = parsed.error.length\n\
     \x20\x20 x\n\
     \x20 }\n\
     }\n",
  );
  assert!(
    diagnostics.is_empty(),
    "sibling `let x` branches must pass, got {diagnostics:?}"
  );
}

#[test]
fn guarded_sequence_mut_assignment_passes() {
  // Finding #8: a `let mut` assigned after the guard is emitted
  // with `let`, not `const` (no false TS2588).
  let diagnostics = check_external(
    "import { schema } from './external.js'\n\
     export fn total() -> Int {\n\
     \x20 let parsed = schema.safeParse('raw')\n\
     \x20 if !parsed.success { return 0 }\n\
     \x20 let mut total = 0\n\
     \x20 total = parsed.data.title.length\n\
     \x20 total\n\
     }\n",
  );
  assert!(
    diagnostics.is_empty(),
    "guarded `let mut` assignment must pass, got {diagnostics:?}"
  );
}

#[test]
fn nullable_value_inside_if_is_narrowed() {
  // `cur` is `… | null`: inside `if cur { … }` the rotation write
  // must not report TS18048.
  let diagnostics = check_external(
    "import { ref } from './external.js'\n\
     export fn tick() -> Int {\n\
     \x20 let cur = ref.current\n\
     \x20 if cur { cur.rotation.y = cur.rotation.y + 1 }\n\
     \x20 0\n\
     }\n",
  );
  assert!(
    diagnostics.is_empty(),
    "narrowed nullable must pass, got {diagnostics:?}"
  );

  // A wrong-typed write inside the guard still reports TS2322,
  // mapped to the assigned value.
  let source = "import { ref } from './external.js'\n\
                export fn tick() -> Int {\n\
                \x20 let cur = ref.current\n\
                \x20 if cur { cur.rotation.y = \"bad\" }\n\
                \x20 0\n\
                }\n";
  let diagnostics = check_external(source);
  assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
  let diagnostic = &diagnostics[0];
  assert_eq!(diagnostic.code(), EXTERN_TYPE_ERROR_CODE);
  assert!(
    diagnostic.message().contains("TS2322"),
    "expected TS2322, got {}",
    diagnostic.message()
  );
  assert_eq!(
    u32::from(diagnostic.range().expect("range").start()),
    offset_of(source, "\"bad\""),
    "diagnostic must point at the assigned value: {diagnostic:?}"
  );
}

#[test]
fn set_timeout_callback_body_is_checked() {
  let diagnostics = check("setTimeout(() => console.log(1), 100)\n");
  assert!(
    diagnostics.is_empty(),
    "setTimeout callback must pass, got {diagnostics:?}"
  );
}

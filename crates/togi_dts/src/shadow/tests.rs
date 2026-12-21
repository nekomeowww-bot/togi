use std::path::Path;

use super::{
  export_jsdoc,
  export_jsdoc_lookup,
  project::line_column,
  tsconfig::parse_tsconfig_text,
};

#[test]
fn tsconfig_jsonc_fields_resolve_against_config_dir() {
  let text = "{\n\
    // a comment\n\
    \"compilerOptions\": {\n\
      \"lib\": [\"es2022\", \"dom\",],\n\
      /* block */ \"types\": [\"node\"],\n\
      \"typeRoots\": [\"./types\"],\n\
      \"baseUrl\": \".\",\n\
      \"paths\": { \"@util/*\": [\"./src/util/*\"], },\n\
    },\n\
    }\n";
  let options = parse_tsconfig_text(text, Path::new("/proj")).expect("valid JSONC");
  assert_eq!(
    options.lib,
    Some(vec!["es2022".to_owned(), "dom".to_owned()])
  );
  assert_eq!(options.types, Some(vec!["node".to_owned()]));
  assert_eq!(options.type_roots, Some(vec!["/proj/types".to_owned()]));
  assert_eq!(options.base_url.as_deref(), Some("/proj"));
  assert_eq!(
    options.paths,
    Some(vec![("@util/*".to_owned(), vec![
      "./src/util/*".to_owned()
    ])])
  );
  assert_eq!(options.paths_base_path, "/proj");
}

#[test]
fn tsconfig_without_base_url_bases_paths_on_config_dir() {
  let text = "{ \"compilerOptions\": { \"paths\": { \"@x\": [\"./x\"] } } }";
  let options = parse_tsconfig_text(text, Path::new("/proj")).expect("valid JSON");
  assert_eq!(options.base_url, None);
  assert_eq!(options.paths_base_path, "/proj");
  assert_eq!(options.lib, None);
}

#[test]
fn line_column_counts_characters_not_bytes() {
  // Each `é` is two UTF-8 bytes; byte offsets 4 and 8 are `x` and `y`.
  let source = "ééx\néy";
  assert_eq!(line_column(source, 4), (1, 3));
  assert_eq!(line_column(source, 8), (2, 2));
  // An offset inside a multi-byte character floors to its boundary.
  assert_eq!(line_column(source, 3), (1, 2));
  assert_eq!(line_column(source, 7), (2, 1));
}

#[test]
fn export_jsdoc_reads_the_declaration_comment() {
  static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
  let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
  let root = std::env::temp_dir().join(format!(
    "togi-dts-jsdoc-test-{}-{unique}",
    std::process::id()
  ));
  let _ = std::fs::remove_dir_all(&root);
  let write = |rel: &str, text: &str| {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create dirs");
    std::fs::write(path, text).expect("write fixture");
  };
  write(
    "node_modules/libpkg/package.json",
    "{\"name\":\"libpkg\",\"type\":\"module\",\"exports\":{\".\":{\"types\":\"./index.d.ts\",\"import\":\"./index.js\"}}}",
  );
  write(
    "node_modules/libpkg/index.d.ts",
    "/** Adds two numbers. @param a first */\nexport declare function add(a: number, b: number): number;\n\
     export declare function undocumented(x: number): number;\n",
  );
  write(
    "node_modules/libpkg/index.js",
    "export function add(a, b) { return a + b }\n",
  );
  let from_dir = root.join("src");
  std::fs::create_dir_all(&from_dir).expect("create src");

  let text = export_jsdoc(&from_dir, "libpkg", "add").expect("JSDoc resolves");
  assert!(text.contains("Adds two numbers"), "{text}");
  assert!(text.contains("@param a"), "{text}");
  // No comment / no such export: no hover text, not an error.
  assert_eq!(export_jsdoc(&from_dir, "libpkg", "undocumented"), None);
  assert_eq!(export_jsdoc(&from_dir, "libpkg", "missing"), None);
  assert_eq!(export_jsdoc(&from_dir, "not-installed", "add"), None);

  let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn unresolved_jsdoc_lookup_is_never_fresh_and_sees_a_later_install() {
  // Regression: an uninstalled package's `None` used to be
  // stamped by its absent `tsconfig.json` candidates alone, so
  // it stayed "fresh" forever and installing the package never
  // surfaced its JSDoc. An unresolved lookup stamps nothing.
  static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
  let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
  let root = std::env::temp_dir().join(format!(
    "togi-dts-jsdoc-miss-test-{}-{unique}",
    std::process::id()
  ));
  let _ = std::fs::remove_dir_all(&root);
  let from_dir = root.join("src");
  std::fs::create_dir_all(&from_dir).expect("create src");

  let miss = export_jsdoc_lookup(&from_dir, "libpkg", "add");
  assert_eq!(miss.text, None);
  assert!(!miss.is_fresh(), "an unresolved lookup is never fresh");

  let write = |rel: &str, text: &str| {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create dirs");
    std::fs::write(path, text).expect("write fixture");
  };
  write(
    "node_modules/libpkg/package.json",
    "{\"name\":\"libpkg\",\"type\":\"module\",\"exports\":{\".\":{\"types\":\"./index.d.ts\",\"import\":\"./index.js\"}}}",
  );
  write(
    "node_modules/libpkg/index.d.ts",
    "/** Installed later. */\nexport declare function add(a: number, b: number): number;\n",
  );
  write(
    "node_modules/libpkg/index.js",
    "export function add(a, b) { return a + b }\n",
  );

  let hit = export_jsdoc_lookup(&from_dir, "libpkg", "add");
  let text = hit.text.clone().expect("JSDoc resolves after install");
  assert!(text.contains("Installed later"), "{text}");
  assert!(hit.is_fresh(), "a resolved lookup is cacheable");

  let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn package_json_retarget_invalidates_a_jsdoc_lookup() {
  // Regression: `package.json` was never stamped, so retargeting
  // its `exports`/`types` at another declaration file left the
  // cached lookup fresh and kept showing the old file's JSDoc.
  static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
  let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
  let root = std::env::temp_dir().join(format!(
    "togi-dts-jsdoc-retarget-test-{}-{unique}",
    std::process::id()
  ));
  let _ = std::fs::remove_dir_all(&root);
  let write = |rel: &str, text: &str| {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create dirs");
    std::fs::write(path, text).expect("write fixture");
  };
  let package_json = |types_target: &str| {
    format!(
      "{{\"name\":\"libpkg\",\"type\":\"module\",\"exports\":{{\".\":{{\"types\":\"{types_target}\",\"import\":\"./index.js\"}}}}}}"
    )
  };
  write(
    "node_modules/libpkg/package.json",
    &package_json("./index.d.ts"),
  );
  write(
    "node_modules/libpkg/index.d.ts",
    "/** Original target. */\nexport declare function add(a: number, b: number): number;\n",
  );
  write(
    "node_modules/libpkg/retargeted.d.ts",
    "/** Retargeted edition. */\nexport declare function add(a: number, b: number): number;\n",
  );
  write(
    "node_modules/libpkg/index.js",
    "export function add(a, b) { return a + b }\n",
  );
  let from_dir = root.join("src");
  std::fs::create_dir_all(&from_dir).expect("create src");

  let first = export_jsdoc_lookup(&from_dir, "libpkg", "add");
  let text = first.text.clone().expect("JSDoc resolves");
  assert!(text.contains("Original target"), "{text}");
  assert!(first.is_fresh(), "unchanged inputs stay fresh");

  write(
    "node_modules/libpkg/package.json",
    &package_json("./retargeted.d.ts"),
  );
  assert!(
    !first.is_fresh(),
    "retargeting package.json must stale the lookup"
  );
  let second = export_jsdoc_lookup(&from_dir, "libpkg", "add");
  let text = second.text.expect("JSDoc resolves");
  assert!(text.contains("Retargeted edition"), "{text}");

  let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn malformed_tsconfig_is_none() {
  assert!(parse_tsconfig_text("{ nope", Path::new("/proj")).is_none());
  assert!(parse_tsconfig_text("{}", Path::new("/proj")).is_none());
}

use std::path::Path;

use super::tsconfig::parse_tsconfig_text;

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
fn malformed_tsconfig_is_none() {
  assert!(parse_tsconfig_text("{ nope", Path::new("/proj")).is_none());
  assert!(parse_tsconfig_text("{}", Path::new("/proj")).is_none());
}

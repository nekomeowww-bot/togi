use std::collections::BTreeSet;

use super::{
  BUILTIN_TYPES,
  JS_GLOBALS,
  type_checks::{did_you_mean, edit_distance},
};

#[test]
fn global_and_builtin_lists_are_sorted_without_duplicates() {
  for list in [JS_GLOBALS, BUILTIN_TYPES] {
    assert!(list.windows(2).all(|pair| pair[0] < pair[1]), "{list:?}");
  }
  assert!(JS_GLOBALS.contains(&"console"));
  assert!(JS_GLOBALS.contains(&"Math"));
  assert!(BUILTIN_TYPES.contains(&"Number"));
  assert!(!JS_GLOBALS.contains(&"Int"));
  assert!(!JS_GLOBALS.contains(&"Bool"));
}

#[test]
fn suggestions_find_close_names() {
  let candidates: BTreeSet<String> = ["message", "count", "Number"]
    .iter()
    .map(|name| (*name).to_owned())
    .collect();
  assert_eq!(
    did_you_mean("mesage", &candidates).as_deref(),
    Some("message")
  );
  assert_eq!(did_you_mean("zzzzzz", &candidates), None);
  assert_eq!(edit_distance("kitten", "sitting"), 3);
  assert_eq!(edit_distance("", "abc"), 3);
}

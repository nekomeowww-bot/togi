use super::check;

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

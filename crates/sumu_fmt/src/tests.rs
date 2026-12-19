use super::{NAME, name, togi_db_name, togi_syntax_name};

#[test]
fn name_is_stable() {
  assert_eq!(name(), "sumu_fmt");
  assert_eq!(NAME, "sumu_fmt");
  assert_eq!(togi_syntax_name(), "togi_syntax");
  assert_eq!(togi_db_name(), "togi_db");
}

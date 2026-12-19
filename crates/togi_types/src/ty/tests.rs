use super::{DeclKey, Type};

#[test]
fn prints_types_in_togi_syntax() {
  assert_eq!(Type::int().to_string(), "Int");
  assert_eq!(Type::array(Type::string()).to_string(), "Array<String>");
  assert_eq!(Type::option(Type::int()).to_string(), "Option<Int>");
  assert_eq!(
    Type::record(vec![
      ("name".to_owned(), Type::string()),
      ("age".to_owned(), Type::int()),
    ])
    .to_string(),
    "{ name: String, age: Int }"
  );
  assert_eq!(
    Type::nominal(DeclKey::new("models.tg", "Task"), Vec::new()).to_string(),
    "Task"
  );
  assert_eq!(Type::unit().to_string(), "()");
  assert_eq!(Type::tuple(vec![Type::int()]).to_string(), "(Int,)");
  assert_eq!(
    Type::function(vec![Type::int()], Type::bool_()).to_string(),
    "fn(Int) -> Bool"
  );
}

#[test]
fn equal_types_are_the_same_shape() {
  let a = Type::array(Type::int());
  let b = Type::new(a.data().clone());
  assert_eq!(a, b);
  assert!(std::ptr::eq(a.data(), b.data()), "interned to one shape");
}

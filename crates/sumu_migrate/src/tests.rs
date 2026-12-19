use super::{
  FileKind,
  MigrationOptions,
  apply_migration,
  apply_migration_with_options,
  available_migrations,
  name,
};

fn opts(from: &str, to: &str) -> MigrationOptions {
  MigrationOptions {
    from: Some(from.to_owned()),
    to: Some(to.to_owned()),
  }
}

#[test]
fn name_is_stable() {
  assert_eq!(name(), "sumu_migrate");
}

#[test]
fn lists_built_in_migrations() {
  let names: Vec<&str> = available_migrations().iter().map(|m| m.name).collect();
  assert_eq!(names, [
    "double-quotes-to-single",
    "rename-ident",
    "remove-redundant-closure"
  ]);
}

#[test]
fn double_quotes_become_single_quotes() {
  let source = "fn f() -> String = \"hello\"\n";
  let result =
    apply_migration("double-quotes-to-single", source, FileKind::Tg).expect("known migration");
  assert!(result.changed);
  assert_eq!(result.edits, 1);
  assert_eq!(result.output, "fn f() -> String = 'hello'\n");

  let source = "fn f() -> String = \"it's \\\"x\\\" {y}\"\n";
  let result =
    apply_migration("double-quotes-to-single", source, FileKind::Tg).expect("known migration");
  assert_eq!(result.output, "fn f() -> String = 'it\\'s \"x\" \\{y}'\n");

  let result = apply_migration("double-quotes-to-single", "let s = 'x'\n", FileKind::Tg)
    .expect("known migration");
  assert!(!result.changed);
  assert_eq!(result.edits, 0);
}

#[test]
fn rename_touches_identifiers_not_comments_or_strings() {
  let source = "// oldName in a comment\n\
                fn oldName() = 'oldName'\n\
                fn useIt() = oldName()\n";
  let result = apply_migration_with_options(
    "rename-ident",
    source,
    FileKind::Tg,
    &opts("oldName", "newName"),
  )
  .expect("known migration");
  assert!(result.changed);
  assert_eq!(result.edits, 2);
  assert_eq!(
    result.output,
    "// oldName in a comment\nfn newName() = 'oldName'\nfn useIt() = newName()\n"
  );

  let alias =
    apply_migration_with_options("rename", source, FileKind::Tg, &opts("oldName", "newName"))
      .expect("alias resolves");
  assert_eq!(alias.output, result.output);
  let noop = apply_migration("rename-ident", source, FileKind::Tg).expect("known migration");
  assert!(!noop.changed);
}

#[test]
fn redundant_closure_is_replaced_by_callee() {
  let source = "fn f() = items.map(item => formatValue(item))\n";
  let result =
    apply_migration("remove-redundant-closure", source, FileKind::Tg).expect("known migration");
  assert!(result.changed);
  assert_eq!(result.edits, 1);
  assert_eq!(result.output, "fn f() = items.map(formatValue)\n");

  for source in [
    "fn f() = items.map(item => formatValue(item.length))\n",
    "fn f() = xs.map(x => x.twice(x))\n",
    "fn f() = xs.map(x => x + 1)\n",
  ] {
    let result =
      apply_migration("remove-redundant-closure", source, FileKind::Tg).expect("known migration");
    assert!(!result.changed, "{source}");
  }
}

#[test]
fn unknown_migration_is_none() {
  assert!(apply_migration("nope", "let x = 1\n", FileKind::Tg).is_none());
}

use std::collections::{BTreeMap, BTreeSet};

use togi_db::{Db, Package};

use crate::derive::{decl_derives_kind, derived_js_name, js_key, js_prop};

/// The JSON-safe encoding of an `Option<T>` payload inside a tagged
/// `{ some: … }` wrapper (ADR-0015): `()` becomes `null` (its runtime
/// `undefined` would vanish from JSON), everything else defers to
/// [`encode_expr`] (which maps a nested `None` to `null` and recurses
/// for deeper nesting).
pub fn encode_tagged_inner(
  db: &dyn Db,
  package: Package,
  ty: &togi_types::Type,
  expr: &str,
  current: &str,
  imports: &mut BTreeMap<String, BTreeSet<String>>,
) -> String {
  if matches!(ty.data(), togi_types::TypeData::Unit) {
    "null".to_owned()
  } else {
    encode_expr(db, package, ty, expr, current, imports)
  }
}

/// The JS expression encoding a value of type `ty` held in `expr`
/// (ADR-0009): the identity for primitives and non-derived types,
/// `Type$encode(...)` for derived nominals, mapped elements for
/// arrays/tuples/options/results/records.
#[allow(clippy::too_many_lines, reason = "one arm per encoded type shape")]
pub fn encode_expr(
  db: &dyn Db,
  package: Package,
  ty: &togi_types::Type,
  expr: &str,
  current: &str,
  imports: &mut BTreeMap<String, BTreeSet<String>>,
) -> String {
  match ty.data() {
    togi_types::TypeData::Array(elem) => {
      let inner = encode_expr(db, package, elem, "_v", current, imports);
      if inner == "_v" {
        expr.to_owned()
      } else {
        format!("{expr}.map((_v) => {inner})")
      }
    },
    togi_types::TypeData::Map(_key, value) => {
      let inner = encode_expr(db, package, value, "_mv", current, imports);
      if inner == "_mv" {
        format!("Object.fromEntries({expr})")
      } else {
        format!("Object.fromEntries(Array.from({expr}, ([_mk, _mv]) => [_mk, {inner}]))")
      }
    },
    togi_types::TypeData::Set(elem) => {
      let inner = encode_expr(db, package, elem, "_v", current, imports);
      if inner == "_v" {
        format!("Array.from({expr})")
      } else {
        format!("Array.from({expr}, (_v) => {inner})")
      }
    },
    togi_types::TypeData::Tuple(elems) => {
      let entries: Vec<String> = elems
        .iter()
        .enumerate()
        .map(|(index, elem)| {
          encode_expr(
            db,
            package,
            elem,
            &format!("{expr}[{index}]"),
            current,
            imports,
          )
        })
        .collect();
      format!("[{}]", entries.join(", "))
    },
    togi_types::TypeData::Record { fields, .. } => {
      let mut entries = Vec::new();
      let mut identity = true;
      for (name, field_ty) in fields {
        let access = js_prop(expr, name);
        let encoded = encode_expr(db, package, field_ty, &access, current, imports);
        identity &= encoded == access;
        entries.push(format!("{}: {encoded}", js_key(name)));
      }
      if identity {
        expr.to_owned()
      } else {
        format!("{{ {} }}", entries.join(", "))
      }
    },
    togi_types::TypeData::Nominal { decl, args, .. }
      if decl.module == "core" && decl.name == "Option" =>
    {
      let inner_ty = args
        .first()
        .cloned()
        .unwrap_or_else(togi_types::Type::unknown);
      if inner_ty.may_be_empty() {
        let depth = format!("parseInt(Symbol.keyFor({expr}).slice(10), 10)");
        let shifted =
          format!("({depth} === 1 ? undefined : Symbol.for('togi.none:' + ({depth} - 1)))");
        let some_symbol = encode_tagged_inner(db, package, &inner_ty, &shifted, current, imports);
        let some_direct = encode_tagged_inner(db, package, &inner_ty, expr, current, imports);
        format!(
          "({expr} === undefined ? null : (typeof {expr} === 'symbol' && Symbol.keyFor({expr}) !== undefined && Symbol.keyFor({expr}).startsWith('togi.none:') ? {{ some: {some_symbol} }} : {{ some: {some_direct} }}))"
        )
      } else {
        let inner = encode_expr(db, package, &inner_ty, expr, current, imports);
        if inner == expr {
          format!("({expr} === undefined ? null : {expr})")
        } else {
          format!("({expr} === undefined ? null : {inner})")
        }
      }
    },
    togi_types::TypeData::Nominal { decl, args, .. }
      if decl.module == "core" && decl.name == "Result" =>
    {
      let ok_ty = args
        .first()
        .cloned()
        .unwrap_or_else(togi_types::Type::unknown);
      let err_ty = args
        .get(1)
        .cloned()
        .unwrap_or_else(togi_types::Type::unknown);
      let ok_code = encode_expr(
        db,
        package,
        &ok_ty,
        &format!("{expr}.value"),
        current,
        imports,
      );
      let err_code = encode_expr(
        db,
        package,
        &err_ty,
        &format!("{expr}.error"),
        current,
        imports,
      );
      if ok_code == format!("{expr}.value") && err_code == format!("{expr}.error") {
        expr.to_owned()
      } else {
        format!(
          "({expr}.ok ? {{ ok: true, value: {ok_code} }} : {{ ok: false, error: {err_code} }})"
        )
      }
    },
    togi_types::TypeData::Nominal { decl, .. } if decl.module != "core" => {
      if decl_derives_kind(db, package, decl, "encode") {
        let js_name = derived_js_name(decl, "encode", current, imports);
        format!("{js_name}({expr})")
      } else {
        expr.to_owned()
      }
    },
    _ => expr.to_owned(),
  }
}

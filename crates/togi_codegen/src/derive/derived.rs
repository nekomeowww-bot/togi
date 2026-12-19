use std::{
  collections::{BTreeMap, BTreeSet},
  fmt::Write as _,
};

use togi_db::{Db, Package, SourceFile};
use togi_hir::{self, Item};

use crate::derive::{
  decode::decode_expr,
  encode::encode_expr,
  inspect::inspect_expr,
  js_key,
  js_sq,
};

/// Replaces every static `Symbol.for('togi.none:<n>')` in `code` with
/// a module-level `const _togi_none_<n>` declared once after the
/// import block (depths ascending), so a marker is interned once per
/// module instead of at every construction, match and equality site
/// (ADR-0015). The dynamic `Symbol.for('togi.none:' + …)` form (an
/// unbounded depth) is left inline. No-op when no static marker
/// appears.
pub fn cache_none_symbols(code: &str, all_user_names: &BTreeSet<String>) -> String {
  const NEEDLE: &str = "Symbol.for('togi.none:";
  let mut levels: BTreeSet<usize> = BTreeSet::new();
  let mut rest = code;
  while let Some(at) = rest.find(NEEDLE) {
    let digits = &rest[at + NEEDLE.len() ..];
    let end = digits.find('\'').unwrap_or(digits.len());
    if let Ok(level) = digits[.. end].parse::<usize>() {
      levels.insert(level);
    }
    rest = &rest[at + NEEDLE.len() ..];
  }
  if levels.is_empty() {
    return code.to_owned();
  }
  let mut attempt = 0_u32;
  let prefix = loop {
    let candidate = format!(
      "_togi_none{}_",
      "$".repeat(usize::try_from(attempt).unwrap_or(0))
    );
    if levels
      .iter()
      .all(|level| !all_user_names.contains(&format!("{candidate}{level}")))
    {
      break candidate;
    }
    attempt += 1;
  };
  let mut replaced = String::with_capacity(code.len());
  let mut rest = code;
  while let Some(at) = rest.find(NEEDLE) {
    replaced.push_str(&rest[.. at]);
    let after = &rest[at + NEEDLE.len() ..];
    let end = after.find('\'').unwrap_or(after.len());
    match after[.. end].parse::<usize>() {
      Ok(level) if after[end ..].starts_with("')") => {
        let _ = write!(replaced, "{prefix}{level}");
        rest = &after[end + 2 ..];
      },
      _ => {
        replaced.push_str(NEEDLE);
        rest = after;
      },
    }
  }
  replaced.push_str(rest);
  let mut decls = String::new();
  for level in &levels {
    let _ = writeln!(
      decls,
      "const {prefix}{level} = Symbol.for('togi.none:{level}');"
    );
  }
  let mut insert_at = 0_usize;
  for line in replaced.split_inclusive('\n') {
    if line.starts_with("import ") {
      insert_at += line.len();
    } else {
      break;
    }
  }
  format!(
    "{}{}{}",
    &replaced[.. insert_at],
    decls,
    &replaced[insert_at ..]
  )
}

/// The synthesized `Type$encode` / `Type$decode` / `Type$inspect`
/// functions for every type this module declares with those derives
/// (ADR-0009), plus the cross-module imports they need.
#[allow(
  clippy::too_many_lines,
  reason = "one generator per derive kind, struct and enum"
)]
#[allow(
  clippy::format_push_string,
  reason = "assembling generated JavaScript function text"
)]
pub fn derived_functions(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  tree: &togi_hir::ModuleItemTree,
) -> (String, BTreeMap<String, BTreeSet<String>>) {
  let current = file.path(db).to_owned();
  let mut imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
  let mut out = String::new();
  let listed: BTreeSet<&str> = tree
    .items
    .iter()
    .filter_map(|item| match item {
      Item::ExportNamed(item) if item.source.is_none() => Some(
        item
          .specifiers
          .iter()
          .map(|s| s.name.as_str())
          .collect::<Vec<_>>(),
      ),
      _ => None,
    })
    .flatten()
    .collect();
  for item in &tree.items {
    let (name, exported, derives) = match item {
      Item::Struct(item) => (&item.name, item.exported, item.derives),
      Item::Enum(item) => (&item.name, item.exported, item.derives),
      _ => continue,
    };
    if !(derives.encode || derives.decode || derives.inspect) {
      continue;
    }
    let exported = exported || listed.contains(name.as_str());
    let prefix = if exported { "export " } else { "" };
    let is_struct = matches!(item, Item::Struct(_));
    let fields_of = |index: usize| -> Vec<togi_types::FieldSig> {
      match item {
        Item::Struct(struct_item) => {
          let fields = togi_types::struct_fields(db, package, file, struct_item.id);
          fields.fields
        },
        Item::Enum(enum_item) => {
          let variants = togi_types::enum_variants(db, package, file, enum_item.id);
          variants
            .variants
            .get(index)
            .map_or_else(Vec::new, |variant| variant.fields.clone())
        },
        _ => Vec::new(),
      }
    };
    if derives.encode {
      out.push_str(&format!("{prefix}function {name}$encode(value) {{\n"));
      if is_struct {
        let fields = fields_of(0);
        if fields.len() == 1 && fields[0].name.is_none() {
          let code = encode_expr(db, package, &fields[0].ty, "value", &current, &mut imports);
          out.push_str(&format!("  return {code};\n"));
        } else {
          let entries: Vec<String> = fields
            .iter()
            .map(|field| {
              let key = field.name.clone().unwrap_or_default();
              let access = format!("value.{key}");
              let code = encode_expr(db, package, &field.ty, &access, &current, &mut imports);
              format!("{}: {code}", js_key(&key))
            })
            .collect();
          out.push_str(&format!("  return {{ {} }};\n", entries.join(", ")));
        }
      } else if let Item::Enum(enum_item) = item {
        let variants = togi_types::enum_variants(db, package, file, enum_item.id);
        let tag = &enum_item.tag;
        let with_fields = variants.variants.iter().any(|v| !v.fields.is_empty());
        if with_fields {
          out.push_str("  if (typeof value === 'string') {\n    return value;\n  }\n");
          out.push_str(&format!("  switch (value.{tag}) {{\n"));
          for (index, variant) in variants.variants.iter().enumerate() {
            if variant.fields.is_empty() {
              continue;
            }
            out.push_str(&format!("    case {}:\n", js_sq(&variant.name)));
            let entries: Vec<String> = variant
              .fields
              .iter()
              .map(|field| {
                let key = field.name.clone().unwrap_or_else(|| "value".to_owned());
                let access = format!("value.{key}");
                let code = encode_expr(db, package, &field.ty, &access, &current, &mut imports);
                format!("{}: {code}", js_key(&key))
              })
              .collect();
            let _ = index;
            out.push_str(&format!(
              "      return {{ {}: {}, {} }};\n",
              js_key(tag),
              js_sq(&variant.name),
              entries.join(", ")
            ));
          }
          out.push_str("    default:\n      return value;\n  }\n");
        } else {
          out.push_str("  return value;\n");
        }
      }
      out.push_str("}\n");
    }
    if derives.decode {
      out.push_str(&format!("{prefix}function {name}$decode(raw) {{\n"));
      if is_struct {
        let fields = fields_of(0);
        let is_newtype = fields.len() == 1 && fields[0].name.is_none();
        if !is_newtype {
          out.push_str(&format!(
            "  if (typeof raw !== 'object' || raw === null) {{\n    return {{ ok: false, error: {} }};\n  }}\n",
            js_sq(&format!("expected {name}"))
          ));
        }
        if is_newtype {
          let code = decode_expr(
            db,
            package,
            &fields[0].ty,
            "raw",
            name,
            &current,
            &mut imports,
          );
          out.push_str(&format!("  const _d0 = {code};\n"));
          out.push_str("  if (!_d0.ok) {\n    return _d0;\n  }\n");
          out.push_str("  return { ok: true, value: _d0.value };\n");
        } else if fields.is_empty() {
          out.push_str("  return { ok: true, value: raw };\n");
        } else {
          let mut values = Vec::new();
          for (index, field) in fields.iter().enumerate() {
            let key = field.name.clone().unwrap_or_default();
            let code = decode_expr(
              db,
              package,
              &field.ty,
              &format!("raw.{key}"),
              &format!("{name}.{key}"),
              &current,
              &mut imports,
            );
            out.push_str(&format!("  const _d{index} = {code};\n"));
            out.push_str(&format!(
              "  if (!_d{index}.ok) {{\n    return _d{index};\n  }}\n"
            ));
            values.push(format!("{}: _d{index}.value", js_key(&key)));
          }
          out.push_str(&format!(
            "  return {{ ok: true, value: {{ {} }} }};\n",
            values.join(", ")
          ));
        }
      } else if let Item::Enum(enum_item) = item {
        let variants = togi_types::enum_variants(db, package, file, enum_item.id);
        let tag = &enum_item.tag;
        let fieldless: Vec<&togi_types::VariantSig> = variants
          .variants
          .iter()
          .filter(|v| v.fields.is_empty())
          .collect();
        if !fieldless.is_empty() {
          out.push_str("  if (typeof raw === 'string') {\n");
          for variant in &fieldless {
            out.push_str(&format!(
              "    if (raw === {}) {{\n      return {{ ok: true, value: raw }};\n    }}\n",
              js_sq(&variant.name)
            ));
          }
          out.push_str(&format!(
            "    return {{ ok: false, error: {} }};\n  }}\n",
            js_sq(&format!("expected {name}"))
          ));
        }
        out.push_str(&format!(
          "  if (typeof raw !== 'object' || raw === null) {{\n    return {{ ok: false, error: {} }};\n  }}\n",
          js_sq(&format!("expected {name}"))
        ));
        for variant in &variants.variants {
          if variant.fields.is_empty() {
            continue;
          }
          out.push_str(&format!(
            "  if (raw.{tag} === {}) {{\n",
            js_sq(&variant.name)
          ));
          let mut values = vec![format!("{}: {}", js_key(tag), js_sq(&variant.name))];
          for (index, field) in variant.fields.iter().enumerate() {
            let key = field.name.clone().unwrap_or_else(|| "value".to_owned());
            let code = decode_expr(
              db,
              package,
              &field.ty,
              &format!("raw.{key}"),
              &format!("{name}.{}", variant.name),
              &current,
              &mut imports,
            );
            out.push_str(&format!("    const _d{index} = {code};\n"));
            out.push_str(&format!(
              "    if (!_d{index}.ok) {{\n      return _d{index};\n    }}\n"
            ));
            values.push(format!("{}: _d{index}.value", js_key(&key)));
          }
          out.push_str(&format!(
            "    return {{ ok: true, value: {{ {} }} }};\n",
            values.join(", ")
          ));
          out.push_str("  }\n");
        }
        out.push_str(&format!(
          "  return {{ ok: false, error: {} }};\n",
          js_sq(&format!("expected {name}"))
        ));
      }
      out.push_str("}\n");
    }
    if derives.inspect {
      out.push_str(&format!("{prefix}function {name}$inspect(value) {{\n"));
      if is_struct {
        let fields = fields_of(0);
        if fields.len() == 1 && fields[0].name.is_none() {
          let code = inspect_expr(db, package, &fields[0].ty, "value", &current, &mut imports);
          out.push_str(&format!("  return {code};\n"));
        } else if fields.is_empty() {
          out.push_str(&format!("  return {};\n", js_sq(&format!("{name} {{}}"))));
        } else {
          let mut out_expr = format!("{} + ' {{'", js_sq(name));
          for (index, field) in fields.iter().enumerate() {
            let key = field.name.clone().unwrap_or_default();
            if index > 0 {
              out_expr.push_str(" + ', '");
            }
            out_expr.push_str(&format!(
              " + {} + ': ' + {}",
              js_sq(&key),
              inspect_expr(
                db,
                package,
                &field.ty,
                &format!("value.{key}"),
                &current,
                &mut imports
              )
            ));
          }
          out_expr.push_str(" + ' }'");
          out.push_str(&format!("  return {out_expr};\n"));
        }
      } else if let Item::Enum(enum_item) = item {
        let variants = togi_types::enum_variants(db, package, file, enum_item.id);
        let tag = &enum_item.tag;
        let with_fields = variants.variants.iter().any(|v| !v.fields.is_empty());
        if with_fields {
          out.push_str("  if (typeof value === 'string') {\n    return value;\n  }\n");
          out.push_str(&format!("  switch (value.{tag}) {{\n"));
          for variant in &variants.variants {
            if variant.fields.is_empty() {
              continue;
            }
            out.push_str(&format!("    case {}:\n", js_sq(&variant.name)));
            if variant.fields.len() == 1 && variant.fields[0].name.is_none() {
              out.push_str(&format!(
                "      return {} + '(' + {} + ')';\n",
                js_sq(&variant.name),
                inspect_expr(
                  db,
                  package,
                  &variant.fields[0].ty,
                  "value.value",
                  &current,
                  &mut imports
                )
              ));
            } else {
              let mut expr = format!("{} + ' {{'", js_sq(&variant.name));
              for (index, field) in variant.fields.iter().enumerate() {
                let key = field.name.clone().unwrap_or_else(|| "value".to_owned());
                if index > 0 {
                  expr.push_str(" + ', '");
                }
                expr.push_str(&format!(
                  " + {} + ': ' + {}",
                  js_sq(&key),
                  inspect_expr(
                    db,
                    package,
                    &field.ty,
                    &format!("value.{key}"),
                    &current,
                    &mut imports
                  )
                ));
              }
              expr.push_str(" + ' }'");
              out.push_str(&format!("      return {expr};\n"));
            }
          }
          out.push_str("    default:\n      return String(value);\n  }\n");
        } else {
          out.push_str("  return String(value);\n");
        }
      }
      out.push_str("}\n");
    }
  }
  (out, imports)
}

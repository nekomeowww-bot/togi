use togi_types::{DeclKey, Type, TypeData};

use super::{ModuleChecker, paths::key_text};

impl ModuleChecker<'_> {
  /// Renders a lowered togi type as shadow TypeScript. `generics`
  /// are the type parameter names in scope (empty outside a type
  /// declaration, where parameters become `unknown`).
  pub(super) fn ts_type(&self, ty: &Type, generics: &[String], nested: bool) -> String {
    self.ts_type_depth(ty, generics, nested, 0)
  }

  pub(super) fn ts_type_depth(
    &self,
    ty: &Type,
    generics: &[String],
    nested: bool,
    depth: usize,
  ) -> String {
    if depth > 64 {
      return "unknown".to_owned();
    }
    let inner = |this: &Self, t: &Type| this.ts_type_depth(t, generics, true, depth + 1);
    match ty.data() {
      TypeData::Never => "never".to_owned(),
      TypeData::Unknown | TypeData::Extern | TypeData::Var(_) => "unknown".to_owned(),
      TypeData::Unit => "void".to_owned(),
      TypeData::Bool => "boolean".to_owned(),
      TypeData::Number | TypeData::Int => "number".to_owned(),
      TypeData::BigInt => "bigint".to_owned(),
      TypeData::Str => "string".to_owned(),
      TypeData::Array(elem) => format!("Array<{}>", inner(self, elem)),
      TypeData::Map(key, value) => {
        format!("Map<{}, {}>", inner(self, key), inner(self, value))
      },
      TypeData::Set(elem) => format!("Set<{}>", inner(self, elem)),
      TypeData::Promise(elem) => format!("Promise<{}>", inner(self, elem)),
      TypeData::Tuple(elems) => {
        let elems: Vec<String> = elems.iter().map(|e| inner(self, e)).collect();
        format!("[{}]", elems.join(", "))
      },
      TypeData::Function {
        params,
        ret,
        effects,
      } => {
        let texts: Vec<String> = params
          .iter()
          .enumerate()
          .map(|(i, p)| format!("arg{i}: {}", inner(self, p)))
          .collect();
        let ret_text = self.ts_type_depth(ret, generics, true, depth + 1);
        let is_async = effects
          .effects
          .iter()
          .any(|app| app.decl.module == "core" && app.decl.name == "Async");
        let ret_text = if is_async && !matches!(ret.data(), TypeData::Promise(_)) {
          format!("Promise<{ret_text}>")
        } else {
          ret_text
        };
        let rendered = format!("({}) => {}", texts.join(", "), ret_text);
        if nested {
          format!("({rendered})")
        } else {
          rendered
        }
      },
      TypeData::Record { fields, .. } =>
        if fields.is_empty() {
          "{}".to_owned()
        } else {
          let members: Vec<String> = fields
            .iter()
            .map(|(name, field_ty)| {
              format!(
                "{}: {}",
                key_text(name),
                self.ts_type_depth(field_ty, generics, false, depth + 1)
              )
            })
            .collect();
          format!("{{ {} }}", members.join("; "))
        },
      TypeData::Nominal { decl, args, .. } =>
        self.ts_nominal_type(decl, args, generics, nested, depth),
      TypeData::Param { name, .. } =>
        if generics.iter().any(|g| g == name) {
          name.clone()
        } else {
          "unknown".to_owned()
        },
      TypeData::Literal(text) => text.trim().to_owned(),
      TypeData::Union(members) => {
        let mut parts: Vec<String> = Vec::new();
        for member in members {
          let part = self.ts_type_depth(member, generics, true, depth + 1);
          if !parts.contains(&part) {
            parts.push(part);
          }
        }
        let joined = parts.join(" | ");
        if nested && parts.len() > 1 {
          format!("({joined})")
        } else {
          joined
        }
      },
    }
  }

  pub(super) fn option_parts(&self, ty: &Type, generics: &[String], depth: usize) -> Vec<String> {
    if let TypeData::Nominal { decl, args, .. } = ty.data()
      && decl.module == "core"
      && decl.name == "Option"
    {
      let inner = args.first().cloned().unwrap_or_else(Type::unknown);
      return self.option_parts(&inner, generics, depth + 1);
    }
    vec![self.ts_type_depth(ty, generics, true, depth)]
  }

  fn ts_nominal_type(
    &self,
    decl: &DeclKey,
    args: &[Type],
    generics: &[String],
    nested: bool,
    depth: usize,
  ) -> String {
    if decl.module == "core" && decl.name == "Jsx" {
      // The shadow spelling of `Jsx` is the `ReactNode` union,
      // spelled structurally over the global `JSX` namespace the
      // shadow program's JSX types declare (a bare `ReactNode`
      // name would not resolve outside the `react` module). The
      // element arm also requires the `type`/`props` fields a
      // real `JSX.Element` (a React element) declares, so a plain
      // object cannot satisfy it through a weak/empty element
      // interface. `unknown` would accept any extern value at a
      // `Jsx` boundary; with no JSX types installed the namespace
      // error is filtered during mapping and the boundary stays
      // silent, as before.
      return "string | number | boolean | null | undefined | (JSX.Element & { readonly type: unknown; readonly props: {} })"
        .to_owned();
    }
    if decl.module == "core" && decl.name == "JsArray" {
      // ADR-0024: the live JS array's shadow shape is `Array<T>`
      // (as in emitted declarations), never an undefined name.
      let inner = args.first().cloned().unwrap_or_else(Type::unknown);
      let inner_text = self.ts_type_depth(&inner, generics, true, depth + 1);
      return format!("Array<{inner_text}>");
    }
    if decl.module == "core" && decl.name == "JsMap" {
      let key = args.first().cloned().unwrap_or_else(Type::unknown);
      let value = args.get(1).cloned().unwrap_or_else(Type::unknown);
      return format!(
        "Map<{}, {}>",
        self.ts_type_depth(&key, generics, true, depth + 1),
        self.ts_type_depth(&value, generics, true, depth + 1)
      );
    }
    if decl.module == "core" && decl.name == "Ref" {
      // Shadow users read `r.value` and call `r.get()`/`r.set(v)`/
      // `r.update(f)` in togi source, so the shadow type must declare
      // the public `value` field alongside exactly those methods
      // (not the runtime cell shape).
      let inner = args.first().cloned().unwrap_or_else(Type::unknown);
      let inner_text = self.ts_type_depth(&inner, generics, true, depth + 1);
      return format!(
        "{{ value: {inner_text}; get(): {inner_text}; set(value: {inner_text}): void; update(f: (value: {inner_text}) => {inner_text}): void }}"
      );
    }
    if decl.module == "core" && decl.name == "Option" {
      let inner_ty = args.first().cloned().unwrap_or_else(Type::unknown);
      let mut parts = self.option_parts(&inner_ty, generics, depth + 1);
      if !parts.iter().any(|p| p == "undefined") {
        parts.push("undefined".to_owned());
      }
      let joined = parts.join(" | ");
      return if nested && parts.len() > 1 {
        format!("({joined})")
      } else {
        joined
      };
    }
    if decl.module == "core" && decl.name == "Result" {
      let ok = args.first().cloned().unwrap_or_else(Type::unknown);
      let err = args.get(1).cloned().unwrap_or_else(Type::unknown);
      return format!(
        "{{ readonly ok: true; readonly value: {} }} | {{ readonly ok: false; readonly error: {} }}",
        self.ts_type_depth(&ok, generics, true, depth + 1),
        self.ts_type_depth(&err, generics, true, depth + 1)
      );
    }
    let name = if decl.module == self.file_path {
      // An effect declaration also lands here when named in a
      // type; only struct/enum/alias names were registered.
      self.shadow_type_name(&decl.name)
    } else if let Some(alias) = self.foreign_type_names.get(decl) {
      alias.clone()
    } else {
      return "unknown".to_owned();
    };
    // A known local/foreign name may still be an effect (not a
    // type we emitted); the shadow type declarations and
    // sibling `.d.ts` files cover the rest.
    if args.is_empty() {
      name
    } else {
      let args: Vec<String> = args
        .iter()
        .map(|a| self.ts_type_depth(a, generics, true, depth + 1))
        .collect();
      format!("{name}<{}>", args.join(", "))
    }
  }
}

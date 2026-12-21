use togi_hir::Item;
use togi_types::{DeclKey, EffectApp, EffectRow, Type, TypeData};

use super::{
  Ctx,
  effects::substitute_effect_args,
  util::{key, param_name},
};

impl Ctx<'_> {
  /// Renders a lowered type as TypeScript. `nested` parenthesizes
  /// function types (generic arguments, union members).
  pub(super) fn ty(&self, ty: &Type, nested: bool) -> String {
    match ty.data() {
      TypeData::Never => "never".to_owned(),
      TypeData::Unknown | TypeData::Extern | TypeData::Var(_) => "unknown".to_owned(),
      TypeData::Unit => "void".to_owned(),
      TypeData::Bool => "boolean".to_owned(),
      TypeData::Number | TypeData::Int => "number".to_owned(),
      TypeData::BigInt => "bigint".to_owned(),
      TypeData::Str => "string".to_owned(),
      TypeData::Array(elem) => format!("Array<{}>", self.ty(elem, true)),
      TypeData::Map(key, value) => {
        format!("Map<{}, {}>", self.ty(key, true), self.ty(value, true))
      },
      TypeData::Set(elem) => format!("Set<{}>", self.ty(elem, true)),
      TypeData::Promise(inner) => format!("Promise<{}>", self.ty(inner, true)),
      TypeData::Tuple(elems) => {
        let elems: Vec<String> = elems.iter().map(|elem| self.ty(elem, true)).collect();
        format!("[{}]", elems.join(", "))
      },
      TypeData::Function {
        params,
        ret,
        effects,
      } => {
        let mut texts: Vec<String> = params
          .iter()
          .enumerate()
          .map(|(index, param)| format!("arg{index}: {}", self.ty(param, true)))
          .collect();
        if let Some(handlers) = self.handlers_type(effects) {
          texts.push(format!("handlers: {handlers}"));
        }
        let rendered = format!(
          "({}) => {}",
          texts.join(", "),
          self.promise_ret(ret, effects)
        );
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
            .map(|(name, field_ty)| format!("{}: {}", key(name), self.ty(field_ty, false)))
            .collect();
          format!("{{ {} }}", members.join("; "))
        },
      TypeData::Nominal { decl, args, .. } => self.nominal(decl, args),
      TypeData::Param { name, .. } => name.clone(),
      TypeData::Literal(text) => text.trim().to_owned(),
      TypeData::Union(members) => {
        let mut parts: Vec<String> = Vec::new();
        for member in members {
          let part = self.ty(member, true);
          if !parts.contains(&part) {
            parts.push(part);
          }
        }
        parts.join(" | ")
      },
    }
  }

  /// A nominal application: `Option`/`Result` get their ADR-0015
  /// shapes, everything else is its (possibly imported) name.
  pub(super) fn nominal(&self, decl: &DeclKey, args: &[Type]) -> String {
    if decl.module == "core" && decl.name == "Jsx" {
      // `Jsx` is the configured JSX runtime's element type (ADR-0018).
      // With a `jsxImportSource` configured, name that runtime's
      // `JSX.Element` (imported in `import_lines`) so `.tsx`
      // consumers can use the component as JSX. Without one, render
      // self-contained `unknown` (never `any`, like `Extern`) so the
      // declaration file stays valid under `tsc --strict` with no
      // JSX runtime types installed.
      if self.jsx_import_source.is_some() {
        self.jsx_used.set(true);
        return format!("{}.Element", self.jsx_alias);
      }
      return "unknown".to_owned();
    }
    if decl.module == "core" && decl.name == "Option" {
      let inner = args.first().cloned().unwrap_or_else(Type::unknown);
      let mut parts = self.option_parts(&inner);
      if !parts.iter().any(|part| part == "undefined") {
        parts.push("undefined".to_owned());
      }
      return parts.join(" | ");
    }
    if decl.module == "core" && decl.name == "JsArray" {
      // ADR-0024: a live JS array is a plain TS `Array<T>` at the
      // declaration boundary (the `@togi` tag keeps the exact
      // `JsArray<T>` for togi readers); emitting the nominal name
      // would be an undefined TS name downstream.
      let inner = args.first().cloned().unwrap_or_else(Type::unknown);
      return format!("Array<{}>", self.ty(&inner, true));
    }
    if decl.module == "core" && decl.name == "JsMap" {
      // As `JsArray`: the runtime object is a JS `Map`, declared
      // `Map<K, V>` (the `@togi` tag keeps `JsMap<K, V>`).
      let key = args.first().cloned().unwrap_or_else(Type::unknown);
      let value = args.get(1).cloned().unwrap_or_else(Type::unknown);
      return format!("Map<{}, {}>", self.ty(&key, true), self.ty(&value, true));
    }
    if decl.module == "core" && decl.name == "Ref" {
      // The shared mutable cell is a plain `{ value: T }` object.
      let inner = args.first().cloned().unwrap_or_else(Type::unknown);
      return format!("{{ value: {} }}", self.ty(&inner, true));
    }
    if decl.module == "core" && decl.name == "Result" {
      let ok = args.first().cloned().unwrap_or_else(Type::unknown);
      let err = args.get(1).cloned().unwrap_or_else(Type::unknown);
      return format!(
        "{{ readonly ok: true; readonly value: {} }} | {{ readonly ok: false; readonly error: {} }}",
        self.ty(&ok, true),
        self.ty(&err, true)
      );
    }
    let name = self.ts_name(decl);
    if args.is_empty() {
      name
    } else {
      let args: Vec<String> = args.iter().map(|arg| self.ty(arg, true)).collect();
      format!("{name}<{}>", args.join(", "))
    }
  }

  /// The union parts of an `Option<T>` payload. When `T` may itself
  /// be empty (a nested `Option` or `()`), `Some(None)` is the
  /// `Symbol.for('togi.none:1')` marker at runtime (ADR-0015), so
  /// the union must include `symbol` — flattening to `T | undefined`
  /// would let a strict consumer narrow that symbol to `T`.
  pub(super) fn option_parts(&self, ty: &Type) -> Vec<String> {
    if let TypeData::Nominal { decl, args, .. } = ty.data()
      && decl.module == "core"
      && decl.name == "Option"
    {
      let inner = args.first().cloned().unwrap_or_else(Type::unknown);
      let mut parts = self.option_parts(&inner);
      if !parts.iter().any(|part| part == "symbol") {
        parts.push("symbol".to_owned());
      }
      if !parts.iter().any(|part| part == "undefined") {
        parts.push("undefined".to_owned());
      }
      return parts;
    }
    if matches!(ty.data(), TypeData::Unit) {
      // `Option<()>` (and any other empty-carrying payload): `()` is
      // `void` here, but `Some(())` is the marker symbol, not
      // `undefined`, so include `symbol` alongside.
      let mut parts = vec![self.ty(ty, true)];
      if !parts.iter().any(|part| part == "symbol") {
        parts.push("symbol".to_owned());
      }
      return parts;
    }
    vec![self.ty(ty, true)]
  }

  /// The trailing `handlers` parameter type for a row needing
  /// evidence (a handled effect or an effect variable), or `None`
  /// for a pure/native row. Keyed by effect name, as emitted `$h`.
  pub(super) fn handlers_type(&self, row: &EffectRow) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for app in row.sorted_effects() {
      if app.is_native() {
        continue;
      }
      parts.push(format!(
        "{}: {}",
        key(&app.decl.name),
        self.effect_app_type(&app)
      ));
    }
    if !row.vars.is_empty() {
      parts.push("[effect: string]: unknown".to_owned());
    }
    if parts.is_empty() {
      None
    } else {
      Some(format!("{{ {} }}", parts.join("; ")))
    }
  }

  /// One effect application as a type (`Log`, `State<string>`).
  /// A local effect that is not exported has no name a consumer can
  /// refer to, so its handler object shape is inlined instead
  /// (`handlers: { Log: { log(message: string): void } }`).
  pub(super) fn effect_app_type(&self, app: &EffectApp) -> String {
    if let Some(shape) = self.inline_effect_shape(app) {
      return shape;
    }
    let name = self.ts_name(&app.decl);
    if app.args.is_empty() {
      name
    } else {
      let args: Vec<String> = app.args.iter().map(|arg| self.ty(arg, true)).collect();
      format!("{name}<{}>", args.join(", "))
    }
  }

  /// The inlined handler shape of a local, unexported effect
  /// application, or `None` when the effect's interface name is
  /// usable (exported here, or imported from another module).
  pub(super) fn inline_effect_shape(&self, app: &EffectApp) -> Option<String> {
    // A `std` prelude effect (ADR-0016/0030) is declared by no
    // module, so no interface name exists for it anywhere: inline
    // its fixed handler shape, mirroring the operation signatures
    // in `togi_types` (`std_operation_type`).
    if app.decl.module == "core" {
      return match app.decl.name.as_str() {
        "Clock" => Some("{ now(): number; }".to_owned()),
        "Console" => Some(
          "{ error(message: string): void; log(message: string): void; warn(message: string): void; }"
            .to_owned(),
        ),
        "Net" => Some("{ fetch(url: string): string; }".to_owned()),
        "Random" => Some("{ randomInt(min: number, max: number): number; }".to_owned()),
        "Task" => Some(
          "{ all<T>(tasks: Array<() => T>): Array<T>; allMap<A, B>(items: Array<A>, f: (item: A) => B): Array<B>; race<T>(tasks: Array<() => T>): T; sleep(ms: number): void; spawn<T>(task: () => T): void; }"
            .to_owned(),
        ),
        _ => None,
      };
    }
    if app.decl.module != self.module {
      return None;
    }
    let item = self.tree.items.iter().find_map(|item| {
      if let Item::Effect(item) = item
        && item.name == app.decl.name
      {
        Some(item)
      } else {
        None
      }
    })?;
    if self.type_exported(item.exported, &item.name) {
      return None;
    }
    let decl = togi_types::effect_decl(self.db, self.package, self.file, item.id);
    let mut members: Vec<String> = Vec::new();
    for (op_index, operation) in decl.operations.iter().enumerate() {
      let hir_op = item.operations.get(op_index);
      let mut params: Vec<String> = Vec::new();
      for (index, ty) in operation.params.iter().enumerate() {
        let name = hir_op.and_then(|op| op.params.get(index)).map_or_else(
          || format!("arg{index}"),
          |param| param_name(&param.name, index),
        );
        let substituted = substitute_effect_args(ty, &item.generic_params, &app.args, 0);
        params.push(format!("{name}: {}", self.ty(&substituted, false)));
      }
      let ret = substitute_effect_args(&operation.ret, &item.generic_params, &app.args, 0);
      members.push(format!(
        "{}({}): {};",
        operation.name,
        params.join(", "),
        self.ty(&ret, false)
      ));
    }
    if members.is_empty() {
      Some("{}".to_owned())
    } else {
      Some(format!("{{ {} }}", members.join(" ")))
    }
  }

  /// The return type under `Async`: `Promise<R>`, unless the written
  /// return type already is a promise.
  pub(super) fn promise_ret(&self, ret: &Type, row: &EffectRow) -> String {
    let is_async = row
      .effects
      .iter()
      .any(|app| app.decl.module == "core" && app.decl.name == "Async");
    if is_async && !matches!(ret.data(), TypeData::Promise(_)) {
      format!("Promise<{}>", self.ty(ret, true))
    } else {
      self.ty(ret, false)
    }
  }
}
